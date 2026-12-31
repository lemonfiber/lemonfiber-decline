use serde_json::{json, Value};

use super::{unanswered, ALLOWED, ANY_NUMBER, COUNTED, DISABLED, LOCKED_AT, PROVIDER};
use crate::formats::server::Dialect::{Emby, Jellyfin};
use crate::formats::waiting::{Own, Wait};
use crate::formats::TokenHash;
use crate::locking::NOBODY;

const OWN: &str = "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider";

fn jellyfin() -> Value {
    json!({PROVIDER: OWN, ALLOWED: 5, COUNTED: 3, DISABLED: true, "Kept": [1]})
}

fn emby(locked_at: i64) -> Value {
    json!({LOCKED_AT: locked_at, DISABLED: true, "Kept": [1]})
}

fn wait(allowed: Option<i64>) -> Wait {
    Wait {
        token: TokenHash::of("secret"),
        account: "known".to_owned(),
        allowed,
        since: 1_000,
        opened: true,
        last_in: None,
        own: Own::NotAsked,
        ended: None,
    }
}

/// The fields `after` holds otherwise than `before`.
fn changed(before: &Value, after: &Value) -> Vec<String> {
    let fields = after.as_object().into_iter().flatten();
    fields
        .filter(|(field, value)| before.get(field.as_str()) != Some(value))
        .map(|(field, _)| field.clone())
        .collect()
}

/// An account that is off stays off whatever is written, and nothing else of it moves.
#[test]
fn nothing_written_moves_a_field_but_the_few_named() {
    let shut = Jellyfin.shut(jellyfin());
    assert_eq!(changed(&jellyfin(), &shut), [PROVIDER]);
    assert!(unanswered(&shut) && Jellyfin.is_shut(&shut) && !Jellyfin.is_shut(&jellyfin()));

    let opened = Jellyfin.opened(&shut, Some(OWN)).unwrap_or_default();
    assert_eq!(changed(&jellyfin(), &opened), [COUNTED]);
    assert_eq!(opened.get(COUNTED), Some(&json!(0)));

    let widened = Jellyfin.widened(&jellyfin()).unwrap_or_default();
    assert_eq!(widened.get(ALLOWED), Some(&json!(ANY_NUMBER)));
    assert_eq!(changed(&jellyfin(), &widened).len(), 2);

    let shut = Emby.shut(emby(0));
    assert_eq!(changed(&emby(0), &shut), [LOCKED_AT]);
    assert!(Emby.is_shut(&shut) && !Emby.is_shut(&emby(1_798_488_279_559)));
    assert_eq!(Emby.opened(&shut, None), Some(emby(0)));
}

#[test]
fn an_account_nothing_stands_in_the_way_of_is_not_written() {
    assert_eq!(Jellyfin.opened(&jellyfin(), Some(OWN)), None);
    assert_eq!(Emby.opened(&emby(0), None), None);
    assert_eq!(Emby.opened(&json!({}), None), None);
}

/// What signed an account in before is never guessed.
#[test]
fn an_account_nobody_signs_in_stays_shut_where_nothing_says_who_did() {
    assert_eq!(Jellyfin.opened(&json!({PROVIDER: NOBODY}), None), None);
}

/// A lock Emby made itself is lifted for a claim as one this service wrote is.
#[test]
fn a_lock_emby_made_itself_is_lifted_for_a_claim() {
    assert_eq!(Emby.opened(&emby(1_798_488_279_559), None), Some(emby(0)));
}

#[test]
fn the_number_kept_is_the_accounts_own_then_the_one_kept_before() {
    let none = json!({ALLOWED: ANY_NUMBER});

    for keep in [false, true] {
        assert_eq!(
            Jellyfin.allowed(&json!({ALLOWED: 3}), Some(7), keep),
            Some(3)
        );
        assert_eq!(Jellyfin.allowed(&none, Some(7), keep), Some(7));
        assert_eq!(Emby.allowed(&none, Some(7), keep), None);
    }
}

#[test]
fn only_an_account_made_for_its_invitation_is_given_a_number_it_never_had() {
    let none = json!({ALLOWED: ANY_NUMBER});

    assert_eq!(Jellyfin.allowed(&none, None, false), Some(5));
    assert_eq!(Jellyfin.allowed(&none, None, true), None);
}

#[test]
fn the_number_is_put_back_only_where_nobody_wrote_another_since() {
    let none = json!({ALLOWED: ANY_NUMBER, COUNTED: 9});

    assert_eq!(
        Jellyfin.limited(&none, &wait(Some(5))),
        Some(json!({ALLOWED: 5, COUNTED: 0}))
    );
    assert_eq!(Jellyfin.limited(&json!({ALLOWED: 8}), &wait(Some(5))), None);
    assert_eq!(Jellyfin.limited(&none, &wait(None)), None);
    assert_eq!(Emby.limited(&none, &wait(Some(5))), None);
}

#[test]
fn emby_has_no_number_and_no_provider_to_set() {
    assert!(Jellyfin.limits_accounts() && !Emby.limits_accounts());
    assert_eq!(Emby.widened(&emby(0)), None);
    assert_eq!(Emby.signs_in(&jellyfin()), None);
    assert_eq!(Jellyfin.signs_in(&jellyfin()).as_deref(), Some(OWN));
}
