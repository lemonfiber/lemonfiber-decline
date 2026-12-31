use std::sync::Mutex;

use serde_json::{json, Value};

use super::{passed, Beneath, Entry, Keeping, Locking, Not, Short, FRESH_FOR, HELD_FOR, NOBODY};
use crate::formats::lock::{Lock, Locks, Standing, Untold};
use crate::formats::server::Whose;
use crate::formats::waiting::Waiting;
use crate::media::{Account, By, Silent};
use crate::policy::{self, PROVIDER};

mod again;
mod many;
mod whose;

const FELL: u64 = 1_790_000_000;
const OWN: &str = "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider";

/// A media server holding one account whose policy it takes as written, and a record of
/// locks beside it, both remembering in one list what happened in which order.
struct House {
    account: Mutex<Option<Value>>,
    administrator: bool,
    entries: Vec<Entry>,
    reading: Mutex<bool>,
    looking: bool,
    writing: Mutex<bool>,
    /// How many writes it says yes to and puts back what was there before.
    undoes: Mutex<usize>,
    keeping: Mutex<usize>,
    happened: Mutex<Vec<String>>,
}

impl House {
    /// An account the server locked at [`FELL`] after six wrong passwords of five allowed.
    fn locked() -> Self {
        Self {
            account: Mutex::new(Some(json!({
                "IsDisabled": true,
                "InvalidLoginAttemptCount": 6,
                "LoginAttemptsBeforeLockout": 5,
                "AuthenticationProviderId": OWN,
                "EnabledFolders": ["films"],
            }))),
            administrator: false,
            entries: vec![entry(1, FELL)],
            reading: Mutex::new(true),
            looking: true,
            writing: Mutex::new(true),
            undoes: Mutex::new(0),
            keeping: Mutex::new(usize::MAX),
            happened: Mutex::new(Vec::new()),
        }
    }

    fn set(&self, field: &str, value: Value) {
        if let Ok(mut policy) = self.account.lock() {
            if let Some(fields) = policy.as_mut().and_then(Value::as_object_mut) {
                fields.insert(field.to_owned(), value);
            }
        }
    }

    fn but(self, field: &str, value: Value) -> Self {
        self.set(field, value);
        self
    }

    fn policy(&self) -> Value {
        self.account
            .lock()
            .ok()
            .and_then(|policy| policy.clone())
            .unwrap_or_default()
    }

    fn of(&self, field: &str) -> Value {
        self.policy().get(field).cloned().unwrap_or_default()
    }

    fn note(&self, what: &str) {
        if let Ok(mut happened) = self.happened.lock() {
            happened.push(what.to_owned());
        }
    }

    fn happened(&self) -> Vec<String> {
        self.happened
            .lock()
            .map(|mut happened| std::mem::take(&mut *happened))
            .unwrap_or_default()
    }

    async fn pass(&self, now: u64, locks: Locks) -> (Locks, Result<(), Short>) {
        self.pass_for(now, locks, &Whose::Everybody).await
    }

    /// One pass that may take over the locks of `whose` alone, after which nothing it wrote counts
    /// as done, and the next one, which finds what that wrote.
    async fn pass_for(&self, now: u64, locks: Locks, whose: &Whose) -> (Locks, Result<(), Short>) {
        let written = self.writes();
        let (locks, ended) = self.once(now, locks, whose).await;
        if ended.is_err() {
            return (locks, ended);
        }
        if self.writes() > written {
            is_not_done_yet(now, &locks, "8c7a");
        }
        self.once(now, locks, whose).await
    }

    /// How many writes are among what happened and was not asked for yet.
    fn writes(&self) -> usize {
        let happened = self.happened.lock().map(|one| one.clone());
        let happened = happened.unwrap_or_default();
        happened.iter().filter(|one| *one == "written").count()
    }

