//! What the core hands the service over `invite.decline`, held in its configuration
//! directory: the media server it acts on, the key it acts with, the certificates that server
//! may present to it, and the table of invitations it may act on. A password the core brings
//! is chosen as one typed on the page is.
//!
//! Each is written whole, by renaming a written copy over it, so nothing ever reads half of
//! one, and readable by the service's own user alone. What it declined, what it took back as
//! each window closed, who chose a password, which one-time codes were used and which accounts
//! the media server locked are read back from the records it keeps beside them, without asking
//! the media server.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use lemonfiber_pinned::Https;
use lemonfiber_ports::service::{
    ActedOn, ClaimMade, ClaimedAt, Claiming, Claims as Made, CodeUsed, Declined, Declining,
    Failure, HoldAside, Invitations, KeyHeld, Lapsed, LeftBecause, LockStanding, LockUntold,
    LockedOut, LockedOuts, LocksOf, Reaching, TakenBack, UnreadLock,
};

use crate::claiming::Chosen;
use crate::formats::claim::{ChosenAt, Claim, Claims};
use crate::formats::decline::{
    File, Invitation, Key, Lapse, Lapses, Left, Outcome, Refusal, Refusals, Table, TokenHash, LEAST,
};
use crate::formats::ending::Endings;
use crate::formats::lock::{Lock, Locks, Standing, Untold};
use crate::formats::server::{ActsOn, Dialect, Whose};
use crate::formats::waiting::Waiting;
use crate::formats::{Pins, Unreadable};
use crate::locking::Short;
use crate::serving::{acted_on, claimed, media_server, read_first, Service};

/// The name the service gives itself in a failure.
const SERVICE: &str = "decline";

/// How many lower-case hexadecimal digits a token's SHA-256 is written in.
const HASH_DIGITS: usize = 64;

/// Who may read what it holds: the service's own user alone.
const OWNER_ONLY: u32 = 0o600;

/// The service as the core asks it.
pub(crate) struct Holding(pub(crate) Arc<Service>);

impl Holding {
    /// Where everything is held.
    fn config(&self) -> &Path {
        &self.0.settings.config
    }

    /// Write `text` to `file`, whole, where the caller holds the lock on what is recorded.
    async fn written(&self, file: File, text: &str) -> Result<(), Failure> {
        replaced(self.config(), file.name(), text)
            .await
            .map_err(|_| refused(&format!("{} could not be written", file.name())))
    }

    /// The key held taken away where `server` is another than the one acted on, or which that
    /// is cannot be read: no key is ever sent to a server it is not for.
    async fn moved_to(&self, server: &ActsOn) -> Result<(), Failure> {
        let named = |base: Https| base.to_string();
        let from = acted_on(&self.0.settings)
            .await
            .map(|(_, base)| named(base));
        if from == Https::parse(&server.address).map(named) {
            return Ok(());
        }
        match tokio::fs::remove_file(self.config().join(File::Key.name())).await {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(refused(
                "the key held for the media server before could not be taken away",
            )),
            _ => Ok(()),
        }
    }

    /// The accounts on a media server that lifts its own locks which stay switched off, since the
    /// ending of their sessions was cut off.
    ///
    /// # Errors
    ///
    /// That there is nothing to answer of such a server where there is none, or why the record
    /// cannot be read.
    async fn left_off(&self) -> Result<LockedOuts, Failure> {
        let endings = self.kept(File::Endings, Endings::read).await?;
        let left: Vec<LockedOut> = endings
            .accounts
            .iter()
            .filter(|one| one.left)
            .map(|one| LockedOut {
                account: one.account.clone(),
                name: one.name.clone(),
                administrator: false,
                at: one.at,
                until: one.at,
                standing: LockStanding::NotTold {
                    why: LockUntold::Unrecorded,
                },
                aside: None,
                refused_since: None,
            })
            .collect();
        if left.is_empty() {
            return Err(Failure::Unsupported {
                service: SERVICE.to_owned(),
                detail: "the media server lifts its own locks".to_owned(),
                behind: None,
            });
        }
        Ok(LockedOuts {
            locks: left,
            unlooked_since: None,
            unread: Vec::new(),
        })
    }

    /// The record `file` as `parse` reads it, an empty one where it is not there, or why it
    /// cannot be read.
    async fn kept<T: Default>(
        &self,
        file: File,
        parse: fn(&str) -> Result<T, Unreadable>,
    ) -> Result<T, Failure> {
        let text = kept_in(self.config(), file.name()).await;
        text.map_err(|_| unreadable(file))?
            .map_or_else(|| Ok(T::default()), |text| parse(&text))
            .map_err(|_| unreadable(file))
    }
}

