use std::sync::{Arc, Mutex};

use crate::formats::decline::Key;
use crate::formats::server::Dialect;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use lemonfiber_pinned::Https;
use serde_json::{Value, json};

mod listing;
mod log;
mod person;

use super::{
    By, LOCKED_OUT, MediaServer, Server, Silent, account, claimed, disabled, is, iso, locked,
    seconds,
};
use crate::locking::{Entry, Locking as _, Not};

#[test]
fn an_account_is_read_from_its_policy() {
    let user =
        json!({"Id": "8c7a", "Policy": {"IsAdministrator": false, "IsDisabled": true, "X": 1}});

    let read = account(&user);

    assert_eq!(read.as_ref().map(|one| one.administrator), Some(false));
    assert_eq!(read.as_ref().map(|one| one.disabled), Some(true));
    assert_eq!(
        read.and_then(|one| one.policy.get("X").cloned()),
        Some(json!(1))
    );
}

#[test]
fn an_account_with_no_policy_cannot_be_read() {
    assert!(account(&json!({"Id": "8c7a"})).is_none());
    assert!(account(&json!({"Policy": {"IsDisabled": false}})).is_none());
}

#[test]
fn an_account_carries_the_id_the_server_answered_with_where_it_gave_one() {
    let policy = json!({"IsAdministrator": false});

    assert_eq!(
        account(&json!({"Id": "8c7a", "Policy": policy.clone()})).and_then(|one| one.id),
        Some("8c7a".to_owned())
    );
    assert_eq!(
        account(&json!({"Policy": policy})).map(|one| one.id),
        Some(None)
    );
}

#[test]
fn an_account_says_whether_jellyfin_another_provider_or_nobody_signs_it_in() {
    let named =
        |policy: Value| account(&json!({"Id": "1", "Policy": policy})).map(|one| one.signed_in_by);
    let by = |provider: Value| {
        named(json!({"IsAdministrator": false, "AuthenticationProviderId": provider}))
    };
    let own = "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider";
    let other = "Jellyfin.Plugin.LDAP_Auth.LdapAuthenticationProviderPlugin";

    assert_eq!(named(json!({"IsAdministrator": false})), Some(By::Own));
    for provider in [
        json!(null),
        json!(""),
        json!(own),
        json!(own.to_uppercase()),
    ] {
        assert_eq!(by(provider), Some(By::Own));
    }
    assert_eq!(by(json!(other)), Some(By::Another));
    let nobody = "jellyfin.server.implementations.users.InvalidAuthProvider";
    assert_eq!(by(json!(nobody)), Some(By::Nobody));
}

/// Jellyfin 10.11 writes a sign-in down as the last activity alone.
#[test]
fn somebody_was_last_in_an_account_at_the_later_of_the_two_moments_named() {
    let last_in = |login: Value, activity: Value| {
        account(
            &json!({"LastLoginDate": login, "LastActivityDate": activity,
            "Policy": {"IsAdministrator": false}}),
        )
        .and_then(|one| one.last_in)
    };
    let (early, late) = ("2026-10-03T10:00:00Z", "2026-10-03T11:00:00Z");

    assert_eq!(last_in(json!(null), json!(null)), None);
    assert_eq!(last_in(json!(null), json!(late)), seconds(late));
    assert_eq!(last_in(json!(late), json!(early)), seconds(late));
    assert_eq!(last_in(json!(early), json!("one day")), Some(u64::MAX));
}

#[test]
fn an_account_signed_in_to_or_used_has_been_seen_and_one_neither_has_not() {
    let policy = json!({"IsAdministrator": false});
    let seen = |user: Value| account(&user).map(|one| one.seen);

    assert_eq!(
        seen(json!({"Id": "1", "Policy": policy.clone()})),
        Some(false)
    );
    assert_eq!(
        seen(
            json!({"Id": "1", "LastLoginDate": null, "LastActivityDate": null, "Policy": policy.clone()})
        ),
        Some(false)
    );
    assert_eq!(
        seen(json!({"Id": "1", "LastLoginDate": "2026-10-03T10:00:00Z", "Policy": policy.clone()})),
        Some(true)
    );
    assert_eq!(
        seen(json!({"Id": "1", "LastActivityDate": "2026-10-03T10:00:00Z", "Policy": policy})),
        Some(true)
    );
}