    async fn once(&self, now: u64, locks: Locks, whose: &Whose) -> (Locks, Result<(), Short>) {
        let closed = |_: &str, _: u64| Some(false);
        passed(now, locks, self, self, (whose, closed)).await
    }
}

/// The newest lock of `account`, which a pass at `now` wrote, is recorded as one something is left
/// to do for: about to be held, or held past its time.
fn is_not_done_yet(now: u64, locks: &Locks, account: &str) {
    let newest = locks.kept.iter().rev().find(|one| one.account == account);
    assert!(
        newest.is_some_and(|lock| match lock.standing {
            Standing::Taking(_) => true,
            Standing::Held(_) => lock.until <= now,
            _ => false,
        }),
        "{newest:?}"
    );
}

/// Have a server answer what `which` stands for from `now` on, or not.
fn answers(which: &Mutex<bool>, now: bool) {
    if let Ok(mut held) = which.lock() {
        *held = now;
    }
}

impl Locking for House {
    async fn locked_since(&self, since: u64) -> Result<Vec<Result<Entry, Option<u64>>>, Not> {
        if !self.looking {
            return Err(Not::Answered);
        }
        Ok(self
            .entries
            .iter()
            .filter(|entry| entry.at >= since)
            .cloned()
            .map(Ok)
            .collect())
    }

    async fn shut(&self) -> Result<Vec<Account>, Not> {
        Ok(Vec::new())
    }

    async fn account_of(&self, _id: &str) -> Result<Option<Account>, Not> {
        if !self.reading.lock().is_ok_and(|reading| *reading) {
            return Err(Not::Answered);
        }
        let policy = self.account.lock().ok().and_then(|policy| policy.clone());
        Ok(policy.map(|policy| Account {
            id: Some("8C7A".to_owned()),
            name: Some("ana".to_owned()),
            signed_in_by: policy
                .get(PROVIDER)
                .and_then(Value::as_str)
                .map_or(By::Own, By::named),
            last_in: None,
            seen: true,
            administrator: self.administrator,
            disabled: policy.get("IsDisabled") == Some(&json!(true)),
            policy,
        }))
    }

    async fn rewrite(&self, _id: &str, policy: Value) -> Result<(), Not> {
        if !self.writing.lock().is_ok_and(|writing| *writing) {
            return Err(Not::Answered);
        }
        self.note("written");
        let mut undoes = self.undoes.lock().map_err(|_| Not::Answered)?;
        if *undoes > 0 {
            *undoes -= 1;
        } else if let Ok(mut held) = self.account.lock() {
            *held = Some(policy);
        }
        Ok(())
    }
}

impl Keeping for House {
    async fn keep(&self, locks: &Locks) -> bool {
        let Ok(mut left) = self.keeping.lock() else {
            return false;
        };
        if *left == 0 {
            return false;
        }
        *left -= 1;
        let how = locks
            .kept
            .last()
            .map_or("nothing", |lock| match lock.standing {
                Standing::Seen => "seen",
                Standing::Taking(_) => "taking",
                Standing::Held(_) => "held",
                Standing::Lifted => "lifted",
                Standing::LeftOff => "left off",
                Standing::Gone => "gone",
                Standing::Away(_) => "away",
                Standing::NotTold(_) => "not told",
            });
        self.note(&format!("kept {how}"));
        true
    }
}

fn entry(number: u64, at: u64) -> Entry {
    Entry {
        number,
        account: "8c7a".to_owned(),
        at,
    }
}

fn stands(locks: &Locks) -> Vec<Standing> {
    locks.kept.iter().map(|one| one.standing.clone()).collect()
}

