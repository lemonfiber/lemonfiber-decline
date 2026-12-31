use super::{Before, Declining, Ended, Own, Wait, Waiting, KEPT_FOR};
use crate::formats::TokenHash;

fn wait(secret: &str, account: &str, ended: Option<u64>) -> Wait {
    Wait {
        token: TokenHash::of(secret),
        account: account.to_owned(),
        allowed: Some(5),
        since: 1_000,
        opened: true,
        last_in: None,
        own: Own::NotAsked,
        ended: ended.map(|at| Ended {
            used: Some(at),
            provider: Some("own".to_owned()),
        }),
    }
}

#[test]
fn an_account_waits_once_however_its_id_is_written() {
    let waiting = Waiting::default()
        .with(wait("first", "AB-cd", None))
        .with(wait("second", "abcd", None));

    assert_eq!(waiting.kept.len(), 1);
    assert_eq!(waiting.of(&TokenHash::of("first")), None);
    assert_eq!(
        waiting.about("ABCD").map(|one| one.token.clone()),
        Some(TokenHash::of("second"))
    );
}

#[test]
fn the_use_of_a_code_is_noted_once_and_outlives_the_waiting() {
    let used = Waiting::default()
        .with(wait("secret", "known", Some(100)))
        .with(wait("secret", "known", Some(100)));
    assert_eq!(used.used.len(), 1);
    assert_eq!(used.ended("known").and_then(|ended| ended.used), Some(100));

    let over = used.clone().without(&TokenHash::of("secret"));
    assert_eq!(over.ended("known"), None);
    assert!(over.was_used(&TokenHash::of("secret")));

    assert_eq!(used.pruned(100 + KEPT_FOR).used.len(), 1);
    assert_eq!(over.clone().pruned(99 + KEPT_FOR).used.len(), 1);
    assert!(over.pruned(100 + KEPT_FOR).used.is_empty());
}

#[test]
fn what_was_read_before_a_code_was_told_moves_with_the_services_own_sign_in_and_is_dropped() {
    let token = TokenHash::of("secret");
    let told = Waiting::default().told(Before {
        token: token.clone(),
        last_in: None,
        at: 100,
    });

    let entered = told.entered(&token, Some(90));
    assert_eq!(
        entered.before(&token).map(|before| before.last_in),
        Some(Some(90))
    );
    assert_eq!(entered.before(&TokenHash::of("other")), None);

    assert_eq!(entered.clone().pruned(99 + KEPT_FOR), entered);
    let waits = entered.clone().with(wait("secret", "known", None));
    assert_eq!(waits.pruned(100 + KEPT_FOR).before.len(), 1);
    assert!(entered.pruned(100 + KEPT_FOR).before.is_empty());
}

#[test]
fn the_number_of_an_account_whose_code_ended_stays_on_record_until_it_waits_again() {
    let token = TokenHash::of("secret");
    let owing = Waiting::default()
        .with(wait("secret", "AB-cd", Some(100)))
        .owing(&token, 200);

    assert!(owing.kept.is_empty());
    assert!(owing.was_used(&token));
    assert_eq!(owing.allowed("abcd"), Some(5));
    assert_eq!(owing.allowed("other"), None);
    assert_eq!(owing.clone().owing(&token, 200), owing);

    let again = owing.with(wait("another", "abcd", None));
    assert!(again.owed.is_empty());
    assert_eq!(again.allowed("AB-cd"), Some(5));
}

#[test]
fn a_record_that_names_nothing_read_before_a_code_was_told_is_read() {
    let text = r#"{"format": 1, "kept": [], "used": [], "declining": []}"#;
    assert_eq!(Waiting::read(text), Ok(Waiting::default()));
}

#[test]
fn the_record_written_is_the_record_read_back_and_no_other_is() {
    let waiting = Waiting::default().with(wait("secret", "known", Some(100)));
    let text = waiting.written();

    assert_eq!(Waiting::read(&text), Ok(waiting));
    assert!(!text.contains("\"secret\""));
    let other = text.replace("\"format\": 1", "\"format\": 9");
    assert!(Waiting::read(&other).is_err_and(|why| why.file == "waiting.json"));
    assert!(Waiting::read("nothing").is_err());
}

/// A code that ended while a password was being chosen explains the account and was used by
/// nobody.
#[test]
fn a_code_nobody_used_is_not_noted_as_used() {
    let mut ended = wait("secret", "known", Some(100));
    if let Some(ended) = ended.ended.as_mut() {
        ended.used = None;
    }
    let waiting = Waiting::default().with(ended);

    assert!(waiting.used.is_empty());
    assert!(waiting.explains("known") && waiting.ended("known").is_some());
}

#[test]
fn a_decline_is_noted_once_until_it_is_finished() {
    let token = TokenHash::of("secret");
    let declining = Declining {
        token: token.clone(),
        account: "known".to_owned(),
        at: 100,
    };
    let noted = Waiting::default()
        .declining(declining.clone())
        .declining(declining);

    assert_eq!(noted.declining.len(), 1);
    assert!(noted.declined(&token).declining.is_empty());
}
