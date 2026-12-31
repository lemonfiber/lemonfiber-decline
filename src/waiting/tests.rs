use std::sync::Mutex;

use serde_json::{json, Value};

use super::{passed, Known, Noting};
use crate::formats::claim::{ChosenAt, Claim, Claims};
use crate::formats::decline::{
    Invitation, Lapse, Lapses, Left, Outcome, Refusal, Refusals, Table, LEAST,
};
use crate::formats::lock::{Lock, Locks, SetAside, Standing};
use crate::formats::server::Dialect;
use crate::formats::waiting::{Before, Waiting};
use crate::formats::TokenHash;
use crate::locking::{Entry, Locking, Not, Short, NOBODY};
use crate::media::{Account, By, Server, Silent};
use crate::policy::{ALLOWED, ANY_NUMBER, DISABLED, PROVIDER};

mod numbers;
mod settling;

const OWN: &str = "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider";
const ISSUED: u64 = 1_000;
const NOW: u64 = 1_500;

/// A media server holding one account whose policy it takes as written, and the record of
/// waiting accounts beside it, both remembering in one list what happened in which order.
struct House {
    policy: Mutex<Option<Value>>,
    administrator: bool,
    last_in: Option<u64>,
    moved: Result<bool, Not>,
    asked: Mutex<usize>,
    reading: Mutex<Result<(), Not>>,
    writing: Mutex<Result<(), Not>>,
    noting: Mutex<usize>,
    happened: Mutex<Vec<String>>,
}

fn put<T>(place: &Mutex<T>, value: T) {
    if let Ok(mut held) = place.lock() {
        *held = value;
    }
}

impl House {
    fn invited() -> Self {
        Self {
            policy: Mutex::new(Some(json!({PROVIDER: OWN, ALLOWED: 5, DISABLED: false}))),
            administrator: false,
            last_in: None,
            moved: Ok(false),
            asked: Mutex::new(0),
            reading: Mutex::new(Ok(())),
            writing: Mutex::new(Ok(())),
            noting: Mutex::new(usize::MAX),
            happened: Mutex::new(Vec::new()),
        }
    }

    /// The same, somebody having signed in with its code.
    fn code_used() -> Self {
        Self {
            last_in: Some(1_400),
            ..Self::invited()
        }
    }

    fn happens(&self, what: String) {
        if let Ok(mut happened) = self.happened.lock() {
            happened.push(what);
        }
    }

    /// What happened since this was last asked.
    fn happened(&self) -> Vec<String> {
        self.happened
            .lock()
            .map(|mut one| std::mem::take(&mut *one))
            .unwrap_or_default()
    }

    fn field(&self, field: &str) -> Option<Value> {
        self.policy.lock().ok()?.as_ref()?.get(field).cloned()
    }

    fn set(&self, field: &str, value: Value) {
        if let Ok(mut policy) = self.policy.lock() {
            if let Some(fields) = policy.as_mut().and_then(Value::as_object_mut) {
                fields.insert(field.to_owned(), value);
            }
        }
    }

    async fn look(&self, books: &Books, waiting: Waiting) -> (Waiting, Result<(), Short>) {
        self.look_at(books, waiting, Dialect::Jellyfin).await
    }

    async fn look_at(
        &self,
        books: &Books,
        waiting: Waiting,
        dialect: Dialect,
    ) -> (Waiting, Result<(), Short>) {
        self.look_when((NOW, dialect), books, waiting).await
    }

    async fn look_later(
        &self,
        after: u64,
        books: &Books,
        waiting: Waiting,
    ) -> (Waiting, Result<(), Short>) {
        self.look_when((NOW + after, Dialect::Jellyfin), books, waiting)
            .await
    }

    async fn look_when(
        &self,
        (now, dialect): (u64, Dialect),
        books: &Books,
        waiting: Waiting,
    ) -> (Waiting, Result<(), Short>) {
        let known = Known {
            table: &books.table,
            refusals: &books.refusals,
            lapses: (!books.lapses_unread).then_some(&books.lapses),
            claims: &books.claims,
            locks: &books.locks,
        };
        passed(now, &known, waiting, (self, dialect), self).await
    }
}

fn answer(kept: &Mutex<Result<(), Not>>) -> Result<(), Not> {
    kept.lock().map_or(Err(Not::Answered), |one| *one)
}