#[tokio::test]
async fn a_fresh_lock_is_recorded_first_and_then_taken_over() {
    let house = House::locked();

    let (locks, ended) = house.pass(FELL + 5, Locks::default()).await;

    assert_eq!(ended, Ok(()));
    assert_eq!(
        house.happened(),
        [
            "kept nothing",
            "kept nothing",
            "kept seen",
            "kept taking",
            "written",
            "kept held"
        ]
    );
    assert_eq!(house.of("IsDisabled"), json!(false));
    assert_eq!(house.of("AuthenticationProviderId"), json!(NOBODY));
    assert_eq!(house.of("LoginAttemptsBeforeLockout"), json!(-1));
    assert_eq!(house.of("InvalidLoginAttemptCount"), json!(0));
    assert_eq!(house.of("EnabledFolders"), json!(["films"]));
    let lock = locks.kept.first();
    assert_eq!(lock.map(|one| one.until), Some(FELL + HELD_FOR));
    assert_eq!(
        lock.and_then(|one| one.name.clone()),
        Some("ana".to_owned())
    );
}

#[tokio::test]
async fn a_held_lock_is_left_alone_until_a_quarter_of_an_hour_after_it_fell() {
    let house = House::locked();
    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
    house.happened();

    let (locks, _) = house.pass(FELL + HELD_FOR - 1, locks).await;
    assert!(house.happened().is_empty());
    assert_eq!(house.of("AuthenticationProviderId"), json!(NOBODY));

    house.set("InvalidLoginAttemptCount", json!(9));
    let (locks, _) = house.pass(FELL + HELD_FOR, locks).await;
    assert_eq!(house.happened(), ["written", "kept lifted"]);
    assert_eq!(house.of("AuthenticationProviderId"), json!(OWN));
    assert_eq!(house.of("LoginAttemptsBeforeLockout"), json!(5));
    assert_eq!(house.of("InvalidLoginAttemptCount"), json!(0));
    assert_eq!(house.of("IsDisabled"), json!(false));
    assert_eq!(stands(&locks), [Standing::Lifted]);

    let (_, ended) = house.pass(FELL + HELD_FOR + 10, locks).await;
    assert_eq!(ended, Ok(()));
    assert!(house.happened().is_empty());
}

#[tokio::test]
async fn an_account_somebody_switched_off_while_it_was_held_stays_off() {
    let house = House::locked();
    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
    house.set("IsDisabled", json!(true));

    let (locks, _) = house.pass(FELL + HELD_FOR, locks).await;

    assert_eq!(house.of("IsDisabled"), json!(true));
    assert_eq!(house.of("AuthenticationProviderId"), json!(OWN));
    assert_eq!(stands(&locks), [Standing::LeftOff]);
}

#[tokio::test]
async fn what_somebody_else_wrote_while_it_was_held_stays() {
    let house = House::locked();
    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
    house.set("LoginAttemptsBeforeLockout", json!(3));
    let (after, _) = house.pass(FELL + HELD_FOR, locks.clone()).await;
    assert_eq!(house.of("LoginAttemptsBeforeLockout"), json!(3));
    assert_eq!(stands(&after), [Standing::Lifted]);

    house.set("AuthenticationProviderId", json!("Ldap"));
    house.happened();
    let (after, _) = house.pass(FELL + HELD_FOR, locks).await;
    assert_eq!(house.happened(), ["kept lifted"]);
    assert_eq!(house.of("AuthenticationProviderId"), json!("Ldap"));
    assert_eq!(stands(&after), [Standing::Lifted]);
}

/// An account a restore switched off, with its count at none, beside an old lock in the
/// log it brought back.
#[tokio::test]
async fn an_account_a_restore_switched_off_stays_off_beside_an_old_lock() {
    let house = House::locked().but("InvalidLoginAttemptCount", json!(0));

    let mut locks = Locks::default();
    locks.seen.at = FELL - 100;
    let (locks, _) = house.pass(FELL + FRESH_FOR + 1, locks).await;

    assert_eq!(
        house.happened(),
        ["kept nothing", "kept seen", "kept not told"]
    );
    assert_eq!(house.of("IsDisabled"), json!(true));
    assert_eq!(stands(&locks), [Standing::NotTold(Untold::Late)]);
}

