//! What is written to one account to hold it, and to let it in again.

use serde_json::Value;

use super::{nobody, FRESH_FOR, NOBODY};
use crate::formats::lock::{Lock, SetAside, Standing, Untold};
use crate::jellyfin::Account;

/// What the server writes where an account allows any number of wrong passwords.
const ANY_NUMBER: i64 = -1;

pub(super) const PROVIDER: &str = "AuthenticationProviderId";
const ALLOWED: &str = "LoginAttemptsBeforeLockout";
const COUNTED: &str = "InvalidLoginAttemptCount";
const DISABLED: &str = "IsDisabled";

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

/// How the unfinished `lock` stands once `account`, as the server answers it at `now`, is
/// written with the policy beside it, where one has to be written. An account that was
/// `closed` since, or cannot be told not to have been, is never switched on.
pub(super) fn carried_on(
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
        Standing::Seen | Standing::Taking(_) if account.disabled && closed == Some(true) => {
            (Standing::LeftOff, None)
        }
        Standing::Seen | Standing::Taking(_) if account.disabled && closed.is_none() => {
            (Standing::NotTold(Untold::Unread), None)
        }
        Standing::Seen | Standing::Taking(_) if account.disabled => {
            match judged(now, lock.at, policy) {
                Standing::Taking(aside) => (Standing::Held(aside), Some(held(policy.clone()))),
                untold => (untold, None),
            }
        }
        Standing::Held(aside) => over(aside),
        _ => (Standing::Lifted, None),
    }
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
