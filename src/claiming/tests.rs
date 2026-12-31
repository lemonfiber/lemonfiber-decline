use std::sync::{LazyLock, Mutex};

use serde_json::{json, Value};

use super::{chosen, Chosen, Person, Recording, SignedIn};
use crate::formats::claim::{ChosenAt, Claims};
use crate::formats::decline::Invitation;
use crate::formats::TokenHash;
use crate::locking::Not;
use crate::media::{Account, By, Server, Silent};

static INTERIM: LazyLock<String> = LazyLock::new(|| letters('A', 'P'));
static CHOSEN: LazyLock<String> = LazyLock::new(|| letters('a', 'p'));

/// The characters from `first` to `last`: a password of a test, written out nowhere.
fn letters(first: char, last: char) -> String {
    (first..=last).collect()
}

/// What the media server does when it is asked to change a password.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    Made,
    MadeOnce,
    MadeThenShut,
    MadeUnanswered,
    Refused,
    RefusedThenGone,
    Garbled,
}

/// A media server holding one account, and a record of claims, both writing down in one list
/// what happened in which order.
struct House {
    account: Result<Option<Account>, Silent>,
    opens: String,
    change: Change,
    password: Mutex<String>,
    gone: Mutex<bool>,
    records: Mutex<usize>,
    /// How many sessions each look finds from the last on, nothing where the server ends every
    /// one itself.
    open: Mutex<Option<Vec<Result<usize, Not>>>>,
    /// How many passwords a session outlives that no look finds.
    hidden: Mutex<usize>,
    happened: Mutex<Vec<String>>,
}

impl House {
    fn invited() -> Self {
        Self {
            account: Ok(Some(Account {
                id: Some("8C-7A".to_owned()),
                name: Some("ana".to_owned()),
                signed_in_by: By::Own,
                last_in: None,
                seen: false,
                administrator: false,
                disabled: false,
                policy: json!({}),
            })),
            opens: "8c7a".to_owned(),
            change: Change::Made,
            password: Mutex::new(String::clone(&INTERIM)),
            gone: Mutex::new(false),
            records: Mutex::new(usize::MAX),
            open: Mutex::new(None),
            hidden: Mutex::new(0),
            happened: Mutex::new(Vec::new()),
        }
    }

    fn with(change: impl FnOnce(&mut Account)) -> Self {
        let mut house = Self::invited();
        if let Ok(Some(account)) = house.account.as_mut() {
            change(account);
        }
        house
    }

    fn note(&self, what: &str) {
        if let Ok(mut happened) = self.happened.lock() {
            happened.push(what.to_owned());
        }
    }

    fn happened(&self) -> Vec<String> {
        self.happened
            .lock()
            .map(|one| one.clone())
            .unwrap_or_default()
    }

    fn password(&self) -> String {
        self.password
            .lock()
            .map(|one| one.clone())
            .unwrap_or_default()
    }

    async fn choose_one(&self, password: &str, claims: Claims) -> (Chosen, Claims) {
        chosen(
            (1_500, ChosenAt::Page),
            &invitation(),
            (INTERIM.as_str(), password, 12),
            claims,
            self,
            self,
        )
        .await
    }
}

fn invitation() -> Invitation {
    Invitation {
        token: TokenHash::of("secret"),
        account: "8c7a".to_owned(),
        name: "Ana".to_owned(),
        issued: 1_000,
        lapses: 2_000,
        sealed: None,
        code: false,
        keep: false,
    }
}

fn put<T>(which: &Mutex<T>, to: T) {
    if let Ok(mut held) = which.lock() {
        *held = to;
    }
}

impl Server for House {
    fn logs_by_account(&self) -> bool {
        true
    }

    async fn account(&self, _id: &str) -> Result<Option<Account>, Silent> {
        self.account.clone()
    }

    async fn claimed_since(&self, _id: &str, _since: u64) -> Result<bool, Not> {
        Ok(false)
    }

    async fn disable(&self, _id: &str, _policy: Value) -> Result<(), Silent> {
        self.note("disabled");
        Ok(())
    }

