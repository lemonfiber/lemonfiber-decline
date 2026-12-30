//! Choosing a password with a personal link, on a media server that keeps passwords.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use lemonfiber_ports::sealing::{seal, Bound};
use lemonfiber_ports::service::{ActedOn, ClaimedAt, Claiming, Declining as _};
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::super::looking::looked;
use super::super::routes;
use super::locking::OWN;
use super::{now, passed, served, service, Config, Service, NOWHERE};
use crate::formats::claim::Claims;
use crate::formats::decline::{File, Invitation, Refusals, Table, TokenHash, LEAST};
use crate::formats::lock::{Lock, Locks, SetAside, Standing};
use crate::formats::server::{ActsOn, Dialect};
use crate::formats::waiting::{Declining, Waiting};
use crate::holding::Holding;
use crate::limit::Limit;
use crate::locking::{Short, NOBODY};

const SECRET: &str = "the-secret-of-the-link";
const INTERIM: &str = "bcdfghjkmn";
const SET: &str = "Your password is set";
const SHUT: &str = "This invitation is no longer open";
const UNCHANGED: &str = "Your password was not changed.";

/// A password with a space in it, as a form sends one.
static MINE: LazyLock<String> =
    LazyLock::new(|| [letters('a', 'h'), letters(' ', ' '), letters('i', 'p')].concat());
static OURS: LazyLock<String> = LazyLock::new(|| letters('A', 'P'));

/// The characters from `first` to `last`: a password of a test, written out nowhere.
fn letters(first: char, last: char) -> String {
    (first..=last).collect()
}

/// A media server that holds one account and its password.
struct Kept {
    policy: Value,
    password: String,
    signed_in: Option<u64>,
    asked: Vec<&'static str>,
    silent_after: usize,
    opens: &'static str,
    odd: Odd,
}

/// What a media server does that it should not, or seldom does.
#[derive(Default, PartialEq)]
enum Odd {
    #[default]
    Nothing,
    /// It holds the account no more.
    Gone,
    /// It sets another password than the one asked for, and says it failed.
    SetsAnother,
    /// Its log holds nothing from before the invitation.
    Forgets,
    /// It refuses to let the account be read.
    Refuses,
    /// It answers for another account than the one asked for.
    Another,
}

type House = Arc<Mutex<Kept>>;

/// Somebody invited just now, their house and the service beside it.
struct Invited {
    config: Config,
    house: House,
    service: Arc<Service>,
    issued: u64,
}

fn with<T: Default>(house: &House, act: impl FnOnce(&mut Kept) -> T) -> T {
    house
        .lock()
        .map(|mut house| act(&mut house))
        .unwrap_or_default()
}

/// Whether a password opens the account, as each media server judges it.
fn opens(house: &Kept) -> bool {
    house.policy.get("IsDisabled") == Some(&json!(false))
        && house.policy.get("AuthenticationProviderId") != Some(&json!(NOBODY))
        && house.policy.get("LockedOutDate").is_none_or(|at| at == 0)
}

/// `what` noted as asked, and whether the server still answers.
fn answers(house: &House, what: &'static str) -> bool {
    with(house, |house| {
        house.asked.push(what);
        house.asked.len() <= house.silent_after
    })
}

const SILENT: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

fn user(house: &House) -> Value {
    with(house, |house| {
        let last = house.signed_in.map(crate::media::iso);
        let id = if house.odd == Odd::Another {
            "another"
        } else {
            "known"
        };
        json!({"Id": id, "Name": "ana", "Policy": house.policy, "LastActivityDate": last})
    })
}

async fn read(State(house): State<House>) -> (StatusCode, Json<Value>) {
    if !answers(&house, "read") {
        return (SILENT, Json(Value::Null));
    }
    if with(&house, |house| house.odd == Odd::Gone) {
        return (StatusCode::NOT_FOUND, Json(Value::Null));
    }
    if with(&house, |house| house.odd == Odd::Refuses) {
        return (StatusCode::FORBIDDEN, Json(Value::Null));
    }
    (StatusCode::OK, Json(user(&house)))
}

async fn logged(State(house): State<House>) -> Json<Value> {
    if with(&house, |house| house.odd == Odd::Forgets) {
        Json(json!({"TotalRecordCount": 0, "Items": []}))
    } else {
        super::log(Vec::new())
    }
}

async fn written(State(house): State<House>, Json(policy): Json<Value>) -> StatusCode {
    if !answers(&house, "policy") {
        return SILENT;
    }
    with(&house, |house| house.policy = policy);
    StatusCode::NO_CONTENT
}

async fn signs_in(State(house): State<House>, Json(who): Json<Value>) -> (StatusCode, Json<Value>) {
    if !answers(&house, "sign in") {
        return (SILENT, Json(Value::Null));
    }
    let session = with(&house, |house| {
        (who.get("Pw") == Some(&json!(house.password)) && opens(house))
            .then(|| json!({"User": {"Id": house.opens}, "AccessToken": "session"}))
    });
    session.map_or((StatusCode::UNAUTHORIZED, Json(Value::Null)), |session| {
        (StatusCode::OK, Json(session))
    })
}

async fn chooses(
    State(house): State<House>,
    headers: HeaderMap,
    Json(words): Json<Value>,
) -> StatusCode {
    let session = ["authorization", "x-emby-token"].iter().any(|name| {
        let said = headers.get(*name).and_then(|said| said.to_str().ok());
        said.is_some_and(|said| said.contains("session"))
    });
    if !session {
        return StatusCode::FORBIDDEN;
    }
    if !answers(&house, "password") {
        return SILENT;
    }
    if with(&house, |house| house.odd == Odd::SetsAnother) {
        with(&house, |house| "another".clone_into(&mut house.password));
        return StatusCode::INTERNAL_SERVER_ERROR;
    }
    let chosen = words.get("NewPw").and_then(Value::as_str);
    with(&house, |house| {
        if words.get("CurrentPw") == Some(&json!(house.password)) {
            chosen.unwrap_or_default().clone_into(&mut house.password);
        }
    });
    StatusCode::NO_CONTENT
}

