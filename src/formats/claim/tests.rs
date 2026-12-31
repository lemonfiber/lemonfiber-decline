use super::{ChosenAt, Claim, Claims};
use crate::formats::TokenHash;

fn claim(token: &str, finished: bool) -> Claim {
    Claim {
        token: TokenHash::of(token),
        account: "8c7a".to_owned(),
        name: "ana".to_owned(),
        at: 1_500,
        by: ChosenAt::Contract,
        finished,
        not_alone: false,
    }
}

#[test]
fn claims_read_back_as_they_were_written() {
    let claims = Claims::default()
        .with(claim("one", false))
        .with(claim("two", true));

    assert_eq!(Claims::read(&claims.written()).ok(), Some(claims));
}

#[test]
fn a_record_in_another_format_or_none_at_all_is_unreadable() {
    let other = Claims::default()
        .written()
        .replace("\"format\": 1", "\"format\": 2");

    assert!(Claims::read(&other).is_err());
    assert!(Claims::read("half a rec").is_err());
}

#[test]
fn an_invitation_has_one_claim_and_the_newest_stands() {
    let claims = Claims::default()
        .with(claim("one", false))
        .with(claim("two", false))
        .with(claim("one", true));

    assert_eq!(claims.made.len(), 2);
    let one = claims.of(&TokenHash::of("one"));
    assert_eq!(one.map(|one| one.finished), Some(true));

    let claims = claims.without(&TokenHash::of("one"));
    assert_eq!(claims.of(&TokenHash::of("one")), None);
    assert!(claims.of(&TokenHash::of("two")).is_some());
}
