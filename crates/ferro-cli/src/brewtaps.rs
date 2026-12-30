//! `brew tap`, `untap`, `tap-info`, `trust` and `--repository <tap>`: the sources of packages
//! that are not Homebrew's own. FERRO reads the file of the package that is asked for, and runs
//! none of their programs.

use std::path::{Path, PathBuf};

use ferro_core::Ferro;
use ferro_core::homebrew::BrewError;
use ferro_core::homebrew::survey::Tap;
use serde_json::{Value, json};

use crate::args::{BrewKind, TrustKind};
use crate::brew::{Removal, agree_removal, remove};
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

/// `brew tap <name>`: from then on, a name that Homebrew's catalog does not have is looked for
/// there too. Nothing of it is copied here.
pub fn tap(
    ferro: &mut Ferro,
    name: &str,
    address: Option<&str>,
    out: &Output,
) -> Result<(), Error> {
    let (user, repo) = parts(name)?;
    let short = format!("{user}/{repo}");
    let there = |tap: &Tap| tap.name == short && tap.path.is_some();
    if user == "homebrew"
        || (ferro.brew_tap_is_added(&short) && address.is_none())
        || ferro.brew_status()?.survey.taps.iter().any(there)
    {
        return Ok(());
    }
    let repository = ferro.brew_tap_add(&short, address)?;
    out.line(&format!("{short} is added: github.com/{repository}"));
    out.hint(&format!(
        "Its packages are installed by their name, or in full: `ferro install {short}/NAME`. \
         `ferro brew untap {short}` takes it away."
    ));
    Ok(())
}

/// `brew untap <names>`. `force`: what came from them is uninstalled first.
pub fn untap(ferro: &mut Ferro, names: &[String], force: bool, out: &Output) -> Result<(), Error> {
    for name in names {
        let (user, repo) = parts(name)?;
        let short = format!("{user}/{repo}");
        let there = |tap: &Tap| tap.name == short && tap.path.is_some();
        if !ferro.brew_tap_is_added(&short) && ferro.brew_status()?.survey.taps.iter().any(there) {
            return Err(refused(format!(
                "{short} is one of the Homebrew that is here: FERRO does not remove its files"
            )));
        }
        if force && ferro.brew_tap_is_added(&short) {
            let packages = ferro.brew_tap_installed(&short)?;
            let kind = BrewKind::default();
            let removal = Removal {
                yes: true,
                ..Removal::default()
            };
            if !packages.is_empty()
                && let Some(accepted) = agree_removal(ferro, &packages, &kind, removal, out)?
            {
                remove(ferro, &packages, &kind, removal, accepted, out)?;
            }
        }
        ferro.brew_tap_drop(&short)?;
        out.line(&format!("{short} is taken away"));
    }
    Ok(())
}

/// What Homebrew says of a source, for what is known of it here.
fn described(ferro: &Ferro, name: &str, tap: Option<&Tap>, at: &Path) -> Result<Value, Error> {
    let (user, repo) = parts(name)?;
    let path = tap.and_then(|tap| tap.path.clone());
    let source = ferro.brew_tap_source(&format!("{user}/{repo}"));
    let source = source.map(|repository| format!("https://github.com/{repository}"));
    Ok(json!({
        "name": format!("{user}/{repo}"),
        "user": if user == "homebrew" { "Homebrew" } else { &user },
        "repo": repo,
        "repository": format!("homebrew-{repo}"),
        "installed": path.is_some() || source.is_some(),
        "path": path.map_or_else(|| place(at, name), Ok)?,
        "official": user == "homebrew",
        "trusted": user == "homebrew",
        "remote": tap.and_then(|tap| tap.remote.clone()).or(source),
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
        for name in ferro.brew_taps()? {
            let tap = taps.iter().find(|tap| tap.name == name);
            if ferro.brew_tap_is_added(&name) || tap.is_some_and(|tap| tap.path.is_some()) {
                all.push(described(ferro, &name, tap, &at)?);
            }
        }
    }
    for name in names {
        let (user, repo) = parts(name)?;
        let short = format!("{user}/{repo}");
        let tap = taps.iter().find(|tap| tap.name == short);
        all.push(described(ferro, name, tap, &at)?);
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
            (_, true) if !Path::new(&text("path")).is_dir() => "added to FERRO".to_owned(),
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

/// `brew untrust`: FERRO asks for the full name of a package, or for its tap to be added,
/// and that alone lets it in. There is nothing to take back.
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

/// `brew trust`: FERRO runs no program of the other sources, so that there is nothing to
/// trust, and what is asked for goes on.
pub fn trust(kind: TrustKind, names: &[String], out: &Output) -> Result<(), Error> {
    if let (true, Some(name)) = (kind.command, names.first()) {
        return Err(refused(format!(
            "{name} is not trusted: FERRO runs no command of the sources added to Homebrew"
        )));
    }
    if !names.is_empty() {
        out.note(&format!(
            "Nothing to trust in {}: FERRO reads the files of the other sources, and runs none.",
            names.join(", ")
        ));
    } else if !out.json {
        out.note(
            "No trusted taps, formulae, casks or commands: FERRO reads the files of the other \
             sources, and runs none.",
        );
    } else if kind.tap || kind.formula || kind.cask || kind.command {
        out.json(&json!([]));
    } else {
        out.json(&json!({ "taps": [], "formulae": [], "casks": [], "commands": [] }));
    }
    Ok(())
}
