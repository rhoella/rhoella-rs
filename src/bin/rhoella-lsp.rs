//! `rhoella-lsp` — the Rhoella language server for Fluent (FTL) and
//! MessageFormat 2 (MF2) resources (rhoella/rhoella-rs#443).
//!
//! Speaks LSP over stdin/stdout (`Content-Length` framed JSON-RPC);
//! editors spawn it and talk to it. See `docs/lsp.md` for the protocol
//! surface and the editor setup.

use std::process::ExitCode;

const USAGE: &str = "Usage: rhoella-lsp [--stdio]

The Rhoella language server for Fluent (FTL) and MessageFormat 2 (MF2).
Speaks the Language Server Protocol over stdin/stdout (Content-Length
framed JSON-RPC); an editor spawns it and talks to it.

  --stdio      talk over stdin/stdout (the default; accepted for clients that pass it)
  --version    print the version
  --help       this text";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    for arg in &args {
        match arg.as_str() {
            "--stdio" => {}
            "--version" | "-V" | "-v" => {
                println!("rhoella-lsp {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("rhoella-lsp: unknown argument {other:?}");
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    ExitCode::from(rhoella::lsp::run_stdio() as u8)
}
