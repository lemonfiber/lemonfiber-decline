use std::sync::Mutex;

use crate::formats::decline::{
    Invitation, LEAST, Lapse, Lapses, Left, Outcome, Refusal, Refusals, Table, TokenHash,
};
use serde_json::{Value, json};

use super::{Taken, Taking, swept};
use crate::formats::claim::{ChosenAt, Claim, Claims};
use crate::formats::waiting::{Ended, Own, Wait, Waiting};
use crate::locking::Not;
use crate::media::{Account, By, Server, Silent};

/// A media server answering as told, and remembering every write it was asked for.
struct Fake {
    account: Result<Option<Account>, Silent>,
    claimed: Result<bool, Not>,
    writing: Result<(), Silent>,
    written: Mutex<Vec<String>>,
}

impl Fake {
    /// An account nobody has claimed, used or administered: every guard holds.
    fn untouched() -> Self {
        Self {
            account: Ok(Some(Account {
                id: Some("8c7a".to_owned()),
                name: Some("ana".to_owned()),
                signed_in_by: By::Own,
                last_in: None,
                seen: false,
                administrator: false,
                disabled: false,
                policy: json!({"IsDisabled": false}),
            })),
            claimed: Ok(false),
            writing: Ok(()),
            written: Mutex::new(Vec::new()),
        }
    }

    /// The same account with `change` made to it.
    fn with(change: impl FnOnce(&mut Account)) -> Self {
        let mut fake = Self::untouched();
        if let Ok(Some(account)) = fake.account.as_mut() {
            change(account);
        }
        fake
    }

    fn written(&self) -> Vec<String> {
        self.written
            .lock()
            .map(|one| one.clone())
            .unwrap_or_default()
    }
}

impl Server for Fake {
    fn logs_by_account(&self) -> bool {
        true
    }

    fn account(&self, _id: &str) -> impl Future<Output = Result<Option<Account>, Silent>> {
        std::future::ready(self.account.clone())
    }

    fn claimed_since(&self, _id: &str, _since: u64) -> impl Future<Output = Result<bool, Not>> {
        std::future::ready(self.claimed)
    }

    fn disable(&self, id: &str, _policy: Value) -> impl Future<Output = Result<(), Silent>> {
        if let Ok(mut written) = self.written.lock() {
            written.push(format!("disable {id}"));
        }
        std::future::ready(self.writing.clone())
    }

    fn remove(&self, id: &str) -> impl Future<Output = Result<(), Silent>> {
        if let Ok(mut written) = self.written.lock() {
            written.push(format!("remove {id}"));
        }
        std::future::ready(self.writing.clone())
    }
}

fn invitation(token: &str, issued: u64) -> Invitation {
    Invitation {
        token: TokenHash::of(token),
        account: "8c7a".to_owned(),
        name: "Ana".to_owned(),
        issued,
        lapses: 2_000,
        sealed: None,
        code: false,
        keep: false,
    }
}

fn table() -> Table {
    Table::of(LEAST, vec![invitation("token", 1_000)])
}

fn taken_up<'a>(refusals: &'a Refusals, claims: &'a Claims, waiting: &'a Waiting) -> Taken<'a> {
    Taken {
        refusals,
        claims,
        waiting,
    }
}

/// What one pass at `now` over `table` records, the table reading back as `fresh`.
async fn pass(
    now: u64,
    table: &Table,
    refusals: &Refusals,
    lapses: Lapses,
    server: &Fake,
    fresh: Option<Table>,
) -> Lapses {
    swept(
        now,
        table,
        taken_up(refusals, &Claims::default(), &Waiting::default()),
        lapses,
        server,
        || {
            let fresh = fresh.clone();
            async move { fresh }
        },
        Taking::Whole,
    )
    .await
}

/// What a pass after the window closed records for the one invitation, on a table
/// naming `claimed` that reads back unchanged.
async fn outcome(server: &Fake) -> Option<Outcome> {
    let table = table();
    let lapses = pass(
        2_000,
        &table,
        &Refusals::default(),
        Lapses::default(),
        server,
        Some(table.clone()),
    )
    .await;
    lapses.of(&TokenHash::of("token")).map(|one| one.outcome)
}

