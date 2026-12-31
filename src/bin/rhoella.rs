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
//! * `extract FILE...` — a JSON catalog stub: per file, per message,
//!   its attributes, variables and references.
//! * `version` / `help`.

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

use rhoella::{CallArgs, Element, FluentError, Message};

const USAGE: &str = "Usage: rhoella <command> [options] [files...]

Commands:
  lint FILE...                 parse FTL resources; report the parser's errors (exit 1 on errors)
  validate FILE... [--locale LOCALE] [--cldr PATH]
                               cross-reference checks: undefined message / term / attribute
                               references, duplicate ids, and select keys against the sealed
                               CLDR plural categories (when a locale and the package are given)
  fmt [--check] [--stdin] FILE...
                               canonical pretty-printing of FTL resources; --check lists the
                               files that would change and exits 1; --stdin formats stdin
  extract FILE...              emit a JSON catalog stub of message ids, attributes, variables
                               and references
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
        "fmt" => fmt_command(rest),
        "extract" => extract(rest),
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

struct Entry {
    file: String,
    message: Message,
    attribute_order: Vec<String>,
}

struct WalkContext<'a> {
    by_id: &'a HashMap<String, &'a Message>,
    locale: Option<&'a str>,
    categories: Option<&'a [String]>,
}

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

    let mut entries: Vec<Entry> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for file in &files {
        let Some(source) = read_file(file) else {
            return 2;
        };
        for record in rhoella::cst::diagnostics(&source) {
            errors.push(format!("{file}: {}: {}", record.kind, record.message));
        }
        for cst_entry in rhoella::cst::parse(&source) {
            if cst_entry.kind != "message" {
                continue;
            }
            let Ok(parsed) = rhoella::parse(&cst_entry.text) else {
                continue;
            };
            let attribute_order: Vec<String> = cst_entry
                .attributes
                .as_ref()
                .map(|attributes| attributes.iter().map(|a| a.name.clone()).collect())
                .unwrap_or_default();
            for message in parsed {
                entries.push(Entry {
                    file: file.clone(),
                    message,
                    attribute_order: attribute_order.clone(),
                });
            }
        }
    }

    let mut by_id: HashMap<String, &Message> = HashMap::new();
    let mut seen_in: HashMap<String, String> = HashMap::new();
    for entry in &entries {
        if let Some(first) = seen_in.get(&entry.message.id) {
            errors.push(format!(
                "{}: duplicate id {:?} (also in {})",
                entry.file, entry.message.id, first
            ));
        } else {
            seen_in.insert(entry.message.id.clone(), entry.file.clone());
            by_id.insert(entry.message.id.clone(), &entry.message);
        }
    }

    let plural: Option<(String, Vec<String>)> = locale.as_ref().and_then(|loc| {
        match rhoella::cldr_data::plural_rules(loc, "cardinal") {
            Ok(Some(rules)) => {
                let mut categories: Vec<String> = rules.iter().map(|(key, _)| key.clone()).collect();
                if !categories.iter().any(|category| category == "other") {
                    categories.push("other".to_string());
                }
                Some((loc.clone(), categories))
            }
            _ => None,
        }
    });
    let context = WalkContext {
        by_id: &by_id,
        locale: plural.as_ref().map(|p| p.0.as_str()),
        categories: plural.as_ref().map(|p| p.1.as_slice()),
    };

    for entry in &entries {
        let where_ = format!("{}:{}", entry.file, entry.message.id);
        if let Some(pattern) = &entry.message.pattern {
            walk_elements(pattern, &context, &mut errors, &where_);
        }
        let ordered = ordered_attributes(&entry.message.attributes, &entry.attribute_order);
        for name in ordered {
            let elements = &entry.message.attributes[name];
            walk_elements(elements, &context, &mut errors, &format!("{where_}.{name}"));
        }
    }

    for line in &errors {
        println!("{line}");
    }
    println!(
        "validate: {} file(s), {} message(s), {} error(s)",
        files.len(),
        entries.len(),
        errors.len()
    );
    if errors.is_empty() {
        0
    } else {
        1
    }
}

