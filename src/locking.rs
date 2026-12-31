//! Letting an account in again that the media server locked for wrong passwords.
//!
//! The server switches such an account off itself and never on again, and its answer then
//! looks as it does after an operator switched it off. Every ten seconds the service reads
//! the server's own entries of the locks it made. Where one is fresh and the wrong
//! passwords counted explain it, the service takes the lock over: it switches the account
//! on and sets aside what signs it in, so no password opens it and a session that was open
//! goes on. A quarter of an hour after the lock it puts that back.
//!
//! **From the takeover on, an account that is off was switched off by somebody.** Lifting a
//! hold never switches an account on. Each step is recorded before the account is
//! written, so a stop between the two is finished at the next pass, and where the record
//! cannot be written nothing is taken over.
//!
//! **Only the locks the core lets it take over are taken over.** A lock of any other account is
//! passed by with nothing asked of that account and nothing written to it. A hold that stands is
//! finished all the same, whoever's it is, because no password opens the account until it is.

use std::collections::HashMap;

use serde_json::Value;

use crate::formats::lock::{Lock, Locks, Seen, SetAside, Standing, Untold};
use crate::formats::server::Whose;
use crate::formats::waiting::Waiting;
use crate::media::{normalised, Account, By, Server, Silent};
use crate::policy::{unanswered, with, ALLOWED, ANY_NUMBER, PROVIDER};

mod carrying;

use carrying::carried_on;

/// How long no password opens an account after the server locked it, in seconds.
const HELD_FOR: u64 = 15 * 60;

/// How old a lock may be to be taken over, in seconds: longer ago, somebody may have
/// switched the account off in its place unseen.
const FRESH_FOR: u64 = 2 * 60;

/// How long a stretch of the server's log is read again at every look, in seconds: what it
/// writes down late is met all the same.
const READ_AGAIN: u64 = 60 * 60;

/// The provider that takes no password, which the server itself brings.
pub(crate) const NOBODY: &str = "Jellyfin.Server.Implementations.Users.InvalidAuthProvider";

/// One entry in the server's log of an account it locked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    /// The server's number for the entry.
    pub(crate) number: u64,
    /// The account it locked.
    pub(crate) account: String,
    /// When, in seconds since the Unix epoch.
    pub(crate) at: u64,
}

/// Why the media server did not do what one call asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Not {
    /// It did not answer, or answered that it is not ready, so nothing else will be answered
    /// either.
    Answered,
    /// It refuses the key this service holds, so it will refuse everything else too.
    Keyed,
    /// It answered this one with a refusal, or with what cannot be read.
    Given,
}

/// What looking for locks asks of the media server.
pub(crate) trait Locking {
    /// Every entry of an account the server locked, from `since` on, one that cannot be read
    /// whole by the server's number for it alone.
    async fn locked_since(&self, since: u64) -> Result<Vec<Result<Entry, Option<u64>>>, Not>;

    /// The account `id`, where the server holds one.
    async fn account_of(&self, id: &str) -> Result<Option<Account>, Not>;

    /// Every account no password opens.
    async fn shut(&self) -> Result<Vec<Account>, Not>;

    /// Whether no password is to open the account `id` whatever is written to it, so that one that
    /// was lifted is shut all the same.
    fn stays_shut(&self, _id: &str) -> bool {
        false
    }

    /// Write `policy` back for the account `id`.
    async fn rewrite(&self, id: &str, policy: Value) -> Result<(), Not>;
}

/// Where the record of locks is kept.
pub(crate) trait Keeping {
    /// Write `locks` down, and whether that succeeded.
    async fn keep(&self, locks: &Locks) -> bool;
}

/// Why a pass ended before it had looked at everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Short {
    /// The media server did not answer.
    Silent,
    /// The media server refuses the key this service holds.
    Keyless,
    /// The media server would not say which accounts it locked.
    Refused,
    /// The core handed over no media server to act on, or no key for it.
    Unhanded,
    /// The record could not be written, so nothing more was taken over.
    Unkept,
}

