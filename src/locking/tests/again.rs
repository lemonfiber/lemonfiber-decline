//! An account locked again while an earlier lock of it is still held, and what is read of the
//! log a second time.

use serde_json::json;

use super::super::carrying::PROVIDER;
use super::super::{HELD_FOR, NOBODY, READ_AGAIN};
use super::{answers, entry, stands, House, FELL, OWN};
use crate::formats::lock::{Locks, Standing};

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
    assert_eq!(locks.seen.entries, [9]);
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
