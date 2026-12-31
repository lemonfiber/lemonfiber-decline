use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use crate::formats::decline::{
    File, Invitation, Key, Lapses, Outcome, Refusals, Table, TokenHash, LEAST,
};
use axum::body::{to_bytes, Body};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tower::ServiceExt;

use super::{answers_ok, locking as looking, now, routes, took_back, Service};
use crate::formats::waiting::Waiting;
use crate::limit::Limit;
use crate::settings::Settings;

mod choosing;
mod listening;
mod living;
mod locking;

/// A configuration directory of its own, removed when dropped.
struct Config(PathBuf);

impl Config {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("decline-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let _ = std::fs::create_dir_all(&path);
        Self(path)
    }

    fn write(&self, file: File, text: &str) {
        let _ = std::fs::write(self.0.join(file.name()), text);
    }

    fn mode(&self, file: File) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(self.0.join(file.name()))
            .map(|meta| meta.permissions().mode() & 0o777)
            .unwrap_or_default()
    }

    fn read(&self, file: File) -> String {
        std::fs::read_to_string(self.0.join(file.name())).unwrap_or_default()
    }

    fn write_bytes(&self, file: File, bytes: &[u8]) {
        let _ = std::fs::write(self.0.join(file.name()), bytes);
    }

    fn bytes(&self, file: File) -> Vec<u8> {
        std::fs::read(self.0.join(file.name())).unwrap_or_default()
    }

    fn set_aside(&self) -> Vec<Vec<u8>> {
        let prefix = format!("{}.{}-", File::Refusals.name(), crate::holding::SET_ASIDE);
        std::fs::read_dir(&self.0)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
            .filter_map(|entry| std::fs::read(entry.path()).ok())
            .collect()
    }

    fn with_invitation(self) -> Self {
        let table = Table::of(
            LEAST,
            vec![Invitation {
                token: TokenHash::of("token"),
                account: "known".to_owned(),
                name: "Ana".to_owned(),
                issued: now() - 60,
                lapses: now() + 3_600,
                sealed: None,
                code: false,
                keep: false,
            }],
        );
        self.write(File::Table, &table.written());
        self
    }
}

impl Drop for Config {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn service(config: &Config, jellyfin: &str, limit: Limit) -> Arc<Service> {
    Service::new(
        Settings {
            config: config.0.clone(),
            jellyfin: lemonfiber_pinned::Https::parse(jellyfin)
                .or_else(|| lemonfiber_pinned::Https::parse(NOWHERE))
                .unwrap_or_else(|| unreachable!("an HTTPS address")),
        },
        limit,
    )
}

async fn asked(service: Arc<Service>, method: &str, path: &str) -> (StatusCode, String, String) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .body(Body::empty())
        .unwrap_or_default();
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from((
            Ipv4Addr::new(192, 168, 1, 20),
            50_000,
        ))));
    let Ok(response) = routes(service).oneshot(request).await;
    let status = response.status();
    let policy = response
        .headers()
        .get("content-security-policy")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap_or_default();
    (status, String::from_utf8_lossy(&body).into_owned(), policy)
}

/// The invitations whose window had closed by `at` taken back, as a look does it.
async fn passed(service: &Service, at: u64) -> bool {
    let _recording = service.recording.lock().await;
    took_back(service, at).await
}

/// An HTTPS address nothing answers at.
const NOWHERE: &str = "https://127.0.0.1:9";

/// `app` served over TLS as the media server, its certificate pinned in `config`.
fn served(config: &Config, app: Router) -> String {
    let Some(served) = lemonfiber_pinned::fake::tls(app) else {
        return String::new();
    };
    let _ = std::fs::write(
        config.0.join(crate::formats::decline::File::Pins.name()),
        format!("{}\n", served.pin),
    );
    served.base.to_string()
}

/// The media server's log holding `entries`, and one from long before them.
fn log(mut entries: Vec<Value>) -> Json<Value> {
    entries.push(json!({"Id": 0, "Type": "UserCreated", "Date": "2020-01-01T00:00:00Z"}));
    Json(json!({"TotalRecordCount": entries.len(), "Items": entries}))
}