/// What the file `name` in `config` holds, none where it is not there, or why it cannot
/// be read: a file that is there and cannot be read is never taken for one that is not.
///
/// # Errors
///
/// Why a file that is there could not be read.
pub(crate) async fn kept_in(config: &Path, name: &str) -> std::io::Result<Option<String>> {
    match tokio::fs::read_to_string(config.join(name)).await {
        Ok(text) => Ok(Some(text)),
        Err(missing) if missing.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[async_trait]
impl Declining for Holding {
    async fn hold(
        &self,
        key: &str,
        pins: &[String],
        server: Option<ActedOn>,
    ) -> Result<(), Failure> {
        let key = Key::read(key).map_err(|unreadable| refused(&unreadable.to_string()))?;
        let pins = Pins::of(pins).map_err(|unreadable| refused(&unreadable.to_string()))?;
        let server = server.map(acting_on).transpose()?;
        let _recording = self.0.recording.lock().await;
        if let Some(server) = server {
            self.moved_to(&server).await?;
            self.written(File::Server, &server.written()).await?;
        }
        self.written(File::Pins, &pins.written()).await?;
        self.written(File::Key, &key.written()).await
    }

    async fn held(&self) -> Result<Option<KeyHeld>, Failure> {
        let key = tokio::fs::read_to_string(self.config().join(File::Key.name())).await;
        let Some(key) = key.ok().and_then(|text| Key::read(&text).ok()) else {
            return Ok(None);
        };
        let pins = tokio::fs::read_to_string(self.config().join(File::Pins.name())).await;
        let pins = pins.ok().and_then(|text| Pins::read(&text).ok());
        let server = kept_in(self.config(), File::Server.name()).await;
        let server = server
            .ok()
            .flatten()
            .and_then(|text| ActsOn::read(&text).ok());
        Ok(Some(KeyHeld {
            key: key.fingerprint(),
            pins: pins.map(Vec::from).unwrap_or_default(),
            server: server.map(|server| ActedOn {
                native: server.native.native().to_owned(),
                address: server.address,
                locks: server.locks.map(|whose| match whose {
                    Whose::Everybody => LocksOf::Everybody,
                    Whose::Named(accounts) => LocksOf::Named { accounts },
                }),
            }),
        }))
    }

    async fn apply_invitations(&self, invitations: &Invitations) -> Result<(), Failure> {
        let table = table(invitations)?;
        let _recording = self.0.recording.lock().await;
        read_first(&self.0, &table)
            .await
            .map_err(|short| refused(untaken(short)))?;
        self.written(File::Table, &table.written()).await
    }

    async fn refusals(&self) -> Result<Vec<Declined>, Failure> {
        let refusals = self.kept(File::Refusals, Refusals::read).await?;
        Ok(refusals.refusals.iter().map(declined).collect())
    }

    async fn lapses(&self) -> Result<Vec<Lapsed>, Failure> {
        let lapses = self.kept(File::Lapses, Lapses::read).await?;
        Ok(lapses.lapses.iter().map(lapsed).collect())
    }

    async fn claim(&self, secret: &str, password: &str) -> Result<Claiming, Failure> {
        let words = (secret.to_owned(), password.to_owned());
        let came = claimed(self.0.clone(), ChosenAt::Contract, words).await;
        Ok(told(came, lemonfiber_decline::MINOR))
    }

    async fn claims(&self) -> Result<Made, Failure> {
        let claims = self.kept(File::Claims, Claims::read).await?;
        let waiting = self.kept(File::Waiting, Waiting::read).await?;
        Ok(Made {
            claims: claims.made.iter().map(made).collect(),
            codes: waiting
                .used
                .into_iter()
                .map(|used| CodeUsed {
                    account: used.account,
                    at: used.at,
                })
                .collect(),
        })
    }

    async fn locks(&self) -> Result<LockedOuts, Failure> {
        match acted_on(&self.0.settings).await {
            None => return Err(unreadable(File::Server)),
            Some((Dialect::Emby, _)) => return self.left_off().await,
            Some((Dialect::Jellyfin, _)) => {}
        }
        let locks = self.kept(File::Locks, Locks::read).await?;
        Ok(LockedOuts {
            locks: locks.kept.iter().filter_map(locked_out).collect(),
            unlooked_since: locks.unlooked_since,
            unread: locks
                .blurred
                .iter()
                .map(|one| UnreadLock {
                    number: one.number,
                    met: one.met,
                })
                .collect(),
        })
    }

    async fn page(&self) -> Result<String, Failure> {
        Ok(crate::serving::PAGE.to_owned())
    }

    async fn reaches(&self) -> Result<Reaching, Failure> {
        Ok(match media_server(&self.0.settings).await {
            Some(server) => server.reached().await,
            None => Reaching::Unheld,
        })
    }
}

/// The minor of `invite.decline` that says of a password whether it is certain, whether a device
/// signed in before may still be and whether an earlier one counts.
const CERTAINTY_FROM: u32 = 3;

/// What `came` of choosing a password in the words of the contract's minor `minor`, so a core that
/// knows no newer one can read them.
const fn told(came: Chosen, minor: u32) -> Claiming {
    let knows = minor >= CERTAINTY_FROM;
    match came {
        Chosen::ClaimedNotAlone if knows => Claiming::ClaimedNotAlone,
        Chosen::ClaimedOff | Chosen::Unsure { .. } if knows => Claiming::NotCertain,
        Chosen::Earlier if knows => Claiming::Earlier,
        Chosen::Claimed | Chosen::ClaimedNotAlone => Claiming::Claimed,
        Chosen::Used | Chosen::ClaimedOff | Chosen::Unsure { .. } | Chosen::Earlier => {
            Claiming::Used
        }
        Chosen::NotOpen => Claiming::NotOpen,
        Chosen::TooShort(least) => Claiming::TooShort { least },
        Chosen::Unchanged => Claiming::Unchanged,
    }
}

/// The media server `named` by the core, where this build speaks its API and it is reached
/// over TLS.
fn acting_on(named: ActedOn) -> Result<ActsOn, Failure> {
    let native = Dialect::named(&named.native).ok_or_else(|| {
        refused("the media server handed over answers in an API this service does not speak")
    })?;
    Https::parse(&named.address)
        .ok_or_else(|| refused("the media server is reached at an HTTPS address alone"))?;
    let whose = named.locks.map(|locks| match locks {
        LocksOf::Everybody => Whose::Everybody,
        LocksOf::Named { accounts } => Whose::Named(accounts),
    });
    Ok(ActsOn::at(native, named.address).taking(whose))
}

/// `claim` as the contract carries it.
fn made(claim: &Claim) -> ClaimMade {
    ClaimMade {
        token: claim.token.as_str().to_owned(),
        account: claim.account.clone(),
        name: claim.name.clone(),
        at: claim.at,
        by: match claim.by {
            ChosenAt::Page => ClaimedAt::Page,
            ChosenAt::Contract => ClaimedAt::Contract,
        },
        finished: claim.finished,
    }
}

/// `lock` as the contract carries it, or nothing where the media server holds no such account
/// any more.
fn locked_out(lock: &Lock) -> Option<LockedOut> {
    let (standing, aside) = match &lock.standing {
        Standing::Seen => (LockStanding::Held, None),
        Standing::Taking(aside) | Standing::Held(aside) => (
            LockStanding::Held,
            Some(HoldAside {
                provider: aside.provider.clone(),
                allowed: aside.allowed,
            }),
        ),
        Standing::Lifted => (LockStanding::Lifted, None),
        Standing::LeftOff => (LockStanding::LeftOff, None),
        Standing::NotTold(why) => (LockStanding::NotTold { why: untold(*why) }, None),
        Standing::Gone | Standing::Away(_) => return None,
    };
    Some(LockedOut {
        account: lock.account.clone(),
        name: lock.name.clone(),
        administrator: lock.administrator,
        at: lock.at,
        until: lock.until,
        standing,
        aside,
        refused_since: lock.refused_since,
    })
}

/// Why it could not be told who switched an account off, as the contract says it.
const fn untold(why: Untold) -> LockUntold {
    match why {
        Untold::Late => LockUntold::Late,
        Untold::Ahead => LockUntold::Ahead,
        Untold::Uncounted => LockUntold::Uncounted,
        Untold::Unread => LockUntold::Unread,
        Untold::Refused => LockUntold::Refused,
        Untold::Unrecorded => LockUntold::Unrecorded,
    }
}

/// Said once that the directory of the records cannot be synced.
static UNSYNCED: std::sync::Once = std::sync::Once::new();

/// Write `text` to the file `name` in `config`, whole, from a copy made afresh and
/// readable by the service's own user alone, so a copy left behind lends it neither its
/// permissions nor a link, and a reader never sees half of one. It is there after a power cut too,
/// where the directory can be synced: on some network shares it cannot, and the file stands all the
/// same.
///
/// # Errors
///
/// Why the copy could not be cleared, written or renamed over the file.
pub(crate) async fn replaced(config: &Path, name: &str, text: &str) -> std::io::Result<()> {
    let config = config.to_owned();
    let record = config.join(name);
    let writing = config.join(format!("{name}.writing"));
    let text = text.to_owned();
    tokio::task::spawn_blocking(move || {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        match std::fs::remove_file(&writing) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(OWNER_ONLY)
            .open(&writing)?;
        out.write_all(text.as_bytes())?;
        out.sync_all()?;
        std::fs::rename(&writing, &record)?;
        if let Err(why) = std::fs::File::open(&config).and_then(|held| held.sync_all()) {
            UNSYNCED.call_once(|| {
                eprintln!(
                    "decline: the directory of the records cannot be synced, so a power cut may \
                     lose the last one written: {why}"
                );
            });
        }
        Ok(())
    })
    .await
    .map_err(std::io::Error::other)?
}

/// What a record that could not be read is moved aside as: its own name, this, and when.
pub(crate) const SET_ASIDE: &str = "unreadable";

/// Move the record `name` in `config` aside, under its name, [`SET_ASIDE`] and `at`, so a
/// fresh record can be started without losing what it held. A name already taken is
/// never written over: the next free one is used. Nothing here deletes a record set aside.
///
/// # Errors
///
/// Why the names could not be read or the record could not be moved.
pub(crate) async fn set_aside(config: &Path, name: &str, at: u64) -> std::io::Result<PathBuf> {
    let config = config.to_owned();
    let name = name.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut aside = config.join(format!("{name}.{SET_ASIDE}-{at}"));
        let mut again = 1_u32;
        while aside.try_exists()? {
            aside = config.join(format!("{name}.{SET_ASIDE}-{at}-{again}"));
            again += 1;
        }
        std::fs::rename(config.join(&name), &aside)?;
        Ok(aside)
    })
    .await
    .map_err(std::io::Error::other)?
}

