//! Thin stdio JSON-RPC 2.0 MCP server entrypoint for `bilanx-mcp`.

#![forbid(unsafe_code)]

use std::env;
use std::process::ExitCode;

use bilanx::mcp::BilanxMcpHandler;
use bilanx::velum::mcp::{serve_stdio, Access};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let access = match arg_refs.as_slice() {
        [] => Access::ReadWrite,
        ["--read-only"] => Access::ReadOnly,
        ["-h"] | ["--help"] => {
            println!(
                "bilanx-mcp {} - newline-delimited JSON-RPC 2.0 MCP server over stdio\n\
                 USAGE: bilanx-mcp [--read-only]",
                env!("CARGO_PKG_VERSION")
            );
            return ExitCode::SUCCESS;
        }
        ["-V"] | ["--version"] => {
            println!("bilanx-mcp {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        other => {
            eprintln!(
                "error: unknown or unexpected argument(s): {}\n\
                 USAGE: bilanx-mcp [--read-only | -h | --help | -V | --version]",
                other.join(" ")
            );
            return ExitCode::from(2);
        }
    };
    let handler = BilanxMcpHandler::new();
    match serve_stdio(&handler, access) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("bilanx-mcp fatal I/O error: {e}");
            ExitCode::from(2)
        }
    }
}
