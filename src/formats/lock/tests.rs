use super::{Lock, Locks, SetAside, Standing, Untold, KEPT_FOR};

fn lock(account: &str, at: u64, administrator: bool, standing: Standing) -> Lock {
    Lock {
        account: account.to_owned(),
        name: Some(account.to_owned()),
        administrator,
        at,
        until: at + 900,
        standing,
        refused_since: None,
    }
}

fn aside() -> SetAside {
    SetAside {
        provider: "own".to_owned(),
        allowed: 5,
    }
}

#[test]
fn a_record_reads_back_as_it_was_written() {
    let locks = [
        Standing::Taking(aside()),
        Standing::Held(aside()),
        Standing::Lifted,
        Standing::LeftOff,
        Standing::Gone,
        Standing::NotTold(Untold::Late),
        Standing::NotTold(Untold::Ahead),
        Standing::NotTold(Untold::Uncounted),
        Standing::NotTold(Untold::Unread),
        Standing::NotTold(Untold::Refused),
        Standing::NotTold(Untold::Unrecorded),
        Standing::Seen,
    ]
    .into_iter()
    .zip(1_u64..)
    .fold(Locks::default(), |locks, (standing, at)| {
        locks.looked_at(at, at, Some(lock("ana", at, false, standing)))
    });

    assert_eq!(Locks::read(&locks.written()).ok(), Some(locks));
}

#[test]
fn a_record_in_another_format_or_none_at_all_is_unreadable() {
    let other = Locks::default()
        .written()
        .replace("\"format\": 1", "\"format\": 2");

    assert!(Locks::read(&other).is_err());
    assert!(Locks::read("half a rec").is_err());
}

#[test]
fn an_entry_is_looked_at_once_and_two_of_one_moment_are_told_apart() {
    let locks = Locks::default()
        .looked_at(7, 100, None)
        .looked_at(7, 100, None);

    assert!(locks.seen.holds(7, 100));
    assert_eq!(locks.seen.entries, vec![7]);
    assert!(!locks.seen.holds(8, 100));
    assert!(locks.seen.holds(1, 99));
    assert!(!locks.seen.holds(1, 101));

    let locks = locks.looked_at(9, 101, None).looked_at(3, 50, None);
    assert_eq!((locks.seen.at, locks.seen.entries), (101, vec![9]));
}

#[test]
fn what_is_unfinished_comes_with_an_administrator_first() {
    let locks = Locks::default()
        .looked_at(1, 1, Some(lock("ana", 1, false, Standing::Held(aside()))))
        .looked_at(2, 2, Some(lock("ben", 2, false, Standing::Lifted)))
        .looked_at(
            3,
            3,
            Some(lock("owner", 3, true, Standing::Taking(aside()))),
        );

    let left: Vec<String> = locks
        .unfinished()
        .into_iter()
        .map(|one| one.account)
        .collect();
    assert_eq!(left, ["owner", "ana"]);
}

#[test]
fn a_lock_that_is_over_keeps_how_it_ended() {
    let locks = Locks::default()
        .looked_at(1, 1, Some(lock("ana", 1, false, Standing::LeftOff)))
        .standing("ana", 1, &Standing::Lifted);

    assert_eq!(
        locks.kept.first().map(|one| one.standing.clone()),
        Some(Standing::LeftOff)
    );
}

#[test]
fn a_lock_over_for_thirty_days_goes_and_an_unfinished_one_never_does() {
    let locks = Locks::default()
        .looked_at(1, 100, Some(lock("ana", 100, false, Standing::Lifted)))
        .looked_at(
            2,
            100,
            Some(lock("ben", 100, false, Standing::Held(aside()))),
        );

    assert_eq!(locks.clone().pruned(99 + KEPT_FOR).kept.len(), 2);
    let blurred = locks.clone().blurred(None, 100);
    assert_eq!(blurred.clone().pruned(99 + KEPT_FOR).blurred.len(), 1);
    assert!(blurred.pruned(100 + KEPT_FOR).blurred.is_empty());
    let kept = locks.pruned(100 + KEPT_FOR).kept;
    assert_eq!(
        kept.iter()
            .map(|one| one.account.as_str())
            .collect::<Vec<_>>(),
        ["ben"]
    );
}

#[test]
fn a_record_says_since_when_the_server_has_not_answered_until_it_does() {
    let silent = Locks::default().answered(false, 100).answered(false, 110);

    assert_eq!(silent.unlooked_since, Some(100));
    assert_eq!(silent.answered(true, 120).unlooked_since, None);
}
