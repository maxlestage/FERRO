//! `ferro audit --vulnerabilities`: the vulnerabilities known of what is installed, by
//! FERRO and by Homebrew.
//!
//! A service on the Internet (OSV) is asked, so this runs only when that command is
//! given, and it is told only the names of public projects: those of the packages of
//! FERRO's official registry and of homebrew/core. What comes from elsewhere is never
//! named to it. What cannot be looked up is said not to be checked: no answer is not a
//! good answer.

mod cvss;
mod entry;
mod osv;
mod project;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use ferro_brew::index::{Index, Lookup};
use ferro_brew::prefix::Prefix;
use ferro_brew::version;
use ferro_model::InstalledPackage;
use ferro_registry::OFFICIAL_REGISTRY;
use serde::Serialize;

use crate::{Error, Ferro};
use entry::{End, Entry, Verdict, plain, printable};
use osv::{Known, Service};
use project::{Project, projects};

pub use entry::Severity;

/// Whose package it is.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Ferro,
    Homebrew,
    /// An application of Homebrew (a cask).
    Application,
}

/// Why a package was not checked.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NotChecked {
    /// It comes from a private registry, a tap or a file: its name is told to nobody.
    Private,
    /// No public project is known whose versions are its own.
    NoProject,
    /// The service has no entry about its project, at any version.
    NothingOnProject,
    /// All the entries about its project name commits only.
    NoVersions,
    /// Built from the latest sources: it has no version to compare.
    Unversioned,
    /// It is no longer in the catalog that would say what it is.
    NotInCatalog,
    Application,
}

impl NotChecked {
    pub fn as_str(self) -> &'static str {
        match self {
            NotChecked::Private => {
                "from a registry, a tap or a file of your own: its name is told to nobody"
            }
            NotChecked::NoProject => "no public project is known that has its versions",
            NotChecked::NothingOnProject => {
                "the service has no entry about its project, at any version"
            }
            NotChecked::NoVersions => "the entries about its project name commits, no version",
            NotChecked::Unversioned => "it has no version that can be compared",
            NotChecked::NotInCatalog => "no longer in the catalog that says what it is",
            NotChecked::Application => "applications are not looked up",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VulnerabilityStatus {
    Vulnerable,
    /// Entries were compared with its version, and none is about it.
    NothingKnown,
    NotChecked,
}

/// A vulnerability of an installed package.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Finding {
    /// Its CVE when it has one.
    pub id: String,
    /// Its other names (GHSA, PYSEC, RUSTSEC…).
    pub aliases: Vec<String>,
    /// As the entry rates it; `None` when it does not say.
    pub severity: Option<Severity>,
    /// The CVSS vectors given with it.
    pub vectors: Vec<String>,
    pub summary: String,
    /// The first version without it, after the one installed.
    pub fixed: Option<String>,
    /// The last version known to have it, when no version is said to correct it.
    pub last_affected: Option<String>,
    /// The version an upgrade would install here is not affected.
    pub corrected_by_upgrade: bool,
    pub url: String,
}

/// What was found about one installed package.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Checked {
    pub name: String,
    pub version: String,
    pub source: Source,
    /// An old version kept beside the one in use.
    pub beside: bool,
    pub status: VulnerabilityStatus,
    pub reason: Option<NotChecked>,
    /// Asked for, rather than there because another package needs it.
    pub asked: bool,
    /// The installed packages that need it directly.
    pub needed_by: Vec<String>,
    /// How a package that was asked for comes to need it: `git`, `curl`, `openssl`.
    pub because: Vec<String>,
    /// The version an upgrade would install, when there is one.
    pub available: Option<String>,
    /// The projects the service was asked about.
    pub projects: Vec<String>,
    /// Worst first.
    pub vulnerabilities: Vec<Finding>,
    /// Reported by a robot (OSS-Fuzz) for this version, and confirmed by nobody.
    pub to_confirm: Vec<Finding>,
    /// Those its version would have, which a patch of its formula corrects.
    pub patched: Vec<String>,
    /// How many entries about its project name commits only: they were not compared.
    pub not_compared: usize,
}

/// The answer to `ferro audit --vulnerabilities`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Vulnerabilities {
    pub service: String,
    /// When the service was asked (the oldest of the answers used).
    pub asked_at: Option<i64>,
    pub packages: Vec<Checked>,
}

