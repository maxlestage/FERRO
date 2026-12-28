//! `ferro mirror`: see [`ferro_core::Ferro::mirror_plan`].

use std::path::Path;
use std::process::ExitCode;

use ferro_core::{Counted, Error, Ferro, MirrorAsk, MirrorPlan, MirrorSystem};
use serde_json::json;

use crate::args::MirrorCommand;
use crate::output::{Output, size};
use crate::shell::Shell;

pub fn run(
    ferro: &mut Ferro,
    command: &MirrorCommand,
    out: &mut Output,
) -> Result<ExitCode, Error> {
    match command {
        MirrorCommand::Create {
            directory,
            packages,
            system,
            dry_run,
            yes,
        } => {
            let ask = MirrorAsk {
                create: true,
                packages: packages.clone(),
                systems: system.clone(),
                without: Vec::new(),
            };
            fill(ferro, directory, &ask, (false, *dry_run, *yes), out)
        }
        MirrorCommand::Update {
            directory,
            packages,
            system,
            without_system,
            prune,
            dry_run,
            yes,
        } => {
            let ask = MirrorAsk {
                create: false,
                packages: packages.clone(),
                systems: system.clone(),
                without: without_system.clone(),
            };
            fill(ferro, directory, &ask, (*prune, *dry_run, *yes), out)
        }
        MirrorCommand::Show { mirror } => show(ferro, mirror, out),
        MirrorCommand::Verify { directory } => verify(ferro, directory, out),
    }
}

/// A path, as it is to be typed.
fn word(path: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-+".contains(c);
    match path.chars().all(plain) {
        true => path.to_owned(),
        false => Shell::Bash.quote(path),
    }
}

/// `3 files, 12.0 MB`
fn weight(counted: &Counted) -> String {
    let files = |count: usize| format!("{count} file{}", if count == 1 { "" } else { "s" });
    let known = format!("{}, {}", files(counted.files), size(counted.bytes));
    match counted.unknown {
        0 => known,
        unknown => format!("{known} and {} whose size is not told", files(unknown)),
    }
}

fn systems(systems: &[MirrorSystem], out: &Output) {
    for system in systems {
        let mut catalogs = Vec::new();
        catalogs.extend(
            system
                .ferro
                .iter()
                .map(|version| format!("FERRO {version}")),
        );
        let homebrew = system.homebrew.iter();
        catalogs.extend(homebrew.map(|day| format!("Homebrew's catalog of {day}")));
        let with = match catalogs.is_empty() {
            true => String::new(),
            false => format!(" ({})", catalogs.join(", ")),
        };
        out.line(&format!("{}{with}", system.system));
        for package in &system.packages {
            out.line(&format!("  {} {}", package.name, package.version));
        }
        for left in &system.left_out {
            out.warning(&format!("{} is not in it: {}", left.name, left.why));
        }
    }
}

fn fill(
    ferro: &mut Ferro,
    directory: &Path,
    ask: &MirrorAsk,
    (prune, dry_run, yes): (bool, bool, bool),
    out: &mut Output,
) -> Result<ExitCode, Error> {
    // What an interruption left seems not to be installed.
    let _ = ferro.brew_put_right();
    out.step("Looking at what is published...");
    let plan = ferro.mirror_plan(directory, ask)?;
    if dry_run && out.json {
        out.json(&json!({ "dry_run": true, "plan": plan }));
        return Ok(ExitCode::SUCCESS);
    }
    if !out.json {
        told(&plan, prune, out);
    }
    if dry_run {
        out.note("Dry run: nothing was changed.");
        return Ok(ExitCode::SUCCESS);
    }
    let shown = plan.directory.display().to_string();
    let named = word(&shown);
    let mut going = plan.leaving;
    if prune && removes(&plan) {
        going = going.and(&plan.unneeded);
    }
    let question = match (plan.download.files > 0, going.files > 0) {
        (true, false) => format!("Download {} to {shown}?", weight(&plan.download)),
        (true, true) => format!(
            "Download {} to {shown}, and remove {} from it?",
            weight(&plan.download),
            weight(&going)
        ),
        (false, true) => format!("Remove {} from {shown}?", weight(&going)),
        (false, false) => String::new(),
    };
    if !question.is_empty() && !out.agreed(yes, &question) {
        return Ok(ExitCode::FAILURE);
    }
    if plan.there.files > 0 {
        out.step("Reading what is there already...");
    }
    let known = plan.notes.clone();
    let done = ferro.mirror_fill(plan, prune, out)?;
    let code = match done.missed.is_empty() {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    };
    if out.json {
        out.json(&done);
        return Ok(code);
    }
    for left in &done.missed {
        out.warning(&format!("{} is not in it: {}", left.name, left.why));
    }
    for note in done.notes.iter().filter(|note| !known.contains(note)) {
        out.warning(note);
    }
    if done.removed.files > 0 {
        out.done("removed", &weight(&done.removed));
    }
    let brought = match done.brought.files {
        0 => "nothing new was needed".to_owned(),
        _ => format!("{} more", weight(&done.brought)),
    };
    if !done.missed.is_empty() {
        out.failed(&format!(
            "{shown}: {brought}, and some could not be had: `ferro mirror update {named}` tries \
             again"
        ));
    } else {
        out.done(&shown, &brought);
        out.note(&format!(
            "    On the machine that is to use it: `ferro config set download.mirror {named}`, \
             with the place it has there."
        ));
    }
    Ok(code)
}

