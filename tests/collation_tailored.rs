//! Cross-leg key parity (rhoella#38): the Rust core's tailored sort keys
//! must be byte-identical to the Ruby reference's. The goldens cover
//! every sealed collation locale — the root table plus all 65
//! tailorings — probed with each locale's own tailored weight keys, a
//! shared cross-script corpus and the original stress words; generated
//! by tools/collation_goldens.rb in the Ruby reference repository
//! against the same sealed fixture bytes.

use rhoella::cldr_data;
use std::path::Path;

#[test]
fn tailored_sort_keys_are_byte_identical_to_the_ruby_reference() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");

    let goldens: Vec<(String, Vec<(String, String)>)> = serde_json::from_str(
        &std::fs::read_to_string("tests/collation/goldens.json").expect("goldens"),
    )
    .expect("goldens parse");

    for (locale, cases) in &goldens {
        for (word, want) in cases {
            let got = cldr_data::collation_sort_key(
                word,
                if locale == "root" { None } else { Some(locale) },
            )
            .expect("key");
            let got = got.iter().map(|b| format!("{b:02x}")).collect::<String>();
            assert_eq!(&got, want, "key mismatch for {word:?} under {locale}");
        }
    }
}
