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
mod judge;
mod osv;
mod project;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;

use ferro_brew::index::{Index, Lookup};
use ferro_brew::plan::{Mode, Planner};
use ferro_brew::prefix::Prefix;
use ferro_brew::survey::Cask;
use ferro_brew::version;
use ferro_model::InstalledPackage;
use ferro_registry::OFFICIAL_REGISTRY;
use serde::Serialize;

use crate::{Error, Ferro};
use bounds::plain;
use entry::{Entry, printable};
use judge::{Branches, Case, Verdict};
use osv::{Known, Service};
use project::{Project, modules, projects};

pub use entry::Severity;
pub use judge::{Because, Unknown};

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
    /// None of the entries about its project tells whether its version has it.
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
                "none of the entries about its project tells whether its version has it"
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
    /// No vulnerability was found, but for some it cannot be told, or something about it
    /// was not asked.
    CheckedInPart,
    /// For each vulnerability of its project, there is a proof that it does not have it.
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
    /// Whether the version available here is known not to have it (`true`), known to
    /// have it (`false`), or neither (`None`).
    pub corrected_by_upgrade: Option<bool>,
    /// What says that the installed version has it.
    pub because: Because,
    pub url: String,
}

/// Why a vulnerability of the project is not said to be one of the package.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Reason {
    pub id: String,
    pub because: Because,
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
    /// The newer version there is, if any.
    pub available: Option<String>,
    /// Why an upgrade does not install it: it is pinned, disabled, held by another one.
    /// Looked for when the package has a vulnerability.
    pub held: Option<String>,
    /// Where it is, when it is in a Homebrew FERRO does not use.
    pub other_homebrew: Option<PathBuf>,
    /// The projects the service was asked about.
    pub projects: Vec<String>,
    /// The registries of the languages it is written in that were not asked: its name
    /// there is not known.
    pub not_asked: Vec<String>,
    /// Worst first.
    pub vulnerabilities: Vec<Finding>,
    /// Reported by a robot (OSS-Fuzz) for this version, and confirmed by nobody.
    pub to_confirm: Vec<Finding>,
    /// Those its version would have, which a patch of its formula corrects.
    pub patched: Vec<String>,
    /// How many vulnerabilities of its project, in all versions, the service knows.
    pub known: usize,
    /// How many of them its version may have or not: nothing proves either.
    pub not_compared: usize,
    /// Which these are, and why it cannot be told.
    pub undecided: Vec<Reason>,
    /// Those its version does not have, and what proves it.
    pub clear: Vec<Reason>,
    /// How many entries were not in the form they should be.
    pub unreadable: usize,
}

impl Checked {
    /// Whether something of what may be known of it was not looked at, or tells nothing:
    /// "nothing known" would not be true.
    pub fn is_partial(&self) -> bool {
        self.not_compared > 0 || self.unreadable > 0 || !self.not_asked.is_empty()
    }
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

/// A Homebrew of this machine that FERRO does not use: its packages are read all the
/// same, nothing is written there.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct OtherHomebrew {
    pub path: PathBuf,
    /// Why FERRO does not use it.
    pub why: String,
    /// Whether its packages could be read.
    pub read: bool,
}

