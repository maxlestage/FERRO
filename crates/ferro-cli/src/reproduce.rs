//! `ferro reproduce`: the builds shown and accepted as for an installation, then the
//! report, for people or as JSON.

use std::process::ExitCode;

use ferro_core::{Change, Difference, Error, Ferro, Record, Reproduction, Subject, Target};

use crate::output::Output;

pub fn run(
    ferro: &mut Ferro,
    packages: &[String],
    accepted: bool,
    out: &mut Output,
) -> Result<ExitCode, Error> {
    out.banner();
    let subjects = packages
        .iter()
        .map(|text| subject(ferro, text))
        .collect::<Result<Vec<_>, _>>()?;
    let mut builds = Vec::new();
    for subject in &subjects {
        let package = &subject.formula.package;
        out.note(&format!(
            "  {} {} ({}), built twice from source and compared; nothing is installed",
            package.name, package.version, subject.registry
        ));
        builds.push((
            package.name.clone(),
            package.version.clone(),
            ferro.build_steps(&subject.formula)?,
        ));
    }
    let isolation = ferro.build_isolation()?.map(|i| i.to_string());
    out.build_notice(&builds, isolation.as_deref());
    crate::accept(accepted, out)?;
    let mut reports = Vec::new();
    for subject in &subjects {
        let report = ferro.reproduce(subject, out)?;
        show(&report, out);
        reports.push(report);
    }
    out.json_only(&reports);
    Ok(if reports.iter().all(Reproduction::proved) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn subject(ferro: &Ferro, text: &str) -> Result<Subject, Error> {
    let target = Target::parse(text)?;
    ferro.subject(&target).or_else(|error| {
        match &target {
            Target::Package(_) => match ferro.brew_owns(text)? {
                Some(name) => Err(Error::CannotReproduce {
                    name,
                    reason: "it is a package of Homebrew, compiled by Homebrew: FERRO builds the formulas of its own registries".to_owned(),
                }),
                None => Err(error),
            },
            Target::File(_) => Err(error),
        }
    })
}

fn show(report: &Reproduction, out: &Output) {
    let name = &report.name;
    out.line("");
    if report.reproducible {
        out.passed(&format!(
            "{name} {} is reproducible: two builds gave the same {}",
            report.version,
            match report.files {
                1 => "file".to_owned(),
                files => format!("{files} files"),
            }
        ));
    } else {
        let count = report.differences.len();
        out.failed(&format!(
            "{name} {} is not reproducible: {} in {} between two builds of the same source",
            report.version,
            plural(count, "difference"),
            plural(report.files, "file")
        ));
    }
    differences(&report.differences, ["first build", "second build"], out);
    out.line(&format!("  source: {}", report.source_url));
    out.line(&format!("          SHA-256 {}, verified", report.sha256));
    out.line("  not the same for the two builds:");
    for condition in &report.conditions {
        out.line(&format!(
            "    {}: {} / {}",
            condition.what, condition.first, condition.second
        ));
    }
    let installed = report.installed.as_ref();
    // The toolchain is shown where it may matter: something differs.
    let differs = !report.reproducible || installed.is_some_and(|i| i.verdict != "same");
    if differs {
        toolchain(&report.made_with, out);
    }
    for note in &report.notes {
        out.line(&format!("  note: {note}"));
    }
    let Some(installed) = installed else {
        return;
    };
    let what = format!("the installed {name} {}", report.version);
    match installed.verdict {
        "same" => {
            out.passed(&format!("{what} is what this source gives, file by file"));
            return;
        }
        "modified" => out.failed(&format!(
            "{what} was changed since it was installed: {}",
            installed.modified.join(", ")
        )),
        "unstable" => out.failed(&format!(
            "{what} cannot be proved: it differs from a new build only where two new builds differ too"
        )),
        "toolchain" => out.failed(&format!(
            "{what} is not what this source gives here now: it was not built with the same tools"
        )),
        _ => out.failed(&format!("{what} is not what this source gives")),
    }
    differences(
        &installed.differences,
        ["installed package", "new build"],
        out,
    );
    match &installed.made_with {
        Some(_) if installed.changes.is_empty() => {
            out.line("  built with the same tools as the new build");
        }
        Some(_) => changes(&installed.changes, out),
        None => out.line(&format!(
            "  it was built by an older FERRO, which did not write down with what: `ferro install --force --build-from-source {name}` does"
        )),
    }
}

fn differences(all: &[Difference], [first, second]: [&str; 2], out: &Output) {
    let sides = |one: &str, other: &str| {
        out.line(&format!("      {first}: {one}"));
        out.line(&format!("      {second}: {other}"));
    };
    for difference in all {
        let path = difference.path();
        match difference {
            Difference::OnlyFirst { .. } => {
                out.line(&format!("    {path}: only in the {first}"));
            }
            Difference::OnlySecond { .. } => {
                out.line(&format!("    {path}: only in the {second}"));
            }
            Difference::Type {
                first: one,
                second: other,
                ..
            } => {
                out.line(&format!("    {path}: not the same kind"));
                sides(one, other);
            }
            Difference::Mode {
                first: one,
                second: other,
                ..
            } => {
                out.line(&format!("    {path}: other permissions"));
                sides(one, other);
            }
            Difference::Link {
                first: one,
                second: other,
                ..
            } => {
                out.line(&format!("    {path}: leads elsewhere"));
                sides(one, other);
            }
            Difference::Content { explanation, .. } => {
                let causes: Vec<&str> = explanation.causes.iter().map(|c| c.describe()).collect();
                let causes = causes.join(" and ");
                if explanation.complete {
                    out.line(&format!(
                        "    {path}: other content, because of {causes}: nothing else differs"
                    ));
                    continue;
                }
                out.line(&match causes.is_empty() {
                    true => format!("    {path}: other content, for a reason FERRO cannot tell"),
                    false => format!(
                        "    {path}: other content, because of {causes}, and of something else FERRO cannot tell"
                    ),
                });
                if let Some(place) = &explanation.place {
                    out.line(&format!("      first at {}", place.at));
                    sides(&place.first, &place.second);
                }
            }
        }
    }
}

/// What a build was made with.
fn toolchain(record: &Record, out: &Output) {
    out.line("  built with:");
    out.line(&format!("    system: {}", record.system));
    for tool in &record.tools {
        out.line(&format!("    {}: {}", tool.name, tool.version));
    }
    for (name, value) in &record.variables {
        out.line(&format!("    {name}={value}"));
    }
    let isolation = record.isolation.as_deref().unwrap_or("none");
    out.line(&format!("    isolation: {isolation}"));
}

fn changes(changes: &[Change], out: &Output) {
    out.line("  not built with the same:");
    for change in changes {
        out.line(&format!(
            "    {}: {} → {}",
            change.what, change.first, change.second
        ));
    }
}

fn plural(count: usize, noun: &str) -> String {
    match count {
        1 => format!("one {noun}"),
        _ => format!("{count} {noun}s"),
    }
}