impl Vulnerabilities {
    pub fn with(&self, status: VulnerabilityStatus) -> impl Iterator<Item = &Checked> {
        self.packages.iter().filter(move |p| p.status == status)
    }
}

/// An installed package, before anything is asked about it.
#[derive(Debug)]
struct Subject {
    checked: Checked,
    projects: Vec<Project>,
    /// Its version and the one available, as its project writes them.
    upstream: String,
    upgrade: Option<String>,
    /// What the patches of the formula of today correct.
    corrected: Vec<String>,
    /// Its own formula is the one of today.
    current: bool,
}

/// Who needs whom among installed packages.
#[derive(Default, Debug)]
struct Needs {
    asked: BTreeSet<String>,
    /// For each package, those that need it directly.
    dependents: BTreeMap<String, BTreeSet<String>>,
    dependencies: BTreeMap<String, Vec<String>>,
}

impl Needs {
    fn add(&mut self, name: &str, asked: bool, dependencies: Vec<String>) {
        if asked {
            self.asked.insert(name.to_owned());
        }
        for dependency in &dependencies {
            let dependents = self.dependents.entry(dependency.clone()).or_default();
            dependents.insert(name.to_owned());
        }
        self.dependencies.insert(name.to_owned(), dependencies);
    }

    /// The shortest way from a package that was asked for down to `name`.
    fn because(&self, name: &str) -> Vec<String> {
        if self.asked.contains(name) {
            return Vec::new();
        }
        let mut below: BTreeMap<&str, &str> = BTreeMap::new();
        let mut queue = VecDeque::from([name]);
        while let Some(at) = queue.pop_front() {
            if self.asked.contains(at) {
                let mut way = vec![at.to_owned()];
                let mut at = at;
                while let Some(next) = below.get(at).filter(|_| at != name) {
                    way.push((*next).to_owned());
                    at = next;
                }
                return way;
            }
            for dependent in self.dependents.get(at).into_iter().flatten() {
                if dependent != name && !below.contains_key(dependent.as_str()) {
                    below.insert(dependent, at);
                    queue.push_back(dependent);
                }
            }
        }
        Vec::new()
    }

    /// `names` and all they need.
    fn closure(&self, names: Vec<String>) -> BTreeSet<String> {
        let (mut found, mut queue) = (BTreeSet::new(), names);
        while let Some(name) = queue.pop() {
            if !found.contains(&name) {
                queue.extend(self.dependencies.get(&name).cloned().unwrap_or_default());
                found.insert(name);
            }
        }
        found
    }

    fn subject(&self, name: &str, version: &str, source: Source, beside: bool) -> Subject {
        let dependents = self.dependents.get(name).cloned().unwrap_or_default();
        Subject {
            checked: Checked {
                name: name.to_owned(),
                version: version.to_owned(),
                source,
                beside,
                status: VulnerabilityStatus::NotChecked,
                reason: None,
                asked: self.asked.contains(name),
                needed_by: dependents.into_iter().collect(),
                because: self.because(name),
                available: None,
                projects: Vec::new(),
                vulnerabilities: Vec::new(),
                to_confirm: Vec::new(),
                patched: Vec::new(),
                not_compared: 0,
            },
            projects: Vec::new(),
            upstream: String::new(),
            upgrade: None,
            corrected: Vec::new(),
            current: false,
        }
    }
}