async fn signs_out(State(house): State<House>) -> StatusCode {
    if answers(&house, "sign out") {
        StatusCode::NO_CONTENT
    } else {
        SILENT
    }
}

fn keeping(house: &House) -> Router {
    Router::new()
        .route(
            "/Users",
            get(|State(house): State<House>| async move { Json(json!([user(&house)])) }),
        )
        .route("/Users/{id}", get(read))
        .route("/Users/{id}/Policy", post(written))
        .route("/Users/{id}/Password", post(chooses))
        .route("/Users/AuthenticateByName", post(signs_in))
        .route("/Sessions/Logout", post(signs_out))
        .route("/System/ActivityLog/Entries", get(logged))
        .with_state(house.clone())
}

fn table(issued: u64, lapses: u64, code: bool, sealed: Option<String>) -> Table {
    let invitation = Invitation {
        token: TokenHash::of(SECRET),
        account: "known".to_owned(),
        name: "Ana".to_owned(),
        issued,
        lapses,
        sealed,
        code,
    };
    Table::of(LEAST, vec![invitation])
}

fn sealed(issued: u64) -> Option<String> {
    let bound = Bound {
        account: "known",
        issued,
    };
    seal(SECRET, bound, [7; 12], INTERIM)
}

/// What `password` typed twice is sent as.
fn form(password: &str, again: &str) -> String {
    let [password, again] = [password, again].map(|one| one.replace(' ', "+"));
    format!("password={password}&again={again}")
}

impl Invited {
    fn new(name: &str) -> Self {
        Self::by(name, false)
    }

    fn by(name: &str, code: bool) -> Self {
        let config = Config::new(&format!("choosing-{name}"));
        let issued = now() - 60;
        let table = table(issued, issued + 7_200, code, sealed(issued));
        config.write(File::Table, &table.written());
        config.write(File::Key, "the-key\n");
        let house: House = Arc::new(Mutex::new(Kept {
            policy: json!({
                "IsAdministrator": false,
                "IsDisabled": false,
                "InvalidLoginAttemptCount": 0,
                "LoginAttemptsBeforeLockout": 5,
                "AuthenticationProviderId": OWN,
            }),
            password: INTERIM.to_owned(),
            signed_in: None,
            asked: Vec::new(),
            silent_after: usize::MAX,
            opens: "known",
            odd: Odd::Nothing,
        }));
        let server = served(&config, keeping(&house));
        let limit = Limit {
            asks: 100,
            window: 60,
        };
        let service = service(&config, &server, limit);
        Self {
            config,
            house,
            service,
            issued,
        }
    }

    /// The same, somebody having signed in with its one-time code `at`, and the service having
    /// seen that.
    async fn with_a_code_used(name: &str, at: u64) -> Self {
        let ana = Self::by(name, true);
        with(&ana.house, |house| house.signed_in = Some(at));
        assert_eq!(looked(&ana.service, at + 10).await, Ok(()));
        assert_eq!(ana.policy("AuthenticationProviderId"), json!(NOBODY));
        ana
    }

    async fn sends(&self, path: &str, form: &str, https: bool) -> (StatusCode, String, HeaderMap) {
        let mut request = Request::builder()
            .method(if form.is_empty() { "GET" } else { "POST" })
            .uri(path)
            .header("content-type", "application/x-www-form-urlencoded");
        if https {
            request = request.header("x-forwarded-proto", "https");
        }
        let mut request = request
            .body(Body::from(form.to_owned()))
            .unwrap_or_default();
        let from = SocketAddr::from((Ipv4Addr::new(192, 168, 1, 20), 50_000));
        request.extensions_mut().insert(ConnectInfo(from));
        let Ok(response) = routes(self.service.clone()).oneshot(request).await;
        let (status, headers) = (response.status(), response.headers().clone());
        let body = to_bytes(response.into_body(), usize::MAX).await;
        let body = body.map(|body| String::from_utf8_lossy(&body).into_owned());
        (status, body.unwrap_or_default(), headers)
    }

    /// The page after `password` was typed, and `again`.
    async fn types(&self, password: &str, again: &str) -> String {
        let path = format!("/invitation/{SECRET}/password");
        self.sends(&path, &form(password, again), false).await.1
    }

    async fn chooses(&self, password: &str) -> String {
        self.types(password, password).await
    }

    fn contract(&self) -> Holding {
        Holding(self.service.clone())
    }

    fn password(&self) -> String {
        with(&self.house, |house| house.password.clone())
    }

    fn policy(&self, field: &str) -> Value {
        with(&self.house, |house| {
            house.policy.get(field).cloned().unwrap_or_default()
        })
    }

    /// What the media server was asked since this was last asked.
    fn asked(&self) -> Vec<&'static str> {
        with(&self.house, |house| std::mem::take(&mut house.asked))
    }

    fn claims(&self) -> Claims {
        Claims::read(&self.config.read(File::Claims)).unwrap_or_default()
    }
}

#[tokio::test]
async fn somebody_chooses_their_password_on_the_page_and_the_link_is_used() {
    let ana = Invited::new("page");
    let (_, page, headers) = ana.sends(&format!("/invitation/{SECRET}"), "", false).await;
    assert!(page.contains("value=\"Ana\"") && page.contains("This page is not encrypted."));
    assert!(ana.asked().is_empty());
    let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    assert_eq!(header("cache-control"), Some("no-store"));
    assert_eq!(header("referrer-policy"), Some("no-referrer"));

    let said = ana.chooses(&MINE).await;

    assert!(said.contains(SET), "{said}");
    assert_eq!(ana.password(), *MINE);
    assert_eq!(ana.policy("LoginAttemptsBeforeLockout"), json!(5));
    let claims = ana.claims();
    let claim = claims.of(&TokenHash::of(SECRET));
    assert_eq!(claim.map(|claim| claim.finished), Some(true));
    assert!(!said.contains(MINE.as_str()));
    let made = ana.contract().claims().await.unwrap_or_default().claims;
    assert_eq!(made.first().map(|one| one.by), Some(ClaimedAt::Page));

    let again = ana.chooses(&OURS).await;
    assert!(again.contains("This invitation was used already"));
    assert_eq!(ana.password(), *MINE);
}

