//! An invitation to an account that was there before it, and one that came without a password:
//! from the core's hand-over to what the media server holds at the end.

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use lemonfiber_ports::service::{
    ActedOn, Claiming, Declinable, Declining as _, Invitations, LeftBecause, LocksOf, TakenBack,
};
use serde_json::{Value, json};

use super::super::looking::looked;
use super::locking::OWN;
use super::{Config, NOWHERE, Service, asked, now, served, service};
use crate::formats::decline::{File, TokenHash};
use crate::holding::Holding;
use crate::limit::Limit;

const DAY: u64 = 24 * 60 * 60;

const DECLINABLE: &str = "This invitation doesn't let you choose a password.";

const CLOSED: &str = "This invitation is no longer open";

/// What the media server holds: the account's policy until it is removed.
struct Held {
    policy: Option<Value>,
    answers: bool,
}

type Holds = Arc<Mutex<Held>>;

async fn read(State(held): State<Holds>) -> (StatusCode, Json<Value>) {
    let Ok(held) = held.lock() else {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(Value::Null));
    };
    match &held.policy {
        _ if !held.answers => (StatusCode::SERVICE_UNAVAILABLE, Json(Value::Null)),
        Some(policy) => (
            StatusCode::OK,
            Json(json!({"Id": "known", "Name": "ana", "Policy": policy})),
        ),
        None => (StatusCode::NOT_FOUND, Json(Value::Null)),
    }
}

async fn written(State(held): State<Holds>, Json(policy): Json<Value>) -> StatusCode {
    if let Ok(mut held) = held.lock() {
        held.policy = Some(policy);
    }
    StatusCode::NO_CONTENT
}

async fn removed(State(held): State<Holds>) -> StatusCode {
    if let Ok(mut held) = held.lock() {
        held.policy = None;
    }
    StatusCode::NO_CONTENT
}

/// A house on one kind of media server whose account nobody was ever seen in, and the service
/// beside it.
struct House {
    config: Config,
    held: Holds,
    service: Arc<Service>,
}

/// The configuration directory over `server`, run as a service that has only just started.
fn started(config: &Config, server: &str) -> Arc<Service> {
    service(config, server, Limit::standard())
}

impl House {
    /// One whose media server answers in `native`, handed over as the core does it.
    async fn on(native: &str, name: &str) -> Self {
        let config = Config::new(&format!("keeping-{native}-{name}"));
        let held: Holds = Arc::new(Mutex::new(Held {
            policy: Some(json!({
                "IsAdministrator": false,
                "IsDisabled": false,
                "AuthenticationProviderId": OWN,
                "LoginAttemptsBeforeLockout": 5,
                "LockedOutDate": 0,
            })),
            answers: true,
        }));
        let app = Router::new()
            .route("/Users/{id}", get(read).delete(removed))
            .route("/Users/{id}/Policy", post(written))
            .route("/Users", get(|| async { Json(json!([])) }))
            .route(
                "/System/ActivityLog/Entries",
                get(|| async { super::log(Vec::new()) }),
            )
            .with_state(held.clone());
        let address = served(&config, app);
        let pins = vec![config.read(File::Pins).trim().to_owned()];
        let house = Self {
            service: started(&config, NOWHERE),
            config,
            held,
        };
        let server = ActedOn {
            native: native.to_owned(),
            address,
            locks: Some(LocksOf::Everybody),
        };
        let handed = house.core().hold("the-key", &pins, Some(server)).await;
        assert!(handed.is_ok());
        house
    }

    fn core(&self) -> Holding {
        Holding(self.service.clone())
    }

    /// The invitation handed over that closes at `lapses` and has no password, its account one to
    /// `keep` or made for it.
    async fn offered(&self, lapses: u64, keep: bool) {
        let invitations = Invitations {
            claimed: None,
            invitations: vec![Declinable {
                token: TokenHash::of("token").as_str().to_owned(),
                account: "known".to_owned(),
                name: "Ana".to_owned(),
                issued: lapses - 2 * DAY,
                lapses,
                sealed: String::new(),
                code: false,
                keep,
            }],
            least: None,
        };
        assert!(self.core().apply_invitations(&invitations).await.is_ok());
    }

    /// The service stopped and started again on what it has on record.
    fn restarted(&mut self) {
        self.service = started(&self.config, NOWHERE);
    }

    fn answers(&self, answers: bool) {
        if let Ok(mut held) = self.held.lock() {
            held.answers = answers;
        }
    }

    /// Whether the account is switched off; nothing where the server holds it no more.
    fn off(&self) -> Option<bool> {
        let held = self.held.lock().ok()?;
        held.policy.as_ref()?.get("IsDisabled")?.as_bool()
    }

    /// What the core is told became of the account.
    async fn came_to(&self) -> Option<TakenBack> {
        let lapses = self.core().lapses().await.ok()?;
        lapses.first().map(|lapse| lapse.outcome)
    }

    async fn sees(&self, method: &str, path: &str) -> String {
        asked(self.service.clone(), method, path).await.1
    }
}

const SERVERS: [&str; 2] = ["jellyfin", "emby"];

/// Nobody was ever seen in it, and only whether it was made for its invitation decides.
#[tokio::test]
async fn an_account_to_keep_is_switched_off_where_one_made_for_its_invitation_is_removed() {
    for native in SERVERS {
        for (keep, outcome, off) in [
            (true, TakenBack::SwitchedOff, Some(true)),
            (false, TakenBack::Removed, None),
        ] {
            let house = House::on(native, &format!("lapse-{keep}")).await;
            let closes = now();
            house.offered(closes, keep).await;

            assert_eq!(looked(&house.service, closes - 1).await, Ok(()));
            assert_eq!(house.off(), Some(false));
            assert_eq!(house.came_to().await, None);

            assert_eq!(looked(&house.service, closes).await, Ok(()));
            assert_eq!(house.off(), off, "{native}");
            assert_eq!(house.came_to().await, Some(outcome));
        }
    }
}