#[tokio::test]
async fn an_account_nobody_was_seen_in_is_removed_when_its_window_closes() {
    let server = Fake::untouched();

    let lapses = pass(
        2_000,
        &table(),
        &Refusals::default(),
        Lapses::default(),
        &server,
        Some(table()),
    )
    .await;

    assert_eq!(
        lapses.lapses,
        vec![Lapse {
            token: TokenHash::of("token"),
            account: "8c7a".to_owned(),
            name: "Ana".to_owned(),
            issued: 1_000,
            at: 2_000,
            outcome: Outcome::Removed,
        }]
    );
    assert_eq!(server.written(), vec!["remove 8c7a".to_owned()]);
}

/// An account that was there before its invitation is switched off and kept, also where only the
/// table read just before says so.
#[tokio::test]
async fn an_account_that_was_there_before_is_switched_off_and_kept() {
    let mut keeping = table();
    for row in &mut keeping.invitations {
        row.keep = true;
    }
    for table in [keeping.clone(), table()] {
        let server = Fake::untouched();

        let lapses = pass(
            2_000,
            &table,
            &Refusals::default(),
            Lapses::default(),
            &server,
            Some(keeping.clone()),
        )
        .await;

        let outcome = lapses.of(&TokenHash::of("token")).map(|one| one.outcome);
        assert_eq!(outcome, Some(Outcome::SwitchedOff));
        assert_eq!(server.written(), vec!["disable 8c7a".to_owned()]);
    }
}

#[tokio::test]
async fn an_open_invitation_is_left_to_stand() {
    let server = Fake::untouched();

    let lapses = pass(
        1_999,
        &table(),
        &Refusals::default(),
        Lapses::default(),
        &server,
        Some(table()),
    )
    .await;

    assert_eq!(lapses.lapses, [] as [crate::formats::decline::Lapse; 0]);
    assert_eq!(server.written(), [] as [String; 0]);
}

#[tokio::test]
async fn an_administrator_is_never_removed_or_switched_off() {
    let server = Fake::with(|account| account.administrator = true);

    assert_eq!(
        outcome(&server).await,
        Some(Outcome::Left(Left::Administrator))
    );
    assert_eq!(server.written(), [] as [String; 0]);
}

#[tokio::test]
async fn an_account_another_provider_signs_in_is_left_as_claimed() {
    let server = Fake::with(|account| account.signed_in_by = By::Another);

    assert_eq!(outcome(&server).await, Some(Outcome::Left(Left::Claimed)));
    assert_eq!(server.written(), [] as [String; 0]);
}

#[tokio::test]
async fn an_account_whose_password_moved_since_the_issue_time_is_left_as_claimed() {
    let mut server = Fake::untouched();
    server.claimed = Ok(true);

    assert_eq!(outcome(&server).await, Some(Outcome::Left(Left::Claimed)));
    assert_eq!(server.written(), [] as [String; 0]);
}

#[tokio::test]
async fn an_account_somebody_has_been_in_is_switched_off_and_kept() {
    let server = Fake::with(|account| account.seen = true);

    assert_eq!(outcome(&server).await, Some(Outcome::SwitchedOff));
    assert_eq!(server.written(), vec!["disable 8c7a".to_owned()]);
}

#[tokio::test]
async fn an_account_already_switched_off_is_left_as_it_is() {
    let server = Fake::with(|account| account.disabled = true);

    assert_eq!(outcome(&server).await, Some(Outcome::Left(Left::Disabled)));
    assert_eq!(server.written(), [] as [String; 0]);
}

#[tokio::test]
async fn an_account_the_server_answers_for_under_another_id_is_untouched_and_asked_again() {
    let server = Fake::with(|account| account.id = Some("somebody-else".to_owned()));

    assert_eq!(outcome(&server).await, None);
    assert_eq!(server.written(), [] as [String; 0]);
}