#[test]
fn a_password_moved_after_the_invitation_is_a_claim() {
    let entries = [
        json!({"Type": "UserPasswordChanged", "UserId": "8c7a-0001", "Date": "2026-10-03T10:00:00.1234567Z"}),
    ];
    let issued = seconds("2026-10-03T09:00:00Z").unwrap_or_default();

    assert!(claimed(&entries, "8C7A0001", issued));
}

#[test]
fn a_password_moved_before_the_invitation_or_on_another_account_is_not() {
    let entries = [
        json!({"Type": "UserPasswordChanged", "UserId": "8c7a0001", "Date": "2026-10-03T08:00:00Z"}),
        json!({"Type": "UserPasswordChanged", "UserId": "ffff", "Date": "2026-10-03T10:00:00Z"}),
        json!({"Type": "UserCreated", "UserId": "8c7a0001", "Date": "2026-10-03T10:00:00Z"}),
    ];
    let issued = seconds("2026-10-03T09:00:00Z").unwrap_or_default();

    assert!(!claimed(&entries, "8c7a0001", issued));
}

#[test]
fn a_password_moved_at_a_time_that_cannot_be_read_is_a_claim() {
    let issued = seconds("2026-10-03T09:00:00Z").unwrap_or_default();

    for date in [json!("yesterday"), json!(null), json!(7)] {
        let entry = json!({"Type": "UserPasswordChanged", "UserId": "8c7a0001", "Date": date});
        assert!(claimed(&[entry], "8c7a0001", issued));
    }
}

#[test]
fn a_policy_is_written_back_whole_with_only_disabled_set() {
    let policy =
        disabled(json!({"IsDisabled": false, "IsAdministrator": false, "MaxParentalRating": 12}));

    assert_eq!(
        policy,
        json!({"IsDisabled": true, "IsAdministrator": false, "MaxParentalRating": 12})
    );
}

#[test]
fn dates_go_out_and_come_back_as_the_same_second() {
    assert_eq!(iso(1_790_812_800), "2026-10-01T00:00:00Z");
    assert_eq!(seconds("2026-10-01T00:00:00Z"), Some(1_790_812_800));
    assert_eq!(seconds("not a date"), None);
}

/// What the fake server was sent.
#[derive(Default)]
struct Heard {
    authorisation: Vec<String>,
    policies: Vec<Value>,
    removed: Vec<String>,
}

type Ear = Arc<Mutex<Heard>>;

/// Where a fake server answers over TLS, and the SHA-256 of the certificate it presents.
#[derive(Clone)]
struct Reached {
    base: String,
    pin: String,
}

/// An HTTPS address nothing answers at.
fn nowhere() -> Reached {
    Reached {
        base: "https://127.0.0.1:9".to_owned(),
        pin: "ab".repeat(32),
    }
}