/// The window closes while the media server is away, and the service stops before it is back.
#[tokio::test]
async fn a_service_started_again_after_a_window_closed_switches_the_account_off() {
    for native in SERVERS {
        let mut house = House::on(native, "restart").await;
        let closes = now();
        house.offered(closes, true).await;
        house.answers(false);
        let _ = looked(&house.service, closes).await;
        assert_eq!(house.off(), Some(false));
        assert_eq!(house.came_to().await, None);

        house.restarted();
        house.answers(true);
        assert_eq!(looked(&house.service, closes + DAY).await, Ok(()));

        assert_eq!(house.off(), Some(true), "{native}");
        assert_eq!(house.came_to().await, Some(TakenBack::SwitchedOff));
        house.restarted();
        assert_eq!(looked(&house.service, closes + 2 * DAY).await, Ok(()));
        assert_eq!(house.off(), Some(true));
    }
}

/// The service stops after the account was switched off and before that was recorded.
#[tokio::test]
async fn an_account_switched_off_and_not_recorded_is_still_there_after_a_restart() {
    for native in SERVERS {
        let mut house = House::on(native, "unrecorded").await;
        let closes = now();
        house.offered(closes, true).await;
        let blocked = house
            .config
            .0
            .join(format!("{}.writing", File::Lapses.name()));
        let _ = std::fs::create_dir(&blocked);
        let _ = looked(&house.service, closes).await;
        assert_eq!(house.off(), Some(true));
        assert_eq!(house.came_to().await, None);

        let _ = std::fs::remove_dir(&blocked);
        house.restarted();
        assert_eq!(looked(&house.service, closes + 10).await, Ok(()));

        assert_eq!(house.off(), Some(true), "{native}");
        let left = TakenBack::Left {
            why: LeftBecause::Disabled,
        };
        assert_eq!(house.came_to().await, Some(left));
    }
}

/// A table this service wrote before it was told which accounts to keep says it of none.
#[tokio::test]
async fn an_account_a_table_from_before_says_nothing_of_is_kept() {
    for native in SERVERS {
        let mut house = House::on(native, "upgrade").await;
        let closes = now();
        house.offered(closes, false).await;
        let table = house.config.read(File::Table);
        let before = table.replace(",\n      \"keep\": false", "");
        assert_ne!(before, table);
        house.config.write(File::Table, &before);

        house.restarted();
        assert_eq!(looked(&house.service, closes).await, Ok(()));

        assert_eq!(house.off(), Some(true), "{native}");
        assert_eq!(house.came_to().await, Some(TakenBack::SwitchedOff));
    }
}

/// A table of an earlier format does nothing to an account until the core hands its invitations
/// over again.
#[tokio::test]
async fn a_table_of_an_earlier_format_waits_for_the_core() {
    let house = House::on("jellyfin", "earlier-format").await;
    let closes = now();
    let token = TokenHash::of("token");
    let earlier = json!({"format": 1, "claimed": "own-writes", "invitations": [{
        "token": token.as_str(), "account": "known", "name": "Ana",
        "issued": closes - 2 * DAY, "lapses": closes,
    }]});
    house.config.write(File::Table, &earlier.to_string());

    assert_eq!(looked(&house.service, closes).await, Ok(()));
    assert_eq!(house.off(), Some(false));
    assert_eq!(house.came_to().await, None);

    house.offered(closes, true).await;
    assert_eq!(looked(&house.service, closes).await, Ok(()));
    assert_eq!(house.off(), Some(true));
    assert_eq!(house.came_to().await, Some(TakenBack::SwitchedOff));
}

/// Declining is the one thing it offers, at the address links have now and at the one they had.
#[tokio::test]
async fn an_invitation_without_a_password_can_only_be_declined() {
    for native in SERVERS {
        for (page, refusal) in [
            ("/invitation/token", "/invitation/token/decline"),
            ("/decline/token", "/decline/token"),
        ] {
            let name = format!("decline{}", page.len());
            let mut house = House::on(native, &name).await;
            let closes = now() + DAY;
            house.offered(closes, true).await;

            let shown = house.sees("GET", page).await;
            assert!(shown.contains(DECLINABLE) && !shown.contains("<input"));
            let typed = house.sees("POST", "/invitation/token/password").await;
            assert!(typed.contains(DECLINABLE));
            let wanted: String = ('a'..='p').collect();
            let claimed = house.core().claim("token", &wanted).await;
            assert_eq!(claimed.ok(), Some(Claiming::NotOpen));
            assert_eq!(house.off(), Some(false));

            let said = house.sees("POST", refusal).await;
            assert!(said.contains("You declined the invitation"), "{native}");
            assert_eq!(house.off(), Some(true));
            let refusals = house.core().refusals().await.unwrap_or_default();
            assert_eq!(refusals.len(), 1);

            house.restarted();
            assert_eq!(looked(&house.service, closes).await, Ok(()));
            assert_eq!(house.off(), Some(true));
            assert_eq!(house.came_to().await, None);
        }
    }
}

/// The address links had says no more than the one they have to whoever holds no open one.
#[tokio::test]
async fn the_address_links_had_opens_nothing_else() {
    let house = House::on("jellyfin", "address").await;
    house.offered(now(), true).await;

    for path in ["/decline/token", "/decline/another"] {
        assert!(house.sees("GET", path).await.contains(CLOSED));
        assert!(house.sees("POST", path).await.contains(CLOSED));
    }
    assert_eq!(house.off(), Some(false));
}
