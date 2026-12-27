//! `ferro formula check` and `ferro formula bump`, `--health` included, and the test commands of packages
//! (`ferro verify --run`): what is said of them.

use std::path::PathBuf;
use std::process::ExitCode;

use ferro_core::{
    Bump, BumpOptions, CheckOptions, Error, Ferro, FormulaCheck, PackageTests, ProjectLook,
    ProjectsLook, Trying, VerifyReport,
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
        if !brief && check.about_projects() {
            out.done(&check.file, "what the projects say can be read");
        }
        if !brief && check.is_a_policy() {
            out.done(&check.file, "this policy can be followed");
        }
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
        for text in &check.adds {
            out.line(&format!("    adds {text}, written by its formula"));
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
    if brief && !check.adds.is_empty() {
        let texts = ferro_model::listed(&check.adds);
        out.line(&format!(
            "{}: adds {texts}, written by its formula",
            title(check)
        ));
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
    // It is told of alone, or when nobody could follow it.
    if checks.iter().any(FormulaCheck::is_a_policy) {
        what = match formulas + withdrawals {
            0 => "the policy".to_owned(),
            _ => format!("{what} and the policy"),
        };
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
    let when = match checks.iter().any(FormulaCheck::to_sign) {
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

/// `ferro formula bump --health`: nothing here is an error, the file aside.
pub fn health(ferro: &Ferro, files: &[PathBuf], out: &Output) -> Result<ExitCode, Error> {
    let [registry] = files else {
        eprintln!("error: --health is for one registry at a time");
        return Ok(ExitCode::FAILURE);
    };
    let token = std::env::var("GITHUB_TOKEN").unwrap_or_default();
    let token = Some(token.trim()).filter(|token| !token.is_empty());
    out.hint("Asking the project of each package, which takes about a minute for a hundred...");
    let look = ferro.look_at_projects(registry, &ferro_core::today(), token, None)?;
    if out.json {
        out.json(&look);
        return Ok(ExitCode::SUCCESS);
    }
    for line in said_by_projects(&look) {
        match line {
            Line::Good(text) => out.passed(&text),
            Line::Attention(text) => out.attention(&text),
            Line::Unknown(text) => out.unknown(&text),
        }
    }
    for warning in &look.warnings {
        out.failed(warning);
    }
    out.line(&what_was_written(&look));
    Ok(ExitCode::SUCCESS)
}

/// A line about the project of a package.
#[derive(Debug, PartialEq)]
enum Line {
    Good(String),
    /// Something for whoever looks after the registry. The CI makes a warning of it
    /// (`catalog.yml`).
    Attention(String),
    Unknown(String),
}

fn said_by_projects(look: &ProjectsLook) -> Vec<Line> {
    let mut lines: Vec<Line> = look
        .packages
        .iter()
        .flat_map(|package| said_by(package, look.not_written))
        .collect();
    if look.not_written > 0 {
        lines.push(Line::Attention(format!(
            "{} repositories are not found together for the first time: the service is the likelier cause, and none is written down",
            look.not_written
        )));
    }
    lines
}

fn said_by(package: &ProjectLook, not_written: usize) -> Vec<Line> {
    let line = |text: String| format!("{:<12} {text}", package.name);
    let mut lines = Vec::new();
    let release = package.latest.as_ref().zip(package.released.as_ref());
    match release.filter(|_| package.answered) {
        Some((version, on)) => {
            let of = match package.by {
                Some("file") => " (the day of its file)",
                _ => "",
            };
            lines.push(Line::Good(line(format!("{version} on {on}{of}"))));
        }
        None if package.answered && package.not_found.is_none() => {
            lines.push(Line::Good(line("it has no release".to_owned())));
        }
        None => {}
    }
    // Seen by a few answers, or for long enough to be sure.
    let seen = |days: &[String], since: &Option<String>| match (since, days.len()) {
        (Some(since), _) => format!("since {since}"),
        (None, count) => format!(
            "seen on {}: sure from the 3rd, 14 days after the first",
            plural(count, "day")
        ),
    };
    if !package.archived.is_empty() {
        let seen = seen(&package.archived, &package.archived_since);
        let text = format!("its repository is archived ({seen})");
        lines.push(Line::Attention(line(text)));
    }
    if let Some(status) = package.not_found {
        let seen = match not_written {
            0 => format!(", {}", seen(&package.missing, &package.missing_since)),
            _ => String::new(),
        };
        let text = format!("its repository is not found ({status}{seen})");
        lines.push(Line::Attention(line(text)));
    }
    if let Some(moved) = &package.moved {
        let to = moved.trim_start_matches("https://");
        let text = format!("its repository answers as {to}: correct `repository` in its formula");
        lines.push(Line::Attention(line(text)));
    }
    if let Some(since) = &package.ended {
        let text = format!(
            "its vendor follows this line no longer (since {since}): withdraw its formula, or remove it"
        );
        lines.push(Line::Attention(line(text)));
    }
    if let Some(why) = &package.unknown {
        lines.push(Line::Unknown(line(why.clone())));
    }
    lines
}

fn what_was_written(look: &ProjectsLook) -> String {
    let file = "formulas/PROJECTS.health";
    let answered = format!(
        "{} answered of {}",
        plural(look.answered, "project"),
        look.packages.len()
    );
    match (look.written, look.signed) {
        (true, true) => {
            let by = match &look.delegation {
                Some(name) => format!(" --delegation {name}"),
                None => String::new(),
            };
            format!("{answered}. {file} written: sign the registry again (`ferro tap sign{by}`)")
        }
        (true, false) => format!("{answered}. {file} written"),
        (false, _) if look.answered == 0 => format!("{answered}: nothing is written"),
        (false, _) => format!("{answered}, nothing new: {file} stays as it is"),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str) -> ProjectLook {
        ProjectLook {
            name: name.to_owned(),
            answered: true,
            ..ProjectLook::default()
        }
    }

    fn days(count: usize) -> Vec<String> {
        vec!["2026-12-07".to_owned(); count]
    }

    #[test]
    fn what_each_project_said_is_a_line() {
        let released = |by| ProjectLook {
            latest: Some("1.4.4".to_owned()),
            released: Some("2022-04-26".to_owned()),
            by: Some(by),
            ..package("mkcert")
        };
        let good = |text: &str| vec![Line::Good(text.to_owned())];
        let attention = |text: &str| vec![Line::Attention(text.to_owned())];
        for (look, expected) in [
            (
                released("release"),
                good("mkcert       1.4.4 on 2022-04-26"),
            ),
            (
                released("file"),
                good("mkcert       1.4.4 on 2022-04-26 (the day of its file)"),
            ),
            (package("tree"), good("tree         it has no release")),
            (
                ProjectLook {
                    answered: false,
                    ended: Some("2026-10-01".to_owned()),
                    ..package("python3.10")
                },
                attention(
                    "python3.10   its vendor follows this line no longer (since 2026-10-01): withdraw its formula, or remove it",
                ),
            ),
            (
                ProjectLook {
                    not_found: Some(404),
                    missing: days(2),
                    ..package("gone")
                },
                attention(
                    "gone         its repository is not found (404, seen on 2 days: sure from the 3rd, 14 days after the first)",
                ),
            ),
            (
                ProjectLook {
                    not_found: Some(410),
                    missing: days(3),
                    missing_since: Some("2026-12-07".to_owned()),
                    ..package("gone")
                },
                attention("gone         its repository is not found (410, since 2026-12-07)"),
            ),
            (
                ProjectLook {
                    answered: false,
                    unknown: Some("not known this time: x answered 429".to_owned()),
                    ..released("release")
                },
                vec![Line::Unknown(
                    "mkcert       not known this time: x answered 429".to_owned(),
                )],
            ),
        ] {
            assert_eq!(said_by(&look, 0), expected);
        }
        let several = ProjectLook {
            archived: days(1),
            moved: Some("https://github.com/x/vale".to_owned()),
            ..package("vale")
        };
        let several = said_by(&several, 0);
        assert_eq!(
            several[1..],
            [
                Line::Attention(
                    "vale         its repository is archived (seen on 1 day: sure from the 3rd, 14 days after the first)".to_owned()
                ),
                Line::Attention(
                    "vale         its repository answers as github.com/x/vale: correct `repository` in its formula".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn the_end_says_what_was_written_and_what_was_not() {
        let mut look = ProjectsLook {
            checked: "2026-12-28".to_owned(),
            written: true,
            signed: true,
            delegation: None,
            answered: 1,
            packages: vec![package("a"), package("b")],
            not_written: 0,
            warnings: Vec::new(),
        };
        let start = "1 project answered of 2";
        let end = |look: &ProjectsLook, end: &str| {
            assert_eq!(what_was_written(look), format!("{start}{end}"));
        };
        end(
            &look,
            ". formulas/PROJECTS.health written: sign the registry again (`ferro tap sign`)",
        );
        look.delegation = Some("team".to_owned());
        end(
            &look,
            ". formulas/PROJECTS.health written: sign the registry again (`ferro tap sign --delegation team`)",
        );
        look.signed = false;
        end(&look, ". formulas/PROJECTS.health written");
        look.written = false;
        end(
            &look,
            ", nothing new: formulas/PROJECTS.health stays as it is",
        );
        look.not_written = 4;
        look.packages[0].not_found = Some(404);
        let lines = said_by_projects(&look);
        assert_eq!(
            lines[0],
            Line::Attention("a            its repository is not found (404)".to_owned())
        );
        assert!(matches!(
            lines.last(),
            Some(Line::Attention(text)) if text.starts_with("4 repositories are not found together")
        ));
    }
}
