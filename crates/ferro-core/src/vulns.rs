//! `ferro audit --vulnerabilities`: the vulnerabilities known of what is installed, by
//! FERRO and by Homebrew.
//!
//! A service on the Internet (OSV) is asked, so this runs only when that command is
//! given, and it is told only the names of public projects: those of the packages of
//! FERRO's official registry and of homebrew/core. What comes from elsewhere is never
//! named to it. What cannot be looked up is said not to be checked: no answer is not a
//! good answer.

mod bounds;
mod cvss;
mod entry;
mod osv;
mod project;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use ferro_brew::index::{Index, Lookup};
use ferro_brew::prefix::Prefix;
use ferro_brew::survey::Cask;
use ferro_brew::version;
use ferro_model::InstalledPackage;
use ferro_registry::OFFICIAL_REGISTRY;
use serde::Serialize;

use crate::{Error, Ferro};
use bounds::plain;
use entry::{End, Entry, Verdict, printable};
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
    /// None of the entries about its project could be compared: they name commits only.
    NoVersions,
    /// None of the entries about its project could be read.
    Unreadable,
    /// Built from the latest sources: it has no version to compare.
    Unversioned,
    /// Its receipt, which says where it comes from, is damaged.
    UnknownOrigin,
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
            NotChecked::NoVersions => {
                "the entries about its project have no version that can be compared"
            }
            NotChecked::Unreadable => "the entries about its project could not be read",
            NotChecked::Unversioned => "it has no version that can be compared",
            NotChecked::UnknownOrigin => {
                "its receipt is damaged, and nothing else says where it comes from"
            }
            NotChecked::NotInCatalog => "no longer in the catalog that says what it is",
            NotChecked::Application => "applications are not looked up",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VulnerabilityStatus {
    Vulnerable,
    /// No vulnerability was found, but some entries could not be compared with its
    /// version.
    CheckedInPart,
    /// All the entries were compared with its version, and none is about it.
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
    /// How many vulnerabilities of its project, in all versions, the service knows.
    pub known: usize,
    /// How many of them could not be compared with its version: the entry names commits
    /// only, or a part of it was not understood.
    pub not_compared: usize,
    /// How many entries were not in the form they should be.
    pub unreadable: usize,
}

/// Whether the packages of Homebrew were looked at.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HomebrewLooked {
    LookedAt,
    /// Turned off by the settings, or by `FERRO_HOMEBREW`.
    TurnedOff,
    /// Homebrew has no packages for this system.
    Unsupported,
}

