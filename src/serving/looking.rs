//! When the service looks for accounts the media server locked, and which of them were closed.

use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::recording::Records;
use super::{doubt, fresh, media_server, now, Service};
use crate::claiming::Recording as _;
use crate::formats::claim::Claim;
use crate::formats::decline::{File, Invitation, Lapses, Left, Outcome, Refusals, Table};
use crate::formats::ending::Endings;
use crate::formats::lock::{Lock, Locks, Standing, Untold};
use crate::formats::server::Dialect;
use crate::formats::waiting::Waiting;
use crate::formats::Unreadable;
use crate::locking::{Beneath, Keeping as _, Locking as _, Short};
use crate::media::{normalised, MediaServer, Server as _};
use crate::waiting::{Known, Noting as _};

/// How long after a look began the next one does.
pub(super) const LOOK: Duration = Duration::from_secs(10);

/// The least time between two looks, where one took longer than [`LOOK`].
pub(super) const PAUSE: Duration = Duration::from_secs(1);

/// Look for accounts the media server locked for wrong passwords, and let each in again
/// when its time is over, for as long as the service runs.
pub(crate) async fn locking(service: Arc<Service>) {
    over_and_over(|| {
        let service = Arc::clone(&service);
        async move { looked(&service, now()).await }
    })
    .await;
}

/// `look` again and again, one at a time, [`LOOK`] from the start of one to the start of the next
/// whatever became of it: a one-time code used as soon as the media server answers again ends no
/// later than any other. That looks begin to end early is said once, and once when it is over.
pub(super) async fn over_and_over<Looking>(look: impl Fn() -> Looking)
where
    Looking: Future<Output = Result<(), Short>>,
{
    let mut short = None;
    loop {
        let began = Instant::now();
        let ended = look().await.err();
        if ended != short {
            eprintln!("decline: {}", said(ended));
            short = ended;
        }
        tokio::time::sleep(LOOK.saturating_sub(began.elapsed()).max(PAUSE)).await;
    }
}

/// What is said once when looks begin to end as `ended`.
pub(super) const fn said(ended: Option<Short>) -> &'static str {
    match ended {
        None => "accounts the media server locks are looked for again",
        Some(Short::Silent) => {
            "the media server does not answer, so an account it locked for wrong passwords is \
             not let in again until it does"
        }
        Some(Short::Keyless) => {
            "the media server refuses the key this service holds, so an account it locked for wrong \
             passwords is not let in again until lemonfiber hands it another"
        }
        Some(Short::Refused) => {
            "the media server answers and will not say which accounts it locked, so no new one is \
             let in again"
        }
        Some(Short::Unhanded) => {
            "no key or no certificate pin is held for the media server, so no invitation is taken \
             back, no one-time code ends and no locked account is let in again"
        }
        Some(Short::Unkept) => {
            "the record of locked accounts cannot be written, so none is let in again"
        }
    }
}

/// One look at `at` for accounts the media server locked and one-time codes used, and why it
/// ended early where it did. Where no key or certificate pin is held there is no server to
/// ask, and nothing is done.
pub(super) async fn looked(service: &Service, at: u64) -> Result<(), Short> {
    let _recording = service.recording.lock().await;
    match media_server(&service.settings).await {
        Some(server) => sought(service, &server, at).await,
        None => Err(Short::Unhanded),
    }
}