impl Short {
    /// Why a pass ends on `not`, where it does: on what holds for every account.
    pub(crate) const fn of(not: Not) -> Option<Self> {
        match not {
            Not::Answered => Some(Self::Silent),
            Not::Keyed => Some(Self::Keyless),
            Not::Given => None,
        }
    }
}

/// The locks as a pass left them, and why it ended early where it did.
type Passed = (Locks, Result<(), Short>);

/// One pass at `now`: finish what is left of the locks in `locks`, then look for new ones.
/// An account `closed` says was closed by a lock's time stays off, as the service itself or
/// an invitee closed it, and so does one it cannot tell that of. Only a lock of an account of
/// `whose` is taken over.
///
/// A clock that was set back keeps nobody out: what was recorded by the later one is brought
/// back to `now` first, so a lock that falls after it is met and no hold lasts longer for it.
///
/// An account the server refuses to let be read or written is noted and passed by, and tried
/// again at the next pass: only a server that does not answer at all ends a pass.
pub(crate) async fn passed(
    now: u64,
    locks: Locks,
    server: &impl Locking,
    keeping: &impl Keeping,
    (whose, closed): (&Whose, impl Fn(&str, u64) -> Option<bool>),
) -> Passed {
    let locks = locks.pruned(now);
    let latest = (now.saturating_sub(FRESH_FOR), now.saturating_add(HELD_FOR));
    let (locks, ended) = renewed(&locks, locks.clone().set_back(now, latest), keeping).await;
    if ended.is_err() {
        return (locks, ended);
    }
    let (mut locks, mut ended) = finished(now, locks, server, keeping, (whose, &closed)).await;
    if ended.is_ok() && !locks.reconciled {
        (locks, ended) = reconciled(now, locks, server, keeping).await;
    }
    if ended.is_err() {
        return (locks, ended);
    }
    if locks.seen.at == 0 {
        locks.seen.at = now.saturating_sub(FRESH_FOR);
        if !keeping.keep(&locks).await {
            return (locks, Err(Short::Unkept));
        }
    }
    let listed = match server.locked_since(locks.seen.at).await {
        Ok(listed) => listed,
        Err(not) => return (locks, Err(Short::of(not).unwrap_or(Short::Refused))),
    };
    let blurred = listed.iter().filter_map(|one| one.as_ref().err());
    let noted = blurred.fold(locks.clone(), |locks, number| locks.blurred(*number, now));
    if noted != locks {
        (locks, ended) = kept(noted, keeping).await;
    }
    let from = now.saturating_sub(READ_AGAIN);
    let mut entries: Vec<Entry> = listed.into_iter().filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| (entry.at, entry.number));
    let unseen = entries.iter().enumerate();
    let unseen = unseen.filter(|(_, entry)| !locks.seen.holds(entry.number, entry.at));
    let mut newest: HashMap<&str, (u64, usize)> = HashMap::new();
    for (place, entry) in unseen {
        let known = newest.entry(entry.account.as_str()).or_default();
        *known = (*known).max((entry.number, place));
    }
    for (place, entry) in entries.iter().enumerate() {
        if ended.is_err() {
            return (locks, ended);
        }
        if locks.seen.holds(entry.number, entry.at) {
            continue;
        }
        let last = newest.get(entry.account.as_str()) == Some(&(entry.number, place));
        if last && whose.include(&entry.account) {
            (locks, ended) = met(now, locks, entry, server, keeping, &closed).await;
        } else {
            locks = locks.looked_at((entry.number, entry.at), None);
        }
    }
    if ended.is_ok() && locks.seen.at.saturating_add(READ_AGAIN) < from {
        let after = entries.iter().filter(|entry| entry.at >= from);
        locks.seen = Seen {
            at: from,
            entries: after.map(|entry| (entry.number, entry.at)).collect(),
        };
        return kept(locks, keeping).await;
    }
    (locks, ended)
}

