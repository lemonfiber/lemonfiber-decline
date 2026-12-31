//! What stands after a password was chosen at an unlucky moment.

use std::time::Duration;

use serde_json::json;
use tokio::sync::Mutex;

use super::super::locking::OWN;
use super::super::now;
use super::{with, Invited, Odd, EARLIER, INTERIM, MINE, OURS, SECRET, SET, UNCHANGED, UNSURE};
use crate::claiming::Others as _;
use crate::formats::claim::ChosenAt;
use crate::formats::decline::{File, TokenHash};
use crate::formats::server::{ActsOn, Dialect};
use crate::formats::waiting::{Declining, Waiting};
use crate::locking::{Short, NOBODY};
use crate::serving::choosing::{again, Meanwhile};
use crate::serving::looking::looked;
use crate::serving::media_server;
use crate::serving::recording::Records;

const NUMBER: &str = "LoginAttemptsBeforeLockout";

/// `password` tried again as the one typed at `turn`, without the wait before it.
async fn try_again(ana: &Invited, password: &str, turn: u64) {
    let words = (SECRET.to_owned(), password.to_owned());
    let by = (ChosenAt::Page, turn);
    again(ana.service.clone(), by, words, Duration::ZERO).await;
}

/// Somebody invited with a one-time code on Emby, which does what is `odd`.
fn on_emby(name: &str, odd: Odd) -> Invited {
    let ana = Invited::by(name, true);
    with(&ana.house, |house| {
        house.policy = json!({"IsAdministrator": false, "IsDisabled": false, "LockedOutDate": 0});
        house.odd = odd;
    });
    let server = ActsOn::at(Dialect::Emby, ana.service.settings.jellyfin.to_string());
    ana.config.write(File::Server, &server.written());
    ana
}

fn finished(ana: &Invited) -> Option<bool> {
    let claims = ana.claims();
    claims.of(&TokenHash::of(SECRET)).map(|one| one.finished)
}

/// The password proved itself and the disk was full just then. On Emby nothing else tells that it
/// did, and the account is not shut for it.
#[tokio::test]
async fn a_password_said_to_be_set_opens_the_account_though_that_could_not_be_recorded() {
    let ana = Invited::by("unrecorded", true);
    let place = ana
        .config
        .0
        .join(format!("{}.writing", File::Claims.name()));
    with(&ana.house, |house| {
        house.policy = json!({"IsAdministrator": false, "IsDisabled": false, "LockedOutDate": 0});
        house.in_the_way = Some(place.clone());
    });
    let server = ActsOn::at(Dialect::Emby, ana.service.settings.jellyfin.to_string());
    ana.config.write(File::Server, &server.written());

    assert!(ana.chooses(&MINE).await.contains(SET));
    assert_eq!(finished(&ana), Some(false));
    assert_eq!(looked(&ana.service, now()).await, Err(Short::Unkept));
    assert_eq!(ana.policy("LockedOutDate"), json!(0));

    let _ = std::fs::remove_dir(&place);
    assert_eq!(looked(&ana.service, now()).await, Ok(()));
    assert_eq!(finished(&ana), Some(true));
    assert_eq!(ana.policy("LockedOutDate"), json!(0));
}

/// The change took and the server fell silent before that was seen. While the invitation is open
/// wrong passwords lock nothing, and once its person is in they do again.
#[tokio::test]
async fn whoever_gets_in_after_nobody_could_be_certain_is_guarded_again() {
    let mut met = 0;
    for silent_after in 0..20 {
        let ana = Invited::new(&format!("in-after-all-{silent_after}"));
        with(&ana.house, |house| {
            house.silent_after = silent_after;
            house.logs = true;
        });
        let said = ana.chooses(&MINE).await;
        with(&ana.house, |house| house.silent_after = usize::MAX);
        if !said.contains(UNSURE) || ana.password() != *MINE {
            continue;
        }
        met += 1;

        assert_eq!(looked(&ana.service, now()).await, Ok(()));
        assert_eq!(looked(&ana.service, now() + 1_000).await, Ok(()));
        assert_eq!(ana.policy(NUMBER), json!(-1), "{silent_after}");
        assert_eq!(finished(&ana), Some(false), "{silent_after}");

        with(&ana.house, |house| house.signed_in = Some(now() + 30));
        assert_eq!(looked(&ana.service, now()).await, Ok(()));
        assert_eq!(ana.policy(NUMBER), json!(5), "{silent_after}");
        assert_eq!(finished(&ana), Some(true), "{silent_after}");
    }
    assert!(met > 0);
}

