//! `ferro`.

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    // Said here once and for all: nothing outside of the program can say another one.
    let machine_policy = Path::new(ferro_config::MACHINE_POLICY);
    ferro_cli::run(std::env::args_os().collect(), machine_policy)
}
