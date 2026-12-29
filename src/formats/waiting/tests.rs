use super::{Ended, Wait, Waiting, KEPT_FOR};
use crate::formats::TokenHash;

fn wait(secret: &str, account: &str, ended: Option<u64>) -> Wait {
    Wait {
        token: TokenHash::of(secret),
        account: account.to_owned(),
        allowed: Some(5),
        opened: true,
        ended: ended.map(|at| Ended {
            at,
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
    assert_eq!(used.ended("known").map(|ended| ended.at), Some(100));

    let over = used.clone().without(&TokenHash::of("secret"));
    assert_eq!(over.ended("known"), None);
    assert!(over.was_used(&TokenHash::of("secret")));

    assert_eq!(used.pruned(100 + KEPT_FOR).used.len(), 1);
    assert_eq!(over.clone().pruned(99 + KEPT_FOR).used.len(), 1);
    assert!(over.pruned(100 + KEPT_FOR).used.is_empty());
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
