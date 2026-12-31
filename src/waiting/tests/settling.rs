//! The moments after a password was chosen, while others may go on trying the one before it.

use serde_json::{json, Value};

use super::{invitation, put, Books, House, NOW, OWN};
use crate::formats::decline::Table;
use crate::formats::server::Dialect;
use crate::formats::waiting::{Settling, Waiting};
use crate::formats::TokenHash;
use crate::locking::{Not, Short};
use crate::policy::{ALLOWED, ANY_NUMBER, DISABLED, PROVIDER};

const LOCKED_AT: &str = "LockedOutDate";
const FIVE_MINUTES: u64 = 5 * 60;

/// `waiting` once the person called `known` chose a password at [`NOW`], the media server naming
/// `last_in` for the account right after.
fn chosen(waiting: Waiting, last_in: Option<u64>) -> Waiting {
    waiting.chosen(Settling {
        token: TokenHash::of("secret"),
        account: "known".to_owned(),
        last_in,
        at: NOW,
    })
}

/// A house whose account allowed seven wrong passwords before its invitation, and a password
/// chosen with it.
async fn seven() -> (House, Books, Waiting) {
    let mut house = House::invited();
    house.last_in = Some(NOW);
    house.set(ALLOWED, json!(7));
    let books = Books::offering(false);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    let (waiting, _) = house.look(&books, waiting).await;
    let _ = house.happened();
    (house, books.claimed(), chosen(waiting, Some(NOW)))
}

#[tokio::test]
async fn once_its_person_is_in_wrong_passwords_lock_an_account_again() {
    let (mut house, claimed, waiting) = seven().await;
    let (waiting, _) = house.look(&claimed, waiting).await;
    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));

    house.last_in = Some(NOW + 3);
    let (waiting, _) = house.look_later(10, &claimed, waiting).await;

    assert_eq!(house.field(ALLOWED), Some(json!(7)));
    assert!(waiting.kept.is_empty() && waiting.settling.is_empty());
}

/// Wrong passwords move no date, so they are nobody signing in: the number comes back after five
/// minutes, tried or not.
#[tokio::test]
async fn where_nobody_gets_in_wrong_passwords_lock_an_account_again_after_five_minutes() {
    let (house, claimed, waiting) = seven().await;

    let (waiting, _) = house.look(&claimed, waiting).await;
    let (waiting, _) = house.look_later(FIVE_MINUTES - 1, &claimed, waiting).await;
    assert!(house.happened().is_empty());
    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));

    let (waiting, _) = house.look_later(FIVE_MINUTES, &claimed, waiting).await;
    assert_eq!(house.field(ALLOWED), Some(json!(7)));
    assert!(waiting.kept.is_empty() && waiting.settling.is_empty());
}

/// A moment nobody can read is no sign of anybody, before or after.
#[tokio::test]
async fn where_the_server_does_not_say_who_was_in_only_the_time_counts() {
    for (then, since) in [(Some(u64::MAX), Some(NOW + 3)), (Some(NOW), Some(u64::MAX))] {
        let (mut house, claimed, mut waiting) = seven().await;
        for one in &mut waiting.settling {
            one.last_in = then;
        }
        house.last_in = since;

        let (waiting, _) = house.look_later(10, &claimed, waiting).await;
        assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
        let _ = house.look_later(FIVE_MINUTES, &claimed, waiting).await;
        assert_eq!(house.field(ALLOWED), Some(json!(7)));
    }
}

/// What ended with a one-time code opens at once, and only the number of wrong passwords waits.
#[tokio::test]
async fn a_chosen_password_opens_an_account_whose_code_ended_at_once() {
    let house = House::code_used();
    let (waiting, _) = house.look(&Books::offering(true), Waiting::default()).await;
    let claimed = Books::offering(true).claimed();

    let (waiting, _) = house.look(&claimed, chosen(waiting, Some(1_400))).await;
    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));
    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
    let (waiting, _) = house.look(&claimed, waiting).await;
    let _ = house.happened();
    let (waiting, _) = house.look(&claimed, waiting).await;
    assert!(house.happened().is_empty());

    let _ = house.look_later(FIVE_MINUTES, &claimed, waiting).await;
    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));
    assert_eq!(house.field(ALLOWED), Some(json!(5)));
}

