//! The standalone `rhoella` CLI (rhoella/rhoella-rs#125): `lint`,
//! `validate`, `cldr verify`/`cldr locales`, `doctor`, `fmt` and
//! `extract` — output lines and exit codes mirror the Ruby gem's CLI
//! (`rhoella/spec/cli_spec.rb`). The sealed package the CLDR commands
//! read is a minimal two-file package built in a temp directory
//! (manifest + plural-rules.json with a real sha256 seal).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rhoella"))
        .args(args)
        .env_remove("RHOELLA_CLDR_DATA")
        .output()
        .expect("run rhoella")
}

fn run_stdin(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rhoella"))
        .args(args)
        .env_remove("RHOELLA_CLDR_DATA")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rhoella");
    child
        .stdin
        .take()
        .expect("stdin pipe")
        .write_all(input.as_bytes())
        .expect("write stdin");
    child.wait_with_output().expect("wait rhoella")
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
            "rhoella-cli-{name}-{}-{}",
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

    fn dir(&self, name: &str) -> PathBuf {
        let path = self.path.join(name);
        std::fs::create_dir_all(&path).expect("temp subdir");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

const PLURAL_RULES: &str = "{\"cldr_release\":\"49.1.0\",\"cardinal\":{\"en\":{\"one\":\"i = 1 and v = 0\",\"other\":\"\"},\"ja\":{\"other\":\"\"},\"fr\":{\"one\":\"i = 0,1\",\"many\":\"e = 0 and i != 0 and i % 1000000 = 0 and v = 0 or e != 0..5\",\"other\":\"\"}},\"ordinal\":{\"en\":{\"one\":\"n % 10 = 1 and n % 100 != 11,12,13\",\"two\":\"n % 10 = 2 and n % 100 != 12,13\",\"few\":\"n % 10 = 3 and n % 100 != 13\",\"other\":\"\"}}}";
const PLURAL_RULES_SHA256: &str = "b6649f021ecefeab225f4b624e9a7917f000af9b615637d8e01a4dad70cd9a04";

/// A minimal sealed package: manifest.json + plural-rules.json.
fn write_package(dir: &Path) {
    std::fs::write(dir.join("plural-rules.json"), PLURAL_RULES).expect("artifact write");
    let manifest = format!(
        "{{\"cldr_release\":\"49.1.0\",\"locales\":[\"en\",\"ja\",\"fr\"],\"artifacts\":{{\"plural-rules.json\":{{\"sha256\":\"{PLURAL_RULES_SHA256}\"}}}},\"baked\":{{}}}}"
    );
    std::fs::write(dir.join("manifest.json"), manifest).expect("manifest write");
}

#[test]
fn lint_reports_parser_errors_and_the_summary() {
    let dir = TempDir::new("lint");
    let good = dir.write("good.ftl", "hello = Hello { $name }!\n");
    let output = run(&["lint", &good]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert!(out(&output).contains("lint: 1 file(s), 0 error(s)"));

    let bad = dir.write("bad.ftl", "ok = fine\njunk line here\n");
    let output = run(&["lint", &bad]);
    assert_eq!(code(&output), 1);
    assert!(out(&output).contains("bad.ftl: Parser: junk line"));
    assert!(out(&output).contains("1 error(s)"));
}

#[test]
fn lint_usage_and_missing_files() {
    let output = run(&["lint"]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("lint needs at least one FILE"));

    let output = run(&["lint", "/no/such/file.ftl"]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("rhoella: no such file /no/such/file.ftl"));
}

#[test]
fn lint_matches_the_ruby_reference_over_the_corpus() {
    // The vendored corpus: 168 FTL files, 448 parser error records —
    // the Ruby reference CLI's exact count (the records themselves are
    // pinned by the cst diagnostics parity and the fuzz corpus).
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files: Vec<String> = Vec::new();
    let mut stack = vec![root.join("testsuite"), root.join("fuzz/corpus/cst")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("corpus dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|e| e.to_str()) == Some("ftl") {
                files.push(path.to_str().expect("utf-8").to_string());
            }
        }
    }
    files.sort();
    assert_eq!(files.len(), 168);
    let mut args: Vec<&str> = vec!["lint"];
    args.extend(files.iter().map(|s| s.as_str()));
    let output = run(&args);
    assert_eq!(code(&output), 1);
    let text = out(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        *lines.last().expect("summary"),
        "lint: 168 file(s), 448 error(s)"
    );
    assert_eq!(lines.len(), 449);
}

#[test]
fn validate_catches_undefined_references_attributes_and_duplicates() {
    let dir = TempDir::new("validate");
    let path = dir.write(
        "bad.ftl",
        "a = { missing }\nb = { target.nope }\nc = value\nc = other\ntarget = x\n",
    );
    let output = run(&["validate", &path]);
    assert_eq!(code(&output), 1);
    let text = out(&output);
    assert_eq!(
        text,
        format!(
            "{path}: duplicate id \"c\" (also in {path})\n\
             {path}:a: undefined message \"missing\"\n\
             {path}:b: message \"target\" has no attribute .nope\n\
             validate: 1 file(s), 5 message(s), 3 error(s)\n"
        )
    );
}

#[test]
fn validate_passes_a_clean_catalog_and_resolves_attributes_and_terms() {
    let dir = TempDir::new("validate-clean");
    let path = dir.write(
        "good.ftl",
        "welcome = Welcome\n  .short = Hi\n-brand = Acme\n  .title = Mr\nuse = { welcome } { welcome.short } { -brand.title } { -brand }\n",
    );
    let output = run(&["validate", &path]);
    assert_eq!(code(&output), 0, "{}", out(&output));
    assert!(out(&output).contains("validate: 1 file(s), 3 message(s), 0 error(s)"));
    // Undefined terms and attributes are named the same way.
    let bad = dir.write("terms.ftl", "x = { -nope }\ny = { -brand.missing }\n");
    let output = run(&["validate", &bad, &path]);
    assert_eq!(code(&output), 1);
    let text = out(&output);
    assert!(text.contains("terms.ftl:x: undefined term \"-nope\""), "{text}");
    assert!(
        text.contains("terms.ftl:y: term \"-brand\" has no attribute .missing"),
        "{text}"
    );
}

#[test]
fn validate_locale_checks_number_select_keys_against_cldr_categories() {
    let dir = TempDir::new("validate-locale");
    let pkg = dir.dir("pkg");
    write_package(&pkg);
    let pkg_str = pkg.to_str().expect("utf-8 path");
    let path = dir.write(
        "plural.ftl",
        "count = { NUMBER($n) ->\n    [few] Few\n   *[other] Other\n  }\ninc = { NUMBER($n) ->\n    [1] One\n    [one] One\n   *[other] Other\n  }\n",
    );
    let output = run(&["validate", &path, "--locale", "en", "--cldr", pkg_str]);
    assert_eq!(code(&output), 1);
    let text = out(&output);
    assert!(text.contains("plural key [few] is not a CLDR plural category for en (valid: one, other)"), "{text}");
    assert_eq!(text.matches("plural key").count(), 1, "numeric and valid keys pass: {text}");
    assert!(text.contains("validate: 1 file(s), 2 message(s), 1 error(s)"), "{text}");

    // Without a package the plural checks are skipped (the reference's
    // CldrError rescue), like the gem CLI without installed data.
    let clean = dir.write(
        "plural-only.ftl",
        "count = { NUMBER($n) ->\n    [few] Few\n   *[other] Other\n  }\n",
    );
    let output = run(&["validate", &clean, "--locale", "en"]);
    assert_eq!(code(&output), 0, "{}", out(&output));
    assert!(out(&output).contains("0 error(s)"));
}

#[test]
fn cldr_verify_and_locales_read_the_sealed_package() {
    let dir = TempDir::new("cldr");
    let pkg = dir.dir("pkg");
    write_package(&pkg);
    let pkg_str = pkg.to_str().expect("utf-8 path");

    let output = run(&["cldr", "verify", pkg_str]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert_eq!(out(&output), "cldr: verified 3 locales, release 49.1.0\n");

    let output = run(&["cldr", "locales", pkg_str]);
    assert_eq!(code(&output), 0);
    assert_eq!(out(&output), "en ja fr\n");

    // RHOELLA_CLDR_DATA is the no-argument discovery path.
    let output = Command::new(env!("CARGO_BIN_EXE_rhoella"))
        .args(["cldr", "verify"])
        .env("RHOELLA_CLDR_DATA", &pkg)
        .output()
        .expect("run rhoella");
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert!(out(&output).contains("verified 3 locales"));
}

#[test]
fn cldr_verify_fails_loudly_on_a_missing_manifest_and_a_tampered_seal() {
    let dir = TempDir::new("cldr-bad");
    let empty = dir.dir("empty");
    let output = run(&["cldr", "verify", empty.to_str().expect("utf-8 path")]);
    assert_eq!(code(&output), 1);
    assert!(
        err(&output).contains("carries no manifest.json - not a sealed package"),
        "{}",
        err(&output)
    );

    let pkg = dir.dir("tampered");
    write_package(&pkg);
    std::fs::write(pkg.join("plural-rules.json"), format!("{PLURAL_RULES} ")).expect("tamper");
    let output = run(&["cldr", "verify", pkg.to_str().expect("utf-8 path")]);
    assert_eq!(code(&output), 1);
    let text = err(&output);
    assert!(text.starts_with("cldr: "), "{text}");
    assert!(text.contains("checksum mismatch"), "{text}");

    let output = run(&["cldr"]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("cldr needs a subcommand: verify | locales"));
}

#[test]
fn doctor_reports_the_engine_and_the_sealed_package() {
    let dir = TempDir::new("doctor");
    let pkg = dir.dir("pkg");
    write_package(&pkg);
    let pkg_str = pkg.to_str().expect("utf-8 path");

    let output = run(&["doctor", "--cldr", pkg_str]);
    assert_eq!(code(&output), 0, "{}", out(&output));
    let text = out(&output);
    assert!(text.contains(concat!("rhoella ", env!("CARGO_PKG_VERSION"))), "{text}");
    assert!(text.contains("engine: rust (rhoella-rs core)"), "{text}");
    assert!(
        text.contains(&format!(
            "platform: {}/{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        )),
        "{text}"
    );
    assert!(text.contains(&format!("cldr package: {pkg_str}")), "{text}");
    assert!(text.contains("seal: verified (49.1.0, 3 locales)"), "{text}");

    let output = run(&["doctor"]);
    assert_eq!(code(&output), 0);
    assert!(out(&output).contains("cldr package: none (set RHOELLA_CLDR_DATA or pass --cldr PATH)"));

    std::fs::write(pkg.join("plural-rules.json"), "tampered").expect("tamper");
    let output = run(&["doctor", "--cldr", pkg_str]);
    assert_eq!(code(&output), 1);
    assert!(out(&output).contains("seal: FAILED — "), "{}", out(&output));
}

#[test]
fn prints_the_version_help_and_unknown_commands() {
    let output = run(&["version"]);
    assert_eq!(code(&output), 0);
    assert_eq!(out(&output), format!("rhoella {}\n", env!("CARGO_PKG_VERSION")));

    let output = run(&["--version"]);
    assert_eq!(out(&output), format!("rhoella {}\n", env!("CARGO_PKG_VERSION")));

    let output = run(&["help"]);
    assert_eq!(code(&output), 0);
    assert!(out(&output).contains("Usage: rhoella <command> [options] [files...]"));
    assert!(out(&output).contains("fmt [--check] [--stdin] FILE..."));

    let output = run(&["nope"]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("unknown command \"nope\""));

    let output = run(&[]);
    assert_eq!(code(&output), 1);
    assert!(err(&output).contains("Usage: rhoella"));
}

#[test]
fn fmt_rewrites_a_file_in_place_and_check_reports_what_would_change() {
    let dir = TempDir::new("fmt");
    let path = dir.write("messy.ftl", "a=one\n\n\n\nb = { $n ->\n    [one] One\n   *[other] Other  \n  }\n");
    let canonical = "a = one\n\nb = { $n ->\n    [one] One\n   *[other] Other\n}\n";

    let output = run(&["fmt", "--check", &path]);
    assert_eq!(code(&output), 1);
    assert_eq!(
        out(&output),
        format!("{path}\nfmt: 1 file(s), 1 need formatting, 0 error(s)\n")
    );
    assert_eq!(std::fs::read_to_string(&path).expect("read"), "a=one\n\n\n\nb = { $n ->\n    [one] One\n   *[other] Other  \n  }\n", "--check never writes");

    let output = run(&["fmt", &path]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert_eq!(out(&output), "");
    assert_eq!(std::fs::read_to_string(&path).expect("read"), canonical);

    let output = run(&["fmt", "--check", &path]);
    assert_eq!(code(&output), 0);
    assert_eq!(
        out(&output),
        format!("fmt: 1 file(s), 0 need formatting, 0 error(s)\n")
    );
}

#[test]
fn fmt_reports_parse_errors_and_leaves_the_file_alone() {
    let dir = TempDir::new("fmt-broken");
    let source = "ok = fine\njunk line\n";
    let path = dir.write("broken.ftl", source);
    let output = run(&["fmt", "--check", &path]);
    assert_eq!(code(&output), 1);
    assert!(err(&output).contains("broken.ftl: Parser: junk line \"junk line\""), "{}", err(&output));
    assert_eq!(out(&output), "fmt: 1 file(s), 0 need formatting, 1 error(s)\n");
    let output = run(&["fmt", &path]);
    assert_eq!(code(&output), 1);
    assert_eq!(std::fs::read_to_string(&path).expect("read"), source);
}

#[test]
fn fmt_stdin_modes() {
    let messy = "a=one\r\n\r\nb = two\r\n";
    let canonical = "a = one\n\nb = two\n";

    let output = run_stdin(&["fmt", "--stdin"], messy);
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert_eq!(out(&output), canonical);

    let output = run_stdin(&["fmt", "--check", "--stdin"], messy);
    assert_eq!(code(&output), 1);
    assert_eq!(out(&output), "");

    let output = run_stdin(&["fmt", "--check", "--stdin"], canonical);
    assert_eq!(code(&output), 0);

    let output = run_stdin(&["fmt", "--stdin"], "junk line\n");
    assert_eq!(code(&output), 1);
    assert!(err(&output).contains("stdin: Parser: junk line \"junk line\""));

    let output = run(&["fmt"]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("fmt needs at least one FILE"));
    let output = run(&["fmt", "--stdin", "file.ftl"]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("--stdin takes no FILE"));
}

#[test]
fn extract_emits_the_catalog_stub() {
    let dir = TempDir::new("extract");
    let path = dir.write(
        "catalog.ftl",
        "welcome = Welcome, { $name }!\n    .short = Hi { $name }\nref = See { welcome.short } and { -brand.title } with { NUMBER($n) }\n-brand = Acme\n    .title = Mr\n",
    );
    let output = run(&["extract", &path]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    let value: serde_json::Value = serde_json::from_str(&out(&output)).expect("JSON catalog");
    let expected = serde_json::json!({
        "files": [{
            "path": path,
            "messages": [
                {"id": "welcome", "attributes": ["short"], "variables": ["name"], "references": []},
                {"id": "ref", "attributes": [], "variables": ["n"], "references": ["welcome", "-brand"]},
                {"id": "-brand", "attributes": ["title"], "variables": [], "references": []},
            ]
        }]
    });
    assert_eq!(value, expected);

    // A broken file still emits its valid messages, reports the
    // diagnostics on stderr and exits 1.
    let broken = dir.write("broken.ftl", "ok = { $x }\njunk line\n");
    let output = run(&["extract", &broken]);
    assert_eq!(code(&output), 1);
    assert!(err(&output).contains("broken.ftl: Parser: junk line \"junk line\""), "{}", err(&output));
    let value: serde_json::Value = serde_json::from_str(&out(&output)).expect("JSON catalog");
    assert_eq!(
        value,
        serde_json::json!({
            "files": [{
                "path": broken,
                "messages": [
                    {"id": "ok", "attributes": [], "variables": ["x"], "references": []}
                ]
            }]
        })
    );
}

#[test]
fn validate_needs_a_file() {
    let output = run(&["validate"]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("validate needs at least one FILE"));
}

/// Run the binary with the full sealed fixture package discovered through
/// RHOELLA_CLDR_DATA (the qa plural-arm check reads its plural rules).
fn run_with_fixture(args: &[&str]) -> Output {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cldr-data");
    Command::new(env!("CARGO_BIN_EXE_rhoella"))
        .args(args)
        .env("RHOELLA_CLDR_DATA", &fixture)
        .output()
        .expect("run rhoella")
}

// --- qa (rhoella/rhoella-rs#170, #497) ------------------------------------

#[test]
fn qa_reports_the_findings_the_summary_and_the_exit_status() {
    let dir = TempDir::new("qa");
    let source = dir.write(
        "en.ftl",
        "greet = Hello { $name }\nitems = { NUMBER($count) ->\n    [one] One item\n   *[other] { $count } items\n}\n",
    );
    let target = dir.write(
        "pl.ftl",
        "greet = Bonjour { $name } { $total }\nitems = { NUMBER($count) ->\n    [one] Jeden element\n   *[other] { $count } elementów\n}\n",
    );
    let output = run_with_fixture(&[
        "qa",
        "--source",
        &source,
        "--target",
        &target,
        "--source-locale",
        "en",
        "--target-locale",
        "pl",
    ]);
    assert_eq!(code(&output), 1, "{}", err(&output));
    let text = out(&output);
    assert!(text.contains("extra-variable: greet (total)"), "{text}");
    assert!(text.contains("missing-plural-arm: items (few)"), "{text}");
    assert!(text.contains("missing-plural-arm: items (many)"), "{text}");
    assert!(text.contains("qa: 3 finding(s)"), "{text}");

    let clean_source = dir.write("c-en.ftl", "hello = Hello\n");
    let clean_target = dir.write("c-fr.ftl", "hello = Bonjour\n");
    let output = run_with_fixture(&[
        "qa",
        "--source",
        &clean_source,
        "--target",
        &clean_target,
        "--source-locale",
        "en",
        "--target-locale",
        "fr",
    ]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert!(out(&output).contains("qa: 0 finding(s)"));
}

#[test]
fn qa_prints_a_json_document_with_json() {
    let dir = TempDir::new("qa-json");
    let source = dir.write("en.ftl", "greet = Hello { $name }\n");
    let target = dir.write("fr.ftl", "greet = Bonjour { $total }\n");
    let output = run_with_fixture(&[
        "qa",
        "--source",
        &source,
        "--target",
        &target,
        "--source-locale",
        "en",
        "--target-locale",
        "fr",
        "--json",
    ]);
    assert_eq!(code(&output), 1);
    let doc: serde_json::Value = serde_json::from_str(&out(&output)).expect("qa JSON");
    assert_eq!(doc["source"], serde_json::json!(source));
    assert_eq!(doc["target"], serde_json::json!(target));
    assert_eq!(
        doc["findings"],
        serde_json::json!([
            {"code": "missing-variable", "entry": "greet", "attribute": null, "detail": "name", "side": null},
            {"code": "extra-variable", "entry": "greet", "attribute": null, "detail": "total", "side": null}
        ])
    );
    assert_eq!(doc["summary"], serde_json::json!({"findings": 2}));
}

#[test]
fn qa_reports_parse_errors_and_usage_errors() {
    let dir = TempDir::new("qa-bad");
    let source = dir.write("s.ftl", "ok = fine\n???\n");
    let target = dir.write("t.ftl", "ok = bien\n");
    let output = run_with_fixture(&[
        "qa",
        "--source",
        &source,
        "--target",
        &target,
        "--source-locale",
        "en",
        "--target-locale",
        "en",
    ]);
    assert_eq!(code(&output), 1);
    assert!(
        out(&output).contains("parse-error: source: junk line \"???\""),
        "{}",
        out(&output)
    );
    assert!(out(&output).contains("qa: 1 finding(s)"));

    let output = run(&["qa", "--source", &source]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("qa needs --target FILE"));
    let output = run(&["qa", "--target", &target]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("qa needs --source FILE"));
    let output = run(&["qa", "--source", &source, "--target", &target]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("qa needs --source-locale LOCALE"));
    let output = run(&[
        "qa",
        "--source",
        &source,
        "--target",
        &target,
        "--source-locale",
        "en",
    ]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("qa needs --target-locale LOCALE"));
    let output = run(&[
        "qa",
        "--source",
        &source,
        "--target",
        &target,
        "--source-locale",
        "en",
        "--target-locale",
        "en",
        "--bogus",
    ]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("unknown option --bogus"));
    let missing = dir
        .path
        .join("missing.ftl")
        .to_str()
        .expect("utf-8")
        .to_string();
    let output = run(&[
        "qa",
        "--source",
        &missing,
        "--target",
        &target,
        "--source-locale",
        "en",
        "--target-locale",
        "en",
    ]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("no such file"));
}

// --- diff (rhoella/rhoella-rs#170, #497) ----------------------------------

#[test]
fn diff_lists_the_changes_the_summary_and_the_json_document() {
    let dir = TempDir::new("diff");
    let old = dir.write("old.ftl", "greet = Hello { $name }\nbye = Bye\n");
    let new_file = dir.write(
        "new.ftl",
        "greet = Hello { $name } { $title }\nwelcome = Welcome\n",
    );

    let output = run(&["diff", &old, &new_file]);
    assert_eq!(code(&output), 0);
    let text = out(&output);
    assert!(text.contains("changed-value: greet"), "{text}");
    assert!(text.contains("variable-added: greet (title)"), "{text}");
    assert!(text.contains("removed: bye"), "{text}");
    assert!(text.contains("added: welcome"), "{text}");
    assert!(text.contains("diff: 4 change(s)"), "{text}");

    let output = run(&["diff", &old, &old]);
    assert_eq!(code(&output), 0);
    assert!(out(&output).contains("diff: 0 change(s)"));

    let output = run(&["diff", &old, &new_file, "--json"]);
    assert_eq!(code(&output), 0);
    let doc: serde_json::Value = serde_json::from_str(&out(&output)).expect("diff JSON");
    let codes: Vec<&str> = doc["changes"]
        .as_array()
        .expect("changes")
        .iter()
        .map(|change| change["code"].as_str().expect("code"))
        .collect();
    assert_eq!(
        codes,
        vec!["changed-value", "variable-added", "removed", "added"]
    );
    assert_eq!(doc["summary"], serde_json::json!({"changes": 4}));

    let output = run(&["diff", &old]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("diff needs OLD and NEW files"));
    let missing = dir
        .path
        .join("missing.ftl")
        .to_str()
        .expect("utf-8")
        .to_string();
    let output = run(&["diff", &old, &missing]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("no such file"));
    let output = run(&["diff", &old, &new_file, "--bogus"]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("unknown option --bogus"));
}
