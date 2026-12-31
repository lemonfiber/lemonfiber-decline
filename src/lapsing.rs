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
//!
//! **Nothing is recorded as done that was not seen to stand.** An account that was switched off or
//! removed is read back. Where it is still there and on, or cannot be read, that is tried once
//! more with every guard read again, and otherwise at the next pass.

use std::future::Future;

use crate::closing::{read_back, Closed, TRIES};
use crate::formats::claim::Claims;
use crate::formats::decline::{Invitation, Lapse, Lapses, Left, Outcome, Refusals, Table};

use crate::formats::waiting::{Closing, Waiting};
use crate::locking::Not;
use crate::media::{normalised, Account, By, Server};
use crate::waiting::Noting;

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
/// call that acts on it. An invitation a read did not answer for is not recorded, and neither
/// is one whose account is not seen to be off or gone after a second try, so the next pass tries
/// it again. What is set out to do is noted before.
pub(crate) async fn swept<Reread, Read>(
    now: u64,
    table: &Table,
    taken: Taken<'_>,
    mut lapses: Lapses,
    (server, noting): (&impl Server, &impl Noting),
    reread: Reread,
    taking: Taking,
) -> Lapses
where
    Reread: Fn() -> Read,
    Read: Future<Output = Option<Table>>,
{
    lapses = taken.left(now, table, lapses);
    let mut waiting = taken.waiting.clone();
    for invitation in &table.invitations {
        if invitation.open_at(now)
            || taken.refusals.of(&invitation.token).is_some()
            || waiting.is_declining(&invitation.token)
            || lapses.of(&invitation.token).is_some()
        {
            continue;
        }
        let known = waiting.closes(&invitation.token).is_some();
        let mut came = Came::Later;
        for _ in 0..TRIES {
            let tried = taken_back(
                now,
                invitation,
                server,
                (&mut waiting, noting),
                &reread,
                (taking, taken.claims.was_undone(&invitation.token)),
            );
            match tried.await {
                Came::Undone(closed) => came = Came::Undone(closed),
                Came::Done(outcome) => {
                    came = Came::Done(outcome);
                    break;
                }
                Came::Later => break,
            }
        }
        match came {
            Came::Done(outcome) => lapses = lapses.with(ended(invitation, now, outcome)),
            Came::Undone(closed) if !known => eprintln!("decline: {}", undone(closed)),
            Came::Undone(_) | Came::Later => {}
        }
    }
    lapses
}

/// What one try at taking an invitation back came to.
enum Came {
    /// This, which stands.
    Done(Outcome),
    /// Its account was written or removed, and reading it back showed this.
    Undone(Closed),
    /// Nothing was done, since a read or the record did not let it.
    Later,
}

/// What is said of an account that is not seen to be off or gone.
const fn undone(closed: Closed) -> &'static str {
    match closed {
        Closed::Open => {
            "an invitation ran out and its account can still be signed in to, though the media \
             server said it was closed; that is tried again at every look"
        }
        Closed::Stands | Closed::NotKnown => {
            "an invitation ran out and whether its account can still be signed in to is not \
             known; that is tried again at every look"
        }
    }
}

/// Take back the one invitation whose window has closed, and what came of it. Where a password was
/// set with it and did not stay, as `undone` says, the server's log of that is no claim.
async fn taken_back<Reread, Read>(
    now: u64,
    invitation: &Invitation,
    server: &impl Server,
    (waiting, noting): (&mut Waiting, &impl Noting),
    reread: &Reread,
    (taking, undone): (Taking, bool),
) -> Came
where
    Reread: Fn() -> Read,
    Read: Future<Output = Option<Table>>,
{
    let earlier = waiting.closes(&invitation.token).map(|one| one.removed);
    let account = match server.account(&invitation.account).await {
        Ok(Some(account)) => account,
        Ok(None) if earlier == Some(true) => return Came::Done(Outcome::Removed),
        Ok(None) => return Came::Done(Outcome::Left(Left::Gone)),
        Err(_) => return Came::Later,
    };
    if account.administrator {
        return Came::Done(Outcome::Left(Left::Administrator));
    }
    if account.id.as_deref().map(normalised) != Some(normalised(&invitation.account)) {
        return Came::Later;
    }
    let Some(fresh) = reread().await else {
        return Came::Later;
    };
    if !still_named(&fresh, invitation) {
        return Came::Done(Outcome::Left(Left::Reoffered));
    }
    if account.signed_in_by == By::Another {
        return Came::Done(Outcome::Left(Left::Claimed));
    }
    let unclaimed = match server
        .claimed_since(&invitation.account, invitation.issued)
        .await
    {
        Ok(true) if undone => false,
        Ok(true) => return Came::Done(Outcome::Left(Left::Claimed)),
        Ok(false) => true,
        Err(Not::Answered | Not::Keyed)
            if account.seen && !account.disabled && now < waits_until(invitation) =>
        {
            return Came::Later;
        }
        Err(_) => false,
    };
    if account.disabled {
        return Came::Done(match earlier {
            Some(false) => Outcome::SwitchedOff,
            Some(true) | None => Outcome::Left(Left::Disabled),
        });
    }
    let kept = invitation.keep || keeps(&fresh, invitation);
    let removed = unclaimed && taking == Taking::Whole && !kept && removable(&account);
    if earlier != Some(removed) {
        let after = waiting.clone().closing(Closing {
            token: invitation.token.clone(),
            removed,
            at: now,
        });
        if !noting.note(&after).await {
            return Came::Later;
        }
        *waiting = after;
    }
    let id = &invitation.account;
    let _ = if removed {
        server.remove(id).await
    } else {
        server.disable(id, account.policy).await
    };
    match read_back(id, removed, server).await {
        Closed::Stands if removed => Came::Done(Outcome::Removed),
        Closed::Stands => Came::Done(Outcome::SwitchedOff),
        closed => Came::Undone(closed),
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
