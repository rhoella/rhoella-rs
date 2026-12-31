//! `rhoella fmt` (rhoella/rhoella-rs#125): the canonical formatter's
//! semantics-preservation, idempotence and CST round-trip over the
//! vendored FTL corpus, plus the layout rules.

use std::path::{Path, PathBuf};

use rhoella::cst;
use rhoella::fmt::{format_source, is_canonical};
use rhoella::{parse, Element, Message};

fn collect_ftl(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_ftl(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("ftl") {
            out.push(path);
        }
    }
}

/// The message tree rendered as a deterministic string (attributes
/// sorted — the parsed `attributes` is a HashMap).
fn message_signature(message: &Message) -> String {
    let mut attributes: Vec<(&String, &Vec<Element>)> = message.attributes.iter().collect();
    attributes.sort_by(|a, b| a.0.cmp(b.0));
    format!(
        "{} | {:?} | {:?}",
        message.id, message.pattern, attributes
    )
}

fn signatures(source: &str) -> Vec<String> {
    parse(source)
        .expect("source parses")
        .iter()
        .map(message_signature)
        .collect()
}

#[test]
fn every_parseable_corpus_file_formats_and_is_idempotent() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    collect_ftl(&root.join("testsuite"), &mut files);
    collect_ftl(&root.join("fuzz/corpus/cst"), &mut files);
    files.sort();
    assert_eq!(files.len(), 168, "the vendored FTL corpus");

    let mut formatted = 0usize;
    let mut refused = 0usize;
    for file in &files {
        let source = std::fs::read_to_string(file).expect("corpus file");
        let diagnostics = cst::diagnostics(&source);
        if diagnostics.is_empty() {
            let out = format_source(&source)
                .unwrap_or_else(|d| panic!("{}: unexpected refusal: {d:?}", file.display()));
            // The CST round-trip contract: parse -> print -> parse.
            let entries = cst::parse(&out);
            assert_eq!(cst::print(&entries), out, "{}: cst round-trip", file.display());
            assert_eq!(cst::parse(&out), entries, "{}: cst reparse", file.display());
            // Idempotent.
            assert_eq!(
                format_source(&out).expect("formatted output formats"),
                out,
                "{}: idempotent",
                file.display()
            );
            // Semantics preserved: the same messages, in order.
            assert_eq!(
                signatures(&source),
                signatures(&out),
                "{}: message tree preserved",
                file.display()
            );
            assert!(is_canonical(&out), "{}: canonical", file.display());
            assert_eq!(is_canonical(&source), out == source);
            formatted += 1;
        } else {
            let error = format_source(&source).expect_err("parse errors are refused");
            assert_eq!(error, diagnostics, "{}: diagnostics pass through", file.display());
            assert!(!is_canonical(&source));
            refused += 1;
        }
    }
    assert_eq!(formatted, 77, "error-free corpus files");
    assert_eq!(refused, 91, "corpus files with parse errors");
}

#[test]
fn spacing_and_layout_are_canonical() {
    let source = "# comment   \n\n\nhello=Hello,   { $name }!\n# attached\nnum = { $n ->\n    [one] One\n   *[other] Other  \n  }\n\n\n-brand = Acme\n  .short = A\n\nlit = x{\"{\"}y and { NUMBER( $n , minimumFractionDigits: 2 ) }\n";
    let expected = "# comment\n\nhello = Hello,   { $name }!\n# attached\nnum = { $n ->\n    [one] One\n   *[other] Other\n}\n\n-brand = Acme\n    .short = A\n\nlit = x{\"{\"}y and { NUMBER($n, minimumFractionDigits: 2) }\n";
    let out = format_source(source).expect("formats");
    assert_eq!(out, expected);
    assert_eq!(format_source(&out).expect("formats"), out);
    assert_eq!(signatures(source), signatures(&out));
}

#[test]
fn blank_lines_collapse_between_entries_and_drop_at_the_edges() {
    let out = format_source("\n\n# head\n\n\n\na = one\n\n\n\nb = two\n\n\n").expect("formats");
    assert_eq!(out, "# head\n\na = one\n\nb = two\n");
    assert_eq!(format_source("").expect("formats"), "");
    assert_eq!(format_source("  \n\t\n").expect("formats"), "");
    // A comment directly above a message stays attached; a blank line
    // separates them only when the source had one.
    assert_eq!(
        format_source("# kept\na = one\n\n# apart\n\nb = two\n").expect("formats"),
        "# kept\na = one\n\n# apart\n\nb = two\n"
    );
}

