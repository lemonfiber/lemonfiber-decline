//! The record of the accounts whose invitation is open, and of every one-time code used.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::decline::File;
use super::shape::{formatted, read, written};
use super::{TokenHash, Unreadable};
use crate::media::normalised;
use crate::policy::{with, ALLOWED, PROVIDER};

/// The shape of [`Waiting`] this build reads and writes.
const FORMAT: u32 = 1;

/// How long the use of a one-time code is kept, in seconds: thirty days.
const KEPT_FOR: u64 = 30 * 24 * 60 * 60;

/// A one-time code that stopped opening its account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ended {
    /// When somebody signed in with it, in seconds since the Unix epoch; none where it ended
    /// because a password was being chosen and whether that took is not known.
    pub(crate) used: Option<u64>,
    /// What signed the account in until then, where the media server has it that way.
    pub(crate) provider: Option<String>,
}

/// Whether the password that opens an account is one its person set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Own {
    /// Not seen to be.
    NotSeen,
    /// It is: this service saw it open the account and the one before it not to, or a media
    /// server that undoes no change said that it was set.
    Set,
}

/// One account whose invitation is open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Wait {
    /// The hash of the invitation's secret.
    pub(crate) token: TokenHash,
    /// The media server's identifier for the account.
    pub(crate) account: String,
    /// How many wrong passwords it allows once the invitation is over, where the media server
    /// says so per account.
    pub(crate) allowed: Option<i64>,
    /// Since when it waits, in seconds since the Unix epoch.
    pub(crate) since: u64,
    /// Whether the account was written so that wrong passwords lock nothing.
    pub(crate) opened: bool,
    /// When somebody was last in it before its code can have been used, in seconds since the
    /// Unix epoch, as the media server says it.
    pub(crate) last_in: Option<u64>,
    /// Whether the password that opens it is one its person set.
    pub(crate) own: Own,
    /// The one-time code that ended, where one did.
    pub(crate) ended: Option<Ended>,
}

/// An invitation that is being declined, noted before its account is switched off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Declining {
    /// The hash of the invitation's secret.
    pub(crate) token: TokenHash,
    /// The media server's identifier for the account.
    pub(crate) account: String,
    /// When, in seconds since the Unix epoch.
    pub(crate) at: u64,
}

/// An account this service set out to switch off or remove as its invitation's window closed,
/// noted before it did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Closing {
    /// The hash of the invitation's secret.
    pub(crate) token: TokenHash,
    /// Whether it was to be removed, and not switched off.
    pub(crate) removed: bool,
    /// When, in seconds since the Unix epoch.
    pub(crate) at: u64,
}

/// One one-time code somebody signed in with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Used {
    /// The hash of the invitation's secret.
    pub(crate) token: TokenHash,
    /// The media server's identifier for the account.
    pub(crate) account: String,
    /// When, in seconds since the Unix epoch.
    pub(crate) at: u64,
}

/// When somebody was last in an account, as the media server said it while the core handed over
/// the invitation whose one-time code opens it: before anybody was told that code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Before {
    /// The hash of the invitation's secret.
    pub(crate) token: TokenHash,
    /// That moment, in seconds since the Unix epoch; none where nobody ever was.
    pub(crate) last_in: Option<u64>,
    /// When it was read, in seconds since the Unix epoch.
    pub(crate) at: u64,
}

/// How many wrong passwords an account allowed before this service let it allow any number, where
/// its invitation ended without that being put back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Owed {
    /// The media server's identifier for the account.
    pub(crate) account: String,
    /// That number.
    pub(crate) allowed: i64,
    /// When the media server was last known to hold the account, in seconds since the Unix epoch.
    pub(crate) seen: u64,
}

/// An account whose person chose a password and was not seen signing in with it yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Settling {
    /// The hash of the invitation's secret.
    pub(crate) token: TokenHash,
    /// The media server's identifier for the account.
    pub(crate) account: String,
    /// When somebody was last in it once the password was set, in seconds since the Unix epoch, as
    /// the media server says it: this service itself. None where it names nobody, and far ahead
    /// where it did not say.
    pub(crate) last_in: Option<u64>,
    /// When the password was chosen, in seconds since the Unix epoch.
    pub(crate) at: u64,
}