/// The same within two minutes of the lock, where only the count tells it was not the
/// server that switched the account off last.
#[tokio::test]
async fn an_account_switched_off_with_its_count_at_none_stays_off_beside_a_fresh_lock() {
    let house = House::locked().but("InvalidLoginAttemptCount", json!(0));

    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;

    assert_eq!(
        house.happened(),
        ["kept nothing", "kept nothing", "kept seen", "kept not told"]
    );
    assert_eq!(house.of("IsDisabled"), json!(true));
    assert_eq!(stands(&locks), [Standing::NotTold(Untold::Uncounted)]);
}

#[tokio::test]
async fn a_lock_is_taken_over_only_where_the_count_explains_it() {
    for (field, value) in [
        ("InvalidLoginAttemptCount", json!(4)),
        ("InvalidLoginAttemptCount", Value::Null),
        ("LoginAttemptsBeforeLockout", json!(-1)),
        ("LoginAttemptsBeforeLockout", json!(0)),
        ("LoginAttemptsBeforeLockout", Value::Null),
        ("AuthenticationProviderId", json!(NOBODY)),
        ("AuthenticationProviderId", json!("")),
        ("AuthenticationProviderId", Value::Null),
    ] {
        let house = House::locked().but(field, value);

        let (locks, _) = house.pass(FELL + 5, Locks::default()).await;

        assert_eq!(
            stands(&locks),
            [Standing::NotTold(Untold::Uncounted)],
            "{field}"
        );
        assert_eq!(house.of("IsDisabled"), json!(true), "{field}");
    }
    let house = House::locked().but("InvalidLoginAttemptCount", json!(5));
    let (_, ended) = house.pass(FELL + 5, Locks::default()).await;
    assert_eq!(ended, Ok(()));
    assert_eq!(house.of("IsDisabled"), json!(false));
}

#[tokio::test]
async fn a_lock_two_minutes_old_is_taken_over_and_one_older_or_dated_ahead_is_not() {
    let mut looked = Locks::default();
    looked.seen.at = FELL - 100;
    for (now, taken) in [
        (FELL, true),
        (FELL + FRESH_FOR, true),
        (FELL + FRESH_FOR + 1, false),
        (FELL - 1, false),
    ] {
        let house = House::locked();

        let (locks, _) = house.pass(now, looked.clone()).await;

        assert_eq!(house.of("IsDisabled"), json!(!taken), "{now}");
        assert_eq!(locks.kept.len(), 1, "{now}");
    }
}

#[tokio::test]
async fn an_account_that_is_on_or_gone_or_closed_leaves_no_lock() {
    let on = House::locked().but("IsDisabled", json!(false));
    let (locks, ended) = on.pass(FELL + 5, Locks::default()).await;
    assert_eq!((locks.kept.len(), ended), (0, Ok(())));
    assert!(locks.seen.holds(1, FELL));

    let gone = House::locked();
    if let Ok(mut account) = gone.account.lock() {
        *account = None;
    }
    let (locks, _) = gone.pass(FELL + 5, Locks::default()).await;
    assert!(locks.kept.is_empty());

    let closed = House::locked();
    let (locks, _) = passed(
        FELL + 5,
        Locks::default(),
        &closed,
        &closed,
        (&Whose::Everybody, |id: &str, _: u64| Some(id == "8c7a")),
    )
    .await;
    assert!(locks.kept.is_empty());
    assert_eq!(closed.of("IsDisabled"), json!(true));
}

#[tokio::test]
async fn an_account_whose_refusal_cannot_be_read_stays_off_and_says_so() {
    let house = House::locked();

    let (locks, _) = passed(
        FELL + 5,
        Locks::default(),
        &house,
        &house,
        (&Whose::Everybody, |_: &str, _: u64| None),
    )
    .await;

    assert_eq!(stands(&locks), [Standing::NotTold(Untold::Unread)]);
    assert_eq!(house.of("IsDisabled"), json!(true));
}