#[tokio::test]
async fn health_says_which_key_it_holds_or_that_it_holds_none() {
    let config = Config::new("health");
    let (status, body, _) = asked(service(&config, "", Limit::standard()), "GET", "/health").await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "{\"key\":null}"));

    config.write(File::Key, "the-key\n");
    let fingerprint = Key::read("the-key")
        .map(|key| key.fingerprint())
        .unwrap_or_default();
    let (_, body, _) = asked(service(&config, "", Limit::standard()), "GET", "/health").await;
    assert_eq!(body, format!("{{\"key\":\"{fingerprint}\"}}"));
    assert!(!body.contains("the-key"));
}

#[tokio::test]
async fn the_page_shows_an_open_invitation_and_locks_itself_down() {
    let config = Config::new("page").with_invitation();

    let (status, body, policy) = asked(
        service(&config, "", Limit::standard()),
        "GET",
        "/invitation/token",
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("value=\"Ana\""));
    assert!(policy.contains("default-src 'none'") && policy.contains("frame-ancestors 'none'"));
}

#[tokio::test]
async fn with_no_table_written_nothing_is_open() {
    let config = Config::new("empty");

    let (_, body, _) = asked(
        service(&config, "", Limit::standard()),
        "GET",
        "/invitation/token",
    )
    .await;

    assert!(body.contains("This invitation is no longer open"));
}

#[tokio::test]
async fn a_refusal_disables_the_account_and_is_recorded_for_the_core() {
    let config = Config::new("refusal").with_invitation();
    config.write(File::Key, "the-key\n");
    let server = jellyfin_remembering_writes(&config).0;

    let (status, body, _) = asked(
        service(&config, &server, Limit::standard()),
        "POST",
        "/invitation/token/decline",
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("You declined the invitation"));
    let recorded = Refusals::read(&config.read(File::Refusals));
    assert!(recorded.is_ok_and(|refusals| refusals.of(&TokenHash::of("token")).is_some()));
    assert_eq!(config.mode(File::Refusals), 0o600);

    let (_, again, _) = asked(
        service(&config, &server, Limit::standard()),
        "GET",
        "/invitation/token",
    )
    .await;
    assert!(again.contains("This invitation was declined"));
}

#[tokio::test]
async fn without_its_key_the_service_declines_nothing() {
    let config = Config::new("keyless").with_invitation();

    let (_, body, _) = asked(
        service(&config, "", Limit::standard()),
        "POST",
        "/invitation/token/decline",
    )
    .await;

    assert!(body.contains("This invitation cannot be declined here"));
    assert!(config.read(File::Refusals).is_empty());
}

#[tokio::test]
async fn without_a_pinned_certificate_the_key_is_never_sent() {
    let config = Config::new("unpinned").with_invitation();
    config.write(File::Key, "the-key\n");
    let (server, writes) = jellyfin_remembering_writes(&config);

    for pins in [None, Some("not a pin\n")] {
        match pins {
            None => {
                let _ =
                    std::fs::remove_file(config.0.join(crate::formats::decline::File::Pins.name()));
            }
            Some(text) => {
                let _ = std::fs::write(
                    config.0.join(crate::formats::decline::File::Pins.name()),
                    text,
                );
            }
        }
        let (_, body, _) = asked(
            service(&config, &server, Limit::standard()),
            "POST",
            "/invitation/token/decline",
        )
        .await;
        assert!(body.contains("This invitation cannot be declined here"));
    }
    assert!(config.read(File::Refusals).is_empty());
    assert!(writes.lock().is_ok_and(|one| one.is_empty()));
}

#[tokio::test]
async fn a_media_server_presenting_another_certificate_is_never_sent_the_key() {
    let config = Config::new("mispinned").with_invitation();
    config.write(File::Key, "the-key\n");
    let (server, writes) = jellyfin_remembering_writes(&config);
    let _ = std::fs::write(
        config.0.join(crate::formats::decline::File::Pins.name()),
        format!("{}\n", lemonfiber_pinned::sha256(b"another certificate")),
    );

    let (_, body, _) = asked(
        service(&config, &server, Limit::standard()),
        "POST",
        "/invitation/token/decline",
    )
    .await;

    assert!(body.contains("Nothing was declined."));
    assert!(config.read(File::Refusals).is_empty());
    assert!(writes.lock().is_ok_and(|one| one.is_empty()));
}