/// Whether there is something to remove, and nothing says to leave it.
fn removes(plan: &MirrorPlan) -> bool {
    plan.unneeded.files > 0 && plan.uncertain.is_empty() && plan.missed.is_empty()
}

/// What is about to be done.
fn told(plan: &MirrorPlan, prune: bool, out: &Output) {
    systems(&plan.systems, out);
    for note in &plan.notes {
        out.warning(note);
    }
    if plan.there.files > 0 {
        out.note(&format!("Already there: {}", weight(&plan.there)));
    }
    out.note(&format!("To download: {}", weight(&plan.download)));
    if let Some(room) = plan.room.filter(|room| *room < plan.download.bytes) {
        out.warning(&format!(
            "only {} are free on this disk: it will not hold all of it",
            size(room)
        ));
    }
    if !plan.dropped.is_empty() {
        out.warning(&format!(
            "not installed here, and no longer asked of this mirror: {}. {}",
            plan.dropped.join(", "),
            match prune && removes(plan) {
                true => "Their files are among those to remove",
                false => "Their files stay; to have them in it whatever is installed, name them",
            }
        ));
    }
    if !plan.without.is_empty() {
        out.note(&format!(
            "No longer for {}. To remove, as nothing else needs it: {}",
            plan.without.join(", "),
            weight(&plan.leaving)
        ));
    }
    if plan.unneeded.files > 0 {
        let unneeded = weight(&plan.unneeded);
        out.note(&match (prune, removes(plan)) {
            (true, true) => format!("To remove: {unneeded}"),
            (_, false) => {
                let mut why = plan.uncertain.clone();
                if why.is_empty() {
                    why.push("something could not be had".to_owned());
                }
                format!(
                    "No longer needed, it seems: {unneeded}. They stay, as they may be the last \
                     there are: {}",
                    why.join("; ")
                )
            }
            (false, true) => format!("No longer needed: {unneeded} (`--prune` removes them)"),
        });
    }
}

fn show(ferro: &Ferro, place: &str, out: &Output) -> Result<ExitCode, Error> {
    let info = ferro.mirror_show(place)?;
    if out.json {
        out.json(&info);
        return Ok(ExitCode::SUCCESS);
    }
    let Some(on) = &info.made_on else {
        out.warning(&format!(
            "{} was never finished: `ferro mirror update` goes on",
            info.place
        ));
        return Ok(ExitCode::SUCCESS);
    };
    out.line(&format!(
        "{}: {}, made on {on}",
        info.place,
        weight(&info.files)
    ));
    if let Some(official) = &info.official {
        out.line(&format!(
            "FERRO's catalog {}, which can be taken until {}",
            official.version, official.expires
        ));
    }
    systems(&info.systems, out);
    for note in &info.notes {
        out.warning(note);
    }
    Ok(ExitCode::SUCCESS)
}

fn verify(ferro: &Ferro, directory: &Path, out: &mut Output) -> Result<ExitCode, Error> {
    out.step("Reading every file...");
    let check = ferro.mirror_verify(directory, &mut ferro_core::Silent)?;
    let code = match check.good {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    };
    if out.json {
        out.json(&check);
        return Ok(code);
    }
    let named = word(&check.directory.display().to_string());
    for problem in &check.problems {
        out.failed(problem);
    }
    for note in &check.notes {
        out.warning(note);
    }
    out.passed(&format!("{} are what they must be", weight(&check.files)));
    if check.unneeded.files > 0 {
        let unneeded = weight(&check.unneeded);
        out.note(&format!(
            "No longer needed: {unneeded} (`ferro mirror update {named} --prune`)"
        ));
    }
    if !check.good {
        out.note(&format!(
            "`ferro mirror update {named}` brings back what is not good."
        ));
    }
    Ok(code)
}