#[tokio::test]
async fn an_account_the_server_answers_for_with_no_id_is_untouched_and_asked_again() {
    let server = Fake::with(|account| account.id = None);

    assert_eq!(outcome(&server).await, None);
    assert_eq!(server.written(), [] as [String; 0]);
}

#[tokio::test]
async fn an_id_written_with_hyphens_is_the_same_account() {
    let server = Fake::with(|account| account.id = Some("8C-7A".to_owned()));

    assert_eq!(outcome(&server).await, Some(Outcome::Removed));
}

#[tokio::test]
async fn an_account_offered_again_since_the_table_was_read_is_left_as_it_is() {
    let reissued = Table::of(LEAST, vec![invitation("token", 1_500)]);
    let withdrawn = Table::of(LEAST, Vec::new());

    for fresh in [reissued, withdrawn] {
        let server = Fake::untouched();
        let lapses = pass(
            2_000,
            &table(),
            &Refusals::default(),
            Lapses::default(),
            &server,
            Some(fresh),
        )
        .await;

        assert_eq!(
            lapses.of(&TokenHash::of("token")).map(|one| one.outcome),
            Some(Outcome::Left(Left::Reoffered))
        );
        assert_eq!(server.written(), [] as [String; 0]);
    }
}

#[tokio::test]
async fn a_table_that_cannot_be_read_again_acts_on_nothing_and_is_tried_again() {
    let server = Fake::untouched();

    let lapses = pass(
        2_000,
        &table(),
        &Refusals::default(),
        Lapses::default(),
        &server,
        None,
    )
    .await;

    assert_eq!(lapses.lapses, [] as [crate::formats::decline::Lapse; 0]);
    assert_eq!(server.written(), [] as [String; 0]);
}

#[tokio::test]
async fn a_server_that_does_not_answer_is_asked_again_on_the_next_pass() {
    let mut silent = Fake::untouched();
    silent.account = Err(Silent);
    let mut refusing = Fake::untouched();
    refusing.writing = Err(Silent);

    for server in [silent, refusing] {
        assert_eq!(outcome(&server).await, None);
    }
}

#[tokio::test]
async fn an_account_whose_claim_cannot_be_read_is_switched_off_and_kept() {
    for not in [Not::Answered, Not::Given] {
        let mut unsure = Fake::untouched();
        unsure.claimed = Err(not);

        assert_eq!(outcome(&unsure).await, Some(Outcome::SwitchedOff));
        assert_eq!(unsure.written(), vec!["disable 8c7a".to_owned()]);
    }
}

#[tokio::test]
async fn a_pass_switching_off_removes_nothing() {
    let server = Fake::untouched();
    let table = table();

    let lapses = swept(
        2_000,
        &table,
        taken_up(
            &Refusals::default(),
            &Claims::default(),
            &Waiting::default(),
        ),
        Lapses::default(),
        &server,
        || {
            let fresh = Some(table.clone());
            async move { fresh }
        },
        Taking::SwitchingOff,
    )
    .await;

    assert_eq!(
        lapses.of(&TokenHash::of("token")).map(|one| one.outcome),
        Some(Outcome::SwitchedOff)
    );
    assert_eq!(server.written(), vec!["disable 8c7a".to_owned()]);
}

#[tokio::test]
async fn an_account_the_server_no_longer_holds_is_recorded_as_gone() {
    let mut server = Fake::untouched();
    server.account = Ok(None);

    assert_eq!(outcome(&server).await, Some(Outcome::Left(Left::Gone)));
    assert_eq!(server.written(), [] as [String; 0]);
}

