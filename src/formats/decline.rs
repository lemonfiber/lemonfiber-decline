//! What the core and the decline service hand each other.
//!
//! Nine files, in the service's configuration directory:
//!
//! - [`File::Table`], the invitations it may act on, as the core applies them over
//!   `invite.decline`. A token is held only as its hash.
//! - [`File::Key`], the one Jellyfin API key minted for it, as the core hands it over
//!   `invite.decline`.
//! - [`File::Pins`], the SHA-256 of each certificate the media server's internal TLS
//!   port may present, the only ones the service accepts there, handed beside the key.
//! - [`File::Refusals`], what it declined, which the core reads over `invite.decline`
//!   and reports each as the invitation's standing.
//! - [`File::Lapses`], what it took back when an invitation's window closed, which the
//!   core reads over `invite.decline` and reports each as `expired`.
//! - [`File::Claims`], who chose a password with their invitation, or began to.
//! - [`File::Waiting`], the accounts whose invitation is open, with what was set aside of
//!   each, and every one-time code somebody signed in with.
//! - [`File::Server`], which media server it acts on, as the core hands it with the key.
//! - [`File::Locks`], each account the media server locked for wrong passwords, and
//!   whether it was let in again.
//!
//! Every file is written by the service alone, owner-only.

use serde::{Deserialize, Serialize};

pub use super::TokenHash;
use super::Unreadable;
use super::shape::written;

/// The files in the decline service's configuration directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum File {
    /// The invitations the service may act on.
    Table,
    /// The Jellyfin API key minted for it alone.
    Key,
    /// The certificates the media server's internal TLS port may present, as [`Pins`].
    Pins,
    /// What it declined.
    Refusals,
    /// What it took back when an invitation's window closed.
    Lapses,
    /// Who chose a password with their invitation.
    Claims,
    /// The accounts the media server locked for wrong passwords, and what came of each.
    Locks,
    /// The accounts whose invitation is open, and the one-time codes used.
    Waiting,
    /// The media server it acts on.
    Server,
}

impl File {
    /// The file's name in the configuration directory.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Table => "invitations.json",
            Self::Key => "jellyfin.key",
            Self::Pins => super::pins::FILE,
            Self::Refusals => "refusals.json",
            Self::Lapses => "lapses.json",
            Self::Claims => "claims.json",
            Self::Locks => "locks.json",
            Self::Waiting => "waiting.json",
            Self::Server => "server.json",
        }
    }
}

/// The shape of [`Refusals`] and [`Lapses`] this build reads and writes. A file in another
/// shape is refused rather than read as far as it happens to agree.
pub const FORMAT: u32 = 1;

/// The shape of [`Table`] this build reads and writes.
pub const TABLE_FORMAT: u32 = 2;

/// The fewest characters a chosen password may have, whatever the core asks for.
pub const LEAST: u32 = 12;

/// One invitation the service may decline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invitation {
    /// The hash of its secret.
    pub token: TokenHash,
    /// The media server's identifier for its account.
    pub account: String,
    /// The name the account was made under, which the page names.
    pub name: String,
    /// When it was issued, in seconds since the Unix epoch. A password change on the
    /// account after this is a claim.
    pub issued: u64,
    /// When it lapses, in seconds since the Unix epoch.
    pub lapses: u64,
    /// The password the account holds until somebody chooses one, which only the invitation's
    /// secret opens; none, or an empty one, where the core brought none, and then the invitation
    /// can only be declined.
    pub sealed: Option<String>,
    /// Whether that password is a one-time code.
    pub code: bool,
    /// Whether the account was there before an invitation, so it is switched off where this one
    /// lapses and never removed. A table that does not say is one of accounts to keep.
    #[serde(default = "unsaid")]
    pub keep: bool,
}

/// Whether an account a table says nothing of is kept.
const fn unsaid() -> bool {
    true
}

impl Invitation {
    /// Whether it is still open at `now`, in seconds since the Unix epoch.
    #[must_use]
    pub fn open_at(&self, now: u64) -> bool {
        now < self.lapses
    }

