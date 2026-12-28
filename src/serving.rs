//! What the service answers, and the health check its image runs.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::formats::decline::{Claimed, File, Key, Lapses, Refusals, Table};
use crate::formats::lock::Locks;
use crate::formats::Unreadable;
use axum::extract::{ConnectInfo, Path as Route, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

use crate::declining::{decline, standing, Standing};
use crate::jellyfin::{normalised, Jellyfin};
use crate::lapsing::Taking;
use crate::limit::{Limit, Limiter};
use crate::locking::{Keeping, Short};
use crate::page::{page, Said};
use crate::settings::Settings;

/// How long the media server has to answer one call. A refusal and a pass over lapsed
/// invitations share one lock, so a call left hanging would hold up every refusal
/// behind it.
const ANSWER_WITHIN: Duration = Duration::from_secs(10);

/// What every request is answered with: the settings, the rate limit, and the one
/// lock that keeps two refusals, or a refusal and a pass over lapsed invitations, from
/// writing at once.
pub(crate) struct Service {
    settings: Settings,
    limiter: Mutex<Limiter>,
    recording: Mutex<()>,
}

impl Service {
    /// A service over `settings`, limited by `limit`.
    pub(crate) fn new(settings: Settings, limit: Limit) -> Arc<Self> {
        Arc::new(Self {
            settings,
            limiter: Mutex::new(Limiter::new(limit)),
            recording: Mutex::new(()),
        })
    }
}

/// Where an invitation is declined, with `{token}` where its token goes.
pub(crate) const PAGE: &str = "/decline/{token}";

/// The routes the service answers: its health, the page, and the refusal.
pub(crate) fn routes(service: Arc<Service>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route(PAGE, get(shown).post(declined))
        .fallback(|| async { StatusCode::NOT_FOUND })
        .with_state(service)
}

/// Serve [`routes`] on `at` until `stopped` resolves.
pub(crate) async fn serve(
    at: SocketAddr,
    service: Arc<Service>,
    stopped: impl std::future::Future<Output = ()> + Send + 'static,
) -> ExitCode {
    let listener = match TcpListener::bind(at).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("decline: could not listen on {at}: {error}");
            return ExitCode::FAILURE;
        }
    };
    let app = routes(service).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, app)
        .with_graceful_shutdown(stopped)
        .await
        .map_or(ExitCode::FAILURE, |()| ExitCode::SUCCESS)
}

/// Whether it is running, and which key it holds: the key's fingerprint, or nothing
/// where the core has not written one. The key is not used to answer this.
async fn health(State(service): State<Arc<Service>>) -> Json<serde_json::Value> {
    let key = read(&service.settings.config, File::Key)
        .await
        .and_then(|text| Key::read(&text).ok())
        .map(|key| key.fingerprint());
    Json(serde_json::json!({ "key": key }))
}

/// The page for the invitation `token` declines.
async fn shown(State(service): State<Arc<Service>>, Route(token): Route<String>) -> Response {
    let (table, refusals) = files(&service.settings.config).await;
    let standing = standing(&token, now(), &table, &refusals.unwrap_or_default());
    answer(StatusCode::OK, &Said::Standing(&standing), &token)
}

/// Decline the invitation `token` names, and say what came of it.
async fn declined(
    State(service): State<Arc<Service>>,
    ConnectInfo(from): ConnectInfo<SocketAddr>,
    Route(token): Route<String>,
) -> Response {
    let at = now();
    if !service.limiter.lock().await.admits(from.ip(), at) {
        return answer(StatusCode::TOO_MANY_REQUESTS, &Said::Limited, &token);
    }

    let _recording = service.recording.lock().await;
    let config = &service.settings.config;
    let (table, refusals) = files(config).await;
    let Some(server) = media_server(&service.settings).await else {
        return answer(StatusCode::OK, &Said::Standing(&Standing::Refused), &token);
    };

    let (refusals, unread) = match refusals {
        Ok(refusals) => (refusals, None),
        Err(unreadable) => (Refusals::default(), Some(unreadable)),
    };
    let (standing, after) = decline(&token, at, &table, refusals, &server).await;
    if standing == Standing::Declined && !refusal_recorded(config, unread, &after, at).await {
        eprintln!("decline: the account was disabled and the refusal could not be recorded");
    }
    answer(StatusCode::OK, &Said::Standing(&standing), &token)
}

