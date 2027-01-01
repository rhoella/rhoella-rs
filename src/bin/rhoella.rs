//! The standalone `rhoella` command line (rhoella/rhoella-rs#125).
//!
//! Mirrors the Ruby gem's CLI (`exe/rhoella`) semantics — `lint`,
//! `validate`, `cldr verify`, `cldr locales`, `doctor` — and adds the
//! canonical formatter `rhoella fmt` ([`rhoella::fmt`]) and the
//! catalog stub `rhoella extract`. Output lines and exit codes match
//! the gem's for the shared commands:
//!
//! * `lint FILE...` — parser error records `FILE: TYPE: DESC`, then
//!   `lint: N file(s), M error(s)`; exit 0 clean, 1 errors, 2 usage or
//!   unreadable file.
//! * `validate FILE... [--locale LOCALE] [--cldr PATH]` — the same
//!   cross-reference checks as the gem: duplicate ids, undefined
//!   message/term/attribute references, NUMBER-select keys against the
//!   sealed CLDR plural categories; exit 0 clean, 1 errors, 2 usage.
//! * `cldr verify [PATH]` / `cldr locales [PATH]` — verify every
//!   artifact seal in the sealed package, or list its locales.
//! * `doctor [--cldr PATH]` — engine and CLDR package diagnostics.
//! * `fmt [--check] [--stdin] FILE...` — canonical formatting
//!   (AST/CST-based; verified semantics-preserving); `--check` lists
//!   the files that would change and exits 1.
//! * `qa --source FILE --target FILE --source-locale L --target-locale L
//!   [--json]` — compare a translation catalog with its source (the
//!   findings of [`rhoella::qa_catalog`], one line each, then
//!   `qa: N finding(s)`; exit 1 when there is at least one finding, 0
//!   clean, 2 on a usage error or a missing file).
//! * `diff OLD NEW [--json]` — the changes between two catalog
//!   versions (the records of [`rhoella::diff_catalog`], then
//!   `diff: N change(s)`; exit 0, 2 on a usage error or a missing
//!   file).
//! * `extract FILE...` — a JSON catalog stub: per file, per message,
//!   its attributes, variables and references.
//! * `xliff export FILE [--format ftl|mf2] [--source-locale L]
//!   [--target-locale L] [--out FILE] [--json]` / `xliff import FILE
//!   [--format ftl|mf2] [--out FILE] [--source] [--json]` — the XLIFF
//!   2.2 round-trip (Core + the Plural, Gender, and Select module
//!   `pgs:1.0`) over [`rhoella::xliff`]; losses and the summary go to
//!   standard error, exit 0 on success, 1 on a conversion error, 2 on a
//!   usage error or a missing file.
//! * `migrate icu-mf1 FILE... [--format mf2|ftl] [--id ID] [--locale
//!   LOCALE] [--out FILE] [--json]` — convert ICU MessageFormat 1
//!   messages to MessageFormat 2 (default) or Fluent over
//!   [`rhoella::migrate`]; losses and the summary go to standard error,
//!   exit 0 when every file converted (losses are reported, not
//!   failures), 1 when a file could not be parsed or converted (the
//!   other files still convert), 2 on a usage error or a missing file.
//! * `version` / `help`.

use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

use rhoella::FluentError;

const USAGE: &str = "Usage: rhoella <command> [options] [files...]