#[tokio::test]
async fn the_page_says_it_is_encrypted_where_the_proxy_says_so() {
    let ana = Invited::new("https");

    let (_, page, _) = ana.sends(&format!("/invitation/{SECRET}"), "", true).await;

    assert!(page.contains("is sent encrypted."));
}

#[tokio::test]
async fn two_that_differ_or_one_too_short_change_nothing_and_ask_the_server_nothing() {
    let ana = Invited::new("wrong");
    let short = "That password is too short.";

    let differ = ana.types(&MINE, &OURS).await;
    assert!(differ.contains("These two passwords are not the same."));
    assert!(ana.chooses(&letters('a', 'k')).await.contains(short));
    let path = format!("/invitation/{SECRET}/password");
    for sent in ["nothing of the kind", &"x".repeat(9_000)] {
        assert!(ana.sends(&path, sent, false).await.1.contains(short));
    }

    assert!(ana.asked().is_empty());
    assert!(ana.claims().claims.is_empty());
    assert!(ana.chooses(&MINE).await.contains(SET));
}

/// Whoever holds no secret of the table reads one and the same page, whatever they send.
#[tokio::test]
async fn everybody_without_an_open_secret_is_told_the_same_and_the_server_is_not_asked() {
    let ana = Invited::new("strangers");
    let (_, unknown, first) = ana.sends("/invitation/unknown", "", false).await;
    assert!(unknown.contains(SHUT));

    let lapsed = Invited::new("lapsed");
    let over = table(lapsed.issued, now() - 5, false, sealed(lapsed.issued));
    lapsed.config.write(File::Table, &over.written());

    for (whose, house, secret) in [("nobody's", &ana, "unknown"), ("lapsed", &lapsed, SECRET)] {
        for (at, sent) in [
            ("", String::new()),
            ("/password", form(&MINE, &OURS)),
            ("/password", form(&MINE, &MINE)),
            ("/decline", "x=1".to_owned()),
        ] {
            let path = format!("/invitation/{secret}{at}");
            let (status, body, headers) = house.sends(&path, &sent, false).await;

            assert_eq!(
                (status, body),
                (StatusCode::OK, unknown.clone()),
                "{whose}{at}"
            );
            assert_eq!(headers, first, "{whose}{at}");
        }
        assert!(house.asked().is_empty(), "{whose}");
    }
}

/// A one-time code opens the account at the media server until its first use, and the link
/// stays good after it.
#[tokio::test]
async fn a_code_used_on_a_television_ends_and_the_link_still_takes_a_password() {
    let at = now();
    let ana = Invited::with_a_code_used("code", at).await;
    assert_eq!(ana.policy("LoginAttemptsBeforeLockout"), json!(-1));
    let used = ana.contract().claims().await.unwrap_or_default();
    assert_eq!(used.codes.first().map(|code| code.at), Some(at));

    assert!(ana.chooses(&MINE).await.contains(SET));

    assert_eq!(ana.password(), *MINE);
    assert_eq!(ana.policy("AuthenticationProviderId"), json!(OWN));
    assert_eq!(ana.policy("LoginAttemptsBeforeLockout"), json!(5));
}

/// The one who used the code and never chose a password keeps what they have, and the code
/// opens the account no more.
#[tokio::test]
async fn an_account_opened_with_a_code_is_left_as_it_is_when_its_window_closes() {
    let ana = Invited::with_a_code_used("code-lapsed", now()).await;

    let later = ana.issued + 7_300;
    assert!(passed(&ana.service, later).await);
    assert_eq!(looked(&ana.service, later + 10).await, Ok(()));

    assert_eq!(ana.policy("IsDisabled"), json!(false));
    assert_eq!(ana.policy("AuthenticationProviderId"), json!(NOBODY));
    assert_eq!(ana.policy("LoginAttemptsBeforeLockout"), json!(-1));
}

/// Declining after the code was used closes the account: what the code left behind is no sign
/// that somebody chose a password.
#[tokio::test]
async fn an_account_opened_with_a_code_can_still_be_declined() {
    let ana = Invited::with_a_code_used("code-declined", now()).await;

    let path = format!("/invitation/{SECRET}/decline");
    let (_, said, _) = ana.sends(&path, "x=1", false).await;

    assert!(said.contains("You declined the invitation"), "{said}");
    assert_eq!(ana.policy("IsDisabled"), json!(true));
    let refusals = Refusals::read(&ana.config.read(File::Refusals)).unwrap_or_default();
    assert!(refusals.of(&TokenHash::of(SECRET)).is_some());
    let after = ana.chooses(&MINE).await;
    assert!(after.contains("This invitation was declined"));
    let claimed = ana.contract().claim(SECRET, &MINE).await.ok();
    assert_eq!(claimed, Some(Claiming::NotOpen));
    assert_eq!(ana.password(), INTERIM);
}

/// Wrong passwords somebody else offered hold the account, and the link lifts that.
#[tokio::test]
async fn a_hold_for_wrong_passwords_does_not_stand_in_the_way_of_the_link() {
    let ana = Invited::new("held");
    let at = now();
    with(&ana.house, |house| {
        if let Some(policy) = house.policy.as_object_mut() {
            policy.insert("AuthenticationProviderId".to_owned(), NOBODY.into());
            policy.insert("LoginAttemptsBeforeLockout".to_owned(), (-1).into());
        }
    });
    let held = json!({
        "format": 1,
        "seen": {"at": at, "entries": []},
        "unlooked_since": null,
        "kept": [{
            "account": "known",
            "name": "ana",
            "administrator": false,
            "at": at,
            "until": at + 900,
            "standing": {"held": {"provider": OWN, "allowed": 5}},
            "refused_since": null,
        }],
        "blurred": [],
        "reconciled": true,
    });
    ana.config.write(File::Locks, &held.to_string());

    assert!(ana.chooses(&MINE).await.contains(SET));

    assert_eq!(ana.password(), *MINE);
    assert_eq!(ana.policy("AuthenticationProviderId"), json!(OWN));
    assert_eq!(looked(&ana.service, at + 901).await, Ok(()));
    assert_eq!(ana.policy("LoginAttemptsBeforeLockout"), json!(5));
}

