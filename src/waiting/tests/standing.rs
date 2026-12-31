//! What is done where the media server says yes to a write and puts back what was there before.

use serde_json::json;

use super::{invitation, put, Books, House, NOW, OWN};
use crate::formats::decline::{Left, Outcome, Table, LEAST};
use crate::formats::lock::{Lock, SetAside, Standing};
use crate::formats::waiting::{Settling, Waiting};
use crate::formats::TokenHash;
use crate::locking::{Not, Short, NOBODY};
use crate::policy::{ALLOWED, ANY_NUMBER, PROVIDER};

/// Without a later look that reads it back, the account would allow any number for good.
#[tokio::test]
async fn a_number_that_did_not_come_back_is_put_back_again() {
    let house = House::invited();
    let books = Books::offering(false);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    let claimed = books.claimed();

    put(&house.undoes, 2);
    let (waiting, _) = house.look(&claimed, waiting).await;
    let (waiting, _) = house.look(&claimed, waiting).await;
    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
    assert!(!waiting.unseen.is_empty());

    let (waiting, _) = house.look(&claimed, waiting).await;
    assert_eq!(house.field(ALLOWED), Some(json!(5)));
    let (waiting, _) = house.look(&claimed, waiting).await;
    assert!(waiting.unseen.is_empty());
}

#[tokio::test]
async fn wrong_passwords_that_lock_again_lock_nothing_after_the_next_look() {
    let house = House::invited();
    let books = Books::offering(false);
    put(&house.undoes, 1);

    let (waiting, _) = house.look(&books, Waiting::default()).await;
    assert_eq!(house.field(ALLOWED), Some(json!(5)));
    let _ = house.look(&books, waiting).await;

    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
}

#[tokio::test]
async fn an_account_whose_code_ended_opens_to_its_person_though_the_server_shut_it_again() {
    let house = House::code_used();
    let books = Books::offering(true);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    let waiting = waiting.chosen(Settling {
        token: TokenHash::of("secret"),
        account: "known".to_owned(),
        last_in: Some(1_400),
        at: NOW,
    });
    let claimed = books.claimed();

    put(&house.undoes, 1);
    let (waiting, _) = house.look(&claimed, waiting).await;
    assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)));
    let _ = house.look(&claimed, waiting).await;

    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));
}

/// What somebody else wrote there since stays.
#[tokio::test]
async fn a_number_somebody_else_set_since_is_not_written_over() {
    let house = House::invited();
    let books = Books::offering(false);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    let claimed = books.claimed();
    let (waiting, _) = house.look(&claimed, waiting).await;
    house.set(ALLOWED, json!(3));

    let (waiting, _) = house.look(&claimed, waiting).await;

    assert_eq!(house.field(ALLOWED), Some(json!(3)));
    assert!(waiting.unseen.is_empty());
}

/// A hold set the account aside since, and it puts back what it found.
#[tokio::test]
async fn an_account_held_since_is_left_to_the_hold() {
    let house = House::invited();
    let books = Books::offering(false);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    let mut claimed = books.claimed();
    let (waiting, _) = house.look(&claimed, waiting).await;
    house.set(ALLOWED, json!(ANY_NUMBER));
    house.set(PROVIDER, json!(NOBODY));
    let lock = Lock {
        account: "known".to_owned(),
        name: None,
        administrator: false,
        at: NOW,
        until: NOW + 900,
        standing: Standing::Held(SetAside {
            provider: OWN.to_owned(),
            allowed: 5,
        }),
        refused_since: None,
    };
    claimed.locks = claimed.locks.looked_at((1, NOW), Some(lock));

    let (waiting, _) = house.look(&claimed, waiting).await;

    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
    assert!(waiting.unseen.is_empty());
}

#[tokio::test]
async fn what_cannot_be_read_back_stays_to_be_seen() {
    for (not, short) in [(Not::Given, None), (Not::Answered, Some(Short::Silent))] {
        let house = House::invited();
        let books = Books::offering(false);
        let (waiting, _) = house.look(&books, Waiting::default()).await;
        put(&house.reading, Err(not));

        let (waiting, ended) = house.look(&books, waiting).await;

        assert_eq!((ended.err(), waiting.unseen.len()), (short, 1));
    }
}

/// A number somebody set while the first write did not take is the one that comes back.
#[tokio::test]
async fn a_number_set_before_the_account_was_opened_is_the_one_that_comes_back() {
    let house = House::invited();
    let books = Books::offering(false);
    put(&house.writing, Err(Not::Given));
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    house.set(ALLOWED, json!(3));
    put(&house.writing, Ok(()));

    let (waiting, _) = house.look(&books, waiting).await;
    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
    let _ = house.look(&books.claimed(), waiting).await;

    assert_eq!(house.field(ALLOWED), Some(json!(3)));
}

