use super::TokenHash;

#[test]
fn a_hash_is_equal_only_to_the_hash_of_the_same_token() {
    assert_eq!(TokenHash::of("old"), TokenHash::of("old"));
    assert_ne!(TokenHash::of("old"), TokenHash::of("olc"));
    assert_ne!(TokenHash::of("old"), TokenHash::written(""));
    assert_ne!(
        TokenHash::of("old"),
        TokenHash::written(&TokenHash::of("old").as_str()[1..])
    );
    assert_eq!(
        TokenHash::written(TokenHash::of("old").as_str()),
        TokenHash::of("old")
    );
}
