//! The calls the service makes to the media server, and nothing else.
//!
//! It reads an account, reads whether that account's password moved since the
//! invitation was issued, writes the account's policy back disabled, and removes an
//! account. It reads which accounts the server locked for wrong passwords, and writes the
//! policy of one back. Each call is made server-side for one account the core's table names
//! or the server itself locked; nothing a browser sends is passed through.

use lemonfiber_pinned::Https;
use serde_json::Value;

use crate::formats::decline::Key;
use crate::locking::{nobody, Entry, Locking, Not};

/// Who signs an account in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum By {
    /// The server itself, by the password it holds.
    Own,
    /// Another provider, by a password it holds and the server does not.
    Another,
    /// Nobody: no password opens the account. That is this service's own doing and no sign
    /// that anybody got in.
    Nobody,
}

impl By {
    /// Who the provider `named` stands for, one with no name being the server's own.
    pub(crate) fn named(named: &str) -> Self {
        if nobody(named) {
            Self::Nobody
        } else if named.is_empty() || named.eq_ignore_ascii_case(OWN_PROVIDER) {
            Self::Own
        } else {
            Self::Another
        }
    }
}

/// An account as the service needs it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Account {
    /// The identifier the server answered with, where it answered with one.
    pub(crate) id: Option<String>,
    /// The name somebody signs in to it with, where the server gave one.
    pub(crate) name: Option<String>,
    /// Who signs it in.
    pub(crate) signed_in_by: By,
    /// Whether anybody has ever signed in to it or used it.
    pub(crate) seen: bool,
    /// Whether it administers the server, which is never declined.
    pub(crate) administrator: bool,
    /// Whether it is already disabled.
    pub(crate) disabled: bool,
    /// Its policy, whole, to write back with one field changed.
    pub(crate) policy: Value,
}

/// The media server did not answer, or answered something that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Silent;

/// What the service asks of the media server.
pub(crate) trait Server {
    /// The account `id`, where the server holds one.
    async fn account(&self, id: &str) -> Result<Option<Account>, Silent>;

    /// Whether the account `id`'s password moved after `since`, in seconds since the
    /// Unix epoch: a claim, by the server's own record of it.
    async fn claimed_since(&self, id: &str, since: u64) -> Result<bool, Silent>;

    /// Write `policy` back for the account `id`, with `IsDisabled` set.
    async fn disable(&self, id: &str, policy: Value) -> Result<(), Silent>;

    /// Remove the account `id`.
    async fn remove(&self, id: &str) -> Result<(), Silent>;
}

/// The media server over pinned TLS, with the key minted for this service.
pub(crate) struct Jellyfin {
    /// Where the server answers on the network the two share: its internal TLS port.
    pub(crate) base: Https,
    /// The key minted for this service alone.
    pub(crate) key: Key,
    /// The client every call is made with.
    pub(crate) client: reqwest::Client,
}

/// What the server calls a password being set on an account, or taken off it.
const PASSWORD_MOVED: &str = "UserPasswordChanged";

/// What the server calls an account it switched off itself for wrong passwords.
const LOCKED_OUT: &str = "UserLockedOut";

/// The id of the provider Jellyfin itself signs its accounts in by.
const OWN_PROVIDER: &str = "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider";

impl Jellyfin {
    /// The header every call carries: the one scheme every supported line accepts.
    fn authorisation(&self) -> String {
        format!(
            "MediaBrowser Client=\"lemonfiber-decline\", Device=\"lemonfiber-decline\", \
             DeviceId=\"lemonfiber-decline\", Version=\"{}\", Token=\"{}\"",
            env!("CARGO_PKG_VERSION"),
            self.key.reveal()
        )
    }

    /// The address of `path` under the server's, which keeps its scheme, host and port.
    fn at(&self, path: &str) -> Result<reqwest::Url, Silent> {
        self.base
            .joined(path)
            .map(|joined| joined.as_url().clone())
            .ok_or(Silent)
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Option<Value>, Not> {
        let answer = self
            .client
            .get(self.at(path)?)
            .query(query)
            .header("Authorization", self.authorisation())
            .send()
            .await
            .map_err(|_| Not::Answered)?;
        if answer.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !answer.status().is_success() {
            return Err(Not::Given);
        }
        answer.json().await.map(Some).map_err(|_| Not::Given)
    }

    /// The account `id`, and why there is none to read where there is not.
    async fn read(&self, id: &str) -> Result<Option<Account>, Not> {
        let Some(user) = self.get(&format!("/Users/{id}"), &[]).await? else {
            return Ok(None);
        };
        account(&user).map(Some).ok_or(Not::Given)
    }
}

impl From<Not> for Silent {
    fn from(_: Not) -> Self {
        Self
    }
}

impl From<Silent> for Not {
    fn from(Silent: Silent) -> Self {
        Self::Answered
    }
}

impl Server for Jellyfin {
    async fn account(&self, id: &str) -> Result<Option<Account>, Silent> {
        Ok(self.read(id).await?)
    }

    async fn claimed_since(&self, id: &str, since: u64) -> Result<bool, Silent> {
        let from = iso(since);
        let entries = self
            .get("/System/ActivityLog/Entries", &[("minDate", from.as_str())])
            .await?
            .ok_or(Silent)?;
        claimed(&entries, id, since).ok_or(Silent)
    }