impl Ferro {
    /// The vulnerabilities known of the installed packages: of all of them, or of those
    /// named and of what they need. Asks the service of `security.advisories`.
    pub fn vulnerabilities(&self, names: &[String]) -> Result<Vulnerabilities, Error> {
        let mut unknown: BTreeSet<&String> = names.iter().collect();
        let mut subjects = self.own_subjects(names, &mut unknown)?;
        match self.brew_place() {
            Ok(place) => subjects.extend(self.brew_subjects(&place.prefix, names, &mut unknown)?),
            // Turned off, or a system Homebrew has no packages for.
            Err(Error::HomebrewDisabled | Error::NoHomebrew) => {}
            Err(error) => return Err(error),
        }
        if let Some(name) = unknown.first() {
            return Err(Error::Install(
                ferro_installer::InstallError::NotInstalled {
                    name: (*name).clone(),
                },
            ));
        }
        let wanted = subjects.iter().flat_map(|s| s.projects.iter().cloned());
        let wanted: BTreeSet<Project> = wanted.collect();
        let downloader = self.downloader()?;
        let service = Service {
            address: &self.config.security.advisories,
            downloader: &downloader,
            cache: self.paths.cache().join("advisories"),
            now: ferro_db::now(),
        };
        let known = service.known(&wanted)?;
        let mut packages: Vec<Checked> = subjects
            .into_iter()
            .map(|subject| check(subject, &known))
            .collect();
        packages.sort_by(|a, b| {
            let by = |c: &Checked| (c.name.clone(), c.source, c.beside);
            by(a).cmp(&by(b))
        });
        Ok(Vulnerabilities {
            service: self.config.security.advisories.clone(),
            asked_at: known.values().map(|answer| answer.at).min(),
            packages,
        })
    }

    /// The packages of FERRO's own registries.
    fn own_subjects(
        &self,
        names: &[String],
        unknown: &mut BTreeSet<&String>,
    ) -> Result<Vec<Subject>, Error> {
        let installed = self.db.all_installed()?;
        let kept = self.db.all_kept()?;
        let mut needs = Needs::default();
        for package in &installed {
            needs.add(
                &package.name,
                package.explicit,
                package.dependencies.clone(),
            );
        }
        let here = |name: &str| installed.iter().chain(&kept).any(|p| p.name == name);
        let named: Vec<String> = names.iter().filter(|n| here(n)).cloned().collect();
        unknown.retain(|name| !named.contains(name));
        let chosen = needs.closure(named);
        let mut subjects = Vec::new();
        for (package, beside) in installed
            .iter()
            .map(|p| (p, false))
            .chain(kept.iter().map(|p| (p, true)))
            .filter(|(p, _)| names.is_empty() || chosen.contains(&p.name))
        {
            subjects.push(self.own_subject(package, beside, &needs)?);
        }
        Ok(subjects)
    }

    fn own_subject(
        &self,
        package: &InstalledPackage,
        beside: bool,
        needs: &Needs,
    ) -> Result<Subject, Error> {
        let mut subject = needs.subject(&package.name, &package.version, Source::Ferro, beside);
        subject.upstream.clone_from(&package.version);
        if package.registry != OFFICIAL_REGISTRY {
            subject.checked.reason = Some(NotChecked::Private);
            return Ok(subject);
        }
        let repository = package
            .formula
            .as_deref()
            .and_then(|text| ferro_formula::parse(text, &package.name).ok())
            .and_then(|formula| formula.package.repository)
            .unwrap_or_default();
        subject.projects = projects(&package.name, &[&repository, &package.source_url]);
        if let Some((found, newest)) = self.newest(package)?
            && ferro_model::Version::parse(&package.version).is_ok_and(|v| newest > v)
        {
            let available = found.formula.package.version;
            subject.upgrade = Some(available.clone());
            subject.checked.available = Some(available);
        }
        Ok(subject)
    }

