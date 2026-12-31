//! Choosing a password for an invited account.
//!
//! The account holds a password nobody was told, which only the invitation's own secret
//! opens. The service signs in with it as the person, sets the password they chose, and signs
//! out: the key this service holds sets no password.
//!
//! **A claim is recorded before the account is touched**, so one that was cut off is known of. It
//! is taken back only where it was seen that nothing changed. Where that is not known it stands as
//! begun, and the invitation stays open: the password it opened the account with either still
//! does, and can be replaced, or opens nothing any more, and the claim is finished by that.

use crate::formats::claim::{ChosenAt, Claim, Claims};
use crate::formats::decline::Invitation;
use crate::locking::Not;
use crate::media::{normalised, By, Server};

mod ending;
mod proving;

/// Somebody signed in to their own account.
pub(crate) struct SignedIn {
    /// The media server's identifier for the account that opened.
    pub(crate) account: String,
    /// What the server knows the session by.
    pub(crate) token: String,
}

/// What a person does at the media server with a password of their own.
pub(crate) trait Person {
    /// Sign in to the account called `name` with `password`, or nothing where that does not
    /// open it.
    async fn sign_in(&self, name: &str, password: &str) -> Result<Option<SignedIn>, Not>;

    /// Set `chosen` in place of `current` on the account that is signed in.
    async fn choose(&self, signed: &SignedIn, current: &str, chosen: &str) -> Result<(), Not>;

    /// End the session.
    async fn sign_out(&self, signed: SignedIn) -> Result<(), Not>;

    /// Whether a session opened with the password an account had before can outlive a new one.
    fn leaves_sessions(&self) -> bool;

    /// How many sessions of `account` are open.
    async fn sessions(&self, account: &str) -> Result<usize, Not>;

    /// Let `account` in again where the server locked it for wrong passwords.
    async fn let_in(&self, account: &str) -> Result<(), Not>;
}

/// Where the record of claims is kept.
pub(crate) trait Recording {
    /// Write `claims` down, and whether that succeeded.
    async fn record(&self, claims: &Claims) -> bool;
}

/// What came of choosing a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chosen {
    /// The account is theirs, under the password they chose.
    Claimed,
    /// The same, and a session opened with the password from before may still be open.
    ClaimedNotAlone,
    /// The invitation was used already.
    Used,
    /// Whether the password was set could not be made certain, and the invitation stays open.
    Unsure {
        /// Whether the media server said that it was, and the one from before was not seen to
        /// open the account since.
        said_yes: bool,
    },
    /// The account cannot be claimed with it.
    NotOpen,
    /// The password is too short, and nothing changed.
    TooShort(u32),
    /// The media server did not do it, and nothing changed since the claim on record, if any.
    Unchanged,
}

