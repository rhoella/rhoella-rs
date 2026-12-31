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
