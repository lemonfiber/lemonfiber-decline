//! The few fields of an account's policy the service writes, per kind of media server.
//!
//! A policy is written back whole, as it was read, changed in these fields alone: what signs
//! the account in, how many wrong passwords it allows and how many are counted, the moment it was
//! locked on Emby, and whether it is switched off. One alone switches an account on, and that is one
//! this service switched off itself a moment before: [`switched`].

use serde_json::Value;

use crate::formats::server::Dialect;
use crate::formats::waiting::Wait;
use crate::locking::{nobody, NOBODY};

/// What the server writes where an account allows any number of wrong passwords.
pub(crate) const ANY_NUMBER: i64 = -1;

/// How many wrong passwords an account the core made for its invitation allows once that is over,
/// where nothing says how many it allowed before.
const ALLOWED_OTHERWISE: i64 = 5;

pub(crate) const PROVIDER: &str = "AuthenticationProviderId";
pub(crate) const ALLOWED: &str = "LoginAttemptsBeforeLockout";
pub(crate) const COUNTED: &str = "InvalidLoginAttemptCount";
pub(crate) const DISABLED: &str = "IsDisabled";

/// When Emby locked an account, in milliseconds since the Unix epoch: none is 0.
const LOCKED_AT: &str = "LockedOutDate";

/// The moment in 2096 an Emby account is written as locked at, so no password opens it.
const LOCKED_FOR_GOOD: i64 = 4_000_000_000_000;

/// `policy` with each of `fields` written.
pub(crate) fn with<const COUNT: usize>(mut policy: Value, fields: [(&str, Value); COUNT]) -> Value {
    if let Some(held) = policy.as_object_mut() {
        for (field, value) in fields {
            held.insert(field.to_owned(), value);
        }
    }
    policy
}

/// Whether `policy` is one no password opens, its sign-in set to the provider that takes none.
pub(crate) fn unanswered(policy: &Value) -> bool {
    provider(policy).is_some_and(nobody)
}

/// What signs the account in, where the server names it.
fn provider(policy: &Value) -> Option<&str> {
    policy.get(PROVIDER).and_then(Value::as_str)
}

fn number(policy: &Value, field: &str) -> Option<i64> {
    policy.get(field).and_then(Value::as_i64)
}

/// `policy` with the account switched `off`, which has Emby end every session of it, or on again.
///
/// A lock for wrong passwords goes as it is switched on, and here alone: whoever holds the account's
/// invitation has just chosen the password that opens it. Anywhere else to lift one would let
/// whoever guesses go on.
pub(crate) fn switched(policy: Value, off: bool) -> Value {
    if off {
        with(policy, [(DISABLED, true.into())])
    } else {
        with(
            policy,
            [
                (DISABLED, false.into()),
                (LOCKED_AT, 0.into()),
                (COUNTED, 0.into()),
            ],
        )
    }
}

impl Dialect {
    /// Whether the server says per account how many wrong passwords it allows.
    pub(crate) const fn limits_accounts(self) -> bool {
        matches!(self, Self::Jellyfin)
    }

    /// How many wrong passwords the account of `policy` allows once its invitation is over,
    /// `before` being what was kept of it earlier. None where the server has no such number, and
    /// where an account to `keep` allows any number and nothing says that it ever had one: it is
    /// then left without.
    pub(crate) fn allowed(self, policy: &Value, before: Option<i64>, keep: bool) -> Option<i64> {
        match self {
            Self::Jellyfin => number(policy, ALLOWED)
                .filter(|allowed| *allowed != ANY_NUMBER)
                .or(before)
                .or_else(|| (!keep).then_some(ALLOWED_OTHERWISE)),
            Self::Emby => None,
        }
    }

    /// `policy` with wrong passwords locking nothing, or nothing where the server has no such
    /// number.
    pub(crate) fn widened(self, policy: &Value) -> Option<Value> {
        self.limits_accounts().then(|| {
            with(
                policy.clone(),
                [(ALLOWED, ANY_NUMBER.into()), (COUNTED, 0.into())],
            )
        })
    }

    /// What signs in the account of `policy`, to be put back once its code's ending is lifted.
    pub(crate) fn signs_in(self, policy: &Value) -> Option<String> {
        match self {
            Self::Jellyfin => provider(policy).map(str::to_owned),
            Self::Emby => None,
        }
    }

    /// Whether no password opens the account of `policy` by this service's own doing.
    pub(crate) fn is_shut(self, policy: &Value) -> bool {
        match self {
            Self::Jellyfin => unanswered(policy),
            Self::Emby => number(policy, LOCKED_AT) == Some(LOCKED_FOR_GOOD),
        }
    }

    /// Whether the server itself locked the account of `policy` for wrong passwords, where it says
    /// so apart from an account that is switched off. It may say so after the lock is over.
    pub(crate) fn is_locked(self, policy: &Value) -> bool {
        match self {
            Self::Jellyfin => false,
            Self::Emby => {
                number(policy, LOCKED_AT).is_some_and(|at| at != 0 && at != LOCKED_FOR_GOOD)
            }
        }
    }

    /// `policy` with no password opening the account. A session that is open goes on.
    pub(crate) fn shut(self, policy: Value) -> Value {
        match self {
            Self::Jellyfin => with(policy, [(PROVIDER, NOBODY.into())]),
            Self::Emby => with(policy, [(LOCKED_AT, LOCKED_FOR_GOOD.into())]),
        }
    }

    /// `policy` with the account's password opening it again, signed in by `provider` where the
    /// server has it that way, or nothing where nothing stands in its way.
    pub(crate) fn opened(self, policy: &Value, provider: Option<&str>) -> Option<Value> {
        match self {
            Self::Jellyfin => provider.filter(|_| unanswered(policy)).map(|provider| {
                with(
                    policy.clone(),
                    [(PROVIDER, provider.into()), (COUNTED, 0.into())],
                )
            }),
            Self::Emby => number(policy, LOCKED_AT)
                .is_some_and(|at| at != 0)
                .then(|| with(policy.clone(), [(LOCKED_AT, 0.into())])),
        }
    }

    /// `policy` with the number of wrong passwords `wait` kept back in place, or nothing where
    /// somebody wrote another since or the server has none.
    pub(crate) fn limited(self, policy: &Value, wait: &Wait) -> Option<Value> {
        let allowed = wait.allowed?;
        (self.limits_accounts() && number(policy, ALLOWED) == Some(ANY_NUMBER)).then(|| {
            with(
                policy.clone(),
                [(ALLOWED, allowed.into()), (COUNTED, 0.into())],
            )
        })
    }
}

#[cfg(test)]
mod tests;