fn fake(status: StatusCode) -> (Reached, Ear) {
    let heard: Ear = Arc::default();
    let user = move |State(heard): State<Ear>, headers: HeaderMap, Path(id): Path<String>| async move {
        if let Ok(mut heard) = heard.lock() {
            heard.authorisation.push(
                headers
                    .get("Authorization")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_owned(),
            );
        }
        match (status, id.as_str()) {
            (StatusCode::OK, "known") => (
                StatusCode::OK,
                Json(json!({"Id": "known", "Policy": {"IsAdministrator": false}})),
            ),
            (StatusCode::OK, _) => (StatusCode::NOT_FOUND, Json(json!({}))),
            (other, _) => (other, Json(json!({}))),
        }
    };
    let policy = |State(heard): State<Ear>, Path(id): Path<String>, Json(body): Json<Value>| async move {
        if id == "refuses" {
            return StatusCode::FORBIDDEN;
        }
        if let Ok(mut heard) = heard.lock() {
            heard.policies.push(body);
        }
        StatusCode::NO_CONTENT
    };
    let remove = |State(heard): State<Ear>, Path(id): Path<String>| async move {
        if id == "refuses" {
            return StatusCode::FORBIDDEN;
        }
        if let Ok(mut heard) = heard.lock() {
            heard.removed.push(id);
        }
        StatusCode::NO_CONTENT
    };
    let entries = || async {
        Json(json!({"TotalRecordCount": 2, "Items": [
            {"Type": "UserPasswordChanged", "UserId": "known", "Date": "2026-10-03T10:00:00Z"},
            {"Type": "UserCreated", "UserId": "known", "Date": "2026-10-03T08:00:00Z"}
        ]}))
    };
    let app = Router::new()
        .route("/Users/{id}", get(user).merge(delete(remove)))
        .route("/Users/{id}/Policy", post(policy))
        .route("/System/ActivityLog/Entries", get(entries))
        .with_state(heard.clone());
    let Some(served) = lemonfiber_pinned::fake::tls(app) else {
        return (nowhere(), heard);
    };
    (
        Reached {
            base: served.base.to_string(),
            pin: served.pin,
        },
        heard,
    )
}

fn jellyfin(reached: Reached) -> MediaServer {
    MediaServer {
        dialect: Dialect::Jellyfin,
        base: Https::parse(&reached.base).unwrap_or_else(|| unreachable!("an HTTPS address")),
        key: Key::read("the-key").unwrap_or_else(|_| unreachable!("a key")),
        client: lemonfiber_pinned::client(&[reached.pin], None)
            .unwrap_or_else(|| unreachable!("a pinned client")),
    }
}

#[tokio::test]
async fn every_call_carries_the_key_in_the_media_browser_header() {
    let (base, heard) = fake(StatusCode::OK);

    let _ = jellyfin(base).account("known").await;

    let said = heard
        .lock()
        .map(|heard| heard.authorisation.clone())
        .unwrap_or_default();
    assert!(
        said.iter()
            .all(|one| one.starts_with("MediaBrowser ") && one.contains("Token=\"the-key\""))
    );
    assert_eq!(said.len(), 1);
}