#[tokio::test]
async fn a_declined_invitation_or_one_already_taken_back_is_not_taken_back() {
    let declined = Refusals::default().with(Refusal {
        token: TokenHash::of("token"),
        account: "8c7a".to_owned(),
        at: 1_500,
    });
    let earlier = Lapses::default().with(Lapse {
        token: TokenHash::of("token"),
        account: "8c7a".to_owned(),
        name: "Ana".to_owned(),
        issued: 1_000,
        at: 2_000,
        outcome: Outcome::SwitchedOff,
    });

    for (refusals, lapses, held) in [
        (declined, Lapses::default(), 0),
        (Refusals::default(), earlier, 1),
    ] {
        let server = Fake::untouched();
        let after = pass(3_000, &table(), &refusals, lapses, &server, Some(table())).await;

        assert_eq!(after.lapses.len(), held);
        assert_eq!(server.written(), [] as [String; 0]);
    }
}

#[tokio::test]
async fn an_account_somebody_claimed_is_left_as_claimed_even_where_it_is_switched_off() {
    let mut server = Fake::with(|account| account.disabled = true);
    server.claimed = Ok(true);

    let outcome = outcome(&server).await;

    assert_eq!(outcome, Some(Outcome::Left(Left::Claimed)));
    assert_eq!(server.written(), [] as [String; 0]);
}

#[tokio::test]
async fn an_account_whose_sign_in_is_not_known_is_switched_off_and_never_removed() {
    let server = Fake::with(|account| account.signed_in_by = By::Nobody);

    let outcome = outcome(&server).await;

    assert_eq!(outcome, Some(Outcome::SwitchedOff));
    assert_eq!(server.written(), ["disable 8c7a"]);
}

/// Somebody was in it, so it may be theirs: a server that does not answer is waited for, for
/// an hour, and one that answers and does not say is not, as a reset nobody took up opens to
/// whoever knows its name.
#[tokio::test]
async fn an_account_somebody_was_in_waits_an_hour_for_a_server_that_does_not_answer() {
    let table = table();
    for (now, not, outcome) in [
        (2_000, Not::Answered, None),
        (2_000 + 3_599, Not::Answered, None),
        (2_000 + 3_599, Not::Keyed, None),
        (2_000 + 3_600, Not::Answered, Some(Outcome::SwitchedOff)),
        (2_000, Not::Given, Some(Outcome::SwitchedOff)),
    ] {
        let mut server = Fake::with(|account| account.seen = true);
        server.claimed = Err(not);

        let lapses = pass(
            now,
            &table,
            &Refusals::default(),
            Lapses::default(),
            &server,
            Some(table.clone()),
        )
        .await;

        let came = lapses.of(&TokenHash::of("token")).map(|one| one.outcome);
        assert_eq!(came, outcome, "{now}");
        assert_eq!(server.written().is_empty(), outcome.is_none(), "{now}");
    }
}

/// Whoever chose a password with their invitation, or began to, or signed in with its one-time
/// code has the account, and the media server is not even asked.
#[tokio::test]
async fn an_account_taken_up_with_its_invitation_is_left_as_it_is() {
    let token = TokenHash::of("token");
    let claim = |finished| {
        Claims::default().with(Claim {
            token: token.clone(),
            account: "8c7a".to_owned(),
            name: "Ana".to_owned(),
            at: 1_500,
            by: ChosenAt::Page,
            finished,
        })
    };
    let used = Waiting::default().with(Wait {
        token: token.clone(),
        account: "8c7a".to_owned(),
        allowed: Some(5),
        since: 1_000,
        opened: true,
        last_in: None,
        own: Own::NotAsked,
        ended: Some(Ended {
            used: Some(1_500),
            provider: None,
        }),
    });
    for (claims, waiting) in [
        (claim(true), Waiting::default()),
        (claim(false), Waiting::default()),
        (Claims::default(), used),
    ] {
        let server = Fake::with(|account| account.seen = true);
        let lapses = swept(
            2_000,
            &table(),
            taken_up(&Refusals::default(), &claims, &waiting),
            Lapses::default(),
            &server,
            || async { Some(table()) },
            Taking::Whole,
        )
        .await;

        assert_eq!(
            lapses.of(&token).map(|lapse| lapse.outcome),
            Some(Outcome::Left(Left::Claimed))
        );
        assert_eq!(server.written(), [] as [String; 0]);
    }
}
