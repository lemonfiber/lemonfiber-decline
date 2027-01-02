//! Taking an invitation back when its window closes.
//!
//! Once a minute the service reads the core's table for invitations whose lapse time
//! has passed, that nobody declined, and that it has not already taken back. An account
//! the core made for its invitation and nobody was ever seen in is removed; one somebody has been
//! in is switched off and kept, because it holds what they watched, and so is one that was there
//! before its invitation, because it is not the core's to remove. One whose person
//! chose a password with the invitation, or began to, or signed in with its one-time code is
//! theirs, and left as it is.
//!
//! **Nothing is removed on doubt, and nothing is left open on it.** A removal needs every
//! guard to hold on reads made just before the call: the table names the account as one the core
//! made, it is no administrator, no other provider than Jellyfin's own signs it in, the server's log
//! reaches back to the issue time and holds no claim since, nobody was ever seen in it, and
//! the table, read again, still names it under the same issue time. Where whether it was
//! claimed cannot be read, it is switched off and kept: at once where the server answers and
//! does not say, and within the hour where it does not answer and somebody was in the
//! account. An account the server answers for under another id
//! is neither touched nor recorded, and a read that does not answer is tried again on the
//! next pass.

use std::future::Future;

use crate::formats::claim::Claims;
use crate::formats::decline::{Invitation, Lapse, Lapses, Left, Outcome, Refusals, Table};

use crate::formats::waiting::Waiting;
use crate::locking::Not;
use crate::media::{Account, By, Server, normalised};

/// How long past its window an account somebody was in is left as it is while the server does
/// not answer whether it was claimed, in seconds.
const WAITS_FOR: u64 = 60 * 60;

/// How far a pass may go in taking an invitation back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Taking {
    /// Remove an account every guard clears, and switch off the rest.
    Whole,
    /// Switch off every account it would take back, and remove none: what a pass does
    /// where the record of earlier lapses or of refusals cannot be read, or a record of
    /// refusals was ever set aside.
    SwitchingOff,
}

/// What is on record of how far people came with their invitations.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Taken<'a> {
    /// What was declined.
    pub(crate) refusals: &'a Refusals,
    /// Who chose a password, or began to.
    pub(crate) claims: &'a Claims,
    /// Whose one-time code was used.
    pub(crate) waiting: &'a Waiting,
}

impl Taken<'_> {
    /// Whether the account of `invitation` is somebody's: they chose a password with it or
    /// began to, or they signed in with its one-time code.
    fn up(&self, invitation: &Invitation) -> bool {
        self.claims.of(&invitation.token).is_some() || self.waiting.was_used(&invitation.token)
    }

    /// `lapses` with every invitation in `table` whose window had closed by `now` and that was
    /// taken up in time recorded as left to its person.
    fn left(&self, now: u64, table: &Table, lapses: Lapses) -> Lapses {
        let left: Vec<Lapse> = table
            .invitations
            .iter()
            .filter(|invitation| {
                !invitation.open_at(now)
                    && self.refusals.of(&invitation.token).is_none()
                    && lapses.of(&invitation.token).is_none()
                    && self.up(invitation)
            })
            .map(|invitation| ended(invitation, now, Outcome::Left(Left::Claimed)))
            .collect();
        left.into_iter().fold(lapses, Lapses::with)
    }
}

/// What `invitation` came to at `now`.
fn ended(invitation: &Invitation, now: u64, outcome: Outcome) -> Lapse {
    Lapse {
        token: invitation.token.clone(),
        account: invitation.account.clone(),
        name: invitation.name.clone(),
        issued: invitation.issued,
        at: now,
        outcome,
    }
}

