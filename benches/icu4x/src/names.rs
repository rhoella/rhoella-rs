//! Display-name differential: rhoella's `display_name` against ICU4X
//! `icu::experimental::displaynames` (language, script and territory
//! over the baked locales). ICU4X 2.4 carries no currency display
//! names (its displaynames module has language, script, region, variant
//! and locale names only) — recorded as a not-applicable row rather
//! than compared.

use icu::experimental::displaynames::multi::{
    LanguageDisplayNames, RegionDisplayNames, ScriptDisplayNames,
};
use icu::experimental::displaynames::{DisplayNamesOptions, Fallback};
use icu::locale::subtags::{Language, Region, Script};
use icu::locale::Locale;

use crate::Tally;

pub const LANGUAGES: &[&str] = &[
    "en", "fr", "de", "es", "pt", "it", "nl", "ru", "uk", "pl", "cs", "sv", "da", "fi", "nb",
    "tr", "el", "he", "ar", "fa", "ur", "hi", "bn", "ta", "te", "mr", "gu", "kn", "ml", "pa",
    "th", "vi", "id", "ms", "fil", "ja", "ko", "zh", "sw", "am", "yo", "ig", "ha", "zu", "xh",
    "af", "ca", "eu", "gl", "cy", "ga", "is", "et", "lv", "lt", "sk", "sl", "hr", "sr", "bs",
    "mk", "bg", "ro", "hu", "sq", "hy", "ka", "az", "kk", "uz", "ky", "mn", "km", "lo", "my",
    "si", "ne", "ps", "so", "rw",
];

pub const SCRIPTS: &[&str] = &[
    "Latn", "Cyrl", "Arab", "Grek", "Hebr", "Deva", "Beng", "Guru", "Gujr", "Orya", "Taml",
    "Telu", "Knda", "Mlym", "Sinh", "Thai", "Laoo", "Mymr", "Khmr", "Tibt", "Geor", "Armn",
    "Hang", "Hani", "Hira", "Kana", "Hans", "Hant", "Jpan", "Kore", "Ethi", "Mong", "Syrc",
    "Thaa", "Copt", "Runr",
];

pub const TERRITORIES: &[&str] = &[
    "US", "GB", "FR", "DE", "ES", "IT", "NL", "BE", "CH", "AT", "PT", "SE", "NO", "DK", "FI",
    "IS", "IE", "PL", "CZ", "SK", "HU", "RO", "BG", "GR", "TR", "RU", "UA", "RS", "HR", "SI",
    "LT", "LV", "EE", "AL", "MK", "BA", "CA", "MX", "BR", "AR", "CL", "CO", "PE", "AU", "NZ",
    "ZA", "NG", "KE", "EG", "MA", "SA", "AE", "IL", "IR", "PK", "IN", "BD", "LK", "NP", "MM",
    "TH", "VN", "MY", "SG", "ID", "PH", "CN", "TW", "HK", "JP", "KR", "MN", "KZ", "GE", "AM",
    "001", "150", "419",
];

fn show(v: Option<String>) -> String {
    v.unwrap_or_else(|| "(none)".to_string())
}

/// Classify a display-name difference (docs/icu4x-differential.md):
/// the one observed difference class is ICU4X 2.4's compiled
/// displaynames data lacking the English script display name for Thai
/// (it returns none while CLDR 49.1 / rhoella give "Thai"; every other
/// script code in the corpus agrees).
fn cause(kind: &str, code: &str, _locale: &str, _ours: &str, theirs: &str) -> Option<&'static str> {
    if kind == "script" && code == "Thai" && theirs == "(none)" {
        return Some("icu4x-data-gap");
    }
    None
}

pub fn run(locales: &[String]) -> Tally {
    let mut tally = Tally::new("names");
    let mut opts = DisplayNamesOptions::default();
    opts.fallback = Fallback::None;
    let mut codes_ok = (0usize, 0usize, 0usize);
    for locale in locales {
        let Ok(loc) = Locale::try_from_str(locale) else {
            continue;
        };
        let lang_names = LanguageDisplayNames::try_new(loc.clone().into(), opts).ok();
        let script_names = ScriptDisplayNames::try_new(loc.clone().into(), opts).ok();
        let region_names = RegionDisplayNames::try_new(loc.clone().into(), opts).ok();
        if let Some(names) = &lang_names {
            for code in LANGUAGES {
                let Ok(lang) = Language::try_from_str(code) else {
                    continue;
                };
                let theirs = names.of(lang).map(str::to_string);
                let ours = rhoella::display_name(code, locale, "language").ok().flatten();
                let (o, t) = (show(ours), show(theirs));
                let c = if o == t { None } else { cause("language", code, locale, &o, &t) };
                tally.record(locale, &format!("language {code}"), "name", o, t, c);
                codes_ok.0 += 1;
            }
        } else {
            tally.notes.push(format!("ICU4X LanguageDisplayNames unavailable for {locale}"));
        }
        if let Some(names) = &script_names {
            for code in SCRIPTS {
                let Ok(script) = Script::try_from_str(code) else {
                    continue;
                };
                let theirs = names.of(script).map(str::to_string);
                let ours = rhoella::display_name(code, locale, "script").ok().flatten();
                let (o, t) = (show(ours), show(theirs));
                let c = if o == t { None } else { cause("script", code, locale, &o, &t) };
                tally.record(locale, &format!("script {code}"), "name", o, t, c);
                codes_ok.1 += 1;
            }
        } else {
            tally.notes.push(format!("ICU4X ScriptDisplayNames unavailable for {locale}"));
        }
        if let Some(names) = &region_names {
            for code in TERRITORIES {
                let Ok(region) = Region::try_from_str(code) else {
                    continue;
                };
                let theirs = names.of(region).map(str::to_string);
                let ours = rhoella::display_name(code, locale, "territory").ok().flatten();
                let (o, t) = (show(ours), show(theirs));
                let c = if o == t { None } else { cause("territory", code, locale, &o, &t) };
                tally.record(locale, &format!("territory {code}"), "name", o, t, c);
                codes_ok.2 += 1;
            }
        } else {
            tally.notes.push(format!("ICU4X RegionDisplayNames unavailable for {locale}"));
        }
    }
    // The currency kind: ICU4X 2.4 displaynames has no currency names.
    tally.notes.push(format!(
        "currency display names: not applicable — ICU4X 2.4 displaynames carries language/script/region/variant/locale names; no currency names (compared language {}×, script {}×, territory {}× codes × locales)",
        codes_ok.0, codes_ok.1, codes_ok.2
    ));
    tally
}