Commands:
  lint FILE...                 parse FTL resources; report the parser's errors (exit 1 on errors)
  validate FILE... [--locale LOCALE] [--cldr PATH]
                               cross-reference checks: undefined message / term / attribute
                               references, duplicate ids, and select keys against the sealed
                               CLDR plural categories (when a locale and the package are given)
  qa --source FILE --target FILE --source-locale L --target-locale L [--json]
                               compare a translation catalog with its source: missing/extra messages
                               and attributes, variables, terms, plural arms, values identical to the
                               source (exit 1 on findings)
  diff OLD NEW [--json]        list the changes between two catalog versions (entries, values,
                               attributes, variables, terms, plural arms)
  fmt [--check] [--stdin] FILE...
                               canonical pretty-printing of FTL resources; --check lists the
                               files that would change and exits 1; --stdin formats stdin
  extract FILE...              emit a JSON catalog stub of message ids, attributes, variables
                               and references
  xliff export FILE [--format ftl|mf2] [--source-locale L] [--target-locale L] [--out FILE] [--json]
                               write an XLIFF 2.2 document (Core + the Plural, Gender, and Select
                               module pgs:1.0) from FTL (default) or MessageFormat 2 source
  xliff import FILE [--format ftl|mf2] [--out FILE] [--source] [--json]
                               read an XLIFF 2.2 document back into FTL (default) or MessageFormat 2
                               source (a segment's <target> when present, else <source>)
  migrate icu-mf1 FILE... [--format mf2|ftl] [--id ID] [--locale LOCALE] [--out FILE] [--json]
                               convert ICU MessageFormat 1 messages to MessageFormat 2 (default) or
                               Fluent (FTL); losses and the summary go to standard error
  cldr verify [PATH]           verify the sealed CLDR data package (every artifact's seal)
  cldr locales [PATH]          list the sealed package's locales and its release
  doctor [--cldr PATH]         print the engine and CLDR package diagnostics
  version                      print the version
  help                         this text";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    ExitCode::from(run(&args))
}

fn run(args: &[String]) -> u8 {
    let Some(command) = args.first() else {
        eprintln!("{USAGE}");
        return 1;
    };
    let rest = &args[1..];
    match command.as_str() {
        "lint" => lint(rest),
        "validate" => validate(rest),
        "qa" => qa(rest),
        "diff" => diff(rest),
        "fmt" => fmt_command(rest),
        "extract" => extract(rest),
        "xliff" => xliff(rest),
        "migrate" => migrate(rest),
        "cldr" => cldr(rest),
        "doctor" => doctor(rest),
        "version" | "--version" | "-v" => {
            println!("rhoella {}", env!("CARGO_PKG_VERSION"));
            0
        }
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            0
        }
        other => {
            eprintln!("rhoella: unknown command {other:?}");
            eprintln!("{USAGE}");
            2
        }
    }
}

fn usage_error(message: &str) -> u8 {
    eprintln!("rhoella: {message}");
    eprintln!("{USAGE}");
    2
}

/// The error message without the variant prefix (the Ruby errors' own
/// `message`: a `CldrError` prints its detail, not "CldrError: …").
fn error_message(error: &FluentError) -> String {
    match error {
        FluentError::Cldr(message) => message.clone(),
        other => other.to_string(),
    }
}

fn read_file(file: &str) -> Option<String> {
    match std::fs::read_to_string(file) {
        Ok(source) => Some(source),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("rhoella: no such file {file}");
            None
        }
        Err(error) => {
            eprintln!("rhoella: cannot read {file}: {error}");
            None
        }
    }
}

// --- lint ---------------------------------------------------------------

fn lint(files: &[String]) -> u8 {
    if files.is_empty() {
        return usage_error("lint needs at least one FILE");
    }
    let mut errors = 0usize;
    for file in files {
        let Some(source) = read_file(file) else {
            return 2;
        };
        for record in rhoella::cst::diagnostics(&source) {
            errors += 1;
            println!("{file}: {}: {}", record.kind, record.message);
        }
    }
    println!("lint: {} file(s), {} error(s)", files.len(), errors);
    if errors == 0 {
        0
    } else {
        1
    }
}

// --- validate -----------------------------------------------------------

