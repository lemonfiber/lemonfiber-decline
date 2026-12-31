//! The record of who chose a password with their invitation.

use serde::{Deserialize, Serialize};

use super::decline::File;
use super::shape::{formatted, read, written};
use super::{TokenHash, Unreadable};

/// The shape of [`Claims`] this build reads and writes.
const FORMAT: u32 = 1;

/// Where a password was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ChosenAt {
    /// On the page this service serves.
    Page,
    /// Through the core, over the contract.
    Contract,
}

/// One invitation somebody chose a password with, or began to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Claim {
    /// The hash of the invitation's secret.
    pub(crate) token: TokenHash,
    /// The media server's identifier for the account.
    pub(crate) account: String,
    /// The name the account was made under.
    pub(crate) name: String,
    /// When, in seconds since the Unix epoch.
    pub(crate) at: u64,
    /// Where the password was chosen.
    pub(crate) by: ChosenAt,
    /// Whether it is finished: of one that is not, whether the password took is not known.
    pub(crate) finished: bool,
    /// Whether a device signed in with the password from before may still be. Said of a claim from
    /// the start where the media server leaves those sessions, until it is seen that they ended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) not_alone: bool,
}

/// Every claim, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Claims {
    /// The shape this file is written in; [`FORMAT`] for this build.
    format: u32,
    /// Every claim made.
    #[serde(rename = "claims")]
    pub(crate) made: Vec<Claim>,
    /// Each invitation whose password was set and did not stay, so that the media server may have
    /// it in its log that one was.
    #[serde(default)]
    undone: Vec<TokenHash>,
}

impl Default for Claims {
    fn default() -> Self {
        Self {
            format: FORMAT,
            made: Vec::new(),
            undone: Vec::new(),
        }
    }
}

impl Claims {
    /// The claim made with the invitation `token` opens, begun or finished.
    pub(crate) fn of(&self, token: &TokenHash) -> Option<&Claim> {
        self.made.iter().find(|one| &one.token == token)
    }

    /// These, with `claim` in place of the one its invitation had.
    #[must_use]
    pub(crate) fn with(self, claim: Claim) -> Self {
        let mut claims = self.without(&claim.token);
        claims.made.push(claim);
        claims
    }

    /// These, without the claim made with the invitation `token` opens.
    #[must_use]
    pub(crate) fn without(mut self, token: &TokenHash) -> Self {
        self.made.retain(|one| &one.token != token);
        self
    }

    /// These, without the claim made with the invitation `token` opens, whose password did not stay.
    #[must_use]
    pub(crate) fn undone(self, token: &TokenHash) -> Self {
        let mut claims = self.without(token);
        if !claims.was_undone(token) {
            claims.undone.push(token.clone());
        }
        claims
    }

    /// Whether a password was set with the invitation `token` opens and did not stay.
    pub(crate) fn was_undone(&self, token: &TokenHash) -> bool {
        self.undone.contains(token)
    }

    /// These as they are written to [`File::Claims`].
    #[must_use]
    pub(crate) fn written(&self) -> String {
        written(self)
    }

    /// The claims [`File::Claims`] holds.
    ///
    /// # Errors
    ///
    /// [`Unreadable`] where the text is not a record of claims, or one in another format.
    pub(crate) fn read(text: &str) -> Result<Self, Unreadable> {
        let claims: Self = read(File::Claims.name(), text)?;
        formatted(File::Claims.name(), claims.format, FORMAT)?;
        Ok(claims)
    }
}

#[cfg(test)]
mod tests;
