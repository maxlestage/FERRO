//! `brew tap`, `tap-info`, `trust` and `--repository <tap>`: the other sources a Homebrew has.
//! FERRO takes nothing from them. It says what is there, to the programs that ask before they
//! do anything else.

use std::path::{Path, PathBuf};

use ferro_core::Ferro;
use ferro_core::homebrew::BrewError;
use ferro_core::homebrew::survey::Tap;
use serde_json::{Value, json};

use crate::args::TrustKind;
use crate::output::Output;

type Error = ferro_core::Error;

fn refused(why: String) -> Error {
    BrewError::Refused(why).into()
}

/// `user/repo`, as Homebrew writes it: `Acme/homebrew-tools` is `acme/tools`.
fn parts(name: &str) -> Result<(String, String), Error> {
    let name = name.to_lowercase();
    let parts = name.split_once('/').map(|(user, repo)| {
        let short = ["homebrew-", "linuxbrew-"];
        let short = short.iter().find_map(|start| repo.strip_prefix(start));
        (user.to_owned(), short.unwrap_or(repo).to_owned())
    });
    let fine = |part: &str| !part.is_empty() && !part.contains('/') && !part.starts_with('.');
    parts
        .filter(|(user, repo)| fine(user) && fine(repo))
        .ok_or_else(|| refused(format!("`{name}` is not the name of a source: user/name")))
}

/// Where a source is in the code of Homebrew, or would be: programs look whether it exists.
pub fn place(repository: &Path, name: &str) -> Result<PathBuf, Error> {
    let (user, repo) = parts(name)?;
    let taps = repository.join("Library/Taps").join(user);
    Ok(taps.join(format!("homebrew-{repo}")))
}

/// `brew tap <name>`: nothing to do for one that is there.
pub fn tap(ferro: &Ferro, name: &str) -> Result<(), Error> {
    let (user, repo) = parts(name)?;
    let short = format!("{user}/{repo}");
    let there = |tap: &Tap| tap.name == short && tap.path.is_some();
    if user == "homebrew" || ferro.brew_status()?.survey.taps.iter().any(there) {
        return Ok(());
    }
    Err(refused(format!(
        "{name} is not added: its packages are programs in Ruby that only Homebrew runs. FERRO \
         installs those Homebrew publishes itself, and has registries of its own (`ferro tap \
         add`)"
    )))
}

/// What Homebrew says of a source, for what is known of it here.
fn described(name: &str, tap: Option<&Tap>, at: &Path) -> Result<Value, Error> {
    let (user, repo) = parts(name)?;
    let path = tap.and_then(|tap| tap.path.clone());
    Ok(json!({
        "name": format!("{user}/{repo}"),
        "user": if user == "homebrew" { "Homebrew" } else { &user },
        "repo": repo,
        "repository": format!("homebrew-{repo}"),
        "installed": path.is_some(),
        "path": path.map_or_else(|| place(at, name), Ok)?,
        "official": user == "homebrew",
        "trusted": user == "homebrew",
        "remote": tap.and_then(|tap| tap.remote.as_ref()),
        "packages_installed": tap.map_or(0, |tap| tap.installed),
    }))
}

pub fn info(ferro: &Ferro, names: &[String], out: &Output) -> Result<(), Error> {
    let status = ferro.brew_status()?;
    let root = status.place.prefix.root().to_path_buf();
    let at = status.survey.repository.clone().unwrap_or(root);
    let taps = &status.survey.taps;
    let mut all = Vec::new();
    if names.is_empty() {
        for tap in taps.iter().filter(|tap| tap.path.is_some()) {
            all.push(described(&tap.name, Some(tap), &at)?);
        }
    }
    for name in names {
        let (user, repo) = parts(name)?;
        let short = format!("{user}/{repo}");
        let tap = taps.iter().find(|tap| tap.name == short);
        all.push(described(name, tap, &at)?);
    }
    if out.json {
        out.json(&all);
        return Ok(());
    }
    if all.is_empty() {
        out.hint("No other source of packages is here.");
    }
    for tap in all {
        let text = |key: &str| tap[key].as_str().unwrap_or_default().to_owned();
        let state = match (tap["official"] == true, tap["installed"] == true) {
            (true, _) => "of Homebrew itself: FERRO installs its packages".to_owned(),
            (_, true) => text("path"),
            (_, false) => "not here".to_owned(),
        };
        out.line(&format!("{}: {state}", text("name")));
        if !text("remote").is_empty() {
            out.line(&format!("  From          {}", text("remote")));
        }
        if tap["packages_installed"] != 0 {
            out.line(&format!("  Installed     {}", tap["packages_installed"]));
        }
    }
    Ok(())
}

/// `brew untrust`: none of them ever is, so that there is nothing to take back.
pub fn untrust(
    ferro: &Ferro,
    kind: TrustKind,
    names: &[String],
    out: &Output,
) -> Result<(), Error> {
    if names.is_empty() {
        let survey = ferro.brew_status()?.survey;
        let here = survey.taps.iter().filter(|tap| tap.path.is_some());
        let taps: Vec<&str> = here.map(|tap| &*tap.name).collect();
        if out.json {
            out.json(&json!({ "taps": taps }));
        } else if taps.is_empty() {
            out.line("No untrusted taps, formulae, casks or commands.");
        } else {
            out.line("Untrusted taps:");
            for tap in taps {
                out.line(&format!("  {tap}"));
            }
        }
        return Ok(());
    }
    for name in names {
        let what = match kind {
            TrustKind { formula: true, .. } => "formula",
            TrustKind { cask: true, .. } => "cask",
            TrustKind { command: true, .. } => "command",
            TrustKind { tap: false, .. } if name.matches('/').count() != 1 => "formula",
            _ => "tap",
        };
        if what == "tap" && parts(name)?.0 == "homebrew" {
            out.line(&format!("Official tap {name} is always trusted."));
        } else {
            out.line(&format!("Not trusted {what}: {name}"));
        }
    }
    Ok(())
}

/// What is trusted among the other sources: nothing, FERRO runs nothing of theirs.
pub fn trust(kind: TrustKind, names: &[String], out: &Output) -> Result<(), Error> {
    if !names.is_empty() {
        return Err(refused(format!(
            "{} is not trusted: it is of a source added to Homebrew, and FERRO takes nothing \
             from them",
            names.join(", ")
        )));
    }
    if !out.json {
        out.note("No trusted taps, formulae, casks or commands: FERRO takes nothing from them.");
    } else if kind.tap || kind.formula || kind.cask || kind.command {
        out.json(&json!([]));
    } else {
        out.json(&json!({ "taps": [], "formulae": [], "casks": [], "commands": [] }));
    }
    Ok(())
}