/// Record `refusals`, and whether they were recorded. Where the record held could not be
/// read, it is set aside first and a fresh one started, so what it held is kept and the
/// core reads this refusal; where it cannot be set aside, it is kept as it is and nothing
/// is written over it.
async fn refusal_recorded(
    config: &Path,
    unread: Option<Unreadable>,
    refusals: &Refusals,
    at: u64,
) -> bool {
    if let Some(unreadable) = unread {
        if !fresh(config, File::Refusals, &unreadable, at).await {
            return false;
        }
    }
    recorded(config, File::Refusals, &refusals.written()).await
}

/// A page, with the headers that keep it from being framed, cached or used to load
/// anything.
fn answer(status: StatusCode, said: &Said<'_>, token: &str) -> Response {
    let mut response = (status, page(said, token)).into_response();
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; \
             frame-ancestors 'none'; base-uri 'none'",
        ),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

/// The core's table and the refusals recorded so far, or why they cannot be read. A
/// table not yet written, or one that cannot be read, holds no invitation, so nothing
/// is declined on the strength of it.
async fn files(config: &Path) -> (Table, Result<Refusals, Unreadable>) {
    let table = read(config, File::Table)
        .await
        .and_then(|text| Table::read(&text).ok())
        .unwrap_or_else(|| Table::of(Claimed::Unknown, Vec::new()));
    (table, record(config, File::Refusals, Refusals::read).await)
}

/// The record `file` in `config` as `parse` reads it: what it holds, nothing where it has
/// not been written, or why it cannot be read, whether as text or as a record.
async fn record<T: Default>(
    config: &Path,
    file: File,
    parse: fn(&str) -> Result<T, Unreadable>,
) -> Result<T, Unreadable> {
    match crate::holding::kept_in(config, file.name()).await {
        Ok(Some(text)) => parse(&text),
        Ok(None) => Ok(T::default()),
        Err(error) => Err(Unreadable {
            file: file.name(),
            why: error.to_string(),
        }),
    }
}

/// The text of `file` in `config`, where it can be read.
async fn read(config: &Path, file: File) -> Option<String> {
    tokio::fs::read_to_string(config.join(file.name()))
        .await
        .ok()
}

/// Write `text` to the record `file`, whole and readable by the service's own user alone.
async fn recorded(config: &Path, file: File, text: &str) -> bool {
    crate::holding::replaced(config, file.name(), text)
        .await
        .is_ok()
}

/// How often the service looks for invitations whose window has closed.
const PASS: Duration = Duration::from_mins(1);

/// Take back the invitations whose window has closed, once every [`PASS`], for as long
/// as the service runs.
pub(crate) async fn lapsing(service: Arc<Service>) {
    let mut every = tokio::time::interval(PASS);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        if !passed(&service, now()).await {
            eprintln!("decline: invitations were taken back and that could not be recorded");
        }
    }
}

