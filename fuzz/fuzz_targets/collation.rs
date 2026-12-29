#![no_main]

//! The collation target (rhoella/rhoella-rs#120): arbitrary strings
//! through the UCA comparator — `collation_sort_key`, `collation_compare`,
//! the runtime-options variants (`collation_sort_key_with`,
//! `collation_compare_with`, `collation_search`) and the options JSON
//! parser (`CollationOptions::from_json_str`).
//!
//! Input shape: `<a>[\0<b>[\0<options json>]]`. The locale is picked
//! from the fixed ladder by `a`'s length so every tailored comparator
//! is exercised. Needs the sealed CLDR fixture (tests/cldr-data); the
//! target is a no-op when it is absent.

use libfuzzer_sys::fuzz_target;
use rhoella::cldr_data;
use rhoella::CollationOptions;
use std::path::Path;
use std::sync::OnceLock;

static READY: OnceLock<bool> = OnceLock::new();

fn ready() -> bool {
    *READY.get_or_init(|| {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/cldr-data");
        dir.is_dir() && cldr_data::load_cldr_data(&dir).is_ok()
    })
}

const LOCALES: [Option<&str>; 7] = [
    None,
    Some("en"),
    Some("ja"),
    Some("de"),
    Some("sv"),
    Some("ar"),
    Some("zh-Hant"),
];

fuzz_target!(|data: &[u8]| {
    if !ready() {
        return;
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let mut parts = text.splitn(3, '\0');
    let a = parts.next().unwrap_or("");
    let b = parts.next().unwrap_or("");
    let options = parts.next();
    let default_options = CollationOptions::default();
    let parsed_options = options.and_then(|json| CollationOptions::from_json_str(json).ok());
    let options = parsed_options.as_ref().unwrap_or(&default_options);
    let locale = LOCALES[a.len() % LOCALES.len()];

    let _ = cldr_data::collation_sort_key(a, locale);
    let _ = cldr_data::collation_compare(a, b, locale);
    let _ = cldr_data::collation_sort_key_with(a, locale, options);
    let _ = cldr_data::collation_compare_with(a, b, locale, options);
    let _ = cldr_data::collation_search(a, b, locale, options);
});
