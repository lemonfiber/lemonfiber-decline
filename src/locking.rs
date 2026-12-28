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

use serde_json::Value;

use crate::formats::lock::{Lock, Locks, SetAside, Standing, Untold};
use crate::jellyfin::{normalised, Account, By, Server, Silent};

/// How long no password opens an account after the server locked it, in seconds.
const HELD_FOR: u64 = 15 * 60;

/// How old a lock may be to be taken over, in seconds: longer ago, somebody may have
/// switched the account off in its place unseen.
const FRESH_FOR: u64 = 2 * 60;

/// The provider that takes no password, which the server itself brings.
pub(crate) const NOBODY: &str = "Jellyfin.Server.Implementations.Users.InvalidAuthProvider";

/// What the server writes where an account allows any number of wrong passwords.
const ANY_NUMBER: i64 = -1;

const PROVIDER: &str = "AuthenticationProviderId";
const ALLOWED: &str = "LoginAttemptsBeforeLockout";
const COUNTED: &str = "InvalidLoginAttemptCount";
const DISABLED: &str = "IsDisabled";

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

/// What looking for locks asks of the media server.
pub(crate) trait Locking {
    /// Every entry of an account the server locked, from `since` on.
    async fn locked_since(&self, since: u64) -> Result<Vec<Entry>, Silent>;

    /// The account `id`, where the server holds one.
    async fn account_of(&self, id: &str) -> Result<Option<Account>, Silent>;

    /// Write `policy` back for the account `id`.
    async fn rewrite(&self, id: &str, policy: Value) -> Result<(), Silent>;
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
    /// The record could not be written, so nothing more was taken over.
    Unkept,
}

/// The locks as a pass left them, and why it ended early where it did.
type Passed = (Locks, Result<(), Short>);

/// One pass at `now`: finish what is left of the locks in `locks`, then look for new ones.
/// An account `closed` says was closed by a lock's time stays off, as the service itself or
/// an invitee closed it, and so does one it cannot tell that of.
pub(crate) async fn passed(
    now: u64,
    locks: Locks,
    server: &impl Locking,
    keeping: &impl Keeping,
    closed: impl Fn(&str, u64) -> Option<bool>,
) -> Passed {
    let (mut locks, finished) = finished(now, locks.pruned(now), server, keeping, &closed).await;
    if finished.is_err() {
        return (locks, finished);
    }
    if locks.seen.at == 0 {
        locks.seen.at = now.saturating_sub(FRESH_FOR);
        if !keeping.keep(&locks).await {
            return (locks, Err(Short::Unkept));
        }
    }
    let Ok(mut entries) = server.locked_since(locks.seen.at).await else {
        return (locks, Err(Short::Silent));
    };
    entries.sort_by_key(|entry| (entry.at, entry.number));
    for entry in entries {
        if locks.seen.holds(entry.number, entry.at) {
            continue;
        }
        let ended;
        (locks, ended) = met(now, locks, &entry, server, keeping, &closed).await;
        if ended.is_err() {
            return (locks, ended);
        }
    }
    (locks, Ok(()))
}

/// The lock `entry` tells of judged, recorded, and taken over where it may be.
async fn met(
    now: u64,
    locks: Locks,
    entry: &Entry,
    server: &impl Locking,
    keeping: &impl Keeping,
    closed: &impl Fn(&str, u64) -> Option<bool>,
) -> Passed {
    let Ok(account) = server.account_of(&entry.account).await else {
        return (locks, Err(Short::Silent));
    };
    let closed = closed(&entry.account, entry.at);
    let judged = account
        .filter(|account| account.disabled && answers_for(account, &entry.account))
        .filter(|_| closed != Some(true))
        .map(|account| {
            let standing = match closed {
                Some(_) => judged(now, entry.at, &account.policy),
                None => Standing::NotTold(Untold::Unread),
            };
            (standing, account)
        });
    let lock = judged.as_ref().map(|(standing, account)| Lock {
        account: entry.account.clone(),
        name: account.name.clone(),
        administrator: account.administrator,
        at: entry.at,
        until: entry.at.saturating_add(HELD_FOR),
        standing: standing.clone(),
    });
    let recorded = locks.clone().looked_at(entry.number, entry.at, lock);
    if !keeping.keep(&recorded).await {
        return (locks, Err(Short::Unkept));
    }
    let Some((Standing::Taking(aside), account)) = judged else {
        return (recorded, Ok(()));
    };
    if server
        .rewrite(&entry.account, held(account.policy))
        .await
        .is_err()
    {
        return (recorded, Err(Short::Silent));
    }
    let held = recorded.standing(&entry.account, entry.at, &Standing::Held(aside));
    kept(held, keeping).await
}

/// How a lock that fell at `at` on an account that is off, its policy `policy`, stands at
/// `now`: about to be held where it is fresh and the wrong passwords counted explain it.
fn judged(now: u64, at: u64, policy: &Value) -> Standing {
    match now.checked_sub(at) {
        None => Standing::NotTold(Untold::Ahead),
        Some(age) if age > FRESH_FOR => Standing::NotTold(Untold::Late),
        Some(_) => explained(policy).map_or(Standing::NotTold(Untold::Uncounted), Standing::Taking),
    }
}