impl Locking for House {
    async fn locked_since(&self, _since: u64) -> Result<Vec<Result<Entry, Option<u64>>>, Not> {
        Err(Not::Given)
    }

    async fn account_of(&self, _id: &str) -> Result<Option<Account>, Not> {
        answer(&self.reading)?;
        let policy = self.policy.lock().ok().and_then(|one| one.clone());
        Ok(policy.map(|policy| Account {
            id: Some("KNOWN".to_owned()),
            name: Some("ana".to_owned()),
            signed_in_by: policy
                .get(PROVIDER)
                .and_then(Value::as_str)
                .map_or(By::Own, By::named),
            last_in: self.last_in,
            seen: self.last_in.is_some(),
            administrator: self.administrator,
            disabled: policy.get(DISABLED) == Some(&json!(true)),
            policy,
        }))
    }

    async fn shut(&self) -> Result<Vec<Account>, Not> {
        Err(Not::Given)
    }

    async fn rewrite(&self, _id: &str, policy: Value) -> Result<(), Not> {
        answer(&self.writing)?;
        let by = policy.get(PROVIDER).and_then(Value::as_str);
        let by = if by == Some(NOBODY) { "nobody" } else { "own" };
        let allowed = policy.get(ALLOWED).unwrap_or(&Value::Null);
        self.happens(format!("write {allowed} {by}"));
        put(&self.policy, Some(policy));
        Ok(())
    }
}

impl Server for House {
    fn logs_by_account(&self) -> bool {
        true
    }

    async fn account(&self, _id: &str) -> Result<Option<Account>, Silent> {
        Err(Silent)
    }

    async fn claimed_since(&self, _id: &str, _since: u64) -> Result<bool, Not> {
        if let Ok(mut asked) = self.asked.lock() {
            *asked += 1;
        }
        self.moved
    }

    async fn disable(&self, _id: &str, _policy: Value) -> Result<(), Silent> {
        Err(Silent)
    }

    async fn remove(&self, _id: &str) -> Result<(), Silent> {
        Err(Silent)
    }
}

impl Noting for House {
    async fn note(&self, waiting: &Waiting) -> bool {
        let left = self.noting.lock().map_or(0, |mut left| {
            let now = *left;
            *left = now.saturating_sub(1);
            now
        });
        if left > 0 {
            let ended = waiting.kept.iter().any(|wait| wait.ended.is_some());
            let ended = if ended { " ended" } else { "" };
            self.happens(format!("note {}{ended}", waiting.kept.len()));
        }
        left > 0
    }
}

/// What is on record beside the waiting accounts.
#[derive(Default)]
struct Books {
    table: Table,
    refusals: Refusals,
    lapses: Lapses,
    lapses_unread: bool,
    claims: Claims,
    locks: Locks,
}

fn invitation(secret: &str, code: bool) -> Invitation {
    Invitation {
        token: TokenHash::of(secret),
        account: "known".to_owned(),
        name: "Ana".to_owned(),
        issued: ISSUED,
        lapses: 9_000,
        sealed: Some("sealed".to_owned()),
        code,
        keep: false,
    }
}

impl Books {
    fn offering(code: bool) -> Self {
        Self {
            table: Table::of(LEAST, vec![invitation("secret", code)]),
            ..Self::default()
        }
    }

    fn claimed(mut self) -> Self {
        self.claims = self.claims.with(Claim {
            token: TokenHash::of("secret"),
            account: "known".to_owned(),
            name: "Ana".to_owned(),
            at: NOW,
            by: ChosenAt::Page,
            finished: true,
        });
        self
    }

    fn begun(self) -> Self {
        let mut books = self.claimed();
        for claim in &mut books.claims.claims {
            claim.finished = false;
        }
        books
    }

    fn declined(mut self) -> Self {
        self.refusals = self.refusals.with(Refusal {
            token: TokenHash::of("secret"),
            account: "known".to_owned(),
            at: NOW,
        });
        self
    }

    fn lapsed(mut self, outcome: Outcome) -> Self {
        self.lapses = self.lapses.with(Lapse {
            token: TokenHash::of("secret"),
            account: "known".to_owned(),
            name: "Ana".to_owned(),
            issued: ISSUED,
            at: NOW,
            outcome,
        });
        self
    }
}