/// Take back every invitation in `table` whose window had closed by `now`, as far as
/// `taking` allows, and the lapses as they then stand.
///
/// `reread` reads the table again; it is asked once per invitation, just before the
/// call that acts on it. An invitation a read did not answer for is not recorded, so
/// the next pass tries it again.
pub(crate) async fn swept<Reread, Read>(
    now: u64,
    table: &Table,
    taken: Taken<'_>,
    mut lapses: Lapses,
    server: &impl Server,
    reread: Reread,
    taking: Taking,
) -> Lapses
where
    Reread: Fn() -> Read,
    Read: Future<Output = Option<Table>>,
{
    lapses = taken.left(now, table, lapses);
    for invitation in &table.invitations {
        if invitation.open_at(now)
            || taken.refusals.of(&invitation.token).is_some()
            || lapses.of(&invitation.token).is_some()
        {
            continue;
        }
        if let Some(outcome) = taken_back(now, invitation, server, &reread, taking).await {
            lapses = lapses.with(ended(invitation, now, outcome));
        }
    }
    lapses
}

/// Take back the one invitation whose window has closed, and what came of it, or
/// nothing where a read or a write did not answer.
async fn taken_back<Reread, Read>(
    now: u64,
    invitation: &Invitation,
    server: &impl Server,
    reread: &Reread,
    taking: Taking,
) -> Option<Outcome>
where
    Reread: Fn() -> Read,
    Read: Future<Output = Option<Table>>,
{
    let account = match server.account(&invitation.account).await {
        Ok(Some(account)) => account,
        Ok(None) => return Some(Outcome::Left(Left::Gone)),
        Err(_) => return None,
    };
    if account.administrator {
        return Some(Outcome::Left(Left::Administrator));
    }
    if account.id.as_deref().map(normalised) != Some(normalised(&invitation.account)) {
        return None;
    }
    let fresh = reread().await?;
    if !still_named(&fresh, invitation) {
        return Some(Outcome::Left(Left::Reoffered));
    }
    if account.signed_in_by == By::Another {
        return Some(Outcome::Left(Left::Claimed));
    }
    let unclaimed = match server
        .claimed_since(&invitation.account, invitation.issued)
        .await
    {
        Ok(true) => return Some(Outcome::Left(Left::Claimed)),
        Ok(false) => true,
        Err(Not::Answered | Not::Keyed)
            if account.seen && !account.disabled && now < waits_until(invitation) =>
        {
            return None;
        }
        Err(_) => false,
    };
    if account.disabled {
        return Some(Outcome::Left(Left::Disabled));
    }
    let kept = invitation.keep || keeps(&fresh, invitation);
    if unclaimed && taking == Taking::Whole && !kept && removable(&account) {
        server
            .remove(&invitation.account)
            .await
            .ok()
            .map(|()| Outcome::Removed)
    } else {
        server
            .disable(&invitation.account, account.policy)
            .await
            .ok()
            .map(|()| Outcome::SwitchedOff)
    }
}

/// Until when an account somebody was in waits for the server to answer whether it was claimed.
/// After that it is switched off and kept: it may be a reset nobody took up, which opens to
/// whoever knows its name.
const fn waits_until(invitation: &Invitation) -> u64 {
    invitation.lapses.saturating_add(WAITS_FOR)
}

/// Whether `fresh` still names the account `invitation` was made for, under the same
/// issue time and the same token.
fn still_named(fresh: &Table, invitation: &Invitation) -> bool {
    fresh
        .find(&invitation.token)
        .is_some_and(|row| row.account == invitation.account && row.issued == invitation.issued)
}

/// Whether `fresh` names the account of `invitation` as one to keep.
fn keeps(fresh: &Table, invitation: &Invitation) -> bool {
    fresh.find(&invitation.token).is_none_or(|row| row.keep)
}

/// Whether an account, already known to be unclaimed since the issue time, switched on,
/// no administrator and the one the table names as made for it, may be removed: nobody was ever
/// seen in it and what signs it in is known. Whether the server says it has a password tells nothing:
/// every invited account has one.
fn removable(account: &Account) -> bool {
    !account.seen && account.signed_in_by == By::Own
}

#[cfg(test)]
mod tests;
