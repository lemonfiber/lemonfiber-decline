//! What was cut off, moved or could not be recorded around an invitation, and how it is finished.

use std::net::SocketAddr;

use axum::extract::ConnectInfo;
use axum::http::StatusCode;
use lemonfiber_ports::service::{
    ActedOn, Claiming, Declining as _, LockStanding, LockUntold, LockedOut,
};
use serde_json::json;
use tower::ServiceExt as _;

use super::super::locking::OWN;
use super::super::{now, NOWHERE};
use super::{with, Invited, Odd, INTERIM, MINE, OURS, SECRET, SET, SHUT, UNCHANGED, UNSURE};
use crate::claiming::Recording as _;
use crate::formats::decline::{File, Table, TokenHash, LEAST};
use crate::formats::ending::{Ending, Endings};
use crate::formats::lock::{Lock, Locks, SetAside, Standing};
use crate::formats::server::{ActsOn, Dialect};
use crate::formats::waiting::{Declining, Waiting};
use crate::locking::{Short, NOBODY};
use crate::serving::looking::looked;
use crate::serving::routes;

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

/// A decline is finished once the media server and the disk let it be. Where the media server
/// falls silent as the account is switched off, it is noted, and the page says that it is not
/// certain.
#[tokio::test]
async fn a_decline_waits_for_a_server_and_a_record_that_take_it() {
    let ana = Invited::new("held-decline");
    let decline = format!("/invitation/{SECRET}/decline");
    with(&ana.house, |house| house.silent_after = 1);
    let (_, said, _) = ana.sends(&decline, "x=1", false).await;
    assert!(said.contains("It is not certain that your account is closed"));
    let waiting = Waiting::read(&ana.config.read(File::Waiting));
    assert!(waiting.is_ok_and(|waiting| waiting.declining.len() == 1));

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
        locks: None,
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
        locks: None,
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
        locks: None,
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
        locks: None,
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

/// The accounts told over `locks`, or nothing where the server lifts its own.
async fn told(ana: &Invited) -> Option<Vec<LockedOut>> {
    ana.contract().locks().await.ok().map(|told| told.locks)
}

/// On Emby a session from before can outlive the new password where the account cannot be switched
/// off. The password is set all the same, and whoever chose it is told that a device may still be
/// signed in.
#[tokio::test]
async fn a_session_that_may_go_on_is_said_to_whoever_chose() {
    let ana = Invited::new("not-alone").on_emby(Odd::RefusesWrites);

    let said = ana.chooses(&MINE).await;

    assert!(said.contains(SET) && said.contains("signed in to your account before may still be"));
    assert_eq!(ana.password(), *MINE);
    let claims = ana.claims();
    let claim = claims.of(&TokenHash::of(SECRET));
    assert_eq!(claim.map(|claim| claim.finished), Some(true));
    assert_eq!(told(&ana).await, None);
}

/// Everything goes well: the account is on, and nothing is left to tell.
#[tokio::test]
async fn an_account_that_is_on_again_is_told_nobody() {
    let ana = Invited::new("off-and-on").on_emby(Odd::Nothing);

    assert!(ana.chooses(&MINE).await.contains(SET));

    assert_eq!(ana.policy("IsDisabled"), json!(false));
    assert_eq!(looked(&ana.service, now()).await, Ok(()));
    assert_eq!(told(&ana).await, None);
}

/// An account that is off stays off, whoever looks at it, and is told until it is on again: also by
/// a service that was started anew.
#[tokio::test]
async fn an_account_left_off_stays_off_and_is_told_until_somebody_switches_it_on() {
    let ana = Invited::new("left-off").on_emby(Odd::StaysOff);

    let said = ana.chooses(&MINE).await;

    assert!(
        said.contains(SET) && said.contains("switched off right now"),
        "{said}"
    );
    assert!(!said.contains("Sign in now"));
    with(&ana.house, |house| house.odd = Odd::Nothing);
    for _ in 0..2 {
        assert_eq!(looked(&ana.service, now()).await, Ok(()));
        assert_eq!(ana.policy("IsDisabled"), json!(true));
        let told = told(&ana).await.unwrap_or_default();
        let whose: Vec<_> = told
            .iter()
            .map(|one| (one.account.as_str(), one.name.as_deref()))
            .collect();
        assert_eq!(whose, [("known", Some("ana"))]);
        assert!(told.iter().all(|one| matches!(
            one.standing,
            LockStanding::NotTold {
                why: LockUntold::Unrecorded
            }
        )));
    }

    with(&ana.house, |house| {
        if let Some(policy) = house.policy.as_object_mut() {
            policy.insert("IsDisabled".to_owned(), json!(false));
        }
    });
    assert_eq!(looked(&ana.service, now()).await, Ok(()));
    assert_eq!(told(&ana).await, None);
}

/// The service stopped right after it wrote the account down. Whether it had switched it off by
/// then is read from the account: one that is on is off the record, and one that is off is told.
#[tokio::test]
async fn what_was_cut_off_is_judged_by_how_the_account_reads() {
    for off in [false, true] {
        let ana = Invited::new(&format!("cut-off-{off}")).on_emby(Odd::Nothing);
        with(&ana.house, |house| {
            if let Some(policy) = house.policy.as_object_mut() {
                policy.insert("IsDisabled".to_owned(), json!(off));
            }
        });
        let ending = Ending {
            account: "known".to_owned(),
            name: Some("ana".to_owned()),
            at: now(),
            left: false,
        };
        let endings = Endings::default().with(ending);
        ana.config.write(File::Endings, &endings.written());
        assert_eq!(told(&ana).await, None, "nobody has looked yet");

        assert_eq!(looked(&ana.service, now()).await, Ok(()));

        assert_eq!(ana.policy("IsDisabled"), json!(off));
        assert_eq!(
            told(&ana).await.map_or(0, |told| told.len()),
            usize::from(off)
        );
    }
}

/// Where a record like that cannot be read nobody is switched off, and the next look sets it aside.
#[tokio::test]
async fn an_unreadable_record_of_accounts_that_are_off_switches_nobody_off() {
    let ana = Invited::new("endings-unreadable").on_emby(Odd::Nothing);
    ana.config.write(File::Endings, "not a record");
    let records = crate::serving::recording::Records(&ana.config.0);

    assert!(!records.switching_off("known", None).await);
    assert!(ana.contract().locks().await.is_err());
    assert_eq!(looked(&ana.service, now()).await, Ok(()));

    assert!(records.switching_off("known", None).await);
}

/// Once a password may have been set, a second try that reaches no media server says that it is
/// not certain, and never that nothing changed.
#[tokio::test]
async fn a_second_try_at_a_silent_server_does_not_say_that_nothing_changed() {
    let ana = Invited::new("begun-then-silent");
    with(&ana.house, |house| house.odd = Odd::SetsAnother);
    assert!(ana.chooses(&MINE).await.contains(UNSURE));
    with(&ana.house, |house| {
        house.odd = Odd::Nothing;
        house.silent_after = 0;
    });

    let said = ana.chooses(&OURS).await;

    assert!(said.contains(UNSURE) && !said.contains(UNCHANGED));
    let claims = ana.claims();
    let claim = claims.of(&TokenHash::of(SECRET));
    assert_eq!(claim.map(|claim| claim.finished), Some(false));
}

/// The number of wrong passwords is not raised where the one to put back could not be noted: no
/// password is chosen then, and the invitation stands.
#[tokio::test]
async fn a_number_that_cannot_be_noted_is_not_raised_and_no_password_is_chosen() {
    let ana = Invited::new("number-unkept");
    let in_the_way = format!("{}.writing", File::Waiting.name());
    let in_the_way = ana.config.0.join(in_the_way);
    let _ = std::fs::create_dir(&in_the_way);

    assert!(ana.chooses(&MINE).await.contains(UNCHANGED));

    assert_eq!(ana.policy("LoginAttemptsBeforeLockout"), json!(5));
    assert_eq!(ana.password(), INTERIM);
    assert!(ana.claims().made.is_empty());
    let _ = std::fs::remove_dir(&in_the_way);
    assert!(ana.chooses(&MINE).await.contains(SET));
}
