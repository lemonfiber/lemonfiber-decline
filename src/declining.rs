//! Where an invitation stands, and declining it.
//!
//! Reading where it stands needs the core's two files and nothing else, so showing
//! the page never uses the key. Declining reads the account, reads whether it was
//! claimed, writes its policy back disabled, and records the refusal, in that order:
//! the account cannot be signed in to from the moment the server accepts the policy.

use crate::formats::claim::Claims;
use crate::formats::decline::{Invitation, Refusal, Refusals, Table, TokenHash};

use crate::locking::Not;
use crate::media::{By, Server};

/// Where an invitation stands, in the terms the page answers in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Standing {
    /// Open, made for the account called this.
    Open(String),
    /// Declined just now.
    Declined,
    /// Declined before.
    AlreadyDeclined,
    /// Unknown, or lapsed.
    NoLongerOpen,
    /// The account was claimed, so it is not declined here.
    Accepted,
    /// The media server did not answer, so nothing was declined.
    Silent,
    /// Anything else that refuses it: an administrator's account, or one the server
    /// will not describe.
    Refused,
}

/// What is on record of the invitations.
pub(crate) struct On<'a> {
    /// The invitations the core offers.
    pub(crate) table: &'a Table,
    /// What was declined.
    pub(crate) refusals: &'a Refusals,
    /// Who chose a password, or began to.
    pub(crate) claims: &'a Claims,
}

/// Where the invitation the secret `token` opens stands at `now`, from what is on record.
pub(crate) fn standing(token: &str, now: u64, on: &On<'_>) -> Standing {
    match open(&TokenHash::of(token), now, on) {
        Ok(invitation) => Standing::Open(invitation.name.clone()),
        Err(standing) => standing,
    }
}

/// The invitation `token` opens where it is open at `now`, or where it stands instead.
fn open<'a>(token: &TokenHash, now: u64, on: &On<'a>) -> Result<&'a Invitation, Standing> {
    let Some(invitation) = on.table.find(token) else {
        return Err(Standing::NoLongerOpen);
    };
    if on.claims.of(token).is_some() {
        Err(Standing::Accepted)
    } else if on.refusals.of(token).is_some() {
        Err(Standing::AlreadyDeclined)
    } else if invitation.open_at(now) {
        Ok(invitation)
    } else {
        Err(Standing::NoLongerOpen)
    }
}

/// Decline the invitation the secret `token` opens at `now`, and the refusals as they then
/// stand.
///
/// Refusals come back unchanged unless this declined it.
pub(crate) async fn decline(
    token: &str,
    now: u64,
    on: &On<'_>,
    server: &impl Server,
) -> (Standing, Refusals) {
    let hash = TokenHash::of(token);
    let refusals = on.refusals.clone();
    let invitation = match open(&hash, now, on) {
        Ok(invitation) => invitation,
        Err(standing) => return (standing, refusals),
    };

    let account = match server.account(&invitation.account).await {
        Ok(Some(account)) => account,
        Ok(None) => return (Standing::NoLongerOpen, refusals),
        Err(_) => return (Standing::Silent, refusals),
    };
    if account.administrator {
        return (Standing::Refused, refusals);
    }
    if account.signed_in_by == By::Another {
        return (Standing::Accepted, refusals);
    }
    match server
        .claimed_since(&invitation.account, invitation.issued)
        .await
    {
        Ok(false) => {}
        Err(Not::Given) if !server.logs_by_account() => {}
        Ok(true) => return (Standing::Accepted, refusals),
        Err(_) => return (Standing::Silent, refusals),
    }
    if !account.disabled
        && server
            .disable(&invitation.account, account.policy)
            .await
            .is_err()
    {
        return (Standing::Silent, refusals);
    }

    let refusals = refusals.with(Refusal {
        token: hash,
        account: invitation.account.clone(),
        at: now,
    });
    (Standing::Declined, refusals)
}

#[cfg(test)]
mod tests;