/// [`looked`] on `server`, where the caller holds the lock on what is recorded. A media server
/// that lifts its own locks is asked for none.
///
/// A claim that was made and could not be recorded whole is recorded first, and while that cannot
/// be done no invited account is written: it would be taken for one nobody finished. A decline that
/// was cut off is finished next. Whether a one-time code was used is looked at
/// before any invitation is taken back, and none is while the media server does not answer or
/// that use cannot be recorded: an account somebody opened with its code is theirs. Locks are
/// looked for all the same where only the record fails, so a hold that is over is lifted.
/// Invitations are taken back before any lock is taken over, so none whose window has closed
/// is let in again.
pub(super) async fn sought(service: &Service, server: &MediaServer, at: u64) -> Result<(), Short> {
    let config = &service.settings.config;
    let records = Records(config);
    let waited = if service.finished(&records).await {
        match came_in(&records, server, at).await {
            Ok(()) => match super::declining::finished(&records, server, at).await {
                Ok(()) => waited(&records, server, (at, None)).await,
                cut => cut,
            },
            cut => cut,
        }
    } else {
        Err(Short::Unkept)
    };
    if matches!(waited, Err(Short::Silent | Short::Keyless)) {
        if let Ok(locks) = records.locks().await {
            let noted = locks.clone().answered(false, at);
            if noted != locks {
                let _ = records.keep(&noted).await;
            }
        }
    }
    match waited {
        Err(Short::Unkept) => {}
        Err(short) => return Err(short),
        Ok(()) => {
            if !super::took_back(service, at).await {
                eprintln!("decline: invitations were taken back and that could not be recorded");
            }
        }
    }
    let locks = if server.dialect == Dialect::Jellyfin {
        locks_sought(config, server, at).await
    } else {
        endings_settled(config, server, at).await
    };
    waited.and(locks)
}

/// Each claim nobody could be certain of recorded as made, once its person is in: the server has
/// the password moving since they chose it, and names somebody signing in after that. Nobody was
/// told the one from before, so it was not that one. Where a one-time code was, it may have been.
async fn came_in(records: &Records<'_>, server: &MediaServer, at: u64) -> Result<(), Short> {
    let read = (
        records.claims().await,
        records.table().await,
        records.waiting().await,
    );
    let (Ok(mut claims), Ok(table), Ok(waiting)) = read else {
        return Ok(());
    };
    for claim in claims.made.clone() {
        let row = table.find(&claim.token);
        let open = row.is_some_and(|row| !row.code && row.open_at(at));
        let Some(before) = waiting.settling_under(&claim.token) else {
            continue;
        };
        if claim.finished || !open || !server.logs_by_account() {
            continue;
        }
        let read = match server.account_of(&claim.account).await {
            Ok(read) => read,
            Err(not) => match Short::of(not) {
                Some(short) => return Err(short),
                None => continue,
            },
        };
        let since = read.map_or(before.last_in, |account| account.last_in);
        let said = |at: Option<u64>| at != Some(u64::MAX);
        if since == before.last_in || !said(since) || !said(before.last_in) {
            continue;
        }
        let chose = claim.at.saturating_sub(1);
        if server.claimed_since(&claim.account, chose).await != Ok(true) {
            continue;
        }
        claims = claims.with(Claim {
            finished: true,
            ..claim
        });
        if !records.record(&claims).await {
            return Err(Short::Unkept);
        }
    }
    Ok(())
}

/// Whose invitation is open kept open to them, and each one-time code used ended.
///
/// Where the table or the claims cannot be read, whose accounts these are is not known and
/// nothing is written. The record of waiting accounts is set aside where it cannot be read,
/// and never taken for an empty one. The account `spared` is left alone: a password is being chosen
/// for it.
pub(super) async fn waited(
    records: &Records<'_>,
    server: &MediaServer,
    (at, spared): (u64, Option<&str>),
) -> Result<(), Short> {
    let (table, claims, locks) = match (
        records.table().await,
        records.claims().await,
        records.locks().await,
    ) {
        (Ok(table), Ok(claims), Ok(locks)) => (table, claims, locks),
        (Err(why), ..) | (_, Err(why), _) | (_, _, Err(why)) => {
            eprintln!("decline: no open invitation was looked after, because {why}");
            return Ok(());
        }
    };
    let waiting = waiting_accounts(records.0, at).await?;
    let lapses = records.lapses().await.ok();
    let known = Known {
        table: &table,
        refusals: &records.refusals().await.unwrap_or_default(),
        lapses: lapses.as_ref(),
        claims: &claims,
        locks: &locks,
        spared,
    };
    let server = (server, server.dialect);
    crate::waiting::passed(at, &known, waiting, server, records)
        .await
        .1
}