/// Whether the record `name` in `config` may ever have been set aside: one is there, or
/// the directory cannot be listed to say that none is.
pub(crate) async fn perhaps_set_aside(config: &Path, name: &str) -> bool {
    let prefix = format!("{name}.{SET_ASIDE}-");
    let config = config.to_owned();
    tokio::task::spawn_blocking(move || {
        std::fs::read_dir(config).map_or(true, |mut entries| {
            entries.any(|entry| {
                entry.map_or(true, |entry| {
                    entry.file_name().to_string_lossy().starts_with(&prefix)
                })
            })
        })
    })
    .await
    .unwrap_or(true)
}

/// `refusal` as the contract carries it.
fn declined(refusal: &Refusal) -> Declined {
    Declined {
        token: refusal.token.as_str().to_owned(),
        account: refusal.account.clone(),
        at: refusal.at,
    }
}

/// `lapse` as the contract carries it.
fn lapsed(lapse: &Lapse) -> Lapsed {
    Lapsed {
        token: lapse.token.as_str().to_owned(),
        account: lapse.account.clone(),
        name: lapse.name.clone(),
        issued: lapse.issued,
        at: lapse.at,
        outcome: match lapse.outcome {
            Outcome::Removed => TakenBack::Removed,
            Outcome::SwitchedOff => TakenBack::SwitchedOff,
            Outcome::Left(why) => TakenBack::Left { why: left(why) },
        },
    }
}