#[tokio::test]
async fn a_refusal_over_the_limit_is_turned_away() {
    let config = Config::new("limited").with_invitation();
    let limited = service(
        &config,
        "",
        Limit {
            asks: 1,
            window: 60,
        },
    );

    let _ = asked(limited.clone(), "POST", "/invitation/other/decline").await;
    let (status, body, _) = asked(limited, "POST", "/invitation/other/decline").await;

    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(body.contains("Wait a minute, then try again."));
}

/// A link that is no invitation's page, one of an older service too, says in plain words that
/// nothing is open there and whom to ask, and the same for each.
#[tokio::test]
async fn every_other_address_says_that_no_invitation_is_open_there() {
    let config = Config::new("other").with_invitation();
    let service = service(&config, "", Limit::standard());
    let mut answers = Vec::new();
    for path in ["/", "/decline/token", "/decline/another", "/invitation/"] {
        let (status, body, cached) = asked(service.clone(), "GET", path).await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert!(body.contains("This invitation is no longer open"));
        assert!(body.contains("ask whoever sent the invitation for a new one"));
        answers.push((body, cached));
    }
    assert!(answers.iter().all(|answer| Some(answer) == answers.first()));
}

#[tokio::test]
async fn the_household_port_answers_no_contract_route() {
    let config = Config::new("no-contract");
    for (method, path) in [
        ("GET", "/lemonfiber/adapter/v1/about"),
        ("POST", "/lemonfiber/invite.decline/v1/hold"),
        ("POST", "/lemonfiber/invite.decline/v1/held"),
        ("POST", "/lemonfiber/invite.decline/v1/apply_invitations"),
    ] {
        let (status, _, _) = asked(service(&config, "", Limit::standard()), method, path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
    }
    assert_eq!(config.read(File::Key), "");
}

#[tokio::test]
async fn the_health_check_reads_a_serving_service_as_healthy() {
    let config = Config::new("serving");
    let Ok(listener) = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await else {
        return;
    };
    let Ok(at) = listener.local_addr() else {
        return;
    };
    let app = routes(service(&config, "", Limit::standard()));
    tokio::spawn(async move { axum::serve(listener, app).await });

    assert!(answers_ok(at).await);
}

#[tokio::test]
async fn the_health_check_reads_nothing_listening_as_unhealthy() {
    let Ok(listener) = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await else {
        return;
    };
    let Ok(at) = listener.local_addr() else {
        return;
    };
    drop(listener);

    assert!(!answers_ok(at).await);
}

#[tokio::test]
async fn serving_stops_when_told_to() {
    let config = Config::new("stops");
    let at = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));

    let stopped = super::serve(
        at,
        service(&config, "", Limit::standard()),
        std::future::ready(()),
    )
    .await;

    assert_eq!(stopped, std::process::ExitCode::SUCCESS);
}

#[tokio::test]
async fn an_address_already_taken_is_a_failure_to_serve() {
    let config = Config::new("taken");
    let Ok(taken) = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await else {
        return;
    };
    let Ok(at) = taken.local_addr() else {
        return;
    };

    let refused = super::serve(
        at,
        service(&config, "", Limit::standard()),
        std::future::ready(()),
    )
    .await;

    assert_eq!(refused, std::process::ExitCode::FAILURE);
}

#[tokio::test]
async fn the_health_command_answers_for_the_port_it_is_given() {
    let config = Config::new("command");
    let Ok(listener) = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await else {
        return;
    };
    let Ok(at) = listener.local_addr() else {
        return;
    };
    let app = routes(service(&config, "", Limit::standard()));
    tokio::spawn(async move { axum::serve(listener, app).await });

    assert_eq!(
        super::healthy(at.port()).await,
        std::process::ExitCode::SUCCESS
    );
}

#[tokio::test]
async fn the_health_command_fails_where_nothing_answers() {
    let Ok(listener) = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await else {
        return;
    };
    let Ok(at) = listener.local_addr() else {
        return;
    };
    drop(listener);

    assert_eq!(
        super::healthy(at.port()).await,
        std::process::ExitCode::FAILURE
    );
}

