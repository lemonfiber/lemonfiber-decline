//! The moments after a password was chosen, while others may go on trying the one before it.

use serde_json::json;

use super::{invitation, put, Books, House, NOW, OWN};
use crate::formats::decline::Table;
use crate::formats::server::Dialect;
use crate::formats::waiting::Waiting;
use crate::locking::{Not, Short};
use crate::policy::{ALLOWED, ANY_NUMBER, DISABLED, PROVIDER};

const LOCKED_AT: &str = "LockedOutDate";
const SETTLING: u64 = 15 * 60;

#[tokio::test]
async fn wrong_passwords_lock_nothing_yet_right_after_a_password_was_chosen() {
    let house = House::invited();
    house.set(ALLOWED, json!(7));
    let (waiting, _) = house
        .look(&Books::offering(false), Waiting::default())
        .await;
    let _ = house.happened();
    let chosen = Books::offering(false).claimed_at(NOW);

    let (waiting, _) = house.look(&chosen, waiting).await;
    let (waiting, _) = house.look_later(SETTLING - 1, &chosen, waiting).await;
    assert!(house.happened().is_empty());
    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));

    let (waiting, _) = house.look_later(SETTLING, &chosen, waiting).await;
    assert_eq!(house.field(ALLOWED), Some(json!(7)));
    assert!(waiting.kept.is_empty());
}

/// What ended with a one-time code opens at once, and only the number of wrong passwords waits.
#[tokio::test]
async fn a_chosen_password_opens_an_account_whose_code_ended_at_once() {
    let house = House::code_used();
    let (waiting, _) = house.look(&Books::offering(true), Waiting::default()).await;
    let chosen = Books::offering(true).claimed_at(NOW);

    let (waiting, _) = house.look(&chosen, waiting).await;
    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));
    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
    let _ = house.happened();
    let (waiting, _) = house.look(&chosen, waiting).await;
    assert!(house.happened().is_empty());

    let _ = house.look_later(SETTLING, &chosen, waiting).await;
    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));
    assert_eq!(house.field(ALLOWED), Some(json!(5)));
}

/// The number the account had is back before the next invitation reads it.
#[tokio::test]
async fn another_invitation_right_after_finds_the_number_the_account_had() {
    let house = House::invited();
    house.set(ALLOWED, json!(7));
    let (waiting, _) = house
        .look(&Books::offering(false), Waiting::default())
        .await;
    let mut again = Books::offering(false).claimed_at(NOW);
    again.table = Table::of(
        again.table.least,
        vec![invitation("secret", false), invitation("another", false)],
    );

    let (waiting, _) = house.look_later(10, &again, waiting).await;

    let kept: Vec<Option<i64>> = waiting.kept.iter().map(|wait| wait.allowed).collect();
    assert_eq!(kept, [Some(7)]);
    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
}

/// Emby has no number to raise, so a lock is lifted as long as it lasts, and nothing is written
/// where there is none, the account is off or the time is over.
#[tokio::test]
async fn on_emby_a_lock_is_lifted_right_after_a_password_was_chosen() {
    let locked = json!(1_798_691_600_256_i64);
    let chosen = Books::offering(false).claimed_at(NOW);
    for (after, off, there, left) in [
        (0, false, locked.clone(), json!(0)),
        (SETTLING - 1, false, locked.clone(), json!(0)),
        (SETTLING, false, locked.clone(), locked.clone()),
        (0, true, locked.clone(), locked),
        (
            0,
            false,
            json!(4_000_000_000_000_i64),
            json!(4_000_000_000_000_i64),
        ),
        (0, false, json!(0), json!(0)),
    ] {
        let house = House::invited();
        house.set(LOCKED_AT, there.clone());
        house.set(DISABLED, json!(off));

        let at = (NOW + after, Dialect::Emby);
        let (_, ended) = house.look_when(at, &chosen, Waiting::default()).await;

        assert_eq!(ended, Ok(()));
        assert_eq!(house.field(LOCKED_AT), Some(left.clone()), "{after} {off}");
        assert_eq!(house.happened().is_empty(), there == left);
    }
}

#[tokio::test]
async fn a_lock_that_cannot_be_lifted_yet_is_tried_at_the_next_look() {
    let chosen = Books::offering(false).claimed_at(NOW);
    let house = House::invited();
    house.set(LOCKED_AT, json!(1_798_691_600_256_i64));
    let at = (NOW, Dialect::Emby);
    for (reading, writing, came) in [
        (Err(Not::Answered), Ok(()), Err(Short::Silent)),
        (Ok(()), Err(Not::Answered), Err(Short::Silent)),
        (Ok(()), Err(Not::Given), Ok(())),
    ] {
        put(&house.reading, reading);
        put(&house.writing, writing);
        let (_, ended) = house.look_when(at, &chosen, Waiting::default()).await;
        assert_eq!(ended, came);
        assert_ne!(house.field(LOCKED_AT), Some(json!(0)));
    }

    put(&house.writing, Ok(()));
    let _ = house.look_when(at, &chosen, Waiting::default()).await;
    assert_eq!(house.field(LOCKED_AT), Some(json!(0)));
}