fn validate(args: &[String]) -> u8 {
    let mut locale: Option<String> = None;
    let mut cldr_path: Option<String> = None;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--locale" => {
                let Some(value) = args.get(i + 1) else {
                    return usage_error("--locale needs a value");
                };
                locale = Some(value.clone());
                i += 2;
            }
            "--cldr" => {
                let Some(value) = args.get(i + 1) else {
                    return usage_error("--cldr needs a value");
                };
                cldr_path = Some(value.clone());
                i += 2;
            }
            other => {
                files.push(other.to_string());
                i += 1;
            }
        }
    }
    if files.is_empty() {
        return usage_error("validate needs at least one FILE");
    }
    if let Some(path) = &cldr_path {
        rhoella::cldr_data::set_data_dir(Some(PathBuf::from(path)));
    }

    let mut sources: Vec<(String, String)> = Vec::new();
    for file in &files {
        let Some(source) = read_file(file) else {
            return 2;
        };
        sources.push((file.clone(), source));
    }
    let report = rhoella::validate::validate(&sources, locale.as_deref());
    for line in &report.errors {
        println!("{line}");
    }
    println!(
        "validate: {} file(s), {} message(s), {} error(s)",
        report.files,
        report.messages,
        report.errors.len()
    );
    if report.errors.is_empty() {
        0
    } else {
        1
    }
}

// --- qa -----------------------------------------------------------------

/// `qa --source FILE --target FILE --source-locale L --target-locale L
/// [--json]` — compare a translation catalog with its source
/// (rhoella/rhoella#497). Mirrors the gem CLI's output lines and exit
/// codes: exit 1 when there is at least one finding, 0 clean, 2 on a
/// usage error or a missing file.
fn qa(args: &[String]) -> u8 {
    let mut source_file: Option<String> = None;
    let mut target_file: Option<String> = None;
    let mut source_locale: Option<String> = None;
    let mut target_locale: Option<String> = None;
    let mut json = false;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--source" => {
                source_file = args.get(i + 1).cloned();
                i += 2;
            }
            "--target" => {
                target_file = args.get(i + 1).cloned();
                i += 2;
            }
            "--source-locale" => {
                source_locale = args.get(i + 1).cloned();
                i += 2;
            }
            "--target-locale" => {
                target_locale = args.get(i + 1).cloned();
                i += 2;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            other => {
                if other.starts_with("--") {
                    return usage_error(&format!("unknown option {other}"));
                }
                return usage_error(&format!("qa takes no positional arguments: {other}"));
            }
        }
    }
    let Some(source_file) = source_file else {
        return usage_error("qa needs --source FILE");
    };
    let Some(target_file) = target_file else {
        return usage_error("qa needs --target FILE");
    };
    let Some(source_locale) = source_locale else {
        return usage_error("qa needs --source-locale LOCALE");
    };
    let Some(target_locale) = target_locale else {
        return usage_error("qa needs --target-locale LOCALE");
    };
    let Some(source) = read_file(&source_file) else {
        return 2;
    };
    let Some(target) = read_file(&target_file) else {
        return 2;
    };
    let report = match rhoella::qa_catalog(&source, &target, &source_locale, &target_locale) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("rhoella: {}", error_message(&error));
            return 1;
        }
    };
    let findings: Vec<serde_json::Value> =
        report["findings"].as_array().cloned().unwrap_or_default();
    if json {
        let doc = serde_json::json!({
            "source": source_file,
            "target": target_file,
            "findings": findings,
            "summary": {"findings": findings.len()},
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&doc).expect("a JSON tree serializes")
        );
    } else {
        for finding in &findings {
            println!("{}", finding_line(finding));
        }
        println!("qa: {} finding(s)", findings.len());
    }
    if findings.is_empty() {
        0
    } else {
        1
    }
}

// --- diff ---------------------------------------------------------------

/// `diff OLD NEW [--json]` — the changes between two FTL catalog
/// versions (rhoella/rhoella#497). Mirrors the gem CLI's output lines
/// and exit codes: exit 0 (a diff is informational), 2 on a usage error
/// or a missing file.
fn diff(args: &[String]) -> u8 {
    let mut json = false;
    let mut files: Vec<String> = Vec::new();
    for arg in args {
        if arg == "--json" {
            json = true;
        } else if arg.starts_with("--") {
            return usage_error(&format!("unknown option {arg}"));
        } else {
            files.push(arg.clone());
        }
    }
    if files.len() != 2 {
        return usage_error("diff needs OLD and NEW files");
    }
    let Some(old_source) = read_file(&files[0]) else {
        return 2;
    };
    let Some(new_source) = read_file(&files[1]) else {
        return 2;
    };
    let report = match rhoella::diff_catalog(&old_source, &new_source) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("rhoella: {}", error_message(&error));
            return 1;
        }
    };
    let changes: Vec<serde_json::Value> = report["changes"].as_array().cloned().unwrap_or_default();
    if json {
        let doc = serde_json::json!({
            "old": files[0],
            "new": files[1],
            "changes": changes,
            "summary": {"changes": changes.len()},
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&doc).expect("a JSON tree serializes")
        );
    } else {
        for change in &changes {
            println!("{}", finding_line(change));
        }
        println!("diff: {} change(s)", changes.len());
    }
    0
}

