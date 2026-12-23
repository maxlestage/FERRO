//! `ferro audit --vulnerabilities`: what is known against the installed packages.

use std::collections::BTreeMap;
use std::process::ExitCode;

use ferro_core::{
    Because, Checked, Error, Ferro, Finding, HomebrewLooked, NotChecked, Owner, Unknown,
    VulnerabilityStatus,
};
use ferro_model::format_timestamp;
use serde_json::json;

use crate::output::Output;

/// What scripts see when vulnerabilities are known: neither success nor the 1 of a
/// command that could not do its work.
const FOUND: u8 = 3;

pub fn run(ferro: &Ferro, packages: &[String], out: &Output) -> Result<ExitCode, Error> {
    let report = ferro.vulnerabilities(packages)?;
    let count = |status| report.with(status).count();
    let vulnerable = count(VulnerabilityStatus::Vulnerable);
    let clear = count(VulnerabilityStatus::NothingKnown);
    let part = count(VulnerabilityStatus::CheckedInPart);
    let skipped = count(VulnerabilityStatus::NotChecked);
    if out.json {
        out.json(&json!({
            "service": report.service,
            "asked_at": report.asked_at,
            "homebrew": report.homebrew,
            "other_homebrews": report.other_homebrews,
            "checked": vulnerable + clear + part,
            "vulnerable": vulnerable,
            "checked_in_part": part,
            "nothing_known": clear,
            "with_entries_not_compared": report.packages.iter().filter(|p| is_partial(p)).count(),
            "not_checked": skipped,
            "packages": report.packages,
        }));
    } else {
        for package in report.with(VulnerabilityStatus::Vulnerable) {
            show(package, out);
        }
        let doubtful = report.packages.iter().filter(|p| !p.to_confirm.is_empty());
        for (at, package) in doubtful.enumerate() {
            if at == 0 {
                out.line("Reported by robots (OSS-Fuzz) and confirmed by nobody:");
            }
            let ids: Vec<&str> = package.to_confirm.iter().map(|f| f.id.as_str()).collect();
            out.line(&format!("    {}: {}", title(package), ids.join(", ")));
        }
        in_part(&report, out);
        not_checked(report.with(VulnerabilityStatus::NotChecked), out);
        for line in summary(&report, vulnerable, vulnerable + clear + part, skipped) {
            out.line(&line);
        }
        advise(&report, out);
    }
    Ok(if vulnerable > 0 {
        ExitCode::from(FOUND)
    } else {
        ExitCode::SUCCESS
    })
}

fn title(package: &Checked) -> String {
    let mut title = format!("{} {}", package.name, package.version);
    if package.source != Owner::Ferro {
        title.push_str(" (Homebrew)");
    }
    title
}

/// A package and its vulnerabilities.
fn show(package: &Checked, out: &Output) {
    let mut line = out.paint_bold(&title(package));
    if package.beside {
        line.push_str(", an old version kept beside the one in use");
    }
    if package.asked {
        line.push_str(", asked for");
    } else if package.because.len() > 1 {
        line.push_str(&format!(", there because {}", package.because.join(" → ")));
    } else if !package.needed_by.is_empty() {
        line.push_str(&format!(", needed by {}", package.needed_by.join(", ")));
    } else if !package.beside {
        line.push_str(", needed by nothing any more");
    }
    out.line(&line);
    for finding in &package.vulnerabilities {
        out.line(&format!(
            "    {:<19} {} {}",
            finding.id,
            out.severity(finding.severity),
            shortened(&finding.summary, 100)
        ));
        out.line(&format!("        {}", correction(finding, package)));
    }
    if let Some(held) = &package.held {
        out.line(&format!("    it stays at this version: {held}"));
    }
    if !package.patched.is_empty() {
        out.line(&format!(
            "    corrected by a patch of its formula: {}",
            package.patched.join(", ")
        ));
    }
}

fn shortened(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let start: String = text.chars().take(limit).collect();
    // Not in the middle of a word.
    let end = start.rfind(' ').unwrap_or(start.len());
    format!("{}…", &start[..end])
}

/// Which version corrects it, and whether it can be had here.
fn correction(finding: &Finding, package: &Checked) -> String {
    let what = match package.held {
        Some(_) => "version",
        None => "the upgrade to",
    };
    let upgrade = match (&package.available, finding.corrected_by_upgrade) {
        (None, _) => "there is no newer version here".to_owned(),
        (Some(version), Some(true)) => format!("{what} {version} does not have it"),
        (Some(version), Some(false)) => format!("{what} {version} still has it"),
        (Some(version), None) => format!("whether {what} {version} has it is not known"),
    };
    match (&finding.fixed, &finding.last_affected) {
        (Some(fixed), _) => format!("corrected in {fixed}; {upgrade}"),
        (None, Some(last)) => format!("in the versions up to {last} at least; {upgrade}"),
        (None, None) => format!("the version that corrects it is not given; {upgrade}"),
    }
}

/// Whether some of what is known of a package that was checked could not be compared.
fn is_partial(package: &Checked) -> bool {
    package.status != VulnerabilityStatus::NotChecked && package.is_partial()
}