/// Somebody in an account whose password never moved is a device that was signed in before.
#[tokio::test]
async fn somebody_who_was_in_before_finishes_no_claim() {
    let ana = Invited::new("in-before");
    with(&ana.house, |house| house.odd = Odd::SetsAnother);
    assert!(ana.chooses(&MINE).await.contains(UNSURE));
    with(&ana.house, |house| house.signed_in = Some(now() + 30));

    assert_eq!(looked(&ana.service, now()).await, Ok(()));

    assert_eq!(finished(&ana), Some(false));
    assert_eq!(ana.policy(NUMBER), json!(-1));
}

/// Whoever runs the server set a stricter number while the invitation was open.
#[tokio::test]
async fn a_number_set_while_the_invitation_was_open_is_the_one_that_comes_back() {
    let ana = Invited::new("stricter");
    assert_eq!(looked(&ana.service, now()).await, Ok(()));
    with(&ana.house, |house| {
        if let Some(policy) = house.policy.as_object_mut() {
            policy.insert(NUMBER.to_owned(), json!(3));
        }
    });

    assert!(ana.chooses(&MINE).await.contains(SET));
    with(&ana.house, |house| house.signed_in = Some(now() + 30));
    assert_eq!(looked(&ana.service, now()).await, Ok(()));

    assert_eq!(ana.policy(NUMBER), json!(3));
}

/// The media server did not take the write that lets wrong passwords lock nothing, so a later look
/// makes it.
#[tokio::test]
async fn an_account_a_try_could_not_open_is_opened_by_a_later_look() {
    let ana = Invited::new("unwidened");
    with(&ana.house, |house| house.odd = Odd::RefusesWrites);
    assert!(ana.chooses(&MINE).await.contains(UNCHANGED));
    assert_eq!(ana.policy(NUMBER), json!(5));

    with(&ana.house, |house| house.odd = Odd::Nothing);
    assert_eq!(looked(&ana.service, now()).await, Ok(()));

    assert_eq!(ana.policy(NUMBER), json!(-1));
    assert_eq!(ana.password(), INTERIM);
}

/// This service never got in, so whoever was in the account in those seconds used the code.
#[tokio::test]
async fn a_code_used_while_a_try_got_nowhere_is_ended() {
    let ana = Invited::by("used-meanwhile", true);
    assert_eq!(looked(&ana.service, now()).await, Ok(()));
    with(&ana.house, |house| house.odd = Odd::SignsInAnother);

    assert!(ana.chooses(&MINE).await.contains(UNCHANGED));
    with(&ana.house, |house| house.odd = Odd::Nothing);
    assert_eq!(looked(&ana.service, now()).await, Ok(()));

    assert_eq!(ana.policy("AuthenticationProviderId"), json!(NOBODY));
}

/// Its account is an administrator's by now, which is never switched off, so it can be signed in to
/// and nothing says that it cannot.
#[tokio::test]
async fn a_decline_of_an_administrators_account_is_not_said_to_be_done() {
    let ana = Invited::new("declined-administrator");
    let waiting = Waiting::default().declining(Declining {
        token: TokenHash::of(SECRET),
        account: "known".to_owned(),
        at: ana.issued,
    });
    ana.config.write(File::Waiting, &waiting.written());
    with(&ana.house, |house| {
        if let Some(policy) = house.policy.as_object_mut() {
            policy.insert("IsAdministrator".to_owned(), json!(true));
        }
    });

    assert_eq!(looked(&ana.service, now()).await, Ok(()));

    assert!(!ana.config.read(File::Refusals).contains("known"));
    let waiting = Waiting::read(&ana.config.read(File::Waiting)).unwrap_or_default();
    assert!(waiting.is_declining(&TokenHash::of(SECRET)));
}

