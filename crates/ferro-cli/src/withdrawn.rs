//! What the registries withdrew, and what refreshing them changed, as they are shown.

use std::path::Path;
use std::process::ExitCode;

use ferro_core::{
    Changes, Error, Ferro, KeyChange, Leaving, Outdated, Withdrawal, WithdrawalRequest,
    WithdrawalSeverity, WithdrawnPackage, undo_withdrawal, withdraw_version,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::output::{NOTHING_NEWER, Output, unfollowed_json, up_to_date};

/// The most items said of a kind: `--json` has them all.
const MOST: usize = 10;

/// `ferro tap withdraw`: for those who publish a registry.
pub fn withdraw(
    out: &Output,
    directory: &Path,
    package: &str,
    advice: (Option<&str>, WithdrawalSeverity, Option<&str>),
    take_back: bool,
) -> Result<ExitCode, Error> {
    let (reason, severity, instead) = advice;
    let (name, version) = match package.split_once('@') {
        Some((name, version)) => (name, Some(version)),
        None => (package, None),
    };
    let done = match take_back {
        true => undo_withdrawal(directory, name, version)?,
        false => withdraw_version(
            directory,
            &WithdrawalRequest {
                name,
                version,
                severity,
                reason: reason.unwrap_or_default(),
                instead,
            },
        )?,
    };
    if out.json {
        out.json(&json!({ "undone": take_back, "withdrew": done }));
        return Ok(ExitCode::SUCCESS);
    }
    if take_back {
        let files = std::iter::once(&done.file).chain(&done.removed);
        let files = files.cloned().collect::<Vec<_>>().join(", ");
        match &done.still {
            None => out.done(package, &format!("no longer withdrawn: {files} removed")),
            Some(still) => {
                out.done(package, &format!("{files} removed"));
                out.warning(&format!(
                    "{package} is still withdrawn, with the whole package, by {still}: `ferro tap withdraw {} {name} --undo` takes that back",
                    directory.display()
                ));
            }
        }
        out.line("  its formula is not put back: take it from the history of the registry");
    } else {
        out.done(package, &format!("withdrawn in {}", done.file));
        for file in &done.removed {
            out.line(&format!("  {file} removed"));
        }
        for file in &done.adjusted {
            out.line(&format!(
                "  {file} advised a version that has gone: {}",
                match instead {
                    Some(instead) => format!("it says {instead} now"),
                    None => "it advises none now".to_owned(),
                }
            ));
        }
        if !done.needed_by.is_empty() {
            out.warning(&format!(
                "{} needed it, and the registry has nothing left that answers: withdraw or change what cannot be installed any more",
                done.needed_by.join(", ")
            ));
        }
        if !done.removed.iter().any(|file| file.ends_with(".toml")) {
            out.warning(&format!(
                "the registry had no formula of {package}: those who installed it are told all the same"
            ));
        }
    }
    let delegation = done.delegation;
    let delegation = delegation.map(|name| format!(" --delegation {name}"));
    out.line(&format!(
        "It counts once the registry is signed and published: ferro tap sign {}{} --key <file>",
        directory.display(),
        delegation.unwrap_or_default()
    ));
    Ok(ExitCode::SUCCESS)
}

/// The rows of `ferro outdated --json`: what has a newer version, then what was withdrawn
/// and has none.
pub fn outdated_json(outdated: &[Outdated], withdrawn: &[WithdrawnPackage]) -> Vec<Value> {
    let remedy = |name: &str| {
        let mut active = withdrawn.iter().filter(|w| !w.kept);
        active.find(|w| w.name == name).map(|w| w.remedy.clone())
    };
    let mut rows: Vec<Value> = Vec::new();
    for package in outdated {
        let mut row = json!(package);
        if let (Some(row), Some(remedy)) = (row.as_object_mut(), remedy(&package.name)) {
            row.insert("remedy".to_owned(), json!(remedy));
        }
        rows.push(row);
    }
    for package in stuck(withdrawn, outdated) {
        rows.push(json!({
            "name": package.name,
            "installed": package.version,
            "available": null,
            "registry": package.registry,
            "pinned": package.pinned,
            "major": false,
            "kept": package.kept,
            "withdrawn": package.withdrawal,
            "remedy": package.remedy,
        }));
    }
    rows
}

/// Those that are not among the packages that have a newer version.
fn stuck<'a>(
    withdrawn: &'a [WithdrawnPackage],
    outdated: &'a [Outdated],
) -> impl Iterator<Item = &'a WithdrawnPackage> {
    let there = |w: &WithdrawnPackage| outdated.iter().any(|o| !w.kept && o.name == w.name);
    withdrawn.iter().filter(move |w| !there(w))
}