/// The number the account had is back before the next invitation reads it.
#[tokio::test]
async fn another_invitation_right_after_finds_the_number_the_account_had() {
    let (house, mut again, waiting) = seven().await;
    let both = vec![invitation("secret", false), invitation("another", false)];
    again.table = Table::of(again.table.least, both);

    let (waiting, _) = house.look_later(10, &again, waiting).await;

    let kept: Vec<Option<i64>> = waiting.kept.iter().map(|wait| wait.allowed).collect();
    assert_eq!(kept, [Some(7)]);
    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
}

/// What Emby holds for the account `after` seconds, `locked` at first and somebody last in at
/// `last_in`.
async fn on_emby(after: u64, last_in: Option<u64>, locked: &Value, off: bool) -> Option<Value> {
    let mut house = House::invited();
    house.last_in = last_in;
    house.set(LOCKED_AT, locked.clone());
    house.set(DISABLED, json!(off));
    let claimed = Books::offering(false).claimed();
    let at = (NOW + after, Dialect::Emby);
    let waiting = chosen(Waiting::default(), Some(NOW));
    let (_, ended) = house.look_when(at, &claimed, waiting).await;
    assert_eq!(ended, Ok(()));
    house.field(LOCKED_AT)
}

/// Emby has no number to raise, so a lock is lifted until its person is in. One set within five
/// minutes is, though the look that meets it comes after them, and nothing is written where there is none or the account is off.
#[tokio::test]
async fn on_emby_a_lock_is_lifted_until_whoever_chose_a_password_is_in() {
    let locked = json!(1_798_691_600_256_i64);
    let open = Some(json!(0));
    let there = Some(NOW);
    assert_eq!(on_emby(0, there, &locked, false).await, open);
    assert_eq!(
        on_emby(FIVE_MINUTES + 19, there, &locked, false).await,
        open
    );

    let still = Some(locked.clone());
    assert_eq!(
        on_emby(FIVE_MINUTES + 20, there, &locked, false).await,
        still
    );
    assert_eq!(on_emby(10, Some(NOW + 3), &locked, false).await, still);
    assert_eq!(on_emby(0, there, &locked, true).await, still);
    let for_good = json!(4_000_000_000_000_i64);
    let shut = on_emby(0, there, &for_good, false).await;
    assert_eq!(shut, Some(for_good));
}

#[tokio::test]
async fn a_lock_that_cannot_be_lifted_yet_is_tried_at_the_next_look() {
    let claimed = Books::offering(false).claimed();
    let house = House::invited();
    house.set(LOCKED_AT, json!(1_798_691_600_256_i64));
    let at = (NOW, Dialect::Emby);
    let mut waiting = chosen(Waiting::default(), None);
    for (reading, writing, came) in [
        (Err(Not::Answered), Ok(()), Err(Short::Silent)),
        (Ok(()), Err(Not::Answered), Err(Short::Silent)),
        (Ok(()), Err(Not::Given), Ok(())),
        (Ok(()), Ok(()), Ok(())),
    ] {
        assert_ne!(house.field(LOCKED_AT), Some(json!(0)));
        put(&house.reading, reading);
        put(&house.writing, writing);
        let (after, ended) = house.look_when(at, &claimed, waiting).await;
        assert_eq!(ended, came);
        waiting = after;
    }
    assert_eq!(house.field(LOCKED_AT), Some(json!(0)));
}

/// An account that is gone, or that cannot be read as the one it was, is waited for no more, and
/// what cannot be recorded ends the look.
#[tokio::test]
async fn nobody_is_waited_for_on_an_account_that_is_gone() {
    let (house, claimed, waiting) = seven().await;
    put(&house.policy, None);
    let (after, _) = house.look(&claimed, waiting.clone()).await;
    assert!(after.settling.is_empty());

    put(&house.noting, 0);
    let (after, ended) = house.look(&claimed, waiting.clone()).await;
    assert_eq!((after, ended), (waiting, Err(Short::Unkept)));
}

/// The password was chosen while the clock ran a month ahead. From the look that finds it set back,
/// its person is waited for as long as anybody.
#[tokio::test]
async fn a_clock_that_was_set_back_leaves_no_account_without_a_number() {
    const AHEAD: u64 = 30 * 24 * 60 * 60;
    let (house, claimed, mut waiting) = seven().await;
    for one in &mut waiting.settling {
        one.at = NOW + AHEAD;
    }

    let (waiting, _) = house.look(&claimed, waiting).await;
    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
    let _ = house.look_later(FIVE_MINUTES, &claimed, waiting).await;

    assert_eq!(house.field(ALLOWED), Some(json!(7)));
}