#[tokio::test]
async fn a_lock_that_fell_while_the_service_was_down_is_recorded_even_after_a_first_look() {
    let quiet = House {
        entries: Vec::new(),
        ..House::locked()
    };
    let (locks, _) = quiet.pass(FELL - 60, Locks::default()).await;
    assert_eq!(quiet.happened(), ["kept nothing", "kept nothing"]);

    let (locks, _) = House::locked().pass(FELL + 3_600, locks).await;

    assert_eq!(stands(&locks), [Standing::NotTold(Untold::Late)]);
}

#[tokio::test]
async fn an_administrator_is_let_in_again_the_same_way() {
    let house = House {
        administrator: true,
        ..House::locked()
    };

    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
    let (locks, _) = house.pass(FELL + HELD_FOR, locks).await;

    assert_eq!(locks.kept.first().map(|one| one.administrator), Some(true));
    assert_eq!(house.of("IsDisabled"), json!(false));
    assert_eq!(house.of("AuthenticationProviderId"), json!(OWN));
}

#[tokio::test]
async fn nothing_is_taken_over_where_the_record_cannot_be_written() {
    let house = House::locked();
    for before in 0..4 {
        if let Ok(mut left) = house.keeping.lock() {
            *left = before;
        }

        let (locks, ended) = house.pass(FELL + 5, Locks::default()).await;

        assert_eq!(ended, Err(Short::Unkept), "{before}");
        assert!(matches!(stands(&locks).as_slice(), [] | [Standing::Seen]));
        assert_eq!(house.of("IsDisabled"), json!(true), "{before}");
        assert!(!house.happened().contains(&"written".to_owned()));
    }
}

#[tokio::test]
async fn a_takeover_cut_off_before_the_server_answered_is_made_at_the_next_pass() {
    let house = House::locked();
    answers(&house.writing, false);
    let (locks, ended) = house.pass(FELL + 5, Locks::default()).await;
    assert_eq!(ended, Err(Short::Silent));
    assert!(matches!(stands(&locks).as_slice(), [Standing::Taking(_)]));

    answers(&house.writing, true);
    let (locks, ended) = house.pass(FELL + 15, locks).await;
    assert_eq!(ended, Ok(()));
    assert_eq!(house.of("AuthenticationProviderId"), json!(NOBODY));
    assert!(matches!(stands(&locks).as_slice(), [Standing::Held(_)]));
}

#[tokio::test]
async fn a_takeover_cut_off_after_the_server_wrote_it_is_carried_on() {
    let house = House::locked();
    if let Ok(mut left) = house.keeping.lock() {
        *left = 4;
    }
    let (_, ended) = house.pass(FELL + 5, Locks::default()).await;
    assert_eq!(ended, Err(Short::Unkept));
    assert_eq!(house.of("AuthenticationProviderId"), json!(NOBODY));
    let taking = House::locked();
    answers(&taking.writing, false);
    let (taking, _) = taking.pass(FELL + 5, Locks::default()).await;
    if let Ok(mut left) = house.keeping.lock() {
        *left = usize::MAX;
    }

    let (soon, _) = house.pass(FELL + 15, taking.clone()).await;
    assert!(matches!(stands(&soon).as_slice(), [Standing::Held(_)]));

    let (late, _) = house.pass(FELL + HELD_FOR, taking).await;
    assert_eq!(stands(&late), [Standing::Lifted]);
    assert_eq!(house.of("AuthenticationProviderId"), json!(OWN));
}

#[tokio::test]
async fn a_takeover_cut_off_for_too_long_is_given_up_and_the_account_stays_off() {
    let house = House::locked();
    answers(&house.writing, false);
    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
    answers(&house.writing, true);

    let (after, _) = house.pass(FELL + FRESH_FOR + 1, locks.clone()).await;
    assert_eq!(stands(&after), [Standing::NotTold(Untold::Late)]);
    assert_eq!(house.of("IsDisabled"), json!(true));

    house.set("IsDisabled", json!(false));
    let (after, _) = house.pass(FELL + 15, locks).await;
    assert_eq!(stands(&after), [Standing::Lifted]);
}

