mod lunarlight_pin;

fn declared() -> Option<toml::Table> {
    let manifest = include_str!("../plugin.toml").parse::<toml::Table>().ok()?;
    manifest
        .get("service")?
        .as_array()?
        .iter()
        .filter_map(toml::Value::as_table)
        .find(|service| service.get("id").and_then(toml::Value::as_str) == Some("decline"))
        .cloned()
}

#[test]
fn the_page_is_published_at_the_household_binding_tier_on_the_port_it_is_served_on() {
    let service = declared();
    let field = |name: &str| service.as_ref().and_then(|table| table.get(name)).cloned();

    assert_eq!(
        field("bind").as_ref().and_then(toml::Value::as_str),
        Some("lan")
    );
    assert_eq!(
        field("listens").as_ref().and_then(toml::Value::as_integer),
        Some(i64::from(super::LISTEN.port()))
    );
}