/// One finding/change line: `CODE: entry[.attribute]` plus ` (detail)`
/// when the detail is non-empty; a parse-error renders as
/// `parse-error: side: message`.
fn finding_line(record: &serde_json::Value) -> String {
    let code = record["code"].as_str().unwrap_or("");
    if code == "parse-error" {
        return format!(
            "parse-error: {}: {}",
            record["side"].as_str().unwrap_or(""),
            record["detail"].as_str().unwrap_or("")
        );
    }
    let mut subject = record["entry"].as_str().unwrap_or("").to_string();
    if let Some(attribute) = record["attribute"].as_str() {
        subject.push('.');
        subject.push_str(attribute);
    }
    let detail = record["detail"].as_str().unwrap_or("");
    if detail.is_empty() {
        format!("{code}: {subject}")
    } else {
        format!("{code}: {subject} ({detail})")
    }
}

// --- fmt ----------------------------------------------------------------

fn fmt_command(args: &[String]) -> u8 {
    let mut check = false;
    let mut stdin = false;
    let mut files: Vec<String> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--check" => check = true,
            "--stdin" => stdin = true,
            other if other.starts_with("--") => {
                return usage_error(&format!("fmt: unknown option {other:?}"));
            }
            other => files.push(other.to_string()),
        }
    }
    if stdin {
        if !files.is_empty() {
            return usage_error("fmt: --stdin takes no FILE");
        }
        let mut source = String::new();
        if let Err(error) = std::io::stdin().read_to_string(&mut source) {
            eprintln!("rhoella: cannot read stdin: {error}");
            return 2;
        }
        return match rhoella::fmt::format_source(&source) {
            Ok(formatted) => {
                if check {
                    if formatted == source {
                        0
                    } else {
                        1
                    }
                } else {
                    print!("{formatted}");
                    0
                }
            }
            Err(diagnostics) => {
                for record in &diagnostics {
                    eprintln!("stdin: {}: {}", record.kind, record.message);
                }
                1
            }
        };
    }
    if files.is_empty() {
        return usage_error("fmt needs at least one FILE");
    }

    let mut changed = 0usize;
    let mut errors = 0usize;
    for file in &files {
        let Some(source) = read_file(file) else {
            return 2;
        };
        match rhoella::fmt::format_source(&source) {
            Ok(formatted) => {
                if formatted != source {
                    changed += 1;
                    if check {
                        println!("{file}");
                    } else if let Err(error) = std::fs::write(file, &formatted) {
                        eprintln!("rhoella: cannot write {file}: {error}");
                        return 2;
                    }
                }
            }
            Err(diagnostics) => {
                for record in &diagnostics {
                    errors += 1;
                    eprintln!("{file}: {}: {}", record.kind, record.message);
                }
            }
        }
    }
    if check {
        println!(
            "fmt: {} file(s), {} need formatting, {} error(s)",
            files.len(),
            changed,
            errors
        );
    }
    if errors > 0 || (check && changed > 0) {
        1
    } else {
        0
    }
}

// --- extract ------------------------------------------------------------