/// Every account no password opens that no hold in `locks` accounts for, recorded at `now` as
/// one of which nothing records why. Nothing is written to it: who signed it in before is not
/// known, and to guess could open it to anybody.
async fn reconciled(
    now: u64,
    mut locks: Locks,
    server: &impl Locking,
    keeping: &impl Keeping,
) -> Passed {
    let shut = match server.shut().await {
        Ok(shut) => shut,
        Err(not) => return (locks, Short::of(not).map_or(Ok(()), Err)),
    };
    for account in shut {
        let Some(id) = account.id.as_deref().map(normalised) else {
            continue;
        };
        if locks.aside(&id).is_none() {
            locks.kept.push(Lock {
                account: id,
                name: account.name,
                administrator: account.administrator,
                at: now,
                until: now,
                standing: Standing::NotTold(Untold::Unrecorded),
                refused_since: None,
            });
        }
    }
    locks.reconciled = true;
    kept(locks, keeping).await
}

/// The lock `entry` tells of recorded, and carried on from there.
async fn met(
    now: u64,
    locks: Locks,
    entry: &Entry,
    server: &impl Locking,
    keeping: &impl Keeping,
    closed: &impl Fn(&str, u64) -> Option<bool>,
) -> Passed {
    let read = server.account_of(&entry.account).await;
    if let Some(short) = read.as_ref().err().copied().and_then(Short::of) {
        return (locks, Err(short));
    }
    let about = read.as_ref().ok().and_then(Option::as_ref);
    let lock = Lock {
        account: entry.account.clone(),
        name: about.and_then(|account| account.name.clone()),
        administrator: about.is_some_and(|account| account.administrator),
        at: entry.at,
        until: entry.at.saturating_add(HELD_FOR),
        standing: Standing::Seen,
        refused_since: None,
    };
    let looked = |lock| locks.clone().looked_at((entry.number, entry.at), lock);
    let closed = closed(&entry.account, entry.at);
    let is_off = |account: &Account| account.disabled && answers_for(account, &entry.account);
    if read.is_ok() && (closed == Some(true) || !about.is_some_and(is_off)) {
        return keep_or(locks.clone(), looked(None), keeping).await;
    }
    let (recorded, ended) = keep_or(locks.clone(), looked(Some(lock)), keeping).await;
    let Some(lock) = recorded.left(&entry.account).filter(|_| ended.is_ok()) else {
        return (recorded, ended);
    };
    stepped(now, recorded, &lock, (read, closed), server, keeping).await
}

/// `after` recorded, or `before` as it was where it could not be.
async fn keep_or(before: Locks, after: Locks, keeping: &impl Keeping) -> Passed {
    if keeping.keep(&after).await {
        (after, Ok(()))
    } else {
        (before, Err(Short::Unkept))
    }
}

/// What a lock that stands as `standing` set aside of its account.
const fn set_aside(standing: &Standing) -> Option<&SetAside> {
    match standing {
        Standing::Taking(aside) | Standing::Held(aside) | Standing::Away(aside) => Some(aside),
        _ => None,
    }
}