/// `ferro outdated`, for FERRO's own packages. `over`: some of Homebrew's get nothing newer
/// any more, which is told after them, with what comes from a project that is over.
pub fn own_outdated(ferro: &Ferro, over: bool, out: &Output) -> Result<(), Error> {
    let outdated = ferro.outdated()?;
    let withdrawn = ferro.withdrawn()?;
    let unfollowed = ferro.unfollowed()?;
    if out.json {
        let mut rows = outdated_json(&outdated, &withdrawn);
        rows.extend(unfollowed_json(&unfollowed, &ferro.pins()?));
        with_projects(&mut rows, &ferro.without_project()?, &ferro.pins()?, ferro)?;
        out.json(&rows);
        return Ok(());
    }
    out.outdated(&outdated);
    for package in stuck(&withdrawn, &outdated) {
        let kept = if package.kept { "  (kept beside)" } else { "" };
        out.line(&format!(
            "{:<14} {} withdrawn{kept}",
            package.name, package.version
        ));
    }
    if outdated.is_empty() {
        out.hint(match over {
            true => NOTHING_NEWER,
            false => up_to_date(&withdrawn, &unfollowed),
        });
    }
    warn(out, &withdrawn);
    out.unfollowed(&unfollowed);
    Ok(())
}

/// Says which come from a project that is archived or gone: on their row, or on one of their
/// own when they have no newer version.
fn with_projects(
    rows: &mut Vec<Value>,
    ended: &[Leaving],
    pins: &[(String, String, i64)],
    ferro: &Ferro,
) -> Result<(), Error> {
    for package in ended {
        // That of a version kept beside is not about this one.
        let mut there = rows.iter_mut();
        let there = there.find(|row| row["name"] == package.name.as_str() && row["kept"] != true);
        if let Some(row) = there {
            row["retired"] = json!(package.retired);
            continue;
        }
        let installed = ferro.installed(&package.name)?;
        let pinned = pins.iter().find(|(name, ..)| *name == package.name);
        rows.push(json!({
            "name": package.name,
            "installed": package.version,
            "available": null,
            "registry": installed.map(|package| package.registry),
            "pinned": pinned.map(|(_, version, _)| version),
            "major": false,
            "retired": package.retired,
        }));
    }
    Ok(())
}

/// Each installed version that was withdrawn: why, and what to do.
pub fn warn(out: &Output, withdrawn: &[WithdrawnPackage]) {
    for package in withdrawn {
        out.warning(&package.line());
    }
}

/// The installed packages, for `--json`: those that were withdrawn say so.
pub fn list_json(packages: &[impl Serialize], withdrawn: &[WithdrawnPackage]) -> Value {
    let rows = packages.iter().map(|package| {
        let mut row = json!(package);
        let mut active = withdrawn.iter().filter(|w| !w.kept);
        let found = active.find(|w| row["name"] == w.name.as_str());
        if let (Some(row), Some(found)) = (row.as_object_mut(), found) {
            row.insert("withdrawn".to_owned(), json!(found.withdrawal));
            row.insert("remedy".to_owned(), json!(found.remedy));
        }
        row
    });
    Value::Array(rows.collect())
}

/// `1.1.0, on 2026-12-23 as dangerous: "…"; use 1.1.1 instead`.
pub fn row(withdrawal: &Withdrawal) -> String {
    let version = match withdrawal.is_whole() {
        true => "every version",
        false => &withdrawal.version,
    };
    let instead = withdrawal.instead.as_ref();
    let instead = instead.map(|version| format!("; use {version} instead"));
    format!(
        "{version}, on {} as {}: \"{}\"{}",
        withdrawal.date,
        withdrawal.severity.as_str(),
        withdrawal.reason,
        instead.unwrap_or_default()
    )
}

fn some(items: impl ExactSizeIterator<Item = String>) -> String {
    let more = items.len().saturating_sub(MOST);
    let mut text = items.take(MOST).collect::<Vec<_>>().join(", ");
    if more > 0 {
        text.push_str(&format!(" and {more} more (`--json` has them all)"));
    }
    text
}