/// The record of waiting accounts, or a fresh one where it cannot be read and was set aside.
async fn waiting_accounts(config: &Path, at: u64) -> Result<Waiting, Short> {
    match Records(config).waiting().await {
        Ok(waiting) => Ok(waiting),
        Err(unreadable) => fresh(config, File::Waiting, &unreadable, at)
            .await
            .then(Waiting::default)
            .ok_or(Short::Unkept),
    }
}

/// When somebody was last in each account whose one-time code `table` is the first to bring, read
/// and recorded, where the caller holds the lock on what is recorded and has not written `table`
/// yet. A table that brings none asks the media server nothing.
///
/// # Errors
///
/// Why the media server did not say it, or that it could not be recorded.
pub(crate) async fn read_first(service: &Service, table: &Table) -> Result<(), Short> {
    if !table.invitations.iter().any(|one| one.code) {
        return Ok(());
    }
    let config = &service.settings.config;
    let records = Records(config);
    let at = now();
    let handed = records.table().await.unwrap_or_default();
    let before = waiting_accounts(config, at).await?;
    let server = media_server(&service.settings).await;
    let tables = (table, &handed);
    let waiting = crate::waiting::read_first(at, tables, before.clone(), server.as_ref()).await?;
    if waiting == before || records.note(&waiting).await {
        Ok(())
    } else {
        Err(Short::Unkept)
    }
}

/// The accounts the media server locked looked for, and each carried on.
///
/// A record that cannot be read is set aside and never taken for an empty one; where it
/// cannot be set aside, no lock is taken over.
async fn locks_sought(config: &Path, server: &MediaServer, at: u64) -> Result<(), Short> {
    let records = Records(config);
    let locks = match records.locks().await {
        Ok(locks) => locks,
        Err(unreadable) => fresh(config, File::Locks, &unreadable, at)
            .await
            .then(Locks::default)
            .ok_or(Short::Unkept)?,
    };
    let waiting = records.waiting().await.unwrap_or_default();
    let server = Beneath {
        server,
        locks: &locks.clone(),
        waiting: &waiting,
    };
    let closing = Closing::read(config, at).await;
    let closed = |account: &str, by: u64| closing.of(account, by);
    let whose = super::whose_locks(config).await;
    let before = locks.clone();
    let taking = (&whose, closed);
    let (locks, ended) = crate::locking::passed(at, locks, &server, &records, taking).await;
    for line in passed_by(&before, &locks) {
        eprintln!("decline: {line}");
    }
    let answered = !matches!(
        ended,
        Err(Short::Silent | Short::Keyless | Short::Refused | Short::Unhanded)
    );
    let noted = locks.clone().answered(answered, at);
    if noted != locks && !records.keep(&noted).await {
        return Err(Short::Unkept);
    }
    ended
}

/// Each account switched off to end its sessions looked at once nobody is at that any more, as the
/// lock on what is recorded tells: one that is on again or gone is off the record, and one that is
/// off stays that way and is told from then on. None is switched on here: somebody may have
/// switched it off since.
async fn endings_settled(config: &Path, server: &MediaServer, at: u64) -> Result<(), Short> {
    let records = Records(config);
    let endings = match records.endings().await {
        Ok(endings) => endings,
        Err(unreadable) => fresh(config, File::Endings, &unreadable, at)
            .await
            .then(Endings::default)
            .ok_or(Short::Unkept)?,
    };
    let mut after = endings.clone();
    for one in &endings.accounts {
        let read = match server.account_of(&one.account).await {
            Ok(read) => read,
            Err(not) => match Short::of(not) {
                Some(short) => return Err(short),
                None => continue,
            },
        };
        if read.is_some_and(|account| account.disabled) {
            if !one.left {
                eprintln!(
                    "decline: the account {} was switched off to end its sessions and that was cut \
                     off, so it stays off; another invitation for that person, or a reset, switches \
                     it on",
                    one.account
                );
            }
            after = after.left(&one.account);
        } else {
            after = after.without(&one.account);
        }
    }
    if after == endings || records.note_endings(&after).await {
        Ok(())
    } else {
        Err(Short::Unkept)
    }
}

