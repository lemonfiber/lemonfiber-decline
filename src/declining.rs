//! Where an invitation stands, and declining it.
//!
//! Reading where it stands needs what is on record and nothing else, so showing the page never
//! uses the key. Declining reads the account and whether it was claimed, notes that it is being
//! declined, writes its policy back disabled and records the refusal, in that order: the
//! account cannot be signed in to from the moment the server accepts the policy, and a stop
//! before the refusal is recorded is finished later.

use crate::formats::claim::Claims;
use crate::formats::decline::{Invitation, Lapses, Refusals, Table, TokenHash};

use crate::locking::Not;
use crate::media::{Account, By, Server, normalised};

/// Where an invitation stands, in the terms the page answers in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Standing {
    /// Open.
    Open {
        /// The name of the account it is for.
        name: String,
        /// Whether a password can be chosen with it, or it can only be declined.
        takes_a_password: bool,
    },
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
    /// What was taken back or left at the end of its window.
    pub(crate) lapses: &'a Lapses,
    /// Who chose a password, or began to.
    pub(crate) claims: &'a Claims,
}

/// Where the invitation the secret `token` opens stands at `now`, from what is on record.
pub(crate) fn standing(token: &TokenHash, now: u64, on: &On<'_>) -> Standing {
    match open(token, now, on) {
        Ok(invitation) => Standing::Open {
            name: invitation.name.clone(),
            takes_a_password: invitation.takes_a_password(),
        },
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
    } else if invitation.open_at(now) && on.lapses.of(token).is_none() {
        Ok(invitation)
    } else {
        Err(Standing::NoLongerOpen)
    }
}

/// The invitation the secret `token` opens at `now` with its account as the media server
/// answers it, where it can be declined, or where it stands instead. Nothing is written.
pub(crate) async fn declinable<'a>(
    token: &TokenHash,
    now: u64,
    on: &On<'a>,
    server: &impl Server,
) -> Result<(&'a Invitation, Account), Standing> {
    let invitation = open(token, now, on)?;
    let account = match server.account(&invitation.account).await {
        Ok(Some(account)) => account,
        Ok(None) => return Err(Standing::NoLongerOpen),
        Err(_) => return Err(Standing::Silent),
    };
    if account.id.as_deref().map(normalised) != Some(normalised(&invitation.account)) {
        return Err(Standing::Silent);
    }
    if account.administrator {
        return Err(Standing::Refused);
    }
    if account.signed_in_by == By::Another {
        return Err(Standing::Accepted);
    }
    match server
        .claimed_since(&invitation.account, invitation.issued)
        .await
    {
        Ok(false) => Ok((invitation, account)),
        Err(Not::Given) if !server.logs_by_account() => Ok((invitation, account)),
        Ok(true) => Err(Standing::Accepted),
        Err(_) => Err(Standing::Silent),
    }
}

/// Switch `account`, known as `id`, off where it is on, and whether it is off: read again
/// where the server did not say.
pub(crate) async fn switched_off(id: &str, account: Account, server: &impl Server) -> bool {
    if account.disabled || server.disable(id, account.policy).await.is_ok() {
        return true;
    }
    let now = server.account(id).await.ok().flatten();
    now.is_some_and(|account| account.disabled)
}

#[cfg(test)]
mod tests;
