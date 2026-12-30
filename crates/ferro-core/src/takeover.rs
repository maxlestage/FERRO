//! Taking over from Homebrew: what a machine has, the services of its packages, the
//! prefix FERRO can prepare when there is none, and Homebrew itself put aside.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ferro_brew::left::{self, Left};
use ferro_brew::plan::{self, Mode, Planner};
use ferro_brew::retire::{self, Finding};
use ferro_brew::service::{Manager, Registered, Service, State};
use ferro_brew::survey::{Fate, Reason};
use ferro_brew::{
    BrewError, BrewFormula, Index, Installed, Keg, Lookup, Prefix, Survey, caskroom, shellenv,
    survey,
};
use ferro_model::{InstalledPackage, PackageSpec, TransactionRecord};
use ferro_registry::OFFICIAL_REGISTRY;

use crate::brew::{holds_something, home, is_other, today};
use crate::brewaccess::NO_CATALOG;
use crate::graph::GraphPackage;
use crate::othertap::full_name;
use crate::{BrewDone, Error, Ferro, Place, Progress, Tree};

/// The packages of FERRO's own registry that Homebrew has under another name: FERRO's,
/// then Homebrew's. All the others that both have are called the same. A name in common
/// proves nothing: `task` is a program for lists of things to do at Homebrew.
pub(crate) const SAME: [(&str, &str); 8] = [
    ("delta", "git-delta"),
    ("protoc", "protobuf"),
    ("python3.12", "python@3.12"),
    ("python3.13", "python@3.13"),
    ("python3.14", "python@3.14"),
    ("python3.15", "python@3.15"),
    ("task", "go-task"),
    ("typos", "typos-cli"),
];

/// What FERRO finds of Homebrew on this machine.
#[derive(Debug)]
pub struct BrewStatus {
    pub place: Place,
    /// Whether Homebrew's own code is there.
    pub homebrew: bool,
    /// Whether FERRO replaced its command.
    pub retired: bool,
    pub survey: Survey,
}

/// A package that can run in the background.
#[derive(Clone, PartialEq, Debug)]
pub struct BrewService {
    pub name: String,
    pub version: String,
    pub state: State,
    /// Whether the system has it now, be it at rest.
    pub loaded: bool,
    /// Started at login.
    pub registered: Option<Registered>,
    /// The file that describes it in the package, when it has one.
    pub file: Option<PathBuf>,
    /// It starts at given times.
    pub timed: bool,
    /// It has to be started by root.
    pub root: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ServiceAction {
    Start,
    /// Now, and not at the next login.
    Run,
    Restart,
    Stop,
    /// Now: one that is started at login is again at the next one.
    Kill,
}

/// What prepares the place every compiled package of Homebrew works in.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Setup {
    pub prefix: PathBuf,
    /// To run as root, once; empty when the place is ready.
    pub command: Vec<String>,
    /// Packages FERRO has in its own directory, which move there.
    pub moving: Vec<String>,
    /// Applications whose commands and records are there too, and move with them.
    pub casks: Vec<String>,
    /// Services that run from there: they stop.
    pub services: Vec<String>,
    /// Services that are started from there, or are to be at their time: they stop.
    pub staying: Vec<PathBuf>,
}

/// What came of moving to another place.
#[derive(Debug, Default)]
pub struct Moved {
    pub packages: Vec<BrewDone>,
    pub casks: Vec<String>,
    /// What could not move, and why.
    pub left: Vec<String>,
}

/// The packages of `prefix` that run in the background, now or at a time.
fn running(prefix: &Prefix) -> Vec<String> {
    let manager = Manager::for_system(prefix, &home());
    let here = prefix.names();
    let mut names: Vec<String> = manager
        .registered()
        .into_iter()
        .map(|r| r.formula)
        .collect();
    names.dedup();
    names.retain(|name| here.contains(name) && !manager.is_elsewhere(name));
    names
}

/// The settings of the packages of `prefix` that their user changed, and what they keep.
fn staying(prefix: &Prefix) -> Vec<PathBuf> {
    let entries = |directory: PathBuf| {
        let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
        let mut paths: Vec<PathBuf> = entries.map(|entry| entry.path()).collect();
        paths.sort();
        paths
    };
    // Whether there is a file in it that `ours` does not know.
    fn has(path: &Path, ours: &dyn Fn(&Path) -> bool) -> bool {
        let Ok(meta) = path.symlink_metadata() else {
            return false;
        };
        if !meta.is_dir() {
            return meta.is_file() && !ours(path);
        }
        let entries = std::fs::read_dir(path).into_iter().flatten().flatten();
        entries.into_iter().any(|entry| has(&entry.path(), ours))
    }
    let etc = prefix.root().join("etc");
    let packages = prefix.all();
    let as_given = |path: &Path| {
        let Ok(within) = path.strip_prefix(&etc) else {
            return false;
        };
        let content = std::fs::read(path).ok();
        packages.iter().any(|package| {
            let given = package.keg.path.join(".bottle/etc").join(within);
            std::fs::read(given).is_ok_and(|given| Some(&given) == content.as_ref())
        })
    };
    let settings = entries(etc.clone());
    let settings = settings.into_iter().filter(|path| has(path, &as_given));
    let kept = entries(prefix.root().join("var"));
    let kept = kept.into_iter().filter(|path| {
        let name = path.file_name().unwrap_or_default();
        !["cache", "homebrew", "log", "run", "tmp"]
            .iter()
            .any(|own| name == *own)
            && has(path, &|_| false)
    });
    settings.chain(kept).collect()
}

