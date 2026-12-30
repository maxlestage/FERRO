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
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

use ferro_brew::index::{Index, Lookup};
use ferro_brew::plan::{self, Mode, Planner};
use ferro_brew::prefix::Prefix;
use ferro_brew::survey::Cask;
use ferro_brew::{BrewFormula, Installed, valid_name, version};
use ferro_model::InstalledPackage;
use ferro_registry::OFFICIAL_REGISTRY;
use serde::Serialize;

use crate::graph::{self, Graph, GraphPackage, Names, Ways, reach};
use crate::{Error, Ferro, brewlast, full_name};
use bounds::plain;
use entry::Entry;
use ferro_security::printable;
use judge::{Branches, Case, Verdict};
use osv::{Known, Service};
use project::{Project, modules, projects};

pub use entry::Severity;
pub use judge::{Because, Sides, Unknown};

/// Whose package it is.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Owner {
    Ferro,
    Homebrew,
    /// An application of Homebrew (a cask).
    Application,
}

/// Why a package was not checked.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NotChecked {
    /// It comes from a private registry, a tap or a file: its name is not told to the service.
    Private,
    /// No public project is known whose versions are its own.
    NoProject,
    /// The service knows no vulnerability of its project, at any version.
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
                "from a registry, a tap or a file of your own: its name is not told to this service"
            }
            NotChecked::NoProject => "no public project is known that has its versions",
            NotChecked::NothingOnProject => {
                "the service knows no vulnerability of its project, at any version"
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
    /// The first version after the one installed that is proved not to have it.
    pub fixed: Option<String>,
    /// When there is none, the corrections that are given, of which nothing proves that
    /// they do not have it.
    pub said_fixed: Vec<String>,
    /// The last version known to have it, when no version is said to correct it.
    pub last_affected: Option<String>,
    /// Whether the version available here is known not to have it (`true`), known to
    /// have it (`false`), or neither (`None`).
    pub corrected_by_upgrade: Option<bool>,
    /// When it is neither: whether that version is, or comes after, a correction that is
    /// given (`said_fixed`).
    pub upgrade_is_said_to: bool,
    /// What says that the installed version has it.
    pub because: Because,
    pub url: String,
}

/// A notice about a package: its project is no longer maintained, a part of it is unsound.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Notice {
    pub id: String,
    /// `unmaintained`, `unsound` or `notice`, as RustSec has it.
    pub kind: String,
    pub summary: String,
    pub url: String,
}

/// Why a vulnerability of the project is not said to be one of the package.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Reason {
    pub id: String,
    pub because: Because,
    /// Who says what, when the sources disagree.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sides: Option<Sides>,
}

/// What was found about one installed package.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Checked {
    pub name: String,
    /// What the commands of FERRO call it: `homebrew/jq` when FERRO has a `jq` of its own.
    pub called: String,
    pub version: String,
    pub source: Owner,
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
    /// The newer version there is, if any. Not of an old version kept beside: no upgrade
    /// replaces it.
    pub available: Option<String>,
    /// Why no upgrade corrects it: it is pinned, disabled, held by another one, or kept
    /// beside the one in use. Looked for when the package has a vulnerability.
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
    /// What is said of this version that is not a vulnerability: `unmaintained`.
    pub notices: Vec<Notice>,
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

