//! What is done about a session opened with the password from before.

use std::time::Duration;

use super::{finished, put, Chosen, Claims, House, Switch, CHOSEN};

/// A server a session from before outlives a new password at, where each of `switches` in turn is
/// what switching the account comes to.
fn leaving(switches: &[Switch]) -> House {
    let house = House {
        leaves: true,
        ..House::invited()
    };
    put(&house.open, 2);
    put(&house.switches, switches.iter().rev().copied().collect());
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

/// How many sessions from before are open at `house`, and whether the account is off.
fn left(house: &House) -> (Option<usize>, Option<bool>) {
    (
        house.open.lock().map(|open| *open).ok(),
        house.off.lock().map(|off| *off).ok(),
    )
}

const NOTED: &str = "noted 8c7a ana";
const OFF: &str = "switched 8c7a off";
const ON: &str = "switched 8c7a on";
const OVER: &str = "noted 8c7a on";
const WHOLE: &str = "recorded finished";

#[tokio::test(start_paused = true)]
async fn a_server_that_ends_every_session_is_asked_nothing() {
    assert_eq!(after(&House::invited()).await, (Chosen::Claimed, vec![]));
}

/// The account goes off and on again once, each written down first and read back, and every session
/// from before is over with it.
#[tokio::test(start_paused = true)]
async fn an_account_goes_off_and_on_once_to_end_every_session_from_before() {
    let house = leaving(&[]);

    let (came, happened) = after(&house).await;

    assert_eq!(came, Chosen::Claimed);
    assert_eq!(happened, [NOTED, OFF, ON, OVER, WHOLE]);
    assert_eq!(left(&house), (Some(0), Some(false)));
}

/// A sign-in with the password from before that is under way as the new one is set may take a while
/// on a slow machine. At least a second lies between the two.
#[tokio::test(start_paused = true)]
async fn a_second_and_more_lies_between_the_new_password_and_switching_off() {
    let house = leaving(&[]);
    let began = tokio::time::Instant::now();

    let (came, _) = after(&house).await;

    assert_eq!(came, Chosen::Claimed);
    assert!(began.elapsed() >= Duration::from_secs(1));
}

/// Nobody would know afterwards why the account is off, so it is left on.
#[tokio::test(start_paused = true)]
async fn an_account_that_could_not_be_written_down_is_not_switched_off() {
    let house = leaving(&[]);
    put(&house.records, 1);

    let (came, _) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!(came, Chosen::ClaimedNotAlone);
    assert!(!house.happened().contains(&OFF.to_owned()));
    assert_eq!(left(&house), (Some(2), Some(false)));
}

/// An account the server would not switch off is on still, so it is off the record, and whoever
/// chose is told that somebody may still be in.
#[tokio::test(start_paused = true)]
async fn an_account_that_was_not_switched_off_is_said_not_to_be_theirs_alone() {
    let house = leaving(&[Switch::Refused]);

    let (came, happened) = after(&house).await;

    assert_eq!(came, Chosen::ClaimedNotAlone);
    assert_eq!(happened, [NOTED, OFF, OVER]);
    assert_eq!(left(&house), (Some(2), Some(false)));
}

/// What got no answer may still come. The account stays on the record, so the next look finds out.
#[tokio::test(start_paused = true)]
async fn a_switch_that_got_no_answer_stays_on_the_record() {
    let house = leaving(&[Switch::Lost]);

    let (came, happened) = after(&house).await;

    assert_eq!(came, Chosen::ClaimedNotAlone);
    assert_eq!(happened, [NOTED, OFF]);
}

/// The operator is to hear that somebody may still be in for as long as that is not known to be
/// over, so it is on record from the start and goes once every session ended.
#[tokio::test(start_paused = true)]
async fn that_somebody_may_still_be_in_is_on_record_until_every_session_ended() {
    let told = |claims: &Claims| claims.made.last().map(|one| (one.finished, one.not_alone));
    for (switches, came, not_alone) in [
        (&[][..], Chosen::Claimed, false),
        (&[Switch::Refused][..], Chosen::ClaimedNotAlone, true),
        (&[Switch::Lost][..], Chosen::ClaimedNotAlone, true),
    ] {
        let house = leaving(switches);

        let (said, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

        assert_eq!((said, told(&claims)), (came, Some((true, not_alone))));
    }

    let (_, claims) = House::invited()
        .choose_one(&CHOSEN, Claims::default())
        .await;
    assert_eq!(told(&claims), Some((true, false)));
}

/// The answer is lost and the account is off: it was this service that did it, a moment before.
#[tokio::test(start_paused = true)]
async fn an_account_that_reads_as_off_is_switched_on_until_it_reads_as_on() {
    for (switches, ons) in [
        (&[Switch::Unanswered][..], 1),
        (&[Switch::Unanswered, Switch::Unanswered][..], 1),
        (&[Switch::Unanswered, Switch::Refused, Switch::Lost][..], 3),
    ] {
        let house = leaving(switches);

        let (came, happened) = after(&house).await;

        assert_eq!(came, Chosen::Claimed, "{happened:?}");
        assert_eq!(happened.iter().filter(|one| *one == ON).count(), ons);
        assert!(happened.ends_with(&[OVER.to_owned(), WHOLE.to_owned()]));
        assert_eq!(left(&house), (Some(0), Some(false)));
    }
}

/// The server falls silent in between, or never takes it: the account stays off and on the record,
/// and nobody is told that they can sign in. The claim stands: the password is theirs.
#[tokio::test(start_paused = true)]
async fn an_account_that_is_not_seen_on_again_is_said_to_be_off() {
    let mut refusing = [Switch::Refused; 20];
    refusing[0] = Switch::Unanswered;
    let never = leaving(&refusing);
    let silent = leaving(&[]);
    put(&silent.answers_for, Some(2));
    for house in [never, silent] {
        let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

        assert_eq!(came, Chosen::ClaimedOff);
        assert_eq!(finished(&claims), Some(true));
        assert!(!house.happened().contains(&OVER.to_owned()));
        assert_eq!(left(&house), (Some(0), Some(true)));
    }
}

/// Somebody switched it off before this service could, so it is not switched on.
#[tokio::test(start_paused = true)]
async fn an_account_somebody_else_switched_off_is_left_as_it_is() {
    let house = leaving(&[]);
    let came = house.choose_one(&CHOSEN, Claims::default());
    let switching = async {
        tokio::time::sleep(Duration::from_millis(700)).await;
        put(&house.off, true);
    };

    let ((came, _), ()) = tokio::join!(came, switching);

    assert_eq!(came, Chosen::ClaimedNotAlone);
    assert!(!house.happened().contains(&ON.to_owned()));
    assert_eq!(left(&house).1, Some(true));
}

/// Somebody's wrong passwords keep it from being certain, so a session let through as the password
/// changed is still open. The same password tried again proves itself and ends it.
#[tokio::test(start_paused = true)]
async fn a_session_a_try_nobody_was_certain_of_left_open_is_ended_by_the_next() {
    let mut house = leaving(&[]);
    house.besieged = true;
    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;
    assert_eq!(came, Chosen::Unsure { said_yes: true });
    assert_eq!(left(&house), (Some(2), Some(false)));

    house.besieged = false;
    let (came, claims) = house.choose_one(&CHOSEN, claims).await;

    assert_eq!(came, Chosen::Claimed);
    assert_eq!(finished(&claims), Some(true));
    assert_eq!(left(&house), (Some(0), Some(false)));
}