#[tokio::test]
async fn wrong_passwords_lock_nothing_while_the_invitation_is_open_and_do_again_after_a_claim() {
    let house = House::invited();
    let books = Books::offering(false);

    let (waiting, ended) = house.look(&books, Waiting::default()).await;
    assert_eq!(ended, Ok(()));
    assert_eq!(house.happened(), ["note 1", "write -1 own", "note 1"]);

    let (waiting, _) = house.look(&books, waiting).await;
    assert!(house.happened().is_empty());

    let (waiting, _) = house.look(&books.claimed(), waiting).await;
    assert_eq!(house.happened(), ["write 5 own", "note 0"]);
    assert!(waiting.kept.is_empty());
}

#[tokio::test]
async fn a_code_stops_opening_the_account_once_somebody_signed_in_with_it() {
    let mut house = House::invited();
    let books = Books::offering(true);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    let _ = house.happened();
    let (waiting, _) = house.look(&books, waiting).await;
    assert!(house.happened().is_empty());

    house.last_in = Some(1_400);
    let (waiting, _) = house.look(&books, waiting).await;
    assert_eq!(house.happened(), ["note 1 ended", "write -1 nobody"]);
    assert_eq!(waiting.used.first().map(|used| used.at), Some(1_400));

    let (waiting, _) = house.look(&books, waiting).await;
    assert!(house.happened().is_empty());

    let (waiting, _) = house.look(&books.claimed(), waiting).await;
    assert_eq!(house.happened(), ["write 5 own", "note 0"]);
    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));
    assert!(waiting.was_used(&TokenHash::of("secret")));
}

/// Where nothing was read before the code was told, a sign-in from before the invitation is
/// nobody using it, and one the server gives no readable moment for is taken as one just now.
#[tokio::test]
async fn only_a_sign_in_from_before_the_invitation_uses_no_code() {
    for (last_in, used) in [
        (ISSUED - 1, None),
        (ISSUED, Some(ISSUED)),
        (u64::MAX, Some(NOW)),
    ] {
        let house = House {
            last_in: Some(last_in),
            ..House::invited()
        };

        let (waiting, _) = house.look(&Books::offering(true), Waiting::default()).await;

        assert_eq!(waiting.used.first().map(|used| used.at), used);
    }
}

/// What was read before the code was told decides, whatever either clock says.
#[tokio::test]
async fn any_moment_but_the_one_read_before_the_code_was_told_uses_it() {
    for (read, last_in, uses) in [
        (None, ISSUED - 500, 1),
        (Some(ISSUED - 500), ISSUED - 500, 0),
        (Some(ISSUED + 50), ISSUED + 50, 0),
    ] {
        let house = House {
            last_in: Some(last_in),
            ..House::invited()
        };
        let told = Waiting::default().told(Before {
            token: TokenHash::of("secret"),
            last_in: read,
            at: ISSUED,
        });

        let (waiting, _) = house.look(&Books::offering(true), told).await;

        assert_eq!(waiting.used.len(), uses, "{read:?}");
    }
}

/// Each write can be the last before a stop: what is on record then is finished.
#[tokio::test]
async fn a_look_cut_off_at_any_step_is_finished_by_the_next() {
    let books = Books::offering(true);
    for steps in 0..4 {
        let house = House::code_used();
        put(&house.noting, steps);
        let (kept, ended) = house.look(&books, Waiting::default()).await;
        assert_eq!(ended.is_err(), steps < 3, "{steps}");
        assert_eq!(kept.kept.len(), steps.min(1), "{steps}");

        put(&house.noting, usize::MAX);
        let (waiting, ended) = house.look(&books, kept).await;

        assert_eq!(ended, Ok(()));
        assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)), "{steps}");
        assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)), "{steps}");
        assert_eq!(waiting.kept.first().and_then(|wait| wait.allowed), Some(5));
        let provider = waiting.ended("known").and_then(|one| one.provider.clone());
        assert_eq!(provider.as_deref(), Some(OWN), "{steps}");
    }
}

/// A claim that came to nothing leaves the account open again for a moment.
#[tokio::test]
async fn a_code_that_ended_is_ended_again_where_something_gave_it_back() {
    let house = House::code_used();
    let books = Books::offering(true);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    house.set(PROVIDER, json!(OWN));
    let _ = house.happened();

    let _ = house.look(&books, waiting).await;

    assert_eq!(house.happened(), ["write -1 nobody"]);
}

