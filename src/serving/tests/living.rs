//! The whole life of an account over the days, and at each step whether its person may get in.

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use super::super::looking::looked;
use super::super::passed;
use super::locking::OWN;
use super::{asked, now, served, service, Config, Service};
use crate::formats::decline::{Claimed, File, Invitation, Table, TokenHash};
use crate::limit::Limit;
use crate::locking::NOBODY;

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

/// How many wrong passwords the account allows.
const ALLOWED: u64 = 5;

/// A media server that holds one account and locks it itself, as Jellyfin 12 does.
struct Kept {
    policy: Option<Value>,
    log: Vec<Value>,
}

type House = Arc<Mutex<Kept>>;

/// One account and the service beside it, with what the days do to it.
struct Life {
    config: Config,
    house: House,
    service: Arc<Service>,
    invited: u64,
}

impl Life {
    /// Somebody invited just now, for forty-eight hours.
    fn invited(name: &str) -> Self {
        let config = Config::new(name);
        let invited = now();
        let table = Table::of(
            Claimed::HasPassword,
            vec![Invitation {
                token: TokenHash::of("token"),
                account: "known".to_owned(),
                name: "Ana".to_owned(),
                issued: invited,
                lapses: invited + 2 * DAY,
            }],
        );
        config.write(File::Table, &table.written());
        config.write(File::Key, "the-key\n");
        let house: House = Arc::new(Mutex::new(Kept {
            policy: Some(json!({
                "IsAdministrator": false,
                "IsDisabled": false,
                "InvalidLoginAttemptCount": 0,
                "LoginAttemptsBeforeLockout": ALLOWED,
                "AuthenticationProviderId": OWN,
            })),
            log: Vec::new(),
        }));
        let server = served(&config, answering(&house));
        let service = service(&config, &server, Limit::standard());
        Self {
            config,
            house,
            service,
            invited,
        }
    }

    fn with<T: Default>(&self, act: impl FnOnce(&mut Kept) -> T) -> T {
        self.house
            .lock()
            .map(|mut house| act(&mut house))
            .unwrap_or_default()
    }

    /// The server writes `what` down at `after` the invitation.
    fn logged(house: &mut Kept, what: &str, at: u64) {
        let number = house.log.len();
        house.log.push(json!({
            "Id": number,
            "Type": what,
            "UserId": "known",
            "Date": crate::jellyfin::iso(at),
        }));
    }

    /// The person sets a password of their own.
    fn claims(&self, after: u64) {
        let at = self.invited + after;
        self.with(|house| Self::logged(house, "UserPasswordChanged", at));
    }

    /// Somebody offers five wrong passwords.
    fn five_wrong(&self, after: u64) {
        let at = self.invited + after;
        self.with(|house| {
            let Some(policy) = house.policy.as_mut() else {
                return;
            };
            let count = policy
                .get("InvalidLoginAttemptCount")
                .and_then(Value::as_u64)
                .unwrap_or_default()
                + ALLOWED;
            let locks = policy
                .get("LoginAttemptsBeforeLockout")
                .and_then(Value::as_i64)
                .and_then(|allowed| u64::try_from(allowed).ok())
                .is_some_and(|allowed| count >= allowed);
            let was_on = policy.get("IsDisabled") == Some(&json!(false));
            if let Some(fields) = policy.as_object_mut() {
                fields.insert("InvalidLoginAttemptCount".to_owned(), count.into());
                if locks {
                    fields.insert("IsDisabled".to_owned(), true.into());
                }
            }
            if locks && was_on {
                Self::logged(house, "UserLockedOut", at);
            }
        });
    }

    /// Both rounds the service makes on its own.
    async fn rounds(&self, after: u64) {
        let at = self.invited + after;
        assert_eq!(looked(&self.service, at).await, Ok(()), "{after}");
        assert!(passed(&self.service, at).await, "{after}");
    }

    /// Whether the right password opens the account.
    fn may_get_in(&self) -> bool {
        self.with(|house| {
            house.policy.as_ref().is_some_and(|policy| {
                policy.get("IsDisabled") == Some(&json!(false))
                    && policy.get("AuthenticationProviderId") != Some(&json!(NOBODY))
            })
        })
    }

