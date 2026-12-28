//! The borrowing arguments entry points and the lazy materialization fold
//! (rhoella-rs#103): `format_with_args` / `format_into_with_args` are the
//! same semantics as the map entry points, and a format call
//! materializes only the transitive reference closure of the message it
//! formats (the fold indexes ids without materializing).

use rhoella::Bundle;
use std::collections::HashMap;
use std::path::Path;

// The plural SELECT arm reads the CLDR plural rules: the sealed fixture
// copy must be attached first.
fn attach_cldr_data() {
    rhoella::load_cldr_data(Path::new(&format!(
        "{}/tests/cldr-data",
        env!("CARGO_MANIFEST_DIR")
    )))
    .expect("the sealed cldr fixtures verify");
}

const SOURCE: &str = r#"
greeting = Hello, { $who }!
farewell = Goodbye, { $name }.
signed-off = Version { $version } signed off.
with-attr = Body text
    .title = The title for { $who }
.term = A term
uses-term = { -term } in text
uses-term-param = { -term(param: "x") } in text
takes-param = { -term-with-param(param: $who) }
-term-with-param = Term sees { $param }
uses-attr = See { with-attr.title }.
pick = { $count ->
    [one] One item
   *[other] { $count } items
}
chain = { greeting } and { with-attr }
empty-attr-only =
    .only = Only attr
"#;

fn bundle() -> Bundle {
    attach_cldr_data();
    let mut bundle = Bundle::new();
    bundle.set_locale("en-US");
    bundle.add_resource(SOURCE).expect("resource adds");
    bundle
}

fn vars(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn format_with_args_matches_the_map_entry_point() {
    let bundle = bundle();
    let cases: &[(&str, Option<&str>, &[(&str, &str)])] = &[
        ("greeting", None, &[("who", "rhoella")]),
        ("greeting", None, &[]),
        ("farewell", None, &[("name", "Ada")]),
        ("signed-off", None, &[("version", "1.5")]),
        ("with-attr", Some("title"), &[("who", "rhoella")]),
        ("uses-term", None, &[]),
        ("uses-term-param", None, &[]),
        ("takes-param", None, &[("who", "rhoella")]),
        ("uses-attr", None, &[]),
        ("pick", None, &[("count", "1")]),
        ("pick", None, &[("count", "7")]),
        ("pick", None, &[]),
        ("chain", None, &[("who", "rhoella")]),
        ("empty-attr-only", None, &[]),
    ];
    for (id, attribute, args) in cases {
        let map = vars(args);
        assert_eq!(
            bundle.format(id, &map, *attribute).expect("formats"),
            bundle
                .format_with_args(id, args, *attribute)
                .expect("formats"),
            "{id} ({attribute:?}) disagrees between the map and borrowing entry points"
        );
    }
}

#[test]
fn format_into_with_args_appends_the_same_bytes() {
    let bundle = bundle();
    let args: &[(&str, &str)] = &[("who", "rhoella")];
    let mut out = String::from("prefix:");
    let appended = bundle
        .format_into_with_args("greeting", args, None, &mut out)
        .expect("formats")
        .expect("value");
    assert_eq!(out, "prefix:Hello, rhoella!");
    assert_eq!(appended, "Hello, rhoella!".len());
    let mut owned = String::new();
    let map = vars(args);
    bundle
        .format_into("greeting", &map, None, &mut owned)
        .expect("formats");
    assert_eq!(out["prefix:".len()..], owned);
}

#[test]
fn unknown_message_and_attribute_still_raise() {
    let bundle = bundle();
    assert!(bundle.format_with_args("missing", &[], None).is_err());
    assert!(bundle
        .format_with_args("greeting", &[], Some("nope"))
        .is_err());
    assert_eq!(
        bundle
            .format_with_args("empty-attr-only", &[], None)
            .expect("formats"),
        None
    );
}

#[test]
fn the_reference_closure_materializes_across_resources_and_after_indexing() {
    let mut bundle = Bundle::new();
    bundle
        .add_resource("a = A sees { b } and { -t(x: \"from-arg\") }")
        .expect("adds");
    // The store is still linear: has_message reads the spans directly, and
    // the first format's linear scan finds references across resources.
    assert!(bundle.has_message("a"));
    assert!(!bundle.has_message("b"));
    bundle
        .add_resource("-t = T sees { $x }")
        .expect("adds");
    bundle.add_resource("b = B!\n").expect("adds");
    assert!(bundle.has_message("b"));
    assert_eq!(
        bundle.format_with_args("a", &[], None).expect("formats"),
        Some("A sees B! and T sees from-arg".to_string())
    );
}

#[test]
fn the_linear_cold_scan_and_the_indexed_path_agree() {
    let mut bundle = Bundle::new();
    bundle
        .add_resource("a = A { b } { $x }\nb = B!\n")
        .expect("adds");
    // First format: the linear scan over the spans (no index built).
    let first = bundle.format_with_args("a", &[("x", "1")], None).expect("formats");
    assert_eq!(first, Some("A B! 1".to_string()));
    // Second format: the store folded to the id index.
    let second = bundle.format_with_args("a", &[("x", "1")], None).expect("formats");
    assert_eq!(second, first);
    // An indexed bundle gains a resource referencing an existing message.
    bundle.add_resource("c = C { a }\n").expect("adds");
    assert_eq!(
        bundle.format_with_args("c", &[("x", "2")], None).expect("formats"),
        Some("C A B! 2".to_string())
    );
}

#[test]
fn select_arms_and_missing_references_resolve_through_the_closure() {
    attach_cldr_data();
    let mut bundle = Bundle::new();
    bundle
        .add_resource(
            "pick = { $n ->\n    [one] { one-arm }\n   *[other] { other-arm } plus { missing }\n}\none-arm = One arm\nother-arm = Other arm\n",
        )
        .expect("adds");
    bundle.set_locale("en-US");
    assert_eq!(
        bundle
            .format_with_args("pick", &[("n", "1")], None)
            .expect("formats"),
        Some("One arm".to_string())
    );
    assert_eq!(
        bundle
            .format_with_args("pick", &[("n", "5")], None)
            .expect("formats"),
        Some("Other arm plus {missing}".to_string())
    );
}

#[test]
fn self_reference_falls_back_to_the_source_form() {
    let mut bundle = Bundle::new();
    bundle.add_resource("a = { a } done").expect("adds");
    assert_eq!(
        bundle.format_with_args("a", &[], None).expect("formats"),
        Some("{a} done".to_string())
    );
}

#[test]
fn invalidating_edits_still_report_overriding_after_indexing() {
    let mut bundle = Bundle::new();
    bundle.add_resource("x = First\n").expect("adds");
    assert_eq!(
        bundle.format_with_args("x", &[], None).expect("formats"),
        Some("First".to_string())
    );
    bundle.add_resource("x = Second\ny = Y\n").expect("adds");
    assert_eq!(
        bundle.format_with_args("x", &[], None).expect("formats"),
        Some("First".to_string())
    );
    assert_eq!(
        bundle.format_with_args("y", &[], None).expect("formats"),
        Some("Y".to_string())
    );
    let types: Vec<String> = bundle.errors().iter().map(|e| e.error_type.clone()).collect();
    assert_eq!(types, vec!["Overriding".to_string()]);
}
