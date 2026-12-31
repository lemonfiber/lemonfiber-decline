//! Which media server the service acts on.

use serde::{Deserialize, Serialize};

use super::decline::File;
use super::shape::{formatted, read, written};
use super::Unreadable;
use crate::media::normalised;

/// The shape of [`ActsOn`] this build reads and writes.
const FORMAT: u32 = 1;

/// The API a media server answers in, which decides how a sign-in is ended and given back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Dialect {
    /// Jellyfin's.
    #[default]
    Jellyfin,
    /// Emby's.
    Emby,
}

impl Dialect {
    /// The one a media server's plugin calls `native`, where this build speaks it.
    pub(crate) fn named(native: &str) -> Option<Self> {
        match native {
            "jellyfin" => Some(Self::Jellyfin),
            "emby" => Some(Self::Emby),
            _ => None,
        }
    }

    /// What its plugin calls it.
    pub(crate) const fn native(self) -> &'static str {
        match self {
            Self::Jellyfin => "jellyfin",
            Self::Emby => "emby",
        }
    }
}

/// Whose locks may be taken over on the server acted on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Whose {
    /// Everybody's.
    Everybody,
    /// Those of these accounts alone, each by the media server's identifier.
    Named(Vec<String>),
}

impl Whose {
    /// Whether a lock of `account` is one of them.
    pub(crate) fn include(&self, account: &str) -> bool {
        match self {
            Self::Everybody => true,
            Self::Named(accounts) => {
                let account = normalised(account);
                accounts.iter().any(|one| normalised(one) == account)
            }
        }
    }
}

/// The media server the key held is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ActsOn {
    /// The shape this file is written in; [`FORMAT`] for this build.
    format: u32,
    /// The API it answers in.
    pub(crate) native: Dialect,
    /// The address of its internal TLS port.
    pub(crate) address: String,
    /// Whose locks may be taken over there, where the core said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) locks: Option<Whose>,
}

impl ActsOn {
    /// The server at `address` that answers in `native`.
    pub(crate) const fn at(native: Dialect, address: String) -> Self {
        Self {
            format: FORMAT,
            native,
            address,
            locks: None,
        }
    }

    /// This, where the locks of `locks` alone may be taken over.
    pub(crate) fn taking(self, locks: Option<Whose>) -> Self {
        Self { locks, ..self }
    }

    /// This as it is written to [`File::Server`].
    pub(crate) fn written(&self) -> String {
        written(self)
    }

    /// The server [`File::Server`] holds.
    ///
    /// # Errors
    ///
    /// [`Unreadable`] where the text names no server, or is in another format.
    pub(crate) fn read(text: &str) -> Result<Self, Unreadable> {
        let server: Self = read(File::Server.name(), text)?;
        formatted(File::Server.name(), server.format, FORMAT)?;
        Ok(server)
    }
}

#[cfg(test)]
mod tests;