fn ordered_attributes<'a>(
    attributes: &'a HashMap<String, Vec<Element>>,
    attribute_order: &'a [String],
) -> Vec<&'a String> {
    let mut ordered: Vec<&'a String> = attribute_order
        .iter()
        .filter(|name| attributes.contains_key(*name))
        .collect();
    let mut rest: Vec<&'a String> = attributes
        .keys()
        .filter(|name| !attribute_order.contains(name))
        .collect();
    rest.sort();
    ordered.extend(rest);
    ordered
}

fn walk_elements(
    elements: &[Element],
    context: &WalkContext,
    errors: &mut Vec<String>,
    where_: &str,
) {
    for element in elements {
        match element {
            Element::MessageRef(id) => {
                check_target(id, None, context, errors, where_, "message")
            }
            Element::MessageAttr { id, attr } => {
                check_target(id, Some(attr), context, errors, where_, "message")
            }
            Element::TermRef { id, args } => {
                check_target(id, None, context, errors, where_, "term");
                if let Some(args) = args {
                    walk_args(args, context, errors, where_);
                }
            }
            Element::TermAttr { id, attr, args } => {
                check_target(id, Some(attr), context, errors, where_, "term");
                if let Some(args) = args {
                    walk_args(args, context, errors, where_);
                }
            }
            Element::FuncRef { args, .. } => walk_args(args, context, errors, where_),
            Element::Select {
                selector, variants, ..
            } => {
                walk_elements(std::slice::from_ref(selector), context, errors, where_);
                if let Element::FuncRef { name, .. } = selector.as_ref() {
                    if name == "NUMBER" {
                        if let (Some(locale), Some(categories)) =
                            (context.locale, context.categories)
                        {
                            check_plural_select(variants, locale, categories, errors, where_);
                        }
                    }
                }
                for (_key, arm) in variants {
                    walk_elements(arm, context, errors, where_);
                }
            }
            _ => {}
        }
    }
}

fn walk_args(args: &CallArgs, context: &WalkContext, errors: &mut Vec<String>, where_: &str) {
    for value in &args.positional {
        walk_value(value, context, errors, where_);
    }
    for (_name, value) in &args.named {
        walk_value(value, context, errors, where_);
    }
}

fn walk_value(value: &Element, context: &WalkContext, errors: &mut Vec<String>, where_: &str) {
    walk_elements(std::slice::from_ref(value), context, errors, where_);
}

fn check_target(
    id: &str,
    attribute: Option<&str>,
    context: &WalkContext,
    errors: &mut Vec<String>,
    where_: &str,
    kind: &str,
) {
    match context.by_id.get(id) {
        None => errors.push(format!("{where_}: undefined {kind} {id:?}")),
        Some(target) => {
            if let Some(attribute) = attribute {
                if !target.attributes.contains_key(attribute) {
                    errors.push(format!(
                        "{where_}: {kind} {id:?} has no attribute .{attribute}"
                    ));
                }
            }
        }
    }
}

fn check_plural_select(
    variants: &[(String, Vec<Element>)],
    locale: &str,
    categories: &[String],
    errors: &mut Vec<String>,
    where_: &str,
) {
    for (key, _arm) in variants {
        if is_numeric_key(key) {
            continue;
        }
        if categories.iter().any(|category| category == key) {
            continue;
        }
        errors.push(format!(
            "{where_}: plural key [{key}] is not a CLDR plural category for {locale} (valid: {})",
            categories.join(", ")
        ));
    }
}