/// The answer to `ferro audit --vulnerabilities`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Vulnerabilities {
    pub service: String,
    /// When the service was asked (the oldest of the answers used).
    pub asked_at: Option<i64>,
    pub homebrew: HomebrewLooked,
    pub other_homebrews: Vec<OtherHomebrew>,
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
                held: None,
                other_homebrew: None,
                projects: Vec::new(),
                not_asked: Vec::new(),
                vulnerabilities: Vec::new(),
                to_confirm: Vec::new(),
                patched: Vec::new(),
                known: 0,
                not_compared: 0,
                undecided: Vec::new(),
                clear: Vec::new(),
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
        let mut other_homebrews = Vec::new();
        let homebrew = match self.brew_place() {
            Ok(place) => {
                subjects.extend(self.brew_subjects(&place.prefix, None, names, &mut unknown)?);
                for (path, why) in place.passed_over {
                    let prefix = Prefix::new(&path);
                    if prefix.root() == place.prefix.root() {
                        continue;
                    }
                    let other = OtherHomebrew {
                        read: std::fs::read_dir(prefix.cellar()).is_ok(),
                        path,
                        why,
                    };
                    let found = self.brew_subjects(&prefix, Some(&other), names, &mut unknown)?;
                    subjects.extend(found);
                    other_homebrews.push(other);
                }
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
            if let Some(other) = other_homebrews.iter().find(|other| !other.read) {
                return Err(Error::OtherHomebrew {
                    name: (*name).clone(),
                    path: other.path.clone(),
                });
            }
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
            let by = |c: &Checked| (c.name.clone(), c.source, c.other_homebrew.clone(), c.beside);
            by(a).cmp(&by(b))
        });
        self.say_what_is_held(&mut packages)?;
        Ok(Vulnerabilities {
            service: self.config.security.advisories.clone(),
            asked_at: known.values().map(|answer| answer.at).min(),
            homebrew,
            other_homebrews,
            packages,
        })
    }

    /// Asks the planners whether the newer versions can be installed: a pinned package,
    /// or one that is disabled, is not to be corrected by `ferro upgrade`.
    fn say_what_is_held(&self, packages: &mut [Checked]) -> Result<(), Error> {
        let wanted = |p: &&mut Checked| {
            p.available.is_some() && !p.beside && p.status == VulnerabilityStatus::Vulnerable
        };
        let (own, brewed): (Vec<_>, Vec<_>) = packages
            .iter_mut()
            .filter(wanted)
            .partition(|p| p.source == Source::Ferro);
        for package in own {
            let name = &package.name;
            package.held = match self.db.pinned(name)? {
                Some(at) => Some(format!("it is pinned at {at}: `ferro unpin {name}` first")),
                None => match self.plan_upgrade(std::slice::from_ref(name)) {
                    Ok(plan)
                        if plan
                            .steps
                            .iter()
                            .any(|step| step.formula.package.name.as_str() == name) =>
                    {
                        None
                    }
                    Ok(_) => Some("another package keeps it as it is".to_owned()),
                    Err(error) => Some(printable(&error.to_string(), 300)),
                },
            };
        }
        if brewed.iter().all(|p| p.other_homebrew.is_some()) {
            return Ok(());
        }
        let place = self.brew_place()?;
        let index = self.brew_index()?;
        let today = crate::brew::today();
        let system = Self::brew_system(&place, &index, &today)?;
        let planner = Planner::new(&index, &system)?;
        for package in brewed.into_iter().filter(|p| p.other_homebrew.is_none()) {
            let name = &package.name;
            let pinned = place.prefix.installed(name).and_then(|here| here.pinned);
            package.held = if pinned.is_some() {
                Some(format!("it is pinned: `ferro unpin {name}` first"))
            } else if let Some(why) = system.held.get(name) {
                Some(why.clone())
            } else {
                let plan = planner.plan(std::slice::from_ref(name), Mode::Upgrade);
                let plan = plan.map_err(Error::from);
                match plan.and_then(|plan| self.brew_allowed(plan)) {
                    Ok(_) => None,
                    Err(error) => Some(printable(&error.to_string(), 300)),
                }
            };
        }
        Ok(())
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
        let addresses = [repository.as_str(), &package.source_url];
        subject.projects = projects(&package.name, &addresses);
        subject.projects.extend(modules(&package.name, &addresses));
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
        other: Option<&OtherHomebrew>,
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
        // The applications are in one place, whatever the Homebrew.
        let mut applications = match other {
            None => self.cask_list()?,
            Some(_) => Vec::new(),
        };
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
            let package = match other {
                None => self.brew_installed(name)?,
                Some(_) => prefix.installed(name),
            };
            if let Some(package) = package {
                named.push(package.keg.name);
                unknown.remove(name);
            }
            if other.is_some() {
                continue;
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
                if let Some(other) = other {
                    subject.checked.other_homebrew = Some(other.path.clone());
                    subject.checked.held = Some(format!(
                        "it is in {}, which FERRO does not use: {}",
                        other.path.display(),
                        other.why
                    ));
                }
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
                    let addresses = addresses.map(String::as_str);
                    subject.projects = projects(&formula.name, &addresses);
                    for language in &formula.built_with {
                        let registry = match language.as_str() {
                            "go" => {
                                subject.projects.extend(modules(&formula.name, &addresses));
                                "Go"
                            }
                            "rust" => "crates.io",
                            _ => "npm",
                        };
                        if !subject.projects.iter().any(|p| p.ecosystem == registry) {
                            subject.checked.not_asked.push(registry.to_owned());
                        }
                    }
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
    checked.projects.dedup();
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
    let branches = Branches::of(&entries);
    checked.known = vulnerabilities.len();
    // Those that are listed, for the entries that are about several at once.
    let mut told: HashSet<&str> = HashSet::new();
    for vulnerability in &vulnerabilities {
        if vulnerability.several.iter().any(|cve| told.contains(cve)) {
            continue;
        }
        let case = Case::new(vulnerability.entries.clone(), branches);
        let judged = case.judge(&installed);
        let reason = |because| Reason {
            id: vulnerability.id(),
            because,
        };
        match judged.verdict {
            Verdict::Unknown => {
                checked.undecided.push(reason(judged.because));
                continue;
            }
            Verdict::Clear => {
                checked.clear.push(reason(judged.because));
                continue;
            }
            Verdict::Affected | Verdict::Doubtful => {}
        }
        told.extend(vulnerability.cve);
        let mut finding = vulnerability.finding(&case, &installed, judged.because);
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
        finding.corrected_by_upgrade = match upgrade.as_deref().map(|v| case.judge(v).verdict) {
            Some(_) if corrected => Some(true),
            Some(Verdict::Clear) => Some(true),
            Some(Verdict::Affected) => Some(false),
            Some(Verdict::Doubtful | Verdict::Unknown) | None => None,
        };
        if judged.verdict == Verdict::Affected {
            checked.vulnerabilities.push(finding);
        } else {
            checked.to_confirm.push(finding);
        }
    }
    checked.not_compared = checked.undecided.len();
    for findings in [&mut checked.vulnerabilities, &mut checked.to_confirm] {
        findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| b.id.cmp(&a.id)));
    }
    if checked.not_compared == checked.known {
        checked.reason = Some(NotChecked::NoVersions);
        return checked;
    }
    checked.status = if !checked.vulnerabilities.is_empty() {
        VulnerabilityStatus::Vulnerable
    } else if checked.is_partial() {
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
        found
    }

    /// The name it is given: its CVE, or that of its first entry, a GHSA if there is one.
    fn id(&self) -> String {
        let kind = |id: &&String| (!id.starts_with("GHSA-"), (*id).clone());
        let first = self.entries.iter().map(|entry| &entry.id).min_by_key(kind);
        let cve = self.cve.map(str::to_owned);
        cve.or_else(|| first.cloned()).unwrap_or_default()
    }

    /// What its entries say of it, for `version`, which has it.
    fn finding(&self, case: &Case<'_>, version: &str, because: Because) -> Finding {
        let entries = &self.entries;
        let names: BTreeSet<&String> = entries
            .iter()
            .flat_map(|entry| std::iter::once(&entry.id).chain(&entry.aliases))
            .collect();
        let id = self.id();
        // The entry with that very name first: it is the one to read.
        let main = entries.iter().find(|entry| entry.id == id);
        let main = main.or(entries.first());
        let fixed = case.fixed(version);
        let last = case.last(version);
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
            corrected_by_upgrade: None,
            because,
            url: main
                .map(|entry| format!("https://osv.dev/vulnerability/{}", entry.id))
                .unwrap_or_default(),
            id,
        }
    }
}

#[cfg(test)]
mod tests;
