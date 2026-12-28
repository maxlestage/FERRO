//! What is said of the packages and the applications that are not of Homebrew's own catalog,
//! which FERRO cannot install: those that have a newer version in their tap, and those that
//! nobody can compare.

use ferro_core::homebrew::Installed;
use ferro_core::homebrew::cask::Greedy;
use ferro_core::homebrew::plan::other_tap;
use ferro_core::{Elsewhere, Error, Ferro, HomebrewItself, Kind, Look, NotCompared, TapOutdated};
use serde_json::{Value, json};

use crate::args::BrewKind;
use crate::output::{NOTHING_NEWER, Output};

/// Whether one, by its kind and its name, is asked about.
pub type Wanted<'a> = &'a dyn Fn(Kind, &str) -> bool;

/// Those of `kind`.
pub fn not_compared(ferro: &Ferro, kind: &BrewKind) -> Result<Vec<NotCompared>, Error> {
    let mut all = ferro.brew_not_compared()?;
    all.retain(|one| match one.kind {
        Kind::Package => !kind.cask,
        Kind::Cask => !kind.formula,
    });
    Ok(all)
}

/// The same, compared with what their taps have. Among `named`, or all.
pub fn compared(
    ferro: &Ferro,
    kind: &BrewKind,
    greedy: Greedy,
    named: Option<Wanted<'_>>,
) -> Result<Elsewhere, Error> {
    ferro.brew_elsewhere(&Look {
        wanted: &|of, name| {
            let left_out = match of {
                Kind::Package => kind.cask,
                Kind::Cask => kind.formula,
            };
            !left_out && named.is_none_or(|named| named(of, name))
        },
        greedy,
        ask: true,
    })
}

/// The packages and the applications that are named in an upgrade: FERRO leaves them as they
/// are, and what their taps have is told.
pub fn of_named(
    ferro: &Ferro,
    packages: &[String],
    casks: &[String],
    greedy: Greedy,
    out: &Output,
) -> Result<Elsewhere, Error> {
    // Nobody would read it.
    if out.quiet || out.json {
        return Ok(Elsewhere::default());
    }
    let mut named = Vec::new();
    for name in packages {
        named.extend(
            ferro
                .brew_installed(name)?
                .map(|p| (Kind::Package, p.keg.name)),
        );
    }
    for name in casks {
        named.extend(ferro.cask_installed(name)?.map(|c| (Kind::Cask, c.token)));
    }
    let is_named = |of, name: &str| named.iter().any(|(kind, n)| *kind == of && n == name);
    // As one of Homebrew's, one that updates itself too.
    let mut elsewhere = compared(ferro, &BrewKind::default(), true.into(), Some(&is_named))?;
    elsewhere
        .newer
        .retain(|one| greedy.latest || one.available != "latest");
    // Why they stay as they are is said already.
    elsewhere.rest.retain(|one| one.looked_for);
    Ok(elsewhere)
}

/// Says it, with what installs them.
pub fn say_named(ferro: &Ferro, elsewhere: &Elsewhere, out: &Output) -> Result<(), Error> {
    for one in &elsewhere.newer {
        let has = format!("{} has {} {}", one.tap, one.name, one.available);
        out.hint(&match ferro.homebrew_itself()? {
            HomebrewItself::Here => {
                format!("{has}: `brew upgrade {}` installs it.", one.full_name())
            }
            HomebrewItself::Aside => {
                format!("{has}: `ferro brew restore` puts Homebrew back, which can install it.")
            }
            HomebrewItself::Nowhere => format!("{has}, which only Homebrew can install."),
        });
    }
    say(elsewhere, out);
    Ok(())
}

/// What the lists of new versions say nothing of.
pub fn say(elsewhere: &Elsewhere, out: &Output) {
    for note in &elsewhere.notes {
        out.warning(note);
    }
    let (theirs, others) = NotCompared::told(&elsewhere.rest);
    if let Some(names) = theirs {
        out.hint(&format!(
            "Not compared: {names}, from other sources than Homebrew's own. Only Homebrew \
             follows them."
        ));
    }
    if let Some(others) = others {
        out.hint(&format!("Not compared: {others}."));
    }
}

/// After an upgrade of all: what stays as it is.
pub fn say_all(ferro: &Ferro, kind: &BrewKind, out: &Output) -> Result<(), Error> {
    // Nobody would read it: the taps are not asked.
    if out.quiet || out.json {
        return Ok(());
    }
    let elsewhere = compared(ferro, kind, Greedy::default(), None)?;
    if !elsewhere.newer.is_empty() {
        let newer = elsewhere.newer.iter();
        let newer = newer.map(|one| format!("{} {}", one.full_name(), one.available));
        let newer: Vec<String> = newer.collect();
        out.hint(&format!("Newer: {}. {ONLY}", newer.join(", ")));
    }
    say(&elsewhere, out);
    Ok(())
}

const ONLY: &str = "Only Homebrew can install what comes from these taps for now.";

/// The lines of those that have a newer version.
pub fn show_newer(elsewhere: &Elsewhere, out: &Output) {
    for one in &elsewhere.newer {
        let pinned = if one.pinned { "  (pinned)" } else { "" };
        out.line(&format!(
            "{:<14} {} → {}  ({}){pinned}",
            one.name, one.installed, one.available, one.tap
        ));
    }
    if !elsewhere.newer.is_empty() {
        out.hint(ONLY);
    }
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

/// Adds the day the version was read, when its tap did not answer since.
pub fn with_day(mut row: Value, one: &TapOutdated) -> Value {
    if let Some(day) = &one.read_on {
        row["read_on"] = json!(day);
    }
    row
}

/// Adds their rows to those of `outdated --json`: `compared` tells whether FERRO could look.
/// When it could not, `available` is `null`, as for all that has no newer version.
pub fn with_all_rows(mut rows: Vec<Value>, elsewhere: &Elsewhere) -> Vec<Value> {
    rows.extend(elsewhere.newer.iter().map(|one| {
        let mut row = json!({
            "name": one.name,
            "installed": one.installed,
            "available": one.available,
            "pinned": one.pinned,
            "source": "homebrew",
            "tap": one.tap,
            "compared": true,
            "because": "only Homebrew can install it for now",
        });
        row = with_day(row, one);
        if one.kind == Kind::Cask {
            row["kind"] = "cask".into();
        }
        row
    }));
    with_rows(rows, &elsewhere.rest)
}

/// The same, of those that are not compared.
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

/// Where the installed `package` comes from, beside its name.
pub fn origin(package: &Installed) -> String {
    let from = package.receipt.from_file().then(|| "file".to_owned());
    let from = other_tap(package).or(from);
    from.as_deref().map_or("homebrew", source).to_owned()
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
            tap => format!("{tap}: only Homebrew installs it and upgrades it"),
        },
    );
    if let Some(theirs) = theirs {
        let said = "Homebrew's own catalog has another one of this name: `ferro info";
        row("Not to mix up", &format!("{said} {theirs}`"));
    }
}
