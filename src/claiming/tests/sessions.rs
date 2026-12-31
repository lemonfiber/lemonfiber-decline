//! What is done about a session opened with the password from before.

use super::{put, Chosen, Claims, House, Not, CHOSEN};

/// A server that finds each of `open` sessions in turn, and none after them.
fn finding(open: &[Result<usize, Not>]) -> House {
    let house = House::invited();
    put(&house.open, Some(open.iter().rev().copied().collect()));
    house
}

/// What happened once the claim was recorded whole.
async fn after(house: &House) -> Vec<String> {
    let (came, _) = house.choose_one(&CHOSEN, Claims::default()).await;
    assert_eq!(came, Chosen::Claimed);
    assert_eq!(house.password(), *CHOSEN);
    let happened = house.happened();
    let whole = happened.iter().position(|one| one == "recorded finished");
    happened
        .into_iter()
        .skip(whole.map_or(0, |at| at + 1))
        .collect()
}

const LOOKED: &str = "looked at 8c7a";
const AGAIN: [&str; 4] = ["let in 8c7a", "signed in", "changed", "signed out"];

#[tokio::test(start_paused = true)]
async fn a_server_that_ends_every_session_is_asked_nothing() {
    assert!(after(&House::invited()).await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn two_looks_in_a_row_have_to_find_no_session() {
    assert_eq!(after(&finding(&[])).await, [LOOKED, LOOKED]);
}

/// The same password is set once more for each look that finds one, also after a clean one.
#[tokio::test(start_paused = true)]
async fn a_session_that_goes_on_is_ended_by_the_same_password_set_once_more() {
    let happened = after(&finding(&[Ok(1), Ok(0), Ok(2)])).await;

    let again: Vec<&str> = [LOOKED].into_iter().chain(AGAIN).collect();
    let whole = [again.clone(), vec![LOOKED], again, vec![LOOKED, LOOKED]].concat();
    assert_eq!(happened, whole);
}

/// The password is theirs all the same.
#[tokio::test(start_paused = true)]
async fn a_session_that_will_not_end_or_cannot_be_looked_for_is_given_up_on() {
    let stubborn = after(&finding(&[Ok(1); 20])).await;
    assert_eq!(stubborn.iter().filter(|one| *one == LOOKED).count(), 10);

    assert_eq!(after(&finding(&[Err(Not::Answered)])).await, [LOOKED]);
}