/// The answer to `ferro audit --vulnerabilities`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Vulnerabilities {
    pub service: String,
    /// When the service was asked (the oldest of the answers used).
    pub asked_at: Option<i64>,
    pub homebrew: HomebrewLooked,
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
                known: 0,
                not_compared: 0,
                unreadable: 0,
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
        let homebrew = match self.brew_place() {
            Ok(place) => {
                subjects.extend(self.brew_subjects(&place.prefix, names, &mut unknown)?);
                HomebrewLooked::LookedAt
            }
            // The package named may be one of Homebrew: it cannot be said not to be there.
            Err(Error::HomebrewDisabled) if !unknown.is_empty() => {
                return Err(Error::HomebrewDisabled);
            }
            Err(Error::HomebrewDisabled) => HomebrewLooked::TurnedOff,
            Err(Error::NoHomebrew) => HomebrewLooked::Unsupported,
            Err(error) => return Err(error),
        };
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
            homebrew,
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
        let mut applications = self.cask_list()?;
        // An application needs formulas too. Under a name no formula has: some have the
        // same as one.
        let applied = |token: &str| format!("{token} (application)");
        let below = |cask: &Cask| -> Vec<String> {
            let names = cask.dependencies.iter();
            let names = names.map(|name| name.rsplit('/').next().unwrap_or(name));
            names
                .map(|name| prefix.current_name(name.to_owned()))
                .collect()
        };
        for cask in &applications {
            needs.add(&applied(&cask.token), true, below(cask));
        }
        let mut named = Vec::new();
        let mut chosen = HashSet::new();
        for name in names {
            if let Some(package) = self.brew_installed(name)? {
                named.push(package.keg.name);
                unknown.remove(name);
            }
            if let Some(cask) = self.cask_installed(name)? {
                named.extend(below(&cask));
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
            let damaged = package.keg.receipt().is_none();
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
                subject.checked.reason = if damaged {
                    Some(NotChecked::UnknownOrigin)
                } else if !core {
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
    checked.unreadable = answers.iter().map(|answer| answer.unreadable).sum();
    if entries.is_empty() {
        checked.reason = Some(if checked.unreadable > 0 {
            NotChecked::Unreadable
        } else {
            NotChecked::NothingOnProject
        });
        return checked;
    }
    let vulnerabilities = Vulnerability::all(&entries);
    checked.known = vulnerabilities.len();
    let mut compared = false;
    // Those that are listed, for the entries that are about several at once.
    let mut told: HashSet<&str> = HashSet::new();
    for vulnerability in &vulnerabilities {
        let verdict = vulnerability.judge(&installed);
        if vulnerability.several.iter().any(|cve| told.contains(cve)) {
            compared = true;
            continue;
        }
        match verdict {
            Verdict::Unknown | Verdict::Silent => {
                checked.not_compared += 1;
                continue;
            }
            Verdict::Clear => {
                compared = true;
                continue;
            }
            Verdict::Affected | Verdict::Doubtful => compared = true,
        }
        told.extend(vulnerability.cve);
        let mut finding = vulnerability.finding(&installed);
        let corrected = subject
            .corrected
            .iter()
            .any(|id| *id == finding.id || finding.aliases.contains(id))
            // One that is about several is corrected when all are.
            && (subject.corrected.contains(&finding.id)
                || vulnerability.several.iter().all(|cve| subject.corrected.iter().any(|id| id == cve)));
        if corrected && subject.current {
            checked.patched.push(finding.id);
            continue;
        }
        finding.corrected_by_upgrade = upgrade
            .as_deref()
            .is_some_and(|version| corrected || vulnerability.judge(version) == Verdict::Clear);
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
    checked.status = if !checked.vulnerabilities.is_empty() {
        VulnerabilityStatus::Vulnerable
    } else if checked.not_compared > 0 || checked.unreadable > 0 {
        VulnerabilityStatus::CheckedInPart
    } else {
        VulnerabilityStatus::NothingKnown
    };
    checked
}

/// The entries that are about the same vulnerability.
#[derive(Default, Debug)]
struct Vulnerability<'a> {
    cve: Option<&'a str>,
    /// The CVE of an entry that is about several at once: GHSA-p5pg-x43v-mvqj is five
    /// vulnerabilities of rsync, of which a version may have four.
    several: Vec<&'a str>,
    entries: Vec<&'a Entry>,
    corrections: Vec<&'a String>,
}

fn is_cve(name: &str) -> bool {
    name.starts_with("CVE-")
}

impl<'a> Vulnerability<'a> {
    /// Those of a project. A CVE is one vulnerability, whatever other names it shares;
    /// the entries of other databases join the one they name. Entries about several
    /// come last.
    fn all(entries: &[&'a Entry]) -> Vec<Vulnerability<'a>> {
        fn names(entry: &Entry) -> impl Iterator<Item = &str> {
            std::iter::once(&entry.id)
                .chain(&entry.aliases)
                .map(String::as_str)
        }
        fn cves(entry: &Entry) -> BTreeSet<&str> {
            if is_cve(&entry.id) {
                BTreeSet::from([entry.id.as_str()])
            } else {
                names(entry).filter(|name| is_cve(name)).collect()
            }
        }
        // The other names of each CVE: an entry may give a GHSA whose own gives the CVE.
        let mut known: HashMap<&str, BTreeSet<&str>> = HashMap::new();
        for entry in entries {
            let cves = cves(entry);
            for name in names(entry).filter(|name| !is_cve(name)) {
                known.entry(name).or_default().extend(&cves);
            }
        }
        // Without a CVE, the names they share tell which are the same: each leads to a
        // group, and a group to the one it was joined to.
        let mut groups: Vec<usize> = Vec::new();
        fn root(groups: &mut [usize], mut at: usize) -> usize {
            while groups[at] != at {
                groups[at] = groups[groups[at]];
                at = groups[at];
            }
            at
        }
        let mut group_of: HashMap<&str, usize> = HashMap::new();
        let mut without: Vec<(usize, &'a Entry)> = Vec::new();
        let mut by_cve: BTreeMap<&str, Vulnerability<'a>> = BTreeMap::new();
        let mut last: Vec<Vulnerability<'a>> = Vec::new();
        for entry in entries {
            let mut cves = cves(entry);
            if cves.is_empty() {
                let others = names(entry).filter_map(|name| known.get(name));
                cves = others.flatten().copied().collect();
            }
            if let (Some(cve), 1) = (cves.first().copied(), cves.len()) {
                let one = by_cve.entry(cve).or_default();
                one.cve = Some(cve);
                one.entries.push(entry);
            } else if !cves.is_empty() {
                last.push(Vulnerability {
                    several: cves.into_iter().collect(),
                    entries: vec![entry],
                    ..Vulnerability::default()
                });
            } else {
                groups.push(groups.len());
                let own = groups.len() - 1;
                for name in names(entry) {
                    let other = *group_of.entry(name).or_insert(own);
                    let (a, b) = (root(&mut groups, own), root(&mut groups, other));
                    groups[a.max(b)] = a.min(b);
                }
                without.push((own, entry));
            }
        }
        let mut joined: BTreeMap<usize, Vulnerability<'a>> = BTreeMap::new();
        for (own, entry) in without {
            let one = joined.entry(root(&mut groups, own)).or_default();
            one.entries.push(entry);
        }
        // An entry about several says nothing more than theirs, when it says nothing.
        last.retain(|one| {
            !one.entries.iter().all(|entry| entry.is_silent())
                || !one.several.iter().any(|cve| by_cve.contains_key(cve))
        });
        let mut found: Vec<Vulnerability<'a>> = by_cve.into_values().collect();
        found.extend(joined.into_values());
        found.extend(last);
        for one in &mut found {
            one.corrections = one.entries.iter().flat_map(|e| e.corrections()).collect();
        }
        found
    }

    fn judge(&self, version: &str) -> Verdict {
        let verdicts = self.entries.iter();
        let verdicts = verdicts.map(|entry| entry.judge(version, &self.corrections));
        verdicts.min().unwrap_or(Verdict::Silent)
    }

    /// What the entries that are about `version` say of it.
    fn finding(&self, version: &str) -> Finding {
        let about = |entry: &&&Entry| {
            let verdict = entry.judge(version, &self.corrections);
            matches!(verdict, Verdict::Affected | Verdict::Doubtful)
        };
        let entries: Vec<&Entry> = self.entries.iter().filter(about).copied().collect();
        let names: BTreeSet<&String> = self
            .entries
            .iter()
            .flat_map(|entry| std::iter::once(&entry.id).chain(&entry.aliases))
            .collect();
        let id = self.cve.map(str::to_owned).or_else(|| {
            let kind = |name: &String| !name.starts_with("GHSA-");
            let ids = entries.iter().map(|entry| &entry.id);
            ids.min_by_key(|id| (kind(id), (*id).clone())).cloned()
        });
        let id = id.unwrap_or_default();
        // The entry with that very name first: it is the one to read.
        let main = entries.iter().find(|entry| entry.id == id);
        let main = main.or(entries.first());
        let ends = || entries.iter().flat_map(|entry| entry.ends(version));
        let fixed = ends().filter_map(|end| match end {
            End::Fixed(fixed) => Some(fixed),
            _ => None,
        });
        let fixed = fixed.min_by(|a, b| version::compare(a, b)).cloned();
        let last = ends().filter_map(|end| match end {
            End::Last(last) | End::Branch(last) => Some(last),
            _ => None,
        });
        let last = last.max_by(|a, b| version::compare(a, b)).cloned();
        let mut vectors: Vec<String> = entries.iter().flat_map(|e| e.vectors.clone()).collect();
        vectors.sort();
        vectors.dedup();
        // A title is better than the start of an explanation.
        let summary = entries
            .iter()
            .map(|entry| &entry.summary)
            .filter(|summary| !summary.is_empty())
            .min_by_key(|summary| summary.len());
        // Another CVE is another vulnerability, unless this is an entry about several.
        let alias = |name: &&&String| ***name != id && (self.cve.is_none() || !is_cve(name));
        Finding {
            aliases: names.iter().filter(alias).map(|n| (*n).clone()).collect(),
            severity: entries.iter().filter_map(|entry| entry.severity).max(),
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
}

#[cfg(test)]
mod tests;
