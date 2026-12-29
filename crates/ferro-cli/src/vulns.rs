//! `ferro audit --vulnerabilities`: what is known against the installed packages.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

use ferro_core::{
    Because, Checked, Error, Ferro, Finding, HomebrewLooked, NotChecked, Owner, Severity, Unknown,
    Vulnerabilities, VulnerabilityStatus,
};
use ferro_model::format_timestamp;
use serde_json::{Value, json};

use crate::output::Output;

/// What scripts see when vulnerabilities are known: neither success nor the 1 of a
/// command that could not do its work.
const FOUND: u8 = 3;

/// Which of the vulnerabilities are asked for; all of them by default.
#[derive(Clone, Copy, Default)]
pub struct Only {
    /// Rated so, or worse. One that nobody rated may be as severe as any.
    pub severity: Option<Severity>,
    /// Whether a published version corrects it, or is said to.
    pub corrected: Option<bool>,
}

impl Only {
    fn takes(self, finding: &Finding) -> bool {
        let rated = finding.severity.is_none() || finding.severity >= self.severity;
        let corrected = finding.fixed.is_some() || !finding.said_fixed.is_empty();
        rated && self.corrected.is_none_or(|asked| asked == corrected)
    }
}

/// The level of `--severity`, which was checked to be one.
pub fn severity(level: &str) -> Severity {
    match level.to_lowercase().as_str() {
        "low" => Severity::Low,
        "medium" => Severity::Medium,
        "high" => Severity::High,
        _ => Severity::Critical,
    }
}

/// What was not asked for.
#[derive(Clone, Copy, Default)]
struct LeftOut {
    vulnerabilities: usize,
    /// Those that have no other.
    packages: usize,
}

fn leave_out(report: &mut Vulnerabilities, only: Only) -> LeftOut {
    let mut left = LeftOut::default();
    for package in &mut report.packages {
        let all = package.vulnerabilities.len();
        package
            .vulnerabilities
            .retain(|finding| only.takes(finding));
        let kept = package.vulnerabilities.len();
        left.vulnerabilities += all - kept;
        left.packages += usize::from(all > 0 && kept == 0);
    }
    left
}

/// The packages of a Brewfile that are installed, and those that are not: what is known is
/// about the version there is.
pub fn listed(ferro: &Ferro, file: &Path) -> Result<[Vec<String>; 2], Error> {
    let file = ferro.brewfile(&ferro.brewfile_path(Some(file), false))?;
    let mut here = Vec::new();
    let mut absent = Vec::new();
    for entry in file.formulas {
        match ferro.brew_installed(&entry.name)? {
            Some(package) => here.push(package.keg.name),
            None => absent.push(entry.name),
        }
    }
    Ok([here, absent])
}

