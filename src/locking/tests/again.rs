//! An account locked again while an earlier lock of it is still held, and what is read of the
//! log a second time.

use serde_json::json;

use super::super::{HELD_FOR, NOBODY, READ_AGAIN};
use super::{answers, entry, stands, House, FELL, OWN};
use crate::formats::lock::{Locks, Standing};
use crate::policy::PROVIDER;

const AGAIN: u64 = FELL + 60;

/// An account held since [`FELL`] that was locked again at [`AGAIN`], after somebody wrote the
/// provider `provider` and `allowed` wrong passwords to it by hand.
async fn locked_again(provider: &str, allowed: i64) -> (House, Locks) {
    let mut house = House::locked();
    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
    assert_eq!(house.of(PROVIDER), json!(NOBODY));
    house.set(PROVIDER, json!(provider));
    house.set("LoginAttemptsBeforeLockout", json!(allowed));
    house.set("InvalidLoginAttemptCount", json!(allowed));
    house.set("IsDisabled", json!(true));
    house.entries.push(entry(2, AGAIN));
    (house, locks)
}

#[tokio::test]
async fn an_account_opened_by_hand_and_locked_again_opens_after_the_second_lock() {
    for (provider, back) in [(OWN, OWN), ("Ldap", "Ldap"), (NOBODY, OWN)] {
        let (house, locks) = locked_again(provider, 3).await;

        let (locks, _) = house.pass(AGAIN + 5, locks).await;
        assert!(matches!(stands(&locks).as_slice(), [Standing::Held(_)]));
        assert_eq!(house.of("IsDisabled"), json!(false));

        for at in [FELL + HELD_FOR, AGAIN + HELD_FOR - 1] {
            let (after, _) = house.pass(at, locks.clone()).await;
            assert!(matches!(stands(&after).as_slice(), [Standing::Held(_)]));
            assert_eq!(house.of(PROVIDER), json!(NOBODY), "{provider}");
        }

        let (locks, _) = house.pass(AGAIN + HELD_FOR, locks).await;
        assert_eq!(stands(&locks), [Standing::Lifted]);
        assert_eq!(house.of(PROVIDER), json!(back), "{provider}");
        assert_eq!(house.of("LoginAttemptsBeforeLockout"), json!(3));
    }
}

#[tokio::test]
async fn a_second_lock_whose_takeover_is_cut_off_is_finished_with_the_right_provider() {
    for provider in [OWN, NOBODY] {
        let (house, locks) = locked_again(provider, 3).await;
        answers(&house.writing, false);
        let (locks, ended) = house.pass(AGAIN + 5, locks).await;
        assert!(ended.is_err());
        answers(&house.writing, true);

        let (locks, _) = house.pass(AGAIN + 15, locks).await;
        assert_eq!(house.of("IsDisabled"), json!(false));
        assert_eq!(house.of(PROVIDER), json!(NOBODY));

        let (locks, _) = house.pass(AGAIN + HELD_FOR, locks).await;
        assert_eq!(stands(&locks), [Standing::Lifted]);
        assert_eq!(house.of(PROVIDER), json!(OWN));
    }
}

#[tokio::test]
async fn an_entry_already_met_is_not_met_again_when_the_look_moves_on() {
    let mut house = House::locked();
    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
    let (locks, _) = house.pass(FELL + HELD_FOR, locks).await;
    let later = FELL + 3 * READ_AGAIN;
    house.entries.push(entry(9, later - 60));

    let (locks, _) = house.pass(later, locks).await;
    assert_eq!(locks.seen.at, later - READ_AGAIN);
    assert!(locks.seen.entries.iter().eq([&(9, later - 60)]));
    house.set("IsDisabled", json!(true));
    let (locks, _) = house.pass(later + 10, locks).await;

    assert_eq!(stands(&locks), [Standing::Lifted]);
}

#[tokio::test]
async fn the_look_moves_to_an_hour_back_once_it_reaches_more_than_two_hours_back() {
    let house = House::locked();
    let mut locks = Locks::default();
    locks.seen.at = FELL + 100;
    locks.reconciled = true;

    let (locks, _) = house.pass(FELL + 100 + 2 * READ_AGAIN, locks).await;
    assert_eq!(locks.seen.at, FELL + 100);

    let (locks, _) = house.pass(FELL + 101 + 2 * READ_AGAIN, locks).await;
    assert_eq!(locks.seen.at, FELL + 101 + READ_AGAIN);
}

/// `locks` as a service that starts again reads them.
fn restarted(locks: &Locks) -> Locks {
    Locks::read(&locks.written()).unwrap_or_default()
}

