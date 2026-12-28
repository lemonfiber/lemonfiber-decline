use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use super::super::{locking, looked, said, wait_after, LOOK, LOOK_AT_MOST};
use super::{now, served, service, Config, NOWHERE};
use crate::formats::decline::{File, Refusal, Refusals, TokenHash};
use crate::formats::lock::{Locks, Standing, Untold};
use crate::limit::Limit;
use crate::locking::Short;

type Policy = Arc<Mutex<Value>>;

/// A media server that locked the account `known` at `fell`, and takes its policy as written.
fn house(config: &Config, fell: u64) -> (String, Policy) {
    let policy: Policy = Arc::new(Mutex::new(json!({
        "IsAdministrator": false,
        "IsDisabled": true,
        "InvalidLoginAttemptCount": 5,
        "LoginAttemptsBeforeLockout": 5,
        "AuthenticationProviderId": "own",
    })));
    let date = crate::jellyfin::iso(fell);
    let app = Router::new()
        .route(
            "/Users/{id}",
            get(|State(policy): State<Policy>| async move {
                let policy = policy.lock().map(|one| one.clone()).unwrap_or_default();
                Json(json!({"Id": "known", "Name": "ana", "Policy": policy}))
            }),
        )
        .route(
            "/System/ActivityLog/Entries",
            get(move || async move {
                Json(json!({"Items": [
                    {"Id": 1, "Type": "UserLockedOut", "UserId": "known", "Date": date}
                ]}))
            }),
        )
        .route(
            "/Users/{id}/Policy",
            post(
                |State(policy): State<Policy>, Json(body): Json<Value>| async move {
                    if let Ok(mut held) = policy.lock() {
                        *held = body;
                    }
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(policy.clone());
    config.write(File::Key, "the-key\n");
    (served(config, app), policy)
}

fn off(policy: &Policy) -> bool {
    policy
        .lock()
        .is_ok_and(|policy| policy.get("IsDisabled") == Some(&json!(true)))
}

fn standing(config: &Config) -> Option<Standing> {
    Locks::read(&config.read(File::Locks))
        .ok()?
        .kept
        .last()
        .map(|lock| lock.standing.clone())
}

fn unlooked(config: &Config) -> Option<u64> {
    Locks::read(&config.read(File::Locks)).ok()?.unlooked_since
}

#[tokio::test]
async fn an_account_the_server_locked_is_held_and_let_in_again_after_a_quarter_of_an_hour() {
    let config = Config::new("locked");
    let at = now();
    let (server, policy) = house(&config, at);
    let service = service(&config, &server, Limit::standard());

    assert_eq!(looked(&service, at + 5).await, Ok(()));
    assert!(!off(&policy));
    assert!(matches!(standing(&config), Some(Standing::Held(_))));
    assert_eq!(config.mode(File::Locks), 0o600);

    assert_eq!(looked(&service, at + 15 * 60).await, Ok(()));
    assert_eq!(standing(&config), Some(Standing::Lifted));
    assert!(policy.lock().is_ok_and(|policy| {
        policy.get("AuthenticationProviderId") == Some(&json!("own"))
            && policy.get("InvalidLoginAttemptCount") == Some(&json!(0))
    }));
}

#[tokio::test]
async fn the_service_takes_a_lock_over_as_soon_as_it_starts() {
    let config = Config::new("locked-start");
    let (server, policy) = house(&config, now());
    let service = service(&config, &server, Limit::standard());

    let _ = tokio::time::timeout(Duration::from_secs(3), locking(service)).await;

    assert!(!off(&policy));
}

#[tokio::test]
async fn an_invited_account_that_was_declined_stays_off() {
    let config = Config::new("locked-declined").with_invitation();
    let at = now();
    let declined = Refusals::default().with(Refusal {
        token: TokenHash::of("token"),
        account: "known".to_owned(),
        at,
    });
    config.write(File::Refusals, &declined.written());
    let (server, policy) = house(&config, at);

    let ended = looked(&service(&config, &server, Limit::standard()), at).await;

    assert_eq!(ended, Ok(()));
    assert!(off(&policy));
    assert_eq!(standing(&config), None);
}

#[tokio::test]
async fn an_invited_account_whose_records_cannot_be_read_stays_off() {
    for file in [File::Refusals, File::Lapses, File::Table] {
        let config = Config::new("locked-unread").with_invitation();
        config.write(file, "half a rec");
        let at = now();
        let (server, policy) = house(&config, at);

        let ended = looked(&service(&config, &server, Limit::standard()), at).await;

        assert_eq!(ended, Ok(()), "{file:?}");
        assert!(off(&policy), "{file:?}");
        assert_eq!(
            standing(&config),
            Some(Standing::NotTold(Untold::Unread)),
            "{file:?}"
        );
    }
}

#[tokio::test]
async fn an_open_invitation_and_an_account_nobody_invited_are_let_in_again() {
    let invited = Config::new("locked-open").with_invitation();
    let stranger = Config::new("locked-stranger");
    stranger.write(File::Refusals, "half a rec");
    for config in [invited, stranger] {
        let at = now();
        let (server, policy) = house(&config, at);

        let ended = looked(&service(&config, &server, Limit::standard()), at).await;

        assert_eq!(ended, Ok(()));
        assert!(!off(&policy));
    }
}

#[tokio::test]
async fn a_record_of_locks_that_cannot_be_read_is_set_aside_and_never_taken_for_none() {
    let config = Config::new("locked-half");
    config.write(File::Locks, "half a rec");
    let at = now();
    let (server, _) = house(&config, at);

    let ended = looked(&service(&config, &server, Limit::standard()), at).await;

    assert_eq!(ended, Ok(()));
    let prefix = format!("{}.{}-", File::Locks.name(), crate::holding::SET_ASIDE);
    let kept = std::fs::read_dir(&config.0)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().starts_with(&prefix));
    assert!(kept);
    assert!(matches!(standing(&config), Some(Standing::Held(_))));
}

#[tokio::test]
async fn with_no_key_nothing_is_asked_and_a_silent_server_is_told_apart() {
    let config = Config::new("locked-silent");
    let service = service(&config, NOWHERE, Limit::standard());
    assert_eq!(looked(&service, now()).await, Ok(()));

    config.write(File::Key, "the-key\n");
    config.write(File::Pins, &format!("{}\n", "ab".repeat(32)));
    let at = now();
    for later in [0, 20] {
        assert_eq!(looked(&service, at + later).await, Err(Short::Silent));
        assert_eq!(unlooked(&config), Some(at));
    }

    let (server, _) = house(&config, at);
    let answering = super::service(&config, &server, Limit::standard());
    assert_eq!(looked(&answering, at + 40).await, Ok(()));
    assert_eq!(unlooked(&config), None);
}

#[test]
fn looks_grow_rarer_while_the_server_is_silent_and_go_back_once_it_answers() {
    let silent = Some(Short::Silent);

    assert_eq!(wait_after(LOOK, silent), LOOK * 2);
    assert_eq!(wait_after(LOOK * 4, silent), LOOK_AT_MOST);
    assert_eq!(wait_after(LOOK_AT_MOST, silent), LOOK_AT_MOST);
    assert_eq!(wait_after(LOOK_AT_MOST, None), LOOK);
}

#[test]
fn each_way_a_look_ends_is_said_in_its_own_words() {
    assert!(said(None).contains("looked for again"));
    assert!(said(Some(Short::Silent)).contains("does not answer"));
    assert!(said(Some(Short::Unkept)).contains("cannot be written"));
}