    async fn remove(&self, _id: &str) -> Result<(), Silent> {
        self.note("removed");
        Ok(())
    }
}

impl Person for House {
    async fn sign_in(&self, name: &str, password: &str) -> Result<Option<SignedIn>, Not> {
        if self.gone.lock().is_ok_and(|gone| *gone) {
            return Err(Not::Answered);
        }
        self.note("signed in");
        Ok(
            (name == "ana" && password == self.password()).then(|| SignedIn {
                account: self.opens.clone(),
                token: "session".to_owned(),
            }),
        )
    }

    async fn choose(&self, _signed: &SignedIn, _current: &str, chosen: &str) -> Result<(), Not> {
        self.note("changed");
        let first = self.password() == *INTERIM;
        if let Ok(mut hidden) = self.hidden.lock() {
            *hidden = hidden.saturating_sub(1);
        }
        match self.change {
            Change::Made | Change::MadeOnce | Change::MadeUnanswered => {
                put(&self.password, chosen.to_owned())
            }
            Change::MadeThenShut => {
                put(&self.password, chosen.to_owned());
                put(&self.gone, true);
            }
            Change::RefusedThenGone => put(&self.gone, true),
            Change::Garbled => put(&self.password, "neither of the two".to_owned()),
            Change::Refused => {}
        }
        let made = match self.change {
            Change::Made | Change::MadeThenShut => true,
            Change::MadeOnce => first,
            _ => false,
        };
        if made {
            Ok(())
        } else {
            Err(Not::Answered)
        }
    }

    async fn sign_out(&self, _signed: SignedIn) -> Result<(), Not> {
        self.note("signed out");
        Ok(())
    }

    fn leaves_sessions(&self) -> bool {
        self.open.lock().is_ok_and(|open| open.is_some())
    }

    async fn sessions(&self, account: &str) -> Result<usize, Not> {
        self.note(&format!("looked at {account}"));
        let mut open = self.open.lock().map_err(|_| Not::Answered)?;
        open.as_mut().and_then(Vec::pop).unwrap_or(Ok(0))
    }

    async fn let_in(&self, account: &str) -> Result<(), Not> {
        self.note(&format!("let in {account}"));
        Ok(())
    }
}

impl Recording for House {
    async fn record(&self, claims: &Claims) -> bool {
        let Ok(mut left) = self.records.lock() else {
            return false;
        };
        if *left == 0 {
            return false;
        }
        *left -= 1;
        self.note(match claims.claims.last() {
            None => "recorded nothing",
            Some(claim) if claim.finished => "recorded finished",
            Some(_) => "recorded begun",
        });
        true
    }
}

mod sessions;

fn finished(claims: &Claims) -> Option<bool> {
    claims.of(&TokenHash::of("secret")).map(|one| one.finished)
}

#[tokio::test]
async fn a_claim_is_recorded_before_the_account_is_touched_and_made_as_the_person() {
    let house = House::invited();

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!(came, Chosen::Claimed);
    assert_eq!(house.password(), *CHOSEN);
    assert_eq!(finished(&claims), Some(true));
    assert_eq!(
        house.happened(),
        [
            "recorded begun",
            "signed in",
            "changed",
            "signed out",
            "recorded finished"
        ]
    );
}

#[tokio::test]
async fn a_second_claim_is_used_already_and_asks_the_media_server_nothing() {
    for change in [Change::Made, Change::RefusedThenGone] {
        let house = House {
            change,
            ..House::invited()
        };
        let (_, claims) = house.choose_one(&CHOSEN, Claims::default()).await;
        let before = house.happened();

        let (came, after) = house.choose_one(&letters('c', 'r'), claims.clone()).await;

        assert_eq!((came, after), (Chosen::Used, claims));
        assert_eq!(house.happened(), before);
    }
}

#[tokio::test]
async fn a_password_shorter_than_twelve_characters_changes_nothing() {
    let house = House::invited();

    let (short, _) = house
        .choose_one(&letters('a', 'k'), Claims::default())
        .await;
    assert_eq!(short, Chosen::TooShort(12));
    assert!(house.happened().is_empty());

    let (wide, _) = house
        .choose_one(&letters('à', 'ë'), Claims::default())
        .await;
    assert_eq!(wide, Chosen::Claimed);
}

