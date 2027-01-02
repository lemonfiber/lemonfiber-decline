//! Whose locks are taken over: those of the accounts the core named, and nobody else's.

use serde_json::json;

use super::super::{HELD_FOR, NOBODY};
use super::{FELL, House, OWN, Short, answers, stands};
use crate::formats::lock::{Locks, Standing};
use crate::formats::server::Whose;
use crate::policy::PROVIDER;

/// Somebody else's locks alone.
fn somebody_elses() -> Whose {
    Whose::Named(vec!["4f1c".to_owned()])
}

/// A lock of an account the core did not name is passed by: nothing is written to the account and
/// nothing recorded of it. One it named is taken over, however its identifier is written.
#[tokio::test]
async fn only_a_lock_of_an_account_the_core_named_is_taken_over() {
    for whose in [somebody_elses(), Whose::Named(Vec::new())] {
        let house = House::locked();

        let (locks, ended) = house.pass_for(FELL + 5, Locks::default(), &whose).await;

        assert_eq!(ended, Ok(()));
        assert!(locks.kept.is_empty() && locks.seen.holds(1, FELL));
        assert_eq!(house.of("IsDisabled"), json!(true));
        assert!(!house.happened().contains(&"written".to_owned()));
    }

    let house = House::locked();
    let named = Whose::Named(vec!["8C-7A".to_owned()]);
    let (locks, _) = house.pass_for(FELL + 5, Locks::default(), &named).await;
    assert!(matches!(stands(&locks).as_slice(), [Standing::Held(_)]));
}

/// A hold that stands on an account named no longer is lifted when its time is over and not
/// before, and so is one whose record says that it was about to be.
#[tokio::test]
async fn a_hold_on_an_account_named_no_longer_is_finished() {
    let house = House::locked();
    let (held, _) = house.pass(FELL + 5, Locks::default()).await;
    let standing = stands(&held);
    let [Standing::Held(aside)] = standing.as_slice() else {
        unreachable!("a fresh lock is held: {standing:?}")
    };
    let taking = held
        .clone()
        .standing("8c7a", FELL, &Standing::Taking(aside.clone()));
    for locks in [held, taking] {
        house.set(PROVIDER, json!(NOBODY));
        house.happened();

        let (locks, _) = house
            .pass_for(FELL + HELD_FOR - 1, locks, &somebody_elses())
            .await;
        assert_eq!(house.of(PROVIDER), json!(NOBODY));
        assert!(!house.happened().contains(&"written".to_owned()));

        let (locks, ended) = house
            .pass_for(FELL + HELD_FOR, locks, &somebody_elses())
            .await;
        assert_eq!(ended, Ok(()));
        assert_eq!(stands(&locks), [Standing::Lifted]);
        assert_eq!(house.of(PROVIDER), json!(OWN));
    }
}

/// A lock that was seen or about to be held, and never was, is let go of once its account is named
/// no longer.
#[tokio::test]
async fn a_lock_not_held_yet_is_let_go_of_once_its_account_is_named_no_longer() {
    let cut = House::locked();
    answers(&cut.writing, false);
    let (taking, _) = cut.pass(FELL + 5, Locks::default()).await;
    assert!(matches!(stands(&taking).as_slice(), [Standing::Taking(_)]));
    let seen = taking.clone().standing("8c7a", FELL, &Standing::Seen);
    assert_eq!(stands(&seen), [Standing::Seen]);
    for locks in [taking, seen] {
        let house = House::locked();

        let (locks, ended) = house.pass_for(FELL + 15, locks, &somebody_elses()).await;

        assert_eq!(ended, Ok(()));
        assert!(stands(&locks).is_empty(), "{locks:?}");
        assert_eq!(house.of("IsDisabled"), json!(true));
        assert!(!house.happened().contains(&"written".to_owned()));
    }
}

/// Letting go of a lock is recorded, and where it cannot be the pass ends.
#[tokio::test]
async fn a_lock_whose_letting_go_cannot_be_recorded_ends_the_pass() {
    let house = House::locked();
    answers(&house.writing, false);
    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
    if let Ok(mut left) = house.keeping.lock() {
        *left = 0;
    }

    let (_, ended) = house.pass_for(FELL + 15, locks, &somebody_elses()).await;

    assert_eq!(ended, Err(Short::Unkept));
}

/// An account named no longer that the server does not know keeps its hold on record until one
/// knows it again.
#[tokio::test]
async fn a_hold_on_an_account_nobody_knows_stays_on_record() {
    let house = House::locked();
    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
    let known = house.account.lock().ok().and_then(|mut one| one.take());
    let (locks, _) = house.pass(FELL + HELD_FOR, locks).await;

    let (locks, _) = house
        .pass_for(FELL + HELD_FOR + 10, locks, &somebody_elses())
        .await;
    assert!(matches!(stands(&locks).as_slice(), [Standing::Away(_)]));

    if let Ok(mut account) = house.account.lock() {
        *account = known;
    }
    let (locks, _) = house
        .pass_for(FELL + HELD_FOR + 20, locks, &somebody_elses())
        .await;
    assert_eq!(stands(&locks), [Standing::Lifted]);
    assert_eq!(house.of(PROVIDER), json!(OWN));
}
