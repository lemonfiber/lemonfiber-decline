use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use super::{chosen, Chosen, Others, Person, Recording, SignedIn};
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
    MadeUnanswered,
    Refused,
    /// It is not made, and no answer comes.
    Lost,
    RefusedThenGone,
    Garbled,
}

/// What comes of switching the account off or on.
#[derive(Clone, Copy, PartialEq)]
enum Switch {
    /// It is not done, and that is said.
    Refused,
    /// It is not done, and no answer comes.
    Lost,
    /// It is done, and no answer comes.
    Unanswered,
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
    /// Whether a session from before outlives a new password, and ends with the account alone.
    leaves: bool,
    /// How many sessions from before are open.
    open: Mutex<usize>,
    /// What each switching of the account comes to, from the last on, and `Ok` after them.
    switches: Mutex<Vec<Switch>>,
    /// Whether the account is switched off.
    off: Mutex<bool>,
    /// How many times the account can be read until the server answers no more, none where it goes
    /// on.
    answers_for: Mutex<Option<usize>>,
    /// How many times a quiet device puts the old password back right after it changed.
    undone: Mutex<usize>,
    /// The sign-in before which one does so late, counted from the first.
    late: Mutex<usize>,
    /// How many wrong passwords are left until the server locks the account.
    patience: Mutex<usize>,
    /// Whether the password from before opens the account beside the one that was set.
    both: bool,
    /// Whether somebody's wrong passwords keep the account locked from the change on.
    besieged: bool,
    /// How long the server takes over each sign-in.
    slow: Duration,
    /// How many times the account can be read until no password opens it.
    opens_for: Mutex<usize>,
    happened: Mutex<Vec<String>>,
    /// How many times the accounts of the others were looked after.
    others: Mutex<usize>,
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
            leaves: false,
            open: Mutex::new(0),
            switches: Mutex::new(Vec::new()),
            off: Mutex::new(false),
            answers_for: Mutex::new(None),
            undone: Mutex::new(0),
            late: Mutex::new(0),
            patience: Mutex::new(usize::MAX),
            both: false,
            besieged: false,
            slow: Duration::ZERO,
            opens_for: Mutex::new(usize::MAX),
            happened: Mutex::new(Vec::new()),
            others: Mutex::new(0),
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
        self.choose_at(1_500, password, claims).await
    }

    async fn choose_at(&self, at: u64, password: &str, claims: Claims) -> (Chosen, Claims) {
        let (came, claims, _) = chosen(
            (at, ChosenAt::Page),
            &invitation(),
            (INTERIM.as_str(), password, 12),
            claims,
            self,
            self,
        )
        .await;
        (came, claims)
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
        if let Ok(mut left) = self.answers_for.lock() {
            if *left == Some(0) {
                return Err(Silent);
            }
            *left = left.map(|left| left - 1);
        }
        let mut left = self.opens_for.lock().map_err(|_| Silent)?;
        let shut = *left == 0;
        *left = left.saturating_sub(1);
        let mut read = self.account.clone();
        if let Ok(Some(account)) = read.as_mut() {
            if shut {
                account.signed_in_by = By::Nobody;
            }
            account.disabled |= self.off.lock().is_ok_and(|off| *off);
        }
        read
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
        tokio::time::sleep(self.slow).await;
        if let Ok(mut late) = self.late.lock() {
            if *late == 1 {
                put(&self.password, String::clone(&INTERIM));
            }
            *late = late.saturating_sub(1);
        }
        if self.besieged && self.password() != *INTERIM {
            return Err(Not::Given);
        }
        let mut patience = self.patience.lock().map_err(|_| Not::Answered)?;
        if *patience == 0 {
            return Err(Not::Given);
        }
        let opens = password == self.password() || (self.both && password == *INTERIM);
        let right = name == "ana" && opens;
        if !right {
            *patience -= 1;
        }
        Ok(right.then(|| SignedIn {
            account: self.opens.clone(),
            token: "session".to_owned(),
        }))
    }

    async fn choose(&self, _signed: &SignedIn, _current: &str, chosen: &str) -> Result<(), Not> {
        self.note("changed");
        match self.change {
            Change::Made | Change::MadeUnanswered => put(&self.password, chosen.to_owned()),
            Change::RefusedThenGone => put(&self.gone, true),
            Change::Garbled => put(&self.password, "neither of the two".to_owned()),
            Change::Refused | Change::Lost => {}
        }
        if let Ok(mut undone) = self.undone.lock() {
            if *undone > 0 {
                put(&self.password, String::clone(&INTERIM));
            }
            *undone = undone.saturating_sub(1);
        }
        match self.change {
            Change::Made => Ok(()),
            Change::Refused => Err(Not::Given),
            _ => Err(Not::Answered),
        }
    }

    async fn sign_out(&self, _signed: SignedIn) -> Result<(), Not> {
        self.note("signed out");
        Ok(())
    }

    fn leaves_sessions(&self) -> bool {
        self.leaves
    }

    async fn switched(&self, account: &str, _policy: Value, off: bool) -> Result<(), Not> {
        let word = if off { "off" } else { "on" };
        self.note(&format!("switched {account} {word}"));
        let came = self.switches.lock().ok().and_then(|mut came| came.pop());
        if matches!(came, None | Some(Switch::Unanswered)) {
            put(&self.off, off);
            if off {
                put(&self.open, 0);
            }
        }
        match came {
            None => Ok(()),
            Some(Switch::Refused) => Err(Not::Given),
            Some(Switch::Lost | Switch::Unanswered) => Err(Not::Answered),
        }
    }

    async fn let_in(&self, account: &str) -> Result<(), Not> {
        self.note(&format!("let in {account}"));
        if let Ok(mut patience) = self.patience.lock() {
            if *patience == 0 {
                *patience = 5;
            }
        }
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
        self.note(match claims.made.last() {
            None => "recorded nothing",
            Some(claim) if claim.finished => "recorded finished",
            Some(_) => "recorded begun",
        });
        true
    }

    async fn switching_off(&self, account: &str, name: Option<&str>) -> bool {
        let Ok(left) = self.records.lock().map(|left| *left) else {
            return false;
        };
        if left == 0 {
            return false;
        }
        self.note(&format!("noted {account} {}", name.unwrap_or_default()));
        true
    }

    async fn switched_on(&self, account: &str) {
        self.note(&format!("noted {account} on"));
    }
}