/// The unfinished `lock` carried on by one step from what was `read` of its account and
/// whether that was closed: recorded as about to be held before it is. What was written is not
/// recorded as done, since the server can put back what was there before: a later pass that finds
/// it standing does, and one that does not writes it again.
async fn stepped(
    now: u64,
    locks: Locks,
    lock: &Lock,
    (read, closed): (Result<Option<Account>, Not>, Option<bool>),
    server: &impl Locking,
    keeping: &impl Keeping,
) -> Passed {
    let Ok(account) = read else {
        return refused(now, locks, lock, keeping).await;
    };
    let account = account.filter(|account| answers_for(account, &lock.account));
    let (standing, policy) = carried_on(now, lock, account.as_ref(), closed);
    let mut locks = locks;
    let unseen = policy.is_some() && !server.stays_shut(&lock.account);
    let standing = match (&standing, set_aside(&lock.standing)) {
        (Standing::Held(aside), _) if policy.is_some() => Standing::Taking(aside.clone()),
        (_, Some(aside)) if unseen => Standing::Held(aside.clone()),
        _ => standing.clone(),
    };
    if let (Standing::Taking(aside), Some(_)) = (&standing, &policy) {
        let taking = Standing::Taking(aside.clone());
        let before = locks.clone();
        let ended;
        (locks, ended) = keep_or(
            before,
            locks.standing(&lock.account, lock.at, &taking),
            keeping,
        )
        .await;
        if ended.is_err() {
            return (locks, ended);
        }
    }
    if let Some(policy) = policy {
        if let Err(not) = server.rewrite(&lock.account, policy).await {
            return match Short::of(not) {
                Some(short) => (locks, Err(short)),
                None => refused(now, locks, lock, keeping).await,
            };
        }
    }
    let after = locks.clone().refused(&lock.account, false, now);
    let after = after.standing(&lock.account, lock.at, &standing);
    renewed(&locks, after, keeping).await
}

/// `after` recorded in the place of `before`, where it is another.
async fn renewed(before: &Locks, after: Locks, keeping: &impl Keeping) -> Passed {
    if &after == before {
        return (after, Ok(()));
    }
    kept(after, keeping).await
}

/// `lock` as one whose account the server refuses to let be read or written: tried again at
/// each pass, and given up only where it was never held and is too old to be.
async fn refused(now: u64, locks: Locks, lock: &Lock, keeping: &impl Keeping) -> Passed {
    let mut after = locks.clone().refused(&lock.account, true, now);
    if lock.standing == Standing::Seen && now.saturating_sub(lock.at) > FRESH_FOR {
        after = after.standing(&lock.account, lock.at, &Standing::NotTold(Untold::Refused));
    }
    renewed(&locks, after, keeping).await
}

/// `locks` recorded.
async fn kept(locks: Locks, keeping: &impl Keeping) -> Passed {
    let ended = if keeping.keep(&locks).await {
        Ok(())
    } else {
        Err(Short::Unkept)
    };
    (locks, ended)
}

/// Every lock in `locks` something is left to do for carried on: one seen or about to be held
/// is held or given up, and one whose time is over at `now` is lifted. Each is taken as it
/// stands when its turn comes. Of an account that is none of `whose` a hold is finished, and
/// anything less let go of.
async fn finished(
    now: u64,
    mut locks: Locks,
    server: &impl Locking,
    keeping: &impl Keeping,
    (whose, closed): (&Whose, &impl Fn(&str, u64) -> Option<bool>),
) -> Passed {
    for lock in locks.unfinished() {
        let mut lock = locks.left(&lock.account).unwrap_or(lock);
        if matches!(lock.standing, Standing::Held(_)) && lock.until > now {
            continue;
        }
        let read = server.account_of(&lock.account).await;
        if let Some(short) = read.as_ref().err().copied().and_then(Short::of) {
            return (locks, Err(short));
        }
        if !whose.include(&lock.account) {
            let Some(standing) = held_already(&lock, &read) else {
                let ended;
                (locks, ended) =
                    renewed(&locks, locks.clone().without(&lock.account), keeping).await;
                if ended.is_err() {
                    return (locks, ended);
                }
                continue;
            };
            if matches!(standing, Standing::Held(_)) && lock.until > now {
                continue;
            }
            lock.standing = standing;
        }
        let closed = closed(&lock.account, lock.at);
        let ended;
        (locks, ended) = stepped(now, locks, &lock, (read, closed), server, keeping).await;
        if ended.is_err() {
            return (locks, ended);
        }
    }
    (locks, Ok(()))
}

