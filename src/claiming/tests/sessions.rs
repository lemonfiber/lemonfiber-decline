//! What is done about a session opened with the password from before.

use std::time::Duration;

use super::{put, Change, Chosen, Claims, House, Not, CHOSEN};

/// A server that lists each of `open` sessions in turn, and none after them.
fn listing(open: &[Result<usize, Not>]) -> House {
    let house = House::invited();
    put(&house.open, Some(open.iter().rev().copied().collect()));
    house
}

/// What came of choosing, and what happened once the claim was recorded whole.
async fn after(house: &House) -> (Chosen, Vec<String>) {
    let (came, _) = house.choose_one(&CHOSEN, Claims::default()).await;
    assert_eq!(house.password(), *CHOSEN);
    let happened = house.happened();
    let whole = happened.iter().position(|one| one == "recorded finished");
    let after = happened
        .into_iter()
        .skip(whole.map_or(0, |at| at + 1))
        .collect();
    (came, after)
}

const LOOKED: &str = "looked at 8c7a";
const AGAIN: [&str; 4] = ["let in 8c7a", "signed in", "changed", "signed out"];
const NOTHING: [&str; 2] = [LOOKED, LOOKED];

/// Every step of `steps`, one after the other.
fn whole(steps: &[&[&str]]) -> Vec<String> {
    steps.concat().into_iter().map(str::to_owned).collect()
}

fn times(happened: &[String], what: &str) -> usize {
    happened.iter().filter(|one| *one == what).count()
}

#[tokio::test(start_paused = true)]
async fn a_server_that_ends_every_session_is_asked_nothing() {
    assert_eq!(after(&House::invited()).await, (Chosen::Claimed, vec![]));
}

/// The list names one person for each device, so nothing on it is no proof: the password is set
/// once more all the same.
#[tokio::test(start_paused = true)]
async fn a_session_no_look_finds_is_ended_by_the_second_password() {
    let house = listing(&[]);
    put(&house.hidden, 2);

    let (came, happened) = after(&house).await;

    assert_eq!(came, Chosen::Claimed);
    assert_eq!(happened, whole(&[&NOTHING, &AGAIN, &NOTHING]));
    assert_eq!(house.hidden.lock().map(|left| *left).ok(), Some(0));
}

/// A session at either look has the password set again, and the last one always comes after two
/// looks that found nothing.
#[tokio::test(start_paused = true)]
async fn the_password_is_set_again_until_nothing_is_listed_before_and_after_it() {
    let once: &[&str] = &[LOOKED];
    for (open, steps) in [
        (&[Ok(1)][..], &[once, &AGAIN][..]),
        (&[Ok(0), Ok(2)], &[&NOTHING, &AGAIN]),
        (
            &[Ok(0), Ok(0), Ok(0), Ok(1)],
            &[&NOTHING, &AGAIN, &NOTHING, &AGAIN],
        ),
    ] {
        let (came, happened) = after(&listing(open)).await;

        assert_eq!(came, Chosen::Claimed);
        let last: [&[&str]; 3] = [&NOTHING, &AGAIN, &NOTHING];
        assert_eq!(happened, whole(&[steps, &last].concat()));
    }
}

/// The password is theirs all the same, and they are told that somebody may still be in.
#[tokio::test(start_paused = true)]
async fn a_session_that_will_not_end_is_given_up_on_after_ten_passwords() {
    let (came, happened) = after(&listing(&[Ok(1); 40])).await;
    assert_eq!(came, Chosen::ClaimedNotAlone);
    assert_eq!(times(&happened, "changed"), 9);

    let (came, happened) = after(&listing(&[Err(Not::Answered)])).await;
    assert_eq!(
        (came, happened),
        (Chosen::ClaimedNotAlone, whole(&[&[LOOKED]]))
    );

    let mut refusing = listing(&[]);
    refusing.change = Change::MadeOnce;
    let (came, happened) = after(&refusing).await;
    assert_eq!(came, Chosen::ClaimedNotAlone);
    assert_eq!(times(&happened, "changed"), 9);
}

/// Whoever locks the account meanwhile keeps the password from being set again, and that counts
/// as none.
#[tokio::test(start_paused = true)]
async fn an_account_nobody_gets_in_to_is_not_said_to_be_theirs_alone() {
    let mut house = listing(&[]);
    house.change = Change::MadeThenShut;

    let (came, happened) = after(&house).await;

    assert_eq!(came, Chosen::ClaimedNotAlone);
    assert_eq!(times(&happened, "let in 8c7a"), 9);
    assert_eq!(times(&happened, "changed"), 0);
}

/// Whoever chose waits for what is said, so no other password is begun once that has taken long.
#[tokio::test(start_paused = true)]
async fn a_slow_server_that_lists_somebody_is_given_up_on_sooner() {
    let mut house = listing(&[Ok(1); 40]);
    house.slow = Duration::from_secs(10);

    let (came, happened) = after(&house).await;

    assert_eq!(came, Chosen::ClaimedNotAlone);
    assert_eq!(times(&happened, "changed"), 5);
}

/// Somebody's wrong passwords keep it from being certain, so a session let through as the password
/// changed is still open. The same password tried again proves itself and ends it.
#[tokio::test(start_paused = true)]
async fn a_session_a_try_nobody_was_certain_of_left_open_is_ended_by_the_next() {
    let mut house = listing(&[]);
    put(&house.hidden, 2);
    house.besieged = true;
    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;
    assert_eq!(came, Chosen::Unsure { said_yes: true });
    assert_eq!(house.hidden.lock().map(|left| *left).ok(), Some(1));

    house.besieged = false;
    let (came, claims) = house.choose_one(&CHOSEN, claims).await;

    assert_eq!(came, Chosen::Claimed);
    assert_eq!(super::finished(&claims), Some(true));
    assert_eq!(house.hidden.lock().map(|left| *left).ok(), Some(0));
}

/// The claim holds the lock on what is recorded, so nobody else would end a code of somebody
/// else's that is used meanwhile.
#[tokio::test(start_paused = true)]
async fn the_others_are_looked_after_before_every_look_and_every_password() {
    let house = listing(&[Ok(1); 40]);

    let (came, happened) = after(&house).await;

    assert_eq!(came, Chosen::ClaimedNotAlone);
    let passwords = times(&happened, "changed");
    let proofs = 2;
    assert_eq!(
        house.others.lock().map(|times| *times).ok(),
        Some(proofs + passwords)
    );
}