/// The account is off, so whoever declined is told so, and the note stands until the refusal
/// can be recorded.
#[tokio::test]
async fn a_refusal_that_cannot_be_recorded_yet_still_says_what_was_done() {
    let config = Config::new("unrecorded").with_invitation();
    config.write(File::Key, "the-key\n");
    let server = jellyfin_remembering_writes(&config).0;
    let blocked = format!("{}.writing", File::Refusals.name());
    let _ = std::fs::create_dir(config.0.join(blocked));

    let (_, body, _) = asked(
        service(&config, &server, Limit::standard()),
        "POST",
        "/invitation/token/decline",
    )
    .await;

    assert!(body.contains("You declined the invitation"));
    assert!(config.read(File::Refusals).is_empty());
    let waiting = Waiting::read(&config.read(File::Waiting)).unwrap_or_default();
    assert_eq!(waiting.declining.len(), 1);
}

#[tokio::test]
async fn a_record_of_refusals_that_cannot_be_read_is_set_aside_and_a_fresh_one_started() {
    let config = Config::new("refusals-garbled").with_invitation();
    config.write(File::Key, "the-key\n");
    config.write(File::Refusals, "not a record");
    let (server, writes) = jellyfin_remembering_writes(&config);

    let (_, body, _) = asked(
        service(&config, &server, Limit::standard()),
        "POST",
        "/invitation/token/decline",
    )
    .await;

    assert!(body.contains("You declined the invitation"));
    assert_eq!(
        writes.lock().map(|one| one.clone()).unwrap_or_default(),
        vec!["disable".to_owned()]
    );
    let recorded = Refusals::read(&config.read(File::Refusals));
    assert!(recorded.is_ok_and(|refusals| refusals.of(&TokenHash::of("token")).is_some()));
    assert_eq!(config.set_aside(), vec![b"not a record".to_vec()]);
}

#[cfg(unix)]
#[tokio::test]
async fn nothing_is_declined_or_written_over_where_nothing_can_be_written() {
    use std::os::unix::fs::PermissionsExt;

    let config = Config::new("refusals-stuck").with_invitation();
    config.write(File::Key, "the-key\n");
    config.write(File::Refusals, "not a record");
    let (server, writes) = jellyfin_remembering_writes(&config);
    let _ = std::fs::set_permissions(&config.0, std::fs::Permissions::from_mode(0o555));

    let (_, body, _) = asked(
        service(&config, &server, Limit::standard()),
        "POST",
        "/invitation/token/decline",
    )
    .await;
    let _ = std::fs::set_permissions(&config.0, std::fs::Permissions::from_mode(0o755));

    assert!(body.contains("Nothing was declined."));
    assert!(writes.lock().is_ok_and(|writes| writes.is_empty()));
    assert_eq!(config.read(File::Refusals), "not a record");
    assert!(config.set_aside().is_empty());
}

/// Bytes that are no text, so a record holding them is there and cannot be read.
const NOT_TEXT: &[u8] = &[0xff, 0xfe, 0x00, 0x80];

#[tokio::test]
async fn a_record_of_refusals_that_is_there_and_is_no_text_is_set_aside_and_a_fresh_one_started() {
    let config = Config::new("refusals-not-text").with_invitation();
    config.write(File::Key, "the-key\n");
    config.write_bytes(File::Refusals, NOT_TEXT);
    let (server, writes) = jellyfin_remembering_writes(&config);

    let (_, body, _) = asked(
        service(&config, &server, Limit::standard()),
        "POST",
        "/invitation/token/decline",
    )
    .await;

    assert!(body.contains("You declined the invitation"));
    assert_eq!(
        writes.lock().map(|one| one.clone()).unwrap_or_default(),
        vec!["disable".to_owned()]
    );
    let recorded = Refusals::read(&config.read(File::Refusals));
    assert!(recorded.is_ok_and(|refusals| refusals.of(&TokenHash::of("token")).is_some()));
    assert_eq!(config.set_aside(), vec![NOT_TEXT.to_vec()]);
}

/// A configuration directory holding a key and one invitation whose window closed a
/// minute ago.
fn lapsed(name: &str) -> Config {
    let config = Config::new(name);
    let table = Table::of(
        LEAST,
        vec![Invitation {
            token: TokenHash::of("token"),
            account: "known".to_owned(),
            name: "Ana".to_owned(),
            issued: now() - 3_600,
            lapses: now() - 60,
            sealed: None,
            code: false,
            keep: false,
        }],
    );
    config.write(File::Table, &table.written());
    config.write(File::Key, "the-key\n");
    config
}