/// The name of a package asked for from Homebrew: `homebrew/jq`, `homebrew/core/jq`.
fn forced(text: &str) -> Option<&str> {
    let name = text.strip_prefix("homebrew/")?;
    Some(name.strip_prefix("core/").unwrap_or(name))
}

fn alone(text: &str, name: String, others: Vec<String>) -> Result<Option<String>, Error> {
    if others.is_empty() {
        return Ok(Some(name));
    }
    let others = others.join("` or `");
    let why = format!("`{text}` can be `{name}`, of FERRO, or `{others}`: say which, by that name");
    Err(ferro_brew::BrewError::Refused(why).into())
}

/// Whether this line of the history is about a package or an application of Homebrew.
fn is_of_homebrew(record: &TransactionRecord) -> bool {
    record.action.starts_with("brew-")
}

/// Why a package of Homebrew is there.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BrewWhy {
    pub needed_by: Vec<String>,
    pub chains: Vec<Vec<String>>,
}

/// The files of the shells of the user that name something in Homebrew's own code.
fn of_its_code(home: &Path) -> Vec<PathBuf> {
    let files = [
        ".zshenv",
        ".zprofile",
        ".zshrc",
        ".profile",
        ".bash_profile",
        ".bashrc",
        ".config/fish/config.fish",
    ];
    let files = files.iter().map(|file| home.join(file));
    let names_it = |file: &PathBuf| {
        let text = std::fs::read(file).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let mut lines = text.lines().map(str::trim_start);
        lines.any(|line| !line.starts_with('#') && line.contains("Library/Homebrew/"))
    };
    files.filter(names_it).collect()
}

impl Ferro {
    pub fn brew_status(&self) -> Result<BrewStatus, Error> {
        let place = self.brew_place()?;
        let index = self.brew_known()?;
        let homebrew = place.as_homebrew();
        let mut survey = survey::survey(&homebrew, index.as_ref(), &today())?;
        for formula in &mut survey.formulas {
            if let Fate::Held {
                reason: Reason::Tap { tap },
            } = &formula.fate
                && self.brew_tap_is_followed(tap)
            {
                formula.fate = Fate::Followed;
            }
        }
        Ok(BrewStatus {
            homebrew: homebrew.repository.is_some(),
            retired: shellenv::is_shim(&place.prefix.root().join("bin/brew")),
            survey,
            place,
        })
    }

    // ----- Which packages are Homebrew's -------------------------------------------------

    /// Whether FERRO takes care of the packages of Homebrew here: `ferro upgrade`,
    /// `ferro list` and the like are about them too. It does once it installed one, or
    /// was asked to.
    pub fn brew_adopted(&self) -> Result<bool, Error> {
        if !self.brew_enabled() {
            return Ok(false);
        }
        let place = self.brew_place()?;
        Ok(!self.config.homebrew.prefix.is_empty()
            || (place.is_private(&self.paths.root)
                && (!place.prefix.names().is_empty() || !self.cask_list()?.is_empty())))
    }

    /// Takes care of the packages of Homebrew where they are.
    pub fn brew_adopt(&mut self) -> Result<Place, Error> {
        let place = self.brew_place()?;
        if !place.is_private(&self.paths.root) {
            let root = place.prefix.root().display().to_string();
            self.set_config("homebrew.prefix", &root)?;
        }
        Ok(place)
    }

    /// The name of `text` in Homebrew's catalog, when that is where to install it
    /// from: it says so (`homebrew/jq`), Homebrew's is installed already (it may be under
    /// another name there), or FERRO's registries do not have it. A Homebrew FERRO does
    /// not take care of is left alone: what it installed takes no name of FERRO's.
    pub fn brew_takes(&self, text: &str) -> Result<Option<String>, Error> {
        if text.starts_with("homebrew/cask/") {
            return Ok(Some(text.to_owned()));
        }
        if let Some(name) = forced(text) {
            return Ok(Some(name.to_owned()));
        }
        if self.brew_enabled()
            && let Some(name) = self.brew_named(text)?
        {
            return Ok(Some(name));
        }
        if !self.brew_enabled() || text.contains('/') || text.ends_with(".toml") {
            return Ok(None);
        }
        // `python@3.14` is the name of a line, which FERRO's own registry may have too.
        let line = ferro_model::PackageSpec::parse(text).ok();
        let line = line.and_then(|spec| self.registries.line_of(&spec));
        // The one of Homebrew that has this very name is meant when it is here.
        if line.is_some()
            && self.brew_adopted()?
            && let Some(theirs) = self.brew_installed(text)?
        {
            return Ok(Some(theirs.keg.name));
        }
        let text = line.as_ref().map_or(text, |line| line.name.as_str());
        let ours = match ferro_model::PackageSpec::parse(text) {
            Ok(spec) => self.registries.find(&spec).is_ok() || self.is_withdrawn(&spec)?,
            Err(_) => false,
        };
        let base = text.split('@').next().unwrap_or(text);
        // FERRO's own `node` is installed: `node@22` is one of its versions if it has
        // it, else the package of Homebrew that has this name.
        if self.db.installed(base)?.is_some() && (ours || base == text) {
            return Ok(None);
        }
        let spec = ferro_model::PackageSpec::parse(text).ok();
        let found = spec
            .as_ref()
            .and_then(|spec| self.registries.find(spec).ok());
        // What FERRO's registries withdrew is refused, not taken from Homebrew instead.
        let ours = found.is_some()
            || match &spec {
                Some(spec) => self.is_withdrawn(spec)?,
                None => false,
            };
        if ours && !self.brew_adopted()? {
            return Ok(None);
        }
        // The official one, offered or withdrawn.
        if ours
            && found.is_none_or(|found| found.registry == OFFICIAL_REGISTRY)
            && let Some((_, theirs)) = SAME.iter().find(|(ours, _)| *ours == text)
        {
            return Ok(self.brew_installed(theirs)?.map(|p| p.keg.name));
        }
        if self.brew_owns(text)?.is_some() {
            return Ok(Some(text.to_owned()));
        }
        if ours || !ferro_brew::valid_name(text) {
            return Ok(None);
        }
        Ok(match self.brew_index()?.resolve(text)? {
            Lookup::Unknown if !self.cask_has(text)? => {
                // Gone since, it may be the last one compiled for Intel Macs that is meant.
                let last = self.brew_index()?.last_of(text, &today())?;
                match last {
                    Some(_) => Some(text.to_owned()),
                    None => self.brew_tap_has(text)?,
                }
            }
            _ => Some(text.to_owned()),
        })
    }