#[tokio::test]
async fn a_password_set_at_the_media_server_itself_is_no_code() {
    let house = House {
        moved: Ok(true),
        ..House::code_used()
    };

    let (waiting, _) = house.look(&Books::offering(true), Waiting::default()).await;

    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));
    assert!(waiting.used.is_empty());
    let _ = house.happened();
    put(&house.reading, Err(Not::Answered));
    let (waiting, ended) = house.look(&Books::offering(true), waiting).await;
    assert_eq!(ended, Ok(()));
    put(&house.reading, Ok(()));

    let taken_up = Books::offering(true).lapsed(Outcome::Left(Left::Claimed));
    let (waiting, _) = house.look(&taken_up, waiting).await;
    assert_eq!(house.field(ALLOWED), Some(json!(5)));
    assert!(waiting.kept.is_empty());
}

#[tokio::test]
async fn a_code_is_ended_also_where_the_log_does_not_say_who_set_a_password() {
    for (moved, ends, by) in [
        (Not::Given, Ok(()), NOBODY),
        (Not::Answered, Err(Short::Silent), OWN),
    ] {
        let house = House {
            moved: Err(moved),
            ..House::code_used()
        };

        let (_, ended) = house.look(&Books::offering(true), Waiting::default()).await;

        assert_eq!(ended, ends);
        assert_eq!(house.field(PROVIDER), Some(json!(by)));
    }
}

/// Declined, taken back or replaced by nothing, a code that ended opens the account no more,
/// and wrong passwords cannot end the session it opened.
#[tokio::test]
async fn a_code_that_ended_opens_the_account_no_more_after_the_invitation() {
    let ends = [
        Books::offering(true).declined(),
        Books::offering(true).lapsed(Outcome::SwitchedOff),
        Books::offering(true).lapsed(Outcome::Left(Left::Claimed)),
        Books::default(),
    ];
    for books in ends {
        let house = House::code_used();
        let (waiting, _) = house.look(&Books::offering(true), Waiting::default()).await;

        let (waiting, _) = house.look(&books, waiting).await;

        assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)));
        assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
        assert!(waiting.kept.is_empty() && waiting.explains("KNOWN"));
    }
}

#[tokio::test]
async fn an_invitation_that_ended_with_no_code_used_gives_the_number_back() {
    for books in [
        Books::offering(true).declined(),
        Books::offering(true).lapsed(Outcome::SwitchedOff),
        Books::default(),
    ] {
        let house = House::invited();
        let (waiting, _) = house.look(&Books::offering(true), Waiting::default()).await;

        let (waiting, _) = house.look(&books, waiting).await;

        assert_eq!(house.field(ALLOWED), Some(json!(5)));
        assert!(waiting.kept.is_empty() && !waiting.explains("known"));
    }
}

#[tokio::test]
async fn an_account_offered_again_keeps_the_number_it_had_before_the_first() {
    let house = House::invited();
    house.set(ALLOWED, json!(8));
    let (waiting, _) = house
        .look(&Books::offering(false), Waiting::default())
        .await;
    let again = Books {
        table: Table::of(LEAST, vec![invitation("another", false)]),
        ..Books::default()
    };

    let (waiting, _) = house.look(&again, waiting).await;

    assert_eq!(house.field(ALLOWED), Some(json!(ANY_NUMBER)));
    let kept = waiting.kept.first();
    assert_eq!(kept.map(|wait| wait.allowed), Some(Some(8)));
    let token = kept.map(|wait| wait.token.clone());
    assert_eq!(token, Some(TokenHash::of("another")));
}

#[tokio::test]
async fn an_account_that_is_not_an_invited_persons_is_never_written() {
    let written = |field: &str, value: Value| {
        let house = House::code_used();
        house.set(field, value);
        house
    };
    let gone = House::code_used();
    put(&gone.policy, None);
    let runs = House {
        administrator: true,
        ..House::code_used()
    };
    for house in [
        written(DISABLED, json!(true)),
        written(PROVIDER, json!("Ldap")),
        written(PROVIDER, json!(NOBODY)),
        gone,
        runs,
    ] {
        let (waiting, ended) = house.look(&Books::offering(true), Waiting::default()).await;

        assert_eq!(ended, Ok(()));
        assert!(house.happened().is_empty());
        assert!(waiting.kept.is_empty());
    }
}

