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

use serde_json::Value;

use crate::formats::claim::{ChosenAt, Claim, Claims};
use crate::formats::decline::Invitation;
use crate::locking::Not;
use crate::media::{normalised, Account, By, Server};

mod ending;
mod proving;

use ending::Ended;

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

    /// Write `policy` back for `account`, switched `off` or on again.
    async fn switched(&self, account: &str, policy: Value, off: bool) -> Result<(), Not>;

    /// Let `account` in again where the server locked it for wrong passwords.
    async fn let_in(&self, account: &str) -> Result<(), Not>;
}

/// Where the record of claims is kept.
pub(crate) trait Recording {
    /// Write `claims` down, and whether that succeeded.
    async fn record(&self, claims: &Claims) -> bool;

    /// Write down that `account`, called `name`, is about to be switched off to end its sessions,
    /// and whether that succeeded.
    async fn switching_off(&self, account: &str, name: Option<&str>) -> bool;

    /// Write down that `account` was seen to be on again. Where that fails the next look finds out.
    async fn switched_on(&self, account: &str);
}

/// Everybody else, while one password is being chosen.
pub(crate) trait Others {
    /// What is due for the accounts of the others done, between two steps of a claim.
    async fn looked_after(&self);
}

/// What came of choosing a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chosen {
    /// The account is theirs, under the password they chose.
    Claimed,
    /// The same, and a session opened with the password from before may still be open.
    ClaimedNotAlone,
    /// The password they chose is set, and the account was switched off to end the sessions from
    /// before and not seen to be on again.
    ClaimedOff,
    /// The invitation was used already.
    Used,
    /// A password chosen with it before counts, and the one typed now does not open the account.
    Earlier,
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
/// until now is `interim`, the claims as they then stand, and whether this service got in to the
/// account.
///
/// Where one chosen before counts and a session from before that one may be open, its claim stays
/// begun: once that one is certain the session ends. A claim that is begun once more keeps the
/// moment it was first begun at, since the password may have moved from then on.
pub(crate) async fn chosen(
    (now, by): (u64, ChosenAt),
    invitation: &Invitation,
    (interim, chosen, least): (&str, &str, u32),
    claims: Claims,
    server: &(impl Server + Person),
    recording: &(impl Recording + Others),
) -> (Chosen, Claims, bool) {
    if claims
        .of(&invitation.token)
        .is_some_and(|claim| claim.finished)
    {
        return (Chosen::Used, claims, false);
    }
    if too_short(chosen, least) {
        return (Chosen::TooShort(least), claims, false);
    }
    let name = match claimable(invitation, server).await {
        Ok(name) => name,
        Err(not) => return (not, claims, false),
    };
    let claim = Claim {
        token: invitation.token.clone(),
        account: invitation.account.clone(),
        name: invitation.name.clone(),
        at: claims.of(&invitation.token).map_or(now, |one| one.at),
        by,
        finished: false,
        not_alone: server.leaves_sessions(),
    };
    let begun = claims.clone().with(claim.clone());
    if !recording.record(&begun).await {
        return (Chosen::Unchanged, claims, false);
    }
    let earlier = claims.of(&invitation.token).is_some();
    let words = (interim, chosen);
    let came = set(&name, invitation, words, (server, recording, earlier)).await;
    let entered = !matches!(came, Set::NotTried | Set::Not(Chosen::NotOpen));
    let (came, claims) = match came {
        Set::Took => {
            let whole = Claim {
                finished: true,
                at: now,
                ..claim
            };
            let mut finished = begun.with(whole.clone());
            if !recording.record(&finished).await {
                eprintln!("decline: a password was chosen and that could not be recorded whole");
            }
            let came = match ending::ended(invitation, (server, recording)).await {
                Ended::Every => {
                    if whole.not_alone {
                        finished = finished.with(Claim {
                            not_alone: false,
                            ..whole
                        });
                        let _ = recording.record(&finished).await;
                    }
                    Chosen::Claimed
                }
                Ended::NotCertain => {
                    eprintln!(
                        "decline: a password was chosen, and a device signed in with the one \
                         before it may still be; another invitation for that person, used, ends that"
                    );
                    Chosen::ClaimedNotAlone
                }
                Ended::LeftOff => {
                    eprintln!(
                        "decline: a password was chosen, and the account was switched off to end \
                         the sessions from before and not seen to be on again; another invitation \
                         for that person, or a reset, switches it on"
                    );
                    Chosen::ClaimedOff
                }
            };
            (came, finished)
        }
        Set::NotKnown { said_yes } => (Chosen::Unsure { said_yes }, begun),
        Set::Not(Chosen::Earlier) if server.leaves_sessions() => (Chosen::Earlier, begun),
        Set::Not(Chosen::Earlier) => {
            let finished = begun.clone().with(Claim {
                finished: true,
                ..claim
            });
            taken_back(Chosen::Earlier, (finished, begun), recording).await
        }
        Set::Not(why) => {
            let before = if why == Chosen::Unchanged {
                claims.undone(&invitation.token)
            } else {
                claims
            };
            taken_back(why, (before, begun), recording).await
        }
        Set::NotTried => taken_back(Chosen::Unchanged, (claims, begun), recording).await,
    };
    (came, claims, entered)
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

/// Whether `password` opens the account `id`, where the server says. One it locks for that is let
/// in again.
pub(crate) async fn opens(
    id: &str,
    password: &str,
    server: &(impl Server + Person),
) -> Option<bool> {
    let name = server.account(id).await.ok()??.name?;
    let opened = proving::opens(&name, password, server).await;
    if opened != Some(true) {
        let _ = server.let_in(id).await;
    }
    opened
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

/// `chosen` set in place of `interim` by the person who signs in as `name`, `earlier` being
/// whether one was chosen with the invitation before and nobody saw what became of it. The
/// `others` are looked after meanwhile.
async fn set(
    name: &str,
    invitation: &Invitation,
    (interim, chosen): (&str, &str),
    (server, others, earlier): (&(impl Server + Person), &impl Others, bool),
) -> Set {
    let words = (interim, chosen);
    let signed = match server.sign_in(name, interim).await {
        Ok(Some(signed)) => signed,
        Ok(None) => return refused(name, invitation, words, (server, others, earlier)).await,
        Err(_) => return Set::NotTried,
    };
    if normalised(&signed.account) != normalised(&invitation.account) {
        let _ = server.sign_out(signed).await;
        return Set::Not(Chosen::NotOpen);
    }
    let said = server.choose(&signed, interim, chosen).await;
    let _ = server.sign_out(signed).await;
    proving::proved(name, invitation, words, (server, others, said)).await
}

/// What it comes to that `interim` was refused. Nothing where the account opens to no password at
/// all, since that says nothing of this one. Where a password was chosen `earlier`, `chosen` is
/// tried: it may be that one, and otherwise it is said that the earlier one counts.
async fn refused(
    name: &str,
    invitation: &Invitation,
    words: (&str, &str),
    (server, others, earlier): (&(impl Server + Person), &impl Others, bool),
) -> Set {
    let read = server.account(&invitation.account).await;
    let opens = |account: &Account| account.signed_in_by == By::Own && !account.disabled;
    if !read.is_ok_and(|account| account.as_ref().is_some_and(opens)) {
        return Set::NotTried;
    }
    if !earlier {
        return Set::Not(Chosen::Used);
    }
    match proving::opens(name, words.1, server).await {
        Some(true) => proving::proved(name, invitation, words, (server, others, Ok(()))).await,
        Some(false) => {
            let _ = server.let_in(&invitation.account).await;
            Set::Not(Chosen::Earlier)
        }
        None => Set::NotTried,
    }
}

#[cfg(test)]
mod tests;
