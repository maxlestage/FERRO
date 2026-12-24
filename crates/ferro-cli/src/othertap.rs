//! What is said of the packages and the applications that are not of Homebrew's own catalog,
//! and that FERRO does not compare with a newer version.

use ferro_core::{Error, Ferro, Kind, NotCompared};
use serde_json::{Value, json};

use crate::args::BrewKind;
use crate::output::{NOTHING_NEWER, Output};

/// Those of `kind`.
pub fn not_compared(ferro: &Ferro, kind: &BrewKind) -> Result<Vec<NotCompared>, Error> {
    let mut all = ferro.brew_not_compared()?;
    all.retain(|one| match one.kind {
        Kind::Package => !kind.cask,
        Kind::Cask => !kind.formula,
    });
    Ok(all)
}

/// What the lists of new versions say nothing of.
pub fn say(all: &[NotCompared], out: &Output) {
    let (taps, others): (Vec<_>, Vec<_>) = all.iter().partition(|one| one.tap.is_some());
    if !taps.is_empty() {
        let names: Vec<String> = taps.into_iter().map(NotCompared::full_name).collect();
        out.hint(&format!(
            "Not compared: {}, from other sources than Homebrew's own. Only Homebrew follows them.",
            names.join(", ")
        ));
    }
    if !others.is_empty() {
        let others = others.into_iter();
        let others = others.map(|one| format!("{} ({})", one.name, one.why));
        let others: Vec<String> = others.collect();
        out.hint(&format!("Not compared: {}.", others.join(", ")));
    }
}

/// The same, for the commands about all that is installed.
pub fn say_all(ferro: &Ferro, kind: &BrewKind, out: &Output) -> Result<(), Error> {
    say(&not_compared(ferro, kind)?, out);
    Ok(())
}

/// That there is no newer version, without saying it of `rest`, which was not looked at.
pub fn nothing_newer(rest: &[NotCompared]) -> &'static str {
    match rest.is_empty() {
        true => "Everything is up to date.",
        false => NOTHING_NEWER,
    }
}

/// The same after an upgrade of the packages `named`, or of all.
pub fn up_to_date(ferro: &Ferro, named: &[String]) -> &'static str {
    let rest = ferro.brew_not_compared().unwrap_or_default();
    // Of those that are named, a warning said it.
    nothing_newer(if named.is_empty() { &rest } else { &[] })
}

/// Adds their rows to those of `outdated --json`. `available` is `null`, as for all that has
/// no newer version there; `compared` tells that nobody looked.
pub fn with_rows(mut rows: Vec<Value>, rest: &[NotCompared]) -> Vec<Value> {
    let more = rest.iter().map(|one| {
        let mut row = json!({
            "name": one.name,
            "installed": one.version.as_deref().unwrap_or("?"),
            "available": null,
            "pinned": one.pinned,
            "source": "homebrew",
            "compared": false,
            "because": one.why,
        });
        if let Some(tap) = &one.tap {
            row["tap"] = json!(tap);
        }
        if one.kind == Kind::Cask {
            row["kind"] = "cask".into();
        }
        row
    });
    // One compiled from its development version can be there as disabled.
    let there = |row: &Value| {
        rows.iter()
            .any(|r| r["name"] == row["name"] && r["kind"] == row["kind"])
    };
    let more: Vec<Value> = more.filter(|row| !there(row)).collect();
    rows.extend(more);
    rows
}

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