#[tokio::test]
async fn a_pass_takes_back_a_lapsed_invitation_and_records_it_for_the_core() {
    let config = lapsed("lapse-pass");
    let server = jellyfin_remembering_writes(&config).0;

    let written = passed(&service(&config, &server, Limit::standard()), now()).await;

    let lapses = Lapses::read(&config.read(File::Lapses));
    assert!(written);
    assert_eq!(config.mode(File::Lapses), 0o600);
    assert_eq!(
        lapses
            .ok()
            .and_then(|lapses| lapses.of(&TokenHash::of("token")).map(|one| one.outcome)),
        Some(Outcome::Removed)
    );
}

#[tokio::test]
async fn a_pass_with_nothing_due_reaches_nothing_and_writes_nothing() {
    let config = Config::new("lapse-nothing").with_invitation();
    config.write(File::Key, "the-key\n");

    let written = passed(&service(&config, NOWHERE, Limit::standard()), now()).await;

    assert!(written);
    assert!(config.read(File::Lapses).is_empty());
}

/// What a media server was asked to write, in order.
type Writes = Arc<std::sync::Mutex<Vec<String>>>;

/// A media server holding the account `known`, never signed in to and with no password, which
/// is off once it is switched off and gone once it is removed. It remembers what it was asked.
fn jellyfin_remembering_writes(config: &Config) -> (String, Writes) {
    answering_yes(config, true)
}

/// The same, which answers yes to every write and only `does` it where told.
fn answering_yes(config: &Config, does: bool) -> (String, Writes) {
    let writes = Writes::default();
    let (removed, disabled, read) = (writes.clone(), writes.clone(), writes.clone());
    let app = Router::new()
        .route(
            "/Users/{id}",
            get(move || async move {
                let asked = |what: &str| {
                    does && read
                        .lock()
                        .is_ok_and(|writes| writes.iter().any(|one| one == what))
                };
                let status = if asked("remove") {
                    StatusCode::NOT_FOUND
                } else {
                    StatusCode::OK
                };
                let policy = json!({"IsAdministrator": false, "IsDisabled": asked("disable")});
                let account = json!({"Id": "known", "HasPassword": false, "Policy": policy});
                (status, Json(account))
            })
            .merge(delete(move || async move {
                if let Ok(mut writes) = removed.lock() {
                    writes.push("remove".to_owned());
                }
                StatusCode::NO_CONTENT
            })),
        )
        .route(
            "/Users/{id}/Policy",
            post(move || async move {
                if let Ok(mut writes) = disabled.lock() {
                    writes.push("disable".to_owned());
                }
                StatusCode::NO_CONTENT
            }),
        )
        .route(
            "/System/ActivityLog/Entries",
            get(|| async { log(Vec::new()) }),
        );
    (served(config, app), writes)
}

/// The server says yes and keeps the account. Whoever declined is told so, neither record says
/// that it was done, and the next look tries again.
#[tokio::test]
async fn an_account_the_server_keeps_on_is_never_said_to_be_closed() {
    let config = Config::new("declined-kept").with_invitation();
    config.write(File::Key, "the-key\n");
    let (server, writes) = answering_yes(&config, false);
    let kept = service(&config, &server, Limit::standard());

    let (_, body, _) = asked(kept.clone(), "POST", "/invitation/token/decline").await;

    assert!(body.contains("Your account is not closed yet"), "{body}");
    assert!(config.read(File::Refusals).is_empty());
    let (_, body, _) = asked(kept.clone(), "GET", "/invitation/token").await;
    assert!(body.contains("It is not certain that your account is closed"));
    let before = writes.lock().map(|one| one.len()).unwrap_or_default();
    assert_eq!(super::looking::looked(&kept, now()).await, Ok(()));
    assert!(writes.lock().is_ok_and(|writes| writes.len() > before));
    assert!(config.read(File::Refusals).is_empty());

    let (server, _) = answering_yes(&config, true);
    let does = service(&config, &server, Limit::standard());
    assert_eq!(super::looking::looked(&does, now()).await, Ok(()));

    let refusals = Refusals::read(&config.read(File::Refusals));
    assert!(refusals.is_ok_and(|refusals| refusals.of(&TokenHash::of("token")).is_some()));
    let (_, body, _) = asked(does, "GET", "/invitation/token").await;
    assert!(body.contains("This invitation was declined"));
}

