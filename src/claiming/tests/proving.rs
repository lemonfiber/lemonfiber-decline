//! What is done where the media server says that a password was set and the old one is back.

use super::{finished, put, Chosen, Claims, House, CHOSEN, INTERIM};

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
