//! The calls the service makes to the media server, and nothing else.
//!
//! With the key it holds it reads an account, reads whether that account's password moved since
//! the invitation was issued, writes the account's policy back, and removes an account. It
//! reads which accounts the server locked for wrong passwords. As the person, with the
//! password the account has, it signs in, sets the password they chose and signs out. Each
//! call is made server-side for one account the core's table names or the server itself
//! locked; nothing a browser sends is passed through but the password it chose.

use lemonfiber_pinned::Https;
use reqwest::StatusCode;
use serde_json::Value;

use crate::claiming::{Person, SignedIn};
use crate::formats::decline::Key;
use crate::formats::server::Dialect;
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
        } else if named.is_empty()
            || OWN_PROVIDERS
                .iter()
                .any(|own| named.eq_ignore_ascii_case(own))
        {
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
    /// When somebody was last in it, by the later of its last sign-in and its last activity, in
    /// seconds since the Unix epoch: far ahead where a moment cannot be read. One line of
    /// Jellyfin names a sign-in in its last activity alone.
    pub(crate) last_in: Option<u64>,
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
    /// Unix epoch: a claim, by the server's own record of it. Where that record no longer
    /// reaches back to `since`, or names a password that moved and not whose, it does not say.
    async fn claimed_since(&self, id: &str, since: u64) -> Result<bool, Not>;

    /// Whether the server's log says on which account a password moved, so that it can say of
    /// one at all whether it was claimed.
    fn logs_by_account(&self) -> bool;

    /// Write `policy` back for the account `id`, with `IsDisabled` set.
    async fn disable(&self, id: &str, policy: Value) -> Result<(), Silent>;

    /// Remove the account `id`.
    async fn remove(&self, id: &str) -> Result<(), Silent>;
}

/// The media server over pinned TLS, with the key minted for this service.
pub(crate) struct MediaServer {
    /// The API it answers in.
    pub(crate) dialect: Dialect,
    /// Where the server answers on the network the two share: its internal TLS port.
    pub(crate) base: Https,
    /// The key minted for this service alone.
    pub(crate) key: Key,
    /// The client every call is made with.
    pub(crate) client: reqwest::Client,
}

/// Where the server answers with its log.
const LOG: &str = "/System/ActivityLog/Entries";

/// How many entries of the server's log are asked for at once.
const PAGE: usize = 500;

/// How many times it is asked for more of them before the log counts as one that cannot be
/// read whole.
const PAGES: usize = 200;

/// What the server calls a password being set on an account, or taken off it.
const PASSWORD_MOVED: &str = "UserPasswordChanged";

/// What Emby calls a password being set on an account, without saying which.
const SOMEBODYS_MOVED: &str = "user.passwordchanged";

/// What the server calls an account it switched off itself for wrong passwords.
const LOCKED_OUT: &str = "UserLockedOut";

/// The id of the provider each media server itself signs its accounts in by.
const OWN_PROVIDERS: [&str; 2] = [
    "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider",
    "Emby.Server.Implementations.Library.DefaultAuthenticationProvider",
];

/// The header Emby reads who is signing in from.
const EMBY_SIGNING_IN: &str = "X-Emby-Authorization";

/// The header Emby reads a session's token from.
const EMBY_TOKEN: &str = "X-Emby-Token";

/// What the service calls itself where it signs in as somebody.
const AS_THE_PERSON: &str = "lemonfiber-invitation";

