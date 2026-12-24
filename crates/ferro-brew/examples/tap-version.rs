//! Not a command of FERRO: what [`ferro_brew::tapversion`] reads in formulas and casks, one
//! JSON a file, for the comparison with another reader.
//!
//! ```sh
//! cargo run -p ferro-brew --example tap-version -- Formula/vault.rb Casks/viewer.rb
//! ```

use std::process::ExitCode;

use ferro_brew::tapversion;
use serde_json::json;

fn main() -> ExitCode {
    let mut code = ExitCode::SUCCESS;
    for file in std::env::args().skip(1) {
        let text = match std::fs::read(&file) {
            Ok(bytes) => String::from_utf8(bytes).ok(),
            Err(error) => {
                eprintln!("{file}: {error}");
                code = ExitCode::FAILURE;
                continue;
            }
        };
        let mut said = match text.as_deref().map(tapversion::read) {
            Some(Ok(found)) => json!(found),
            Some(Err(why)) => json!({ "unknown": why.to_string() }),
            None => json!({ "unknown": "its file is not a text" }),
        };
        said["file"] = json!(file);
        println!("{said}");
    }
    code
}