#[test]
fn crlf_and_cr_line_endings_normalize_to_lf() {
    let out = format_source("a = one\r\n\r\nb = two\r\n").expect("formats");
    assert_eq!(out, "a = one\n\nb = two\n");
    let out = format_source("a = one\r\rb = two\r").expect("formats");
    assert_eq!(out, "a = one\n\nb = two\n");
    // A file without a final newline gains exactly one.
    assert_eq!(format_source("a = one").expect("formats"), "a = one\n");
}

#[test]
fn select_expressions_use_the_canonical_multiline_layout() {
    let inline = "a = { $n -> [one] One *[other] Other }\n";
    let out = format_source(inline).expect("formats");
    assert_eq!(out, "a = { $n ->\n    [one] One\n   *[other] Other\n}\n");
    assert_eq!(signatures(inline), signatures(&out));

    // The default arm keeps its marker wherever it sits in the order.
    let default_first = "a = { $n ->\n   *[one] One\n    [other] Other\n}\n";
    let out = format_source(default_first).expect("formats");
    assert_eq!(out, "a = { $n ->\n   *[one] One\n    [other] Other\n}\n");

    // Nested select inside an arm indents relative to the arm.
    let nested = "a = { $n ->\n    [one] { $m ->\n        [x] X\n       *[other] Y\n    }\n   *[other] Z\n}\n";
    let out = format_source(nested).expect("formats");
    assert_eq!(out, nested);
    assert_eq!(signatures(nested), signatures(&out));

    // An attribute's select indents relative to the attribute line.
    let attr = "greeting = Hi\n    .formal = { $n ->\n        [one] One\n       *[other] Other\n    }\n";
    let out = format_source(attr).expect("formats");
    assert_eq!(out, attr);
    assert_eq!(signatures(attr), signatures(&out));
}

#[test]
fn literals_and_escapes_round_trip_through_the_canonical_form() {
    let cases = [
        // Decoded literal text re-emits with `\` and `"` escaped.
        "a = {\"a\\\"b\\\\c\"}\n",
        "a = {\"\\u0041\"}\n",
        // Astral characters (a surrogate pair in the escape) print raw.
        "a = {\"\\uD83D\\uDE00\"}\n",
        // Braces come back as string-literal placeables.
        "a = {\"{\"}b{\"}\"}\n",
        // Number literals and string literals are literal-tagged runs.
        "a = { 1 } and { 1.5 } and { -3 } and { \"1\" }\n",
        // Empty literal run.
        "-t = { $sel ->\n   *[one] {\"\"}\n}\n",
    ];
    for source in cases {
        let out = format_source(source).expect("formats");
        assert_eq!(signatures(source), signatures(&out), "{source:?}");
        assert_eq!(format_source(&out).expect("formats"), out, "{source:?}");
    }
    // A control character inside a literal is re-escaped.
    let out = format_source("a = {\"\\u0001\"}\n").expect("formats");
    assert_eq!(out, "a = {\"\\u0001\"}\n");
    assert_eq!(signatures("a = {\"\\u0001\"}\n"), signatures(&out));
}

#[test]
fn call_arguments_and_references_are_canonical() {
    let source = "a = { F( $v , \"s\" , 1 , -1.5 , -term , msg , msg.a , G( ) ) }\n";
    let out = format_source(source).expect("formats");
    assert_eq!(
        out,
        "a = { F($v, \"s\", 1, -1.5, -term, msg, msg.a, G()) }\n"
    );
    assert_eq!(signatures(source), signatures(&out));

    // Named arguments keep their source order after the positional ones.
    let named = "a = { F(b: \"x\", a: 2) } and { -term(b: $v, a: 1) }\n";
    let out = format_source(named).expect("formats");
    assert_eq!(out, named);
    assert_eq!(signatures(named), signatures(&out));

    let refs = "a = { -term.attr } { msg.attr } { -term(a: 1) } { $v }\n";
    let out = format_source(refs).expect("formats");
    assert_eq!(out, refs);
}

