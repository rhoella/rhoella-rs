//! The bundle API surface (the reference's spec/bundle_api_spec.rb):
//! public messages only, partial messages counted, the first
//! definition winning with an Overriding record, and parser
//! junk/degenerate shapes recorded — never silently accepted.

use rhoella::Bundle;
use std::collections::HashMap;

#[test]
fn has_message_counts_public_messages_only() {
    let mut bundle = Bundle::new();
    bundle
        .add_resource("foo = Foo\nbar =\n    .attr = Bar Attr\n-term = Term")
        .expect("parses");
    assert!(bundle.has_message("foo"));
    assert!(bundle.has_message("bar"));
    assert!(!bundle.has_message("-term"));
    assert!(!bundle.has_message("missing"));
    assert!(!bundle.has_message("-missing"));
}

#[test]
fn has_message_rejects_junk_and_the_degenerate_shapes() {
    let mut bundle = Bundle::new();
    bundle
        .add_resource("err1 =\nerr2 = {}\nerr3 =\n    .attr =\n")
        .expect("parses");
    assert!(!bundle.has_message("err1"));
    assert!(!bundle.has_message("err2"));
    assert!(!bundle.has_message("err3"));
}

#[test]
fn a_partial_message_with_a_dropped_broken_attribute_counts() {
    let mut bundle = Bundle::new();
    bundle
        .add_resource("err4 =\n    .attr1 = Attr\n    .attr2 = {}\n")
        .expect("parses");
    assert!(bundle.has_message("err4"));
    let vars = HashMap::new();
    assert_eq!(
        bundle
            .format("err4", &vars, Some("attr1"))
            .expect("resolves"),
        Some("Attr".to_string())
    );
}

#[test]
fn a_duplicate_id_records_overriding_and_keeps_the_first() {
    let mut bundle = Bundle::new();
    bundle.add_resource("key = Foo").expect("parses");
    bundle.add_resource("key = Bar").expect("parses");
    assert_eq!(
        bundle
            .format("key", &HashMap::new(), None)
            .expect("resolves"),
        Some("Foo".to_string())
    );
    assert_eq!(
        bundle
            .errors()
            .iter()
            .map(|e| e.error_type.as_str())
            .collect::<Vec<_>>(),
        vec!["Overriding"]
    );
}

#[test]
fn a_duplicate_registration_records_overriding_and_keeps_the_first() {
    let mut bundle = Bundle::new();
    bundle.register(
        "SUM",
        std::sync::Arc::new(|args: &[String], _: &HashMap<String, String>| Ok(args.join("+"))),
    );
    bundle.register(
        "SUM",
        std::sync::Arc::new(|args: &[String], _: &HashMap<String, String>| Ok(args.join("-"))),
    );
    bundle
        .add_resource("total = { SUM(1, 2) }")
        .expect("parses");
    assert_eq!(
        bundle
            .format("total", &HashMap::new(), None)
            .expect("resolves"),
        Some("1+2".to_string())
    );
    assert_eq!(
        bundle
            .errors()
            .iter()
            .map(|e| e.error_type.as_str())
            .collect::<Vec<_>>(),
        vec!["Overriding"]
    );
}

#[test]
fn parser_errors_record_for_junk_and_degenerate_entries() {
    let mut bundle = Bundle::new();
    bundle
        .add_resource(
            "err1 =\nerr2 = {}\nerr3 =\n    .attr =\nerr4 =\n    .attr1 = Attr\n    .attr2 = {}\n",
        )
        .expect("parses");
    assert_eq!(
        bundle
            .errors()
            .iter()
            .map(|e| e.error_type.as_str())
            .collect::<Vec<_>>(),
        vec!["Parser", "Parser", "Parser", "Parser"]
    );
}

#[test]
fn a_clean_resource_records_nothing() {
    let mut bundle = Bundle::new();
    bundle.add_resource("foo = Foo").expect("parses");
    assert!(bundle.errors().is_empty());
}

#[test]
fn the_catalog_listing_is_first_seen_first_definition_wins() {
    let mut bundle = Bundle::new();
    bundle
        .add_resource("foo = Foo\n    .zeta = Z\n    .alpha = A\n-term = Term\n")
        .expect("parses");
    bundle
        .add_resource("bar = Bar\nfoo = Again\n")
        .expect("parses");
    let expected_ids = vec!["foo".to_string(), "-term".to_string(), "bar".to_string()];
    let expected_attrs = vec!["alpha".to_string(), "zeta".to_string()];
    assert_eq!(bundle.message_ids(), expected_ids);
    assert_eq!(bundle.message_attributes("foo"), expected_attrs);
    assert!(bundle.message_attributes("-term").is_empty());
    assert!(bundle.message_attributes("missing").is_empty());

    // The lazy fold to the id index (first format) lists the same.
    let _ = bundle
        .format("foo", &HashMap::new(), None)
        .expect("formats");
    assert_eq!(bundle.message_ids(), expected_ids);
    assert_eq!(bundle.message_attributes("foo"), expected_attrs);
    assert!(bundle.message_attributes("-term").is_empty());
    assert!(bundle.message_attributes("missing").is_empty());
}