/// Of two at once one succeeds, by whichever way they came.
#[tokio::test]
async fn of_two_claims_at_once_one_is_told_it_was_used() {
    let ana = Invited::new("twice");
    let holding = ana.contract();

    let (page, app) = tokio::join!(ana.chooses(&MINE), holding.claim(SECRET, &OURS));

    let page_won = page.contains(SET);
    assert_eq!(page.contains("used already"), !page_won);
    let (came, password) = if page_won {
        (Claiming::Used, MINE.as_str())
    } else {
        (Claiming::Claimed, OURS.as_str())
    };
    assert_eq!(app.ok(), Some(came));
    assert_eq!(ana.password(), password);
    assert_eq!(ana.claims().claims.len(), 1);
}

#[tokio::test]
async fn the_app_claims_over_the_contract_under_the_same_rules() {
    let ana = Invited::new("contract");
    let holding = ana.contract();

    let short = letters('a', 'e');
    for (secret, password, came) in [
        ("unknown", MINE.as_str(), Claiming::NotOpen),
        (SECRET, short.as_str(), Claiming::TooShort { least: 12 }),
        (SECRET, MINE.as_str(), Claiming::Claimed),
        (SECRET, MINE.as_str(), Claiming::Used),
    ] {
        assert_eq!(holding.claim(secret, password).await.ok(), Some(came));
    }

    let made = holding.claims().await.unwrap_or_default().claims;
    let made = made.first().map(|one| (one.name.clone(), one.finished));
    assert_eq!(made, Some(("Ana".to_owned(), true)));
}

/// Cut off after any of its questions, a claim either took or can be made again, unless the
/// server did not say which.
#[tokio::test]
async fn a_media_server_that_falls_silent_midway_never_costs_the_invitation_unsaid() {
    for silent_after in 0..14 {
        let ana = Invited::new(&format!("silent-{silent_after}"));
        with(&ana.house, |house| house.silent_after = silent_after);

        let said = ana.chooses(&MINE).await;
        with(&ana.house, |house| house.silent_after = usize::MAX);

        let took = ana.password() == *MINE;
        if said.contains(UNCHANGED) {
            assert!(!took, "{silent_after}");
            assert!(ana.chooses(&MINE).await.contains(SET), "{silent_after}");
        } else if said.contains(SET) {
            assert!(took, "{silent_after}");
        } else {
            assert!(said.contains("used already"), "{silent_after} {said}");
        }
    }
}

#[tokio::test]
async fn an_invitation_whose_secret_opens_no_password_is_not_open() {
    let ana = Invited::new("unsealed");
    for sealed in [None, Some("nothing sealed".to_owned())] {
        let unopened = table(ana.issued, ana.issued + 7_200, false, sealed);
        ana.config.write(File::Table, &unopened.written());

        assert!(ana.chooses(&MINE).await.contains(SHUT));
    }
    assert!(ana.asked().is_empty());
}

#[tokio::test]
async fn without_a_key_no_password_is_chosen_and_the_invitation_stands() {
    let ana = Invited::new("keyless");
    let _ = std::fs::remove_file(ana.config.0.join(File::Key.name()));

    assert!(ana.chooses(&MINE).await.contains(UNCHANGED));
    assert!(ana.claims().claims.is_empty());
}

/// A record that is there and cannot be read never reads as empty.
#[tokio::test]
async fn an_unreadable_table_or_record_of_claims_changes_nothing_and_says_so() {
    for file in [File::Table, File::Claims] {
        let ana = Invited::new(&format!("unread-{}", file.name()));
        ana.config.write(file, "not a record");

        for (path, sent) in [("", ""), ("/password", "password=a"), ("/decline", "x=1")] {
            let path = format!("/invitation/{SECRET}{path}");
            let (_, said, _) = ana.sends(&path, sent, false).await;
            assert!(said.contains("The house is not answering right now"));
        }
        let claimed = ana.contract().claim(SECRET, &MINE).await.ok();
        assert_eq!(claimed, Some(Claiming::Unchanged));
        assert!(passed(&ana.service, ana.issued + 7_300).await);
        assert_eq!(looked(&ana.service, now()).await, Ok(()));

        assert!(ana.asked().is_empty(), "{file:?}");
        assert_eq!(ana.config.read(file), "not a record");
    }
}

/// The record of waiting accounts is set aside where it cannot be read, and a fresh one
/// started.
#[tokio::test]
async fn an_unreadable_record_of_waiting_accounts_is_set_aside() {
    let ana = Invited::new("waiting-unread");
    ana.config.write(File::Waiting, "not a record");

    assert_eq!(looked(&ana.service, now()).await, Ok(()));

    let waiting = Waiting::read(&ana.config.read(File::Waiting));
    assert!(waiting.is_ok_and(|waiting| waiting.kept.len() == 1));
    let names = std::fs::read_dir(&ana.config.0);
    let aside = names.into_iter().flatten().flatten().filter(|one| {
        let name = one.file_name();
        name.to_string_lossy()
            .starts_with("waiting.json.unreadable-")
    });
    assert_eq!(aside.count(), 1);
}

/// The account a sign-in opens has to be the invited one.
#[tokio::test]
async fn a_name_that_opens_another_account_changes_no_password() {
    let ana = Invited::new("other");
    with(&ana.house, |house| house.opens = "another");

    assert!(ana.chooses(&MINE).await.contains(SHUT));
    assert_eq!(ana.password(), INTERIM);
}

