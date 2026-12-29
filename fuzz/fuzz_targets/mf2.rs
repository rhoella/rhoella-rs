#![no_main]

//! The MessageFormat 2 target (rhoella/rhoella-rs#120): arbitrary source
//! through `mf2_format`, `mf2_format_with`, `mf2_format_parts` and the
//! host-function entry points (`mf2_format_with_functions`,
//! `mf2_format_parts_with_functions`) under both bidi strategies.
//!
//! Input shape: `<MF2 source>` optionally followed by a NUL and the
//! params — `name=value` entries separated by NUL (up to 8); a value
//! prefixed `n:` is a number, `b:true` / `b:false` a boolean, anything
//! else text.

use libfuzzer_sys::fuzz_target;
use rhoella::{Mf2BidiIsolation, Mf2HostFunctions, Mf2Value};
use std::collections::HashMap;

fn parse_value(value: &str) -> Mf2Value {
    if let Some(number) = value.strip_prefix("n:") {
        Mf2Value::Number(number.parse().unwrap_or(0.0))
    } else if value == "b:true" {
        Mf2Value::Bool(true)
    } else if value == "b:false" {
        Mf2Value::Bool(false)
    } else {
        Mf2Value::Text(value.to_string())
    }
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let (source, arg_text) = match text.split_once('\0') {
        Some((source, args)) => (source, args),
        None => (text, ""),
    };
    let mut params: HashMap<String, Mf2Value> = HashMap::new();
    for pair in arg_text.split('\0').take(8) {
        if let Some((name, value)) = pair.split_once('=') {
            params.insert(name.to_string(), parse_value(value));
        }
    }

    let _ = rhoella::mf2_format(source, &params, "en");
    let _ = rhoella::mf2_format_with(source, &params, "en", Mf2BidiIsolation::Default);
    let _ = rhoella::mf2_format_with(source, &params, "en", Mf2BidiIsolation::None);
    let _ = rhoella::mf2_format_parts(source, &params, "en", Mf2BidiIsolation::Default);
    let _ = rhoella::mf2_format_parts(source, &params, "en", Mf2BidiIsolation::None);

    let functions: Mf2HostFunctions = HashMap::new();
    let _ = rhoella::mf2_format_with_functions(
        source,
        &params,
        "en",
        Mf2BidiIsolation::Default,
        &functions,
    );
    let _ = rhoella::mf2_format_parts_with_functions(
        source,
        &params,
        "ar",
        Mf2BidiIsolation::None,
        &functions,
    );
});
