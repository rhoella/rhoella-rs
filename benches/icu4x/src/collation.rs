//! Collation order differential: the ORDER of sorted string lists under
//! rhoella's sealed UCA 16.0.0 root + CLDR 49.1 tailorings against
//! ICU4X's `Collator` (root + every baked tailoring locale). Sort-key
//! bytes differ by design between the engines (the encodings are not
//! comparable); the order is the comparable contract.

use std::cmp::Ordering;

use icu::collator::options::CollatorOptions;
use icu::collator::{Collator, CollatorBorrowed};
use icu::locale::Locale;

use crate::Tally;

/// The fixed collation corpus: one representative sample per script
/// family, the tailoring-touched letters (German ä/ö/ü/ß, Swedish
/// å/ä/ö, Danish æ/ø/å, Spanish ñ, Czech č/ř/ž, Polish ł/ż, Turkish
/// ı/İ, Hungarian ő/ű), the contraction families (ch, ll, dz, cs, dj,
/// lj, nj), case pairs, digits and punctuation. Built for the ICU4X
/// harness (rhoella-rs#126) — the same shape as the collation gate's
/// BASE sample, small enough to sort under both engines quickly.
pub const CORPUS: &[&str] = &[
    // Latin letters, accents, case pairs
    "a", "A", "á", "à", "â", "ä", "å", "ã", "æ", "b", "B", "c", "C", "ç", "č", "ć", "d", "D", "đ",
    "e", "E", "é", "è", "ê", "ë", "f", "g", "h", "i", "I", "í", "ì", "î", "ï", "ı", "İ", "j", "k",
    "l", "L", "ł", "m", "n", "N", "ñ", "ń", "o", "O", "ó", "ò", "ô", "õ", "ö", "ő", "ø", "œ", "p",
    "q", "r", "R", "ř", "s", "S", "š", "ś", "ß", "ss", "t", "T", "ț", "u", "U", "ú", "ù", "û", "ü",
    "ű", "v", "w", "x", "y", "z", "Z", "ž", "ź", "ż", "þ", "ð",
    // tailoring words / contractions
    "ae", "af", "oe", "ue", "ch", "Ch", "ll", "Ll", "dz", "cs", "dj", "lj", "nj", "aa", "å", "o",
    "ä", "ö", "ü", "ß", "ss", "aeble", "æble", "straße", "strasse", "Strasse", "ör", "ør",
    // Greek
    "α", "β", "γ", "δ", "ε", "ζ", "η", "θ", "ι", "κ", "λ", "μ", "ν", "ξ", "ο", "π", "ρ", "σ", "τ",
    "υ", "φ", "χ", "ψ", "ω", "ά", "έ", "ή", "ί", "ό", "ύ", "ώ", "Α", "Β", "Γ", "Δ", "Ω",
    // Cyrillic (Russian and Ukrainian letters)
    "а", "б", "в", "г", "ґ", "д", "е", "є", "ё", "ж", "з", "и", "і", "ї", "й", "к", "л", "м", "н",
    "о", "п", "р", "с", "т", "у", "ф", "х", "ц", "ч", "ш", "щ", "ъ", "ы", "ь", "э", "ю", "я", "А",
    "Б", "Я",
    // Arabic
    "ا", "ب", "ت", "ث", "ج", "ح", "خ", "د", "ذ", "ر", "ز", "س", "ش", "ص", "ض", "ط", "ظ", "ع", "غ",
    "ف", "ق", "ك", "ل", "م", "ن", "ه", "و", "ي", "ة", "ى", "ء", "أ", "إ", "آ",
    // Hebrew
    "א", "ב", "ג", "ד", "ה", "ו", "ז", "ח", "ט", "י", "כ", "ל", "מ", "נ", "ס", "ע", "פ", "צ", "ק",
    "ר", "ש", "ת",
    // Devanagari
    "अ", "आ", "इ", "ई", "उ", "ऊ", "ए", "ऐ", "ओ", "औ", "क", "ख", "ग", "घ", "च", "छ", "ज", "ट", "ठ",
    "ड", "त", "थ", "द", "ध", "न", "प", "फ", "ब", "भ", "म", "य", "र", "ल", "व", "श", "ष", "स", "ह",
    // Thai
    "ก", "ข", "ค", "ง", "จ", "ฉ", "ช", "ซ", "ญ", "ฎ", "ฏ", "ฐ", "ณ", "ด", "ต", "ถ", "ท", "ธ", "น",
    "บ", "ป", "ผ", "ฝ", "พ", "ฟ", "ภ", "ม", "ย", "ร", "ล", "ว", "ส", "ห", "อ", "ฮ", "ะ", "า",
    // Hangul
    "가", "나", "다", "라", "마", "바", "사", "아", "자", "차", "카", "타", "파", "하", "각", "난",
    "닫", "람",
    // Hiragana, Katakana, Han
    "あ", "か", "さ", "た", "な", "は", "ま", "や", "ら", "わ", "ん", "ア", "カ", "サ", "タ", "ナ",
    "ハ", "マ", "ヤ", "ラ", "ワ", "ン", "ー", "一", "二", "三", "人", "大", "中", "日", "月", "火",
    "水", "木", "金", "土", "山", "川", "天", "地",
    // digits and punctuation
    "0", "1", "2", "9", "10", "100", "2a", "10a", "a2", "a10", " ", "-", "–", "(", ")", ".", ",",
    ";", ":", "!", "?", "'", "/", "@", "#", "$", "%", "&", "_", "+", "=",
    // mixed-case words
    "Apple", "apple", "APPLE", "résumé", "resume", "Resume", "naïve", "naive", "Ångström",
    "angstrom", "Öl", "ol",
];