/// What this service wrote to an account, until a later look saw it stand. The media server can
/// write an account down as it was a moment before, though it said yes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Written {
    /// The media server's identifier for the account.
    pub(crate) account: String,
    /// Each field written, as it was before.
    was: Map<String, Value>,
    /// The same, as it was written.
    now: Map<String, Value>,
}

impl Written {
    /// `policy` with each field that is back as it was before written again, or nothing where none
    /// is. A field that is neither was written by somebody else since, and stays.
    pub(crate) fn again(&self, policy: &Value) -> Option<Value> {
        let back = |(field, _): &(&String, &Value)| {
            self.was.get(*field) == Some(policy.get(*field).unwrap_or(&Value::Null))
        };
        let fields: Vec<_> = self.now.iter().filter(back).collect();
        (!fields.is_empty()).then(|| {
            fields
                .into_iter()
                .fold(policy.clone(), |policy, (field, value)| {
                    with(policy, [(field.as_str(), value.clone())])
                })
        })
    }
}

impl Owed {
    /// Whether the account was last known longer before `now` than anything here is kept.
    pub(crate) const fn is_old(&self, now: u64) -> bool {
        self.seen.saturating_add(KEPT_FOR) <= now
    }
}

/// Every account that waits for its person, and every one-time code used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Waiting {
    /// The shape this file is written in; [`FORMAT`] for this build.
    format: u32,
    /// Every account that waits.
    pub(crate) kept: Vec<Wait>,
    /// Every one-time code used, oldest first.
    pub(crate) used: Vec<Used>,
    /// Every invitation whose decline is not finished.
    pub(crate) declining: Vec<Declining>,
    /// When somebody was last in each account before its code was told.
    #[serde(default)]
    pub(crate) before: Vec<Before>,
    /// The number each account whose code ended has not back yet.
    #[serde(default)]
    pub(crate) owed: Vec<Owed>,
    /// Every account whose person chose a password a moment ago and is not in yet.
    #[serde(default)]
    pub(crate) settling: Vec<Settling>,
    /// Every account that was to be switched off or removed as its invitation's window closed,
    /// whether or not that was seen to stand.
    #[serde(default)]
    pub(crate) closing: Vec<Closing>,
    /// What was written to each account and not seen to stand yet.
    #[serde(default)]
    pub(crate) unseen: Vec<Written>,
}

impl Default for Waiting {
    fn default() -> Self {
        Self {
            format: FORMAT,
            kept: Vec::new(),
            used: Vec::new(),
            declining: Vec::new(),
            before: Vec::new(),
            owed: Vec::new(),
            settling: Vec::new(),
            closing: Vec::new(),
            unseen: Vec::new(),
        }
    }
}

impl Wait {
    /// Whether it began to wait longer before `now` than anything here is kept.
    pub(crate) const fn is_old(&self, now: u64) -> bool {
        self.since.saturating_add(KEPT_FOR) <= now
    }
}

impl Waiting {
    /// The account that waits under `token`.
    pub(crate) fn of(&self, token: &TokenHash) -> Option<&Wait> {
        self.kept.iter().find(|one| &one.token == token)
    }

    /// What was kept of `account`, under whichever invitation.
    pub(crate) fn about(&self, account: &str) -> Option<&Wait> {
        let account = normalised(account);
        self.kept
            .iter()
            .find(|one| normalised(&one.account) == account)
    }

    /// The one-time code that stopped opening `account`, where one did.
    pub(crate) fn ended(&self, account: &str) -> Option<&Ended> {
        self.about(account)?.ended.as_ref()
    }

    /// Whether a one-time code that ended is why no password opens `account`.
    pub(crate) fn explains(&self, account: &str) -> bool {
        let account = normalised(account);
        self.ended(&account).is_some()
            || self
                .used
                .iter()
                .any(|one| normalised(&one.account) == account)
    }

    /// Whether the one-time code of the invitation `token` opens was used.
    pub(crate) fn was_used(&self, token: &TokenHash) -> bool {
        self.used.iter().any(|one| &one.token == token)
    }