    /// The name of an installed package of Homebrew called `text`, when FERRO has none
    /// of its own.
    pub fn brew_owns(&self, text: &str) -> Result<Option<String>, Error> {
        if self.brew_enabled()
            && let Some(name) = self.brew_called(text)?
        {
            // Not an application.
            return Ok(Some(name).filter(|name| !name.contains('/')));
        }
        let (name, forced) = match forced(text) {
            Some(name) => (name, true),
            None => (text, false),
        };
        if !self.brew_enabled() || !ferro_brew::valid_name(name) {
            return Ok(None);
        }
        if !forced && self.db.installed(name)?.is_some() {
            return Ok(None);
        }
        if let Some(package) = self.brew_installed(name)? {
            return Ok(Some(package.keg.name));
        }
        // The same program under Homebrew's name for it, as `ferro install` takes it.
        let same = SAME.iter().find(|(ours, _)| !forced && *ours == name);
        let Some((_, theirs)) = same.filter(|_| self.brew_adopted().unwrap_or_default()) else {
            return Ok(None);
        };
        Ok(self.brew_installed(theirs)?.map(|p| p.keg.name))
    }

    /// FERRO's own package that `text` is Homebrew's name of: `python3.14` for `python@3.14`,
    /// when it is installed. What has this very name, or is this version of `python`, is meant
    /// first: `None`, as for any other name.
    pub fn own_called(&self, text: &str) -> Result<Option<String>, Error> {
        let Some((spec, name)) = self.own_line(text) else {
            return Ok(None);
        };
        let (active, mut kept) = self.versions(&name)?;
        kept.extend(active);
        if !kept.iter().any(|p| p.registry == OFFICIAL_REGISTRY) {
            return Ok(None);
        }
        let another = spec.registry.is_none()
            && (self.has_version(text, &spec)?
                || (self.brew_adopted()? && self.brew_is_here(text)?));
        Ok((!another).then_some(name))
    }

    /// Whether what has the name before the `@` is this very version, or that of this line in
    /// another registry than FERRO's own.
    fn has_version(&self, text: &str, spec: &PackageSpec) -> Result<bool, Error> {
        let (active, kept) = self.versions(spec.name.as_str())?;
        let version = text.split_once('@').map_or("", |(_, version)| version);
        let meant = |p: &InstalledPackage| {
            let line = ferro_model::parse_version(&p.version);
            let line = line.is_ok_and(|v| spec.version.is_some_and(|wanted| wanted.matches(&v)));
            p.version == version || (p.registry != OFFICIAL_REGISTRY && line)
        };
        Ok(active.iter().chain(&kept).any(meant))
    }

    /// The same where another package than the one that is meant would be a harm, or a false
    /// answer. A name that is also that of something else, here or in the history, is refused:
    /// so the same words said again are never about another package.
    pub fn own_alone(&self, text: &str) -> Result<Option<String>, Error> {
        let Some((spec, name)) = self.own_line(text) else {
            return Ok(None);
        };
        let (active, mut kept) = self.versions(&name)?;
        kept.extend(active);
        if !kept.iter().any(|p| p.registry == OFFICIAL_REGISTRY) {
            return Ok(None);
        }
        let mut others = Vec::new();
        if spec.registry.is_none() {
            if self.has_version(text, &spec)? {
                others.push(spec.name.to_string());
            }
            others.extend(self.brew_was_here(text, &spec)?);
        }
        alone(text, name, others)
    }

    /// The same for what is undone, which may not be installed any more.
    pub fn own_undone(&self, text: &str) -> Result<Option<String>, Error> {
        let Some((spec, name)) = self.own_line(text) else {
            return Ok(None);
        };
        let Some(last) = self.last_undoable(Some(&name))? else {
            return Ok(None);
        };
        let ours = self.db.snapshot(last.id)?;
        if ours.is_none_or(|s| s.package.registry != OFFICIAL_REGISTRY) {
            return Ok(None);
        }
        let another = match spec.registry {
            None => self.brew_was_here(text, &spec)?,
            Some(_) => None,
        };
        alone(text, name, another.into_iter().collect())
    }

