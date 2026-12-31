//! A one-time code handed over: what is read of its account before anybody is told it, and what
//! then counts as somebody using it.

use lemonfiber_ports::service::{Declinable, Declining as _, Failure, Invitations};
use serde_json::json;

use super::super::now;
use super::{sealed, with, Invited, Odd, SECRET};
use crate::formats::decline::{File, Table, TokenHash};
use crate::formats::waiting::Waiting;
use crate::locking::NOBODY;
use crate::serving::looking::looked;

/// Somebody whose invitation with a one-time code was not handed over yet.
fn unhanded(name: &str, last_in: Option<u64>) -> Invited {
    let ana = Invited::by(&format!("handing-{name}"), true);
    ana.config.write(File::Table, &Table::default().written());
    with(&ana.house, |house| house.signed_in = last_in);
    ana
}

/// The core hands over `ana`'s invitation, made at `issued`.
async fn handed(ana: &Invited, issued: u64) -> Result<(), Failure> {
    let invitation = Declinable {
        token: TokenHash::of(SECRET).as_str().to_owned(),
        account: "known".to_owned(),
        name: "Ana".to_owned(),
        issued,
        lapses: issued + 7_200,
        sealed: sealed(issued).unwrap_or_default(),
        code: true,
        keep: false,
    };
    let invitations = Invitations {
        claimed: None,
        least: None,
        invitations: vec![invitation],
    };
    ana.contract().apply_invitations(&invitations).await
}

fn waiting(ana: &Invited) -> Waiting {
    Waiting::read(&ana.config.read(File::Waiting)).unwrap_or_default()
}

fn on_record(ana: &Invited) -> bool {
    let table = Table::read(&ana.config.read(File::Table)).unwrap_or_default();
    table.find(&TokenHash::of(SECRET)).is_some()
}

/// Somebody signs in after the hand-over, at a moment the media server's clock puts in the
/// second the invitation was made or long before it. No look came between.
#[tokio::test]
async fn a_code_used_right_after_the_hand_over_ends_whatever_the_servers_clock_says() {
    let issued = now();
    for (name, before, used) in [
        ("same-second", None, issued),
        ("clock-behind", None, issued - 3_600),
        ("reset-same-second", Some(issued - 90), issued),
        ("reset-clock-behind", Some(issued - 7_200), issued - 3_600),
    ] {
        let ana = unhanded(name, before);
        assert!(handed(&ana, issued).await.is_ok(), "{name}");
        with(&ana.house, |house| house.signed_in = Some(used));

        assert_eq!(looked(&ana.service, issued + 10).await, Ok(()), "{name}");

        assert_eq!(ana.policy("AuthenticationProviderId"), json!(NOBODY));
        assert!(waiting(&ana).was_used(&TokenHash::of(SECRET)), "{name}");
    }
}

/// A sign-in read before the code was told uses none, though the server's clock runs ahead.
#[tokio::test]
async fn a_sign_in_from_before_the_hand_over_uses_no_code() {
    let issued = now();
    for (name, before) in [("behind", issued - 90), ("ahead", issued + 90)] {
        let ana = unhanded(&format!("earlier-{name}"), Some(before));
        assert!(handed(&ana, issued).await.is_ok(), "{name}");

        assert_eq!(looked(&ana.service, issued + 10).await, Ok(()), "{name}");

        assert!(waiting(&ana).used.is_empty(), "{name}");
    }
}

/// The table is handed over anew at every change of any invitation.
#[tokio::test]
async fn an_invitation_handed_over_again_is_not_read_again() {
    let issued = now();
    let ana = unhanded("again", None);
    assert!(handed(&ana, issued).await.is_ok());
    with(&ana.house, |house| house.signed_in = Some(issued));
    let _ = ana.asked();

    assert!(handed(&ana, issued).await.is_ok());

    assert!(ana.asked().is_empty());
    assert_eq!(looked(&ana.service, issued + 10).await, Ok(()));
    assert!(waiting(&ana).was_used(&TokenHash::of(SECRET)));
}

/// Nothing is taken over, so the core says that the invitation was not, and the next try reads
/// the account afresh.
#[tokio::test]
async fn a_code_is_not_taken_while_nothing_says_when_somebody_was_last_in() {
    let issued = now();
    let ana = unhanded("silent", None);
    with(&ana.house, |house| house.silent_after = 0);
    assert!(handed(&ana, issued).await.is_err());
    assert!(!on_record(&ana));
    assert!(waiting(&ana).before.is_empty());

    with(&ana.house, |house| house.silent_after = usize::MAX);
    ana.config.write(File::Key, "");
    assert!(handed(&ana, issued).await.is_err());
    assert!(!on_record(&ana));

    ana.config.write(File::Key, "the-key\n");
    assert!(handed(&ana, issued).await.is_ok());
    assert!(on_record(&ana));
    assert_eq!(waiting(&ana).before.len(), 1);
}

#[tokio::test]
async fn a_code_is_not_taken_where_what_was_read_cannot_be_written_down() {
    let ana = unhanded("unwritten", None);
    let writing = format!("{}.writing", File::Waiting.name());
    assert!(std::fs::create_dir(ana.config.0.join(writing)).is_ok());

    assert!(handed(&ana, now()).await.is_err());

    assert!(!on_record(&ana));
}

/// An account the server will not let be read, and an invitation handed over anew long after it
/// was made: when somebody signed in is then judged by when the invitation was made.
#[tokio::test]
async fn what_was_not_read_before_the_code_was_told_is_judged_by_its_date() {
    let ana = unhanded("refused", None);
    with(&ana.house, |house| house.odd = Odd::Refuses);
    assert!(handed(&ana, now()).await.is_ok());
    assert!(on_record(&ana));
    assert!(waiting(&ana).before.is_empty());

    let issued = now() - 3_600;
    let ana = unhanded("lost", Some(issued + 60));
    assert!(handed(&ana, issued).await.is_ok());
    assert!(waiting(&ana).before.is_empty());
    assert_eq!(looked(&ana.service, now()).await, Ok(()));
    assert!(waiting(&ana).was_used(&TokenHash::of(SECRET)));
}
