//! `--vulnerable` and `--minimum-version`: only some of the packages that have a newer version.

use std::cmp::Ordering;

use ferro_core::homebrew::BrewError;
use ferro_core::homebrew::version::compare;
use ferro_core::{Checked, Error, Ferro, Owner, Severity, VulnerabilityStatus};

use crate::args::{BrewKind, BrewOnly};
use crate::cask;
use crate::output::Output;

/// The names of those that are asked for, among `named` or all of them; `None` when none of
/// these options is given.
pub fn chosen(
    ferro: &Ferro,
    only: &BrewOnly,
    named: &[String],
    kind: &BrewKind,
    out: &Output,
) -> Result<Option<Vec<String>>, Error> {
    let below = match &only.minimum_version {
        Some(minimum) => Some(below(ferro, minimum, named, kind, out)?),
        None => None,
    };
    if !only.vulnerable {
        return Ok(below);
    }
    if kind.cask {
        let why = "`--vulnerable` is for packages: nothing says what is known against applications";
        return Err(BrewError::Refused(why.into()).into());
    }
    let named = below.as_deref().unwrap_or(named);
    if named.is_empty() && below.is_some() {
        return Ok(below);
    }
    let severity = only.severity.as_deref().map(|severity| match severity {
        "low" => Severity::Low,
        "medium" => Severity::Medium,
        "high" => Severity::High,
        _ => Severity::Critical,
    });
    vulnerable(ferro, severity, named, out).map(Some)
}

/// The one that is named, when it is installed in a version below `minimum`.
fn below(
    ferro: &Ferro,
    minimum: &str,
    named: &[String],
    kind: &BrewKind,
    out: &Output,
) -> Result<Vec<String>, Error> {
    let [name] = named else {
        let why = "`--minimum-version` is about one package: name it, and no other";
        return Err(BrewError::Refused(why.into()).into());
    };
    let (packages, _) = cask::split_installed(ferro, named, kind)?;
    let (installed, newest) = if packages.is_empty() {
        let installed = ferro.cask_installed(name)?.and_then(|cask| cask.version);
        let newest = ferro.cask_info(name).ok().map(|info| info.cask.version);
        (installed, newest)
    } else {
        let installed = ferro.brew_installed(name)?;
        let newest = ferro.brew_info(name).ok().map(|info| info.formula.version);
        (installed.map(|here| here.keg.version.to_string()), newest)
    };
    let is_below = |version: &str| compare(version, minimum) == Ordering::Less;
    if !installed.is_some_and(|installed| is_below(&installed)) {
        return Ok(Vec::new());
    }
    if let Some(newest) = newest.filter(|newest| is_below(newest)) {
        out.warning(&format!(
            "the newest version of {name} is {newest}: {minimum} is not published"
        ));
    }
    Ok(vec![name.clone()])
}

fn vulnerable(
    ferro: &Ferro,
    severity: Option<Severity>,
    named: &[String],
    out: &Output,
) -> Result<Vec<String>, Error> {
    let mut outdated: Vec<String> = ferro.brew_outdated()?.into_iter().map(|o| o.name).collect();
    if !named.is_empty() {
        let named = named.iter().map(|name| ferro.brew_name(name));
        let named = named.collect::<Result<Vec<_>, _>>()?;
        outdated.retain(|name| named.contains(name));
    }
    if outdated.is_empty() {
        return Ok(outdated);
    }
    // It brings what they need too, and FERRO's own that have the same name.
    let report = ferro.vulnerabilities(&outdated)?;
    let is_one = |package: &&Checked| {
        package.source == Owner::Homebrew
            && !package.beside
            && package.other_homebrew.is_none()
            && outdated.contains(&package.name)
    };
    // One that nobody rated may be as severe as any.
    let counts = |rated: Option<Severity>| rated.is_none() || rated >= severity;
    let (mut chosen, mut unsure) = (Vec::new(), Vec::new());
    for package in report.packages.iter().filter(is_one) {
        let found = package.vulnerabilities.iter();
        if found.clone().any(|finding| counts(finding.severity)) {
            chosen.push(package.name.clone());
        } else if package.status != VulnerabilityStatus::NothingKnown
            && (package.status != VulnerabilityStatus::Vulnerable || package.is_partial())
        {
            unsure.push(package.name.as_str());
        }
    }
    if !unsure.is_empty() {
        out.warning(&format!(
            "it cannot be told whether these have vulnerabilities, and they are left out: {}. \
             `ferro audit --vulnerabilities` says why",
            unsure.join(", ")
        ));
    }
    Ok(chosen)
}