/// The same as an invitation runs out: nothing says it was taken back until it was.
#[tokio::test]
async fn an_account_the_server_does_not_remove_is_never_said_to_be_gone() {
    let config = lapsed("lapsed-kept");
    let (server, writes) = answering_yes(&config, false);

    assert!(passed(&service(&config, &server, Limit::standard()), now()).await);

    assert!(config.read(File::Lapses).is_empty());
    let asked = writes.lock().map(|one| one.clone()).unwrap_or_default();
    assert_eq!(asked, ["remove", "remove"]);

    let (server, _) = answering_yes(&config, true);
    assert!(passed(&service(&config, &server, Limit::standard()), now()).await);
    let lapses = Lapses::read(&config.read(File::Lapses)).unwrap_or_default();
    let outcome = lapses.of(&TokenHash::of("token")).map(|one| one.outcome);
    assert_eq!(outcome, Some(Outcome::Removed));
}

#[tokio::test]
async fn a_record_of_lapses_that_cannot_be_read_is_kept_and_the_lapsed_switched_off() {
    let config = lapsed("lapse-garbled");
    config.write(File::Lapses, "not a record");
    let (server, writes) = jellyfin_remembering_writes(&config);

    let written = passed(&service(&config, &server, Limit::standard()), now()).await;

    assert!(written);
    assert_eq!(config.read(File::Lapses), "not a record");
    assert_eq!(
        writes.lock().map(|one| one.clone()).unwrap_or_default(),
        vec!["disable".to_owned()]
    );
}

#[tokio::test]
async fn while_the_record_of_refusals_cannot_be_read_a_pass_switches_off_and_removes_nothing() {
    let config = lapsed("lapse-refusals-garbled");
    config.write(File::Refusals, "not a record");
    let (server, writes) = jellyfin_remembering_writes(&config);

    let written = passed(&service(&config, &server, Limit::standard()), now()).await;

    assert!(written);
    assert_eq!(config.read(File::Refusals), "not a record");
    assert_eq!(
        writes.lock().map(|one| one.clone()).unwrap_or_default(),
        vec!["disable".to_owned()]
    );
    assert_eq!(
        Lapses::read(&config.read(File::Lapses))
            .ok()
            .and_then(|lapses| lapses.of(&TokenHash::of("token")).map(|one| one.outcome)),
        Some(Outcome::SwitchedOff)
    );
}

#[tokio::test]
async fn while_the_record_of_refusals_is_there_and_is_no_text_a_pass_switches_off_and_removes_nothing(
) {
    let config = lapsed("lapse-refusals-not-text");
    config.write_bytes(File::Refusals, NOT_TEXT);
    let (server, writes) = jellyfin_remembering_writes(&config);

    let written = passed(&service(&config, &server, Limit::standard()), now()).await;

    assert!(written);
    assert_eq!(config.bytes(File::Refusals), NOT_TEXT);
    assert_eq!(
        writes.lock().map(|one| one.clone()).unwrap_or_default(),
        vec!["disable".to_owned()]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn while_the_record_of_refusals_may_not_be_opened_a_pass_switches_off_and_removes_nothing() {
    use std::os::unix::fs::PermissionsExt;

    let config = lapsed("lapse-refusals-closed");
    config.write(File::Refusals, &Refusals::default().written());
    let record = config.0.join(File::Refusals.name());
    let _ = std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o000));
    let (server, writes) = jellyfin_remembering_writes(&config);

    let written = passed(&service(&config, &server, Limit::standard()), now()).await;
    let _ = std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o600));

    assert!(written);
    assert_eq!(config.read(File::Refusals), Refusals::default().written());
    assert_eq!(
        writes.lock().map(|one| one.clone()).unwrap_or_default(),
        vec!["disable".to_owned()]
    );
}