#[test]
fn multiline_text_keeps_semantic_indentation() {
    // Continuation indentation is part of the value: preserved.
    let source = "a = one\n    two\n      three\n";
    let out = format_source(source).expect("formats");
    assert_eq!(out, source);
    assert_eq!(signatures(source), signatures(&out));

    // Value starting on the next line: the parser dedents the common
    // indent. The formatter emits the inline form when the dedented
    // text allows it, and keeps the next-line dedent form when a
    // continuation line of the dedented text starts at column 0.
    let source = "a =\n    one\n      two\n";
    let out = format_source(source).expect("formats");
    assert_eq!(out, "a = one\n  two\n");
    assert_eq!(signatures(source), signatures(&out));
    let source = "a =\n    one\n      two\n    three\n";
    let out = format_source(source).expect("formats");
    assert_eq!(out, source);
    assert_eq!(signatures(source), signatures(&out));

    // Text whose continuation lines start at column 0 only survives in
    // the next-line dedent form — the formatter keeps that form.
    let dedented = "key =\n    Foo { bar }\n    Baz\n";
    let out = format_source(dedented).expect("formats");
    assert_eq!(out, dedented);
    assert_eq!(signatures(dedented), signatures(&out));

    // Trailing whitespace inside text is semantic: kept.
    let source = "a = one   \n    two  \n";
    let out = format_source(source).expect("formats");
    assert_eq!(out, source);
    assert_eq!(signatures(source), signatures(&out));

    // Interior blank lines are part of the value.
    let source = "a = one\n\n    two\n";
    let out = format_source(source).expect("formats");
    assert_eq!(out, source);
}

#[test]
fn attribute_only_messages_deduplicated_attributes_and_terms_keep_shape() {
    let source = "a =\n    .attr = y\n\n-brand = Firefox\n    .gender = masculine\n\n-t = { $n ->\n   *[other] Other\n}\n";
    let out = format_source(source).expect("formats");
    assert_eq!(out, source);
    assert_eq!(signatures(source), signatures(&out));
    // The parser keeps the last duplicate attribute value; the
    // formatter re-emits the effective message.
    let dup = "a = x\n    .attr = one\n    .attr = two\n";
    let out = format_source(dup).expect("formats");
    assert_eq!(format_source(&out).expect("formats"), out);
    assert_eq!(signatures(dup), signatures(&out));
}

#[test]
fn broken_sources_are_refused_with_the_parser_diagnostics() {
    let error = format_source("ok = fine\njunk line here\n").expect_err("junk refused");
    assert_eq!(error.len(), 1);
    assert_eq!(error[0].kind, "Parser");
    assert_eq!(error[0].message, "junk line \"junk line here\"");
    assert!(format_source("a = { $x\n").is_err());
    assert!(format_source("a =\n").is_err(), "no value on a");
    assert!(!is_canonical("junk line\n"));
}

#[test]
fn synthetic_snippets_stay_idempotent_and_preserve_the_tree() {
    let snippets = [
        "hello = Hello, { $name }!\n",
        "n = { $n ->\n    [one] one\n   *[other] other\n}\n",
        "price = { $amount ->\n    [one] { $amount } item\n   *[other] { $amount } items\n}\n",
        "mixed = text { $v } { msg.attr } { -term(x: 1) } {\"{\"} tail\n",
        "term = { -brand(case: \"gen\") } { -brand }\n",
        "plural = { NUMBER($n, minimumFractionDigits: 2) ->\n    [1] one\n   *[other] rest\n}\n",
        "attr =\n    .a = one\n    .b = { $x ->\n        [one] One\n       *[other] Other\n    }\n",
        "num = { 0 } { -1 } { 3.14 }\n",
        "ws = a\n\n    b\n",
        "sel-inline = { msg -> [x] X *[other] O }\n",
    ];
    for snippet in snippets {
        let out = format_source(snippet).unwrap_or_else(|e| panic!("{snippet:?}: {e:?}"));
        assert_eq!(format_source(&out).expect("idempotent parse"), out, "{snippet:?}");
        assert_eq!(signatures(snippet), signatures(&out), "{snippet:?}");
    }
}
