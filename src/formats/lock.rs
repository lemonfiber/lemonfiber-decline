//! The record of the accounts the media server locked for wrong passwords, and of what the
//! service did with each.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::decline::File;
use super::shape::{formatted, read, written};
use super::Unreadable;
use crate::media::normalised;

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
    /// The media server would not let the account be read or written.
    Refused,
    /// No password opens the account, and nothing records why.
    Unrecorded,
}

/// How a lock stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Standing {
    /// Seen, and its account not read yet: the media server would not say.
    Seen,
    /// About to be held: written before the account is, so a stop between the two is
    /// finished later.
    Taking(SetAside),
    /// No password opens the account until the lock is over.
    Held(SetAside),
    /// The account is let in again.
    Lifted,
    /// Somebody switched the account off meanwhile, so it stays off.
    LeftOff,
    /// The media server holds no such account.
    Gone,
    /// The media server does not know the account no password opened: it was removed, or
    /// another server is acted on for now. It is carried on where one knows it again.
    Away(SetAside),
    /// It stays off, because it could not be told who switched it off.
    NotTold(Untold),
}

impl Standing {
    /// Whether nothing is left to do for it.
    pub(crate) const fn over(&self) -> bool {
        !matches!(
            self,
            Self::Seen | Self::Taking(_) | Self::Held(_) | Self::Away(_)
        )
    }

    /// Whether the account, which the media server knows, is not let in again yet.
    const fn stands(&self) -> bool {
        matches!(self, Self::Seen | Self::Taking(_) | Self::Held(_))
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
    /// Since when the media server has refused to let the account be read or written, in
    /// seconds since the Unix epoch, where it does.
    pub(crate) refused_since: Option<u64>,
}

impl Lock {
    /// This unfinished lock, its account locked again as `newer` tells: to be held anew from
    /// then on, with what this one set aside.
    fn fallen_again(self, newer: Self) -> Self {
        let standing = match self.standing {
            Standing::Held(aside) | Standing::Away(aside) => Standing::Taking(aside),
            other => other,
        };
        Self {
            name: newer.name.or(self.name),
            administrator: newer.administrator || self.administrator,
            at: newer.at.max(self.at),
            until: newer.until.max(self.until),
            standing,
            refused_since: self.refused_since,
            account: self.account,
        }
    }
}

/// An entry of a lock in the server's log that could not be read whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Blurred {
    /// The server's number for it, where that could be read.
    pub(crate) number: Option<u64>,
    /// When it was met, in seconds since the Unix epoch.
    pub(crate) met: u64,
}

/// How far into the server's log the service has looked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Seen {
    /// The moment every entry before which was looked at, in seconds since the Unix epoch.
    pub(crate) at: u64,
    /// Every lock entry looked at from that moment on, by the server's number for it and its
    /// moment: another media server numbers its own.
    pub(crate) entries: BTreeSet<(u64, u64)>,
}

impl Seen {
    /// Whether the entry `number` of the moment `at` was looked at.
    pub(crate) fn holds(&self, number: u64, at: u64) -> bool {
        at < self.at || self.entries.contains(&(number, at))
    }

    /// This, with the entry `number` of the moment `at` looked at too.
    fn with(mut self, number: u64, at: u64) -> Self {
        self.entries.insert((number, at));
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
    /// Every entry of a lock that could not be read whole.
    pub(crate) blurred: Vec<Blurred>,
    /// Whether the accounts no password opens were held against this record once, so none is
    /// left shut by a hold a lost record held.
    pub(crate) reconciled: bool,
}

impl Default for Locks {
    fn default() -> Self {
        Self {
            format: FORMAT,
            seen: Seen::default(),
            unlooked_since: None,
            kept: Vec::new(),
            blurred: Vec::new(),
            reconciled: false,
        }
    }
}

impl Locks {
    /// These, with the entry `number` of the moment `at` looked at and `lock`, where it is one, recorded.
    ///
    /// An account has one unfinished lock at most: where one is left to do, `lock` is that one
    /// fallen again, which moves its time on and keeps what was set aside.
    #[must_use]
    pub(crate) fn looked_at(mut self, (number, at): (u64, u64), lock: Option<Lock>) -> Self {
        self.seen = self.seen.with(number, at);
        if let Some(lock) = lock {
            let left = self.left_place(&lock.account);
            let lock = match left.map(|place| self.kept.remove(place)) {
                Some(before) => before.fallen_again(lock),
                None => lock,
            };
            self.kept.push(lock);
        }
        self
    }

    /// Where the unfinished lock of `account` is among those kept, if it has one.
    fn left_place(&self, account: &str) -> Option<usize> {
        let account = normalised(account);
        self.kept
            .iter()
            .position(|one| !one.standing.over() && normalised(&one.account) == account)
    }

    /// The unfinished lock of `account` as it stands, if it has one.
    pub(crate) fn left(&self, account: &str) -> Option<Lock> {
        self.kept.get(self.left_place(account)?).cloned()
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

    /// These, without the unfinished lock of `account`: nothing was written to that account.
    #[must_use]
    pub(crate) fn without(mut self, account: &str) -> Self {
        if let Some(place) = self.left_place(account) {
            self.kept.remove(place);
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

    /// These, with the media server refusing at `at` to let `account` be read or written, or
    /// letting it again.
    #[must_use]
    pub(crate) fn refused(mut self, account: &str, refused: bool, at: u64) -> Self {
        for lock in &mut self.kept {
            if lock.account == account && !lock.standing.over() {
                lock.refused_since = refused.then(|| lock.refused_since.unwrap_or(at));
            }
        }
        self
    }

    /// These, with the entry `number` met at `at` as one that could not be read whole.
    #[must_use]
    pub(crate) fn blurred(mut self, number: Option<u64>, at: u64) -> Self {
        if !self.blurred.iter().any(|one| one.number == number) {
            self.blurred.push(Blurred { number, met: at });
        }
        self
    }

    /// What the hold on `account` set aside, where one stands.
    pub(crate) fn aside(&self, account: &str) -> Option<&SetAside> {
        self.kept
            .iter()
            .rev()
            .filter(|lock| normalised(&lock.account) == normalised(account))
            .find_map(|lock| match &lock.standing {
                Standing::Taking(aside) | Standing::Held(aside) | Standing::Away(aside) => {
                    Some(aside)
                }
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

    /// These as they stand at `now` where the clock was set back since: looked through up to
    /// `looked` at the latest, no unfinished lock dated after now, and none lasting beyond
    /// `until`.
    #[must_use]
    pub(crate) fn set_back(mut self, now: u64, (looked, until): (u64, u64)) -> Self {
        self.seen.at = self.seen.at.min(looked);
        for lock in self.kept.iter_mut().filter(|lock| !lock.standing.over()) {
            lock.at = lock.at.min(now);
            lock.until = lock.until.min(until);
        }
        self
    }

    /// These, without the locks that were over long before `now`, or whose account the media
    /// server has not known for as long.
    #[must_use]
    pub(crate) fn pruned(mut self, now: u64) -> Self {
        self.kept
            .retain(|lock| lock.at.saturating_add(KEPT_FOR) > now || lock.standing.stands());
        self.blurred
            .retain(|one| one.met.saturating_add(KEPT_FOR) > now);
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