    /// What `python@3.14` asks for, and the name it would have among FERRO's own packages.
    fn own_line(&self, text: &str) -> Option<(PackageSpec, String)> {
        let spec = PackageSpec::parse(text).ok()?;
        let version = spec.version.filter(|v| !v.has_rest())?;
        let line = match (version.minor, version.patch) {
            (Some(minor), None) => format!("{}.{minor}", version.major),
            // `k6` is not the 6 of a `k` nobody has.
            (None, _) if self.has_formula(spec.name.as_str()) => version.major.to_string(),
            _ => return None,
        };
        let name = format!("{}{line}", spec.name);
        let ours = (spec.registry.as_deref()).is_none_or(|registry| registry == OFFICIAL_REGISTRY);
        ours.then_some((spec, name))
    }

    fn has_formula(&self, name: &str) -> bool {
        let mut formulas = self.registries.formulas();
        formulas.any(|(_, formula)| formula.package.name == name)
    }

    /// Whether a package or an application of Homebrew that is installed has this name.
    fn brew_is_here(&self, text: &str) -> Result<bool, Error> {
        Ok(self.brew_enabled()
            && (self.brew_installed(text)?.is_some() || self.cask_installed(text)?.is_some()))
    }

    /// What this name is, or was, at Homebrew, when it has been here: installed, by any
    /// Homebrew, or in the history.
    fn brew_was_here(&self, text: &str, spec: &PackageSpec) -> Result<Option<String>, Error> {
        if self.brew_is_here(text)? {
            return Ok(Some(format!("homebrew/{text}")));
        }
        // The history has the name of the package, and `node` can be another one of `node`.
        let index = match self.brew_enabled() {
            true => self.brew_known()?,
            false => None,
        };
        let known = match &index {
            Some(index) => match index.resolve(text)? {
                Lookup::Formula(formula) | Lookup::Renamed { formula, .. } => Some(formula.name),
                Lookup::Cask(name) => Some(name),
                Lookup::Unknown => None,
            },
            // Without the catalog, it is not known whether it is.
            None => Some(spec.name.to_string()),
        };
        for record in self.db.history(u32::MAX)? {
            let named = record.package == text || Some(&record.package) == known.as_ref();
            if named && is_of_homebrew(&record) {
                return Ok(Some(format!("homebrew/{}", record.package)));
            }
        }
        Ok(None)
    }

    /// What to say when `name`, of Homebrew, is about to be installed beside the same
    /// program of FERRO's registry.
    pub(crate) fn brew_twin(&self, name: &str) -> Result<Option<String>, Error> {
        let Some((ours, _)) = SAME.iter().find(|(_, theirs)| *theirs == name) else {
            return Ok(None);
        };
        let installed = self.db.installed(ours)?;
        Ok(installed
            .filter(|package| package.registry == OFFICIAL_REGISTRY)
            .map(|package| {
                format!(
                    "{name} is the same program as {ours} {}, which FERRO already installed from \
                     its own registry: there will be two",
                    package.version
                )
            }))
    }

    /// The package of FERRO's own registry that is the same program as `name`, of Homebrew,
    /// when it has it for this system and it is not installed yet.
    fn ours_for(&self, name: &str) -> Option<(String, String)> {
        let same = SAME.iter().find(|(_, theirs)| *theirs == name);
        let ours = match same {
            Some((ours, _)) => ours,
            // Another program has this name there.
            None if SAME.iter().any(|(ours, _)| *ours == name) => return None,
            None => name,
        };
        let spec = format!("{OFFICIAL_REGISTRY}/{ours}");
        let spec = ferro_model::PackageSpec::parse(&spec).ok()?;
        let formula = self.registries.find(&spec).ok()?.formula;
        let platform = ferro_platform::current_platform().ok()?;
        let new = matches!(self.db.installed(ours), Ok(None));
        (new && formula.binary_for(platform).is_some())
            .then(|| (ours.to_owned(), formula.package.version.clone()))
    }

    /// Which of these packages of Homebrew FERRO has in its own registry, and how to
    /// install them from there.
    pub(crate) fn ours_instead(&self, names: &[String]) -> Option<String> {
        let ours: Vec<_> = names.iter().filter_map(|n| self.ours_for(n)).collect();
        let join = |how: &dyn Fn(&(String, String)) -> String, by: &str| {
            ours.iter().map(how).collect::<Vec<_>>().join(by)
        };
        (!ours.is_empty()).then(|| {
            format!(
                "FERRO has its own {}: `ferro install {}`",
                join(&|(name, version)| format!("{name} {version}"), ", "),
                join(&|(name, _)| format!("{OFFICIAL_REGISTRY}/{name}"), " ")
            )
        })
    }