#[tokio::test]
async fn an_account_that_cannot_be_claimed_is_neither_signed_in_to_nor_recorded() {
    let gone = House {
        account: Ok(None),
        ..House::invited()
    };
    let silent = House {
        account: Err(Silent),
        ..House::invited()
    };
    for (house, why) in [
        (gone, Chosen::NotOpen),
        (silent, Chosen::Unchanged),
        (House::with(|one| one.administrator = true), Chosen::NotOpen),
        (House::with(|one| one.disabled = true), Chosen::NotOpen),
        (
            House::with(|one| one.signed_in_by = By::Another),
            Chosen::NotOpen,
        ),
        (
            House::with(|one| one.signed_in_by = By::Nobody),
            Chosen::NotOpen,
        ),
        (
            House::with(|one| one.id = Some("ffff".to_owned())),
            Chosen::NotOpen,
        ),
        (House::with(|one| one.id = None), Chosen::NotOpen),
        (House::with(|one| one.name = None), Chosen::Unchanged),
    ] {
        let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

        assert_eq!((came, finished(&claims)), (why, None));
        assert!(house.happened().is_empty());
    }
}

#[tokio::test]
async fn nothing_is_changed_where_the_claim_cannot_be_recorded_first() {
    let house = House::invited();
    put(&house.records, 0);

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!((came, finished(&claims)), (Chosen::Unchanged, None));
    assert_eq!(house.password(), *INTERIM);
    assert!(house.happened().is_empty());
}

#[tokio::test]
async fn an_account_whose_password_is_another_by_now_was_used_already_and_stays_as_it_is() {
    let house = House::invited();
    put(&house.password, "somebody was first".to_owned());

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!((came, finished(&claims)), (Chosen::Used, None));
    assert_eq!(house.password(), "somebody was first");
}

#[tokio::test]
async fn a_server_that_does_not_let_the_person_in_leaves_the_invitation_open() {
    let house = House::invited();
    put(&house.gone, true);

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;
    assert_eq!((came, finished(&claims)), (Chosen::Unchanged, None));

    put(&house.gone, false);
    let (came, _) = house.choose_one(&CHOSEN, claims).await;
    assert_eq!(came, Chosen::Claimed);
}

#[tokio::test]
async fn a_name_that_opens_another_account_changes_nothing_there() {
    let house = House {
        opens: "ffff".to_owned(),
        ..House::invited()
    };

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!((came, finished(&claims)), (Chosen::NotOpen, None));
    assert_eq!(house.password(), *INTERIM);
    assert!(!house.happened().contains(&"changed".to_owned()));
    assert!(house.happened().contains(&"signed out".to_owned()));
}

#[tokio::test]
async fn a_change_the_server_did_not_answer_is_looked_into_and_never_guessed() {
    for (change, came, stands, password) in [
        (
            Change::MadeUnanswered,
            Chosen::Claimed,
            Some(true),
            CHOSEN.as_str(),
        ),
        (Change::Refused, Chosen::Unchanged, None, INTERIM.as_str()),
        (
            Change::RefusedThenGone,
            Chosen::Used,
            Some(false),
            INTERIM.as_str(),
        ),
        (
            Change::Garbled,
            Chosen::Used,
            Some(false),
            "neither of the two",
        ),
    ] {
        let house = House {
            change,
            ..House::invited()
        };

        let (said, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

        assert_eq!((said, finished(&claims)), (came, stands));
        assert_eq!(house.password(), password);
    }
}

#[tokio::test]
async fn a_claim_that_took_is_said_to_have_where_only_its_end_could_not_be_recorded() {
    let house = House::invited();
    put(&house.records, 1);

    let (came, _) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!(came, Chosen::Claimed);
    assert_eq!(house.password(), *CHOSEN);
}

#[tokio::test]
async fn a_begun_claim_that_cannot_be_taken_back_stands() {
    let house = House {
        change: Change::Refused,
        ..House::invited()
    };
    put(&house.records, 1);

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!((came, finished(&claims)), (Chosen::Used, Some(false)));
}