impl MediaServer {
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
        if answer.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        succeeded(&answer)?;
        answer.json().await.map(Some).map_err(|_| Not::Given)
    }

    /// `limit` entries of the server's log `asked` for, newest first, from the one numbered
    /// `start` on, and how many there are in all.
    async fn page(
        &self,
        asked: &[(&str, &str)],
        start: usize,
        limit: usize,
    ) -> Result<(Vec<Value>, usize), Not> {
        let (start, limit) = (start.to_string(), limit.to_string());
        let mut query = asked.to_vec();
        query.extend([("startIndex", start.as_str()), ("limit", limit.as_str())]);
        let mut page = self.get(LOG, &query).await?.ok_or(Not::Given)?;
        let total = page.get("TotalRecordCount").and_then(Value::as_u64);
        let total = total.and_then(|total| usize::try_from(total).ok());
        match (page.get_mut("Items").map(Value::take), total) {
            (Some(Value::Array(items)), Some(total)) => Ok((items, total)),
            _ => Err(Not::Given),
        }
    }

    /// Every entry of the kind `kind` in what of the server's log is `asked` for: it gives a
    /// hundred entries at a time where no number is named, and says nothing of the rest. Not
    /// every line of server heeds a kind it is asked for, so the others are let go page by page.
    async fn logged(&self, kind: &str, asked: &[(&str, &str)]) -> Result<Vec<Value>, Not> {
        let (mut read, mut entries) = (0, Vec::new());
        for _ in 0..PAGES {
            let (items, total) = self.page(asked, read, PAGE).await?;
            let none = items.is_empty();
            read += items.len();
            entries.extend(items.into_iter().filter(|entry| is(entry, kind)));
            if read >= total {
                return Ok(entries);
            }
            if none {
                break;
            }
        }
        Err(Not::Given)
    }

    /// Whether the server's log still holds an entry from before `since`. It is cut at its old
    /// end alone, so where it does, nothing since then was cut from it.
    async fn log_reaches_before(&self, since: u64) -> Result<bool, Not> {
        let (_, total) = self.page(&[], 0, 1).await?;
        let Some(last) = total.checked_sub(1) else {
            return Ok(false);
        };
        let (oldest, _) = self.page(&[], last, 1).await?;
        Ok(oldest.last().and_then(dated).is_some_and(|at| at < since))
    }

    /// `body` posted to `path` as somebody signed in with `token`, or as nobody yet.
    fn as_the_person(
        &self,
        path: &str,
        token: Option<&str>,
        body: &Value,
    ) -> Result<reqwest::RequestBuilder, Not> {
        let asked = self.client.post(self.at(path)?).json(body);
        let version = env!("CARGO_PKG_VERSION");
        let named = format!(
            "Client=\"{AS_THE_PERSON}\", Device=\"{AS_THE_PERSON}\", \
             DeviceId=\"{AS_THE_PERSON}\", Version=\"{version}\""
        );
        Ok(match (self.dialect, token) {
            (Dialect::Jellyfin, None) => {
                asked.header("Authorization", format!("MediaBrowser {named}"))
            }
            (Dialect::Jellyfin, Some(token)) => asked.header(
                "Authorization",
                format!("MediaBrowser {named}, Token=\"{token}\""),
            ),
            (Dialect::Emby, None) => asked.header(EMBY_SIGNING_IN, format!("Emby {named}")),
            (Dialect::Emby, Some(token)) => asked
                .header(EMBY_SIGNING_IN, format!("Emby {named}"))
                .header(EMBY_TOKEN, token),
        })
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

impl Server for MediaServer {
    async fn account(&self, id: &str) -> Result<Option<Account>, Silent> {
        Ok(self.read(id).await?)
    }

    async fn claimed_since(&self, id: &str, since: u64) -> Result<bool, Not> {
        let from = iso(since);
        if self.logs_by_account() {
            let asked = [("hasUserId", "true"), ("minDate", from.as_str())];
            if claimed(&self.logged(PASSWORD_MOVED, &asked).await?, id, since) {
                return Ok(true);
            }
        } else if somebodys_moved(
            &self.logged(SOMEBODYS_MOVED, &[("minDate", &from)]).await?,
            since,
        ) {
            return Err(Not::Given);
        }
        if self.log_reaches_before(since).await? {
            Ok(false)
        } else {
            Err(Not::Given)
        }
    }

    fn logs_by_account(&self) -> bool {
        self.dialect == Dialect::Jellyfin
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

impl Person for MediaServer {
    async fn sign_in(&self, name: &str, password: &str) -> Result<Option<SignedIn>, Not> {
        let who = serde_json::json!({ "Username": name, "Pw": password });
        let answer = self
            .as_the_person("/Users/AuthenticateByName", None, &who)?
            .send()
            .await
            .map_err(|_| Not::Answered)?;
        if answer.status() == StatusCode::UNAUTHORIZED {
            return Ok(None);
        }
        succeeded(&answer)?;
        let opened: Value = answer.json().await.map_err(|_| Not::Given)?;
        let said = |at: &str| {
            opened
                .pointer(at)
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        match (said("/User/Id"), said("/AccessToken")) {
            (Some(account), Some(token)) => Ok(Some(SignedIn { account, token })),
            _ => Err(Not::Given),
        }
    }

    async fn choose(&self, signed: &SignedIn, current: &str, chosen: &str) -> Result<(), Not> {
        let path = format!("/Users/{}/Password", signed.account);
        let words = serde_json::json!({ "CurrentPw": current, "NewPw": chosen });
        let answer = self
            .as_the_person(&path, Some(&signed.token), &words)?
            .send()
            .await
            .map_err(|_| Not::Answered)?;
        succeeded(&answer)
    }

    async fn sign_out(&self, signed: SignedIn) -> Result<(), Not> {
        let answer = self
            .as_the_person("/Sessions/Logout", Some(&signed.token), &Value::Null)?
            .send()
            .await
            .map_err(|_| Not::Answered)?;
        succeeded(&answer)
    }
}

impl Locking for MediaServer {
    async fn locked_since(&self, since: u64) -> Result<Vec<Result<Entry, Option<u64>>>, Not> {
        let from = iso(since);
        let asked = [("type", LOCKED_OUT), ("minDate", from.as_str())];
        Ok(locked(&self.logged(LOCKED_OUT, &asked).await?))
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

/// Whether the server did what a call asked, and why not: a gateway's answer or one that it is
/// not ready stands for no answer, and one that it does not know the key for the key's.
fn succeeded(answer: &reqwest::Response) -> Result<(), Not> {
    match answer.status() {
        status if status.is_success() => Ok(()),
        StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT => {
            Err(Not::Answered)
        }
        StatusCode::UNAUTHORIZED => Err(Not::Keyed),
        _ => Err(Not::Given),
    }
}

/// The account a `/Users/{id}` answer describes.
fn account(user: &Value) -> Option<Account> {
    let policy = user.get("Policy")?.clone();
    let marked = |field: &str| {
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
        last_in: ["LastLoginDate", "LastActivityDate"]
            .into_iter()
            .filter(|field| marked(field))
            .map(|field| {
                let last = user.get(field).and_then(Value::as_str);
                last.and_then(seconds).unwrap_or(u64::MAX)
            })
            .max(),
        seen: marked("LastLoginDate") || marked("LastActivityDate"),
        administrator: policy.get("IsAdministrator")?.as_bool()?,
        disabled: policy
            .get("IsDisabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        policy,
    })
}

/// Whether `entries` record the account `id`'s password moving after `since`.
///
/// A password moving on the account at a time that cannot be read counts as a claim:
/// the server was asked only for entries since `since`, and an account is never taken
/// for unclaimed on doubt.
fn claimed(entries: &[Value], id: &str, since: u64) -> bool {
    entries.iter().any(|entry| {
        entry.get("Type").and_then(Value::as_str) == Some(PASSWORD_MOVED)
            && entry.get("UserId").and_then(Value::as_str).map(normalised) == Some(normalised(id))
            && dated(entry).is_none_or(|at| at > since)
    })
}

/// Whether `entries` record any account's password moving after `since`, by a server that does
/// not say whose. One at a time that cannot be read counts.
fn somebodys_moved(entries: &[Value], since: u64) -> bool {
    entries
        .iter()
        .any(|entry| is(entry, SOMEBODYS_MOVED) && dated(entry).is_none_or(|at| at > since))
}

/// Whether `entry` is of the kind `kind`.
fn is(entry: &Value, kind: &str) -> bool {
    let said = entry.get("Type").and_then(Value::as_str);
    said.is_some_and(|said| said.eq_ignore_ascii_case(kind))
}

/// When the server wrote `entry` down, in seconds since the Unix epoch.
fn dated(entry: &Value) -> Option<u64> {
    seconds(entry.get("Date").and_then(Value::as_str)?)
}

/// Every one of `entries` of an account the server locked. One that cannot be read whole
/// stands as the server's number for it, where that can be read: a lock is never passed over
/// unsaid.
fn locked(entries: &[Value]) -> Vec<Result<Entry, Option<u64>>> {
    entries
        .iter()
        .filter(|entry| entry.get("Type").and_then(Value::as_str) == Some(LOCKED_OUT))
        .map(|entry| {
            let number = entry.get("Id").and_then(Value::as_u64);
            let whole = || {
                Some(Entry {
                    number: number?,
                    account: normalised(entry.get("UserId").and_then(Value::as_str)?),
                    at: dated(entry)?,
                })
            };
            whole().ok_or(number)
        })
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
