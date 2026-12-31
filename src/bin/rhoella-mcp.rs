//! `rhoella-mcp` — the Rhoella Model Context Protocol server
//! (rhoella/rhoella-rs#144).
//!
//! Speaks MCP over stdin/stdout (newline-delimited JSON-RPC 2.0): the
//! stateless 2026-07-28 revision plus the classic `initialize` handshake
//! (2025-11-25 and earlier). Clients spawn it and talk to it; see
//! `docs/mcp.md` for the protocol surface and the tool schemas.

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "Usage: rhoella-mcp [--cldr PATH]

The Rhoella Model Context Protocol (MCP) server for localization tools:
lint, validate, format and extract Fluent (FTL) resources; segment text
(UAX #29 / UAX #14); collate strings; transliterate; convert units;
verify the sealed CLDR data package.

Speaks MCP over stdin/stdout (newline-delimited JSON-RPC 2.0): the
stateless 2026-07-28 revision and the classic initialize handshake.

  --cldr PATH  point the CLDR loader at a sealed rhoella-cldr package
               (default: RHOELLA_CLDR_DATA or the installed package)
  --version    print the version
  --help       this text";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut index = 0usize;
    while index < args.len() {
        match args[index].as_str() {
            "--cldr" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("rhoella-mcp: --cldr needs a PATH");
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                };
                let dir = std::path::Path::new(value);
                if !dir.join("manifest.json").is_file() {
                    eprintln!("rhoella-mcp: {value} carries no manifest.json - not a sealed package");
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                }
                rhoella::cldr_data::set_data_dir(Some(PathBuf::from(value)));
                index += 2;
            }
            "--version" | "-V" | "-v" => {
                println!("rhoella-mcp {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("rhoella-mcp: unknown argument {other:?}");
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    ExitCode::from(rhoella::mcp::run_stdio() as u8)
}
