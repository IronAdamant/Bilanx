//! Thin CLI entrypoint for the `bilanx` standalone binary.

#![forbid(unsafe_code)]

use std::process::ExitCode;

use bilanx::cli::CliRunner;

fn main() -> ExitCode {
    ExitCode::from(CliRunner.run_env())
}