/// One pass over the invitations whose window had closed by `at`, and whether what it
/// did was recorded.
///
/// The key is read only where something is due, so a pass with nothing to take back
/// reaches nothing. Where the record of lapses cannot be read, the pass switches off
/// every account it would take back, removes none, and keeps the record as it is:
/// writing it afresh would lose what it held, and waiting for it would leave every lapsed
/// invitation claimable. Where the record of refusals cannot be read, or one was ever set
/// aside, which invitations were declined is not known, and a declined one is never
/// removed: the pass switches off and removes none, and records what it did.
pub(crate) async fn passed(service: &Service, at: u64) -> bool {
    let _recording = service.recording.lock().await;
    let config = &service.settings.config;
    let (table, read_refusals) = files(config).await;
    let read_lapses = record(config, File::Lapses, Lapses::read).await;
    let refusals = read_refusals.clone().unwrap_or_default();
    let lapses = read_lapses.clone().unwrap_or_default();
    let due = table.invitations.iter().any(|invitation| {
        !invitation.open_at(at)
            && refusals.of(&invitation.token).is_none()
            && lapses.of(&invitation.token).is_none()
    });
    if !due {
        return true;
    }
    let Some(server) = media_server(&service.settings).await else {
        eprintln!(
            "decline: no invitation was taken back, because no key or no certificate pin is held for the media server"
        );
        return true;
    };
    let taking = match doubt(config, &read_lapses, &read_refusals).await {
        Some(why) => {
            eprintln!(
                "decline: lapsed invitations are switched off and none removed, because {why}"
            );
            Taking::SwitchingOff
        }
        None => Taking::Whole,
    };
    let after = crate::lapsing::swept(
        at,
        &table,
        &refusals,
        lapses.clone(),
        &server,
        || table_in(config),
        taking,
    )
    .await;
    read_lapses.is_err()
        || after == lapses
        || recorded(config, File::Lapses, &after.written()).await
}

/// How often the service looks for accounts the media server locked.
const LOOK: Duration = Duration::from_secs(10);

/// The longest it waits between two looks while the media server does not answer.
const LOOK_AT_MOST: Duration = Duration::from_mins(1);

/// Look for accounts the media server locked for wrong passwords, and let each in again
/// when its time is over, for as long as the service runs. One look is out at a time; while
/// the server does not answer they grow rarer, and that is said once when it begins and once
/// when it ends.
pub(crate) async fn locking(service: Arc<Service>) {
    let mut wait = LOOK;
    let mut short = None;
    loop {
        let ended = looked(&service, now()).await.err();
        if ended != short {
            eprintln!("decline: {}", said(ended));
            short = ended;
        }
        wait = wait_after(wait, ended);
        tokio::time::sleep(wait).await;
    }
}

/// How long to wait after a look that `ended` early or did not, `waited` before it.
fn wait_after(waited: Duration, ended: Option<Short>) -> Duration {
    if ended.is_none() {
        LOOK
    } else {
        (waited * 2).min(LOOK_AT_MOST)
    }
}

/// What is said once when looks begin to end as `ended`.
const fn said(ended: Option<Short>) -> &'static str {
    match ended {
        None => "accounts the media server locks are looked for again",
        Some(Short::Silent) => {
            "the media server does not answer, so an account it locked for wrong passwords is \
             not let in again until it does"
        }
        Some(Short::Unkept) => {
            "the record of locked accounts cannot be written, so none is let in again"
        }
    }
}

/// The configuration directory, as the place the record of locks is kept.
struct Records<'a>(&'a Path);

impl Keeping for Records<'_> {
    async fn keep(&self, locks: &Locks) -> bool {
        recorded(self.0, File::Locks, &locks.written()).await
    }
}

/// One look at `at` for accounts the media server locked, and why it ended early where it
/// did. Where no key or certificate pin is held there is no server to ask, and nothing is
/// done.
///
/// A record that cannot be read is set aside and never taken for an empty one; where it
/// cannot be set aside, no lock is taken over. An account whose invitation cannot be told to
/// be declined or taken back stays off.
pub(crate) async fn looked(service: &Service, at: u64) -> Result<(), Short> {
    let _recording = service.recording.lock().await;
    let config = &service.settings.config;
    let Some(server) = media_server(&service.settings).await else {
        return Ok(());
    };
    let locks = match record(config, File::Locks, Locks::read).await {
        Ok(locks) => locks,
        Err(unreadable) => fresh(config, File::Locks, &unreadable, at)
            .await
            .then(Locks::default)
            .ok_or(Short::Unkept)?,
    };
    let table = record(config, File::Table, known).await;
    let (_, refusals) = files(config).await;
    let lapses = record(config, File::Lapses, Lapses::read).await;
    let doubted = doubt(config, &lapses, &refusals).await.is_some();
    let refusals = refusals.unwrap_or_default();
    let lapses = lapses.unwrap_or_default();
    let closed = |account: &str| {
        let Ok(Some(table)) = &table else {
            return table.is_ok().then_some(false);
        };
        let mut offered = table
            .invitations
            .iter()
            .filter(|one| normalised(&one.account) == normalised(account))
            .peekable();
        if offered.peek().is_some() && doubted {
            return None;
        }
        Some(
            offered.any(|one| refusals.of(&one.token).is_some() || lapses.of(&one.token).is_some()),
        )
    };
    let records = Records(config);
    let (locks, ended) = crate::locking::passed(at, locks, &server, &records, closed).await;
    let noted = locks.clone().answered(ended != Err(Short::Silent), at);
    if noted != locks && !records.keep(&noted).await {
        return Err(Short::Unkept);
    }
    ended
}

