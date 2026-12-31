use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use super::super::looking::{locking, looked, over_and_over, said, LOOK, PAUSE};
use super::{asked, now, passed, served, service, Config, NOWHERE};
use crate::formats::decline::{
    File, Invitation, Lapse, Lapses, Left, Outcome, Refusal, Refusals, Table, TokenHash, LEAST,
};
use crate::formats::lock::{Locks, Standing, Untold};
use crate::limit::Limit;
use crate::locking::Short;

type Policy = Arc<Mutex<Value>>;

/// The provider the media server signs its own accounts in by.
pub(super) const OWN: &str = "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider";

/// A media server that locked the account `known` at `fell`, and takes its policy as written.
fn house(config: &Config, fell: u64) -> (String, Policy) {
    let policy: Policy = Arc::new(Mutex::new(json!({
        "IsAdministrator": false,
        "IsDisabled": true,
        "InvalidLoginAttemptCount": 5,
        "LoginAttemptsBeforeLockout": 5,
        "AuthenticationProviderId": OWN,
    })));
    let date = crate::media::iso(fell);
    let app = Router::new()
        .route(
            "/Users/{id}",
            get(|State(policy): State<Policy>| async move {
                let policy = policy.lock().map(|one| one.clone()).unwrap_or_default();
                Json(json!({
                    "Id": "known",
                    "Name": "ana",
                    "HasPassword": true,
                    "LastLoginDate": "2026-10-01T00:00:00Z",
                    "Policy": policy,
                }))
            }),
        )
        .route(
            "/System/ActivityLog/Entries",
            get(move || async move {
                super::log(vec![
                    json!({"Id": 1, "Type": "UserLockedOut", "UserId": "known", "Date": date}),
                ])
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
    assert!(matches!(standing(&config), Some(Standing::Taking(_))));
    assert_eq!(looked(&service, at + 15).await, Ok(()));
    assert!(matches!(standing(&config), Some(Standing::Held(_))));
    assert_eq!(config.mode(File::Locks), 0o600);

    assert_eq!(looked(&service, at + 15 * 60).await, Ok(()));
    assert!(matches!(standing(&config), Some(Standing::Held(_))));
    assert!(policy
        .lock()
        .is_ok_and(|policy| { policy.get("AuthenticationProviderId") == Some(&json!(OWN)) }));
    assert_eq!(looked(&service, at + 15 * 60 + 10).await, Ok(()));
    assert_eq!(standing(&config), Some(Standing::Lifted));
    assert!(policy.lock().is_ok_and(|policy| {
        policy.get("AuthenticationProviderId") == Some(&json!(OWN))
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

    let service = service(&config, &server, Limit::standard());
    let ended = looked(&service, at).await;

    assert_eq!(ended, Ok(()));
    let prefix = format!("{}.{}-", File::Locks.name(), crate::holding::SET_ASIDE);
    let kept = std::fs::read_dir(&config.0)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().starts_with(&prefix));
    assert!(kept);
    assert!(matches!(standing(&config), Some(Standing::Taking(_))));
    assert_eq!(looked(&service, at + 10).await, Ok(()));
    assert!(matches!(standing(&config), Some(Standing::Held(_))));
}

#[tokio::test]
async fn with_no_key_nothing_is_asked_and_a_silent_server_is_told_apart() {
    let config = Config::new("locked-silent");
    let service = service(&config, NOWHERE, Limit::standard());
    assert_eq!(looked(&service, now()).await, Err(Short::Unhanded));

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

#[tokio::test]
async fn a_service_that_starts_beside_a_silent_server_goes_on_looking() {
    let config = Config::new("locked-start-silent");
    config.write(File::Key, "the-key\n");
    config.write(File::Pins, &format!("{}\n", "ab".repeat(32)));
    let before = now();

    let looking = locking(service(&config, NOWHERE, Limit::standard()));
    let ended = tokio::time::timeout(Duration::from_secs(3), looking).await;

    assert!(ended.is_err());
    assert!(unlooked(&config).is_some_and(|since| since >= before));
}

/// The record of lapses cannot be written because a directory stands where its copy goes.
#[tokio::test]
async fn an_invitation_taken_back_unrecorded_stays_shut_and_is_recorded_once_it_can_be() {
    let config = Config::new("locked-lapse-unkept");
    let at = now();
    invited(&config, at - 60);
    let (server, policy) = house(&config, at);
    if let Some(fields) = policy
        .lock()
        .ok()
        .as_deref_mut()
        .and_then(Value::as_object_mut)
    {
        fields.insert("IsDisabled".to_owned(), json!(false));
    }
    let service = service(&config, &server, Limit::standard());
    let in_the_way = config.0.join(format!("{}.writing", File::Lapses.name()));
    let _ = std::fs::create_dir(&in_the_way);

    assert_eq!(looked(&service, at + 5).await, Ok(()));
    assert_eq!(outcome(&config), None);
    assert!(off(&policy));

    let _ = std::fs::remove_dir(&in_the_way);
    assert_eq!(looked(&service, at + 15).await, Ok(()));
    assert!(outcome(&config).is_some());
    assert!(off(&policy));
}

/// The server's log holds an entry of a lock that does not say whose account it is.
#[tokio::test]
async fn what_a_look_met_and_could_not_read_is_kept_and_met_once() {
    let config = Config::new("locked-blurred");
    config.write(File::Key, "the-key\n");
    let at = now();
    let date = crate::media::iso(at);
    let app = Router::new().route(
        "/System/ActivityLog/Entries",
        get(move || async move {
            super::log(vec![
                json!({"Id": 9, "Type": "UserLockedOut", "Date": date}),
            ])
        }),
    );
    let server = served(&config, app);
    let service = service(&config, &server, Limit::standard());

    for later in [5, 15] {
        assert_eq!(looked(&service, at + later).await, Ok(()));
        let kept = Locks::read(&config.read(File::Locks)).unwrap_or_default();
        let blurred: Vec<_> = kept.blurred.iter().map(|one| one.number).collect();
        assert_eq!((blurred, kept.kept.len()), (vec![Some(9)], 0));
    }
}

/// The record of locks cannot be written because a directory stands where its copy goes.
#[tokio::test]
async fn a_look_that_could_not_be_recorded_says_so_and_the_next_one_goes_on() {
    let config = Config::new("locked-unkept");
    config.write(File::Key, "the-key\n");
    config.write(File::Pins, &format!("{}\n", "ab".repeat(32)));
    let silent = service(&config, NOWHERE, Limit::standard());
    let in_the_way = config.0.join(format!("{}.writing", File::Locks.name()));
    let _ = std::fs::create_dir(&in_the_way);
    let at = now();

    assert_eq!(looked(&silent, at).await, Err(Short::Unkept));
    assert_eq!(unlooked(&config), None);

    let _ = std::fs::remove_dir(&in_the_way);
    assert_eq!(looked(&silent, at + 10).await, Err(Short::Silent));
    assert_eq!(unlooked(&config), Some(at + 10));

    let (server, policy) = house(&config, at);
    let answering = service(&config, &server, Limit::standard());
    assert_eq!(looked(&answering, at + 20).await, Ok(()));
    assert_eq!(unlooked(&config), None);
    assert!(!off(&policy));
}

/// When each look began, from the first, the media server not answering the first `silent` of
/// them and each taking `long`.
async fn begun(silent: usize, long: Duration) -> Vec<Duration> {
    let first = tokio::time::Instant::now();
    let looks = Mutex::new(Vec::new());
    let look = || async {
        let so_far = looks.lock().map_or(0, |mut looks| {
            looks.push(first.elapsed());
            looks.len()
        });
        tokio::time::sleep(long).await;
        if so_far > silent {
            Ok(())
        } else {
            Err(Short::Silent)
        }
    };
    let _ = tokio::time::timeout(Duration::from_mins(5), over_and_over(look)).await;
    looks.into_inner().unwrap_or_default()
}

/// However long the media server was silent, it is asked as often as ever, so a one-time code
/// used right after it answers again ends as soon as any other. A call it leaves hanging holds up
/// no look that comes after it.
#[tokio::test(start_paused = true)]
async fn a_media_server_that_was_silent_is_looked_at_as_often_as_one_that_never_was() {
    let calls = [
        (Duration::ZERO, LOOK),
        (Duration::from_secs(4), LOOK),
        (LOOK, LOOK + PAUSE),
    ];
    for (long, apart) in calls {
        for silent in [0, 1, 6, usize::MAX] {
            let looks = begun(silent, long).await;

            assert!(looks.len() > 20, "{silent} {long:?}: {looks:?}");
            for pair in looks.windows(2) {
                let between = pair.iter().rev().copied().reduce(Duration::saturating_sub);
                assert_eq!(between, Some(apart), "{silent} {long:?}: {looks:?}");
            }
        }
    }
}

#[test]
fn each_way_a_look_ends_is_said_in_its_own_words() {
    assert!(said(None).contains("looked for again"));
    assert!(said(Some(Short::Silent)).contains("does not answer"));
    assert!(said(Some(Short::Refused)).contains("will not say"));
    assert!(said(Some(Short::Keyless)).contains("refuses the key"));
    assert!(said(Some(Short::Unkept)).contains("cannot be written"));
    assert!(said(Some(Short::Unhanded)).contains("no key or no certificate"));
}

/// The table naming the account `known`, its window closing at `lapses`.
fn invited(config: &Config, lapses: u64) {
    let table = Table::of(
        LEAST,
        vec![Invitation {
            token: TokenHash::of("token"),
            account: "known".to_owned(),
            name: "Ana".to_owned(),
            issued: lapses - 48 * 60 * 60,
            lapses,
            sealed: None,
            code: false,
            keep: false,
        }],
    );
    config.write(File::Table, &table.written());
}

fn outcome(config: &Config) -> Option<Outcome> {
    Lapses::read(&config.read(File::Lapses))
        .ok()?
        .of(&TokenHash::of("token"))
        .map(|lapse| lapse.outcome)
}

/// Wrong passwords just before the window closes put the account under a hold, which is
/// this service's own doing: the invitation is taken back all the same.
#[tokio::test]
async fn an_invitation_whose_window_closes_during_a_hold_is_taken_back() {
    let config = Config::new("locked-lapsing");
    let at = now();
    invited(&config, at + 60);
    let (server, policy) = house(&config, at);
    let service = service(&config, &server, Limit::standard());
    assert_eq!(looked(&service, at + 5).await, Ok(()));
    assert!(!off(&policy));

    assert!(passed(&service, at + 60).await);

    assert_eq!(outcome(&config), Some(Outcome::SwitchedOff));
    assert!(off(&policy));
    assert_eq!(looked(&service, at + 15 * 60).await, Ok(()));
    assert!(matches!(standing(&config), Some(Standing::Held(_))));
    assert!(off(&policy));
    assert_eq!(looked(&service, at + 15 * 60 + 10).await, Ok(()));
    assert_eq!(standing(&config), Some(Standing::LeftOff));
    assert!(off(&policy));
}

#[tokio::test]
async fn an_invitation_declined_during_a_hold_is_declined_and_stays_so() {
    let config = Config::new("locked-declining").with_invitation();
    let at = now();
    let (server, policy) = house(&config, at);
    let service = service(&config, &server, Limit::standard());
    assert_eq!(looked(&service, at + 5).await, Ok(()));
    assert!(!off(&policy));

    let (_, body, _) = asked(service.clone(), "POST", "/invitation/token/decline").await;

    assert!(body.contains("You declined the invitation"), "{body}");
    assert!(off(&policy));
    assert_eq!(looked(&service, at + 15 * 60).await, Ok(()));
    assert!(matches!(standing(&config), Some(Standing::Held(_))));
    assert!(off(&policy));
    assert_eq!(looked(&service, at + 15 * 60 + 10).await, Ok(()));
    assert_eq!(standing(&config), Some(Standing::LeftOff));
    assert!(off(&policy));
}

#[tokio::test]
async fn an_invitation_past_its_window_that_nobody_claimed_is_never_let_in_again() {
    let config = Config::new("locked-past");
    let at = now();
    invited(&config, at + 1);
    let (server, policy) = house(&config, at);

    let ended = looked(&service(&config, &server, Limit::standard()), at + 5).await;

    assert_eq!(ended, Ok(()));
    assert_eq!(outcome(&config), Some(Outcome::Left(Left::Disabled)));
    assert!(off(&policy));
    assert_eq!(standing(&config), None);
}

#[tokio::test]
async fn a_member_whose_invitation_was_claimed_long_ago_is_let_in_again() {
    for left in [Left::Claimed, Left::Disabled] {
        let config = Config::new("locked-member");
        let at = now();
        invited(&config, at - 3_600);
        let lapses = Lapses::default().with(Lapse {
            token: TokenHash::of("token"),
            account: "known".to_owned(),
            name: "Ana".to_owned(),
            issued: at - 3_600 - 48 * 60 * 60,
            at: at - 3_600,
            outcome: Outcome::Left(left),
        });
        config.write(File::Lapses, &lapses.written());
        let (server, policy) = house(&config, at);

        let ended = looked(&service(&config, &server, Limit::standard()), at + 5).await;

        assert_eq!(ended, Ok(()), "{left:?}");
        assert!(!off(&policy), "{left:?}");
    }
}

#[tokio::test]
async fn an_account_that_was_switched_off_at_its_lapse_is_never_let_in_again() {
    let config = Config::new("locked-taken");
    let at = now();
    invited(&config, at - 3_600);
    let lapses = Lapses::default().with(Lapse {
        token: TokenHash::of("token"),
        account: "known".to_owned(),
        name: "Ana".to_owned(),
        issued: at - 3_600 - 48 * 60 * 60,
        at: at - 3_600,
        outcome: Outcome::SwitchedOff,
    });
    config.write(File::Lapses, &lapses.written());
    let (server, policy) = house(&config, at);

    let ended = looked(&service(&config, &server, Limit::standard()), at + 5).await;

    assert_eq!(ended, Ok(()));
    assert!(off(&policy));
    assert_eq!(standing(&config), None);
}

#[test]
fn each_account_and_entry_a_look_met_is_said_once() {
    use super::super::looking::passed_by;
    use crate::formats::lock::Lock;
    let lock = |account: &str, standing, refused_since| Lock {
        account: account.to_owned(),
        name: None,
        administrator: false,
        at: 1,
        until: 2,
        standing,
        refused_since,
    };
    let none = Locks::default();
    let unrecorded = Standing::NotTold(Untold::Unrecorded);
    let met = none
        .clone()
        .looked_at((1, 1), Some(lock("ana", Standing::Seen, Some(5))))
        .looked_at((2, 1), Some(lock("ben", unrecorded, None)))
        .blurred(Some(9), 5)
        .blurred(None, 5);

    let said = passed_by(&none, &met);

    for (line, told) in said.iter().zip(["ana", "ben", "(9)", "(no number)"]) {
        assert!(line.contains(told), "{line}");
    }
    assert_eq!(said.len(), 4);
    assert!(passed_by(&met, &met).is_empty());
    let let_again = met.clone().refused("ana", false, 9);
    assert!(passed_by(&met, &let_again)
        .iter()
        .all(|line| line.contains("ana") && line.contains("again")));
}

/// Every write is a whole new file, synced to the disk, and a server can be away for days.
#[tokio::test]
async fn a_silent_server_has_the_record_of_locks_written_once() {
    use std::os::unix::fs::MetadataExt as _;

    let config = Config::new("locked-silent-once");
    config.write(File::Key, "the-key\n");
    config.write(File::Pins, &format!("{}\n", "ab".repeat(32)));
    let silent = service(&config, NOWHERE, Limit::standard());
    let file = || {
        let read = std::fs::metadata(config.0.join(File::Locks.name()));
        read.map(|one| (one.ino(), one.mtime_nsec())).ok()
    };
    let at = now();
    assert_eq!(looked(&silent, at).await, Err(Short::Silent));
    let first = file();
    assert!(first.is_some());

    assert_eq!(looked(&silent, at + 10).await, Err(Short::Silent));

    assert_eq!(file(), first);
    assert_eq!(unlooked(&config), Some(at));
}