/// What refreshing `registry` changed, briefly. What is installed and withdrawn is never
/// left out.
pub fn changes(out: &Output, registry: &str, changes: &Changes) {
    let named = |v: &ferro_core::NamedVersion| format!("{} {}", v.name, v.version);
    let list = |label: &str, items: &[ferro_core::NamedVersion]| {
        if !items.is_empty() {
            out.note(&format!("  {label} {}", some(items.iter().map(named))));
        }
    };
    list("new:", &changes.added);
    if !changes.updated.is_empty() {
        let updated = changes.updated.iter();
        let updated = updated.map(|u| format!("{} {} → {}", u.name, u.from, u.to));
        out.note(&format!("  updated: {}", some(updated)));
    }
    list("removed:", &changes.removed);

    let named = |name: &str, version: &str| match version {
        "*" => name.to_owned(),
        version => format!("{name} {version}"),
    };
    let (here, elsewhere): (Vec<_>, Vec<_>) = changes
        .withdrawn
        .iter()
        .partition(|w| !w.installed.is_empty());
    for withdrawal in here {
        warn(out, &withdrawal.installed);
    }
    for new in elsewhere.iter().take(MOST) {
        let withdrawal = &new.withdrawal;
        out.note(&format!(
            "  withdrawn: {} {}",
            withdrawal.name,
            row(withdrawal)
        ));
    }
    if elsewhere.len() > MOST {
        let more = elsewhere.len() - MOST;
        out.note(&format!("  withdrawn: {more} more (`--json` has them all)"));
    }
    let (other, same): (Vec<_>, Vec<_>) = changes.restored.iter().partition(|r| r.other_content);
    if !same.is_empty() {
        let same = same.iter().map(|r| {
            let gone = if r.offered { "" } else { " (not offered)" };
            format!("{}{gone}", named(&r.name, &r.version))
        });
        out.note(&format!("  no longer withdrawn: {}", some(same)));
    }
    if !other.is_empty() {
        let other: Vec<String> = other
            .iter()
            .flat_map(|r| r.other_versions.iter().map(|v| named(&r.name, v)))
            .collect();
        out.warning(&format!(
            "registry `{registry}` withdrew these versions, and publishes them again under the same number with other files: {}",
            some(other.into_iter())
        ));
    }
    let unknown: Vec<String> = changes
        .restored
        .iter()
        .flat_map(|r| r.not_compared.iter().map(|v| named(&r.name, v)))
        .collect();
    if !unknown.is_empty() {
        out.warning(&format!(
            "registry `{registry}` publishes these versions again without having said what they were when it withdrew them: their files may be others: {}",
            some(unknown.into_iter())
        ));
    }
    if !changes.altered.is_empty() {
        let altered = changes.altered.iter().map(|v| named(&v.name, &v.version));
        out.warning(&format!(
            "registry `{registry}` gives other files for versions it had already published: {}",
            some(altered)
        ));
    }
    for change in changes.keys.iter().take(MOST) {
        out.warning(&key_change(registry, change));
    }
    if changes.keys.len() > MOST {
        let more = changes.keys.len() - MOST;
        out.warning(&format!(
            "{more} more changes of keys (`--json` has them all)"
        ));
    }
}

fn key_change(registry: &str, change: &KeyChange) -> String {
    let Some(delegation) = &change.delegation else {
        let to = short(change.to.as_deref().unwrap_or_default());
        return format!("registry `{registry}` changed its keys: {to} now");
    };
    let packages = change.packages.join(", ");
    match (&change.from, &change.to) {
        (from, Some(to)) => format!(
            "registry `{registry}`: {} {} `{delegation}` ({})",
            packages,
            match from {
                Some(_) => "still delegated, the keys or the packages changed:",
                None => "now signed by the delegation",
            },
            short(to)
        ),
        (_, None) => {
            format!("registry `{registry}`: the delegation `{delegation}` signs nothing any more")
        }
    }
}

/// Keys by their end, as they are told apart: `2 of …mVq1fA8=, …`.
fn short(keys: &str) -> String {
    let words = keys.split(' ').map(|word| {
        let end = if word.ends_with(',') { "," } else { "" };
        match word.trim_end_matches(',').strip_prefix("ed25519:") {
            Some(key) => {
                let from = key.char_indices().rev().nth(7).map_or(0, |(at, _)| at);
                format!("…{}{end}", &key[from..])
            }
            None => word.to_owned(),
        }
    });
    words.collect::<Vec<_>>().join(" ")
}

/// `, signed 41 days ago`.
pub fn signed(date: Option<&str>) -> String {
    let Some(signed) = date.and_then(ferro_model::parse_date) else {
        return String::new();
    };
    let Some(today) = ferro_model::parse_date(&ferro_core::today()) else {
        return String::new();
    };
    match (today - signed) / 86_400 {
        ..=0 => ", signed today".to_owned(),
        1 => ", signed yesterday".to_owned(),
        days => format!(", signed {days} days ago"),
    }
}