/// The look that follows ends the code: what was written to let its person in is no reason to
/// open the account again.
#[tokio::test]
async fn a_code_that_ends_right_after_the_account_was_opened_stays_ended() {
    let mut house = House::code_used();
    let (waiting, _) = house.look(&Books::offering(true), Waiting::default()).await;
    let again = Books {
        table: Table::of(LEAST, vec![invitation("another", true)]),
        ..Books::default()
    };
    let (waiting, _) = house.look(&again, waiting).await;
    house.last_in = Some(1_450);

    let (waiting, _) = house.look(&again, waiting).await;
    let _ = house.look(&again, waiting).await;

    assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)));
}

/// The server refuses the write that gives a person their account back, so it is made at the next
/// look.
#[tokio::test]
async fn an_account_the_server_would_not_open_again_is_opened_at_a_later_look() {
    let house = House::code_used();
    let books = Books::offering(true);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    let waiting = waiting.chosen(Settling {
        token: TokenHash::of("secret"),
        account: "known".to_owned(),
        last_in: Some(1_400),
        at: NOW,
    });
    let claimed = books.claimed();

    let mut waiting = waiting;
    for (not, ends) in [(Not::Given, Ok(())), (Not::Answered, Err(Short::Silent))] {
        put(&house.writing, Err(not));
        let ended;
        (waiting, ended) = house.look(&claimed, waiting).await;
        assert_eq!(ended, ends);
        assert!(waiting.ended("known").is_some());
    }
    put(&house.writing, Ok(()));
    let _ = house.look(&claimed, waiting).await;

    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));
}

/// The account is gone by the time it could be told whether its password took, so nobody is
/// waited for.
#[tokio::test]
async fn nobody_is_waited_for_in_an_account_that_is_gone() {
    let house = House::invited();
    let books = Books::offering(false);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    put(&house.policy, None);

    let (waiting, ended) = house.look(&books.begun(), waiting).await;

    assert_eq!(ended, Ok(()));
    assert!(waiting.settling.is_empty());
}

/// Whoever runs the server opened the account in the server itself meanwhile, so there is nothing
/// left to write.
#[tokio::test]
async fn an_account_somebody_opened_again_meanwhile_is_its_persons_without_a_write() {
    let house = House::code_used();
    let books = Books::offering(true);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    let (waiting, _) = house.look(&books, waiting).await;
    assert!(waiting.unseen.is_empty() && waiting.ended("known").is_some());
    let waiting = waiting.chosen(Settling {
        token: TokenHash::of("secret"),
        account: "known".to_owned(),
        last_in: Some(1_400),
        at: NOW,
    });
    house.set(PROVIDER, json!(OWN));
    let _ = house.happened();

    let (waiting, ended) = house.look(&books.claimed(), waiting).await;

    assert_eq!(
        (ended, house.happened()),
        (Ok(()), vec!["note 1".to_owned()])
    );
    assert!(waiting.ended("known").is_none());
    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));
}

/// The device put the account back as it was in the very look that ended the code, and the window
/// closed right after.
#[tokio::test]
async fn a_code_whose_end_did_not_stand_as_the_window_closed_is_ended_again() {
    let house = House::code_used();
    put(&house.undoes, 2);
    let books = Books::offering(true);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));
    let closed = books.lapsed(Outcome::Left(Left::Claimed));

    let (waiting, _) = house.look(&closed, waiting).await;
    assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)));
    assert!(!waiting.kept.is_empty());
    let (waiting, _) = house.look(&closed, waiting).await;

    assert!(waiting.kept.is_empty() && waiting.explains("known"));
    assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)));
}

/// A password is being chosen for the account right now, so nothing of it is written or noted.
#[tokio::test]
async fn an_account_a_password_is_being_chosen_for_is_left_alone() {
    let house = House::code_used();
    let (waiting, _) = house.look(&Books::offering(true), Waiting::default()).await;
    let _ = house.happened();
    let sparing = Books {
        spared: Some("KNOWN"),
        ..Books::offering(true).claimed()
    };

    let (left, ended) = house.look(&sparing, waiting.clone()).await;

    assert_eq!((left, ended), (waiting, Ok(())));
    assert!(house.happened().is_empty());
    let offered = Books {
        spared: Some("KNOWN"),
        ..Books::offering(true)
    };
    let fresh = house.look(&offered, Waiting::default()).await;
    assert_eq!(fresh, (Waiting::default(), Ok(())));
}
