//! `ferro formula check` and `ferro formula bump`, and the test commands of packages
//! (`ferro verify --run`): what is said of them.

use std::path::PathBuf;
use std::process::ExitCode;

use ferro_core::{
    Bump, BumpOptions, CheckOptions, Error, Ferro, FormulaCheck, PackageTests, Trying, VerifyReport,
};

use crate::output::Output;

/// Says, before anything runs, how the programs of others will be kept apart.
fn announce(ferro: &Ferro, how: Trying, out: &Output) -> Result<(), Error> {
    match ferro.trying(how)? {
        Some(isolation) => out.hint(&format!(
            "Test commands run isolated with {isolation}: no network, nothing of yours, writes only in a temporary home."
        )),
        None => out.warning(
            "test commands run with your rights: nothing keeps these programs from your files nor from the network",
        ),
    }
    Ok(())
}

pub fn trying(without_isolation: bool) -> Trying {
    Trying {
        without_isolation,
        ..Trying::default()
    }
}

pub fn check(
    ferro: &mut Ferro,
    files: &[PathBuf],
    options: &CheckOptions,
    out: &mut Output,
) -> Result<ExitCode, Error> {
    if options.run {
        announce(ferro, options.trying, out)?;
    }
    let checks = ferro.check_formulas(files, options, out)?;
    if out.json {
        out.json(&checks);
    } else {
        // Files are few, and everything is said of them; of a directory, what matters.
        let brief = files.iter().any(|file| file.is_dir());
        for check in checks.iter().filter(|check| check.valid) {
            passed(check, brief, options, out);
        }
        for check in checks.iter().filter(|check| !check.valid) {
            refused(check, out);
        }
        if brief {
            summary(&checks, options, out);
        }
    }
    Ok(match checks.iter().all(|check| check.valid) {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    })
}

fn title(check: &FormulaCheck) -> String {
    let text = |value: &Option<String>| value.clone().unwrap_or_default();
    format!("{} {}", text(&check.name), text(&check.version))
}

fn passed(check: &FormulaCheck, brief: bool, options: &CheckOptions, out: &Output) {
    for note in &check.notes {
        out.warning(note);
    }
    if check.registry {
        return;
    }
    if !brief {
        let what = match check.withdrawal {
            true => format!("the withdrawal of {} is valid", title(check)),
            false => format!("{} is valid", title(check)),
        };
        out.done(&check.file, &what);
        for given in &check.platforms {
            let how = match given.how {
                "binary" => "precompiled binary",
                "build" => "built from source",
                _ => "nothing to install: no binary, no [build]",
            };
            out.line(&format!("    {:<15} {how}", given.platform));
        }
        if check.repository.is_none() && !check.withdrawal {
            out.line(
                "    note: no package.repository: where its artifacts come from cannot be checked",
            );
        }
        // Several platforms may have the same artifact.
        let mut said = std::collections::BTreeSet::new();
        for artifact in &check.provenance {
            let (url, origin) = (&artifact.url, &artifact.origin);
            if !origin.is_declared() && said.insert(url) {
                out.line(&format!("    note: {url} comes from {origin}"));
            }
        }
        if check.unchanged {
            out.line("    the other registry has the same: neither downloaded nor run");
        } else if options.deep && !check.artifacts.is_empty() {
            let count = check.artifacts.len();
            let attested = check.artifacts.iter().filter(|a| a.attested.is_some());
            let attested = match attested.count() {
                0 => String::new(),
                some => format!(", {some} with a verified build attestation"),
            };
            out.line(&format!(
                "    {} downloaded: what the formula says, for every platform{attested}",
                plural(count, "artifact")
            ));
        }
    }
    if brief && check.tests.is_some() {
        out.passed(&title(check));
    }
    if let Some(tests) = &check.tests {
        tested(tests, out);
    }
}

fn refused(check: &FormulaCheck, out: &Output) {
    for note in &check.notes {
        out.warning(note);
    }
    if check.name.is_none() {
        // What cannot be read says which file it is.
        for problem in &check.problems {
            out.failed(problem);
        }
        return;
    }
    out.failed(&format!("{}   {}", check.file, title(check)));
    for problem in &check.problems {
        out.line(&format!("    {problem}"));
    }
    if let Some(why) = check
        .tests
        .as_ref()
        .and_then(|tests| tests.not_run.as_ref())
    {
        out.line(&format!("    not run: {why}"));
    }
    noted(check.tests.as_ref(), out);
}

fn noted(tests: Option<&PackageTests>, out: &Output) {
    for note in tests.iter().flat_map(|tests| &tests.notes) {
        out.line(&format!("    note: {note}"));
    }
}

/// The commands that ran, each with what it said first.
fn tested(tests: &PackageTests, out: &Output) {
    for test in &tests.tests {
        out.line(&match &test.problem {
            Some(problem) => format!("    `{}`: {problem}", test.command),
            None => format!("    `{}`: {}", test.command, test.said),
        });
    }
    if let Some(why) = &tests.not_run {
        out.line(&format!("    not run: {why}"));
    }
    noted(Some(tests), out);
}

fn plural(count: usize, what: &str) -> String {
    match count {
        1 => format!("1 {what}"),
        count => format!("{count} {what}s"),
    }
}