/// Somebody can switch an account off, or let another provider sign it in, while it waits.
#[tokio::test]
async fn an_account_switched_off_or_moved_while_it_waits_is_left_alone() {
    for (field, value) in [(DISABLED, json!(true)), (PROVIDER, json!("Ldap"))] {
        let mut house = House::invited();
        let books = Books::offering(true);
        let (waiting, _) = house.look(&books, Waiting::default()).await;
        house.set(field, value);
        house.last_in = Some(1_400);
        let _ = house.happened();

        let (waiting, _) = house.look(&books, waiting).await;

        assert!(house.happened().is_empty(), "{field}");
        assert!(waiting.used.is_empty(), "{field}");
    }
}

#[tokio::test]
async fn a_server_that_refuses_one_account_is_asked_again_and_one_that_is_silent_ends_the_look() {
    for (not, short) in [
        (Not::Given, None),
        (Not::Answered, Some(Short::Silent)),
        (Not::Keyed, Some(Short::Keyless)),
    ] {
        let books = Books::offering(false);
        let house = House::invited();
        put(&house.reading, Err(not));
        let (_, ended) = house.look(&books, Waiting::default()).await;
        assert_eq!(ended.err(), short);

        put(&house.reading, Ok(()));
        put(&house.writing, Err(not));
        let (waiting, ended) = house.look(&books, Waiting::default()).await;
        assert_eq!(ended.err(), short);
        assert_eq!(waiting.kept.first().map(|wait| wait.opened), Some(false));

        put(&house.writing, Ok(()));
        let (waiting, _) = house.look(&books, waiting).await;
        let claimed = Books::offering(false).claimed();
        put(&house.writing, Err(not));
        let (waiting, ended) = house.look(&claimed, waiting).await;
        assert_eq!((ended.err(), waiting.kept.len()), (short, 1));
        put(&house.reading, Err(not));
        let (waiting, ended) = house.look(&claimed, waiting).await;
        assert_eq!((ended.err(), waiting.kept.len()), (short, 1));
    }
}

#[tokio::test]
async fn an_account_the_server_does_not_know_waits_on_unless_it_was_removed_or_long_ago() {
    let removed = Books::offering(false).lapsed(Outcome::Removed);
    for (books, since, waits) in [
        (Books::offering(false).claimed(), NOW, 1),
        (removed, NOW, 0),
        (Books::offering(false).claimed(), 0, 0),
    ] {
        let house = House::invited();
        let (mut waiting, _) = house
            .look(&Books::offering(false), Waiting::default())
            .await;
        put(&house.policy, None);
        let age = if since == NOW { 0 } else { 31 * 24 * 60 * 60 };

        for wait in &mut waiting.kept {
            wait.since = NOW;
        }
        let (waiting, ended) = house.look_later(age, &books, waiting).await;

        assert_eq!((ended, waiting.kept.len()), (Ok(()), waits));
    }
}

/// Which invitations were already taken back is not known, so an account one of them left to
/// its person is not opened to any number of wrong passwords again.
#[tokio::test]
async fn nothing_past_its_window_begins_to_wait_while_the_lapses_cannot_be_read() {
    let house = House::invited();
    let mut books = Books::offering(true);
    books.lapses_unread = true;
    for invitation in &mut books.table.invitations {
        invitation.lapses = NOW - 1;
    }

    let (waiting, ended) = house.look(&books, Waiting::default()).await;
    assert_eq!((ended, waiting.kept.len()), (Ok(()), 0));
    assert!(house.happened().is_empty());

    books.lapses_unread = false;
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    assert_eq!(waiting.kept.len(), 1);
}

/// A hold for wrong passwords kept the account from waiting, and the claim that lifted it was
/// cut off: the code it may have left in place ends all the same.
#[tokio::test]
async fn a_code_ends_where_a_claim_was_cut_off_that_had_lifted_a_hold() {
    let house = House::invited();
    let mut books = Books::offering(true).begun();
    books.locks = books.locks.looked_at(
        (1, NOW),
        Some(Lock {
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
        }),
    );

    let (waiting, _) = house.look(&books, Waiting::default()).await;

    assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)));
    assert!(waiting.ended("known").is_some());
}

