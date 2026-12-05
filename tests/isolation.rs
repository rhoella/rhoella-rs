use std::collections::HashMap;

#[test]
fn isolation_wraps_placeables_only() {
    let mut vars = HashMap::new();
    vars.insert("name".to_string(), "X".to_string());
    let messages = HashMap::new();
    let out = rhoella::format_with_options("Hi, { $name }!", &vars, &messages, "en-US", true)
        .expect("format");
    assert_eq!(out, "Hi, \u{2068}X\u{2069}!");

    let plain = rhoella::format_with_options("Hi, { $name }!", &vars, &messages, "en-US", false)
        .expect("format");
    assert_eq!(plain, "Hi, X!");

    let literal = rhoella::format_with_options(
        "{\"a\"}",
        &vars,
        &messages,
        "en-US",
        true,
    )
    .expect("format");
    assert_eq!(literal, "a");
}