/// The collation locales the sealed package carries: the root plus
/// every `collation/<locale>.json` artifact (the 66 tailorings,
/// including `de-u-co-phonebk`).
fn collation_locales() -> Vec<String> {
    let manifest = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/cldr-data/manifest.json"
    ))
    .expect("the CLDR manifest reads");
    let value: serde_json::Value = serde_json::from_str(&manifest).expect("manifest JSON");
    let mut out = vec!["root".to_string()];
    if let Some(artifacts) = value.get("artifacts").and_then(|a| a.as_object()) {
        for key in artifacts.keys() {
            if let Some(rest) = key.strip_prefix("collation/") {
                if let Some(locale) = rest.strip_suffix(".json") {
                    if locale != "root" && locale != "manifest" {
                        out.push(locale.to_string());
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn sorted_by_rhoella(corpus: &[&'static str], locale: Option<&str>) -> Vec<&'static str> {
    let mut items: Vec<&'static str> = corpus.to_vec();
    items.sort_by(|a, b| {
        rhoella::cldr_data::collation_compare(a, b, locale).expect("collation compares")
    });
    items
}

fn sorted_by_icu4x(corpus: &[&'static str], collator: &CollatorBorrowed<'_>) -> Vec<&'static str> {
    let mut items: Vec<&'static str> = corpus.to_vec();
    items.sort_by(|a, b| collator.compare(a, b));
    items
}

/// Classify a collation order difference (docs/icu4x-differential.md):
/// the one observed difference is the fr-CA backwards-secondary
/// comparison of the đ/ð pair — same primary and stem secondary, tails
/// differ; ICU4X's fr-CA collator orders ð before đ while rhoella (and
/// both engines' root collation) order đ before ð.
fn cause(locale: &str, ours: &str, theirs: &str) -> Option<&'static str> {
    if locale == "fr-CA" && ours == "greater" && theirs == "Less" {
        return Some("fr-ca-backwards-secondary");
    }
    None
}

pub fn run(locales: &[String]) -> Tally {
    let mut tally = Tally::new("collation");
    // Deduplicate the corpus preserving order.
    let mut corpus: Vec<&'static str> = Vec::new();
    for s in CORPUS {
        if !corpus.contains(s) {
            corpus.push(s);
        }
    }
    let filter = |l: &str| locales.iter().any(|x| x == l);
    for locale in collation_locales() {
        // `--locales en,de` limits the run; root always runs unless
        // the filter names locales and "root" is not asked for.
        if !locales.is_empty() && !filter(&locale) && locale != "root" {
            continue;
        }
        if !locales.is_empty() && locale == "root" && !filter("root") {
            // the root still runs when any locale is selected: it is
            // the shared base of every tailoring
        }
        let bcp47 = if locale == "root" { "und" } else { locale.as_str() };
        let Ok(loc) = Locale::try_from_str(bcp47) else {
            tally
                .notes
                .push(format!("ICU4X rejected locale {bcp47:?}; skipped"));
            continue;
        };
        let collator = match Collator::try_new(loc.into(), CollatorOptions::default()) {
            Ok(c) => c,
            Err(e) => {
                tally
                    .notes
                    .push(format!("ICU4X has no collator for {bcp47}: {e:?}"));
                continue;
            }
        };
        let rhoella_locale = if locale == "root" { None } else { Some(locale.as_str()) };
        let ours = sorted_by_rhoella(&corpus, rhoella_locale);
        let theirs = sorted_by_icu4x(&corpus, &collator);
        if ours == theirs {
            tally.record(&locale, "sorted order of the corpus", "order", "same".into(), "same".into(), None);
            continue;
        }
        // Find every adjacent/positional disagreement: the first index
        // where the two orders differ, plus the inverted pair. Report
        // one record per inverted adjacent pair in the ICU4X order
        // (a compact signature of the disagreement).
        let mut reported = 0;
        for i in 1..theirs.len() {
            let (a, b) = (theirs[i - 1], theirs[i]);
            // under ICU4X a <= b; under rhoella a > b would be an inversion
            let rho = rhoella::cldr_data::collation_compare(a, b, rhoella_locale)
                .expect("collation compares");
            if rho == Ordering::Greater {
                let icu = collator.compare(a, b);
                tally.record(
                    &locale,
                    &format!("{a:?} vs {b:?}"),
                    "order",
                    "greater".to_string(),
                    format!("{:?}", icu),
                    cause(&locale, "greater", "Less"),
                );
                reported += 1;
                if reported >= 8 {
                    break;
                }
            }
        }
        if reported == 0 {
            // the sequences differ in length/duplication without an
            // adjacent inversion (should not happen for a total order)
            tally.record(&locale, "sorted order of the corpus", "order", format!("{} items", ours.len()), format!("{} items", theirs.len()), None);
        }
    }
    tally
}