/// Emby's own lock is a date, and it does not keep the link out. Emby is asked for no locks,
/// and an account that is off is never switched on.
#[tokio::test]
async fn on_emby_the_link_works_through_a_lock_and_an_account_that_is_off_stays_off() {
    for (off, said, password) in [(false, SET, MINE.as_str()), (true, SHUT, INTERIM)] {
        let ana = Invited::new(&format!("emby-{off}"));
        with(&ana.house, |house| {
            house.policy = json!({
                "IsAdministrator": false,
                "IsDisabled": off,
                "LockedOutDate": 1_798_488_279_559_i64,
            });
        });
        let address = ana.service.settings.jellyfin.to_string();
        let server = ActsOn::at(Dialect::Emby, address);
        ana.config.write(File::Server, &server.written());

        assert!(ana.chooses(&MINE).await.contains(said), "{off}");

        assert_eq!(ana.policy("IsDisabled"), json!(off));
        assert_eq!(ana.password(), password);
        assert!(ana.contract().locks().await.is_err());
    }
}

/// A media server handed over that cannot be read back is never replaced by the usual one.
#[tokio::test]
async fn a_media_server_that_cannot_be_read_back_is_not_asked() {
    let ana = Invited::new("server-unread");
    let plain = ActsOn::at(Dialect::Jellyfin, "http://media:8096".to_owned());
    for text in ["nothing".to_owned(), plain.written()] {
        ana.config.write(File::Server, &text);

        assert!(ana.chooses(&MINE).await.contains(UNCHANGED));
        assert!(ana.contract().locks().await.is_err());
    }
    let elsewhere = ActsOn::at(Dialect::Jellyfin, NOWHERE.to_owned());
    ana.config.write(File::Server, &elsewhere.written());
    assert!(ana.chooses(&MINE).await.contains(UNCHANGED));

    assert!(ana.asked().is_empty());
}

#[tokio::test]
async fn a_password_sent_too_often_is_turned_away() {
    let ana = Invited::new("limited");
    for _ in 0..100 {
        assert!(ana.types(&MINE, &OURS).await.contains("not the same"));
    }

    let path = format!("/invitation/{SECRET}/password");
    let (status, said, _) = ana.sends(&path, &form(&MINE, &MINE), false).await;
    let (stranger, _, _) = ana
        .sends("/invitation/unknown/password", &form(&MINE, &MINE), false)
        .await;

    assert_eq!(stranger, StatusCode::OK);
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(said.contains("Wait a minute, then try again."));
    assert_eq!(ana.password(), INTERIM);
}

#[tokio::test]
async fn an_account_the_media_server_no_longer_holds_is_not_open() {
    let ana = Invited::new("gone");
    with(&ana.house, |house| house.odd = Odd::Gone);

    assert!(ana.chooses(&MINE).await.contains(SHUT));
    assert!(ana.claims().claims.is_empty());
}

/// Where neither password opens the account afterwards, whether somebody has it is not known,
/// so the invitation counts as used.
#[tokio::test]
async fn a_change_that_left_neither_password_counts_as_used() {
    let ana = Invited::new("neither");
    with(&ana.house, |house| house.odd = Odd::SetsAnother);

    assert!(ana.chooses(&MINE).await.contains("used already"));

    let claims = ana.claims();
    let claim = claims.of(&TokenHash::of(SECRET));
    assert_eq!(claim.map(|claim| claim.finished), Some(false));
}

/// A record of locks that was lost is made up from the server's list, where an account whose
/// code ended is no unexplained one.
#[tokio::test]
async fn an_account_a_code_ended_on_is_not_reported_as_shut_for_no_reason() {
    let at = now();
    let ana = Invited::with_a_code_used("reconciled", at).await;
    let _ = std::fs::remove_file(ana.config.0.join(File::Locks.name()));

    assert_eq!(looked(&ana.service, at + 20).await, Ok(()));

    let locks = ana.contract().locks().await.unwrap_or_default();
    assert!(locks.locks.is_empty());
    assert!(!ana.config.read(File::Locks).is_empty());
}

/// Jellyfin says whose password moved, so where its log no longer reaches back nothing is
/// declined on a guess.
#[tokio::test]
async fn a_log_that_no_longer_reaches_back_declines_nothing() {
    let ana = Invited::new("forgets");
    with(&ana.house, |house| house.odd = Odd::Forgets);

    let path = format!("/invitation/{SECRET}/decline");
    let (_, said, _) = ana.sends(&path, "x=1", false).await;

    assert!(said.contains("Nothing was declined."));
    assert_eq!(ana.policy("IsDisabled"), json!(false));
}

/// Behind a proxy everybody has one address, so what strangers send there uses up nobody's
/// invitation.
#[tokio::test]
async fn whoever_sends_too_often_keeps_nobody_else_from_their_invitation() {
    let ana = Invited::new("crowded");
    let path = "/invitation/unknown/password";
    for _ in 0..100 {
        let _ = ana.sends(path, &form(&MINE, &OURS), false).await;
    }
    let (status, _, _) = ana.sends(path, &form(&MINE, &OURS), false).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

    assert!(ana.chooses(&MINE).await.contains(SET));
}

/// A browser lets go of the connection when somebody taps twice, or loses the network.
#[tokio::test]
async fn a_claim_whose_browser_let_go_is_finished_all_the_same() {
    let ana = Invited::new("let-go");
    let held = ana.service.recording.lock().await;
    let asking = tokio::time::timeout(Duration::from_millis(200), ana.chooses(&MINE)).await;
    assert!(asking.is_err());
    drop(held);

    let again = ana.chooses(&OURS).await;

    assert!(again.contains("used already"));
    assert_eq!(ana.password(), *MINE);
    let claims = ana.claims();
    let claim = claims.of(&TokenHash::of(SECRET));
    assert_eq!(claim.map(|claim| claim.finished), Some(true));
    ana.service.settled().await;
}