#[tokio::test]
async fn a_record_of_lapses_that_is_there_and_is_no_text_is_kept_and_the_lapsed_switched_off() {
    let config = lapsed("lapse-not-text");
    config.write_bytes(File::Lapses, NOT_TEXT);
    let (server, writes) = jellyfin_remembering_writes(&config);

    let written = passed(&service(&config, &server, Limit::standard()), now()).await;

    assert!(written);
    assert_eq!(config.bytes(File::Lapses), NOT_TEXT);
    assert_eq!(
        writes.lock().map(|one| one.clone()).unwrap_or_default(),
        vec!["disable".to_owned()]
    );
}

#[tokio::test]
async fn once_a_record_of_refusals_was_set_aside_a_pass_switches_off_and_removes_nothing() {
    let config = lapsed("lapse-refusals-aside");
    let _ = std::fs::write(
        config.0.join(format!(
            "{}.{}-1",
            File::Refusals.name(),
            crate::holding::SET_ASIDE
        )),
        "not a record",
    );
    let (server, writes) = jellyfin_remembering_writes(&config);

    let written = passed(&service(&config, &server, Limit::standard()), now()).await;

    assert!(written);
    assert_eq!(
        writes.lock().map(|one| one.clone()).unwrap_or_default(),
        vec!["disable".to_owned()]
    );
    assert_eq!(config.set_aside(), vec![b"not a record".to_vec()]);
}

#[tokio::test]
async fn a_server_that_cannot_be_reached_is_left_for_the_next_pass() {
    let config = lapsed("lapse-unreached");

    let written = passed(&service(&config, NOWHERE, Limit::standard()), now()).await;

    assert!(written);
    assert!(config.read(File::Lapses).is_empty());
}

#[tokio::test]
async fn a_pass_adds_to_the_lapses_already_recorded() {
    let config = lapsed("lapse-added");
    let earlier = Lapses::default().with(crate::formats::decline::Lapse {
        token: TokenHash::of("earlier"),
        account: "gone".to_owned(),
        name: "Bo".to_owned(),
        issued: 1_000,
        at: 2_000,
        outcome: Outcome::Removed,
    });
    config.write(File::Lapses, &earlier.written());
    let server = jellyfin_remembering_writes(&config).0;

    let written = passed(&service(&config, &server, Limit::standard()), now()).await;

    let lapses = Lapses::read(&config.read(File::Lapses)).ok();
    assert!(written);
    assert!(lapses
        .as_ref()
        .is_some_and(|lapses| lapses.of(&TokenHash::of("earlier")).is_some()));
    assert_eq!(
        lapses.and_then(|lapses| lapses.of(&TokenHash::of("token")).map(|one| one.outcome)),
        Some(Outcome::Removed)
    );
}

#[tokio::test]
async fn without_its_key_a_pass_takes_nothing_back() {
    let config = lapsed("lapse-keyless");
    let _ = std::fs::remove_file(config.0.join(File::Key.name()));
    let server = jellyfin_remembering_writes(&config).0;

    let written = passed(&service(&config, &server, Limit::standard()), now()).await;

    assert!(written);
    assert!(config.read(File::Lapses).is_empty());
}

/// Whether `done` holds within five seconds, asked every 20 milliseconds.
async fn within_seconds(done: impl Fn() -> bool) -> bool {
    for _ in 0..250 {
        if done() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    done()
}

#[tokio::test]
async fn the_service_takes_back_a_lapsed_invitation_as_soon_as_it_starts() {
    let config = lapsed("lapse-running");
    let server = jellyfin_remembering_writes(&config).0;

    let running = tokio::spawn(looking(service(&config, &server, Limit::standard())));
    let recorded = within_seconds(|| !config.read(File::Lapses).is_empty()).await;
    running.abort();

    assert!(recorded);
}

#[tokio::test]
async fn a_lapse_that_cannot_be_recorded_leaves_the_service_running() {
    let config = lapsed("lapse-unrecorded");
    let _ = std::fs::create_dir(config.0.join(format!("{}.writing", File::Lapses.name())));
    let server = jellyfin_remembering_writes(&config).0;

    let running = tokio::spawn(looking(service(&config, &server, Limit::standard())));
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let still_running = !running.is_finished();
    running.abort();

    assert!(still_running);
    assert!(config.read(File::Lapses).is_empty());
}