/// The media server said yes to opening the account again, and shut it once more right after the
/// chosen password had proved itself.
#[tokio::test]
async fn an_account_shut_again_right_after_its_password_was_chosen_is_opened_again() {
    let ana = Invited::with_a_code_used("shut-again", now()).await;
    with(&ana.house, |house| house.shuts_after = Some(3));

    assert!(ana.chooses(&MINE).await.contains(SET));

    assert_eq!(ana.policy("AuthenticationProviderId"), json!(OWN));
}

/// The server was silent as the password was to prove itself, and answers again a moment later.
/// Nobody has to come back for it.
#[tokio::test]
async fn a_password_nobody_could_be_certain_of_proves_itself_once_the_server_answers() {
    let ana = Invited::by("tried-again", true);
    with(&ana.house, |house| house.odd = Odd::Besieged);
    assert!(ana.chooses(&MINE).await.contains(UNSURE));
    assert_eq!(finished(&ana), Some(false));

    with(&ana.house, |house| house.odd = Odd::Nothing);
    try_again(&ana, &MINE, 1).await;

    assert_eq!(finished(&ana), Some(true));
    assert_eq!(ana.password(), *MINE);
    assert_eq!(ana.policy("AuthenticationProviderId"), json!(OWN));
}

/// Its person typed another one since, and was told about that one.
#[tokio::test]
async fn a_password_somebody_typed_another_after_is_not_tried_again() {
    let ana = Invited::new("typed-another");
    with(&ana.house, |house| house.odd = Odd::Besieged);
    assert!(ana.chooses(&MINE).await.contains(UNSURE));
    assert!(ana.chooses(&OURS).await.contains(UNSURE));
    with(&ana.house, |house| house.odd = Odd::Nothing);
    let _ = ana.asked();

    try_again(&ana, &MINE, 1).await;

    assert!(ana.asked().is_empty());
}

/// A claim nobody could be certain of, whose password took: its person is in by the time the
/// server answers again.
async fn in_after_all(name: &str) -> Option<Invited> {
    for silent_after in 0..20 {
        let ana = Invited::new(&format!("{name}-{silent_after}"));
        with(&ana.house, |house| {
            house.silent_after = silent_after;
            house.logs = true;
        });
        let said = ana.chooses(&MINE).await;
        with(&ana.house, |house| house.silent_after = usize::MAX);
        if said.contains(UNSURE) && ana.password() == *MINE {
            let _ = looked(&ana.service, now()).await;
            with(&ana.house, |house| house.signed_in = Some(now() + 30));
            return Some(ana);
        }
    }
    None
}

/// The server refuses to let that one account be read, and the record cannot be written: neither
/// loses the claim.
#[tokio::test]
async fn a_claim_that_cannot_be_read_or_recorded_just_then_is_finished_by_a_later_look() {
    let ana = in_after_all("later").await;
    assert!(ana.is_some());
    let Some(ana) = ana else {
        return;
    };
    with(&ana.house, |house| house.odd = Odd::Refuses);
    assert_eq!(looked(&ana.service, now()).await, Ok(()));
    assert_eq!(finished(&ana), Some(false));

    with(&ana.house, |house| house.odd = Odd::Nothing);
    let place = ana
        .config
        .0
        .join(format!("{}.writing", File::Claims.name()));
    let _ = std::fs::create_dir(&place);
    assert_eq!(looked(&ana.service, now()).await, Err(Short::Unkept));
    assert_eq!(finished(&ana), Some(false));

    let _ = std::fs::remove_dir(&place);
    assert_eq!(looked(&ana.service, now()).await, Ok(()));
    assert_eq!(finished(&ana), Some(true));
}