    /// Whether the person may get in five seconds after five wrong passwords, a minute before
    /// a quarter of an hour is over, and once it is.
    async fn locked_at(&self, after: u64) -> [bool; 3] {
        self.five_wrong(after);
        self.rounds(after + 5).await;
        let at_once = self.may_get_in();
        self.rounds(after + 14 * MINUTE).await;
        let nearly = self.may_get_in();
        self.rounds(after + 15 * MINUTE).await;
        [at_once, nearly, self.may_get_in()]
    }
}

/// What the media server answers over `house`.
fn answering(house: &House) -> Router {
    Router::new()
        .route(
            "/Users/{id}",
            get(|State(house): State<House>| async move {
                let policy = house.lock().ok().and_then(|house| house.policy.clone());
                match policy {
                    Some(policy) => (
                        StatusCode::OK,
                        Json(json!({"Id": "known", "Name": "ana", "HasPassword": true, "Policy": policy})),
                    ),
                    None => (StatusCode::NOT_FOUND, Json(json!({}))),
                }
            })
            .merge(delete(|State(house): State<House>| async move {
                if let Ok(mut house) = house.lock() {
                    house.policy = None;
                }
                StatusCode::NO_CONTENT
            })),
        )
        .route(
            "/System/ActivityLog/Entries",
            get(|State(house): State<House>| async move {
                let log = house.lock().map(|house| house.log.clone());
                Json(json!({"Items": log.unwrap_or_default()}))
            }),
        )
        .route(
            "/Users/{id}/Policy",
            post(
                |State(house): State<House>, Json(policy): Json<Value>| async move {
                    if let Ok(mut house) = house.lock() {
                        house.policy = Some(policy);
                    }
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(house.clone())
}

const LET_IN_AGAIN: [bool; 3] = [false, false, true];
const KEPT_OUT: [bool; 3] = [false, false, false];

#[tokio::test]
async fn a_member_is_let_in_again_each_time_for_as_long_as_they_live_here() {
    let life = Life::invited("life-member");
    life.rounds(MINUTE).await;
    assert!(life.may_get_in());
    assert_eq!(life.locked_at(10 * MINUTE).await, LET_IN_AGAIN);

    life.claims(HOUR);
    assert_eq!(life.locked_at(2 * HOUR).await, LET_IN_AGAIN);

    life.rounds(2 * DAY).await;
    life.rounds(2 * DAY + MINUTE).await;
    assert!(life.may_get_in());

    for after in [3 * DAY, 10 * DAY, 40 * DAY, 40 * DAY + HOUR] {
        assert_eq!(life.locked_at(after).await, LET_IN_AGAIN, "{after}");
    }
}

#[tokio::test]
async fn somebody_who_declined_never_gets_in_again() {
    let life = Life::invited("life-declined");
    assert!(life.may_get_in());

    let (_, body, _) = asked(life.service.clone(), "POST", "/decline/token").await;
    assert!(body.contains("You declined the invitation."), "{body}");
    assert!(!life.may_get_in());

    for after in [HOUR, 2 * DAY, 3 * DAY, 10 * DAY] {
        assert_eq!(life.locked_at(after).await, KEPT_OUT, "{after}");
    }
}

#[tokio::test]
async fn an_invitation_nobody_took_up_is_over_whenever_the_wrong_passwords_came() {
    for (case, wrong) in [
        ("none", None),
        ("early", Some(HOUR)),
        ("held", Some(2 * DAY - 5 * MINUTE)),
        ("last", Some(2 * DAY - 3)),
    ] {
        let life = Life::invited(&format!("life-lapsed-{case}"));
        if let Some(after) = wrong {
            life.five_wrong(after);
            life.rounds(after + 5).await;
            life.rounds(after + 16 * MINUTE).await;
        }
        life.rounds(2 * DAY + MINUTE).await;
        assert!(!life.may_get_in(), "{case}");

        for after in [3 * DAY, 10 * DAY] {
            assert_eq!(life.locked_at(after).await, KEPT_OUT, "{case} {after}");
        }
        assert!(!life.config.read(File::Lapses).is_empty(), "{case}");
    }
}

/// The window of their invitation closes while a member who claimed it is held.
#[tokio::test]
async fn a_member_held_as_their_window_closes_is_let_in_again() {
    let life = Life::invited("life-held-member");
    life.claims(HOUR);
    let wrong = 2 * DAY - 5 * MINUTE;

    assert_eq!(life.locked_at(wrong).await, LET_IN_AGAIN);

    life.rounds(2 * DAY + HOUR).await;
    assert!(life.may_get_in());
    assert_eq!(life.locked_at(10 * DAY).await, LET_IN_AGAIN);
}
