//! The record of the accounts switched off to end every session of them, and not seen to be on
//! again since.

use serde::{Deserialize, Serialize};

use super::decline::File;
use super::shape::{formatted, read, written};
use super::Unreadable;
use crate::media::normalised;

/// The shape of [`Endings`] this build reads and writes.
const FORMAT: u32 = 1;

/// One account that is switched off, or about to be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ending {
    /// The media server's identifier for the account.
    pub(crate) account: String,
    /// The account's name, where the server gave one.
    pub(crate) name: Option<String>,
    /// When it was written down, in seconds since the Unix epoch: before the account was.
    pub(crate) at: u64,
    /// Whether it was seen switched off once whoever did it had stopped, so it stays that way.
    pub(crate) left: bool,
}

/// Every one of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Endings {
    /// The shape this file is written in; [`FORMAT`] for this build.
    format: u32,
    /// Each account.
    pub(crate) accounts: Vec<Ending>,
}

impl Default for Endings {
    fn default() -> Self {
        Self {
            format: FORMAT,
            accounts: Vec::new(),
        }
    }
}

impl Endings {
    /// These, with `ending` in place of what they had of its account.
    #[must_use]
    pub(crate) fn with(self, ending: Ending) -> Self {
        let mut endings = self.without(&ending.account);
        endings.accounts.push(ending);
        endings
    }

    /// These, without `account`: it is on again, or gone.
    #[must_use]
    pub(crate) fn without(mut self, account: &str) -> Self {
        self.accounts
            .retain(|one| normalised(&one.account) != normalised(account));
        self
    }

    /// These, with `account` seen switched off and nobody left to switch it on.
    #[must_use]
    pub(crate) fn left(mut self, account: &str) -> Self {
        for one in &mut self.accounts {
            if normalised(&one.account) == normalised(account) {
                one.left = true;
            }
        }
        self
    }

    /// These as they are written to [`File::Endings`].
    #[must_use]
    pub(crate) fn written(&self) -> String {
        written(self)
    }

    /// What [`File::Endings`] holds.
    ///
    /// # Errors
    ///
    /// [`Unreadable`] where the text is not such a record, or one in another format.
    pub(crate) fn read(text: &str) -> Result<Self, Unreadable> {
        let endings: Self = read(File::Endings.name(), text)?;
        formatted(File::Endings.name(), endings.format, FORMAT)?;
        Ok(endings)
    }
}

#[cfg(test)]
mod tests {
    use super::{Ending, Endings};

    fn ending(account: &str) -> Ending {
        Ending {
            account: account.to_owned(),
            name: Some("ana".to_owned()),
            at: 100,
            left: false,
        }
    }

    #[test]
    fn an_account_is_on_it_once_however_its_id_is_written() {
        let endings = Endings::default()
            .with(ending("AB-cd"))
            .with(ending("other"))
            .with(ending("abcd"));
        assert_eq!(endings.accounts.len(), 2);

        let left = endings.left("ab-CD");
        let of = |account: &str| left.accounts.iter().find(|one| one.account == account);
        assert_eq!(of("abcd").map(|one| one.left), Some(true));
        assert_eq!(of("other").map(|one| one.left), Some(false));
        assert_eq!(left.without("AB-CD").accounts, [ending("other")]);
    }

    #[test]
    fn it_reads_what_it_wrote_and_nothing_else() {
        let endings = Endings::default().with(ending("known"));
        assert_eq!(Endings::read(&endings.written()), Ok(endings.clone()));

        let newer = endings.written().replace("\"format\": 1", "\"format\": 2");
        assert!(Endings::read(&newer).is_err());
        assert!(Endings::read("[]").is_err());
    }
}
