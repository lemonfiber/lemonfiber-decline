//! What the service answers, and the health check its image runs.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

use crate::formats::claim::Claim;
use crate::formats::decline::{File, Key, Lapses, Refusals};
use crate::formats::server::{ActsOn, Dialect, Whose};
use crate::formats::Unreadable;
use crate::lapsing::{Taken, Taking};
use crate::limit::{Limit, Limiter};
use crate::locking::Beneath;
use crate::media::MediaServer;
use crate::settings::Settings;

/// How long the media server has to answer one call. A refusal and a pass over lapsed
/// invitations share one lock, so a call left hanging would hold up every refusal
/// behind it.
const ANSWER_WITHIN: Duration = Duration::from_secs(10);

mod answering;
mod choosing;
mod declining;
mod listening;
mod looking;
mod recording;

pub(crate) use choosing::claimed;
pub(crate) use looking::{locking, read_first};

use recording::Records;

/// What every request is answered with: the settings, the rate limit, and the one lock under
/// which a password is chosen, an invitation declined or taken back, a lock carried on and
/// what the core hands over written, one at a time.
pub(crate) struct Service {
    pub(crate) settings: Settings,
    limiter: Mutex<Limiter>,
    started: Instant,
    pub(crate) recording: Mutex<()>,
    /// Each claim whose password was seen to open the account, until that is on record.
    proven: Mutex<Vec<Claim>>,
    /// How many passwords nobody could be certain of were typed with each invitation, by the hash
    /// of its secret.
    turns: Mutex<HashMap<String, u64>>,
}

impl Service {
    /// A service over `settings`, limited by `limit`.
    pub(crate) fn new(settings: Settings, limit: Limit) -> Arc<Self> {
        Arc::new(Self {
            settings,
            limiter: Mutex::new(Limiter::new(limit)),
            started: Instant::now(),
            recording: Mutex::new(()),
            proven: Mutex::new(Vec::new()),
            turns: Mutex::new(HashMap::new()),
        })
    }

    /// Whether something sent may be answered, counted against `whose` it is. It is counted by
    /// how long the service runs, which no clock that is set moves.
    async fn admits(&self, whose: String) -> bool {
        let at = self.started.elapsed().as_secs();
        self.limiter.lock().await.admits(whose, at)
    }

    /// Wait until what was begun is finished, so a stop cuts nothing off half-way.
    pub(crate) async fn settled(&self) {
        drop(self.recording.lock().await);
    }
}

/// Where an invitation is answered, with `{token}` where its secret goes.
pub(crate) const PAGE: &str = "/invitation/{token}";

/// The most a form sent to the page may hold, in bytes.
const FORM_AT_MOST: usize = 4 * 1024;

/// The routes the service answers: its health, the page, a chosen password and the refusal.
///
/// Whoever opens the address something was sent to, which stays in the browser, sees the page.
/// Every other address answers that no invitation is open there, whatever it says.
pub(crate) fn routes(service: Arc<Service>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route(PAGE, get(answering::shown))
        .route(
            &format!("{PAGE}/password"),
            get(answering::shown).post(answering::password),
        )
        .route(
            &format!("{PAGE}/decline"),
            get(answering::shown).post(answering::declined),
        )
        .fallback(answering::nothing)
        .layer(axum::extract::DefaultBodyLimit::max(FORM_AT_MOST))
        .layer(axum::middleware::map_response(answering::guarded))
        .with_state(service)
}

/// Serve [`routes`] on `at` until `stopped` resolves.
pub(crate) async fn serve(
    at: SocketAddr,
    service: Arc<Service>,
    stopped: impl std::future::Future<Output = ()>,
) -> ExitCode {
    let listener = match TcpListener::bind(at).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("decline: could not listen on {at}: {error}");
            return ExitCode::FAILURE;
        }
    };
    let bounds = listening::Bounds::household();
    listening::answering(listener, routes(service), bounds, stopped).await;
    ExitCode::SUCCESS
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