    /// `error`, of a plan for `names`, with what FERRO has instead when Homebrew has
    /// nothing that can be installed here.
    pub(crate) fn brew_or_ours(
        &self,
        mut error: BrewError,
        planner: &Planner<'_>,
        names: &[String],
        mode: Mode,
    ) -> BrewError {
        // Homebrew does not have it any more, and may have compiled it for Intel Macs before.
        let gone = match &error {
            BrewError::Missing {
                name,
                needed_by: None,
            }
            | BrewError::Gone { name, .. } => Some(name.clone()),
            _ => None,
        };
        if gone.is_none() && !planner.is_impossible(&error) {
            return error;
        }
        let stuck = |name: &&String| planner.is_stuck(name).unwrap_or(false);
        let stuck: Vec<String> = names.iter().filter(stuck).cloned().collect();
        // That FERRO has one of them says nothing of the others.
        let (ours, rest): (Vec<String>, Vec<String>) = (names.iter().cloned())
            .partition(|name| stuck.contains(name) && self.ours_for(name).is_some());
        let last = match planner.takes_last() || rest.is_empty() {
            true => None,
            false => self.brew_last_instead(&rest, mode),
        };
        let instead: Vec<String> = self.ours_instead(&ours).into_iter().chain(last).collect();
        if let Some(name) = gone {
            let void = planner.is_void();
            if instead.is_empty() || !planner.had(&name) {
                return match error {
                    BrewError::Gone { name, version } if void => {
                        BrewError::Refused(format!("{name} {version} stays as it is: {NO_CATALOG}"))
                    }
                    _ if void => BrewError::Catalog(NO_CATALOG.to_owned()),
                    error => error,
                };
            }
            let why = if void {
                NO_CATALOG
            } else {
                "Homebrew no longer has it"
            };
            error = BrewError::Unavailable {
                name,
                reason: why.to_owned(),
            };
        }
        if let BrewError::Unavailable { reason, .. } | BrewError::Dependency { reason, .. } =
            &mut error
        {
            for instead in instead {
                *reason = format!("{reason}. {instead}");
            }
        }
        error
    }

    // ----- Services ----------------------------------------------------------------------

    /// The service of the version of a package that is installed, and what to say of where
    /// its description is from, when it is not from the catalog of today.
    pub(crate) fn brew_service_of(
        &self,
        place: &Place,
        index: Option<&Index>,
        keg: &Keg,
    ) -> Result<Option<(Service, Option<String>)>, Error> {
        // The catalog has the service of another package.
        if is_other(&place.prefix, &keg.name) {
            let told = self.brew_tap_told(keg);
            let of = |f| Service::read(&f, &place.prefix, &home(), place.tag.is_linux());
            return Ok(told.and_then(of).map(|service| (service, None)));
        }
        let Some((formula, from)) = self.brew_described_or_near(index, keg)? else {
            return Ok(None);
        };
        let service = Service::read(&formula, &place.prefix, &home(), place.tag.is_linux());
        let from = from.map(|from| format!("{}: its service is {from}", keg.name));
        Ok(service.map(|service| (service, from)))
    }

    /// The installed packages of Homebrew that run in the background.
    pub fn brew_services(&self) -> Result<Vec<BrewService>, Error> {
        let place = self.brew_place()?;
        let manager = Manager::for_system(&place.prefix, &home());
        let registered = manager.registered();
        let index = self.brew_known().ok().flatten();
        let mut services = Vec::new();
        for package in place.prefix.all() {
            let service = self.brew_service_of(&place, index.as_ref(), &package.keg)?;
            let service = service.map(|(service, _)| service);
            let name = package.keg.name;
            let known = registered.iter().find(|r| r.formula == name);
            if service.is_none() && known.is_none() {
                continue;
            }
            let (state, loaded) = manager.state_and_loaded(&name);
            services.push(BrewService {
                state,
                loaded,
                version: package.keg.version,
                registered: known.cloned(),
                file: manager.file_in(&place.prefix, &name),
                timed: service.as_ref().is_some_and(Service::is_timed),
                root: service.as_ref().is_some_and(Service::require_root),
                name,
            });
        }
        Ok(services)
    }

    /// Starts, restarts or stops the service of a package; returns what there is to
    /// say about it.
    pub fn brew_service(
        &mut self,
        name: &str,
        action: ServiceAction,
    ) -> Result<Option<Vec<String>>, Error> {
        let stops = matches!(action, ServiceAction::Stop | ServiceAction::Kill);
        if !stops {
            self.lock()?;
        }
        let place = self.brew_place()?;
        let manager = Manager::for_system(&place.prefix, &home());
        let installed = match self.brew_need(name) {
            // One that is gone may still have its service.
            Err(_) if stops && manager.registered().iter().any(|r| r.formula == name) => {
                return Ok(match action {
                    ServiceAction::Kill => manager.kill(name)?,
                    _ => manager.stop(name)?,
                }
                .then(Vec::new));
            }
            installed => installed?,
        };
        let keg = &installed.keg;
        if stops {
            let was_there = match action {
                ServiceAction::Kill => manager.kill(&keg.name)?,
                _ => manager.stop(&keg.name)?,
            };
            return Ok(was_there.then(Vec::new));
        }
        if let Some(reason) = self.brew_service_refusal() {
            return Err(crate::services::refused(&keg.name, &reason));
        }
        let index = self.brew_known().ok().flatten();
        let service = self.brew_service_of(&place, index.as_ref(), keg)?;
        let Some((service, from)) = service else {
            let described = self.brew_described_or_near(index.as_ref(), keg)?;
            return Err(BrewError::Service(match plan::is_another(&installed) {
                true => format!(
                    "{}: {}: FERRO does not know its service",
                    keg.name,
                    plan::why_other(&installed)
                ),
                false if described.is_none() => format!(
                    "{}: nothing is kept of what Homebrew said of {}, and its catalog of today \
                     does not have it: FERRO does not know whether it has a service",
                    keg.name, keg.version
                ),
                false => format!("{} does not run in the background", keg.name),
            })
            .into());
        };
        let mut messages: Vec<String> = from.into_iter().collect();
        messages.extend(match action {
            ServiceAction::Start => manager.start(&service, keg)?,
            ServiceAction::Run => manager.run(&service, keg)?,
            _ => manager.restart(&service, keg)?,
        });
        Ok(Some(messages))
    }