fn extract(args: &[String]) -> u8 {
    let mut files: Vec<String> = Vec::new();
    for arg in args {
        if arg.starts_with("--") {
            return usage_error(&format!("extract: unknown option {arg:?}"));
        }
        files.push(arg.clone());
    }
    if files.is_empty() {
        return usage_error("extract needs at least one FILE");
    }
    let mut sources: Vec<(String, String)> = Vec::new();
    for file in &files {
        let Some(source) = read_file(file) else {
            return 2;
        };
        sources.push((file.clone(), source));
    }
    let extraction = rhoella::extract::extract(&sources);
    for (file, record) in &extraction.diagnostics {
        eprintln!("{file}: {}: {}", record.kind, record.message);
    }
    let rendered =
        serde_json::to_string_pretty(&extraction.catalog).expect("a JSON tree serializes");
    println!("{rendered}");
    if extraction.diagnostics.is_empty() {
        0
    } else {
        1
    }
}

// --- xliff --------------------------------------------------------------

fn xliff(args: &[String]) -> u8 {
    match args.first().map(|s| s.as_str()) {
        Some("export") => xliff_export(&args[1..]),
        Some("import") => xliff_import(&args[1..]),
        _ => usage_error("xliff needs a subcommand: export | import"),
    }
}

fn xliff_json_doc(file: &str, result: &rhoella::xliff::XliffResult) -> serde_json::Value {
    let losses: Vec<serde_json::Value> = result
        .losses
        .iter()
        .map(|loss| {
            let mut object = serde_json::Map::new();
            object.insert(
                "severity".to_string(),
                serde_json::json!(loss.severity.as_str()),
            );
            object.insert("category".to_string(), serde_json::json!(loss.category));
            object.insert("message".to_string(), serde_json::json!(loss.message));
            serde_json::Value::Object(object)
        })
        .collect();
    let mut file_object = serde_json::Map::new();
    file_object.insert("path".to_string(), serde_json::json!(file));
    file_object.insert("format".to_string(), serde_json::json!(result.format));
    file_object.insert(
        "id".to_string(),
        match &result.id {
            Some(id) => serde_json::json!(id),
            None => serde_json::Value::Null,
        },
    );
    file_object.insert("text".to_string(), serde_json::json!(result.text));
    file_object.insert("losses".to_string(), serde_json::Value::Array(losses));
    let mut summary = serde_json::Map::new();
    summary.insert("files".to_string(), serde_json::json!(1));
    summary.insert("errors".to_string(), serde_json::json!(0));
    summary.insert("losses".to_string(), serde_json::json!(result.losses.len()));
    let mut doc = serde_json::Map::new();
    doc.insert(
        "files".to_string(),
        serde_json::Value::Array(vec![serde_json::Value::Object(file_object)]),
    );
    doc.insert("summary".to_string(), serde_json::Value::Object(summary));
    serde_json::Value::Object(doc)
}

fn xliff_export(args: &[String]) -> u8 {
    let mut format = "ftl".to_string();
    let mut source_locale = "en".to_string();
    let mut target_locale: Option<String> = None;
    let mut out_file: Option<String> = None;
    let mut json = false;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--format" => {
                format = args.get(i + 1).cloned().unwrap_or_default();
                if format != "ftl" && format != "mf2" {
                    return usage_error("--format must be ftl or mf2");
                }
                i += 2;
            }
            "--source-locale" => {
                source_locale = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--target-locale" => {
                target_locale = Some(args.get(i + 1).cloned().unwrap_or_default());
                i += 2;
            }
            "--out" => {
                out_file = args.get(i + 1).cloned();
                i += 2;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            other => {
                if other.starts_with("--") {
                    return usage_error(&format!("unknown option {other}"));
                }
                files.push(other.to_string());
                i += 1;
            }
        }
    }
    if files.len() != 1 {
        return usage_error("xliff export needs exactly one FILE");
    }
    let file = &files[0];
    let Some(source) = read_file(file) else {
        return 2;
    };
    let options = rhoella::xliff::ExportOptions {
        format,
        id: None,
        source_language: source_locale,
        target_language: target_locale,
        original: None,
        kinds: Vec::new(),
    };
    let result = match rhoella::xliff::export_with(&source, &options) {
        Ok(result) => result,
        Err(error) => {
            eprintln!("{file}: {}", error.message());
            eprintln!("xliff export: 1 file(s), 0 loss(es), 1 error(s)");
            return 1;
        }
    };
    for loss in &result.losses {
        eprintln!(
            "{file}: {} [{}]: {}",
            loss.severity.as_str(),
            loss.category,
            loss.message
        );
    }
    if json {
        let doc = xliff_json_doc(file, &result);
        println!(
            "{}",
            serde_json::to_string_pretty(&doc).expect("a JSON tree serializes")
        );
    } else if let Some(out) = &out_file {
        if let Err(error) = std::fs::write(out, &result.text) {
            eprintln!("rhoella: cannot write {out}: {error}");
            return 2;
        }
        eprintln!("xliff export: wrote {out}");
    } else {
        print!("{}", result.text);
    }
    eprintln!(
        "xliff export: 1 file(s), {} loss(es), 0 error(s)",
        result.losses.len()
    );
    0
}