/// The core's table as `text` holds it, told apart from one never written.
fn known(text: &str) -> Result<Option<Table>, Unreadable> {
    Table::read(text).map(Some)
}

/// Whether the record `file`, which is `unreadable`, was set aside so a fresh one can be
/// started without losing what it held.
async fn fresh(config: &Path, file: File, unreadable: &Unreadable, at: u64) -> bool {
    match crate::holding::set_aside(config, file.name(), at).await {
        Ok(aside) => {
            eprintln!(
                "decline: {unreadable}, so it is kept as {} and a fresh record is started",
                aside.display()
            );
            true
        }
        Err(error) => {
            eprintln!("decline: {unreadable}, and it could not be set aside: {error}");
            false
        }
    }
}

/// Why a pass may remove no account, where it may not: a record of lapses or of refusals
/// that cannot be read, or a record of refusals set aside, any of which leaves what was
/// taken back or declined unknown.
async fn doubt(
    config: &Path,
    lapses: &Result<Lapses, Unreadable>,
    refusals: &Result<Refusals, Unreadable>,
) -> Option<String> {
    match (lapses, refusals) {
        (Err(unreadable), _) | (_, Err(unreadable)) => Some(unreadable.to_string()),
        _ if crate::holding::perhaps_set_aside(config, File::Refusals.name()).await => Some(
            format!("a record of {} was set aside", File::Refusals.name()),
        ),
        _ => None,
    }
}

/// The media server as `settings` name it, reached with the key and over TLS pinned to the
/// certificates held, or nothing where either is not held: the key is never sent where
/// the certificate cannot be pinned.
async fn media_server(settings: &Settings) -> Option<Jellyfin> {
    let key = read(&settings.config, File::Key)
        .await
        .and_then(|text| Key::read(&text).ok())?;
    let pins = read(&settings.config, File::Pins)
        .await
        .and_then(|text| crate::formats::Pins::read(&text).ok())?;
    Some(Jellyfin {
        base: settings.jellyfin.clone(),
        key,
        client: lemonfiber_pinned::client(pins.listed(), Some(ANSWER_WITHIN))?,
    })
}

/// The core's table as `config` holds it now, where it can be read.
async fn table_in(config: &Path) -> Option<Table> {
    read(config, File::Table)
        .await
        .and_then(|text| Table::read(&text).ok())
}

/// Seconds since the Unix epoch.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Whether the service on this container's `port` answers its health.
///
/// The image is distroless, with no shell and no HTTP client, so its health check
/// is this binary asking itself over loopback.
pub(crate) async fn healthy(port: u16) -> ExitCode {
    if answers_ok(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Whether `at` answers `GET /health` with `200`.
async fn answers_ok(at: SocketAddr) -> bool {
    health_answer(at)
        .await
        .is_some_and(|answer| answer.starts_with(b"HTTP/1.1 200"))
}

/// What `at` answers to `GET /health`, where it answers at all.
async fn health_answer(at: SocketAddr) -> Option<Vec<u8>> {
    let mut stream = TcpStream::connect(at).await.ok()?;
    let asked = b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    let written = stream.write_all(asked).await;
    let mut answer = Vec::new();
    let read = stream.read_to_end(&mut answer).await;
    (written.is_ok() && read.is_ok()).then_some(answer)
}

#[cfg(test)]
mod tests;