    /// Stops the services of packages that are gone, and no longer starts them at login.
    /// Returns their names, and those that only root can take away, with why.
    pub fn brew_services_cleanup(&mut self) -> Result<(Vec<String>, Vec<Error>), Error> {
        self.lock()?;
        let place = self.brew_place()?;
        let here = place.prefix.names();
        let manager = Manager::for_system(&place.prefix, &home());
        let mut gone: Vec<String> = manager
            .registered()
            .into_iter()
            .map(|r| r.formula)
            .collect();
        gone.dedup();
        // One that was renamed is here under its new name. Another Homebrew has its own.
        gone.retain(|name| {
            !here.contains(&place.prefix.current_name(name.clone())) && !manager.is_elsewhere(name)
        });
        let (mut stopped, mut left) = (Vec::new(), Vec::new());
        for name in gone {
            match manager.stop(&name) {
                Ok(_) => stopped.push(name),
                Err(error) => left.push(error.into()),
            }
        }
        Ok((stopped, left))
    }

    // ----- A place for the packages ------------------------------------------------------

    /// What it takes to install where every compiled package of Homebrew works. `None`
    /// when the packages are there already.
    pub fn brew_setup(&self) -> Result<Option<Setup>, Error> {
        let place = self.brew_place()?;
        let default = PathBuf::from(place.tag.default_prefix());
        if place.prefix.root() != default {
            // What is in a place that was chosen would be left, and nothing would say it.
            self.brew_movable(&place)?;
        }
        let from = self.brew_moves_from(place.clone());
        if place.prefix.root() == default && from.prefix.root() == default {
            return Ok(None);
        }
        self.brew_movable(&from)?;
        let prefix = Prefix::new(&default);
        let shared = default == Path::new("/usr/local");
        let ready = default.is_dir()
            && (!shared || prefix.cellar().is_dir())
            && ferro_brew::discover::unwritable(&prefix).is_empty();
        let user = std::env::var("USER").unwrap_or_else(|_| "\"$(id -un)\"".to_owned());
        let mut command: Vec<String> = Vec::new();
        if !ready {
            command.extend(["sudo", "install", "-d", "-o"].map(str::to_owned));
            command.push(user);
            if !place.tag.is_linux() {
                command.extend(["-g", "admin"].map(str::to_owned));
            }
            command.extend(["-m", "755"].map(str::to_owned));
            let directory = |name: &str| default.join(name).display().to_string();
            if shared {
                command.extend(Prefix::directories().map(directory));
            } else {
                command.push(default.display().to_string());
            }
        }
        Ok(Some(Setup {
            prefix: default,
            command,
            casks: (Self::casks_in(&from.prefix).into_iter())
                .map(|cask| cask.token)
                .collect(),
            services: running(&from.prefix),
            staying: staying(&from.prefix),
            moving: from.prefix.names(),
        }))
    }

    /// Where there is something to move from: FERRO's own directory, also when a move that was
    /// stopped left something in it; `place`, the one in use, otherwise.
    fn brew_moves_from(&self, place: Place) -> Place {
        let own = Prefix::new(&self.paths.root);
        if place.is_private(&self.paths.root) || !holds_something(&own) {
            return place;
        }
        Place {
            prefix: own,
            homebrew: None,
            passed_over: Vec::new(),
            ..place
        }
    }

    /// The packages that `names` and the applications `casks` bring here and that work only in
    /// the default place of Homebrew, when it is not the one in use and can be: what is not in
    /// the catalog is left out, and so is all of it when the user chose a place.
    pub fn brew_out_of_place(
        &self,
        names: &[String],
        casks: &[String],
    ) -> Result<Vec<String>, Error> {
        let place = self.brew_place()?;
        if place.prefix.is_default(&place.tag)
            || !self.config.homebrew.prefix.is_empty()
            || self.brew_movable(&place).is_err()
        {
            return Ok(Vec::new());
        }
        let index = self.brew_index()?;
        let mut wanted = Vec::new();
        for name in names {
            if full_name(name).is_some() {
                let theirs = self.brew_tap_package(name)?;
                for need in theirs.into_iter().flat_map(|(_, p)| p.formula.dependencies) {
                    // Those of its own tap work anywhere.
                    if let Lookup::Formula(formula) | Lookup::Renamed { formula, .. } =
                        index.resolve(&need)?
                    {
                        wanted.push(formula.name);
                    }
                }
                continue;
            }
            let name = self.brew_short(name)?;
            if let Lookup::Formula(formula) | Lookup::Renamed { formula, .. } =
                index.resolve(&name)?
            {
                wanted.push(formula.name);
            }
        }
        for cask in casks {
            if let Ok(cask) = Self::cask_entry(&index, cask) {
                wanted.extend(cask.depends_on.formulas);
            }
        }
        let here = |formula: &BrewFormula| place.prefix.installed(&formula.name).is_some();
        let all = index.closure_but(&wanted, here)?;
        let all = all.iter().filter(|formula| !here(formula));
        let out = all.filter(|formula| plan::is_out_of_place(formula, &place.prefix, &place.tag));
        Ok(out.map(|formula| formula.name.clone()).collect())
    }