/// The clock goes back, by less and by more than is read again, and forward, with and without a
/// restart in between. An account locked after that is held and let in again as ever.
#[tokio::test]
async fn an_account_locked_again_after_the_clock_was_set_is_let_in_again() {
    let day = 24 * 60 * 60;
    for (after, now) in [
        ("a little back", FELL - 60),
        ("hours back", FELL - 5 * READ_AGAIN),
        ("days back", FELL - 3 * day),
        ("hours forward", FELL + 5 * READ_AGAIN),
        ("days forward", FELL + 3 * day),
    ] {
        for restarts in [false, true] {
            let mut house = House::locked();
            let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
            let (locks, _) = house.pass(FELL + HELD_FOR, locks).await;
            let (mut locks, _) = house.pass(FELL + 3 * READ_AGAIN, locks).await;
            assert_eq!(stands(&locks), [Standing::Lifted]);
            if restarts {
                locks = restarted(&locks);
            }

            let (locks, _) = house.pass(now, locks).await;
            house.set("IsDisabled", json!(true));
            house.set("InvalidLoginAttemptCount", json!(6));
            house.entries.push(entry(2, now + 5));
            let (locks, _) = house.pass(now + 10, locks).await;

            assert_eq!(house.of(PROVIDER), json!(NOBODY), "{after}");
            assert_eq!(locks.unfinished().len(), 1, "{after}");
            let (locks, _) = house.pass(now + 5 + HELD_FOR, locks).await;
            assert_eq!(house.of(PROVIDER), json!(OWN), "{after}");
            assert_eq!(house.of("IsDisabled"), json!(false), "{after}");
            assert!(locks.unfinished().is_empty(), "{after}");
        }
    }
}

/// A hold lasts a quarter of an hour from the moment the clock was set back, and an account
/// locked anew meanwhile is held for that.
#[tokio::test]
async fn a_hold_lasts_no_longer_because_the_clock_was_set_back() {
    for restarts in [false, true] {
        let house = House::locked();
        let (mut locks, _) = house.pass(FELL + 5, Locks::default()).await;
        if restarts {
            locks = restarted(&locks);
        }
        let now = FELL - 5 * READ_AGAIN;

        let (locks, _) = house.pass(now, locks).await;
        let (locks, _) = house.pass(now + HELD_FOR - 1, restarted(&locks)).await;
        assert_eq!(house.of(PROVIDER), json!(NOBODY));
        let (locks, _) = house.pass(now + HELD_FOR, locks).await;

        assert_eq!(stands(&locks), [Standing::Lifted]);
        assert_eq!(house.of(PROVIDER), json!(OWN));
    }
}

/// Somebody still held when the clock goes back is locked once more after it.
#[tokio::test]
async fn an_account_held_when_the_clock_was_set_back_and_locked_again_is_held_anew() {
    let mut house = House::locked();
    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
    let now = FELL - 5 * READ_AGAIN;
    let (locks, _) = house.pass(now, locks).await;
    for (field, value) in [
        (PROVIDER, json!(OWN)),
        ("LoginAttemptsBeforeLockout", json!(5)),
        ("InvalidLoginAttemptCount", json!(6)),
        ("IsDisabled", json!(true)),
    ] {
        house.set(field, value);
    }
    house.entries.push(entry(2, now + 60));

    let (locks, _) = house.pass(now + 65, locks).await;
    assert!(matches!(stands(&locks).as_slice(), [Standing::Held(_)]));
    let (locks, _) = house.pass(now + 60 + HELD_FOR, locks).await;

    assert_eq!(stands(&locks), [Standing::Lifted]);
    assert_eq!(house.of(PROVIDER), json!(OWN));
}

/// The clock goes back and the account is locked before the next look, which meets the old
/// lock again beside the new one, dated ahead of it.
#[tokio::test]
async fn a_lock_that_falls_before_the_first_look_after_the_clock_went_back_is_taken_over() {
    let mut house = House::locked();
    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
    let (locks, _) = house.pass(FELL + HELD_FOR, locks).await;
    let (locks, _) = house.pass(FELL + 5 * READ_AGAIN, locks).await;
    assert!(locks.seen.entries.is_empty());
    let now = FELL - READ_AGAIN;
    house.set("IsDisabled", json!(true));
    house.set("InvalidLoginAttemptCount", json!(6));
    house.entries.push(entry(2, now - 5));

    let (locks, _) = house.pass(now, locks).await;

    assert_eq!(locks.unfinished().len(), 1);
    assert_eq!(house.of(PROVIDER), json!(NOBODY));
}
