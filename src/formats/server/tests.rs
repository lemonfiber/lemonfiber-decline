use super::{ActsOn, Dialect};

#[test]
fn the_server_written_is_the_server_read_back() {
    for native in [Dialect::Jellyfin, Dialect::Emby] {
        let server = ActsOn::at(native, "https://media:8920".to_owned());

        assert_eq!(ActsOn::read(&server.written()).ok(), Some(server));
        assert_eq!(Dialect::named(native.native()), Some(native));
    }
    assert_eq!(Dialect::named("plex"), None);
}

#[test]
fn a_server_in_another_format_or_no_server_at_all_is_refused() {
    let other = ActsOn::at(Dialect::Emby, String::new())
        .written()
        .replace("\"format\": 1", "\"format\": 7");

    assert!(ActsOn::read(&other).is_err_and(|why| why.file == "server.json"));
    assert!(ActsOn::read("{}").is_err());
}