fn xliff_import(args: &[String]) -> u8 {
    let mut format = "ftl".to_string();
    let mut out_file: Option<String> = None;
    let mut json = false;
    let mut source = false;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--format" => {
                format = args.get(i + 1).cloned().unwrap_or_default();
                if format != "ftl" && format != "mf2" {
                    return usage_error("--format must be ftl or mf2");
                }
                i += 2;
            }
            "--out" => {
                out_file = args.get(i + 1).cloned();
                i += 2;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            "--source" => {
                source = true;
                i += 1;
            }
            other => {
                if other.starts_with("--") {
                    return usage_error(&format!("unknown option {other}"));
                }
                files.push(other.to_string());
                i += 1;
            }
        }
    }
    if files.len() != 1 {
        return usage_error("xliff import needs exactly one FILE");
    }
    let file = &files[0];
    let Some(xml) = read_file(file) else {
        return 2;
    };
    let translation = if source { "source" } else { "target" };
    let result = match rhoella::xliff::import_with(&xml, &format, translation) {
        Ok(result) => result,
        Err(error) => {
            eprintln!("{file}: {}", error.message());
            eprintln!("xliff import: 1 file(s), 0 loss(es), 1 error(s)");
            return 1;
        }
    };
    for loss in &result.losses {
        eprintln!(
            "{file}: {} [{}]: {}",
            loss.severity.as_str(),
            loss.category,
            loss.message
        );
    }
    if json {
        let doc = xliff_json_doc(file, &result);
        println!(
            "{}",
            serde_json::to_string_pretty(&doc).expect("a JSON tree serializes")
        );
    } else if let Some(out) = &out_file {
        if let Err(error) = std::fs::write(out, &result.text) {
            eprintln!("rhoella: cannot write {out}: {error}");
            return 2;
        }
        eprintln!("xliff import: wrote {out}");
    } else {
        print!("{}", result.text);
    }
    eprintln!(
        "xliff import: 1 file(s), {} loss(es), 0 error(s)",
        result.losses.len()
    );
    0
}

// --- migrate ------------------------------------------------------------

fn migrate(args: &[String]) -> u8 {
    match args.first().map(|s| s.as_str()) {
        Some("icu-mf1") => migrate_icu_mf1(&args[1..]),
        _ => usage_error("migrate needs a subcommand: icu-mf1"),
    }
}

/// The FTL message id for a file: the basename without its extension,
/// non-`[A-Za-z0-9_-]` runs folded to `_`, a leading non-letter
/// dropped, empty → `message` (the reference `ftl_id_for`).
fn ftl_id_for(file: &str) -> String {
    let name = std::path::Path::new(file)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| file.to_string());
    let stem = match name.rfind('.') {
        Some(i) => name[..i].to_string(),
        None => name,
    };
    let mut folded = String::new();
    let mut in_run = false;
    for c in stem.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            folded.push(c);
            in_run = false;
        } else if !in_run {
            folded.push('_');
            in_run = true;
        }
    }
    let trimmed = folded.trim_start_matches(|c: char| !c.is_ascii_alphabetic());
    if trimmed.is_empty() {
        "message".to_string()
    } else {
        trimmed.to_string()
    }
}