#[tokio::test]
async fn a_silent_server_leaves_every_lock_for_the_next_pass() {
    let house = House::locked();
    answers(&house.reading, false);
    let (locks, ended) = house.pass(FELL + 5, Locks::default()).await;
    assert_eq!(ended, Err(Short::Silent));
    assert!(!locks.seen.holds(1, FELL));

    answers(&house.reading, true);
    let (held, _) = house.pass(FELL + 15, locks).await;
    answers(&house.reading, false);
    let (after, ended) = house.pass(FELL + HELD_FOR, held.clone()).await;
    assert_eq!((&after, ended), (&held, Err(Short::Silent)));
    answers(&house.reading, true);
    answers(&house.writing, false);
    let (after, ended) = house.pass(FELL + HELD_FOR, held.clone()).await;
    assert_eq!((&after, ended), (&held, Err(Short::Silent)));
    if let Ok(mut left) = house.keeping.lock() {
        *left = 0;
    }
    answers(&house.writing, true);
    let (_, ended) = house.pass(FELL + HELD_FOR, held).await;
    assert_eq!(ended, Err(Short::Unkept));

    let deaf = House {
        looking: false,
        ..House::locked()
    };
    let (_, ended) = deaf.pass(FELL + 5, Locks::default()).await;
    assert_eq!(ended, Err(Short::Silent));
}

#[tokio::test]
async fn a_held_account_the_server_does_not_know_is_carried_on_once_one_knows_it_again() {
    let house = House::locked();
    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
    let known = house.account.lock().ok().and_then(|mut one| one.take());

    let (locks, _) = house.pass(FELL + HELD_FOR, locks).await;
    assert!(matches!(stands(&locks).as_slice(), [Standing::Away(_)]));
    let (locks, _) = house.pass(FELL + HELD_FOR + 10, locks).await;
    assert!(matches!(stands(&locks).as_slice(), [Standing::Away(_)]));

    if let Ok(mut account) = house.account.lock() {
        *account = known;
    }
    let (locks, _) = house.pass(FELL + HELD_FOR + 20, locks).await;
    assert_eq!(stands(&locks), [Standing::Lifted]);
}

/// Thirty days on, an account no server knew since is not asked for any more.
#[tokio::test]
async fn a_held_account_nobody_knows_is_forgotten_after_thirty_days() {
    let house = House::locked();
    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
    if let Ok(mut account) = house.account.lock() {
        *account = None;
    }
    let (locks, _) = house.pass(FELL + HELD_FOR, locks).await;
    assert!(matches!(stands(&locks).as_slice(), [Standing::Away(_)]));

    let (locks, _) = house.pass(FELL + 31 * 24 * 60 * 60, locks).await;

    assert!(stands(&locks).is_empty());
}

#[tokio::test]
async fn a_service_that_never_looked_looks_two_minutes_back_and_no_further() {
    let house = House::locked();

    let (locks, _) = house.pass(FELL + FRESH_FOR + 1, Locks::default()).await;

    assert!(locks.kept.is_empty());
    assert_eq!(house.of("IsDisabled"), json!(true));
}

/// The refusal arrives between a takeover the server did not answer and the next pass.
#[tokio::test]
async fn an_account_closed_after_a_takeover_was_cut_off_is_never_switched_on() {
    for (closed, standing) in [
        (Some(true), Standing::LeftOff),
        (None, Standing::NotTold(Untold::Unread)),
    ] {
        let house = House::locked();
        answers(&house.writing, false);
        let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
        answers(&house.writing, true);
        house.happened();

        let (locks, ended) = passed(
            FELL + 15,
            locks,
            &house,
            &house,
            (&Whose::Everybody, |_: &str, _: u64| closed),
        )
        .await;

        assert_eq!(ended, Ok(()));
        assert_eq!(stands(&locks), [standing]);
        assert_eq!(house.of("IsDisabled"), json!(true));
        assert!(!house.happened().contains(&"written".to_owned()));
    }
}

