//! `ferro`.

use std::process::ExitCode;

fn main() -> ExitCode {
    ferro_cli::run(std::env::args_os().collect())
}