    /// Whether a password can be chosen with it: it came with the one its account holds.
    #[must_use]
    pub fn takes_a_password(&self) -> bool {
        self.sealed
            .as_ref()
            .is_some_and(|sealed| !sealed.is_empty())
    }
}

/// The invitations the service may act on, as the core writes them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    /// The shape this file is written in; [`TABLE_FORMAT`] for this build.
    format: u32,
    /// The fewest characters a chosen password may have.
    pub least: u32,
    /// Every invitation, open or lapsed.
    pub invitations: Vec<Invitation>,
}

impl Default for Table {
    fn default() -> Self {
        Self::of(LEAST, Vec::new())
    }
}

impl Table {
    /// A table holding `invitations`, whose chosen passwords have `least` characters or more,
    /// and never fewer than [`LEAST`].
    #[must_use]
    pub fn of(least: u32, invitations: Vec<Invitation>) -> Self {
        Self {
            format: TABLE_FORMAT,
            least: least.max(LEAST),
            invitations,
        }
    }

    /// The invitation the secret of `token` opens, if the table holds one.
    #[must_use]
    pub fn find(&self, token: &TokenHash) -> Option<&Invitation> {
        self.invitations.iter().find(|one| &one.token == token)
    }

    /// The table as it is written to [`File::Table`].
    #[must_use]
    pub fn written(&self) -> String {
        written(self)
    }

    /// The table [`File::Table`] holds.
    ///
    /// # Errors
    ///
    /// [`Unreadable`] where the text is not a table, or a table in another format.
    pub fn read(text: &str) -> Result<Self, Unreadable> {
        let table: Self = read(File::Table, text)?;
        super::shape::formatted(File::Table.name(), table.format, TABLE_FORMAT)?;
        Ok(Self::of(table.least, table.invitations))
    }
}

/// One invitation the service declined.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    /// The hash of the token it was declined with.
    pub token: TokenHash,
    /// The account it disabled.
    pub account: String,
    /// When, in seconds since the Unix epoch.
    pub at: u64,
}

/// What the service declined, as it records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusals {
    /// The shape this file is written in; [`FORMAT`] for this build.
    pub format: u32,
    /// Every refusal, oldest first.
    pub refusals: Vec<Refusal>,
}

impl Default for Refusals {
    fn default() -> Self {
        Self {
            format: FORMAT,
            refusals: Vec::new(),
        }
    }
}

impl Refusals {
    /// The refusal of the invitation `token` declines, if it was declined.
    #[must_use]
    pub fn of(&self, token: &TokenHash) -> Option<&Refusal> {
        self.refusals.iter().find(|one| &one.token == token)
    }

    /// These refusals and `refusal`, which an invitation already declined does not
    /// add to: a second refusal records nothing.
    #[must_use]
    pub fn with(mut self, refusal: Refusal) -> Self {
        if self.of(&refusal.token).is_none() {
            self.refusals.push(refusal);
        }
        self
    }

    /// The refusals as they are written to [`File::Refusals`].
    #[must_use]
    pub fn written(&self) -> String {
        written(self)
    }

    /// The refusals [`File::Refusals`] holds.
    ///
    /// # Errors
    ///
    /// [`Unreadable`] where the text is not a record of refusals, or one in another
    /// format.
    pub fn read(text: &str) -> Result<Self, Unreadable> {
        let refusals: Self = read(File::Refusals, text)?;
        formatted(File::Refusals, refusals.format)?;
        Ok(refusals)
    }
}

/// What the service did with one invitation whose window had closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// Nobody was ever seen in the account, and every guard held: it was removed.
    Removed,
    /// Somebody had been in it, or a guard did not hold: it was switched off and kept.
    SwitchedOff,
    /// It was left as it was, for this reason.
    Left(Left),
}

/// Why the service left an account as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Left {
    /// Somebody had set a password on it since the invitation was issued.
    Claimed,
    /// It administers the server.
    Administrator,
    /// It was already switched off.
    Disabled,
    /// The server no longer held it.
    Gone,
    /// The table no longer named it under the same issue time: the core offered it
    /// again.
    Reoffered,
    /// The server answered for an account other than the one asked for.
    Unmatched,
}