/// What one look met that the look `before` it had not: each account the media server
/// refuses, each it lets again, each no password opens for no recorded reason, and each entry
/// of its log that could not be read.
pub(super) fn passed_by(before: &Locks, after: &Locks) -> Vec<String> {
    let was = |lock: &Lock| {
        let same = |one: &&Lock| {
            one.account == lock.account && (one.at == lock.at || !one.standing.over())
        };
        before.kept.iter().find(same)
    };
    let mut said = Vec::new();
    for lock in &after.kept {
        let id = &lock.account;
        let refused = was(lock).is_some_and(|one| one.refused_since.is_some());
        if lock.refused_since.is_some() && !refused {
            said.push(format!(
                "the media server refuses to let the locked account {id} be read or written, so \
                 it stays shut and is tried again; the others go on"
            ));
        } else if lock.refused_since.is_none() && refused {
            said.push(format!(
                "the media server lets the account {id} be written again"
            ));
        }
        if lock.standing == Standing::NotTold(Untold::Unrecorded) && was(lock).is_none() {
            said.push(format!(
                "no password opens the account {id}, and nothing records why; it is left as it is"
            ));
        }
    }
    for one in after
        .blurred
        .iter()
        .filter(|one| !before.blurred.contains(one))
    {
        let number = one
            .number
            .map_or_else(|| "no number".to_owned(), |number| number.to_string());
        said.push(format!(
            "an entry of a locked account in the media server's log ({number}) could not be read, \
             so whose account it is about is not known; the others go on"
        ));
    }
    said
}

/// The core's table as `text` holds it, told apart from one never written.
fn known(text: &str) -> Result<Option<Table>, Unreadable> {
    Table::read(text).map(Some)
}

/// What was recorded of the invitations, as far as it says whether an account was closed.
struct Closing {
    /// The core's table, none where it never wrote one, or why it cannot be read.
    table: Result<Option<Table>, Unreadable>,
    /// What was declined.
    refusals: Refusals,
    /// What was taken back or left at the end of its window.
    lapses: Lapses,
    /// Whether either of the two cannot be read, or was ever set aside.
    doubted: bool,
    /// When it was read.
    at: u64,
}

impl Closing {
    /// What `config` holds of it at `at`.
    async fn read(config: &Path, at: u64) -> Self {
        let records = Records(config);
        let table = records.read(File::Table, known).await;
        let refusals = records.refusals().await;
        let lapses = records.lapses().await;
        Self {
            doubted: doubt(config, &lapses, &refusals).await.is_some(),
            table,
            refusals: refusals.unwrap_or_default(),
            lapses: lapses.unwrap_or_default(),
            at,
        }
    }

    /// Whether `account` was closed by the moment `by`, or nothing where that cannot be told.
    fn of(&self, account: &str, by: u64) -> Option<bool> {
        let Ok(table) = &self.table else {
            return None;
        };
        let offered = table.iter().flat_map(|table| &table.invitations);
        let mut offered = offered.filter(|one| normalised(&one.account) == normalised(account));
        offered.try_fold(false, |closed, one| Some(self.closes(one, by)? || closed))
    }

    /// Whether `invitation` closed its account by the moment `by`: it was declined or taken
    /// back, or its window closed with nobody having claimed it and the account off by then.
    fn closes(&self, invitation: &Invitation, by: u64) -> Option<bool> {
        if self.refusals.of(&invitation.token).is_some() {
            return Some(true);
        }
        let Some(lapse) = self.lapses.of(&invitation.token) else {
            return (!self.doubted && invitation.open_at(self.at)).then_some(false);
        };
        Some(match lapse.outcome {
            Outcome::Removed | Outcome::SwitchedOff => true,
            Outcome::Left(Left::Disabled) => by <= lapse.at,
            Outcome::Left(_) => false,
        })
    }
}