pub fn run(
    ferro: &Ferro,
    packages: &[String],
    absent: &[String],
    only: Only,
    as_homebrew: bool,
    out: &Output,
) -> Result<ExitCode, Error> {
    if !absent.is_empty() {
        out.warning(&format!(
            "not installed, and not looked at: {}",
            absent.join(", ")
        ));
    }
    // No name would be all of them.
    if packages.is_empty() && !absent.is_empty() {
        out.json_only(&match as_homebrew {
            true => json!({
                "findings": [], "checked": 0, "complete": false, "skipped_formulae": absent,
                "outdated_without_sbom": [], "unscanned_formulae": {},
            }),
            false => json!({ "checked": 0, "packages": [], "not_installed": absent }),
        });
        return Ok(ExitCode::SUCCESS);
    }
    let mut report = ferro.vulnerabilities(packages)?;
    let left = leave_out(&mut report, only);
    if as_homebrew && out.json {
        let (answer, found) = homebrew_json(&report, absent);
        out.json(&answer);
        return Ok(match found {
            true => ExitCode::FAILURE,
            false => ExitCode::SUCCESS,
        });
    }
    let count = |status| report.with(status).count();
    let vulnerable = count(VulnerabilityStatus::Vulnerable) - left.packages;
    let clear = count(VulnerabilityStatus::NothingKnown);
    let part = count(VulnerabilityStatus::CheckedInPart);
    let skipped = count(VulnerabilityStatus::NotChecked);
    let checked = vulnerable + left.packages + clear + part;
    if out.json {
        out.json(&json!({
            "service": report.service,
            "asked_at": report.asked_at,
            "homebrew": report.homebrew,
            "other_homebrews": report.other_homebrews,
            "checked": checked,
            "vulnerable": vulnerable,
            "left_out": {
                "vulnerabilities": left.vulnerabilities,
                "packages": left.packages,
            },
            "checked_in_part": part,
            "nothing_known": clear,
            "with_notices": report.packages.iter().filter(|p| !p.notices.is_empty()).count(),
            "with_entries_not_compared": report.packages.iter().filter(|p| is_partial(p)).count(),
            "not_checked": skipped,
            "not_installed": absent,
            "packages": report.packages,
        }));
    } else {
        let vulnerable_ones = report.with(VulnerabilityStatus::Vulnerable);
        for package in vulnerable_ones.filter(|p| !p.vulnerabilities.is_empty()) {
            show(package, out);
        }
        rest(&report, out);
        notices(&report, out);
        not_checked(report.with(VulnerabilityStatus::NotChecked), out);
        for line in summary(&report, vulnerable, checked, skipped, left) {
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

/// The answer of `brew vulns --json`, and whether there are some.
fn homebrew_json(report: &Vulnerabilities, absent: &[String]) -> (Value, bool) {
    let theirs = || report.packages.iter().filter(|p| p.source != Owner::Ferro);
    let one = |finding: &Finding| {
        let severity = finding.severity.map(|severity| severity.as_str());
        let fixed: Vec<&String> = match &finding.fixed {
            Some(fixed) => vec![fixed],
            None => finding.said_fixed.iter().collect(),
        };
        json!({
            "id": finding.id,
            "severity": severity.unwrap_or("unknown").to_uppercase(),
            "summary": finding.summary,
            "aliases": finding.aliases,
            "fixed_versions": fixed,
        })
    };
    // Only their names are known.
    let patched = |id: &String| {
        json!({
            "id": id, "severity": "UNKNOWN", "summary": null, "aliases": [], "fixed_versions": [],
        })
    };
    let affected = theirs().filter(|p| !p.vulnerabilities.is_empty() || !p.patched.is_empty());
    let findings: Vec<Value> = affected
        .map(|p| {
            // The revision is of Homebrew: the project knows nothing of it.
            let tag = p.version.split('_').next().unwrap_or_default();
            // `github.com/curl/curl`; the others are names in a registry: `crates.io ripgrep`.
            let repository = p.projects.iter().find(|project| !project.contains(' '));
            json!({
                "formula": p.name,
                "version": p.version,
                "tag": tag,
                "repo_url": repository.map(|place| format!("https://{place}")),
                "vulnerabilities": p.vulnerabilities.iter().map(one).collect::<Vec<_>>(),
                "patched": p.patched.iter().map(patched).collect::<Vec<_>>(),
            })
        })
        .collect();
    let is_skipped = |p: &&Checked| p.status == VulnerabilityStatus::NotChecked;
    let not_checked = theirs().filter(is_skipped).count();
    let skipped: Vec<&String> = theirs()
        .filter(is_skipped)
        .map(|p| &p.name)
        .chain(absent)
        .collect();
    let unread = report.other_homebrews.iter().any(|other| !other.read);
    let answer = json!({
        "findings": findings,
        "checked": theirs().count() - not_checked,
        "complete": report.homebrew == HomebrewLooked::LookedAt
            && skipped.is_empty()
            && !unread
            && !theirs().any(is_partial),
        "skipped_formulae": skipped,
        "outdated_without_sbom": [],
        "unscanned_formulae": {},
    });
    (answer, theirs().any(|p| !p.vulnerabilities.is_empty()))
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
    match &package.held {
        Some(held) if package.beside => out.line(&format!("    {held}")),
        Some(held) => out.line(&format!("    it stays at this version: {held}")),
        None => {}
    }
    if !package.patched.is_empty() {
        out.line(&format!(
            "    corrected by a patch of its formula: {}",
            package.patched.join(", ")
        ));
    }
    if let Some(unknown) = unknown(package) {
        out.line(&format!("    not known: {unknown}"));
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
    let mut line = match (&finding.fixed, &finding.last_affected) {
        (Some(fixed), _) => format!("corrected in {fixed}"),
        (None, _) if !finding.said_fixed.is_empty() => {
            // The next ones are enough: `--json` has them all.
            let mut said = finding.said_fixed.clone();
            if said.len() > 3 {
                said.truncate(3);
                said.push("…".to_owned());
            }
            format!(
                "said to be corrected in {}, which nothing proves",
                said.join(", ")
            )
        }
        (None, Some(last)) => format!("in the versions up to {last} at least"),
        (None, None) => "no version is known to correct it".to_owned(),
    };
    if package.beside {
        return line;
    }
    let what = match package.held {
        Some(_) => "version",
        None => "the upgrade to",
    };
    line.push_str(&match (&package.available, finding.corrected_by_upgrade) {
        (None, _) => "; there is no newer version here".to_owned(),
        (Some(version), Some(true)) => format!("; {what} {version} does not have it"),
        (Some(version), Some(false)) => format!("; {what} {version} still has it"),
        (Some(version), None) => format!("; whether {what} {version} has it is not known"),
    });
    line
}

/// Whether some of what is known of a package that was checked could not be compared.
fn is_partial(package: &Checked) -> bool {
    package.status != VulnerabilityStatus::NotChecked && package.is_partial()
}

/// What is not known of a package that was checked, on one line.
fn unknown(package: &Checked) -> Option<String> {
    let mut parts = Vec::new();
    if package.not_compared > 0 {
        let (left, known) = (package.not_compared, package.known);
        parts.push(match main_reason(package) {
            // Told below, with which ones.
            Some((Unknown::Disagreement, _)) | None => format!("{left} of {known}"),
            Some((why, count)) if count == left => format!("{left} of {known}, {}", why.as_str()),
            Some((why, _)) => format!("{left} of {known}, mostly {}", why.as_str()),
        });
        parts.extend(disputed(package, "them").map(|which| {
            let disagree = Unknown::Disagreement.as_str();
            format!("{disagree} on {which}")
        }));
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
    if !package.to_confirm.is_empty() {
        let ids: Vec<&str> = package.to_confirm.iter().map(|f| f.id.as_str()).collect();
        parts.push(format!(
            "reported by robots and confirmed by nobody: {}",
            ids.join(", ")
        ));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// How many are named: a person can settle these, by reading a page of the project.
const MOST_NAMED: usize = 3;

/// Those the sources disagree on, by name when they are few, or else how many of `all`.
fn disputed(package: &Checked, all: &str) -> Option<String> {
    let undecided = package.undecided.iter();
    let ids: Vec<&str> = undecided
        .filter(|reason| reason.because == Because::Not(Unknown::Disagreement))
        .map(|reason| reason.id.as_str())
        .collect();
    match ids.len() {
        0 => None,
        1..=MOST_NAMED => Some(ids.join(", ")),
        count => Some(format!("{count} of {all}")),
    }
}

/// The other packages of which something is not known, one line each: "nothing known"
/// would not be true of them.
fn rest(report: &ferro_core::Vulnerabilities, out: &Output) {
    let checked = report.packages.iter().filter(|p| {
        !matches!(
            p.status,
            VulnerabilityStatus::Vulnerable | VulnerabilityStatus::NotChecked
        )
    });
    let lines = checked.filter_map(|p| Some(format!("    {}: {}", title(p), unknown(p)?)));
    for (at, line) in lines.enumerate() {
        if at == 0 {
            out.line(&out.paint_bold(
                "Checked in part: how many of the vulnerabilities of their project, at any \
                 version, they may have or not (`--json` tells which, and why)",
            ));
        }
        out.line(&line);
    }
}

/// What is said of the packages that is no vulnerability.
fn notices(report: &ferro_core::Vulnerabilities, out: &Output) {
    let packages = report.packages.iter().filter(|p| !p.notices.is_empty());
    for (at, package) in packages.enumerate() {
        if at == 0 {
            out.line(&out.paint_bold("Notices, which are not vulnerabilities"));
        }
        let notices = package.notices.iter();
        let notices: Vec<String> = notices.map(|n| format!("{} ({})", n.kind, n.id)).collect();
        out.line(&format!("    {}: {}", title(package), notices.join(", ")));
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
    let mut not_asked: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut in_dispute = Vec::new();
    for package in packages {
        let all = format!("the {} known", package.known);
        let which = disputed(package, &all);
        in_dispute.extend(which.map(|which| format!("{} on {which}", title(package))));
        for registry in &package.not_asked {
            let names = not_asked.entry(registry.clone()).or_default();
            names.push(package.name.clone());
        }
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
    for line in in_dispute {
        let disagree = Unknown::Disagreement.as_str();
        out.line(&format!("    among them, {disagree}: {line}"));
    }
    for (registry, mut names) in not_asked {
        names.dedup();
        out.line(&format!(
            "    among them, those whose name in {registry} is not known, so nothing was asked \
             there: {}",
            names.join(", ")
        ));
    }
}

fn summary(
    report: &ferro_core::Vulnerabilities,
    vulnerable: usize,
    checked: usize,
    skipped: usize,
    left_out: LeftOut,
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
    let count = |n: usize| match n {
        1 => "1 vulnerability".to_owned(),
        n => format!("{n} vulnerabilities"),
    };
    let mut line = match (checked, vulnerable) {
        (0, _) => "No package could be checked.".to_owned(),
        (_, 0) if left_out.packages > 0 => {
            format!("{checked} package(s) checked: none known of those asked for.")
        }
        (_, 0) if partial > 0 => {
            format!("{checked} package(s) checked: none found in what could be compared.")
        }
        (_, 0) if off.is_some() || unseen || skipped > 0 => {
            format!("{checked} package(s) checked: no vulnerability known in these.")
        }
        (_, 0) => format!("{checked} package(s) checked: no vulnerability known."),
        _ => format!(
            "{checked} package(s) checked: {} known, in {vulnerable} of them.",
            count(known)
        ),
    };
    if left_out.vulnerabilities > 0 {
        let known = count(left_out.vulnerabilities);
        line.push_str(&format!(" {known} left out, as asked."));
    }
    if partial > 0 {
        line.push_str(&format!(
            " {partial} checked in part: {} they may have or not.",
            count(left)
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

/// The commands that correct what can be.
fn advise(report: &ferro_core::Vulnerabilities, out: &Output) {
    let packages = report.with(VulnerabilityStatus::Vulnerable);
    let packages: Vec<&Checked> = packages.filter(|p| !p.beside && p.held.is_none()).collect();
    let some = |package: &Checked, is_one: fn(&Finding) -> bool| {
        package.vulnerabilities.iter().any(is_one)
    };
    let (sure, others): (Vec<&Checked>, Vec<&Checked>) = packages
        .into_iter()
        .partition(|p| some(p, |f| f.corrected_by_upgrade == Some(true)));
    let said = others
        .into_iter()
        .filter(|p| some(p, |f| f.upgrade_is_said_to));
    for (what, packages) in [
        ("To correct some", sure),
        ("Said to correct some, which nothing proves", said.collect()),
    ] {
        let mut names: Vec<&str> = packages.iter().map(|p| p.called.as_str()).collect();
        names.dedup();
        if !names.is_empty() {
            out.hint(&format!("{what}: `ferro upgrade {}`", names.join(" ")));
        }
    }
}