impl Others for House {
    async fn looked_after(&self) {
        if let Ok(mut others) = self.others.lock() {
            *others += 1;
        }
    }
}

mod proving;
mod sessions;

fn finished(claims: &Claims) -> Option<bool> {
    claims.of(&TokenHash::of("secret")).map(|one| one.finished)
}

#[tokio::test(start_paused = true)]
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
            "signed in",
            "signed in",
            "signed out",
            "signed in",
            "signed in",
            "signed out",
            "let in 8c7a",
            "recorded finished"
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_second_claim_is_used_already_and_asks_the_media_server_nothing() {
    let house = House::invited();
    let (_, claims) = house.choose_one(&CHOSEN, Claims::default()).await;
    let before = house.happened();

    let (came, after) = house.choose_one(&letters('c', 'r'), claims.clone()).await;

    assert_eq!((came, after), (Chosen::Used, claims));
    assert_eq!(house.happened(), before);
}

/// Whether the first one took is not known, so the invitation is good for another: it works where
/// the password from before opens the account still, and says that the first one counts where it
/// does not.
#[tokio::test(start_paused = true)]
async fn after_one_nobody_can_be_certain_of_the_invitation_is_good_for_another() {
    for (stands, came, whole) in [
        (INTERIM.clone(), Chosen::Claimed, Some(true)),
        (CHOSEN.clone(), Chosen::Earlier, Some(true)),
    ] {
        let mut house = House {
            change: Change::RefusedThenGone,
            ..House::invited()
        };
        let (unsure, claims) = house.choose_one(&CHOSEN, Claims::default()).await;
        assert_eq!(
            (unsure, finished(&claims)),
            (Chosen::Unsure { said_yes: false }, Some(false))
        );

        let (silent, claims) = house.choose_one(&CHOSEN, claims).await;
        assert_eq!(
            (silent, finished(&claims)),
            (Chosen::Unchanged, Some(false))
        );

        put(&house.gone, false);
        put(&house.password, stands);
        house.change = Change::Made;
        let (again, claims) = house.choose_one(&letters('c', 'r'), claims).await;
        assert_eq!((again, finished(&claims)), (came, whole));
    }
}

#[tokio::test(start_paused = true)]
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

#[tokio::test(start_paused = true)]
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

#[tokio::test(start_paused = true)]
async fn nothing_is_changed_where_the_claim_cannot_be_recorded_first() {
    let house = House::invited();
    put(&house.records, 0);

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!((came, finished(&claims)), (Chosen::Unchanged, None));
    assert_eq!(house.password(), *INTERIM);
    assert!(house.happened().is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_account_whose_password_is_another_by_now_was_used_already_and_stays_as_it_is() {
    let house = House::invited();
    put(&house.password, "somebody was first".to_owned());

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!((came, finished(&claims)), (Chosen::Used, None));
    assert_eq!(house.password(), "somebody was first");
}

#[tokio::test(start_paused = true)]
async fn a_server_that_does_not_let_the_person_in_leaves_the_invitation_open() {
    let house = House::invited();
    put(&house.gone, true);

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;
    assert_eq!((came, finished(&claims)), (Chosen::Unchanged, None));

    put(&house.gone, false);
    let (came, _) = house.choose_one(&CHOSEN, claims).await;
    assert_eq!(came, Chosen::Claimed);
}

#[tokio::test(start_paused = true)]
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

#[tokio::test(start_paused = true)]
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
            Change::Lost,
            Chosen::Unsure { said_yes: false },
            Some(false),
            INTERIM.as_str(),
        ),
        (
            Change::RefusedThenGone,
            Chosen::Unsure { said_yes: false },
            Some(false),
            INTERIM.as_str(),
        ),
        (
            Change::Garbled,
            Chosen::Unsure { said_yes: false },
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

#[tokio::test(start_paused = true)]
async fn a_claim_that_took_is_said_to_have_where_only_its_end_could_not_be_recorded() {
    let house = House::invited();
    put(&house.records, 1);

    let (came, _) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!(came, Chosen::Claimed);
    assert_eq!(house.password(), *CHOSEN);
}

#[tokio::test(start_paused = true)]
async fn a_begun_claim_that_cannot_be_taken_back_stands() {
    let house = House {
        change: Change::Refused,
        ..House::invited()
    };
    put(&house.records, 1);

    let (came, claims) = house.choose_one(&CHOSEN, Claims::default()).await;

    assert_eq!((came, finished(&claims)), (Chosen::Unchanged, Some(false)));
}
