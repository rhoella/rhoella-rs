//! The XLIFF 2.2 round-trip (rhoella/rhoella#464) in the Rust core: the
//! `rhoella::xliff` writer, reader and mapping tables, the committed
//! 26-case corpus replayed byte-for-byte against the Ruby reference
//! outputs (`tests/xliff-golden.json`), the CLI `rhoella xliff
//! export|import` contract (the gem CLI's lines and exit codes) and the
//! vendored FTL corpus sweep.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use rhoella::cldr_data;
use rhoella::xliff::{self, ExportOptions, XliffError};
use rhoella::Mf2BidiIsolation;
use serde_json::Value as Json;

const CORPUS: &str = "xliff-corpus.json";
const GOLDEN: &str = "xliff-golden.json";

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join(name),
    )
    .unwrap_or_else(|e| panic!("read fixture {name}: {e}"))
}

fn pgs_switch(xml: &str) -> Option<String> {
    let marker = "pgs:switch=\"";
    let start = xml.find(marker)? + marker.len();
    let end = xml[start..].find('"')? + start;
    Some(xml[start..end].to_string())
}

fn pgs_cases(xml: &str) -> Vec<String> {
    let marker = "pgs:case=\"";
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find(marker) {
        let start = i + marker.len();
        let end = rest[start..].find('"').expect("closing quote") + start;
        out.push(rest[start..end].to_string());
        rest = &rest[end..];
    }
    out
}

fn ftl_args(params: &Json) -> Vec<(String, String)> {
    params
        .as_object()
        .expect("params object")
        .iter()
        .map(|(k, v)| {
            let value = match v {
                Json::String(s) => s.clone(),
                other => other.to_string(),
            };
            (k.clone(), value)
        })
        .collect()
}

fn format_ftl(source: &str, id: &str, params: &Json, attribute: Option<&str>) -> String {
    let args = ftl_args(params);
    let refs: Vec<(&str, &str)> = args
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let mut bundle = rhoella::Bundle::new();
    bundle.set_locale("en-US");
    bundle.add_resource(source).expect("resource adds");
    bundle
        .format_with_args(id, &refs, attribute)
        .expect("formats")
        .expect("a value")
}

fn mf2_args(params: &Json) -> std::collections::HashMap<String, rhoella::Mf2Value> {
    let mut out = std::collections::HashMap::new();
    for (k, v) in params.as_object().expect("params object") {
        let value = match v {
            Json::String(s) => rhoella::Mf2Value::Text(s.clone()),
            Json::Number(n) => rhoella::Mf2Value::Number(n.as_f64().expect("number")),
            Json::Bool(b) => rhoella::Mf2Value::Bool(*b),
            other => panic!("unexpected param {other:?}"),
        };
        out.insert(k.clone(), value);
    }
    out
}

fn format_mf2(source: &str, params: &Json) -> String {
    let args = mf2_args(params);
    let formatted = rhoella::mf2_format_with(source, &args, "en-US", Mf2BidiIsolation::None)
        .expect("mf2 formats");
    assert!(formatted.errors.is_empty(), "mf2 errors: {:?}", formatted.errors);
    formatted.text
}

// ---------------------------------------------------------------------------
// The committed corpus: byte-for-byte against the Ruby reference outputs.
// ---------------------------------------------------------------------------