/// How `lock` stands where nothing may be taken over any more, by what was `read` of its account:
/// as a hold where that was written to the account, as it is where that is not known, and nothing
/// where nothing was written.
fn held_already(lock: &Lock, read: &Result<Option<Account>, Not>) -> Option<Standing> {
    match &lock.standing {
        Standing::Taking(aside) | Standing::Away(aside) => match read {
            Ok(Some(account)) if answers_for(account, &lock.account) => {
                unanswered(&account.policy).then(|| Standing::Held(aside.clone()))
            }
            _ => Some(lock.standing.clone()),
        },
        Standing::Held(_) => Some(lock.standing.clone()),
        _ => None,
    }
}

/// Whether the server answered for the account `id` names.
fn answers_for(account: &Account, id: &str) -> bool {
    account.id.as_deref().map(normalised) == Some(normalised(id))
}

/// Whether `provider` is the one that takes no password.
pub(crate) fn nobody(provider: &str) -> bool {
    provider.eq_ignore_ascii_case(NOBODY)
}

/// The media server, each account this service shut answered as it was before: signed in by
/// the provider a hold or the end of a one-time code set aside.
///
/// Both are this service's own doing and no sign that somebody claimed the account, so an
/// invitation declined or lapsed meanwhile is judged as if there were neither. The accounts
/// it lists as shut are those no one-time code explains, and one whose code ended stays shut
/// when a hold on it is lifted.
pub(crate) struct Beneath<'a, S> {
    /// The media server.
    pub(crate) server: &'a S,
    /// The holds that stand.
    pub(crate) locks: &'a Locks,
    /// The accounts whose invitation is open.
    pub(crate) waiting: &'a Waiting,
}

impl<S> Beneath<'_, S> {
    /// What signed `account` in before this service set it aside.
    fn aside(&self, account: &str) -> Option<&str> {
        let held = self.locks.aside(account).map(|aside| &aside.provider);
        let ended = || self.waiting.ended(account)?.provider.as_ref();
        held.or_else(ended).map(String::as_str)
    }
}

impl<S: Locking> Locking for Beneath<'_, S> {
    async fn locked_since(&self, since: u64) -> Result<Vec<Result<Entry, Option<u64>>>, Not> {
        self.server.locked_since(since).await
    }

    async fn account_of(&self, id: &str) -> Result<Option<Account>, Not> {
        self.server.account_of(id).await
    }

    async fn shut(&self) -> Result<Vec<Account>, Not> {
        let mut shut = self.server.shut().await?;
        shut.retain(|one| {
            let id = one.id.as_deref();
            id.is_none_or(|id| !self.waiting.explains(id))
        });
        Ok(shut)
    }

    fn stays_shut(&self, id: &str) -> bool {
        self.waiting.ended(id).is_some()
    }

    async fn rewrite(&self, id: &str, policy: Value) -> Result<(), Not> {
        let policy = if self.stays_shut(id) {
            with(
                policy,
                [(PROVIDER, NOBODY.into()), (ALLOWED, ANY_NUMBER.into())],
            )
        } else {
            policy
        };
        self.server.rewrite(id, policy).await
    }
}

impl<S: Server> Server for Beneath<'_, S> {
    async fn account(&self, id: &str) -> Result<Option<Account>, Silent> {
        let answered = self.server.account(id).await?;
        Ok(answered.map(|account| match self.aside(id) {
            Some(provider) if account.signed_in_by == By::Nobody => Account {
                signed_in_by: By::named(provider),
                ..account
            },
            _ => account,
        }))
    }

    async fn claimed_since(&self, id: &str, since: u64) -> Result<bool, Not> {
        self.server.claimed_since(id, since).await
    }

    fn logs_by_account(&self) -> bool {
        self.server.logs_by_account()
    }

    async fn disable(&self, id: &str, policy: Value) -> Result<(), Silent> {
        self.server.disable(id, policy).await
    }

    async fn remove(&self, id: &str) -> Result<(), Silent> {
        self.server.remove(id).await
    }
}

#[cfg(test)]
mod tests;