/// The packages of which something could not be compared: "nothing known" would not be
/// true of them.
fn in_part(report: &ferro_core::Vulnerabilities, out: &Output) {
    let mut first = true;
    let mut shortened = false;
    for package in report.packages.iter().filter(|p| is_partial(p)) {
        if first {
            out.line(&out.paint_bold(
                "Checked in part: of the vulnerabilities known of their projects, at any version, \
                 those it cannot be told whether this version has",
            ));
            first = false;
        }
        let mut parts = Vec::new();
        if package.not_compared > 0 {
            let (left, known) = (package.not_compared, package.known);
            let mut part = format!("{left} of {known}");
            match main_reason(package) {
                Some((why, count)) if count == left => {
                    part.push_str(&format!(" ({})", why.as_str()));
                }
                Some((why, count)) => {
                    shortened = true;
                    part.push_str(&format!(" (for {count} of them, {})", why.as_str()));
                }
                None => {}
            }
            parts.push(part);
        }
        if package.unreadable > 0 {
            let unreadable = package.unreadable;
            parts.push(format!("{unreadable} entries that could not be read"));
        }
        if !package.not_asked.is_empty() {
            parts.push(format!(
                "its name in {} is not known, so nothing was asked there",
                package.not_asked.join(" and ")
            ));
        }
        out.line(&format!("    {}: {}", title(package), parts.join("; ")));
    }
    if shortened {
        out.line("    The most frequent reason is given; `--json` has the one of each.");
    }
}

/// Why nothing is said of some vulnerabilities: the most frequent reason. The one of each
/// is in `--json`.
fn main_reason(package: &Checked) -> Option<(Unknown, usize)> {
    let mut counts: BTreeMap<Unknown, usize> = BTreeMap::new();
    for reason in &package.undecided {
        if let Because::Not(why) = reason.because {
            *counts.entry(why).or_default() += 1;
        }
    }
    let first = |(why, count): &(Unknown, usize)| (*count, std::cmp::Reverse(*why));
    counts.into_iter().max_by_key(first)
}

fn not_checked<'a>(packages: impl Iterator<Item = &'a Checked>, out: &Output) {
    let mut reasons: BTreeMap<NotChecked, Vec<String>> = BTreeMap::new();
    for package in packages {
        if let Some(reason) = package.reason {
            reasons
                .entry(reason)
                .or_default()
                .push(package.name.clone());
        }
    }
    if reasons.is_empty() {
        return;
    }
    out.line(&out.paint_bold("Not checked: nothing can be said about these"));
    for (reason, mut names) in reasons {
        names.dedup();
        out.line(&format!("    {}: {}", reason.as_str(), names.join(", ")));
    }
}

fn summary(
    report: &ferro_core::Vulnerabilities,
    vulnerable: usize,
    checked: usize,
    skipped: usize,
) -> Vec<String> {
    let off = match report.homebrew {
        HomebrewLooked::LookedAt => None,
        HomebrewLooked::TurnedOff => Some(
            "The packages of Homebrew were not looked at: they are turned off, by \
             FERRO_HOMEBREW=0 or by the settings.",
        ),
        HomebrewLooked::Unsupported => {
            Some("The packages of Homebrew were not looked at: it publishes none for this system.")
        }
    };
    let mut lines = Vec::new();
    let others = report.other_homebrews.iter().map(|other| {
        let (path, why) = (other.path.display(), &other.why);
        match other.read {
            true => format!("The packages of {path} were read too; FERRO does not use it: {why}."),
            false => format!("The packages of {path} were NOT looked at: they cannot be read."),
        }
    });
    let unseen = report.other_homebrews.iter().any(|other| !other.read);
    if report.packages.is_empty() {
        lines.push(match off {
            None if !unseen => "No package is installed.".to_owned(),
            _ => "No package was found in what was looked at.".to_owned(),
        });
        lines.extend(off.map(str::to_owned));
        lines.extend(others);
        return lines;
    }
    let known: usize = report
        .packages
        .iter()
        .map(|p| p.vulnerabilities.len())
        .sum();
    let partial = report.packages.iter().filter(|p| is_partial(p));
    let (partial, left) = partial.fold((0, 0), |(packages, left), p| {
        (packages + 1, left + p.not_compared + p.unreadable)
    });
    let mut line = match (checked, vulnerable) {
        (0, _) => "No package could be checked.".to_owned(),
        (_, 0) if partial > 0 => {
            format!("{checked} package(s) checked: none found in what could be compared.")
        }
        (_, 0) if off.is_some() || unseen || skipped > 0 => {
            format!("{checked} package(s) checked: no vulnerability known in these.")
        }
        (_, 0) => format!("{checked} package(s) checked: no vulnerability known."),
        _ => format!(
            "{checked} package(s) checked: {known} vulnerabilities known, in {vulnerable} of them."
        ),
    };
    if partial > 0 {
        line.push_str(&format!(
            " {partial} checked in part: {left} vulnerabilities they may have or not."
        ));
    }
    if skipped > 0 && checked > 0 {
        line.push_str(&format!(" {skipped} not checked."));
    }
    lines.push(line);
    lines.extend(off.map(str::to_owned));
    lines.extend(others);
    if let Some(at) = report.asked_at {
        lines.push(format!(
            "From {}, asked on {}.",
            report.service,
            format_timestamp(at)
        ));
    }
    lines
}

/// The command that corrects what can be.
fn advise(report: &ferro_core::Vulnerabilities, out: &Output) {
    let mut names: Vec<&str> = report
        .with(VulnerabilityStatus::Vulnerable)
        .filter(|p| !p.beside && p.held.is_none())
        .filter(|p| {
            p.vulnerabilities
                .iter()
                .any(|f| f.corrected_by_upgrade == Some(true))
        })
        .map(|p| p.name.as_str())
        .collect();
    names.dedup();
    if !names.is_empty() {
        out.hint(&format!(
            "To correct some: `ferro upgrade {}`",
            names.join(" ")
        ));
    }
}