/// The last lines: whether what was checked can be published.
fn summary(checks: &[FormulaCheck], options: &CheckOptions, out: &Output) {
    let files = checks.iter().filter(|check| !check.registry);
    let (withdrawals, formulas): (Vec<_>, Vec<_>) = files.partition(|check| check.withdrawal);
    let (withdrawals, formulas) = (withdrawals.len(), formulas.len());
    let mut what = plural(formulas, "formula");
    if withdrawals > 0 {
        what.push_str(&format!(" and {}", plural(withdrawals, "withdrawal")));
    }
    let unchanged = checks.iter().filter(|check| check.unchanged).count();
    if unchanged > 0 {
        what.push_str(&format!(
            " ({unchanged} the same in the other registry, neither downloaded nor run)"
        ));
    }
    let not_run = checks.iter().filter_map(|check| check.tests.as_ref());
    let not_run = not_run.filter(|tests| tests.not_run.is_some()).count();
    if not_run > 0 {
        what.push_str(&format!(", {not_run} not run"));
    }
    let bad = checks.iter().filter(|check| !check.valid).count();
    if bad > 0 {
        let problems = checks.iter().map(|check| check.problems.len()).sum();
        let problems = plural(problems, "problem");
        let files = plural(bad, "file");
        out.line(&out.paint_bold(&format!(
            "{what}: {problems} in {files}, to correct before this is published."
        )));
        return;
    }
    // Good in itself, and refused by those who trust its signature.
    let sign = checks
        .iter()
        .any(|check| check.registry && !check.notes.is_empty());
    let when = match sign {
        true => " once it is signed again",
        false => "",
    };
    out.passed(&out.paint_bold(&format!("{what}: this can be published{when}.")));
    if !options.deep {
        out.hint("Only the text was read: --deep downloads what the formulas give, --run installs it aside and runs the test commands too.");
    } else if !options.run {
        out.hint("Nothing was run: --run installs each formula aside and runs its test commands.");
    }
}

pub fn bump(
    ferro: &mut Ferro,
    files: &[PathBuf],
    options: &BumpOptions,
    out: &mut Output,
) -> Result<ExitCode, Error> {
    let several = files.len() > 1 || files.iter().any(|file| file.is_dir());
    if options.version.is_some() && several {
        eprintln!("error: --version is for one formula at a time");
        return Ok(ExitCode::FAILURE);
    }
    if options.run {
        announce(ferro, options.trying, out)?;
    }
    let mut quiet = ferro_core::Silent;
    let bumps = ferro.formula_bumps(files, options, None, &mut quiet, |bump| {
        if !out.json {
            bumped(bump, options.version.is_some(), out);
        }
    })?;
    out.json_only(&bumps);
    Ok(match bumps.iter().any(|bump| bump.status == "error") {
        true => ExitCode::FAILURE,
        false => ExitCode::SUCCESS,
    })
}

fn bumped(bump: &Bump, asked: bool, out: &Output) {
    let to = bump.to.as_deref().unwrap_or("?");
    let from = &bump.from;
    let reason = bump.reason.as_deref().unwrap_or_default();
    let text = match bump.status {
        "updated" => {
            let mut text = format!(
                "{from} → {to} ({} artifact(s) downloaded, SHA-256 recomputed)",
                bump.artifacts
            );
            for more in bump.written.iter().chain(&bump.note) {
                text.push_str(&format!(", {more}"));
            }
            text
        }
        "available" => format!("{from} → {to} available"),
        "current" if asked => format!("{from} already"),
        "current" => format!("{from} is the latest release"),
        "error" => {
            let what = match bump.name.is_empty() {
                true => reason.to_owned(),
                false => format!("{} {from}: {reason}", bump.name),
            };
            return out.failed(&what);
        }
        "failed" => {
            return out.failed(&format!("{:<12} {from} left as it is: {reason}", bump.name));
        }
        _ => format!("{from} left as it is: {reason}"),
    };
    out.done(&bump.name, &text);
}

/// `ferro verify --run`, once the files are verified: whether every command passed, and
/// every program is made for this machine.
pub fn verify_run(
    ferro: &mut Ferro,
    names: &[String],
    report: &VerifyReport,
    how: Trying,
    out: &Output,
) -> Result<(Vec<PackageTests>, bool), Error> {
    announce(ferro, how, out)?;
    let packages = ferro.verify_tests(names, report, how)?;
    let passed = packages.iter().all(PackageTests::passed);
    if out.json {
        return Ok((packages, passed));
    }
    out.line("");
    for package in &packages {
        let title = format!("{} {}", package.name, package.version);
        match package.passed() {
            true => out.passed(title.trim_end()),
            false => out.failed(&title),
        }
        for foreign in &package.foreign {
            out.line(&format!("    {foreign}, not for {}", ferro.platform()));
        }
        tested(package, out);
    }
    let commands = packages.iter().map(|p| p.tests.len()).sum();
    let programs = packages.iter().map(|p| p.programs).sum();
    let bad = packages.iter().filter(|p| !p.passed()).count();
    let what = format!(
        "{} run, {} looked at",
        plural(commands, "test command"),
        plural(programs, "program")
    );
    out.line(&out.paint_bold(&match bad {
        0 => format!("{what}: all pass, and are made for {}.", ferro.platform()),
        bad => format!("{what}: {} to look at.", plural(bad, "package")),
    }));
    Ok((packages, passed))
}
