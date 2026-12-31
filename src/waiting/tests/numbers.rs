//! How many wrong passwords an account that was there before its invitation allows afterwards.

use serde_json::json;

use super::{invitation, put, Books, House};
use crate::formats::decline::{Outcome, Table, LEAST};
use crate::formats::waiting::{Owed, Waiting};
use crate::formats::TokenHash;
use crate::locking::{Not, Short, NOBODY};
use crate::policy::{ALLOWED, ANY_NUMBER, PROVIDER};

/// What is on record where an account that was there before was offered again.
fn offering_again(secret: &str, code: bool) -> Books {
    let mut again = invitation(secret, code);
    again.keep = true;
    Books {
        table: Table::of(LEAST, vec![again]),
        ..Books::default()
    }
}

#[tokio::test]
async fn an_account_that_was_there_gets_the_number_it_had_and_no_other() {
    for number in [ANY_NUMBER, 7] {
        for ended in [
            Books::claimed as fn(Books) -> Books,
            Books::declined,
            |books| books.lapsed(Outcome::SwitchedOff),
        ] {
            let house = House::invited();
            house.set(ALLOWED, json!(number));
            let (waiting, _) = house
                .look(&offering_again("secret", false), Waiting::default())
                .await;
            assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));

            let (waiting, _) = house
                .look(&ended(offering_again("secret", false)), waiting)
                .await;

            assert_eq!(house.field(ALLOWED), Some(json!(number)));
            assert!(waiting.kept.is_empty());
        }
    }
}

/// The service let the account allow any number for an invitation whose code was used and that
/// nobody finished. The next one gives back what the account had before the first, whether a look
/// came between the two or not.
#[tokio::test]
async fn the_number_from_before_an_unfinished_invitation_is_the_one_given_back() {
    for between in [false, true] {
        let house = House::code_used();
        house.set(ALLOWED, json!(7));
        let (mut waiting, _) = house
            .look(&offering_again("first", true), Waiting::default())
            .await;
        assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)));
        if between {
            (waiting, _) = house.look(&Books::default(), waiting).await;
            assert!(waiting.kept.is_empty());
            assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
            house.set(PROVIDER, json!(super::OWN));
        }

        let (waiting, _) = house.look(&offering_again("secret", false), waiting).await;
        assert!(waiting.owed.is_empty());
        let (_, ended) = house
            .look(&offering_again("secret", false).claimed(), waiting)
            .await;

        assert_eq!(ended, Ok(()));
        assert_eq!(house.field(ALLOWED), Some(json!(7)), "{between}");
    }
}

/// Where the record of what it had is lost, nothing is written in its place.
#[tokio::test]
async fn a_number_nothing_tells_is_not_made_up() {
    let house = House::invited();
    let books = offering_again("secret", false);
    let _ = house.look(&books, Waiting::default()).await;

    let (waiting, _) = house.look(&books, Waiting::default()).await;
    let kept = waiting.of(&TokenHash::of("secret"));
    assert_eq!(kept.map(|wait| wait.allowed), Some(None));
    let _ = house.look(&books.claimed(), waiting).await;

    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
}

/// The number stays owed until the media server took it back.
#[tokio::test]
async fn a_number_the_server_refuses_is_put_back_at_a_later_look() {
    let house = House::invited();
    house.set(ALLOWED, json!(7));
    let books = offering_again("secret", false);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    let claimed = books.claimed();

    put(&house.writing, Err(Not::Given));
    let (waiting, _) = house.look(&claimed, waiting).await;
    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
    put(&house.writing, Ok(()));
    let (_, ended) = house.look_later(10, &claimed, waiting).await;

    assert_eq!(ended, Ok(()));
    assert_eq!(house.field(ALLOWED), Some(json!(7)));
}

/// Once in thirty days it is asked whether the account is there still.
#[tokio::test]
async fn the_number_of_an_account_that_is_gone_is_forgotten() {
    const LATER: u64 = 30 * 24 * 60 * 60;
    let mut owing = Waiting::default();
    owing.owed.push(Owed {
        account: "known".to_owned(),
        allowed: 7,
        seen: super::NOW,
    });
    let house = House::invited();
    let nobody = Books::default();
    let known = |waiting: &Waiting| waiting.owed.first().map(|owed| owed.seen);

    let (early, _) = house.look_later(LATER - 1, &nobody, owing.clone()).await;
    assert_eq!(early, owing);
    let (there, _) = house.look_later(LATER, &nobody, owing.clone()).await;
    assert_eq!(known(&there), Some(super::NOW + LATER));

    for (not, short) in [(Not::Given, None), (Not::Answered, Some(Short::Silent))] {
        put(&house.reading, Err(not));
        let (kept, ended) = house.look_later(LATER, &nobody, owing.clone()).await;
        assert_eq!((kept, ended.err()), (owing.clone(), short));
    }

    put(&house.reading, Ok(()));
    put(&house.policy, None);
    let (gone, _) = house.look_later(LATER, &nobody, owing).await;
    assert!(gone.owed.is_empty());
}