    async fn disable(&self, id: &str, policy: Value) -> Result<(), Silent> {
        Ok(self.rewrite(id, disabled(policy)).await?)
    }

    async fn remove(&self, id: &str) -> Result<(), Silent> {
        let answer = self
            .client
            .delete(self.at(&format!("/Users/{id}"))?)
            .header("Authorization", self.authorisation())
            .send()
            .await
            .map_err(|_| Silent)?;
        Ok(succeeded(&answer)?)
    }
}

impl Locking for Jellyfin {
    async fn locked_since(&self, since: u64) -> Result<Vec<Result<Entry, Option<u64>>>, Not> {
        let from = iso(since);
        let asked = [("type", LOCKED_OUT), ("minDate", from.as_str())];
        let entries = self
            .get("/System/ActivityLog/Entries", &asked)
            .await?
            .ok_or(Not::Given)?;
        locked(&entries).ok_or(Not::Given)
    }

    async fn account_of(&self, id: &str) -> Result<Option<Account>, Not> {
        self.read(id).await
    }

    async fn shut(&self) -> Result<Vec<Account>, Not> {
        let users = self.get("/Users", &[]).await?.ok_or(Not::Given)?;
        let users = users.as_array().ok_or(Not::Given)?;
        let shut = |one: &Account| one.signed_in_by == By::Nobody;
        Ok(users.iter().filter_map(account).filter(shut).collect())
    }

    async fn rewrite(&self, id: &str, policy: Value) -> Result<(), Not> {
        let answer = self
            .client
            .post(self.at(&format!("/Users/{id}/Policy"))?)
            .header("Authorization", self.authorisation())
            .json(&policy)
            .send()
            .await
            .map_err(|_| Not::Answered)?;
        succeeded(&answer)
    }
}

/// Whether the server took a write.
fn succeeded(answer: &reqwest::Response) -> Result<(), Not> {
    if answer.status().is_success() {
        Ok(())
    } else {
        Err(Not::Given)
    }
}

/// The account a `/Users/{id}` answer describes.
fn account(user: &Value) -> Option<Account> {
    let policy = user.get("Policy")?.clone();
    let dated = |field: &str| {
        user.get(field)
            .and_then(Value::as_str)
            .is_some_and(|date| !date.is_empty())
    };
    Some(Account {
        id: user.get("Id").and_then(Value::as_str).map(str::to_owned),
        name: user.get("Name").and_then(Value::as_str).map(str::to_owned),
        signed_in_by: policy
            .get("AuthenticationProviderId")
            .and_then(Value::as_str)
            .map_or(By::Own, By::named),
        seen: dated("LastLoginDate") || dated("LastActivityDate"),
        administrator: policy.get("IsAdministrator")?.as_bool()?,
        disabled: policy
            .get("IsDisabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        policy,
    })
}

/// Whether `entries` record the account `id`'s password moving after `since`, or nothing
/// where they hold no list of entries.
///
/// A password moving on the account at a time that cannot be read counts as a claim:
/// the server was asked only for entries since `since`, and an account is never taken
/// for unclaimed on doubt.
fn claimed(entries: &Value, id: &str, since: u64) -> Option<bool> {
    let items = entries.get("Items").and_then(Value::as_array)?;
    Some(items.iter().any(|entry| {
        entry.get("Type").and_then(Value::as_str) == Some(PASSWORD_MOVED)
            && entry.get("UserId").and_then(Value::as_str).map(normalised) == Some(normalised(id))
            && entry
                .get("Date")
                .and_then(Value::as_str)
                .and_then(seconds)
                .is_none_or(|at| at > since)
    }))
}

/// Every entry of an account the server locked, or nothing where they hold no list of
/// entries. One that cannot be read whole stands as the server's number for it, where that
/// can be read: a lock is never passed over unsaid.
fn locked(entries: &Value) -> Option<Vec<Result<Entry, Option<u64>>>> {
    entries
        .get("Items")
        .and_then(Value::as_array)?
        .iter()
        .filter(|entry| entry.get("Type").and_then(Value::as_str) == Some(LOCKED_OUT))
        .map(|entry| {
            let number = entry.get("Id").and_then(Value::as_u64);
            let whole = || {
                Some(Entry {
                    number: number?,
                    account: normalised(entry.get("UserId").and_then(Value::as_str)?),
                    at: seconds(entry.get("Date").and_then(Value::as_str)?)?,
                })
            };
            whole().ok_or(number)
        })
        .map(Some)
        .collect()
}

/// An account identifier without the hyphens one form of it carries.
pub(crate) fn normalised(id: &str) -> String {
    id.replace('-', "").to_ascii_lowercase()
}

/// `policy` with `IsDisabled` set and every other field as it was.
fn disabled(mut policy: Value) -> Value {
    if let Some(fields) = policy.as_object_mut() {
        fields.insert("IsDisabled".to_owned(), Value::Bool(true));
    }
    policy
}

/// `seconds` since the Unix epoch as the server takes a date, in RFC 3339.
pub(crate) fn iso(seconds: u64) -> String {
    i64::try_from(seconds)
        .ok()
        .and_then(|at| jiff::Timestamp::from_second(at).ok())
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .to_string()
}

/// The seconds since the Unix epoch a server date names, to the second.
fn seconds(date: &str) -> Option<u64> {
    let at: jiff::Timestamp = date.parse().ok()?;
    u64::try_from(at.as_second()).ok()
}

#[cfg(test)]
mod tests;