#[tokio::test]
async fn an_account_the_server_does_not_hold_is_none_and_a_failure_is_silent() {
    let (base, _) = fake(StatusCode::OK);
    assert_eq!(jellyfin(base.clone()).account("unknown").await, Ok(None));
    assert!(
        jellyfin(base)
            .account("known")
            .await
            .is_ok_and(|one| one.is_some())
    );

    let (failing, _) = fake(StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(jellyfin(failing).account("known").await, Err(Silent));

    assert_eq!(jellyfin(nowhere()).account("known").await, Err(Silent));
}

#[tokio::test]
async fn the_activity_log_says_whether_the_account_was_claimed() {
    let (base, _) = fake(StatusCode::OK);
    let issued = seconds("2026-10-03T09:00:00Z").unwrap_or_default();

    assert_eq!(
        jellyfin(base.clone()).claimed_since("known", issued).await,
        Ok(true)
    );
    assert_eq!(
        jellyfin(base).claimed_since("other", issued).await,
        Ok(false)
    );
}

#[tokio::test]
async fn disabling_writes_the_policy_back_with_disabled_set() {
    let (base, heard) = fake(StatusCode::OK);

    let written = jellyfin(base)
        .disable("known", json!({"IsDisabled": false, "Kept": 3}))
        .await;

    assert_eq!(written, Ok(()));
    let sent = heard
        .lock()
        .map(|heard| heard.policies.clone())
        .unwrap_or_default();
    assert_eq!(sent, vec![json!({"IsDisabled": true, "Kept": 3})]);
}

#[tokio::test]
async fn a_policy_the_server_refuses_is_silent() {
    let (base, _) = fake(StatusCode::OK);
    assert_eq!(
        jellyfin(base).disable("refuses", json!({})).await,
        Err(Silent)
    );
    assert_eq!(
        jellyfin(nowhere()).disable("known", json!({})).await,
        Err(Silent)
    );
}

#[tokio::test]
async fn removing_deletes_the_one_account_named_and_a_refusal_is_silent() {
    let (base, heard) = fake(StatusCode::OK);

    assert_eq!(jellyfin(base.clone()).remove("known").await, Ok(()));
    assert_eq!(jellyfin(base).remove("refuses").await, Err(Silent));
    assert_eq!(jellyfin(nowhere()).remove("known").await, Err(Silent));
    let removed = heard
        .lock()
        .map(|heard| heard.removed.clone())
        .unwrap_or_default();
    assert_eq!(removed, vec!["known".to_owned()]);
}

#[tokio::test]
async fn an_id_that_would_step_out_of_its_path_reaches_nothing() {
    let (base, heard) = fake(StatusCode::OK);

    for id in ["../System", "known/../../System", "known?x=1", "known#x"] {
        assert_eq!(
            jellyfin(base.clone()).account(id).await,
            Err(Silent),
            "{id}"
        );
        assert_eq!(jellyfin(base.clone()).remove(id).await, Err(Silent), "{id}");
    }
    let removed = heard
        .lock()
        .map(|heard| heard.removed.clone())
        .unwrap_or_default();
    assert_eq!(removed, [] as [String; 0]);
}

#[test]
fn every_lock_the_server_wrote_down_is_read_and_nothing_else() {
    let entry = json!({"Id": 7, "Type": "UserLockedOut", "UserId": "8C7A-0001", "Date": "2026-10-01T00:00:00.5Z"});
    let other = json!({"Id": 8, "Type": "UserPasswordChanged", "UserId": "8c7a0001"});

    assert_eq!(
        [entry, other]
            .iter()
            .filter(|one| is(one, LOCKED_OUT))
            .map(locked)
            .collect::<Vec<_>>(),
        [Ok(Entry {
            number: 7,
            account: "8c7a0001".to_owned(),
            at: 1_790_812_800,
        })]
    );
}

#[test]
fn a_lock_that_cannot_be_read_whole_stands_by_its_number_beside_the_others() {
    let whole =
        json!({"Id": 7, "Type": "UserLockedOut", "UserId": "8c7a", "Date": "2026-10-01T00:00:00Z"});
    for field in ["Id", "UserId", "Date"] {
        let mut entry = whole.clone();
        if let Some(fields) = entry.as_object_mut() {
            fields.remove(field);
        }

        let read: Vec<_> = [whole.clone(), entry].iter().map(locked).collect();
        let number = (field != "Id").then_some(7);

        assert!(
            matches!(read.as_slice(), [Ok(_), Err(said)] if *said == number),
            "{field}"
        );
    }
}

#[tokio::test]
async fn looking_for_locks_reads_the_log_and_a_failure_is_silent() {
    let (base, heard) = fake(StatusCode::OK);
    let server = jellyfin(base);

    assert_eq!(server.locked_since(0).await, Ok(Vec::new()));
    assert!(
        server
            .account_of("known")
            .await
            .is_ok_and(|one| one.is_some())
    );
    assert_eq!(server.rewrite("known", json!({"Kept": 3})).await, Ok(()));
    let sent = heard
        .lock()
        .map(|heard| heard.policies.clone())
        .unwrap_or_default();
    assert_eq!(sent, vec![json!({"Kept": 3})]);
    assert_eq!(
        jellyfin(nowhere()).locked_since(0).await,
        Err(Not::Answered)
    );
    assert_eq!(server.rewrite("refuses", json!({})).await, Err(Not::Given));
    for (status, not) in [
        (StatusCode::INTERNAL_SERVER_ERROR, Not::Given),
        (StatusCode::FORBIDDEN, Not::Given),
        (StatusCode::UNAUTHORIZED, Not::Keyed),
        (StatusCode::BAD_GATEWAY, Not::Answered),
        (StatusCode::SERVICE_UNAVAILABLE, Not::Answered),
        (StatusCode::GATEWAY_TIMEOUT, Not::Answered),
    ] {
        let (failing, _) = fake(status);
        assert_eq!(jellyfin(failing).account_of("known").await, Err(not));
    }
}