/// `\A-?\d+(?:\.\d+)?\z` — a numeric select key (no CLDR category
/// check).
fn is_numeric_key(key: &str) -> bool {
    let unsigned = key.strip_prefix('-').unwrap_or(key);
    let mut parts = unsigned.split('.');
    let integral = parts.next().unwrap_or("");
    let fractional = parts.next();
    if parts.next().is_some() {
        return false;
    }
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    digits(integral) && fractional.map_or(true, digits)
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
    let mut file_entries: Vec<serde_json::Value> = Vec::new();
    let mut errors = 0usize;
    for file in &files {
        let Some(source) = read_file(file) else {
            return 2;
        };
        for record in rhoella::cst::diagnostics(&source) {
            errors += 1;
            eprintln!("{file}: {}: {}", record.kind, record.message);
        }
        let mut message_entries: Vec<serde_json::Value> = Vec::new();
        for cst_entry in rhoella::cst::parse(&source) {
            if cst_entry.kind != "message" {
                continue;
            }
            let Ok(parsed) = rhoella::parse(&cst_entry.text) else {
                continue;
            };
            let attribute_order: Vec<String> = cst_entry
                .attributes
                .as_ref()
                .map(|attributes| attributes.iter().map(|a| a.name.clone()).collect())
                .unwrap_or_default();
            for message in parsed {
                let mut variables: Vec<String> = Vec::new();
                let mut references: Vec<String> = Vec::new();
                if let Some(pattern) = &message.pattern {
                    collect(pattern, &mut variables, &mut references);
                }
                let attributes = ordered_attributes(&message.attributes, &attribute_order);
                for name in &attributes {
                    collect(&message.attributes[*name], &mut variables, &mut references);
                }
                let attribute_names: Vec<&String> = attributes;
                let mut object = serde_json::Map::new();
                object.insert("id".to_string(), serde_json::json!(message.id));
                object.insert("attributes".to_string(), serde_json::json!(attribute_names));
                object.insert("variables".to_string(), serde_json::json!(variables));
                object.insert("references".to_string(), serde_json::json!(references));
                message_entries.push(serde_json::Value::Object(object));
            }
        }
        let mut object = serde_json::Map::new();
        object.insert("path".to_string(), serde_json::json!(file));
        object.insert("messages".to_string(), serde_json::Value::Array(message_entries));
        file_entries.push(serde_json::Value::Object(object));
    }
    let mut root = serde_json::Map::new();
    root.insert("files".to_string(), serde_json::Value::Array(file_entries));
    let rendered = serde_json::to_string_pretty(&serde_json::Value::Object(root))
        .expect("a JSON tree serializes");
    println!("{rendered}");
    if errors == 0 {
        0
    } else {
        1
    }
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|existing| existing == value) {
        list.push(value.to_string());
    }
}

fn collect(elements: &[Element], variables: &mut Vec<String>, references: &mut Vec<String>) {
    for element in elements {
        match element {
            Element::Var(name) => push_unique(variables, name),
            Element::MessageRef(id) => push_unique(references, id),
            Element::MessageAttr { id, .. } => push_unique(references, id),
            Element::TermRef { id, args } => {
                push_unique(references, id);
                if let Some(args) = args {
                    collect_args(args, variables, references);
                }
            }
            Element::TermAttr { id, args, .. } => {
                push_unique(references, id);
                if let Some(args) = args {
                    collect_args(args, variables, references);
                }
            }
            Element::FuncRef { args, .. } => collect_args(args, variables, references),
            Element::Select {
                selector, variants, ..
            } => {
                collect(std::slice::from_ref(selector), variables, references);
                for (_key, arm) in variants {
                    collect(arm, variables, references);
                }
            }
            _ => {}
        }
    }
}

fn collect_args(args: &CallArgs, variables: &mut Vec<String>, references: &mut Vec<String>) {
    for value in &args.positional {
        collect(std::slice::from_ref(value), variables, references);
    }
    for (_name, value) in &args.named {
        collect(std::slice::from_ref(value), variables, references);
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
    println!("platform: {}/{}", std::env::consts::OS, std::env::consts::ARCH);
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
        Ok(_) => match (
            rhoella::cldr_data::release(),
            rhoella::cldr_data::locales(),
        ) {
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