/// Every answer on an address that holds a secret is kept by nobody and named to nobody, also
/// where nothing is served there.
#[tokio::test]
async fn every_answer_forbids_keeping_and_naming_its_address() {
    let ana = Invited::new("headers");
    for (path, sent, status) in [
        ("", "x=1", StatusCode::METHOD_NOT_ALLOWED),
        ("/", "", StatusCode::NOT_FOUND),
        ("/another", "", StatusCode::NOT_FOUND),
        ("%ff", "", StatusCode::BAD_REQUEST),
    ] {
        let path = format!("/invitation/{SECRET}{path}");
        let (said, _, headers) = ana.sends(&path, sent, false).await;

        assert_eq!(said, status, "{path}");
        let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
        assert_eq!(header("cache-control"), Some("no-store"), "{path}");
        assert_eq!(header("referrer-policy"), Some("no-referrer"), "{path}");
    }
}

/// What a browser keeps in its address bar after something was sent opens the page again.
#[tokio::test]
async fn the_address_something_was_sent_to_opens_the_page() {
    let ana = Invited::new("reloaded");
    for path in ["/password", "/decline"] {
        let path = format!("/invitation/{SECRET}{path}");
        let (status, said, _) = ana.sends(&path, "", false).await;

        assert_eq!(status, StatusCode::OK);
        assert!(said.contains("value=\"Ana\""));
    }
    assert!(ana.asked().is_empty());
}

fn declining(ana: &Invited) -> Waiting {
    let waiting = Waiting::read(&ana.config.read(File::Waiting)).unwrap_or_default();
    waiting.declining(Declining {
        token: TokenHash::of(SECRET),
        account: "known".to_owned(),
        at: ana.issued,
    })
}

/// A stop after a decline was noted, before its account was off or before it was recorded.
#[tokio::test]
async fn a_decline_that_was_cut_off_is_finished_at_the_next_look() {
    for (name, odd, off) in [
        ("on", Odd::Nothing, false),
        ("off", Odd::Nothing, true),
        ("gone", Odd::Gone, false),
    ] {
        let ana = Invited::new(&format!("cut-decline-{name}"));
        with(&ana.house, |house| {
            house.odd = odd;
            if let Some(policy) = house.policy.as_object_mut() {
                policy.insert("IsDisabled".to_owned(), off.into());
            }
        });
        let gone = name == "gone";
        ana.config.write(File::Waiting, &declining(&ana).written());

        assert_eq!(looked(&ana.service, now()).await, Ok(()), "{name}");

        assert_eq!(ana.policy("IsDisabled"), json!(!gone), "{name}");
        let refusals = ana.contract().refusals().await.unwrap_or_default();
        assert_eq!(refusals.first().map(|one| one.at), Some(ana.issued));
        let waiting = Waiting::read(&ana.config.read(File::Waiting));
        assert!(waiting.is_ok_and(|waiting| waiting.declining.is_empty()));
    }
}

/// A decline is finished once the media server and the disk let it be, and is no decline where
/// the media server did not take it.
#[tokio::test]
async fn a_decline_waits_for_a_server_and_a_record_that_take_it() {
    let ana = Invited::new("held-decline");
    let decline = format!("/invitation/{SECRET}/decline");
    with(&ana.house, |house| house.silent_after = 1);
    let (_, said, _) = ana.sends(&decline, "x=1", false).await;
    assert!(said.contains("Nothing was declined."));
    let waiting = Waiting::read(&ana.config.read(File::Waiting));
    assert!(waiting.is_ok_and(|waiting| waiting.declining.is_empty()));

    ana.config.write(File::Waiting, &declining(&ana).written());
    assert_eq!(looked(&ana.service, now()).await, Err(Short::Silent));
    let _ = ana.asked();
    assert_eq!(looked(&ana.service, now()).await, Err(Short::Silent));
    with(&ana.house, |house| house.silent_after = usize::MAX);

    let blocked = |file: File| ana.config.0.join(format!("{}.writing", file.name()));
    let _ = std::fs::create_dir(blocked(File::Refusals));
    assert_eq!(looked(&ana.service, now()).await, Err(Short::Unkept));
    let _ = std::fs::remove_dir(blocked(File::Refusals));
    let _ = std::fs::create_dir(blocked(File::Waiting));
    assert_eq!(looked(&ana.service, now()).await, Err(Short::Unkept));
    let _ = std::fs::remove_dir(blocked(File::Waiting));
    assert_eq!(looked(&ana.service, now()).await, Ok(()));

    let (_, said, _) = ana.sends(&decline, "x=1", false).await;
    assert!(said.contains("This invitation was declined"));
}

#[tokio::test]
async fn nothing_is_declined_that_could_not_be_noted_first() {
    let ana = Invited::new("unnoted-decline");
    let blocked = format!("{}.writing", File::Waiting.name());
    let _ = std::fs::create_dir(ana.config.0.join(blocked));

    let path = format!("/invitation/{SECRET}/decline");
    let (_, said, _) = ana.sends(&path, "x=1", false).await;

    assert!(said.contains("Nothing was declined."));
    assert_eq!(ana.policy("IsDisabled"), json!(false));
}

/// Somebody who signed in with their code just before the window closed has the account, also
/// where the service only looks after it did.
#[tokio::test]
async fn a_code_used_just_before_the_window_closed_is_looked_at_before_anything_is_taken_back() {
    let ana = Invited::by("last-moment", true);
    let closes = ana.issued + 7_200;
    with(&ana.house, |house| house.signed_in = Some(closes - 5));

    assert_eq!(looked(&ana.service, closes + 5).await, Ok(()));

    assert_eq!(ana.policy("IsDisabled"), json!(false));
    assert_eq!(ana.policy("AuthenticationProviderId"), json!(NOBODY));
}