    /// How many wrong passwords `account` allowed before this service let it allow any number, as
    /// far as that is on record.
    pub(crate) fn allowed(&self, account: &str) -> Option<i64> {
        let id = normalised(account);
        let owed = || self.owed.iter().find(|one| normalised(&one.account) == id);
        self.about(account)
            .and_then(|wait| wait.allowed)
            .or_else(|| owed().map(|one| one.allowed))
    }

    /// These, `wait` in place of what was kept of its account, and the use of its code noted.
    #[must_use]
    pub(crate) fn with(mut self, wait: Wait) -> Self {
        let account = normalised(&wait.account);
        self.kept.retain(|one| normalised(&one.account) != account);
        self.owed.retain(|one| normalised(&one.account) != account);
        let used = wait.ended.as_ref().and_then(|ended| ended.used);
        if let Some(at) = used.filter(|_| !self.was_used(&wait.token)) {
            self.used.push(Used {
                token: wait.token.clone(),
                account: wait.account.clone(),
                at,
            });
        }
        self.kept.push(wait);
        self
    }

    /// These, without the account that waits under `token`. The use of its code stays.
    #[must_use]
    pub(crate) fn without(mut self, token: &TokenHash) -> Self {
        self.kept.retain(|one| &one.token != token);
        self
    }

    /// These, without the account that waits under `token`, whose number of wrong passwords was
    /// not put back at `now`.
    #[must_use]
    pub(crate) fn owing(mut self, token: &TokenHash, now: u64) -> Self {
        let owed = self.of(token).and_then(|wait| {
            Some(Owed {
                account: wait.account.clone(),
                allowed: wait.allowed?,
                seen: now,
            })
        });
        self.owed.extend(owed);
        self.without(token)
    }

    /// These, `account` known at `now` to be there still, or its number forgotten where it is not
    /// `there`.
    #[must_use]
    pub(crate) fn found(mut self, account: &str, there: bool, now: u64) -> Self {
        self.owed.retain(|one| there || one.account != account);
        for owed in self.owed.iter_mut().filter(|one| one.account == account) {
            owed.seen = now;
        }
        self
    }

    /// These, with the account that waits under `token` last signed in to at `last_in` by this
    /// service itself: nobody using the code.
    #[must_use]
    pub(crate) fn entered(mut self, token: &TokenHash, last_in: Option<u64>) -> Self {
        for wait in self.kept.iter_mut().filter(|one| &one.token == token) {
            wait.last_in = last_in;
        }
        for before in self.before.iter_mut().filter(|one| &one.token == token) {
            before.last_in = last_in;
        }
        self
    }

    /// These, with the account that waits under `token` opened by a password of its person's own,
    /// and by no one-time code.
    #[must_use]
    pub(crate) fn theirs(mut self, token: &TokenHash) -> Self {
        for wait in self.kept.iter_mut().filter(|one| &one.token == token) {
            wait.own = Own::Set;
            wait.ended = None;
        }
        self
    }

    /// These, with `settling` in place of what was kept of its account.
    #[must_use]
    pub(crate) fn chosen(mut self, settling: Settling) -> Self {
        let account = normalised(&settling.account);
        self.settling
            .retain(|one| normalised(&one.account) != account);
        self.settling.push(settling);
        self
    }

    /// These, `account` written as `now` where it was as `was`, in what decides who gets in.
    #[must_use]
    pub(crate) fn wrote(mut self, account: &str, (was, now): (&Value, &Value)) -> Self {
        let id = normalised(account);
        let place = self.unseen.iter().position(|one| one.account == id);
        let mut written = place.map_or_else(
            || Written {
                account: id,
                was: Map::new(),
                now: Map::new(),
            },
            |place| self.unseen.remove(place),
        );
        for field in [PROVIDER, ALLOWED] {
            let read = |policy: &Value| policy.get(field).cloned().unwrap_or_default();
            if read(was) != read(now) {
                written.was.insert(field.to_owned(), read(was));
                written.now.insert(field.to_owned(), read(now));
            }
        }
        if !written.now.is_empty() {
            self.unseen.push(written);
        }
        self
    }

