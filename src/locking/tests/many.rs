//! More than one account at once: what one of them comes to holds up none of the others.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use serde_json::{json, Value};

use super::super::{
    passed, Entry, Keeping, Locking, Not, Short, FRESH_FOR, HELD_FOR, NOBODY, READ_AGAIN,
};
use super::{is_not_done_yet, FELL, OWN};
use crate::formats::lock::{Locks, Standing, Untold};
use crate::formats::server::Whose;
use crate::media::{Account, By};
use crate::policy::PROVIDER;

/// The accounts a call is refused for.
type Refused = Mutex<BTreeSet<&'static str>>;

/// Which call is refused: the read of an account, or the write.
type Way = fn(&Street) -> &Refused;

const WAYS: [Way; 2] = [|street| &street.unread, |street| &street.unwritten];

/// A media server holding several accounts.
#[derive(Default)]
struct Street {
    policies: Mutex<BTreeMap<String, Value>>,
    entries: Vec<Result<Entry, Option<u64>>>,
    unread: Refused,
    unwritten: Refused,
    unlisted: Option<Not>,
    /// What asking for the locks comes to, where it fails.
    unlogged: Option<Not>,
    /// How many writes of the record succeed before one fails, where one does.
    fails_after: Mutex<Option<usize>>,
    /// Whether the list of accounts names each without the server's identifier for it.
    nameless: bool,
    /// What every read and write comes to, whichever account it is for.
    down: Mutex<Option<Not>>,
    /// What the next write of an account comes to, where it fails: that one alone.
    cut: Mutex<Option<Not>>,
    /// The accounts written since this was last asked.
    written: Mutex<Vec<String>>,
}

impl Street {
    /// Each of `names` locked at [`FELL`], in that order.
    fn locked(names: &[&str]) -> Self {
        let locked = json!({
            "IsDisabled": true,
            "InvalidLoginAttemptCount": 5,
            "LoginAttemptsBeforeLockout": 5,
            "AuthenticationProviderId": OWN,
        });
        let policies = names
            .iter()
            .map(|name| ((*name).to_owned(), locked.clone()));
        let entries = names.iter().zip(1..).map(|(name, number)| {
            Ok(Entry {
                number,
                account: (*name).to_owned(),
                at: FELL,
            })
        });
        Self {
            policies: Mutex::new(policies.collect()),
            entries: entries.collect(),
            ..Self::default()
        }
    }

    fn down(&self) -> Option<Not> {
        self.down.lock().ok().and_then(|down| *down)
    }

    fn goes_down(&self, not: Option<Not>) {
        if let Ok(mut down) = self.down.lock() {
            *down = not;
        }
    }

    fn provider(&self, name: &str) -> Value {
        let policies = self.policies.lock().map(|all| all.clone());
        let policy = policies.unwrap_or_default().remove(name);
        policy
            .and_then(|policy| policy.get(PROVIDER).cloned())
            .unwrap_or_default()
    }

    /// One pass, after which no account it wrote counts as held or let in again, and the next one,
    /// which finds what that wrote.
    async fn pass(&self, now: u64, locks: Locks) -> (Locks, Result<(), Short>) {
        let _ = self.written();
        let (locks, ended) = self.once(now, locks).await;
        if ended.is_err() {
            return (locks, ended);
        }
        for account in self.written() {
            is_not_done_yet(now, &locks, &account);
        }
        self.once(now, locks).await
    }

    fn written(&self) -> Vec<String> {
        let written = self.written.lock();
        written
            .map(|mut one| std::mem::take(&mut *one))
            .unwrap_or_default()
    }

    async fn once(&self, now: u64, locks: Locks) -> (Locks, Result<(), Short>) {
        let closed = |_: &str, _: u64| Some(false);
        passed(now, locks, self, self, (&Whose::Everybody, closed)).await
    }
}