#[test]
fn the_committed_corpus_round_trips_and_matches_the_reference_bytes() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let corpus: Json = serde_json::from_str(&fixture(CORPUS)).expect("corpus JSON");
    let golden: Json = serde_json::from_str(&fixture(GOLDEN)).expect("golden JSON");
    let cases = corpus["cases"].as_array().expect("cases");
    let goldens = golden["cases"].as_array().expect("golden cases");
    assert_eq!(cases.len(), 26);
    assert_eq!(goldens.len(), cases.len());
    for (case, gold) in cases.iter().zip(goldens) {
        let name = case["name"].as_str().expect("name");
        assert_eq!(gold["name"].as_str().expect("golden name"), name);
        let format = case["format"].as_str().expect("format");
        let kinds: Vec<(String, String)> = case["kinds"]
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().expect("kind").to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let options = ExportOptions {
            format: format.to_string(),
            id: None,
            source_language: "en".to_string(),
            target_language: None,
            original: None,
            kinds,
        };
        let exported = xliff::export_with(case["source"].as_str().expect("source"), &options)
            .unwrap_or_else(|e| panic!("{name}: export failed: {}", e.message()));
        assert_eq!(
            exported.text,
            gold["xml"].as_str().expect("golden xml"),
            "{name}: exported XML differs from the Ruby reference"
        );
        assert_eq!(exported.format, "xliff");
        assert_eq!(exported.id.as_deref(), Some("f1"));
        let expected_losses: Vec<(String, String, String)> = gold["export_losses"]
            .as_array()
            .expect("export_losses")
            .iter()
            .map(|l| {
                (
                    l["severity"].as_str().unwrap_or("").to_string(),
                    l["category"].as_str().unwrap_or("").to_string(),
                    l["message"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        let got_losses: Vec<(String, String, String)> = exported
            .losses
            .iter()
            .map(|l| {
                (
                    l.severity.as_str().to_string(),
                    l.category.clone(),
                    l.message.clone(),
                )
            })
            .collect();
        assert_eq!(got_losses, expected_losses, "{name}: export losses");

        let expect = &case["expect"];
        let expect_cats: Vec<String> = expect["losses"]
            .as_array()
            .expect("losses")
            .iter()
            .map(|v| v.as_str().expect("category").to_string())
            .collect();
        let got_cats: Vec<String> = exported.losses.iter().map(|l| l.category.clone()).collect();
        assert_eq!(got_cats, expect_cats, "{name}: loss categories");
        assert_eq!(
            pgs_switch(&exported.text),
            expect["pgs_switch"].as_str().map(|s| s.to_string()),
            "{name}: pgs:switch"
        );
        let expect_cases: Vec<String> = expect["pgs_cases"]
            .as_array()
            .expect("pgs_cases")
            .iter()
            .map(|v| v.as_str().expect("case").to_string())
            .collect();
        assert_eq!(pgs_cases(&exported.text), expect_cases, "{name}: pgs:cases");

        let imported = xliff::import(&exported.text, format)
            .unwrap_or_else(|e| panic!("{name}: import failed: {}", e.message()));
        assert_eq!(
            imported.text,
            gold["imported"].as_str().expect("golden imported"),
            "{name}: imported source differs from the Ruby reference"
        );
        assert!(imported.losses.is_empty(), "{name}: import losses");
        assert_eq!(imported.format, format);
        assert_eq!(imported.id, None);

        let outputs: Vec<String> = case["params"]
            .as_array()
            .expect("params")
            .iter()
            .map(|params| {
                if format == "ftl" {
                    format_ftl(
                        &imported.text,
                        case["id"].as_str().unwrap_or("m"),
                        params,
                        case["attribute"].as_str(),
                    )
                } else {
                    format_mf2(&imported.text, params)
                }
            })
            .collect();
        let expected_outputs: Vec<String> = expect["outputs"]
            .as_array()
            .expect("outputs")
            .iter()
            .map(|v| v.as_str().expect("output").to_string())
            .collect();
        assert_eq!(outputs, expected_outputs, "{name}: round-trip outputs");
    }
}

// ---------------------------------------------------------------------------
// The document shape, options and the pgs:1.0 mapping.
// ---------------------------------------------------------------------------

fn export_ftl(source: &str) -> xliff::XliffResult {
    xliff::export(source, "ftl").expect("export ftl")
}

fn expect_unsupported(result: Result<xliff::XliffResult, XliffError>, needle: &str) {
    match result {
        Err(XliffError::Unsupported(message)) => {
            assert!(message.contains(needle), "message {message:?} lacks {needle:?}");
        }
        other => panic!("expected Unsupported containing {needle:?}, got {other:?}"),
    }
}

fn expect_parse(result: Result<xliff::XliffResult, XliffError>, needle: &str) {
    match result {
        Err(XliffError::Parse(message)) => {
            assert!(message.contains(needle), "message {message:?} lacks {needle:?}");
        }
        other => panic!("expected Parse containing {needle:?}, got {other:?}"),
    }
}

#[test]
fn the_exported_document_is_xliff_2_2_core_with_the_pgs_module() {
    let xml = export_ftl("greeting = Hello, { $who }!\n").text;
    assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"));
    assert!(xml.contains(
        "<xliff xmlns=\"urn:oasis:names:tc:xliff:document:2.2\" xmlns:pgs=\"urn:oasis:names:tc:xliff:pgs:1.0\" "
    ));
    assert!(xml.contains("version=\"2.2\" srcLang=\"en\">"));
    assert!(xml.contains("<file id=\"f1\">"));
    assert!(xml.contains("<unit id=\"greeting\" rh:format=\"ftl\">"));
    assert!(xml.contains("<segment id=\"greeting-1\">"));
    assert!(xml.contains("<source>Hello, <ph id=\"1\" disp=\"$who\"/>!</source>"));

    let options = ExportOptions {
        format: "ftl".to_string(),
        id: Some("doc".to_string()),
        source_language: "fr".to_string(),
        target_language: Some("de".to_string()),
        original: Some("catalog.ftl".to_string()),
        kinds: Vec::new(),
    };
    let custom = xliff::export_with("a = Hi\n", &options).unwrap();
    assert!(custom.text.contains("srcLang=\"fr\" trgLang=\"de\""));
    assert!(custom.text.contains("<file id=\"doc\" original=\"catalog.ftl\">"));

    let mf2 = xliff::export("Hello {$who}", "mf2").unwrap();
    assert!(mf2.text.contains("<unit id=\"m\" rh:format=\"mf2\">"));
    let named = xliff::export_with(
        "Hello {$who}",
        &ExportOptions {
            format: "mf2".to_string(),
            id: Some("hello".to_string()),
            ..ExportOptions::default()
        },
    )
    .unwrap();
    assert!(named.text.contains("<unit id=\"hello\" rh:format=\"mf2\">"));
}

#[test]
fn units_cover_values_attributes_terms_and_notes() {
    let xml = export_ftl("msg = Value\n    .title = Title\n    .alt = Alt\n-term = Term\n").text;
    let ids: Vec<&str> = xml
        .split("<unit id=\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
        .collect();
    assert_eq!(ids, vec!["msg", "msg.title", "msg.alt", "-term"]);

    let attr_only = export_ftl("attr-only =\n    .title = T\n").text;
    assert_eq!(pgs_cases(&attr_only), Vec::<String>::new());
    let ids: Vec<&str> = attr_only
        .split("<unit id=\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
        .collect();
    assert_eq!(ids, vec!["attr-only.title"]);
    assert_eq!(
        xliff::import(&attr_only, "ftl").unwrap().text,
        "attr-only =\n    .title = T\n"
    );

    let noted = export_ftl("# Greeting shown on the home page\n# Second line\ngreeting = Hello\n").text;
    assert!(noted.contains(
        "      <notes>\n        <note appliesTo=\"source\">Greeting shown on the home page\nSecond line</note>\n      </notes>\n"
    ));

    let orphan = export_ftl("# orphan header\n\ngreeting = Hello\n");
    assert_eq!(
        orphan.losses.iter().map(|l| l.category.as_str()).collect::<Vec<_>>(),
        vec!["comment-dropped"]
    );
    assert_eq!(orphan.losses[0].severity, xliff::Severity::Note);

    let comments = export_ftl("# Greeting\nm = Hello\n").text;
    assert_eq!(
        xliff::import(&comments, "ftl").unwrap().text,
        "# Greeting\nm = Hello\n"
    );
}

#[test]
fn inline_codes_are_numbered_per_unit_and_escape_xml() {
    let xml = export_ftl(
        "m = A { $a } B { NUMBER($n, minimumFractionDigits: 2) } C { -term } D { other.attr }\n",
    )
    .text;
    assert!(xml.contains("disp=\"$a\""));
    assert!(xml.contains("disp=\"NUMBER($n, minimumFractionDigits: 2)\""));
    assert!(xml.contains("disp=\"-term\""));
    assert!(xml.contains("disp=\"other.attr\""));
    let xml2 = export_ftl("m = X { $a }\nm2 = Y { $b }\n").text;
    assert_eq!(
        xml2.split("<ph id=\"").skip(1).map(|r| r.split('"').next().unwrap()).collect::<Vec<_>>(),
        vec!["1", "1"]
    );

    let escaped = export_ftl("m = a < b & c > d { $q } \"quoted\"\n").text;
    assert!(escaped.contains("a &lt; b &amp; c &gt; d <ph id=\"1\" disp=\"$q\"/> \"quoted\""));
    let opaque = export_ftl("m = { msg ->\n    [a] A\n   *[b] B\n}\nmsg = M\n").text;
    assert!(opaque.contains("disp=\"{ msg -&gt; [a] A *[other] B }\""));

    // Text and attribute escaping helpers (the Writer's public surface).
    assert_eq!(
        xliff::writer_attr_escape("a\nb\tc\"d&e").unwrap(),
        "a&#10;b&#9;c&quot;d&amp;e"
    );
    assert_eq!(xliff::writer_text_escape("a\rb<c>&").unwrap(), "a&#13;b&lt;c&gt;&amp;");
}

#[test]
fn export_refuses_control_chars_duplicate_ids_and_parse_errors() {
    expect_unsupported(xliff::export("m = abc\u{000B}def\n", "ftl"), "control character");
    expect_unsupported(xliff::export("m = one\nm = two\n", "ftl"), "duplicate message id");
    match xliff::export("junk line\n", "ftl") {
        Err(XliffError::Syntax(message)) => assert!(message.contains("parse errors")),
        other => panic!("expected Syntax, got {other:?}"),
    }
    match xliff::export("{{ unclosed", "mf2") {
        Err(XliffError::Syntax(message)) => assert!(message.contains("MF2 source")),
        other => panic!("expected Syntax, got {other:?}"),
    }
}

#[test]
fn selects_map_to_pgs_switch_and_case() {
    cldr_data::load_cldr_data(Path::new("tests/cldr-data")).expect("fixtures verify");
    let xml = export_ftl("m = { $count ->\n    [one] One item\n   *[other] { $count } items\n}\n").text;
    assert_eq!(pgs_switch(&xml).as_deref(), Some("plural:count"));
    assert_eq!(pgs_cases(&xml), vec!["one", "other"]);
    assert!(xml.contains("pgs:case=\"one\""));

    let text: String = export_ftl(
        "m = You have { $n ->\n    [one] one file\n   *[other] { $n } files\n} in { $dir }.\n",
    )
    .text;
    assert_eq!(pgs_switch(&text).as_deref(), Some("plural:n"));
    assert!(text.contains("<source>You have one file in <ph id=\"1\" disp=\"$dir\"/>.</source>"));
    assert!(text.contains(
        "<source>You have <ph id=\"2\" disp=\"$n\"/> files in <ph id=\"1\" disp=\"$dir\"/>.</source>"
    ));

    let gender = export_ftl("m = { $g ->\n    [feminine] She\n    [masculine] He\n   *[other] They\n}\n").text;
    assert_eq!(pgs_switch(&gender).as_deref(), Some("gender:g"));
    let generic = export_ftl("m = { $k ->\n    [alpha] A\n   *[other] B\n}\n").text;
    assert_eq!(pgs_switch(&generic).as_deref(), Some("select:k"));
    let ordinal = xliff::export_with(
        "m = { $p ->\n    [one] 1st\n   *[other] th\n}\n",
        &ExportOptions {
            format: "ftl".to_string(),
            kinds: vec![("p".to_string(), "ordinal".to_string())],
            ..ExportOptions::default()
        },
    )
    .unwrap()
    .text;
    assert_eq!(pgs_switch(&ordinal).as_deref(), Some("ordinal:p"));
    let numeric = export_ftl("m = { $n ->\n    [0] none\n    [1] one\n   *[other] some\n}\n").text;
    assert_eq!(pgs_switch(&numeric).as_deref(), Some("plural:n"));
    assert_eq!(pgs_cases(&numeric), vec!["0", "1", "other"]);

    let nested = export_ftl(
        "m = { $g ->\n    [male] He has { $n ->\n        [one] one thing\n       *[other] { $n } things\n    }\n   *[other] They have { $n ->\n        [one] one thing\n       *[other] { $n } things\n    }\n}\n",
    )
    .text;
    assert_eq!(pgs_switch(&nested).as_deref(), Some("select:g plural:n"));
    assert_eq!(
        pgs_cases(&nested),
        vec!["male one", "male other", "other one", "other other"]
    );

    let default_key = export_ftl("m = { $n ->\n    [one] 1\n   *[fallback] rest\n}\n").text;
    assert_eq!(pgs_cases(&default_key), vec!["one", "other"]);
    let imported = xliff::import(&default_key, "ftl").unwrap().text;
    assert_eq!(format_ftl(&imported, "m", &serde_json::json!({"n": "9"}), None), "rest");
}

#[test]
fn mf2_selects_map_to_pgs_and_markup_keeps_its_options() {
    let plural = ".input {$count :number}\n.match $count\none {{one}}\n* {{many}}\n";
    let xml = xliff::export(plural, "mf2").unwrap().text;
    assert_eq!(pgs_switch(&xml).as_deref(), Some("plural:count"));
    assert_eq!(pgs_cases(&xml), vec!["one", "other"]);

    let ordinal = ".input {$place :number select=ordinal}\n.match $place\none {{1st}}\n* {{th}}\n";
    assert_eq!(
        pgs_switch(&xliff::export(ordinal, "mf2").unwrap().text).as_deref(),
        Some("ordinal:place")
    );
    let string = ".input {$g :string}\n.match $g\n|feminine| {{She}}\n* {{They}}\n";
    assert_eq!(
        pgs_switch(&xliff::export(string, "mf2").unwrap().text).as_deref(),
        Some("select:g")
    );
    let multi = ".input {$c :number}\n.input {$g :string}\n.match $c $g\none |feminine| {{a}}\none * {{b}}\n* |feminine| {{c}}\n* * {{d}}\n";
    let multi_xml = xliff::export(multi, "mf2").unwrap().text;
    assert_eq!(pgs_switch(&multi_xml).as_deref(), Some("plural:c select:g"));
    assert_eq!(
        pgs_cases(&multi_xml),
        vec!["one feminine", "one other", "other feminine", "other other"]
    );
    let imported = xliff::import(&multi_xml, "mf2").unwrap().text;
    for v in [
        serde_json::json!({"c": 1, "g": "feminine"}),
        serde_json::json!({"c": 1, "g": "x"}),
        serde_json::json!({"c": 5, "g": "feminine"}),
        serde_json::json!({"c": 5, "g": "x"}),
    ] {
        assert_eq!(format_mf2(&imported, &v), format_mf2(multi, &v));
    }
}

#[test]
fn opaque_selects_keep_their_losses_and_still_round_trip() {
    let member = xliff::export(
        "m = { cfg.kind ->\n    [std] standard\n   *[alt] other\n}\ncfg = C\n    .kind = std\n",
        "ftl",
    )
    .unwrap();
    assert_eq!(
        member.losses.iter().map(|l| l.category.as_str()).collect::<Vec<_>>(),
        vec!["select-not-pgs"]
    );
    assert_eq!(pgs_switch(&member.text), None);
    assert!(member.text.contains("disp=\"{ cfg.kind -&gt; [std] standard *[other] other }\""));
    let imported = xliff::import(&member.text, "ftl").unwrap();
    assert!(imported.losses.is_empty());
    assert_eq!(format_ftl(&imported.text, "m", &serde_json::json!({}), None), "standard");

    let spaced = xliff::export("m = { $k ->\n    [a b] X\n   *[other] Y\n}\n", "ftl").unwrap();
    assert_eq!(spaced.losses[0].category, "select-not-pgs");
    assert_eq!(pgs_switch(&spaced.text), None);

    let term = xliff::export(
        "m = { -brand.kind ->\n    [std] s\n   *[alt] a\n}\n-brand = B\n    .kind = std\n",
        "ftl",
    )
    .unwrap();
    assert_eq!(term.losses[0].category, "select-not-pgs");
    assert_eq!(
        format_ftl(&xliff::import(&term.text, "ftl").unwrap().text, "m", &serde_json::json!({}), None),
        "s"
    );

    let collision = xliff::export("m = { $k ->\n    [other] O\n   *[z] Z\n}\n", "ftl").unwrap();
    assert_eq!(collision.losses[0].category, "select-not-pgs");
    let back = xliff::import(&collision.text, "ftl").unwrap().text;
    assert_eq!(format_ftl(&back, "m", &serde_json::json!({"k": "other"}), None), "O");
    assert_eq!(format_ftl(&back, "m", &serde_json::json!({"k": "z"}), None), "Z");
}

#[test]
fn the_segment_cap_and_tuple_mismatches_keep_selects_opaque() {
    let inner = (0..9).map(|j| format!("[k{j}] {j}")).collect::<Vec<_>>().join(" ") + " *[other] o";
    let arms = (0..9)
        .map(|i| format!("[v{i}] {{ $b -> {inner} }}"))
        .collect::<Vec<_>>()
        .join(" ");
    let src = format!("m = {{ $a -> {arms} *[other] z }}\n");
    let capped = xliff::export(&src, "ftl").unwrap();
    assert_eq!(
        capped.losses.iter().map(|l| l.category.as_str()).collect::<Vec<_>>(),
        vec!["pgs-expansion-cap"]
    );
    assert_eq!(pgs_switch(&capped.text), None);
    let imported = xliff::import(&capped.text, "ftl").unwrap().text;
    assert_eq!(
        format_ftl(&imported, "m", &serde_json::json!({"a": "v1", "b": "k2"}), None),
        "2"
    );

    let repeated = xliff::export(
        "m = { $a ->\n    [x] { $a ->\n        [p] P\n       *[q] Q\n    }\n   *[y] { $a ->\n        [p] R\n       *[q] S\n    }\n}\n",
        "ftl",
    )
    .unwrap();
    assert_eq!(
        repeated.losses.iter().map(|l| l.category.as_str()).collect::<Vec<_>>(),
        vec!["select-repeated-variable"]
    );
    assert_eq!(pgs_switch(&repeated.text), None);

    let mismatch = xliff::export(
        "m = { $a ->\n    [x] { $b ->\n        [p] P\n       *[q] Q\n    }\n   *[y] Y\n}\n",
        "ftl",
    )
    .unwrap();
    assert_eq!(
        mismatch.losses.iter().map(|l| l.category.as_str()).collect::<Vec<_>>(),
        vec!["select-tuple-mismatch"]
    );
    assert_eq!(pgs_switch(&mismatch.text), None);
    let back = xliff::import(&mismatch.text, "ftl").unwrap().text;
    assert_eq!(format_ftl(&back, "m", &serde_json::json!({"a": "x", "b": "p"}), None), "P");
    assert_eq!(format_ftl(&back, "m", &serde_json::json!({"a": "y"}), None), "Y");
}

// ---------------------------------------------------------------------------
// Import: targets, foreign shapes, errors.
// ---------------------------------------------------------------------------

#[test]
fn import_rebuilds_selects_and_prefers_targets() {
    let xml = export_ftl("m = { $n ->\n    [one] one\n   *[other] many\n}\n").text;
    let imported = xliff::import(&xml, "ftl").unwrap();
    assert_eq!(imported.text, "m = { $n -> [one] one *[other] many }\n");

    let hello = export_ftl("m = Hello { $who }\n").text;
    let translated = hello.replace(
        "</source>",
        "</source><target>Bonjour { $who }</target>",
    );
    assert!(xliff::import(&translated, "ftl").unwrap().text.contains("Bonjour"));
    assert_eq!(
        xliff::import_with(&translated, "ftl", "source").unwrap().text,
        "m = Hello { $who }\n"
    );
    let translated_ph = hello.replace(
        "<source>Hello <ph id=\"1\" disp=\"$who\"/></source>",
        "<source>Hello <ph id=\"1\" disp=\"$who\"/></source><target>Bonjour <ph id=\"1\" disp=\"$who\"/></target>",
    );
    assert_eq!(
        xliff::import(&translated_ph, "ftl").unwrap().text,
        "m = Bonjour { $who }\n"
    );
}

#[test]
fn import_reads_foreign_shapes() {
    let xml = export_ftl("m = Hi { $who }\n").text;
    let data_ref = xml
        .replace("<ph id=\"1\" disp=\"$who\"/>", "<ph id=\"1\" dataRefStart=\"d1\"/>")
        .replace(
            "      <segment",
            "      <originalData>\n        <data id=\"d1\">$who</data>\n      </originalData>\n      <segment",
        );
    assert_eq!(xliff::import(&data_ref, "ftl").unwrap().text, "m = Hi { $who }\n");

    let ph_text = xml.replace("<ph id=\"1\" disp=\"$who\"/>", "<ph id=\"1\">$who</ph>");
    assert_eq!(xliff::import(&ph_text, "ftl").unwrap().text, "m = Hi { $who }\n");

    let grouped = xml
        .replace("    <unit id=\"m\"", "    <group id=\"g1\">\n    <unit id=\"m\"")
        .replace("    </unit>\n  </file>", "    </unit>\n    </group>\n  </file>");
    assert_eq!(xliff::import(&grouped, "ftl").unwrap().text, "m = Hi { $who }\n");

    let foreign = xml.replace(
        "      <segment id=\"m-1\">",
        "      <mda:metadata xmlns:mda=\"urn:oasis:names:tc:xliff:metadata:2.0\">\n        <mda:metaGroup/>\n      </mda:metadata>\n      <segment id=\"m-1\">",
    );
    assert_eq!(xliff::import(&foreign, "ftl").unwrap().text, "m = Hi { $who }\n");

    let cdata = xml.replace(
        "<source>Hi <ph id=\"1\" disp=\"$who\"/></source>",
        "<source><![CDATA[Hi <there>]]> <ph id=\"1\" disp=\"$who\"/></source>",
    );
    assert!(xliff::import(&cdata, "ftl").unwrap().text.contains("Hi <there>"));
}

#[test]
fn import_accepts_older_versions_and_empty_documents() {
    let xml = export_ftl("m = Hi\n").text;
    for version in ["2.0", "2.1"] {
        let older = xml.replace("version=\"2.2\"", &format!("version=\"{version}\""));
        assert_eq!(xliff::import(&older, "ftl").unwrap().text, "m = Hi\n");
    }
    assert_eq!(xliff::import(&export_ftl("").text, "ftl").unwrap().text, "");
    assert_eq!(
        xliff::import(&export_ftl("# just a comment\n").text, "ftl").unwrap().text,
        ""
    );
}

#[test]
fn import_refuses_the_other_format_and_extra_mf2_units() {
    let ftl_xml = export_ftl("m = Hi\n").text;
    match xliff::import(&ftl_xml, "mf2") {
        Err(XliffError::Unsupported(message)) => assert!(message.contains("cross-format")),
        other => panic!("expected Unsupported, got {other:?}"),
    }
    let mf2_xml = xliff::export("Hi", "mf2").unwrap().text;
    match xliff::import(&mf2_xml, "ftl") {
        Err(XliffError::Unsupported(message)) => assert!(message.contains("cross-format")),
        other => panic!("expected Unsupported, got {other:?}"),
    }
    let two_units = mf2_xml.replace(
        "</unit>",
        "</unit>\n    <unit id=\"m2\"><segment><source>X</source></segment></unit>",
    );
    match xliff::import(&two_units, "mf2") {
        Err(XliffError::Unsupported(message)) => assert!(message.contains("exactly one")),
        other => panic!("expected Unsupported, got {other:?}"),
    }
}

#[test]
fn import_raises_parse_errors_for_malformed_and_invalid_documents() {
    expect_parse(xliff::import("<xliff", "ftl"), "unterminated");
    expect_parse(xliff::import("<foo/>", "ftl"), "not an XLIFF 2.x");
    expect_parse(
        xliff::import("<xliff xmlns=\"urn:x\" version=\"2.2\"/>", "ftl"),
        "not an XLIFF 2.x",
    );
    let xml = export_ftl("m = Hi\n").text;
    let dup = xml.replace(
        "</unit>",
        "</unit>\n    <unit id=\"m\"><segment><source>X</source></segment></unit>",
    );
    expect_parse(xliff::import(&dup, "ftl"), "duplicate unit id");
    let no_source = xml.replace("<source>Hi</source>", "");
    expect_parse(xliff::import(&no_source, "ftl"), "no <source>");
    let case_no_switch = xml.replace(
        "<segment id=\"m-1\">",
        "<segment id=\"m-1\" pgs:case=\"one\">",
    );
    expect_parse(xliff::import(&case_no_switch, "ftl"), "no pgs:switch");
    let select_xml = export_ftl("m = { $n ->\n    [one] a\n   *[other] b\n}\n").text;
    let bad_switch = select_xml.replace("pgs:switch=\"plural:n\"", "pgs:switch=\"bogus:n\"");
    expect_parse(xliff::import(&bad_switch, "ftl"), "invalid pgs:switch");
    let bad_case = select_xml.replace("pgs:case=\"other\"", "pgs:case=\"other extra\"");
    expect_parse(xliff::import(&bad_case, "ftl"), "value(s) for 1 selector");
}

#[test]
fn unsupported_constructs_are_refused_loudly() {
    let xml = export_ftl("m = Hi { $who }\n").text;
    expect_unsupported(
        xliff::import(&xml.replace("version=\"2.2\"", "version=\"1.2\""), "ftl"),
        "unsupported XLIFF version",
    );
    expect_parse(
        xliff::import(&format!("<!DOCTYPE xliff>{xml}"), "ftl"),
        "DOCTYPE",
    );
    expect_unsupported(
        xliff::import(&xml.replace("<ph id=\"1\" disp=\"$who\"/>", "<pc id=\"1\">x</pc>"), "ftl"),
        "<pc>",
    );
    expect_unsupported(
        xliff::import(
            &xml.replace("<ph id=\"1\" disp=\"$who\"/>", "<mrk mtype=\"term\">x</mrk>"),
            "ftl",
        ),
        "<mrk>",
    );
    expect_unsupported(
        xliff::import(
            &xml.replace(
                "</unit>",
                "</unit>\n    <ignorable><source> </source></ignorable>",
            ),
            "ftl",
        ),
        "<ignorable>",
    );
    expect_unsupported(
        xliff::export(".local $x = {|a|}\n{{Hi {$x}}}", "mf2"),
        "declarations",
    );
    let both = ".input {$n :number}\n.match $n\none {{A}}\nother {{B}}\n* {{C}}\n";
    expect_unsupported(xliff::export(both, "mf2"), "explicit key \"other\" and a * catch-all");
}

#[test]
fn validate_options() {
    match xliff::export("m = Hi\n", "xml") {
        Err(XliffError::Argument(message)) => assert!(message.contains("format must be ftl or mf2")),
        other => panic!("expected Argument, got {other:?}"),
    }
    match xliff::export_with(
        "m = Hi\n",
        &ExportOptions {
            format: "ftl".to_string(),
            kinds: vec![("n".to_string(), "bogus".to_string())],
            ..ExportOptions::default()
        },
    ) {
        Err(XliffError::Argument(message)) => assert!(message.contains("kind")),
        other => panic!("expected Argument, got {other:?}"),
    }
    match xliff::import_with("<x/>", "ftl", "both") {
        Err(XliffError::Argument(message)) => assert!(message.contains("translation")),
        other => panic!("expected Argument, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// The vendored FTL corpus sweep: every parseable file round-trips with its
// canonical sign preserved, or is refused loudly.
// ---------------------------------------------------------------------------

fn collect_ftl(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read {dir:?}: {e}"));
    for entry in entries {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_ftl(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("ftl") {
            out.push(path);
        }
    }
}

#[test]
fn the_vendored_ftl_corpus_round_trips_or_is_refused_loudly() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    collect_ftl(&root.join("testsuite"), &mut files);
    files.sort();
    assert!(files.len() > 30, "the vendored corpus is present");
    let mut ok = 0usize;
    let mut refused = 0usize;
    let mut parse_skips = 0usize;
    let mut mismatches: Vec<String> = Vec::new();
    for file in &files {
        let source = std::fs::read_to_string(file).expect("read fixture");
        let Some(before) = xliff::canonical_signature(&source) else {
            parse_skips += 1;
            continue;
        };
        let exported = match xliff::export(&source, "ftl") {
            Ok(exported) => exported,
            Err(XliffError::Unsupported(_)) => {
                refused += 1;
                continue;
            }
            Err(other) => panic!("{file:?}: unexpected export error {other:?}"),
        };
        let imported = xliff::import(&exported.text, "ftl")
            .unwrap_or_else(|e| panic!("{file:?}: import failed: {}", e.message()));
        let after = xliff::canonical_signature(&imported.text);
        if after == Some(before) {
            ok += 1;
        } else {
            mismatches.push(format!("{file:?}"));
        }
    }
    assert_eq!(mismatches, Vec::<String>::new());
    assert!(ok > 0, "some vendored files round-trip");
    assert!(
        ok + refused + parse_skips == files.len(),
        "every file is accounted for"
    );
}

// ---------------------------------------------------------------------------
// The CLI: `rhoella xliff export|import`.
// ---------------------------------------------------------------------------

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rhoella"))
        .args(args)
        .env_remove("RHOELLA_CLDR_DATA")
        .output()
        .expect("run rhoella")
}

fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "rhoella-xliff-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir");
        TempDir { path }
    }

    fn write(&self, name: &str, content: &str) -> String {
        let path = self.path.join(name);
        std::fs::write(&path, content).expect("write test file");
        path.to_str().expect("utf-8 path").to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn cli_exports_ftl_with_notes_and_pgs() {
    let tmp = TempDir::new("export");
    let src = tmp.write(
        "a.ftl",
        "# Hi\nhello = Hello { $who }, { $n ->\n    [one] one\n   *[other] many\n}\n",
    );
    let output = run(&["xliff", "export", &src]);
    assert_eq!(code(&output), 0);
    let xml = out(&output);
    assert!(xml.contains(
        "<xliff xmlns=\"urn:oasis:names:tc:xliff:document:2.2\" xmlns:pgs=\"urn:oasis:names:tc:xliff:pgs:1.0\""
    ));
    assert!(xml.contains("rh:format=\"ftl\" pgs:switch=\"plural:n\""));
    assert!(xml.contains("<note appliesTo=\"source\">Hi</note>"));
    assert!(err(&output).contains("xliff export: 1 file(s), 0 loss(es), 0 error(s)"));
}

#[test]
fn cli_imports_round_trip_preferring_target_and_honouring_source() {
    let tmp = TempDir::new("import");
    let src = tmp.write("a.ftl", "hello = Hello { $who }!\n");
    let exported = run(&["xliff", "export", &src]);
    assert_eq!(code(&exported), 0);
    let xml = out(&exported);
    let xlf = tmp.write("a.xlf", &xml);
    let imported = run(&["xliff", "import", &xlf]);
    assert_eq!(code(&imported), 0);
    assert_eq!(out(&imported), "hello = Hello { $who }!\n");
    assert!(err(&imported).contains("xliff import: 1 file(s), 0 loss(es), 0 error(s)"));

    let translated = tmp.write(
        "b.xlf",
        &xml.replace(
            "<source>Hello <ph id=\"1\" disp=\"$who\"/>!</source>",
            "<source>Hello <ph id=\"1\" disp=\"$who\"/>!</source><target>Bonjour <ph id=\"1\" disp=\"$who\"/></target>",
        ),
    );
    let target = run(&["xliff", "import", &translated]);
    assert_eq!(code(&target), 0);
    assert_eq!(out(&target), "hello = Bonjour { $who }\n");
    let source = run(&["xliff", "import", &translated, "--source"]);
    assert_eq!(code(&source), 0);
    assert_eq!(out(&source), "hello = Hello { $who }!\n");
}

#[test]
fn cli_exports_and_imports_mf2() {
    let tmp = TempDir::new("mf2");
    let src = tmp.write("m.mf2", ".input {$n :number}\n.match $n\none {{one}}\n* {{many}}\n");
    let exported = run(&[
        "xliff",
        "export",
        &src,
        "--format",
        "mf2",
        "--source-locale",
        "en",
        "--target-locale",
        "fr",
    ]);
    assert_eq!(code(&exported), 0);
    let xml = out(&exported);
    assert!(xml.contains("srcLang=\"en\" trgLang=\"fr\""));
    assert!(xml.contains("<unit id=\"m\" rh:format=\"mf2\" pgs:switch=\"plural:n\">"));
    assert!(err(&exported).contains("xliff export: 1 file(s), 0 loss(es), 0 error(s)"));
    let xlf = tmp.write("m.xlf", &xml);
    let imported = run(&["xliff", "import", &xlf, "--format", "mf2"]);
    assert_eq!(code(&imported), 0);
    let text = out(&imported);
    assert!(text.contains(".input {$n :number}"));
    assert!(text.contains(".match $n"));
}

#[test]
fn cli_reports_losses_prints_json_and_writes_out_files() {
    let tmp = TempDir::new("losses");
    let src = tmp.write(
        "o.ftl",
        "m = { cfg.kind ->\n    [std] s\n   *[other] o\n}\ncfg = C\n    .kind = std\n",
    );
    let plain = run(&["xliff", "export", &src]);
    assert_eq!(code(&plain), 0);
    let stderr = err(&plain);
    assert!(stderr.contains(&format!("{src}: note [select-not-pgs]:")));
    assert!(stderr.contains("xliff export: 1 file(s), 1 loss(es), 0 error(s)"));

    let json = run(&["xliff", "export", &src, "--json"]);
    assert_eq!(code(&json), 0);
    let doc: Json = serde_json::from_str(&out(&json)).expect("JSON output");
    assert_eq!(doc["files"][0]["path"].as_str(), Some(src.as_str()));
    assert_eq!(doc["files"][0]["format"].as_str(), Some("xliff"));
    assert_eq!(doc["files"][0]["id"].as_str(), Some("f1"));
    assert_eq!(doc["files"][0]["losses"][0]["severity"].as_str(), Some("note"));
    assert_eq!(doc["files"][0]["losses"][0]["category"].as_str(), Some("select-not-pgs"));
    assert_eq!(doc["summary"]["files"].as_i64(), Some(1));
    assert_eq!(doc["summary"]["errors"].as_i64(), Some(0));
    assert_eq!(doc["summary"]["losses"].as_i64(), Some(1));

    let src2 = tmp.write("a.ftl", "hello = Hello\n");
    let xlf = tmp.path.join("a.xlf").to_str().unwrap().to_string();
    let exported = run(&["xliff", "export", &src2, "--out", &xlf]);
    assert_eq!(code(&exported), 0);
    assert_eq!(out(&exported), "");
    assert!(std::fs::read_to_string(&xlf).unwrap().contains("<xliff"));
    let back = tmp.path.join("back.ftl").to_str().unwrap().to_string();
    let imported = run(&["xliff", "import", &xlf, "--out", &back]);
    assert_eq!(code(&imported), 0);
    assert_eq!(out(&imported), "");
    assert_eq!(std::fs::read_to_string(&back).unwrap(), "hello = Hello\n");
}

#[test]
fn cli_fails_loudly_on_bad_input_usage_errors_and_missing_files() {
    let tmp = TempDir::new("errors");
    let bad = tmp.write("bad.ftl", "junk line\n");
    let failed = run(&["xliff", "export", &bad]);
    assert_eq!(code(&failed), 1);
    assert!(err(&failed).contains(&format!("{bad}: ")));
    assert!(err(&failed).contains("xliff export: 1 file(s), 0 loss(es), 1 error(s)"));

    let badxml = tmp.write("bad.xlf", "<xliff");
    let failed = run(&["xliff", "import", &badxml]);
    assert_eq!(code(&failed), 1);
    assert!(err(&failed).contains("xliff import: 1 file(s), 0 loss(es), 1 error(s)"));

    let none = run(&["xliff"]);
    assert_eq!(code(&none), 2);
    assert!(err(&none).contains("xliff needs a subcommand: export | import"));
    let no_file = run(&["xliff", "export"]);
    assert_eq!(code(&no_file), 2);
    assert!(err(&no_file).contains("xliff export needs exactly one FILE"));
    let two = run(&["xliff", "import", "a", "b"]);
    assert_eq!(code(&two), 2);
    assert!(err(&two).contains("xliff import needs exactly one FILE"));
    let bad_format = run(&["xliff", "export", "x.ftl", "--format", "xml"]);
    assert_eq!(code(&bad_format), 2);
    assert!(err(&bad_format).contains("--format must be ftl or mf2"));
    let bogus = run(&["xliff", "export", "x.ftl", "--bogus"]);
    assert_eq!(code(&bogus), 2);
    assert!(err(&bogus).contains("unknown option --bogus"));
    let missing = run(&["xliff", "export", &format!("{}/missing.ftl", tmp.path.display())]);
    assert_eq!(code(&missing), 2);
    assert!(err(&missing).contains("no such file"));
}

#[test]
fn the_help_lists_the_xliff_commands() {
    let help = run(&["help"]);
    assert_eq!(code(&help), 0);
    let text = out(&help);
    assert!(text.contains("xliff export FILE [--format ftl|mf2]"));
    assert!(text.contains("xliff import FILE [--format ftl|mf2]"));
}
