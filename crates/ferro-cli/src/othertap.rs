//! What is said of the packages and the applications that are not of Homebrew's own catalog.

use serde_json::{Value, json};

/// Adds to what is said in JSON of something installed the tap it is from, when that is not
/// Homebrew's own.
pub fn with_tap(mut said: Value, tap: Option<String>) -> Value {
    if let Some(tap) = tap {
        said["tap"] = json!(tap);
    }
    said
}

/// The tap in what `info` says of a source: the other one is `file`.
pub fn tap(from: Option<&str>) -> Option<String> {
    from.filter(|from| *from != "file").map(str::to_owned)
}

pub fn source(from: &str) -> &str {
    match from {
        "file" => "a file",
        tap => tap,
    }
}

/// The row `Installed` of a package of Homebrew's catalog, when another one has its place.
pub fn another(version: &str, from: &str) -> String {
    format!(
        "no: the one that is here, {version}, comes from {}",
        source(from)
    )
}

/// The rows of `ferro info` for what is described from its receipt alone. `theirs`: what
/// Homebrew's catalog has under the same name.
pub fn source_rows(from: &str, theirs: Option<&str>, row: impl Fn(&str, &str)) {
    row(
        "Comes from",
        &match from {
            "file" => "a file: nobody tells FERRO more".to_owned(),
            tap => format!("{tap}, which FERRO does not read: only Homebrew follows it"),
        },
    );
    if let Some(theirs) = theirs {
        let said = "Homebrew's own catalog has another one of this name: `ferro info";
        row("Not to mix up", &format!("{said} {theirs}`"));
    }
}
