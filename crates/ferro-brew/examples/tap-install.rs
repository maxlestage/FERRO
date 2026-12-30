//! Not a command of FERRO: what it would install of formulas and casks of other taps than
//! Homebrew's own, or why it cannot, one JSON a file and a system.
//!
//! ```sh
//! cargo run -p ferro-brew --example tap-install -- arm64_tahoe Formula/vault.rb Casks/viewer.rb
//! ```

use std::path::Path;
use std::process::ExitCode;

use ferro_brew::elsewhere::{Item, System, read};
use ferro_brew::{Prefix, Tag, steps};
use serde_json::json;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(tag) = args.next().as_deref().and_then(Tag::parse) else {
        eprintln!("which system? (arm64_tahoe, x86_64_linux…)");
        return ExitCode::from(2);
    };
    let root = if tag.is_linux() {
        "/home/linuxbrew/.linuxbrew"
    } else {
        "/opt/homebrew"
    };
    let prefix = Prefix::new(Path::new(root));
    let mut code = ExitCode::SUCCESS;
    for file in args {
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(error) => {
                eprintln!("{file}: {error}");
                code = ExitCode::FAILURE;
                continue;
            }
        };
        // In the directory of its tap, or of what is taken of it.
        let path = |parts: &Path| parts.to_string_lossy().into_owned();
        let (tap, file_of) = match file.split_once("/Formula/") {
            Some((tap, file)) => (tap.to_owned(), format!("Formula/{file}")),
            None => (String::from("."), path(Path::new(&file))),
        };
        let beside = |other: &str| std::fs::read_to_string(Path::new(&tap).join(other)).ok();
        let system = System {
            tag: &tag,
            prefix: &prefix,
            avx2: true,
            macos: (!tag.is_linux()).then_some("26.5"),
            tap: Some((&file_of, &beside)),
        };
        let name = Path::new(&file).file_stem().and_then(|name| name.to_str());
        let mut said = match read(name.unwrap_or_default(), &text, &system) {
            Ok(Item::Package(package)) => {
                let keg = prefix.keg(&package.formula.name, &package.formula.version);
                let context = steps::Context::new(&prefix, &keg, tag.is_linux());
                match steps::check_another(&context, &package.formula.steps) {
                    Ok(()) => json!({
                        "package": package.formula.version,
                        "url": package.source.url(),
                        "notes": package.notes,
                    }),
                    Err(why) => json!({ "refused": why.to_string() }),
                }
            }
            Ok(Item::Application(cask)) => json!({
                "application": cask.version,
                "url": cask.urls,
            }),
            Err(why) => json!({ "refused": why.to_string() }),
        };
        said["file"] = json!(file);
        println!("{said}");
    }
    code
}