/// The password somebody chose took and the answer was lost. The code that had ended before is
/// no reason to keep them out.
#[tokio::test]
async fn a_claim_cut_off_that_did_take_gives_the_account_back() {
    let mut house = House::code_used();
    let (waiting, _) = house.look(&Books::offering(true), Waiting::default()).await;
    assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)));
    house.moved = Ok(true);
    let begun = Books::offering(true).begun();

    put(&house.writing, Err(Not::Given));
    let (waiting, _) = house.look(&begun, waiting).await;
    assert!(waiting.ended("known").is_some());
    put(&house.writing, Ok(()));

    let (given_back, _) = house.look(&begun, waiting.clone()).await;
    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));
    let (waiting, _) = house.look(&begun, waiting).await;
    assert_eq!(waiting, given_back);
    let _ = house.happened();
    let (waiting, _) = house.look(&begun, waiting).await;
    assert_eq!(house.happened(), Vec::<String>::new());

    let lapsed = begun.lapsed(Outcome::Left(Left::Claimed));
    let (waiting, _) = house.look(&lapsed, waiting).await;
    assert_eq!(house.field(ALLOWED), Some(json!(5)));
    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));
    assert!(waiting.kept.is_empty());
}

/// Emby has no number of wrong passwords by account, so an invitation without a code asks it
/// nothing, and a code ends by the moment the account was locked.
#[tokio::test]
async fn on_emby_a_code_is_ended_and_nothing_else_written() {
    let house = House::code_used();
    let look = async |books: &Books, waiting| house.look_at(books, waiting, Dialect::Emby).await.0;

    let waiting = look(&Books::offering(false), Waiting::default()).await;
    assert!(waiting.kept.is_empty() && house.happened().is_empty());

    let waiting = look(&Books::offering(true), waiting).await;
    let far = json!(4_000_000_000_000_i64);
    assert_eq!(house.field("LockedOutDate"), Some(far));
    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));

    let waiting = look(&Books::offering(true).claimed(), waiting).await;
    assert_eq!(house.field("LockedOutDate"), Some(json!(0)));
    assert!(waiting.kept.is_empty());
}

/// Whether the password somebody began to choose took is not known, so the code may still open
/// the account: it ends, used or not, and stays ended.
#[tokio::test]
async fn a_claim_cut_off_never_leaves_a_code_working() {
    for (house, used) in [(House::code_used(), 1), (House::invited(), 0)] {
        let (waiting, _) = house.look(&Books::offering(true), Waiting::default()).await;
        house.set(PROVIDER, json!(OWN));

        let begun = Books::offering(true).begun();
        let (waiting, _) = house.look(&begun, waiting).await;
        assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)));
        assert_eq!(waiting.used.len(), used);

        let lapsed = begun.lapsed(Outcome::Left(Left::Claimed));
        let (waiting, _) = house.look(&lapsed, waiting).await;
        assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)));
        assert!(waiting.kept.is_empty());
    }
}

/// The invitation stays open, so wrong passwords lock nothing until it is over.
#[tokio::test]
async fn a_claim_cut_off_with_no_code_gives_the_number_back_once_its_invitation_is_over() {
    let house = House::invited();
    let books = Books::offering(false);
    let (waiting, _) = house.look(&books, Waiting::default()).await;

    let begun = books.begun();
    let (waiting, _) = house.look(&begun, waiting).await;
    assert_eq!(house.field(ALLOWED), Some(json!(-1)));

    let lapsed = begun.lapsed(Outcome::Left(Left::Claimed));
    let (waiting, _) = house.look(&lapsed, waiting).await;

    assert_eq!(house.field(ALLOWED), Some(json!(5)));
    assert!(waiting.kept.is_empty());
}

/// A sign-in of this service itself, made for a claim that came to nothing, uses no code.
#[tokio::test]
async fn a_sign_in_of_the_services_own_uses_no_code() {
    let mut house = House::invited();
    let books = Books::offering(true);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    house.last_in = Some(1_400);

    let ours = waiting.entered(&TokenHash::of("secret"), Some(1_400));
    let (waiting, _) = house.look(&books, ours).await;
    assert!(waiting.used.is_empty());

    house.last_in = Some(1_401);
    let (waiting, _) = house.look(&books, waiting).await;
    assert_eq!(waiting.used.first().map(|used| used.at), Some(1_401));
}