/// What was set aside of one media server's accounts is kept while another is acted on, also
/// under the same address, and the key of the one never goes to the other.
#[tokio::test]
async fn a_move_to_another_media_server_and_back_loses_nothing() {
    let ana = Invited::new("moved");
    assert_eq!(looked(&ana.service, now()).await, Ok(()));
    let kept = ana.config.read(File::Waiting);
    assert!(kept.contains("known"));
    with(&ana.house, |house| house.odd = Odd::Gone);
    let claims = ana.config.read(File::Claims);
    ana.config
        .write(File::Table, &Table::of(LEAST, Vec::new()).written());

    assert_eq!(looked(&ana.service, now()).await, Ok(()));

    assert_eq!(ana.config.read(File::Waiting), kept);
    assert_eq!(ana.config.read(File::Claims), claims);
    let pins = vec!["ab".repeat(32)];
    let blocked = ana
        .config
        .0
        .join(format!("{}.writing", File::Server.name()));
    let _ = std::fs::create_dir(&blocked);
    let elsewhere = ActedOn {
        native: "jellyfin".to_owned(),
        address: NOWHERE.to_owned(),
    };
    let cut = ana.contract().hold("another", &pins, Some(elsewhere)).await;
    assert!(cut.is_err());
    assert_eq!(ana.config.read(File::Key), "");
    assert_eq!(looked(&ana.service, now()).await, Err(Short::Unhanded));
    assert_eq!(ana.config.read(File::Waiting), kept);
}

/// A move that cannot take the key of the server before away takes no other server.
#[tokio::test]
async fn a_move_whose_key_cannot_be_taken_away_is_refused() {
    let ana = Invited::new("unmoved");
    let key = ana.config.0.join(File::Key.name());
    let _ = std::fs::remove_file(&key);
    let _ = std::fs::create_dir_all(key.join("held"));
    let elsewhere = ActedOn {
        native: "jellyfin".to_owned(),
        address: NOWHERE.to_owned(),
    };

    let pins = ["ab".repeat(32)];
    let moved = ana.contract().hold("another", &pins, Some(elsewhere)).await;

    assert!(moved.is_err());
    assert_eq!(ana.config.read(File::Server), "");
}

/// Switched off for a lost device, an account takes no password through its old link, nor where
/// its code ended or a claim was cut off.
#[tokio::test]
async fn an_account_that_is_off_takes_no_password_through_its_link() {
    let plain = Invited::new("lost");
    let coded = Invited::with_a_code_used("lost-code", now()).await;
    for ana in [plain, coded] {
        with(&ana.house, |house| {
            if let Some(policy) = house.policy.as_object_mut() {
                policy.insert("IsDisabled".to_owned(), true.into());
            }
        });

        assert!(ana.chooses(&MINE).await.contains(SHUT));
        let claimed = ana.contract().claim(SECRET, &MINE).await.ok();
        assert_eq!(claimed, Some(Claiming::NotOpen));

        assert_eq!(ana.policy("IsDisabled"), json!(true));
        assert_eq!(ana.password(), INTERIM);
    }
}

/// Where which media server was acted on cannot be read, its key goes all the same.
#[tokio::test]
async fn a_move_from_a_server_that_cannot_be_read_takes_its_key_away() {
    let ana = Invited::new("moved-unread");
    ana.config.write(File::Server, "no server");
    ana.config.write(File::Waiting, "kept");
    let elsewhere = ActedOn {
        native: "jellyfin".to_owned(),
        address: NOWHERE.to_owned(),
    };
    let blocked = format!("{}.writing", File::Pins.name());
    let _ = std::fs::create_dir(ana.config.0.join(blocked));

    let pins = ["ab".repeat(32)];
    let moved = ana.contract().hold("another", &pins, Some(elsewhere)).await;

    assert!(moved.is_err());
    assert_eq!(ana.config.read(File::Key), "");
    assert_eq!(ana.config.read(File::Waiting), "kept");
}

/// Where the record of refusals can be neither read nor set aside, a decline that was cut off
/// stays noted and nothing is written over.
#[cfg(unix)]
#[tokio::test]
async fn a_decline_that_cannot_be_recorded_stays_noted() {
    use std::os::unix::fs::PermissionsExt;

    let ana = Invited::new("decline-stuck");
    let noted = declining(&ana).written();
    ana.config.write(File::Waiting, &noted);
    ana.config.write(File::Refusals, "not a record");
    let mode =
        |mode| std::fs::set_permissions(&ana.config.0, std::fs::Permissions::from_mode(mode));
    let _ = mode(0o555);

    let looked = looked(&ana.service, now()).await;
    let _ = mode(0o755);

    assert_eq!(looked, Err(Short::Unkept));
    assert_eq!(ana.config.read(File::Refusals), "not a record");
    assert_eq!(ana.config.read(File::Waiting), noted);
}

/// Without the record of waiting accounts it is not known which code ended, so nothing is
/// declined on a guess.
#[tokio::test]
async fn nothing_is_declined_while_the_record_of_waiting_accounts_cannot_be_read() {
    let ana = Invited::new("decline-unread");
    ana.config.write(File::Waiting, "not a record");

    let path = format!("/invitation/{SECRET}/decline");
    let (_, said, _) = ana.sends(&path, "x=1", false).await;

    assert!(said.contains("not answering right now"));
    assert_eq!(ana.policy("IsDisabled"), json!(false));
}

/// A record of locks that cannot be read is not written over because the media server is
/// silent.
#[tokio::test]
async fn a_silent_look_leaves_an_unreadable_record_of_locks_as_it_is() {
    let ana = Invited::new("locks-unread");
    ana.config.write(File::Locks, "not a record");
    ana.config.write(File::Waiting, &declining(&ana).written());
    with(&ana.house, |house| house.silent_after = 0);

    assert_eq!(looked(&ana.service, now()).await, Err(Short::Silent));

    assert_eq!(ana.config.read(File::Locks), "not a record");
}