/// The record of claims cannot be read while one waits to be written there: nothing is written
/// over it, and no account is taken for one nobody finished.
#[tokio::test]
async fn a_claim_waits_for_a_record_that_can_be_read() {
    let ana = Invited::new("record-unread");
    let place = ana
        .config
        .0
        .join(format!("{}.writing", File::Claims.name()));
    with(&ana.house, |house| house.in_the_way = Some(place.clone()));
    assert!(ana.chooses(&MINE).await.contains(SET));
    let _ = std::fs::remove_dir(&place);
    ana.config.write(File::Claims, "not a record");

    assert_eq!(looked(&ana.service, now()).await, Err(Short::Unkept));

    assert_eq!(ana.config.read(File::Claims), "not a record");
}

/// The server stays silent for all of the tries, and the invitation stays open.
#[tokio::test]
async fn a_password_is_not_tried_again_for_ever() {
    let ana = Invited::new("silent-for-good");
    with(&ana.house, |house| house.odd = Odd::SetsAnother);
    assert!(ana.chooses(&MINE).await.contains(UNSURE));
    with(&ana.house, |house| house.silent_after = 0);

    try_again(&ana, &MINE, 1).await;

    assert_eq!(finished(&ana), Some(false));
}

/// Somebody signs in with their code as soon as the media server is back from a silence. The
/// first look it answers ends the code.
#[tokio::test]
async fn a_code_used_right_after_a_silence_ends_at_the_first_look_that_is_answered() {
    let ana = Invited::by("silent-code", true);
    let at = now();
    with(&ana.house, |house| house.silent_after = 0);
    for later in [0, 10, 20, 30, 40, 50] {
        let ended = looked(&ana.service, at + later).await;
        assert_eq!(ended, Err(Short::Silent), "{later}");
    }
    with(&ana.house, |house| {
        house.silent_after = usize::MAX;
        house.signed_in = Some(at + 51);
    });

    assert_eq!(looked(&ana.service, at + 60).await, Ok(()));

    assert_eq!(ana.policy("AuthenticationProviderId"), json!(NOBODY));
}

/// Emby lets a sign-in with the code through as the password changes, and only the password set
/// once more ends it. That is done as soon as the first one proves itself, though its person typed
/// another meanwhile and was told that the first one counts.
#[tokio::test]
async fn on_emby_a_password_that_proves_itself_later_is_set_once_more() {
    for typed_another in [false, true] {
        let ana = Invited::by(&format!("emby-later-{typed_another}"), true);
        with(&ana.house, |house| {
            house.policy =
                json!({"IsAdministrator": false, "IsDisabled": false, "LockedOutDate": 0});
            house.odd = Odd::Besieged;
        });
        let server = ActsOn::at(Dialect::Emby, ana.service.settings.jellyfin.to_string());
        ana.config.write(File::Server, &server.written());
        assert!(ana.chooses(&MINE).await.contains(UNSURE));
        with(&ana.house, |house| house.odd = Odd::Nothing);
        if typed_another {
            assert!(ana.chooses(&OURS).await.contains(EARLIER));
        }
        assert_eq!(finished(&ana), Some(false), "{typed_another}");
        let _ = ana.asked();

        try_again(&ana, &MINE, 1).await;

        let set = ana.asked().iter().filter(|one| **one == "password").count();
        assert_eq!(set, 1, "{typed_another}");
        assert_eq!(finished(&ana), Some(true), "{typed_another}");
        assert_eq!(ana.password(), *MINE);
    }
}