impl crate::media::Server for House {
    fn logs_by_account(&self) -> bool {
        true
    }

    async fn account(&self, id: &str) -> Result<Option<Account>, Silent> {
        Ok(self.account_of(id).await?)
    }

    async fn claimed_since(&self, _id: &str, _since: u64) -> Result<bool, Not> {
        Ok(false)
    }

    async fn disable(&self, id: &str, policy: Value) -> Result<(), Silent> {
        Ok(self.rewrite(id, policy).await?)
    }

    async fn remove(&self, _id: &str) -> Result<(), Silent> {
        Ok(())
    }
}

#[tokio::test]
async fn beneath_a_hold_an_account_signs_in_as_it_did_before() {
    use crate::media::Server as _;
    for (provider, by) in [(OWN, By::Own), ("Ldap", By::Another)] {
        let house = House::locked().but(PROVIDER, json!(provider));
        let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
        let none = Locks::default();
        let waiting = Waiting::default();
        let beneath = |locks| Beneath {
            server: &house,
            locks,
            waiting: &waiting,
        };

        let known = beneath(&locks).account("8C7A").await;
        let unknown = beneath(&none).account("8c7a").await;

        let who = |answered: Result<Option<Account>, Silent>| {
            answered.ok().flatten().map(|one| one.signed_in_by)
        };
        assert_eq!(who(known), Some(by), "{provider}");
        assert_eq!(who(unknown), Some(By::Nobody), "{provider}");
    }
}

#[test]
fn a_policy_that_holds_no_fields_is_left_as_it_is() {
    for policy in [json!(null), json!("none"), json!([1])] {
        let written = policy::with(policy.clone(), [(PROVIDER, json!(NOBODY))]);

        assert_eq!(written, policy);
    }
    assert_eq!(
        policy::with(json!({"Kept": 3}), [(PROVIDER, json!(NOBODY))]),
        json!({"Kept": 3, PROVIDER: NOBODY})
    );
}

#[tokio::test]
async fn a_lock_seen_on_an_account_that_was_removed_before_it_was_read_is_gone() {
    let house = House::locked();
    if let Ok(mut account) = house.account.lock() {
        *account = None;
    }
    let seen = Lock {
        account: "8c7a".to_owned(),
        name: None,
        administrator: false,
        at: FELL,
        until: FELL + HELD_FOR,
        standing: Standing::Seen,
        refused_since: None,
    };

    let locks = Locks::default().looked_at((1, FELL), Some(seen));
    let (locks, _) = house.pass(FELL + 5, locks).await;

    assert_eq!(stands(&locks), [Standing::Gone]);
}

/// The server says yes to a write and has the account as it was before.
#[tokio::test]
async fn a_hold_the_server_undid_is_taken_again_and_lifted_again() {
    let house = House::locked();
    if let Ok(mut undoes) = house.undoes.lock() {
        *undoes = 1;
    }
    let (locks, _) = house.pass(FELL + 5, Locks::default()).await;
    assert_eq!(house.of("IsDisabled"), json!(false));
    assert_eq!(house.of("AuthenticationProviderId"), json!(NOBODY));

    if let Ok(mut undoes) = house.undoes.lock() {
        *undoes = 1;
    }
    let (locks, _) = house.pass(FELL + HELD_FOR, locks).await;
    assert_eq!(house.of("AuthenticationProviderId"), json!(OWN));
    assert_eq!(house.of("LoginAttemptsBeforeLockout"), json!(5));
    let (locks, _) = house.pass(FELL + HELD_FOR + 10, locks).await;
    assert_eq!(stands(&locks), [Standing::Lifted]);
}