/// The password `chosen` at `now` for the account of the open `invitation`, whose password
/// until now is `interim`, and the claims as they then stand.
pub(crate) async fn chosen(
    (now, by): (u64, ChosenAt),
    invitation: &Invitation,
    (interim, chosen, least): (&str, &str, u32),
    claims: Claims,
    server: &(impl Server + Person),
    recording: &impl Recording,
) -> (Chosen, Claims) {
    if claims
        .of(&invitation.token)
        .is_some_and(|claim| claim.finished)
    {
        return (Chosen::Used, claims);
    }
    if too_short(chosen, least) {
        return (Chosen::TooShort(least), claims);
    }
    let name = match claimable(invitation, server).await {
        Ok(name) => name,
        Err(not) => return (not, claims),
    };
    let claim = Claim {
        token: invitation.token.clone(),
        account: invitation.account.clone(),
        name: invitation.name.clone(),
        at: now,
        by,
        finished: false,
    };
    let begun = claims.clone().with(claim.clone());
    if !recording.record(&begun).await {
        return (Chosen::Unchanged, claims);
    }
    match set(&name, invitation, (interim, chosen), server).await {
        Set::Took => {
            let finished = begun.with(Claim {
                finished: true,
                ..claim
            });
            if !recording.record(&finished).await {
                eprintln!("decline: a password was chosen and that could not be recorded whole");
            }
            if ending::ended(&name, invitation, chosen, server).await {
                return (Chosen::Claimed, finished);
            }
            eprintln!(
                "decline: a password was chosen, and a device signed in with the one before it may \
                 still be; another invitation for that person, used, ends that"
            );
            (Chosen::ClaimedNotAlone, finished)
        }
        Set::NotKnown { said_yes } => (Chosen::Unsure { said_yes }, begun),
        Set::Not(Chosen::Used) if claims.of(&invitation.token).is_some() => {
            let finished = begun.clone().with(Claim {
                finished: true,
                ..claim
            });
            taken_back(Chosen::Used, (finished, begun), recording).await
        }
        Set::Not(why) => {
            let before = if why == Chosen::Unchanged {
                claims.without(&invitation.token)
            } else {
                claims
            };
            taken_back(why, (before, begun), recording).await
        }
        Set::NotTried => taken_back(Chosen::Unchanged, (claims, begun), recording).await,
    }
}

/// `why` nothing was chosen, and the claims as they stand then, or as they were `begun` where that
/// could not be recorded.
async fn taken_back(
    why: Chosen,
    (then, begun): (Claims, Claims),
    recording: &impl Recording,
) -> (Chosen, Claims) {
    if recording.record(&then).await {
        return (why, then);
    }
    eprintln!("decline: no password was set, and the record says that one may have been");
    (why, begun)
}

/// Whether `chosen` has fewer characters than `least`.
pub(crate) fn too_short(chosen: &str, least: u32) -> bool {
    u32::try_from(chosen.chars().count()).is_ok_and(|count| count < least)
}

/// The name the account of `invitation` signs in under, where it can be claimed, or why it
/// cannot.
async fn claimable(invitation: &Invitation, server: &impl Server) -> Result<String, Chosen> {
    let account = match server.account(&invitation.account).await {
        Ok(Some(account)) => account,
        Ok(None) => return Err(Chosen::NotOpen),
        Err(_) => return Err(Chosen::Unchanged),
    };
    let same = account.id.as_deref().map(normalised) == Some(normalised(&invitation.account));
    if !same || account.administrator || account.disabled || account.signed_in_by != By::Own {
        return Err(Chosen::NotOpen);
    }
    account.name.ok_or(Chosen::Unchanged)
}

/// Whether the chosen password was set.
enum Set {
    /// It was.
    Took,
    /// It was not, for this reason. [`Chosen::Unchanged`] where the one from before was seen to
    /// open the account still, and the chosen one not to.
    Not(Chosen),
    /// Nothing was asked of the account, since nobody could be signed in to it.
    NotTried,
    /// Which of the two opens the account could not be told.
    NotKnown {
        /// Whether the server said that it was, and the one from before was not seen to open the
        /// account since.
        said_yes: bool,
    },
}

/// `chosen` set in place of `interim` by the person who signs in as `name`.
async fn set(
    name: &str,
    invitation: &Invitation,
    (interim, chosen): (&str, &str),
    server: &impl Person,
) -> Set {
    let signed = match server.sign_in(name, interim).await {
        Ok(Some(signed)) => signed,
        Ok(None) => return Set::Not(Chosen::Used),
        Err(_) => return Set::NotTried,
    };
    if normalised(&signed.account) != normalised(&invitation.account) {
        let _ = server.sign_out(signed).await;
        return Set::Not(Chosen::NotOpen);
    }
    let said_yes = server.choose(&signed, interim, chosen).await.is_ok();
    let _ = server.sign_out(signed).await;
    proving::proved(name, invitation, (interim, chosen), (server, said_yes)).await
}

#[cfg(test)]
mod tests;