    /// These, with nothing left to see of what was written to `account`.
    #[must_use]
    pub(crate) fn seen(mut self, account: &str) -> Self {
        let id = normalised(account);
        self.unseen.retain(|one| one.account != id);
        self
    }

    /// These, with nothing left to see of what signs `account` in.
    #[must_use]
    pub(crate) fn shutting(mut self, account: &str) -> Self {
        let id = normalised(account);
        for one in self.unseen.iter_mut().filter(|one| one.account == id) {
            one.was.remove(PROVIDER);
            one.now.remove(PROVIDER);
        }
        self.unseen.retain(|one| !one.now.is_empty());
        self
    }

    /// Whether the person who chose a password with the invitation `token` opens is not in yet.
    pub(crate) fn settles(&self, token: &TokenHash) -> bool {
        self.settling_under(token).is_some()
    }

    /// The person who chose a password with the invitation `token` opens and is not in yet.
    pub(crate) fn settling_under(&self, token: &TokenHash) -> Option<&Settling> {
        self.settling.iter().find(|one| &one.token == token)
    }

    /// These, with nobody waited for who chose a password with the invitation `token` opens.
    #[must_use]
    pub(crate) fn settled(mut self, token: &TokenHash) -> Self {
        self.settling.retain(|one| &one.token != token);
        self
    }

    /// What was read of the account the invitation `token` opens before its code was told.
    pub(crate) fn before(&self, token: &TokenHash) -> Option<&Before> {
        self.before.iter().find(|one| &one.token == token)
    }

    /// These, with `before` read.
    #[must_use]
    pub(crate) fn told(mut self, before: Before) -> Self {
        self.before.push(before);
        self
    }

    /// These, with `declining` begun.
    #[must_use]
    pub(crate) fn declining(self, declining: Declining) -> Self {
        let mut after = self.declined(&declining.token);
        after.declining.push(declining);
        after
    }

    /// These, with nothing left to do for the decline of the invitation `token` opens.
    #[must_use]
    pub(crate) fn declined(mut self, token: &TokenHash) -> Self {
        self.declining.retain(|one| &one.token != token);
        self
    }

    /// Whether the invitation `token` opens is being declined and that is not finished.
    pub(crate) fn is_declining(&self, token: &TokenHash) -> bool {
        self.declining.iter().any(|one| &one.token == token)
    }

    /// What this service set out to do with the account of the invitation `token` opens.
    pub(crate) fn closes(&self, token: &TokenHash) -> Option<&Closing> {
        self.closing.iter().find(|one| &one.token == token)
    }

    /// These, with `closing` in place of what was noted of its invitation.
    #[must_use]
    pub(crate) fn closing(mut self, closing: Closing) -> Self {
        self.closing.retain(|one| one.token != closing.token);
        self.closing.push(closing);
        self
    }

    /// These, without each code used, each account closed, and each account read, long before
    /// `now` whose account waits no more, and nobody waited for from a moment that is still to come:
    /// the clock was set back since, and waiting begins anew.
    #[must_use]
    pub(crate) fn pruned(mut self, now: u64) -> Self {
        let kept = &self.kept;
        let needed = |at: u64, token: &TokenHash| {
            at.saturating_add(KEPT_FOR) > now || kept.iter().any(|wait| &wait.token == token)
        };
        self.used.retain(|one| needed(one.at, &one.token));
        self.before.retain(|one| needed(one.at, &one.token));
        self.closing.retain(|one| needed(one.at, &one.token));
        for one in &mut self.settling {
            one.at = one.at.min(now);
        }
        self
    }

    /// These as they are written to [`File::Waiting`].
    pub(crate) fn written(&self) -> String {
        written(self)
    }

    /// What [`File::Waiting`] holds.
    ///
    /// # Errors
    ///
    /// [`Unreadable`] where the text is not that record, or one in another format.
    pub(crate) fn read(text: &str) -> Result<Self, Unreadable> {
        let waiting: Self = read(File::Waiting.name(), text)?;
        formatted(File::Waiting.name(), waiting.format, FORMAT)?;
        Ok(waiting)
    }
}

#[cfg(test)]
mod tests;