/// What a hold sets aside of `policy`, where the wrong passwords it counts reach the number
/// it allows and that is more than none.
fn explained(policy: &Value) -> Option<SetAside> {
    let number = |field: &str| policy.get(field).and_then(Value::as_i64);
    let allowed = number(ALLOWED).filter(|allowed| *allowed > 0)?;
    let provider = policy
        .get(PROVIDER)
        .and_then(Value::as_str)
        .filter(|provider| !provider.is_empty() && !nobody(provider))?;
    (number(COUNTED)? >= allowed).then(|| SetAside {
        provider: provider.to_owned(),
        allowed,
    })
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

/// Every lock in `locks` something is left to do for carried on: one about to be held is
/// held or given up, and one whose time is over at `now` is lifted.
async fn finished(
    now: u64,
    mut locks: Locks,
    server: &impl Locking,
    keeping: &impl Keeping,
    closed: &impl Fn(&str, u64) -> Option<bool>,
) -> Passed {
    for lock in locks.unfinished() {
        if matches!(lock.standing, Standing::Held(_)) && lock.until > now {
            continue;
        }
        let Ok(account) = server.account_of(&lock.account).await else {
            return (locks, Err(Short::Silent));
        };
        let account = account.filter(|account| answers_for(account, &lock.account));
        let (standing, policy) =
            carried_on(now, &lock, account.as_ref(), closed(&lock.account, lock.at));
        if let Some(policy) = policy {
            if server.rewrite(&lock.account, policy).await.is_err() {
                return (locks, Err(Short::Silent));
            }
        }
        let ended;
        (locks, ended) = kept(locks.standing(&lock.account, lock.at, &standing), keeping).await;
        if ended.is_err() {
            return (locks, ended);
        }
    }
    (locks, Ok(()))
}

/// How the unfinished `lock` stands once `account`, as the server answers it at `now`, is
/// written with the policy beside it, where one has to be written. An account that was
/// `closed` since, or cannot be told not to have been, is never switched on.
fn carried_on(
    now: u64,
    lock: &Lock,
    account: Option<&Account>,
    closed: Option<bool>,
) -> (Standing, Option<Value>) {
    let Some(account) = account else {
        return (Standing::Gone, None);
    };
    let policy = &account.policy;
    let over = |aside: &SetAside| {
        let standing = if account.disabled {
            Standing::LeftOff
        } else {
            Standing::Lifted
        };
        (standing, lifted(policy, aside))
    };
    match &lock.standing {
        Standing::Taking(aside) if holds(policy) && lock.until > now => {
            (Standing::Held(aside.clone()), None)
        }
        Standing::Taking(aside) if holds(policy) => over(aside),
        Standing::Taking(_) if account.disabled && closed == Some(true) => {
            (Standing::LeftOff, None)
        }
        Standing::Taking(_) if account.disabled && closed.is_none() => {
            (Standing::NotTold(Untold::Unread), None)
        }
        Standing::Taking(_) if account.disabled => match judged(now, lock.at, policy) {
            Standing::Taking(aside) => (Standing::Held(aside), Some(held(policy.clone()))),
            untold => (untold, None),
        },
        Standing::Held(aside) => over(aside),
        _ => (Standing::Lifted, None),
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

/// Whether `policy` is one no password opens.
fn holds(policy: &Value) -> bool {
    policy
        .get(PROVIDER)
        .and_then(Value::as_str)
        .is_some_and(nobody)
}

/// `policy` with the account switched on and no password opening it, the wrong ones offered
/// meanwhile locking nothing.
fn held(policy: Value) -> Value {
    with(
        policy,
        [
            (DISABLED, false.into()),
            (PROVIDER, NOBODY.into()),
            (ALLOWED, ANY_NUMBER.into()),
            (COUNTED, 0.into()),
        ],
    )
}

/// `policy` with `aside` put back and no wrong password counted, or nothing where no hold is
/// left on it: what somebody else wrote since stays, and so does whether it is switched off.
fn lifted(policy: &Value, aside: &SetAside) -> Option<Value> {
    if !holds(policy) {
        return None;
    }
    let allowed = match policy.get(ALLOWED).and_then(Value::as_i64) {
        Some(theirs) if theirs != ANY_NUMBER => theirs,
        _ => aside.allowed,
    };
    Some(with(
        policy.clone(),
        [
            (PROVIDER, aside.provider.clone().into()),
            (ALLOWED, allowed.into()),
            (COUNTED, 0.into()),
        ],
    ))
}

/// `policy` with each of `fields` written.
fn with<const COUNT: usize>(mut policy: Value, fields: [(&str, Value); COUNT]) -> Value {
    if let Some(held) = policy.as_object_mut() {
        for (field, value) in fields {
            held.insert(field.to_owned(), value);
        }
    }
    policy
}

/// The media server, each account a hold stands on answered as it was before the hold: by
/// the provider that was set aside.
///
/// A hold is this service's own doing and no sign that somebody claimed the account, so an
/// invitation declined or lapsed meanwhile is judged as if there were none.
pub(crate) struct Beneath<'a, S> {
    /// The media server.
    pub(crate) server: &'a S,
    /// The holds that stand.
    pub(crate) locks: &'a Locks,
}

impl<S: Server> Server for Beneath<'_, S> {
    async fn account(&self, id: &str) -> Result<Option<Account>, Silent> {
        let answered = self.server.account(id).await?;
        Ok(answered.map(|account| match self.locks.aside(id) {
            Some(aside) if account.signed_in_by == By::Nobody => Account {
                signed_in_by: By::named(&aside.provider),
                ..account
            },
            _ => account,
        }))
    }

    async fn claimed_since(&self, id: &str, since: u64) -> Result<bool, Silent> {
        self.server.claimed_since(id, since).await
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
