//! The record of the accounts the media server locked for wrong passwords, and of what the
//! service did with each.

use serde::{Deserialize, Serialize};

use super::decline::File;
use super::shape::{formatted, read, written};
use super::Unreadable;
use crate::jellyfin::normalised;

/// The shape of [`Locks`] this build reads and writes.
pub(crate) const FORMAT: u32 = 1;

/// How long a lock that is over is kept, in seconds: thirty days.
const KEPT_FOR: u64 = 30 * 24 * 60 * 60;

/// The fields of an account's policy a hold sets aside, as the server gave them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SetAside {
    /// The provider that signed the account in.
    pub(crate) provider: String,
    /// How many wrong passwords it allowed.
    pub(crate) allowed: i64,
}

/// Why it could not be told whether the server or somebody switched an account off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Untold {
    /// The lock was seen too long after it fell.
    Late,
    /// The server dates it after now.
    Ahead,
    /// The wrong passwords counted do not explain it.
    Uncounted,
    /// Whether its invitation was declined or taken back could not be read.
    Unread,
}

/// How a lock stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Standing {
    /// About to be held: written before the account is, so a stop between the two is
    /// finished later.
    Taking(SetAside),
    /// No password opens the account until the lock is over.
    Held(SetAside),
    /// The account is let in again.
    Lifted,
    /// Somebody switched the account off meanwhile, so it stays off.
    LeftOff,
    /// The media server no longer holds the account.
    Gone,
    /// It stays off, because it could not be told who switched it off.
    NotTold(Untold),
}

impl Standing {
    /// Whether nothing is left to do for it.
    const fn over(&self) -> bool {
        !matches!(self, Self::Taking(_) | Self::Held(_))
    }
}

/// One account the media server locked for wrong passwords.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Lock {
    /// The media server's identifier for the account.
    pub(crate) account: String,
    /// The account's name, where the server gave one.
    pub(crate) name: Option<String>,
    /// Whether it administers the server.
    pub(crate) administrator: bool,
    /// When the server locked it, in seconds since the Unix epoch.
    pub(crate) at: u64,
    /// Until when no password opens it, in seconds since the Unix epoch.
    pub(crate) until: u64,
    /// How it stands.
    pub(crate) standing: Standing,
}

/// How far into the server's log the service has looked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Seen {
    /// The moment of the last lock entry seen, in seconds since the Unix epoch.
    pub(crate) at: u64,
    /// Every lock entry seen of that moment, by the server's number for it.
    pub(crate) entries: Vec<u64>,
}

impl Seen {
    /// Whether the entry `number` of the moment `at` was looked at.
    pub(crate) fn holds(&self, number: u64, at: u64) -> bool {
        at < self.at || (at == self.at && self.entries.contains(&number))
    }

    /// This, with the entry `number` of the moment `at` looked at too.
    fn with(mut self, number: u64, at: u64) -> Self {
        if at > self.at {
            return Self {
                at,
                entries: vec![number],
            };
        }
        if at == self.at && !self.entries.contains(&number) {
            self.entries.push(number);
        }
        self
    }
}

/// Every lock the service saw, and how far it looked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Locks {
    /// The shape this file is written in; [`FORMAT`] for this build.
    format: u32,
    /// How far the service has looked.
    pub(crate) seen: Seen,
    /// Since when the media server has not answered, in seconds since the Unix epoch, where
    /// the last look came to nothing.
    pub(crate) unlooked_since: Option<u64>,
    /// Every lock, oldest first.
    pub(crate) kept: Vec<Lock>,
}

impl Default for Locks {
    fn default() -> Self {
        Self {
            format: FORMAT,
            seen: Seen::default(),
            unlooked_since: None,
            kept: Vec::new(),
        }
    }
}

impl Locks {
    /// These, with the entry `number` of the moment `at` looked at and `lock`, where it is
    /// one, recorded.
    #[must_use]
    pub(crate) fn looked_at(mut self, number: u64, at: u64, lock: Option<Lock>) -> Self {
        self.seen = self.seen.with(number, at);
        self.kept.extend(lock);
        self
    }

    /// These, the lock of `account` that fell at `at` standing as `standing`.
    #[must_use]
    pub(crate) fn standing(mut self, account: &str, at: u64, standing: &Standing) -> Self {
        for lock in &mut self.kept {
            if lock.account == account && lock.at == at && !lock.standing.over() {
                lock.standing = standing.clone();
            }
        }
        self
    }

    /// These, with a look at `at` that the media server answered or did not: since when it has
    /// not is the first such look.
    #[must_use]
    pub(crate) fn answered(mut self, answered: bool, at: u64) -> Self {
        self.unlooked_since = (!answered).then(|| self.unlooked_since.unwrap_or(at));
        self
    }

    /// What the hold on `account` set aside, where one stands.
    pub(crate) fn aside(&self, account: &str) -> Option<&SetAside> {
        self.kept
            .iter()
            .rev()
            .filter(|lock| normalised(&lock.account) == normalised(account))
            .find_map(|lock| match &lock.standing {
                Standing::Taking(aside) | Standing::Held(aside) => Some(aside),
                _ => None,
            })
    }

    /// Every lock something is left to do for, an administrator's first.
    pub(crate) fn unfinished(&self) -> Vec<Lock> {
        let mut left: Vec<Lock> = self
            .kept
            .iter()
            .filter(|lock| !lock.standing.over())
            .cloned()
            .collect();
        left.sort_by_key(|lock| !lock.administrator);
        left
    }

    /// These, without the locks that were over long before `now`.
    #[must_use]
    pub(crate) fn pruned(mut self, now: u64) -> Self {
        self.kept
            .retain(|lock| !lock.standing.over() || lock.at.saturating_add(KEPT_FOR) > now);
        self
    }

    /// These as they are written to [`File::Locks`].
    #[must_use]
    pub(crate) fn written(&self) -> String {
        written(self)
    }

    /// The locks [`File::Locks`] holds.
    ///
    /// # Errors
    ///
    /// [`Unreadable`] where the text is not a record of locks, or one in another format.
    pub(crate) fn read(text: &str) -> Result<Self, Unreadable> {
        let locks: Self = read(File::Locks.name(), text)?;
        formatted(File::Locks.name(), locks.format, FORMAT)?;
        Ok(locks)
    }
}

#[cfg(test)]
mod tests;