    /// The packages and the applications of Homebrew.
    fn brew_subjects(
        &self,
        prefix: &Prefix,
        names: &[String],
        unknown: &mut BTreeSet<&String>,
    ) -> Result<Vec<Subject>, Error> {
        let installed = prefix.all();
        let mut needs = Needs::default();
        for package in &installed {
            let dependencies = prefix.direct_dependencies(package);
            needs.add(
                &package.keg.name,
                package.receipt.on_request(),
                dependencies,
            );
        }
        let mut named = Vec::new();
        let mut applications = self.cask_list()?;
        let mut chosen = HashSet::new();
        for name in names {
            if let Some(package) = self.brew_installed(name)? {
                named.push(package.keg.name);
                unknown.remove(name);
            }
            if let Some(cask) = self.cask_installed(name)? {
                chosen.insert(cask.token);
                unknown.remove(name);
            }
        }
        let named = needs.closure(named);
        // The catalog says which project each is the package of; it is not needed, nor
        // downloaded, for those whose name is told to nobody.
        let mut index: Option<Index> = None;
        let mut subjects = Vec::new();
        for package in installed {
            let name = &package.keg.name;
            if !names.is_empty() && !named.contains(name) {
                continue;
            }
            let core = package.receipt.tap().as_deref() == Some("homebrew/core");
            let formula = if core {
                if index.is_none() {
                    index = Some(self.brew_index()?);
                }
                match index
                    .as_ref()
                    .map(|index| index.resolve(name))
                    .transpose()?
                {
                    Some(Lookup::Formula(formula) | Lookup::Renamed { formula, .. }) => {
                        Some(formula)
                    }
                    _ => None,
                }
            } else {
                None
            };
            let versions = std::iter::once((&package.keg.version, false))
                .chain(package.others.iter().map(|version| (version, true)));
            for (whole, beside) in versions {
                let mut subject = needs.subject(name, whole, Source::Homebrew, beside);
                subject.upstream = version::split(whole).0.to_owned();
                subject.checked.reason = if !core {
                    Some(NotChecked::Private)
                } else if whole.starts_with("HEAD") {
                    Some(NotChecked::Unversioned)
                } else if formula.is_none() {
                    Some(NotChecked::NotInCatalog)
                } else {
                    None
                };
                if let Some(formula) = &formula
                    && subject.checked.reason.is_none()
                {
                    let addresses = [&formula.source, &formula.head, &formula.homepage];
                    subject.projects = projects(&formula.name, &addresses.map(String::as_str));
                    subject.corrected.clone_from(&formula.corrected);
                    match version::compare(&formula.version, whole) {
                        Ordering::Greater => {
                            let upstream = version::split(&formula.version).0;
                            subject.upgrade = Some(upstream.to_owned());
                            subject.checked.available = Some(formula.version.clone());
                        }
                        Ordering::Equal => subject.current = true,
                        Ordering::Less => {}
                    }
                }
                subjects.push(subject);
            }
        }
        applications.retain(|cask| names.is_empty() || chosen.contains(&cask.token));
        for cask in applications {
            let version = cask.version.unwrap_or_default();
            let mut subject =
                Needs::default().subject(&cask.token, &version, Source::Application, false);
            subject.checked.asked = true;
            subject.checked.reason = Some(NotChecked::Application);
            subjects.push(subject);
        }
        Ok(subjects)
    }
}

/// Compares the version of a package with what is known of its projects.
fn check(subject: Subject, known: &BTreeMap<Project, Known>) -> Checked {
    let mut checked = subject.checked;
    if checked.reason.is_some() {
        return checked;
    }
    if subject.projects.is_empty() {
        checked.reason = Some(NotChecked::NoProject);
        return checked;
    }
    checked.projects = subject.projects.iter().map(Project::shown).collect();
    let Some(installed) = plain(&subject.upstream, "") else {
        checked.reason = Some(NotChecked::Unversioned);
        return checked;
    };
    let upgrade = subject.upgrade.as_deref().and_then(|v| plain(v, ""));
    let answers: Vec<&Known> = subject
        .projects
        .iter()
        .filter_map(|p| known.get(p))
        .collect();
    let entries: Vec<&Entry> = answers.iter().flat_map(|answer| &answer.entries).collect();
    let unreadable: usize = answers.iter().map(|answer| answer.unreadable).sum();
    if entries.is_empty() && unreadable == 0 {
        checked.reason = Some(NotChecked::NothingOnProject);
        return checked;
    }
    let mut compared = false;
    checked.not_compared = unreadable;
    for group in same(&entries) {
        let corrections: Vec<&String> = group.iter().flat_map(|e| e.corrections()).collect();
        let judge = |version: &str| {
            let verdicts: Vec<Verdict> = group
                .iter()
                .map(|entry| entry.judge(version, &corrections))
                .collect();
            [Verdict::Affected, Verdict::Doubtful, Verdict::Clear]
                .into_iter()
                .find(|verdict| verdicts.contains(verdict))
                .unwrap_or(Verdict::Unknown)
        };
        let verdict = judge(&installed);
        match verdict {
            Verdict::Unknown => {
                checked.not_compared += 1;
                continue;
            }
            Verdict::Clear => {
                compared = true;
                continue;
            }
            Verdict::Affected | Verdict::Doubtful => compared = true,
        }
        let mut finding = finding(&group, &installed);
        let corrected = subject
            .corrected
            .iter()
            .any(|id| *id == finding.id || finding.aliases.contains(id));
        if corrected && subject.current {
            checked.patched.push(finding.id);
            continue;
        }
        finding.corrected_by_upgrade = upgrade
            .as_deref()
            .is_some_and(|version| corrected || judge(version) == Verdict::Clear);
        if verdict == Verdict::Affected {
            checked.vulnerabilities.push(finding);
        } else {
            checked.to_confirm.push(finding);
        }
    }
    for findings in [&mut checked.vulnerabilities, &mut checked.to_confirm] {
        findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| b.id.cmp(&a.id)));
    }
    if !compared {
        checked.reason = Some(NotChecked::NoVersions);
        return checked;
    }
    checked.status = if checked.vulnerabilities.is_empty() {
        VulnerabilityStatus::NothingKnown
    } else {
        VulnerabilityStatus::Vulnerable
    };
    checked
}