fn migrate_json_doc(
    records: &[(String, rhoella::migrate::MigrateResult)],
    files_len: usize,
    errors: usize,
    total_losses: usize,
) -> serde_json::Value {
    let files: Vec<serde_json::Value> = records
        .iter()
        .map(|(file, result)| {
            let losses: Vec<serde_json::Value> = result
                .losses
                .iter()
                .map(|loss| {
                    let mut object = serde_json::Map::new();
                    object.insert(
                        "severity".to_string(),
                        serde_json::json!(loss.severity.as_str()),
                    );
                    object.insert("category".to_string(), serde_json::json!(loss.category));
                    object.insert("message".to_string(), serde_json::json!(loss.message));
                    serde_json::Value::Object(object)
                })
                .collect();
            let mut arguments = serde_json::Map::new();
            for (name, var) in &result.arguments {
                arguments.insert(name.clone(), serde_json::json!(var));
            }
            let mut file_object = serde_json::Map::new();
            file_object.insert("path".to_string(), serde_json::json!(file));
            file_object.insert("format".to_string(), serde_json::json!(result.format));
            file_object.insert(
                "id".to_string(),
                match &result.id {
                    Some(id) => serde_json::json!(id),
                    None => serde_json::Value::Null,
                },
            );
            file_object.insert("text".to_string(), serde_json::json!(result.text));
            file_object.insert(
                "arguments".to_string(),
                serde_json::Value::Object(arguments),
            );
            file_object.insert("losses".to_string(), serde_json::Value::Array(losses));
            serde_json::Value::Object(file_object)
        })
        .collect();
    let mut summary = serde_json::Map::new();
    summary.insert("files".to_string(), serde_json::json!(files_len));
    summary.insert("errors".to_string(), serde_json::json!(errors));
    summary.insert("losses".to_string(), serde_json::json!(total_losses));
    let mut doc = serde_json::Map::new();
    doc.insert("files".to_string(), serde_json::Value::Array(files));
    doc.insert("summary".to_string(), serde_json::Value::Object(summary));
    serde_json::Value::Object(doc)
}

fn migrate_icu_mf1(args: &[String]) -> u8 {
    let mut format = "mf2".to_string();
    let mut id: Option<String> = None;
    let mut locale: Option<String> = None;
    let mut out_file: Option<String> = None;
    let mut json = false;
    let mut files: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--format" => {
                format = args.get(i + 1).cloned().unwrap_or_default();
                if format != "mf2" && format != "ftl" {
                    return usage_error("--format must be mf2 or ftl");
                }
                i += 2;
            }
            "--id" => {
                id = args.get(i + 1).cloned();
                i += 2;
            }
            "--locale" => {
                locale = args.get(i + 1).cloned();
                i += 2;
            }
            "--out" => {
                out_file = args.get(i + 1).cloned();
                i += 2;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            other => {
                if other.starts_with("--") {
                    return usage_error(&format!("unknown option {other}"));
                }
                files.push(other.to_string());
                i += 1;
            }
        }
    }
    if files.is_empty() {
        return usage_error("migrate icu-mf1 needs at least one FILE");
    }

    let mut records: Vec<(String, rhoella::migrate::MigrateResult)> = Vec::new();
    let mut errors = 0usize;
    let mut total_losses = 0usize;
    for file in &files {
        let Some(source) = read_file(file) else {
            return 2;
        };
        let msg_id = id.clone().unwrap_or_else(|| {
            if format == "ftl" {
                ftl_id_for(file)
            } else {
                "m".to_string()
            }
        });
        match rhoella::migrate::icu_mf1_with(&source, &format, &msg_id, locale.as_deref()) {
            Ok(result) => {
                total_losses += result.losses.len();
                for loss in &result.losses {
                    eprintln!(
                        "{file}: {} [{}]: {}",
                        loss.severity.as_str(),
                        loss.category,
                        loss.message
                    );
                }
                records.push((file.clone(), result));
            }
            Err(error) => {
                errors += 1;
                eprintln!("{file}: {}", error.message());
            }
        }
    }

    if json {
        let doc = migrate_json_doc(&records, files.len(), errors, total_losses);
        println!(
            "{}",
            serde_json::to_string_pretty(&doc).expect("a JSON tree serializes")
        );
    } else {
        let text: String = records
            .iter()
            .map(|(file, result)| {
                let body = if result.text.ends_with('\n') {
                    result.text.clone()
                } else {
                    format!("{}\n", result.text)
                };
                if files.len() > 1 {
                    format!("# {file}\n{body}")
                } else {
                    body
                }
            })
            .collect();
        if let Some(out) = &out_file {
            if let Err(error) = std::fs::write(out, &text) {
                eprintln!("rhoella: cannot write {out}: {error}");
                return 2;
            }
            eprintln!("migrate: wrote {out}");
        } else {
            print!("{text}");
        }
    }
    eprintln!(
        "migrate: {} file(s), {} loss(es), {} error(s)",
        files.len(),
        total_losses,
        errors
    );
    if errors == 0 {
        0
    } else {
        1
    }
}