/// Have `which` hold `names` from now on.
fn refuse(which: &Refused, names: &[&'static str]) {
    if let Ok(mut held) = which.lock() {
        *held = names.iter().copied().collect();
    }
}

fn refuses(which: &Refused, id: &str) -> bool {
    which.lock().is_ok_and(|held| held.contains(id))
}

fn read(id: &str, policy: Value) -> Account {
    Account {
        id: Some(id.to_owned()),
        name: Some(id.to_owned()),
        signed_in_by: policy
            .get(PROVIDER)
            .and_then(Value::as_str)
            .map_or(By::Own, By::named),
        last_in: None,
        seen: true,
        administrator: false,
        disabled: policy.get("IsDisabled") == Some(&json!(true)),
        policy,
    }
}

impl Locking for Street {
    async fn locked_since(&self, _since: u64) -> Result<Vec<Result<Entry, Option<u64>>>, Not> {
        self.unlogged.map_or_else(|| Ok(self.entries.clone()), Err)
    }

    async fn account_of(&self, id: &str) -> Result<Option<Account>, Not> {
        if let Some(not) = self.down() {
            return Err(not);
        }
        if refuses(&self.unread, id) {
            return Err(Not::Given);
        }
        let policies = self.policies.lock().map(|all| all.clone());
        let policy = policies.unwrap_or_default().remove(id);
        Ok(policy.map(|policy| read(id, policy)))
    }

    async fn shut(&self) -> Result<Vec<Account>, Not> {
        if let Some(not) = self.unlisted {
            return Err(not);
        }
        let policies = self.policies.lock().map(|all| all.clone());
        let all = policies.unwrap_or_default().into_iter();
        Ok(all
            .map(|(id, policy)| read(&id, policy))
            .filter(|one| one.signed_in_by == By::Nobody)
            .map(|one| Account {
                id: one.id.filter(|_| !self.nameless),
                ..one
            })
            .collect())
    }

    async fn rewrite(&self, id: &str, policy: Value) -> Result<(), Not> {
        if let Some(not) = self.down() {
            return Err(not);
        }
        if let Some(not) = self.cut.lock().ok().and_then(|mut cut| cut.take()) {
            return Err(not);
        }
        if refuses(&self.unwritten, id) {
            return Err(Not::Given);
        }
        if let Ok(mut policies) = self.policies.lock() {
            policies.insert(id.to_owned(), policy);
        }
        if let Ok(mut written) = self.written.lock() {
            written.push(id.to_owned());
        }
        Ok(())
    }
}

impl Keeping for Street {
    async fn keep(&self, _locks: &Locks) -> bool {
        let Ok(mut left) = self.fails_after.lock() else {
            return false;
        };
        let fails = *left == Some(0);
        *left = left.and_then(|left| left.checked_sub(1));
        !fails
    }
}

fn stands(locks: &Locks, name: &str) -> Option<Standing> {
    let lock = locks.kept.iter().find(|one| one.account == name)?;
    Some(lock.standing.clone())
}

fn refused_since(locks: &Locks, name: &str) -> Option<u64> {
    let lock = locks.kept.iter().find(|one| one.account == name)?;
    lock.refused_since
}

#[tokio::test]
async fn a_held_account_the_server_refuses_to_lift_holds_up_nobody_else() {
    let over = FELL + HELD_FOR;
    for way in WAYS {
        let street = Street::locked(&["ana", "ben"]);
        let (locks, _) = street.pass(FELL + 5, Locks::default()).await;
        refuse(way(&street), &["ana"]);

        let (locks, ended) = street.pass(over, locks).await;
        assert_eq!(ended, Ok(()));
        assert_eq!(stands(&locks, "ben"), Some(Standing::Lifted));
        assert_eq!(street.provider("ben"), json!(OWN));
        assert!(matches!(stands(&locks, "ana"), Some(Standing::Held(_))));
        assert_eq!(refused_since(&locks, "ana"), Some(over));

        let (locks, _) = street.pass(over + 10, locks).await;
        assert_eq!(refused_since(&locks, "ana"), Some(over));

        refuse(way(&street), &[]);
        let (locks, _) = street.pass(over + 20, locks).await;
        assert_eq!(stands(&locks, "ana"), Some(Standing::Lifted));
        assert_eq!(refused_since(&locks, "ana"), None);
        assert_eq!(street.provider("ana"), json!(OWN));
    }
}

#[tokio::test]
async fn a_new_lock_the_server_refuses_to_take_over_holds_up_no_other_and_is_tried_again() {
    for way in WAYS {
        let street = Street::locked(&["ana", "ben"]);
        refuse(way(&street), &["ana"]);

        let (locks, ended) = street.pass(FELL + 5, Locks::default()).await;
        assert_eq!(ended, Ok(()));
        assert!(matches!(stands(&locks, "ben"), Some(Standing::Held(_))));
        assert_eq!(refused_since(&locks, "ana"), Some(FELL + 5));

        refuse(way(&street), &[]);
        let (locks, _) = street.pass(FELL + 15, locks).await;
        assert!(matches!(stands(&locks, "ana"), Some(Standing::Held(_))));
        assert_eq!(street.provider("ana"), json!(NOBODY));
    }
}

#[tokio::test]
async fn a_new_lock_whose_account_is_never_read_in_time_is_said_to_be_refused() {
    let street = Street::locked(&["ana"]);
    refuse(&street.unread, &["ana"]);

    let (locks, _) = street.pass(FELL + 5, Locks::default()).await;
    assert_eq!(stands(&locks, "ana"), Some(Standing::Seen));
    let (locks, _) = street.pass(FELL + FRESH_FOR + 1, locks).await;

    assert_eq!(
        stands(&locks, "ana"),
        Some(Standing::NotTold(Untold::Refused))
    );
    refuse(&street.unread, &[]);
    let (locks, _) = street.pass(FELL + FRESH_FOR + 11, locks).await;
    assert_eq!(locks.kept.len(), 1);
    assert_eq!(street.provider("ana"), json!(OWN));
}

#[tokio::test]
async fn an_entry_that_cannot_be_read_is_noted_once_and_the_ones_around_it_count() {
    let mut street = Street::locked(&["ana", "ben"]);
    street.entries.insert(1, Err(Some(9)));
    street.entries.push(Err(None));

    let (locks, ended) = street.pass(FELL + 5, Locks::default()).await;
    let (locks, _) = street.pass(FELL + 15, locks).await;

    assert_eq!(ended, Ok(()));
    for name in ["ana", "ben"] {
        assert!(matches!(stands(&locks, name), Some(Standing::Held(_))));
    }
    let numbers: Vec<_> = locks
        .blurred
        .iter()
        .map(|one| (one.number, one.met))
        .collect();
    assert_eq!(numbers, [(Some(9), FELL + 5), (None, FELL + 5)]);
}

/// The record of holds is lost while two accounts are held.
#[tokio::test]
async fn an_account_left_shut_by_a_lost_record_is_found_named_and_never_opened() {
    let street = Street::locked(&["ana", "ben"]);
    let (_, ended) = street.pass(FELL + 5, Locks::default()).await;
    assert_eq!(ended, Ok(()));

    let mut lost = Locks::default();
    lost.seen.at = FELL + 5;
    let (locks, ended) = street.pass(FELL + HELD_FOR, lost).await;
    assert_eq!(ended, Ok(()));
    let (locks, _) = street.pass(FELL + HELD_FOR + 10, locks).await;

    assert_eq!(locks.kept.len(), 2);
    for name in ["ana", "ben"] {
        let unrecorded = Standing::NotTold(Untold::Unrecorded);
        assert_eq!(stands(&locks, name), Some(unrecorded));
        assert_eq!(street.provider(name), json!(NOBODY));
    }
}

#[tokio::test]
async fn accounts_are_held_against_the_record_until_that_succeeded_once() {
    for (not, ended) in [
        (Not::Answered, Err(Short::Silent)),
        (Not::Keyed, Err(Short::Keyless)),
        (Not::Given, Ok(())),
    ] {
        let street = Street {
            unlisted: Some(not),
            ..Street::locked(&["ana"])
        };

        let (locks, said) = street.pass(FELL + 5, Locks::default()).await;

        assert_eq!(said, ended);
        assert!(!locks.reconciled);
        assert_eq!(locks.kept.len(), usize::from(said.is_ok()));
    }
    let (locks, _) = Street::locked(&["ana"])
        .pass(FELL + 5, Locks::default())
        .await;
    assert!(locks.reconciled);
}

/// A server that starts, or that no longer knows the key, says nothing of any one account.
#[tokio::test]
async fn a_server_that_is_not_ready_or_refuses_the_key_marks_no_account_as_refused() {
    for (not, short) in [(Not::Answered, Short::Silent), (Not::Keyed, Short::Keyless)] {
        let street = Street::locked(&["ana", "ben"]);
        let (locks, _) = street.pass(FELL + 5, Locks::default()).await;
        street.goes_down(Some(not));

        let (locks, ended) = street.pass(FELL + HELD_FOR, locks).await;
        assert_eq!(ended, Err(short));
        assert!(locks.kept.iter().all(|one| one.refused_since.is_none()));

        street.goes_down(None);
        let (locks, _) = street.pass(FELL + HELD_FOR + 60, locks).await;
        for name in ["ana", "ben"] {
            assert_eq!(stands(&locks, name), Some(Standing::Lifted));
        }

        let new = Street::locked(&["ana", "ben"]);
        new.goes_down(Some(not));
        let (locks, ended) = new.pass(FELL + 5, Locks::default()).await;
        assert_eq!((locks.kept.len(), ended), (0, Err(short)));
        new.goes_down(None);
        let (locks, _) = new.pass(FELL + 60, locks).await;
        for name in ["ana", "ben"] {
            assert!(matches!(stands(&locks, name), Some(Standing::Held(_))));
        }
    }
}

#[tokio::test]
async fn a_lock_written_down_after_a_newer_one_was_met_is_met_too() {
    let mut street = Street::locked(&["ana", "ben"]);
    street.entries.truncate(1);
    let (locks, _) = street.pass(FELL + 5, Locks::default()).await;
    street.entries.push(Ok(Entry {
        number: 2,
        account: "ben".to_owned(),
        at: FELL - 5,
    }));

    let (locks, _) = street.pass(FELL + 15, locks).await;

    for name in ["ana", "ben"] {
        assert!(matches!(stands(&locks, name), Some(Standing::Held(_))));
    }
}

#[tokio::test]
async fn an_account_no_password_opens_that_the_server_names_without_its_id_is_passed_by() {
    let mut street = Street::locked(&["ana", "ben"]);
    let _ = street.pass(FELL + 5, Locks::default()).await;
    street.nameless = true;
    let mut lost = Locks::default();
    lost.seen.at = FELL + 5;

    let (locks, ended) = street.pass(FELL + HELD_FOR, lost).await;

    assert_eq!(ended, Ok(()));
    assert!(locks.kept.is_empty() && locks.reconciled);
}

/// `ana` is locked, and `ben` was let in again by somebody before the first look.
fn one_locked_and_one_opened() -> Street {
    let street = Street::locked(&["ana", "ben"]);
    if let Ok(mut policies) = street.policies.lock() {
        policies.insert("ben".to_owned(), json!({ "AuthenticationProviderId": OWN }));
    }
    street
}

/// How many times the record is written until `ana` is held and `ben` looked at.
const WRITES: usize = 6;

#[tokio::test]
async fn whichever_write_of_the_record_fails_the_next_look_finishes_what_was_begun() {
    for fails_after in 0..=WRITES {
        let street = one_locked_and_one_opened();
        if let Ok(mut left) = street.fails_after.lock() {
            *left = Some(fails_after);
        }

        let (locks, ended) = street.pass(FELL + 5, Locks::default()).await;
        assert_eq!(ended.is_err(), fails_after < WRITES, "{fails_after}");
        assert!(matches!(ended, Ok(()) | Err(Short::Unkept)));
        if let Ok(mut left) = street.fails_after.lock() {
            assert_eq!(left.take(), (fails_after == WRITES).then_some(0));
        }

        let (locks, ended) = street.pass(FELL + 15, locks).await;
        assert_eq!(ended, Ok(()), "{fails_after}");
        assert!(matches!(stands(&locks, "ana"), Some(Standing::Held(_))));
        assert_eq!(street.provider("ana"), json!(NOBODY));
        assert_eq!(stands(&locks, "ben"), None);

        let later = FELL + 3 * READ_AGAIN;
        let (locks, ended) = street.pass(later, locks).await;
        assert_eq!(ended, Ok(()), "{fails_after}");
        assert_eq!(stands(&locks, "ana"), Some(Standing::Lifted));
        assert_eq!(locks.seen.at, later - READ_AGAIN);
    }
}

#[tokio::test]
async fn a_server_that_will_not_say_which_accounts_it_locked_is_told_apart() {
    for (not, short) in [
        (Not::Answered, Short::Silent),
        (Not::Keyed, Short::Keyless),
        (Not::Given, Short::Refused),
    ] {
        let street = Street {
            unlogged: Some(not),
            ..Street::locked(&["ana"])
        };

        let (locks, ended) = street.pass(FELL + 5, Locks::default()).await;

        assert_eq!((locks.kept.len(), ended), (0, Err(short)));
    }
}

#[tokio::test]
async fn a_server_that_falls_silent_as_it_is_written_to_is_asked_nothing_more_until_the_next_look()
{
    for (not, short) in [(Not::Answered, Short::Silent), (Not::Keyed, Short::Keyless)] {
        let street = Street::locked(&["ana", "ben"]);
        if let Ok(mut cut) = street.cut.lock() {
            *cut = Some(not);
        }

        let (locks, ended) = street.pass(FELL + 5, Locks::default()).await;

        assert_eq!(ended, Err(short));
        assert!(matches!(stands(&locks, "ana"), Some(Standing::Taking(_))));
        assert_eq!(refused_since(&locks, "ana"), None);
        assert_eq!(stands(&locks, "ben"), None);

        let (locks, ended) = street.pass(FELL + 15, locks).await;

        assert_eq!(ended, Ok(()));
        for name in ["ana", "ben"] {
            assert!(matches!(stands(&locks, name), Some(Standing::Held(_))));
        }
    }
}

#[tokio::test]
async fn an_account_a_recorded_hold_closed_is_not_recorded_a_second_time() {
    let street = Street::locked(&["ana"]);
    let (mut locks, _) = street.pass(FELL + 5, Locks::default()).await;
    locks.reconciled = false;

    let (locks, ended) = street.pass(FELL + 15, locks).await;

    assert_eq!(
        (ended, locks.reconciled, locks.kept.len()),
        (Ok(()), true, 1)
    );
    assert!(matches!(stands(&locks, "ana"), Some(Standing::Held(_))));
}

#[tokio::test]
async fn an_account_removed_while_it_was_held_keeps_nobody_else_out() {
    let street = Street::locked(&["ana", "ben"]);
    let (locks, _) = street.pass(FELL + 5, Locks::default()).await;
    if let Ok(mut policies) = street.policies.lock() {
        policies.remove("ana");
    }

    let (locks, ended) = street.pass(FELL + HELD_FOR, locks).await;

    assert_eq!(ended, Ok(()));
    assert!(matches!(stands(&locks, "ana"), Some(Standing::Away(_))));
    assert_eq!(stands(&locks, "ben"), Some(Standing::Lifted));
    assert_eq!(street.provider("ana"), Value::Null);
    assert_eq!(street.provider("ben"), json!(OWN));
}

/// Somebody who goes on guessing leaves a lock in the log for every try. All those of one
/// account are the newest of them, recorded once.
#[tokio::test]
async fn many_locks_of_one_account_are_one_lock() {
    let mut street = Street::locked(&["ana", "ben"]);
    street.entries.extend((10..60).map(|number| {
        Ok(Entry {
            number,
            account: "ana".to_owned(),
            at: FELL + 1,
        })
    }));

    let (locks, ended) = street.pass(FELL + 5, Locks::default()).await;

    assert_eq!((ended, locks.kept.len()), (Ok(()), 2));
    let ana = locks.kept.iter().find(|lock| lock.account == "ana");
    assert_eq!(ana.map(|lock| lock.at), Some(FELL + 1));
    let (again, _) = street.pass(FELL + 15, locks.clone()).await;
    assert_eq!(again, locks);
}

/// Where the record cannot be written after the clock was set back, nothing is done on it, and
/// the next look starts again from what was recorded.
#[tokio::test]
async fn a_clock_set_back_that_cannot_be_recorded_changes_nothing_yet() {
    let street = Street::locked(&["ana"]);
    let (locks, _) = street.pass(FELL + 5, Locks::default()).await;
    let earlier = FELL - 24 * 60 * 60;
    if let Ok(mut left) = street.fails_after.lock() {
        *left = Some(0);
    }

    let (_, ended) = street.pass(earlier, locks.clone()).await;
    assert_eq!(ended, Err(Short::Unkept));
    assert_eq!(street.provider("ana"), json!(NOBODY));

    let (locks, _) = street.pass(earlier + 10, locks).await;
    let (locks, ended) = street.pass(earlier + 10 + HELD_FOR, locks).await;
    assert_eq!(ended, Ok(()));
    assert!(locks.unfinished().is_empty());
    assert_eq!(street.provider("ana"), json!(OWN));
}