/// A look between the core making an account ready again and handing the new invitation over
/// shuts it once more. The new invitation opens it.
#[tokio::test]
async fn an_account_shut_under_an_earlier_invitation_is_opened_for_the_next() {
    let house = House::code_used();
    let (waiting, _) = house.look(&Books::offering(true), Waiting::default()).await;
    assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)));
    let again = Books {
        table: Table::of(LEAST, vec![invitation("another", false)]),
        ..Books::default()
    };

    put(&house.writing, Err(Not::Given));
    let (waiting, _) = house.look(&again, waiting).await;
    put(&house.writing, Ok(()));
    assert!(waiting.of(&TokenHash::of("another")).is_none());

    let mut lost = waiting.clone();
    for wait in &mut lost.kept {
        if let Some(ended) = wait.ended.as_mut() {
            ended.provider = None;
        }
    }
    let (lost, _) = house.look(&again, lost).await;
    assert!(lost.of(&TokenHash::of("another")).is_none());

    let (waiting, _) = house.look(&again, waiting).await;
    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));
    let kept = waiting.of(&TokenHash::of("another"));
    assert_eq!(
        kept.map(|wait| (wait.allowed, wait.opened)),
        Some((Some(5), true))
    );
}

/// This service writes no administrator's account but to lift a lock, so one made an
/// administrator while its invitation was open keeps what it has until it is none.
#[tokio::test]
async fn an_account_made_an_administrator_meanwhile_is_not_written() {
    let mut house = House::invited();
    let books = Books::offering(false);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    house.administrator = true;

    let (waiting, _) = house.look(&books.claimed(), waiting).await;
    assert_eq!(house.field(ALLOWED), Some(json!(-1)));
    assert_eq!(waiting.kept.len(), 1);

    house.administrator = false;
    let (waiting, _) = house.look(&Books::offering(false).claimed(), waiting).await;
    assert_eq!(house.field(ALLOWED), Some(json!(5)));
    assert!(waiting.kept.is_empty());
}

/// Whether a password took that was being chosen is asked once: the server's whole log since
/// the invitation is read for it.
#[tokio::test]
async fn whether_a_cut_off_claim_took_is_asked_once_where_it_did_not() {
    let house = House::code_used();
    let (waiting, _) = house.look(&Books::offering(true), Waiting::default()).await;
    put(&house.asked, 0);
    let begun = Books::offering(true).begun();

    let (waiting, _) = house.look(&begun, waiting).await;
    let (waiting, _) = house.look(&begun, waiting).await;
    let (_, ended) = house.look(&begun, waiting).await;

    assert_eq!(ended, Ok(()));
    assert_eq!(house.asked.lock().map(|asked| *asked).ok(), Some(1));
    assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)));
}

/// The code is used after the clock was set back, so the sign-in is dated before the
/// invitation was made. It ends the code all the same.
#[tokio::test]
async fn a_code_used_while_the_clock_was_set_back_ends() {
    let mut house = House::invited();
    house.last_in = Some(ISSUED - 10);
    let books = Books::offering(true);
    let (waiting, _) = house.look(&books, Waiting::default()).await;
    let (waiting, _) = house.look(&books, waiting).await;
    assert!(waiting.used.is_empty());

    house.last_in = Some(ISSUED - 500);
    let (waiting, _) = house.look(&books, waiting).await;

    assert_eq!(waiting.used.len(), 1);
    assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)));
}

/// The media server would not say for once, so it is asked again.
#[tokio::test]
async fn whether_a_cut_off_claim_took_is_asked_again_where_the_server_would_not_say() {
    let mut house = House::code_used();
    let (waiting, _) = house.look(&Books::offering(true), Waiting::default()).await;
    let begun = Books::offering(true).begun();
    house.moved = Err(Not::Given);
    let (waiting, ended) = house.look(&begun, waiting).await;
    assert_eq!(ended, Ok(()));
    assert_eq!(house.field(PROVIDER), Some(json!(NOBODY)));

    house.moved = Ok(true);
    let _ = house.look(&begun, waiting).await;

    assert_eq!(house.field(PROVIDER), Some(json!(OWN)));
}
