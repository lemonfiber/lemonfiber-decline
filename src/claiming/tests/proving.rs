//! What is done where the media server says that a password was set and the old one is back.

use std::sync::Mutex;
use std::time::Duration;

use tokio::time::Instant;

use super::{finished, put, Change, Chosen, Claims, House, TokenHash, CHOSEN, INTERIM};

fn changes(house: &House) -> usize {
    let happened = house.happened();
    happened.iter().filter(|one| *one == "changed").count()
}

/// A quiet device that asks for something at that moment has the server write the old one down.
#[tokio::test(start_paused = true)]
async fn a_password_a_quiet_device_undid_is_set_again_before_it_is_said_to_be_set() {
    for undone in [1, 3] {
        let house = House::invited();
        put(&house.undone, undone);

        let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

        assert_eq!((came, finished(&claims)), (Chosen::Claimed, Some(true)));
        assert_eq!(house.password(), *CHOSEN);
        assert_eq!(changes(&house), undone + 1);
    }
}

/// The old one comes back after the new one opened the account once.
#[tokio::test(start_paused = true)]
async fn a_password_undone_after_it_proved_right_once_is_set_again() {
    let house = House::invited();
    put(&house.late, 4);

    let (came, _) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!(came, Chosen::Claimed);
    assert_eq!(house.password(), *CHOSEN);
    assert_eq!(changes(&house), 2);
}

/// The invitation stays open, since nothing changed.
#[tokio::test(start_paused = true)]
async fn a_password_that_never_stays_was_not_chosen() {
    let house = House::invited();
    put(&house.undone, usize::MAX);

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!((came, finished(&claims)), (Chosen::Unchanged, None));
    assert_eq!(house.password(), *INTERIM);
}

/// The old password offered to see whether it is refused is a wrong one, and may be the last one
/// the server takes before it locks the account. The person finds it open all the same.
#[tokio::test(start_paused = true)]
async fn looking_whether_the_old_password_is_refused_never_leaves_the_account_locked() {
    for left in 1..=6 {
        let house = House::invited();
        put(&house.patience, left);

        let (came, _) = house.choose_one(&CHOSEN, Claims::default()).await;

        assert_eq!(came, Chosen::Claimed, "{left}");
        assert_eq!(house.password(), *CHOSEN);
        let still = house.patience.lock().map(|patience| *patience).ok();
        assert!(still > Some(0), "{left}");
    }
}

/// Neither opens it, so that nothing changed was not seen.
#[tokio::test(start_paused = true)]
async fn where_neither_password_opens_the_account_nothing_is_said_to_be_unchanged() {
    let house = House {
        change: Change::Garbled,
        ..House::invited()
    };

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!(
        (came, finished(&claims)),
        (Chosen::Unsure { said_yes: false }, Some(false))
    );
}

/// Both open it, so that the chosen one does nothing was not seen either.
#[tokio::test(start_paused = true)]
async fn where_both_passwords_open_the_account_nothing_is_said_to_be_unchanged() {
    let house = House {
        both: true,
        ..House::invited()
    };

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!(
        (came, finished(&claims)),
        (Chosen::Unsure { said_yes: false }, Some(false))
    );
}

/// Wrong passwords keep the account locked at every look, so neither was seen to open it. That
/// the server said it was set is kept.
#[tokio::test(start_paused = true)]
async fn an_account_locked_at_every_look_is_not_certain_and_the_servers_yes_is_kept() {
    let house = House {
        besieged: true,
        ..House::invited()
    };

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!(came, Chosen::Unsure { said_yes: true });
    assert_eq!(finished(&claims), Some(false));
}

/// The media server may have it in its log that the password moved, and it did not.
#[tokio::test(start_paused = true)]
async fn a_password_that_did_not_stay_is_kept_on_record_as_such() {
    let house = House::invited();
    put(&house.undone, usize::MAX);
    let (_, claims) = house.choose_one(&CHOSEN, Claims::default()).await;
    assert!(claims.was_undone(&TokenHash::of("secret")));

    let silent = House::invited();
    put(&silent.gone, true);
    let (_, claims) = silent.choose_one(&CHOSEN, Claims::default()).await;
    assert!(!claims.was_undone(&TokenHash::of("secret")));
}

/// Nobody could be certain of the first try, which took. Typed again, the same one proves itself.
#[tokio::test(start_paused = true)]
async fn the_password_that_took_is_said_to_be_set_when_it_is_typed_again() {
    let house = House {
        besieged: true,
        ..House::invited()
    };
    let (_, claims) = house.choose_one(&CHOSEN, Claims::default()).await;
    let house = House {
        password: Mutex::new(house.password()),
        ..House::invited()
    };

    let (came, claims) = house.choose_one(&CHOSEN, claims).await;

    assert_eq!((came, finished(&claims)), (Chosen::Claimed, Some(true)));
    assert_eq!(changes(&house), 0);
}

/// No password opens the account just then, so that the old one is refused says nothing of it.
#[tokio::test(start_paused = true)]
async fn an_account_no_password_opens_just_then_was_not_used() {
    let house = House::invited();
    put(&house.password, "somebody was first".to_owned());
    put(&house.opens_for, 1);

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!((came, finished(&claims)), (Chosen::Unchanged, None));
}

/// The page waits for what is said, so no look begins once that has taken long.
#[tokio::test(start_paused = true)]
async fn a_slow_server_is_not_looked_at_for_longer_than_whoever_chose_waits() {
    let house = House {
        besieged: true,
        slow: Duration::from_secs(10),
        ..House::invited()
    };
    let began = Instant::now();

    let (came, _) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!(came, Chosen::Unsure { said_yes: true });
    assert!(began.elapsed() < Duration::from_secs(80));
}

/// The server says no more just as the one typed now is tried, so which of the two counts is not
/// known and is not said.
#[tokio::test(start_paused = true)]
async fn which_password_counts_is_not_said_where_the_one_typed_now_could_not_be_tried() {
    let house = House {
        besieged: true,
        ..House::invited()
    };
    let (_, claims) = house.choose_one(&CHOSEN, Claims::default()).await;
    let house = House {
        password: Mutex::new(house.password()),
        patience: Mutex::new(1),
        ..House::invited()
    };

    let (came, claims) = house.choose_one(&CHOSEN, claims).await;

    assert_eq!((came, finished(&claims)), (Chosen::Unchanged, Some(false)));
}

/// The password may have moved at the first of two claims nobody was certain of, so that moment is
/// the one that is kept.
#[tokio::test(start_paused = true)]
async fn a_claim_that_is_begun_again_keeps_the_moment_of_the_first() {
    let mut house = House {
        besieged: true,
        ..House::invited()
    };
    let (_, claims) = house.choose_at(1_500, &CHOSEN, Claims::default()).await;
    house.besieged = false;
    house.slow = Duration::from_secs(30);
    put(&house.patience, 2);

    let (came, claims) = house.choose_at(1_800, &CHOSEN, claims).await;

    assert_eq!(came, Chosen::Unsure { said_yes: true });
    let kept = claims.of(&TokenHash::of("secret"));
    assert_eq!(kept.map(|one| (one.at, one.finished)), Some((1_500, false)));
}