/// The answer to the change was lost, so nothing says that the password was set, and no try comes
/// after. The page says that it counts, so it has to open the account.
#[tokio::test]
async fn on_emby_the_password_that_is_said_to_count_opens_the_account() {
    let ana = on_emby("emby-counts", Odd::BesiegedUnanswered);
    assert!(ana.chooses(&MINE).await.contains(UNSURE));
    assert_eq!(ana.password(), *MINE);
    with(&ana.house, |house| house.odd = Odd::Nothing);

    assert!(ana.chooses(&OURS).await.contains(EARLIER));
    assert_eq!(looked(&ana.service, now()).await, Ok(()));

    assert_eq!(ana.policy("LockedOutDate"), json!(0));
    assert_eq!(ana.password(), *MINE);
}

/// The service was certain of the first password by itself just before another one is typed. Whoever
/// types the first one again reads that the invitation was used.
#[tokio::test]
async fn another_password_typed_after_all_is_told_that_the_earlier_one_counts() {
    let ana = Invited::new("after-all");
    with(&ana.house, |house| house.odd = Odd::Besieged);
    assert!(ana.chooses(&MINE).await.contains(UNSURE));
    with(&ana.house, |house| house.odd = Odd::Nothing);
    try_again(&ana, &MINE, 1).await;
    assert_eq!(finished(&ana), Some(true));

    assert!(ana.chooses(&OURS).await.contains(EARLIER));
    assert!(ana.chooses(&MINE).await.contains("was used already"));
    assert_eq!(ana.password(), *MINE);
}

/// The clock ran a month ahead as the password was chosen. Every look reads the record anew, and the
/// five minutes pass all the same.
#[tokio::test]
async fn a_clock_set_back_since_a_password_was_chosen_keeps_no_limit_off() {
    let ana = Invited::new("set-back");
    assert!(ana.chooses(&MINE).await.contains(SET));
    let mut waiting = Waiting::read(&ana.config.read(File::Waiting)).unwrap_or_default();
    assert!(!waiting.settling.is_empty());
    for one in &mut waiting.settling {
        one.at += 30 * 24 * 60 * 60;
    }
    ana.config.write(File::Waiting, &waiting.written());
    let at = now();

    assert_eq!(looked(&ana.service, at).await, Ok(()));
    assert_eq!(ana.policy(NUMBER), json!(-1));
    assert_eq!(looked(&ana.service, at + 301).await, Ok(()));

    assert_eq!(ana.policy(NUMBER), json!(5));
}

/// A claim that takes long ends the used code of somebody else, leaves its own account alone, and
/// does not ask the server at every step.
#[tokio::test]
async fn a_code_used_while_somebody_else_chooses_a_password_is_ended() {
    for (chooses, provider) in [("known", OWN), ("another", NOBODY)] {
        let ana = Invited::by(&format!("beside-{chooses}"), true);
        with(&ana.house, |house| house.signed_in = Some(now()));
        let server = media_server(&ana.service.settings).await;
        assert!(server.is_some());
        let Some(server) = server else {
            return;
        };
        let records = Records(&ana.config.0);
        let meanwhile = Meanwhile {
            records: &records,
            server: &server,
            account: chooses,
            last: Mutex::new(None),
        };

        meanwhile.looked_after().await;

        assert_eq!(ana.policy("AuthenticationProviderId"), json!(provider));
        let _ = ana.asked();
        meanwhile.looked_after().await;
        assert!(ana.asked().is_empty());
    }
}

/// Somebody signed in with their code and set a password at the media server itself before the look
/// that ends the code. No password opens the account then, and the page says whom to ask.
#[tokio::test]
async fn whoever_set_a_password_elsewhere_after_their_code_is_told_to_ask_for_a_new_invitation() {
    let ana = Invited::with_a_code_used("elsewhere", now()).await;
    with(&ana.house, |house| OURS.clone_into(&mut house.password));

    let said = ana.chooses(&MINE).await;

    assert!(said.contains("ask whoever sent it for a new one"), "{said}");
    assert_eq!(looked(&ana.service, now()).await, Ok(()));
    assert_eq!(ana.policy("AuthenticationProviderId"), json!(NOBODY));
}
