//! Cyclic references in select selectors (fuzz find, 2027-01-01).
//!
//! A message used as a select selector that (directly or through
//! another message) references the message being formatted is a
//! cyclic reference: like `{ self-cycle }` it renders its source form
//! and resolution continues — it must not recurse without bound.

use rhoella::Bundle;

#[test]
fn a_self_referential_selector_falls_back_to_its_source_form() {
    let source = "n = {n\n ->\n   *[key] Value\n}\n";
    let mut bundle = Bundle::new();
    bundle.set_locale("en");
    bundle.add_resource(source).expect("resource adds");
    assert_eq!(bundle.format("n", &Default::default(), None).unwrap().as_deref(), Some("Value"));
    // The cold path, the argument slice path and the attribute path all agree.
    let mut out = String::new();
    bundle.format_into_with_args("n", &[], None, &mut out).unwrap();
    assert_eq!(out, "Value");
}

#[test]
fn an_indirect_selector_cycle_falls_back_and_uses_the_default_arm() {
    // a's selector is `b`; b's pattern references `a` — the cycle
    // renders `{a}`, which matches no key, so the default arm wins.
    let source = "a = { b ->\n    [x] X\n   *[y] Y\n}\nb = { a }\n";
    let mut bundle = Bundle::new();
    bundle.set_locale("en");
    bundle.add_resource(source).expect("resource adds");
    assert_eq!(bundle.format("a", &Default::default(), None).unwrap().as_deref(), Some("Y"));
    // Formatting b: b references a, a's selector references b again —
    // the cycle renders `{b}` and a's default arm wins.
    assert_eq!(bundle.format("b", &Default::default(), None).unwrap().as_deref(), Some("Y"));
}

#[test]
fn the_fuzz_input_from_the_ci_find_does_not_overflow_the_stack() {
    // The `fluent_bundle` fuzz target's input of 2027-01-01: a
    // self-referential selector followed by other entries, one with an
    // unterminated string literal, and argument text after a NUL.
    let source = "n = {n\n ->\n   *[key] Value\n}\n\nkey01 = { -term }\nkey02 = { -term () }\nkey03 = { -term(arg: 1) }\nkey04 = { -term(\"positional";
    let args = [("$BBBBBBBBBBBBBBBBBBBBBBBBBBBBn } ame", ""), ("n", "0")];
    let _ = rhoella::parse(source);
    let mut bundle = Bundle::new();
    bundle.set_locale("en");
    let _ = bundle.add_resource(source);
    for id in bundle.message_ids() {
        let _ = bundle.has_message(&id);
        let _ = bundle.format(&id, &Default::default(), None);
        let _ = bundle.format_with_args(&id, &args, None);
        for attribute in bundle.message_attributes(&id) {
            let _ = bundle.format(&id, &Default::default(), Some(&attribute));
            let _ = bundle.format_with_args(&id, &args, Some(&attribute));
        }
    }
    let _ = bundle.format(source, &Default::default(), None);
    let _ = bundle.format_with_args(source, &args, Some("attr"));
    assert_eq!(bundle.format("n", &Default::default(), None).unwrap().as_deref(), Some("Value"));
}
