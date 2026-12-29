//! The record of the accounts whose invitation is open, and of every one-time code used.

use serde::{Deserialize, Serialize};

use super::decline::File;
use super::shape::{formatted, read, written};
use super::{TokenHash, Unreadable};
use crate::media::normalised;

/// The shape of [`Waiting`] this build reads and writes.
const FORMAT: u32 = 1;

/// How long the use of a one-time code is kept, in seconds: thirty days.
const KEPT_FOR: u64 = 30 * 24 * 60 * 60;

/// A one-time code that stopped opening its account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ended {
    /// When its use was seen, in seconds since the Unix epoch.
    pub(crate) at: u64,
    /// What signed the account in until then, where the media server has it that way.
    pub(crate) provider: Option<String>,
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
    /// Whether wrong passwords are known to lock nothing: written after the account is.
    pub(crate) opened: bool,
    /// The one-time code that was used, where one was.
    pub(crate) ended: Option<Ended>,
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

/// Every account that waits for its person, and every one-time code used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Waiting {
    /// The shape this file is written in; [`FORMAT`] for this build.
    format: u32,
    /// Every account that waits.
    pub(crate) kept: Vec<Wait>,
    /// Every one-time code used, oldest first.
    pub(crate) used: Vec<Used>,
}

impl Default for Waiting {
    fn default() -> Self {
        Self {
            format: FORMAT,
            kept: Vec::new(),
            used: Vec::new(),
        }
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

    /// These, `wait` in place of what was kept of its account, and the use of its code noted.
    #[must_use]
    pub(crate) fn with(mut self, wait: Wait) -> Self {
        let account = normalised(&wait.account);
        self.kept.retain(|one| normalised(&one.account) != account);
        if let Some(ended) = wait.ended.as_ref().filter(|_| !self.was_used(&wait.token)) {
            self.used.push(Used {
                token: wait.token.clone(),
                account: wait.account.clone(),
                at: ended.at,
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

    /// These, without each code used long before `now` whose account waits no more.
    #[must_use]
    pub(crate) fn pruned(mut self, now: u64) -> Self {
        let kept = &self.kept;
        self.used.retain(|one| {
            one.at.saturating_add(KEPT_FOR) > now || kept.iter().any(|wait| wait.token == one.token)
        });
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