/// The invitations whose window had closed by `at` taken back, and whether what that came to
/// was recorded, where the caller holds the lock on what is recorded.
///
/// The key is read only where something is due, so where nothing is to be taken back nothing is
/// reached. Where the record of lapses cannot be read, every account that would be taken back
/// is switched off, none is removed, and the record stays as it is: writing it afresh would
/// lose what it held, and waiting for it would leave every lapsed invitation claimable. Where
/// the core's table, the claims or the record of waiting accounts cannot be read, whose
/// accounts these are is not known, so nothing is taken back. Where the record of refusals
/// cannot be read, or one was ever set aside, which invitations were declined is not known, and
/// a declined one is never removed: they are switched off and none removed, and what was done is
/// recorded.
async fn took_back(service: &Service, at: u64) -> bool {
    let config = &service.settings.config;
    let records = Records(config);
    let (table, claims, waiting) = match (
        records.table().await,
        records.claims().await,
        records.waiting().await,
    ) {
        (Ok(table), Ok(claims), Ok(waiting)) => (table, claims, waiting),
        (Err(why), ..) | (_, Err(why), _) | (_, _, Err(why)) => {
            eprintln!("decline: no invitation was taken back, because {why}");
            return true;
        }
    };
    let read_refusals = records.refusals().await;
    let read_lapses = records.lapses().await;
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
    let locks = records.locks().await.unwrap_or_default();
    let server = Beneath {
        server: &server,
        locks: &locks,
        waiting: &waiting,
    };
    let taken = Taken {
        refusals: &refusals,
        claims: &claims,
        waiting: &waiting,
    };
    let after = crate::lapsing::swept(
        at,
        &table,
        taken,
        lapses.clone(),
        (&server, &records),
        || async { records.table().await.ok() },
        taking,
    )
    .await;
    read_lapses.is_err() || after == lapses || records.write(File::Lapses, &after.written()).await
}

/// The text of `file` in `config`, where it can be read.
async fn read(config: &Path, file: File) -> Option<String> {
    crate::holding::kept_in(config, file.name())
        .await
        .ok()
        .flatten()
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

/// The media server the core handed over last, or else the one `settings` name, reached with
/// the key and over TLS pinned to the certificates held, or nothing where any of these cannot
/// be had: the key is never sent where the certificate cannot be pinned.
pub(crate) async fn media_server(settings: &Settings) -> Option<MediaServer> {
    let (dialect, base) = acted_on(settings).await?;
    let key = read(&settings.config, File::Key)
        .await
        .and_then(|text| Key::read(&text).ok())?;
    let pins = read(&settings.config, File::Pins)
        .await
        .and_then(|text| crate::formats::Pins::read(&text).ok())?;
    Some(MediaServer {
        dialect,
        base,
        key,
        client: lemonfiber_pinned::client(pins.listed(), Some(ANSWER_WITHIN))?,
    })
}

/// The API and the address of the media server acted on; nothing where the core handed one
/// over that cannot be read back, never another in its place.
pub(crate) async fn acted_on(settings: &Settings) -> Option<(Dialect, lemonfiber_pinned::Https)> {
    let handed = crate::holding::kept_in(&settings.config, File::Server.name());
    match handed.await.ok()? {
        None => Some((Dialect::default(), settings.jellyfin.clone())),
        Some(text) => {
            let server = ActsOn::read(&text).ok()?;
            let base = lemonfiber_pinned::Https::parse(&server.address)?;
            Some((server.native, base))
        }
    }
}

/// Whose locks may be taken over on the media server acted on: everybody's where the core did not
/// say, and nobody's where what it handed over cannot be read back.
pub(crate) async fn whose_locks(config: &std::path::Path) -> Whose {
    match crate::holding::kept_in(config, File::Server.name()).await {
        Ok(None) => Whose::Everybody,
        Ok(Some(text)) => ActsOn::read(&text).map_or_else(
            |_| Whose::Named(Vec::new()),
            |server| server.locks.unwrap_or(Whose::Everybody),
        ),
        Err(_) => Whose::Named(Vec::new()),
    }
}

/// Seconds since the Unix epoch.
pub(crate) fn now() -> u64 {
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