    /// Only what FERRO has in its own directory moves: a Homebrew keeps its packages.
    fn brew_movable(&self, place: &Place) -> Result<(), Error> {
        if place.is_private(&self.paths.root) || !holds_something(&place.prefix) {
            return Ok(());
        }
        Err(BrewError::Refused(format!(
            "the packages are in {}, which is not FERRO's own directory: they do not move",
            place.prefix.root().display()
        ))
        .into())
    }

    /// Uses `prefix` from now on, with the packages FERRO had in its own directory:
    /// installed there first, then removed here. The applications follow. Stopped before the
    /// end, it goes on when it is asked again: only what is there leaves from here.
    pub fn brew_move(
        &mut self,
        prefix: &Path,
        progress: &mut dyn Progress,
    ) -> Result<Moved, Error> {
        self.lock()?;
        self.brew_put_right()?;
        let place = self.brew_place()?;
        if place.prefix.root() != prefix {
            self.brew_movable(&place)?;
        }
        let before = self.brew_moves_from(place);
        self.brew_movable(&before)?;
        let packages = before.prefix.all();
        // Written once all is there: until then, what is here is what is used.
        let there = prefix.display().to_string();
        let previous = std::mem::replace(&mut self.config.homebrew.prefix, there.clone());
        let installed = self.brew_install_as(&packages, progress);
        self.config.homebrew.prefix = previous;
        let mut moved = Moved {
            packages: installed?,
            ..Moved::default()
        };
        self.set_config("homebrew.prefix", &there)?;
        let after = self.brew_place()?;
        // Before they go from here, where it is said that they are.
        for package in packages.iter().filter(|p| p.pinned.is_some()) {
            if self.brew_installed(&package.keg.name)?.is_some() {
                self.brew_pin(&package.keg.name, true)?;
            }
        }
        let alone = (self.brew_settle(&before)?, self.brew_alone(&after)?);
        let manager = Manager::for_system(&before.prefix, &home());
        for package in &packages {
            let name = &package.keg.name;
            if self.brew_installed(name)?.is_none() {
                let root = before.prefix.root().display();
                moved
                    .left
                    .push(format!("{name} is still in {root}: it is not in {there}"));
                continue;
            }
            // It is in its new place: what cannot go from here is only in the way.
            // The service may be the one of another place, which goes on.
            let stopped = match manager.is_elsewhere(name) {
                true => Ok(()),
                false => manager.stop(name).map(drop),
            };
            let gone = stopped.and_then(|()| ferro_brew::pour::remove(&before.prefix, name));
            if let Err(error) = gone {
                let root = before.prefix.root().display();
                moved
                    .left
                    .push(format!("{name} is still in {root} too: {error}"));
            }
        }
        for cask in Self::casks_in(&before.prefix) {
            match caskroom::relocate(&before.prefix, &after.prefix, &cask.token) {
                Ok(in_the_way) => {
                    let said = in_the_way.iter().map(|path| {
                        format!("{} is not of {}: it stays", path.display(), cask.token)
                    });
                    moved.left.extend(said);
                    moved.casks.push(cask.token);
                }
                Err(error) => moved.left.push(format!("{}: {error}", cask.token)),
            }
        }
        drop(alone);
        Ok(moved)
    }

    fn brew_install_as(
        &mut self,
        packages: &[Installed],
        progress: &mut dyn Progress,
    ) -> Result<Vec<BrewDone>, Error> {
        // Each from its own source, those that were not asked for too: an application may need
        // them.
        let there = self.brew_place()?.prefix;
        // By the name the catalog has for it now.
        let index = self.brew_index()?;
        let now = |package: &Installed| {
            let name = &package.keg.name;
            match index.resolve(name) {
                Ok(Lookup::Renamed { formula, .. }) if !plan::is_another(package) => formula.name,
                _ => name.clone(),
            }
        };
        let mut names: Vec<String> = Vec::new();
        for package in packages {
            let (name, version) = (&package.keg.name, &package.keg.version);
            let here = there.installed(name);
            match here.filter(|here| package.pinned.is_some() && !here.halfway) {
                None => names.push(package.full_name()),
                // It has arrived, and is not brought up to date.
                Some(here) if here.keg.version == *version => {
                    self.brew_pin(name, true)?;
                }
                Some(here) => {
                    return Err(BrewError::Refused(format!(
                        "{name} is pinned at {version}, and {} has {name} {}: remove the one that \
                         you do not want first",
                        there.root().display(),
                        here.keg.version
                    ))
                    .into());
                }
            }
        }
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let whole = packages.iter().filter(|package| !package.halfway);
        self.brew_moving = whole.map(|p| (now(p), p.linked)).collect();
        let plan = self.brew_plan(&names, Mode::Install);
        self.brew_moving.clear();
        let mut plan = plan?;
        for package in packages.iter().filter(|p| p.pinned.is_some()) {
            let (name, version) = (now(package), &package.keg.version);
            let mut steps = plan.steps.iter().map(|step| &step.formula);
            if steps.any(|formula| formula.name == name && formula.version != *version) {
                return Err(BrewError::Refused(format!(
                    "{name} is pinned at {version}, which is no longer published: \
                     `ferro unpin {name}` lets its current version take its place there"
                ))
                .into());
            }
        }
        // They are named, and are there for others all the same: in the plan, so that an
        // installation that stops does not leave them otherwise.
        let asked = packages.iter().filter(|p| p.receipt.on_request());
        let asked: HashSet<String> = asked.map(now).collect();
        for step in &mut plan.steps {
            let name = &step.formula.name;
            let here = there.installed(name);
            step.on_request &= asked.contains(name) || here.is_some_and(|h| h.receipt.on_request());
        }
        plan.to_keep.retain(|name| asked.contains(name));
        self.brew_install(&plan, false, progress)
    }

