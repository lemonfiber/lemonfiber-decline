//! What is sent as the person, to each media server, and what its answers are taken for.

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use super::log::answering;
use super::{jellyfin, nowhere, Dialect, MediaServer};
use crate::claiming::{Person as _, SignedIn};
use crate::locking::Not;

/// One question: where it went, the headers that say who asks, and its body.
type Question = (String, Vec<(String, String)>, Value);
type Heard = Arc<Mutex<Vec<Question>>>;

const WHO: [&str; 3] = ["authorization", "x-emby-authorization", "x-emby-token"];

/// A media server that answers everything with `answer`, and what it heard.
fn saying(status: StatusCode, answer: Value) -> (MediaServer, Heard) {
    let heard = Heard::default();
    let listening = move |State(heard): State<Heard>,
                          at: Uri,
                          headers: HeaderMap,
                          Json(body): Json<Value>| async move {
        let who = WHO.iter().filter_map(|name| {
            let said = headers.get(*name)?.to_str().ok()?;
            Some(((*name).to_owned(), said.to_owned()))
        });
        if let Ok(mut heard) = heard.lock() {
            heard.push((at.path().to_owned(), who.collect(), body));
        }
        (status, Json(answer))
    };
    let app = Router::new().fallback(listening).with_state(heard.clone());
    (jellyfin(answering(app)), heard)
}

/// The characters from `first` to `last`: a password of a test, written out nowhere.
fn letters(first: char, last: char) -> String {
    (first..=last).collect()
}

fn session() -> SignedIn {
    SignedIn {
        account: "known".to_owned(),
        token: "the-session".to_owned(),
    }
}

/// Never the key this service holds: each step is the person's own.
#[tokio::test]
async fn every_step_is_asked_as_the_person_in_each_servers_own_way() {
    let (until_now, mine) = (letters('A', 'P'), letters('a', 'p'));
    for dialect in [Dialect::Jellyfin, Dialect::Emby] {
        let opened = json!({"User": {"Id": "known"}, "AccessToken": "the-session"});
        let (mut server, heard) = saying(StatusCode::OK, opened);
        server.dialect = dialect;

        let signed = server.sign_in("ana", &until_now).await.ok().flatten();
        assert_eq!(
            signed.map(|one| (one.account, one.token)),
            Some(("known".to_owned(), "the-session".to_owned()))
        );
        assert_eq!(server.choose(&session(), &until_now, &mine).await, Ok(()));
        assert_eq!(server.sign_out(session()).await, Ok(()));

        let heard = heard.lock().map(|one| one.clone()).unwrap_or_default();
        let asked: Vec<(&str, &Value)> = heard.iter().map(|one| (one.0.as_str(), &one.2)).collect();
        assert_eq!(
            asked,
            [
                (
                    "/Users/AuthenticateByName",
                    &json!({"Username": "ana", "Pw": until_now})
                ),
                (
                    "/Users/known/Password",
                    &json!({"CurrentPw": until_now, "NewPw": mine})
                ),
                ("/Sessions/Logout", &Value::Null),
            ]
        );
        for (step, (_, who, _)) in heard.iter().enumerate() {
            let names: Vec<&str> = who.iter().map(|one| one.0.as_str()).collect();
            let said = format!("{who:?}");
            assert!(!said.contains("the-key"));
            assert_eq!(said.contains("the-session"), step > 0);
            assert!(said.contains("DeviceId=\\\"lemonfiber-invitation\\\""));
            match dialect {
                Dialect::Jellyfin => assert_eq!(names, ["authorization"]),
                Dialect::Emby if step == 0 => assert_eq!(names, ["x-emby-authorization"]),
                Dialect::Emby => assert_eq!(names, ["x-emby-authorization", "x-emby-token"]),
            }
        }
    }
}

#[tokio::test]
async fn only_a_refused_password_reads_as_one_that_does_not_open_the_account() {
    let (one, two) = (letters('A', 'P'), letters('a', 'p'));
    let (server, _) = saying(StatusCode::UNAUTHORIZED, Value::Null);
    let refused = server.sign_in("ana", &one).await;
    assert!(refused.is_ok_and(|signed| signed.is_none()));

    for (status, answer, not) in [
        (StatusCode::FORBIDDEN, json!({}), Not::Given),
        (StatusCode::SERVICE_UNAVAILABLE, json!({}), Not::Answered),
        (StatusCode::OK, json!({"User": {"Id": "known"}}), Not::Given),
        (StatusCode::OK, json!({"AccessToken": "one"}), Not::Given),
    ] {
        let (server, _) = saying(status, answer);
        assert_eq!(server.sign_in("ana", &one).await.err(), Some(not));
    }

    let away = jellyfin(nowhere());
    assert_eq!(away.sign_in("ana", &one).await.err(), Some(Not::Answered));
    assert_eq!(
        away.choose(&session(), &one, &two).await,
        Err(Not::Answered)
    );
    assert_eq!(away.sign_out(session()).await, Err(Not::Answered));
}

/// A server whose policy of `known` is `policy`, and every policy it was given.
fn watched(policy: Value) -> (MediaServer, Arc<Mutex<Vec<Value>>>) {
    let written = Arc::new(Mutex::new(Vec::new()));
    let taken = written.clone();
    let app = Router::new()
        .route(
            "/Users/{id}",
            get(|| async move { Json(json!({"Id": "known", "Policy": policy})) }),
        )
        .route(
            "/Users/{id}/Policy",
            post(|Json(policy): Json<Value>| async move {
                if let Ok(mut taken) = taken.lock() {
                    taken.push(policy);
                }
                StatusCode::NO_CONTENT
            }),
        );
    let mut server = jellyfin(answering(app));
    server.dialect = Dialect::Emby;
    (server, written)
}

/// Switched off nothing else of it changes. Switched on, a lock for wrong passwords goes with it.
#[tokio::test]
async fn an_account_is_switched_off_and_on_with_the_rest_of_it_as_it_was() {
    let policy = |off: bool, at: i64, wrong: i64| {
        json!({
            "IsDisabled": off,
            "LockedOutDate": at,
            "InvalidLoginAttemptCount": wrong,
            "EnableAllFolders": false,
        })
    };
    let (mut server, written) = watched(json!({}));
    assert!(server.leaves_sessions());

    let off = server.switched("known", policy(false, 7, 3), true).await;
    let on = server.switched("known", policy(true, 7, 3), false).await;

    assert_eq!((off, on), (Ok(()), Ok(())));
    let given = written.lock().map(|one| one.clone()).unwrap_or_default();
    assert_eq!(given, [policy(true, 7, 3), policy(false, 0, 0)]);
    server.dialect = Dialect::Jellyfin;
    assert!(!server.leaves_sessions());
}

#[tokio::test]
async fn only_an_account_the_server_locked_itself_is_let_in() {
    let policy =
        |at: i64| json!({"IsAdministrator": false, "IsDisabled": false, "LockedOutDate": at});
    let locked = policy(1_798_691_600_256);
    let (server, written) = watched(locked.clone());
    assert_eq!(server.let_in("known").await, Ok(()));
    let given = written.lock().map(|one| one.clone()).unwrap_or_default();
    assert_eq!(given, [policy(0)]);

    for (field, value) in [
        ("IsDisabled", json!(true)),
        ("IsAdministrator", json!(true)),
        ("LockedOutDate", json!(0)),
    ] {
        let (server, written) = watched(crate::policy::with(locked.clone(), [(field, value)]));
        assert_eq!(server.let_in("known").await, Ok(()));
        assert!(written.lock().is_ok_and(|one| one.is_empty()), "{field}");
    }
}