/// A decline cut off on an account the media server refuses holds up nobody else, and one
/// whose invitation the core offers no more is dropped.
#[tokio::test]
async fn an_unfinished_decline_holds_up_nobody_and_outlives_no_reissue() {
    let ana = Invited::new("decline-refused");
    for odd in [Odd::Refuses, Odd::Another] {
        with(&ana.house, |house| house.odd = odd);
        ana.config.write(File::Waiting, &declining(&ana).written());

        assert_eq!(looked(&ana.service, now()).await, Ok(()));

        let waiting = Waiting::read(&ana.config.read(File::Waiting));
        assert!(waiting.is_ok_and(|waiting| waiting.declining.len() == 1));
        assert_eq!(ana.policy("IsDisabled"), json!(false));
    }

    with(&ana.house, |house| house.odd = Odd::Nothing);
    ana.config
        .write(File::Table, &Table::of(LEAST, Vec::new()).written());
    assert_eq!(looked(&ana.service, now()).await, Ok(()));

    let waiting = Waiting::read(&ana.config.read(File::Waiting));
    assert!(waiting.is_ok_and(|waiting| waiting.declining.is_empty()));
    assert_eq!(ana.policy("IsDisabled"), json!(false));
}

/// Where the use of a code cannot be recorded, nothing is taken back on the guess that nobody
/// came.
#[tokio::test]
async fn nothing_is_taken_back_while_the_use_of_a_code_cannot_be_recorded() {
    let ana = Invited::by("unnoted-use", true);
    let closes = ana.issued + 7_200;
    with(&ana.house, |house| house.signed_in = Some(closes - 5));
    let blocked = ana
        .config
        .0
        .join(format!("{}.writing", File::Waiting.name()));
    let _ = std::fs::create_dir(&blocked);

    assert_eq!(looked(&ana.service, closes + 5).await, Err(Short::Unkept));
    assert_eq!(ana.policy("IsDisabled"), json!(false));

    let _ = std::fs::remove_dir(&blocked);
    assert_eq!(looked(&ana.service, closes + 15).await, Ok(()));
    assert_eq!(ana.policy("IsDisabled"), json!(false));
}

/// A body that was announced and never comes.
struct Never;

impl axum::body::HttpBody for Never {
    type Data = axum::body::Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        std::task::Poll::Pending
    }
}

/// Somebody who never sends the form gives their place back after ten seconds, and nothing
/// changed.
#[tokio::test(start_paused = true)]
async fn a_form_that_never_comes_is_not_waited_for() {
    let ana = Invited::new("no-form");
    let request = axum::http::Request::post(format!("/invitation/{SECRET}/password"))
        .header("content-type", "application/x-www-form-urlencoded")
        .extension(ConnectInfo(SocketAddr::from(([192, 168, 1, 20], 4_000))))
        .body(axum::body::Body::new(Never));
    let Ok(request) = request else {
        return;
    };

    let answered = routes(ana.service.clone()).oneshot(request).await;

    assert_eq!(
        answered.ok().map(|answer| answer.status()),
        Some(StatusCode::REQUEST_TIMEOUT)
    );
    assert!(ana.asked().is_empty());
}

/// A hold for wrong passwords that is over does not bring back a code that ended meanwhile.
#[tokio::test]
async fn a_hold_that_is_lifted_leaves_an_ended_code_ended() {
    let ana = Invited::with_a_code_used("held-code", now()).await;
    let lock = Lock {
        account: "known".to_owned(),
        name: None,
        administrator: false,
        at: ana.issued,
        until: ana.issued,
        standing: Standing::Held(SetAside {
            provider: OWN.to_owned(),
            allowed: 5,
        }),
        refused_since: None,
    };
    let locks = Locks::default().looked_at((1, ana.issued), Some(lock));
    ana.config.write(File::Locks, &locks.written());

    assert_eq!(looked(&ana.service, now()).await, Ok(()));

    let locks = Locks::read(&ana.config.read(File::Locks)).unwrap_or_default();
    assert!(locks.unfinished().is_empty());
    assert_eq!(ana.policy("AuthenticationProviderId"), json!(NOBODY));
    assert_eq!(ana.policy("LoginAttemptsBeforeLockout"), json!(-1));
}

/// The core hands its key over again at every start. Where it names the server acted on
/// already, nothing is taken away first.
#[tokio::test]
async fn a_hold_that_names_the_same_server_keeps_the_key_until_it_is_replaced() {
    let ana = Invited::new("same-server");
    let blocked = ana.config.0.join(format!("{}.writing", File::Pins.name()));
    let _ = std::fs::create_dir(&blocked);
    let same = ActedOn {
        native: "jellyfin".to_owned(),
        address: ana.service.settings.jellyfin.to_string(),
    };

    let pins = ["ab".repeat(32)];
    let held = ana.contract().hold("another", &pins, Some(same)).await;

    assert!(held.is_err());
    assert_eq!(ana.config.read(File::Key), "the-key\n");
}

/// While the record of waiting accounts cannot be written, somebody whose hold is over is let
/// in again all the same.
#[tokio::test]
async fn a_hold_that_is_over_is_lifted_while_another_record_cannot_be_written() {
    let ana = Invited::new("lifted-unnoted");
    with(&ana.house, |house| {
        if let Some(policy) = house.policy.as_object_mut() {
            policy.insert("AuthenticationProviderId".to_owned(), json!(NOBODY));
        }
    });
    let lock = Lock {
        account: "known".to_owned(),
        name: None,
        administrator: false,
        at: ana.issued,
        until: ana.issued,
        standing: Standing::Held(SetAside {
            provider: OWN.to_owned(),
            allowed: 5,
        }),
        refused_since: None,
    };
    let locks = Locks::default().looked_at((1, ana.issued), Some(lock));
    ana.config.write(File::Locks, &locks.written());
    ana.config.write(File::Waiting, &declining(&ana).written());
    ana.config
        .write(File::Table, &Table::of(LEAST, Vec::new()).written());
    let blocked = ana
        .config
        .0
        .join(format!("{}.writing", File::Waiting.name()));
    let _ = std::fs::create_dir(&blocked);

    assert_eq!(looked(&ana.service, now()).await, Err(Short::Unkept));

    assert_eq!(ana.policy("AuthenticationProviderId"), json!(OWN));
}
