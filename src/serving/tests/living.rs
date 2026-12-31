//! The whole life of an account over the days, and at each step whether its person may get in.

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use super::super::looking::looked;
use super::locking::OWN;
use super::{asked, now, passed, served, service, Config, Service};
use crate::formats::claim::{ChosenAt, Claim, Claims};
use crate::formats::decline::{File, Invitation, Table, TokenHash, LEAST};
use crate::formats::lock::{Locks, Standing, Untold};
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
    signed_in: Option<u64>,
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
            LEAST,
            vec![Invitation {
                token: TokenHash::of("token"),
                account: "known".to_owned(),
                name: "Ana".to_owned(),
                issued: invited,
                lapses: invited + 2 * DAY,
                sealed: None,
                code: false,
                keep: false,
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
            signed_in: None,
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
            "Date": crate::media::iso(at),
        }));
    }

    /// The person sets a password of their own at the media server itself.
    fn sets_one_there(&self, after: u64) {
        let at = self.invited + after;
        self.with(|house| Self::logged(house, "UserPasswordChanged", at));
    }

    /// The person chooses a password with their invitation.
    fn claims(&self, after: u64) {
        self.sets_one_there(after);
        let claims = Claims::default().with(Claim {
            token: TokenHash::of("token"),
            account: "known".to_owned(),
            name: "Ana".to_owned(),
            at: self.invited + after,
            by: ChosenAt::Page,
            finished: true,
            not_alone: false,
        });
        self.config.write(File::Claims, &claims.written());
    }

    /// Somebody signs in on a television with the one-time code they were given.
    fn uses_the_code(&self, after: u64) {
        let at = self.invited + after;
        let mut table = Table::read(&self.config.read(File::Table)).unwrap_or_default();
        for invitation in &mut table.invitations {
            invitation.code = true;
        }
        self.config.write(File::Table, &table.written());
        self.with(|house| house.signed_in = Some(at));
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

    /// lemonfiber switches the account off because a device of its person is lost, as it switches
    /// any off: with its wrong passwords forgotten.
    fn is_suspended(&self) {
        self.with(|house| {
            let policy = house.policy.as_mut().and_then(Value::as_object_mut);
            if let Some(policy) = policy {
                policy.insert("IsDisabled".to_owned(), true.into());
                policy.insert("InvalidLoginAttemptCount".to_owned(), 0.into());
            }
        });
    }

    /// Whether the account is switched on, so a session that is open goes on.
    fn is_on(&self) -> bool {
        self.with(|house| {
            let policy = house.policy.as_ref();
            policy.is_some_and(|policy| policy.get("IsDisabled") == Some(&json!(false)))
        })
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
                let held = house.lock().ok().and_then(|house| {
                    let last = house.signed_in.map(crate::media::iso);
                    Some((house.policy.clone()?, last))
                });
                match held {
                    Some((policy, last)) => (
                        StatusCode::OK,
                        Json(json!({"Id": "known", "Name": "ana", "HasPassword": true,
                            "Policy": policy, "LastActivityDate": last})),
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
                super::log(log.unwrap_or_default())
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
const NEVER_LOCKED: [bool; 3] = [true, true, true];

#[tokio::test]
async fn a_member_is_let_in_again_each_time_for_as_long_as_they_live_here() {
    let life = Life::invited("life-member");
    life.rounds(MINUTE).await;
    assert!(life.may_get_in());
    assert_eq!(life.locked_at(10 * MINUTE).await, NEVER_LOCKED);

    life.claims(HOUR);
    life.rounds(HOUR + 5).await;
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

    let (_, body, _) = asked(life.service.clone(), "POST", "/invitation/token/decline").await;
    assert!(body.contains("You declined the invitation"), "{body}");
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

/// Switched off for a lost device, an account is never switched on again by this service, though
/// its old invitation is still in the table: not where the media server had just locked it, not
/// where it was held, and not at a claim, a lapse or the end of a hold.
#[tokio::test]
async fn an_account_switched_off_for_a_lost_device_stays_off_whatever_stood_on_it() {
    for (case, held) in [("locked", false), ("held", true)] {
        let life = Life::invited(&format!("life-lost-{case}"));
        life.claims(HOUR);
        life.rounds(HOUR + 5).await;
        life.five_wrong(2 * HOUR);
        if held {
            life.rounds(2 * HOUR + 5).await;
            assert!(life.is_on());
        }
        life.is_suspended();
        life.rounds(2 * HOUR + 10).await;
        assert!(!life.is_on(), "{case}");
        life.rounds(2 * HOUR + 20 * MINUTE).await;
        if held {
            let locks = Locks::read(&life.config.read(File::Locks)).unwrap_or_default();
            let first = locks.kept.first().map(|lock| &lock.standing);
            assert!(matches!(first, Some(Standing::Held(_))));
            assert!(!life.is_on());
        }
        life.rounds(2 * HOUR + 21 * MINUTE).await;
        let locks = Locks::read(&life.config.read(File::Locks)).unwrap_or_default();
        let stands = locks.kept.iter().map(|lock| &lock.standing);
        let left = if held {
            Standing::LeftOff
        } else {
            Standing::NotTold(Untold::Uncounted)
        };
        assert!(stands.eq([&left]), "{case}");

        for after in [2 * HOUR + 20 * MINUTE, 2 * DAY + MINUTE, 40 * DAY] {
            life.rounds(after).await;
            assert!(!life.is_on(), "{case} {after}");
        }
    }
}

/// Somebody who watches on a television they signed in on with the code goes on watching:
/// neither the end of the window nor anybody's wrong passwords switch the account off, and no
/// password opens it.
#[tokio::test]
async fn somebody_who_used_their_code_goes_on_watching_and_the_code_opens_nothing() {
    let life = Life::invited("life-code");
    life.rounds(MINUTE).await;
    life.uses_the_code(10 * MINUTE);
    life.rounds(10 * MINUTE + 10).await;
    assert!(!life.may_get_in());

    for after in [HOUR, 2 * DAY + MINUTE, 3 * DAY, 40 * DAY] {
        life.five_wrong(after);
        life.rounds(after + 5).await;

        assert!(!life.may_get_in(), "{after}");
        assert!(life.is_on(), "{after}");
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