/// One invitation the service took back, or looked at and left, when its window
/// closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lapse {
    /// The hash of the invitation's decline token.
    pub token: TokenHash,
    /// The account it was made for.
    pub account: String,
    /// The name the account was made under, so the core can still name a removed one.
    pub name: String,
    /// When the invitation was issued, in seconds since the Unix epoch.
    pub issued: u64,
    /// When the service acted, in seconds since the Unix epoch.
    pub at: u64,
    /// What it did.
    pub outcome: Outcome,
}

/// What the service did with invitations whose window closed, as it records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lapses {
    /// The shape this file is written in; [`FORMAT`] for this build.
    pub format: u32,
    /// Every lapse, oldest first.
    pub lapses: Vec<Lapse>,
}

impl Default for Lapses {
    fn default() -> Self {
        Self {
            format: FORMAT,
            lapses: Vec::new(),
        }
    }
}

impl Lapses {
    /// What was done with the invitation `token` declines, if anything was.
    #[must_use]
    pub fn of(&self, token: &TokenHash) -> Option<&Lapse> {
        self.lapses.iter().find(|one| &one.token == token)
    }

    /// These lapses and `lapse`, which an invitation already recorded does not add
    /// to: an invitation is taken back once.
    #[must_use]
    pub fn with(mut self, lapse: Lapse) -> Self {
        if self.of(&lapse.token).is_none() {
            self.lapses.push(lapse);
        }
        self
    }

    /// The lapses as they are written to [`File::Lapses`].
    #[must_use]
    pub fn written(&self) -> String {
        written(self)
    }

    /// The lapses [`File::Lapses`] holds.
    ///
    /// # Errors
    ///
    /// [`Unreadable`] where the text is not a record of lapses, or one in another
    /// format.
    pub fn read(text: &str) -> Result<Self, Unreadable> {
        let lapses: Self = read(File::Lapses, text)?;
        formatted(File::Lapses, lapses.format)?;
        Ok(lapses)
    }
}

/// The Jellyfin API key minted for the decline service alone.
///
/// Its `Debug` withholds it, so a key carried in a value that is logged is not
/// logged with it.
#[derive(Clone)]
pub struct Key(String);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(withheld)")
    }
}

impl Key {
    /// The key `text` holds, a line ending and surrounding space aside.
    ///
    /// # Errors
    ///
    /// [`Unreadable`] where it holds nothing, or more than one word.
    pub fn read(text: &str) -> Result<Self, Unreadable> {
        let key = text.trim();
        if key.is_empty() {
            return Err(super::shape::unreadable(
                File::Key.name(),
                "it holds no key",
            ));
        }
        if key.split_whitespace().nth(1).is_some() {
            return Err(super::shape::unreadable(
                File::Key.name(),
                "it holds more than one word",
            ));
        }
        Ok(Self(key.to_owned()))
    }

    /// The key as it is written to [`File::Key`].
    #[must_use]
    pub fn written(&self) -> String {
        format!("{}\n", self.0)
    }

    /// The key itself, for the one header it is sent in.
    #[must_use]
    pub fn reveal(&self) -> &str {
        &self.0
    }

    /// The key's SHA-256, in lowercase hexadecimal: what the service says it holds,
    /// and what the core compares against the key it wrote before revoking the old one.
    #[must_use]
    pub fn fingerprint(&self) -> String {
        TokenHash::of(&self.0).as_str().to_owned()
    }
}

/// `text` read as the shape `file` should hold.
fn read<T: serde::de::DeserializeOwned>(file: File, text: &str) -> Result<T, Unreadable> {
    super::shape::read(file.name(), text)
}

/// Whether `format` is the one this build reads.
fn formatted(file: File, format: u32) -> Result<(), Unreadable> {
    super::shape::formatted(file.name(), format, FORMAT)
}

#[cfg(test)]
mod tests;