    // ----- Homebrew itself ---------------------------------------------------------------

    /// What is worth knowing before [`Ferro::brew_retire`].
    pub fn brew_check_retire(&self) -> Result<Vec<Finding>, Error> {
        let mut findings = retire::check(&self.brew_place()?.as_homebrew())?;
        let files = of_its_code(&crate::brew::home());
        if !files.is_empty() {
            let what = "these files of your shell load something of Homebrew's own code, which \
                        they will not find any more. When it is what says which package has a \
                        command, put in its place: eval \"$(brew command-not-found-init)\" \
                        (fish: brew command-not-found-init fish | source)";
            findings.push(Finding {
                blocking: false,
                message: what.to_owned(),
                paths: files,
            });
        }
        Ok(findings)
    }

    /// What nobody updates once Homebrew is aside.
    pub fn brew_left_behind(&self) -> Result<Vec<Left>, Error> {
        let brew = self.brew_place()?.as_homebrew();
        // Without the catalog, what the receipts say is still told.
        let index = self.brew_known().ok().flatten();
        let follows = |tap: &str| self.brew_tap_is_followed(tap);
        Ok(left::left(&brew, index.as_ref(), &today(), &follows)?)
    }

    /// Puts Homebrew's own code aside; its command then calls FERRO. The packages stay
    /// where they are.
    pub fn brew_retire(&mut self) -> Result<retire::Retired, Error> {
        self.lock()?;
        // Once its command is FERRO's, nothing else says where it is.
        let place = self.brew_adopt()?;
        let _alone = self.brew_alone(&place)?;
        let ferro = std::env::current_exe().unwrap_or_else(|_| self.paths.bin().join("ferro"));
        let shim = shellenv::shim(&ferro);
        let now = ferro_model::format_timestamp(ferro_db::now());
        let now: String = now.chars().filter(char::is_ascii_digit).collect();
        let retired = retire::retire(&place.as_homebrew(), Some(&shim), &now)?;
        // From now on, only FERRO can put these packages back.
        if let Ok(Some(index)) = self.brew_known() {
            self.brew_keep_all(&index);
        }
        Ok(retired)
    }

    /// Puts Homebrew back.
    pub fn brew_restore(&mut self) -> Result<Vec<PathBuf>, Error> {
        self.lock()?;
        let place = self.brew_place()?;
        let _alone = self.brew_alone(&place)?;
        Ok(retire::restore(&place.prefix)?)
    }

    /// What a shell evaluates to have the packages on its `PATH`.
    pub fn brew_shellenv(&self, shell: &str) -> Result<String, Error> {
        let place = self.brew_place()?;
        let root = place.prefix.root().to_path_buf();
        let repository = place.as_homebrew().repository.unwrap_or(root);
        let path = std::env::var("PATH").unwrap_or_default();
        Ok(shellenv::shellenv(&place.prefix, &repository, shell, &path))
    }

    // ----- Relations ---------------------------------------------------------------------

    /// The packages nothing else needs, applications included.
    pub fn brew_leaves(&self) -> Result<Vec<Installed>, Error> {
        let prefix = self.brew_place()?.prefix;
        let all = prefix.all();
        let mut needed: HashSet<String> = all.iter().flat_map(|p| prefix.dependencies(p)).collect();
        for cask in self.cask_list()? {
            let names = cask.dependencies.into_iter();
            needed.extend(names.map(|name| prefix.called_here(&name)));
        }
        Ok(all
            .into_iter()
            .filter(|p| !needed.contains(&p.keg.name))
            .collect())
    }

    /// The tree of what a package needs, or of what needs it.
    pub fn brew_tree(&self, name: &str, reverse: bool) -> Result<Tree, Error> {
        let id = format!("homebrew/{name}");
        Ok(self.brew_graph()?.tree(&id, reverse, false))
    }

    /// What needs this package directly, applications included, and the shortest way from
    /// each one asked for down to it.
    pub fn brew_why(&self, name: &str) -> Result<BrewWhy, Error> {
        let graph = self.brew_graph()?;
        let up = graph.ways(true);
        let id = format!("homebrew/{name}");
        let called = |ids: &Vec<&str>| -> Vec<String> {
            let packages = ids.iter().filter_map(|id| graph.package(id));
            packages.map(GraphPackage::called).collect()
        };
        Ok(BrewWhy {
            needed_by: up.get(id.as_str()).map(called).unwrap_or_default(),
            chains: graph.chains(&id, &up).iter().map(called).collect(),
        })
    }

    /// The installed packages that need `name`.
    pub fn brew_uses(&self, name: &str) -> Result<Vec<String>, Error> {
        let prefix = self.brew_place()?.prefix;
        Ok(match self.brew_installed(name)? {
            Some(package) => prefix.dependents(&package.keg.name),
            None => prefix.dependents(name),
        })
    }
}