// --- cldr ---------------------------------------------------------------

fn cldr(args: &[String]) -> u8 {
    let sub = args.first().map(|s| s.as_str());
    let path = args.get(1).cloned();
    match sub {
        Some("verify") | Some("locales") => {
            if let Some(path) = &path {
                if !std::path::Path::new(path).join("manifest.json").is_file() {
                    eprintln!("rhoella: {path} carries no manifest.json - not a sealed package");
                    return 1;
                }
                rhoella::cldr_data::set_data_dir(Some(PathBuf::from(path)));
            }
            if sub == Some("verify") {
                match rhoella::cldr_data::verify() {
                    Ok(_) => {
                        let locales = rhoella::cldr_data::locales();
                        let release = rhoella::cldr_data::release();
                        match (locales, release) {
                            (Ok(locales), Ok(release)) => {
                                println!(
                                    "cldr: verified {} locales, release {release}",
                                    locales.len()
                                );
                                0
                            }
                            (Err(error), _) | (_, Err(error)) => {
                                eprintln!("cldr: {}", error_message(&error));
                                1
                            }
                        }
                    }
                    Err(error) => {
                        eprintln!("cldr: {}", error_message(&error));
                        1
                    }
                }
            } else {
                match rhoella::cldr_data::locales() {
                    Ok(locales) => {
                        println!("{}", locales.join(" "));
                        0
                    }
                    Err(error) => {
                        eprintln!("cldr: {}", error_message(&error));
                        1
                    }
                }
            }
        }
        _ => usage_error("cldr needs a subcommand: verify | locales"),
    }
}

// --- doctor -------------------------------------------------------------

fn doctor(args: &[String]) -> u8 {
    let mut cldr_path: Option<String> = None;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--cldr" => {
                let Some(value) = args.get(i + 1) else {
                    return usage_error("--cldr needs a value");
                };
                cldr_path = Some(value.clone());
                i += 2;
            }
            other => return usage_error(&format!("doctor: unknown argument {other:?}")),
        }
    }
    println!("rhoella {}", env!("CARGO_PKG_VERSION"));
    println!("engine: rust (rhoella-rs core)");
    println!(
        "platform: {}/{}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let dir = match cldr_path {
        Some(path) => {
            rhoella::cldr_data::set_data_dir(Some(PathBuf::from(&path)));
            Some(path)
        }
        None => std::env::var("RHOELLA_CLDR_DATA")
            .ok()
            .filter(|value| !value.is_empty()),
    };
    let Some(dir) = dir else {
        println!("cldr package: none (set RHOELLA_CLDR_DATA or pass --cldr PATH)");
        return 0;
    };
    println!("cldr package: {dir}");
    match rhoella::cldr_data::verify() {
        Ok(_) => match (rhoella::cldr_data::release(), rhoella::cldr_data::locales()) {
            (Ok(release), Ok(locales)) => {
                println!("seal: verified ({release}, {} locales)", locales.len());
                0
            }
            (Err(error), _) | (_, Err(error)) => {
                println!("seal: FAILED — {}", error_message(&error));
                1
            }
        },
        Err(error) => {
            println!("seal: FAILED — {}", error_message(&error));
            1
        }
    }
}