impl Subject {
    fn new(name: &str, version: &str, source: Owner, beside: bool) -> Subject {
        Subject {
            checked: Checked {
                name: name.to_owned(),
                called: name.to_owned(),
                version: version.to_owned(),
                source,
                beside,
                status: VulnerabilityStatus::NotChecked,
                reason: None,
                asked: false,
                needed_by: Vec::new(),
                because: Vec::new(),
                available: None,
                held: None,
                other_homebrew: None,
                projects: Vec::new(),
                not_asked: Vec::new(),
                vulnerabilities: Vec::new(),
                to_confirm: Vec::new(),
                notices: Vec::new(),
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

/// Who needs whom, as `ferro graph` has it; the versions kept beside have needs too.
struct Needs<'a> {
    graph: &'a Graph,
    down: Ways<'a>,
    /// What needs each: the versions in use, and all of them.
    up: Ways<'a>,
    all_up: Ways<'a>,
}

impl<'a> Needs<'a> {
    fn new(graph: &'a Graph) -> Needs<'a> {
        let all_up = graph.ways(true);
        let mut up = all_up.clone();
        for users in up.values_mut() {
            users.retain(|user| !graph.package(user).is_some_and(|p| p.beside));
        }
        Needs {
            graph,
            down: graph.ways(false),
            up,
            all_up,
        }
    }

    /// Those of these names, in all their versions, and all they need.
    fn chosen(&self, ids: &BTreeSet<String>) -> BTreeSet<&'a str> {
        let named = |id: &str| ids.contains(id.split(' ').next().unwrap_or(id));
        let all = self.graph.packages.iter().map(|p| p.id.as_str());
        let named: BTreeSet<&str> = all.filter(|id| named(id)).collect();
        let needed = named.iter().flat_map(|id| reach(id, &self.down));
        needed.chain(named.iter().copied()).collect()
    }

    /// Says of the package `id` why it is there.
    fn tell(&self, subject: &mut Subject, id: &str) {
        let checked = &mut subject.checked;
        checked.asked = self.graph.package(id).is_some_and(|p| p.explicit);
        let called = |ids: &Vec<&str>| -> Vec<String> {
            let packages = ids.iter().filter_map(|id| self.graph.package(id));
            packages.map(GraphPackage::called).collect()
        };
        // An old version counts when the one in use no longer needs it.
        let mut users = self.all_up.get(id).cloned().unwrap_or_default();
        let current = self.up.get(id).cloned().unwrap_or_default();
        users.retain(|user| match user.split_once(' ') {
            Some((of, _)) => !current.contains(&of),
            None => true,
        });
        checked.needed_by = called(&users);
        checked.needed_by.sort();
        if !checked.asked {
            let shortest = |up| self.graph.chains(id, up).first().map(called);
            let chain = shortest(&self.up).or_else(|| shortest(&self.all_up));
            checked.because = chain.unwrap_or_default();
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
                for (path, why) in self.brew_aside(&place) {
                    let prefix = Prefix::new(&path);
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
        for package in packages.iter_mut().filter(|p| p.source == Owner::Homebrew) {
            // The name alone would be FERRO's own.
            if self.db.installed(&package.name)?.is_some() {
                package.called = format!("homebrew/{}", package.name);
            }
        }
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
            .partition(|p| p.source == Owner::Ferro);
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
        let system = self.brew_system(&place, Some(&index), &today)?;
        let planner = Planner::new(&index, &system)?;
        for package in brewed.into_iter().filter(|p| p.other_homebrew.is_none()) {
            let name = &package.name;
            let pinned = place.prefix.installed(name).and_then(|here| here.pinned);
            let here = place.prefix.installed(name);
            let last = here.map(|here| brewlast::is_last(&index, &here, &today));
            package.held = if last.transpose()?.unwrap_or_default() {
                let newer = package.available.as_deref().unwrap_or_default();
                let compiled = match index.resolve(name)? {
                    Lookup::Formula(now) | Lookup::Renamed { formula: now, .. } => {
                        now.bottle.is_some()
                    }
                    _ => false,
                };
                let why = match compiled {
                    true => "needs what is not compiled for them",
                    false => "is not compiled for them",
                };
                Some(format!(
                    "it is the last one Homebrew compiled for Intel Macs, and {newer} {why}"
                ))
            } else if pinned.is_some() {
                Some(format!(
                    "it is pinned: `ferro unpin {}` first",
                    package.called
                ))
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
        let graph = graph::own_with(&installed, &kept);
        let needs = Needs::new(&graph);
        let here = |name: &str| installed.iter().chain(&kept).any(|p| p.name == name);
        let named: BTreeSet<String> = names.iter().filter(|n| here(n)).cloned().collect();
        unknown.retain(|name| !named.contains(*name));
        let chosen = needs.chosen(&named);
        let mut subjects = Vec::new();
        let in_use = installed.iter().map(|p| (p.name.clone(), p, false));
        let kept = kept.iter().map(|p| (graph::kept_id(p), p, true));
        for (id, package, beside) in in_use.chain(kept) {
            if names.is_empty() || chosen.contains(id.as_str()) {
                let mut subject = self.own_subject(package, beside)?;
                needs.tell(&mut subject, &id);
                subjects.push(subject);
            }
        }
        Ok(subjects)
    }

    fn own_subject(&self, package: &InstalledPackage, beside: bool) -> Result<Subject, Error> {
        let mut subject = Subject::new(&package.name, &package.version, Owner::Ferro, beside);
        subject.upstream.clone_from(&package.version);
        if package.registry != OFFICIAL_REGISTRY {
            subject.checked.reason = Some(NotChecked::Private);
            return Ok(subject);
        }
        let repository = package
            .formula
            .as_deref()
            .and_then(|text| ferro_formula::parse_kept(text, &package.name).ok())
            .and_then(|formula| formula.package.repository)
            .unwrap_or_default();
        let addresses = [repository.as_str(), &package.source_url];
        subject.projects = projects(&package.name, &addresses);
        subject.projects.extend(modules(&package.name, &addresses));
        if let Some(registry) = project::language(&package.name)
            && !subject.projects.iter().any(|p| p.ecosystem == registry)
        {
            subject.checked.not_asked.push(registry.to_owned());
        }
        if beside {
            subject.checked.held = Some(format!(
                "it is kept beside the one in use: `ferro uninstall {}@{}` removes it",
                package.name, package.version
            ));
        } else if let Some((found, newest)) = self.newest(package)?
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
        let kept = graph::kept(prefix, &installed);
        let casks = Self::casks_in(prefix);
        // The catalog says what a package needs when its receipt does not, and which
        // project each is the package of. It is downloaded for the second only: not for
        // those whose name is not told to the service.
        let mut index = self.brew_known()?;
        let (mut graph, mut named) =
            brew_links(prefix, index.as_ref(), &installed, &kept, &casks, names)?;
        let core = |package: &Installed| package.receipt.tap().as_deref() == Some("homebrew/core");
        let looked_up = {
            let ids = named.values().flatten().cloned().collect();
            let chosen = Needs::new(&graph).chosen(&ids);
            let wanted = |package: &Installed| {
                let id = format!("homebrew/{}", package.keg.name);
                let mut others = package.others.iter();
                chosen.contains(id.as_str())
                    || others.any(|v| chosen.contains(graph::beside(&id, v).as_str()))
            };
            let mut core = installed.iter().filter(|p| core(p));
            core.any(|package| names.is_empty() || wanted(package))
        };
        if looked_up {
            let current = self.brew_index()?;
            if index.is_none_or(|index| index.generated_at() != current.generated_at()) {
                (graph, named) =
                    brew_links(prefix, Some(&current), &installed, &kept, &casks, names)?;
            }
            index = Some(current);
        }
        unknown.retain(|name| !named.contains_key(*name));
        let needs = Needs::new(&graph);
        let chosen = needs.chosen(&named.into_values().flatten().collect());
        let wanted = |id: &str| names.is_empty() || chosen.contains(id);
        let mut subjects = Vec::new();
        for package in installed {
            let name = &package.keg.name;
            let id = format!("homebrew/{name}");
            let core = core(&package);
            let damaged = package.keg.receipt().is_none();
            let formula = match index.as_ref().filter(|_| core) {
                Some(index) => match index.resolve(name)? {
                    Lookup::Formula(formula) | Lookup::Renamed { formula, .. } => Some(formula),
                    _ => None,
                },
                None => None,
            };
            let others = package.others.iter();
            let others = others.map(|version| (graph::beside(&id, version), version, true));
            let in_use = std::iter::once((id.clone(), &package.keg.version, false));
            for (id, whole, beside) in in_use.chain(others) {
                if !wanted(&id) {
                    continue;
                }
                // No longer published: which project it is the package of was kept.
                let kept = match core && formula.is_none() {
                    true => self.brew_kept::<BrewFormula>(name, whole),
                    false => None,
                };
                let formula = formula.as_deref().or(kept.as_ref().map(|kept| &kept.entry));
                let mut subject = Subject::new(name, whole, Owner::Homebrew, beside);
                needs.tell(&mut subject, &id);
                subject.upstream = version::split(whole).0.to_owned();
                if beside {
                    subject.checked.held = Some(
                        "it is kept beside the one in use: `ferro brew cleanup` removes it"
                            .to_owned(),
                    );
                }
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
                if let Some(formula) = formula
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
                        Ordering::Greater if beside => {}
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
        for cask in casks {
            let id = format!("homebrew/cask/{}", cask.token);
            if !wanted(&id) {
                continue;
            }
            let version = cask.version.unwrap_or_default();
            let mut subject = Subject::new(&cask.token, &version, Owner::Application, false);
            needs.tell(&mut subject, &id);
            subject.checked.other_homebrew = other.map(|other| other.path.clone());
            subject.checked.reason = Some(NotChecked::Application);
            subjects.push(subject);
        }
        Ok(subjects)
    }
}

/// What is in this Homebrew with its links, and the ids of what is there under each of
/// `names`: a package and an application can have the same.
fn brew_links(
    prefix: &Prefix,
    index: Option<&Index>,
    installed: &[Installed],
    kept: &[Installed],
    casks: &[Cask],
    names: &[String],
) -> Result<(Graph, BTreeMap<String, Vec<String>>), Error> {
    let known = Names::new(prefix, index, installed, casks)?;
    let mut named = BTreeMap::new();
    for name in names {
        // The one of this tap, and no other of this name.
        if let Some((tap, short)) = full_name(name) {
            let package =
                |p: &Installed| p.keg.name == short && plan::other_tap(p).as_deref() == Some(&*tap);
            let cask = |c: &Cask| c.token == short && c.other_tap() == Some(&*tap);
            let mut ids = Vec::new();
            if installed.iter().any(package) {
                ids.push(format!("homebrew/{short}"));
            }
            if casks.iter().any(cask) {
                ids.push(format!("homebrew/cask/{short}"));
            }
            if !ids.is_empty() {
                named.insert(name.clone(), ids);
            }
            continue;
        }
        let short = name.strip_prefix("homebrew/").unwrap_or(name);
        let token = short.strip_prefix("cask/").unwrap_or(short);
        if !valid_name(token) {
            continue;
        }
        let mut ids = vec![known.cask(token)?];
        if token == short {
            ids.push(known.package(token)?);
        }
        ids.retain(|id| known.is_installed(id));
        if !ids.is_empty() {
            named.insert(name.clone(), ids);
        }
    }
    Ok((graph::homebrew(&known, installed, kept, casks)?, named))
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
    let branches = Branches::of(&entries);
    let (notices, vulnerabilities): (Vec<_>, Vec<_>) = Vulnerability::all(&entries)
        .into_iter()
        .partition(|one| one.entries.iter().all(|entry| entry.notice.is_some()));
    for one in notices {
        let case = Case::new(one.entries.clone(), branches);
        if case.judge(&installed).verdict == Verdict::Affected {
            checked.notices.push(one.notice());
        }
    }
    checked.known = vulnerabilities.len();
    if vulnerabilities.is_empty() {
        checked.reason = Some(if checked.unreadable > 0 {
            NotChecked::Unreadable
        } else {
            NotChecked::NothingOnProject
        });
        return checked;
    }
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
            sides: (because == Because::Not(Unknown::Disagreement)).then(|| case.sides(&installed)),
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
        finding.upgrade_is_said_to = finding.corrected_by_upgrade.is_none()
            && upgrade.as_deref().is_some_and(|upgrade| {
                let mut said = finding.said_fixed.iter();
                said.any(|fixed| version::compare(fixed, upgrade) != Ordering::Greater)
            });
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

    /// What it says of the package, when it is about no vulnerability.
    fn notice(&self) -> Notice {
        let id = self.id();
        let text = |of: fn(&Entry) -> &str| {
            let mut texts = self.entries.iter().map(|entry| of(entry));
            texts.find(|text| !text.is_empty()).unwrap_or_default()
        };
        Notice {
            kind: text(|entry| entry.notice.as_deref().unwrap_or_default()).to_owned(),
            summary: text(|entry| &entry.summary).to_owned(),
            url: format!("https://osv.dev/vulnerability/{id}"),
            id,
        }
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
        let (fixed, said_fixed) = case.fixed(version);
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
            said_fixed,
            corrected_by_upgrade: None,
            upgrade_is_said_to: false,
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