/// Why an account was left as it was, as the contract says it.
const fn left(why: Left) -> LeftBecause {
    match why {
        Left::Claimed => LeftBecause::Claimed,
        Left::Administrator => LeftBecause::Administrator,
        Left::Disabled => LeftBecause::Disabled,
        Left::Gone => LeftBecause::Gone,
        Left::Reoffered => LeftBecause::Reoffered,
        Left::Unmatched => LeftBecause::Unmatched,
    }
}

/// A record in `file` that could not be read.
fn unreadable(file: File) -> Failure {
    refused(&format!("{} could not be read", file.name()))
}

/// `invitations` as the table the service acts on, or why one of them is refused.
fn table(invitations: &Invitations) -> Result<Table, Failure> {
    let rows = invitations
        .invitations
        .iter()
        .map(|one| {
            hashed(&one.token).then(|| Invitation {
                token: TokenHash::written(&one.token),
                account: one.account.clone(),
                name: one.name.clone(),
                issued: one.issued,
                lapses: one.lapses,
                sealed: Some(one.sealed.clone()),
                code: one.code,
                keep: one.keep,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| {
            refused("an invitation's token is not a SHA-256 in lower-case hexadecimal")
        })?;
    Ok(Table::of(invitations.least.unwrap_or(LEAST), rows))
}

/// Why a table that brings a one-time code was not taken: nothing would tell when somebody uses
/// that code.
const fn untaken(short: Short) -> &'static str {
    match short {
        Short::Unkept => "when somebody was last in an account could not be written down",
        Short::Unhanded => "no key or no certificate pin is held for the media server",
        Short::Silent | Short::Keyless | Short::Refused => {
            "the media server did not say when somebody was last in an account"
        }
    }
}

/// Whether `token` is a SHA-256 in lower-case hexadecimal.
fn hashed(token: &str) -> bool {
    token.len() == HASH_DIGITS
        && token
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// A refusal saying `detail`.
fn refused(detail: &str) -> Failure {
    Failure::Refused {
        service: SERVICE.to_owned(),
        detail: detail.to_owned(),
    }
}

#[cfg(test)]
mod tests;