/// The entries that are about the same vulnerability, together: they share a name.
fn same<'a>(entries: &[&'a Entry]) -> Vec<Vec<&'a Entry>> {
    let mut groups: Vec<Vec<&Entry>> = Vec::new();
    // The group each name leads to.
    let mut places: BTreeMap<&str, usize> = BTreeMap::new();
    for entry in entries {
        let names = || std::iter::once(&entry.id).chain(&entry.aliases);
        let mut found: Vec<usize> = names()
            .filter_map(|name| places.get(name.as_str()).copied())
            .collect();
        found.sort_unstable();
        found.dedup();
        let target = found.first().copied().unwrap_or_else(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        for other in found.into_iter().skip(1) {
            let moved = std::mem::take(&mut groups[other]);
            groups[target].extend(moved);
            places
                .values_mut()
                .filter(|place| **place == other)
                .for_each(|place| *place = target);
        }
        groups[target].push(entry);
        for name in names() {
            places.insert(name, target);
        }
    }
    groups.retain(|group| !group.is_empty());
    groups
}

/// What the entries about one vulnerability say of it, for `version`.
fn finding(group: &[&Entry], version: &str) -> Finding {
    let names: BTreeSet<&String> = group
        .iter()
        .flat_map(|entry| std::iter::once(&entry.id).chain(&entry.aliases))
        .collect();
    let kind = |name: &str| {
        let kinds = ["CVE-", "GHSA-"];
        kinds.iter().position(|start| name.starts_with(start))
    };
    let id = names
        .iter()
        .min_by_key(|name| (kind(name).unwrap_or(9), name.as_str()))
        .map(|name| (*name).clone())
        .unwrap_or_default();
    // The entry with that very name first: it is the one to read.
    let main = group.iter().find(|entry| entry.id == id);
    let main = main.or(group.first());
    let ends = || group.iter().flat_map(|entry| entry.ends(version));
    let fixed = ends().filter_map(|end| match end {
        End::Fixed(fixed) => Some(fixed),
        _ => None,
    });
    let fixed = fixed.min_by(|a, b| version::compare(a, b)).cloned();
    let last = ends().filter_map(|end| match end {
        End::Last(last) => Some(last),
        _ => None,
    });
    let last = last.max_by(|a, b| version::compare(a, b)).cloned();
    let mut vectors: Vec<String> = group.iter().flat_map(|e| e.vectors.clone()).collect();
    vectors.sort();
    vectors.dedup();
    // A title is better than the start of an explanation.
    let summary = group
        .iter()
        .map(|entry| &entry.summary)
        .filter(|summary| !summary.is_empty())
        .min_by_key(|summary| summary.len());
    Finding {
        aliases: names.into_iter().filter(|n| **n != id).cloned().collect(),
        severity: group.iter().filter_map(|entry| entry.severity).max(),
        vectors,
        summary: summary.map(|s| printable(s, 300)).unwrap_or_default(),
        last_affected: last.filter(|_| fixed.is_none()),
        fixed,
        corrected_by_upgrade: false,
        url: main
            .map(|entry| format!("https://osv.dev/vulnerability/{}", entry.id))
            .unwrap_or_default(),
        id,
    }
}

#[cfg(test)]
mod tests;
