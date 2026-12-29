#![no_main]

//! The RBNF target (rhoella/rhoella-rs#120): arbitrary number text,
//! locale and ruleset names through `spellout_decimal`, `ordinal_decimal`
//! and (for integer-parsable numbers) `spellout` / `ordinal` — the rule
//! parser and the number spelling.
//!
//! Input shape: `<number>\0<locale>\0<ruleset>` (missing parts default
//! to `1`, `en`, `spellout-cardinal`). Needs the sealed CLDR fixture
//! (tests/cldr-data); the target is a no-op when it is absent.

use libfuzzer_sys::fuzz_target;
use rhoella::cldr_data;
use std::path::Path;
use std::sync::OnceLock;

static READY: OnceLock<bool> = OnceLock::new();

fn ready() -> bool {
    *READY.get_or_init(|| {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/cldr-data");
        dir.is_dir() && cldr_data::load_cldr_data(&dir).is_ok()
    })
}

fuzz_target!(|data: &[u8]| {
    if !ready() {
        return;
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let mut parts = text.splitn(3, '\0');
    let number = parts.next().unwrap_or("");
    let locale = parts.next().unwrap_or("en");
    let ruleset = parts.next().unwrap_or("spellout-cardinal");

    let _ = rhoella::spellout_decimal(number, locale, ruleset);
    let _ = rhoella::ordinal_decimal(number, locale, ruleset);
    if let Ok(value) = number.trim().parse::<i128>() {
        let _ = rhoella::spellout(value, locale, ruleset);
        let _ = rhoella::ordinal(value, locale, ruleset);
    }
});
