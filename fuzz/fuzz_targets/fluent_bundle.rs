#![no_main]

//! The Fluent bundle target (rhoella/rhoella-rs#120): arbitrary bytes
//! through the FTL parser and the resolution paths — `Bundle::add_resource`
//! and `parse`, then `format` / `format_with_args` /
//! `format_into_with_args` for every listed message id and attribute,
//! plus `has_message` and the listing API.
//!
//! Input shape: `<FTL source>` optionally followed by a NUL and the
//! variables — `name=value` entries separated by NUL (up to 16).

use libfuzzer_sys::fuzz_target;
use rhoella::Bundle;
use std::collections::HashMap;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let (source, arg_text) = match text.split_once('\0') {
        Some((source, args)) => (source, args),
        None => (text, ""),
    };
    let mut vars: HashMap<String, String> = HashMap::new();
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    for pair in arg_text.split('\0').take(16) {
        if let Some((name, value)) = pair.split_once('=') {
            vars.insert(name.to_string(), value.to_string());
            pairs.push((name, value));
        }
    }

    let _ = rhoella::parse(source);

    let mut bundle = Bundle::new();
    bundle.set_locale("en");
    let _ = bundle.add_resource(source);

    for id in bundle.message_ids() {
        let _ = bundle.has_message(&id);
        let _ = bundle.format(&id, &vars, None);
        let _ = bundle.format_with_args(&id, &pairs, None);
        let mut out = String::new();
        let _ = bundle.format_into_with_args(&id, &pairs, None, &mut out);
        for attribute in bundle.message_attributes(&id) {
            let _ = bundle.format(&id, &vars, Some(&attribute));
            let _ = bundle.format_with_args(&id, &pairs, Some(&attribute));
        }
    }

    // Lookups the message never declared, with and without an attribute.
    let _ = bundle.format(source, &vars, None);
    let _ = bundle.format_with_args(source, &pairs, Some("attr"));
});
