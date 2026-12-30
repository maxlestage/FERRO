//! The packages of Homebrew: installed, upgraded and removed by FERRO, in the prefix
//! Homebrew already has on this machine, or in one of FERRO's own.
//!
//! Nothing about them is kept in FERRO's database: what is installed is what is in the
//! prefix, with the receipts Homebrew writes too. So FERRO takes over an installation
//! of Homebrew as it is, and Homebrew still understands it afterwards.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

use ferro_brew::discover::{self, Env, Homebrew};
use ferro_brew::elsewhere::{Source, Theirs};
use ferro_brew::halfway;
use ferro_brew::linkage::Linkage;
use ferro_brew::plan::{self, Mode, Plan, Planner, System, is_outdated};
use ferro_brew::pour::{self, Alone, Placement, Staged};
use ferro_brew::runtime::{Needs, missing_runtime};
use ferro_brew::service::{Manager, Service, State};
use ferro_brew::steps::{self, Caches, Context, StepError, Unmade};
use ferro_brew::store::{Refreshed, Store};
use ferro_brew::unfinished::{self, Task, Unfinished};
use ferro_brew::{
    BrewError, BrewFormula, Fate, Hit, Index, Installed, Keg, Lookup, Need, Origin, Prefix, Tag,
    leaving, survey,
};
use ferro_cache::ArtifactCache;
use ferro_downloader::Downloader;
use ferro_installer::{Progress, Step};
use ferro_model::{Arch, Os, Retirement, TransactionStatus};
use ferro_platform::Twins;
use ferro_security::Sha256Hex;

use crate::brewaccess::{LONG, NO_CATALOG, unusable, without_catalog};
use crate::brewattest::{Bottle, Found, Proofs, usual};
use crate::brewback::{Before, Undoes};
use crate::brewkept::kept_from;
use crate::brewlast;
use crate::brewnews::News;
use crate::brewsettings::Addresses;
use crate::graph::{Kind, Names};
use crate::health;
use crate::maintain::{Left, size_of};
use crate::othertap::{full_name, of_homebrew};
use crate::policy::{self, Asked};
use crate::{Error, Ferro};

/// What a Linux may be too old to give to the packages: they need it, and none says so.
pub(crate) const RUNTIME: [&str; 2] = ["gcc", "glibc"];

/// Older than this, the catalog is looked at again before it is used.
pub(crate) const FRESH: Duration = Duration::from_secs(24 * 3600);

/// Where the packages of Homebrew are on this machine.
#[derive(Clone, Debug)]
pub struct Place {
    pub prefix: Prefix,
    pub tag: Tag,
    /// The installation of Homebrew that is there, if it is one.
    pub homebrew: Option<Homebrew>,
    /// Another installation of Homebrew, which FERRO cannot use, and why.
    pub passed_over: Vec<(PathBuf, String)>,
}

impl Place {
    /// Whether it is FERRO's own directory.
    pub fn is_private(&self, root: &Path) -> bool {
        self.prefix.root() == root
    }

    /// The installation of Homebrew, or FERRO's prefix seen as one.
    pub fn as_homebrew(&self) -> Homebrew {
        self.homebrew.clone().unwrap_or_else(|| Homebrew {
            prefix: self.prefix.clone(),
            repository: None,
            caskroom: self.prefix.root().join("Caskroom"),
            arch: None,
            owner: std::fs::metadata(self.prefix.root()).map_or(0, |m| m.uid()),
            default: self.prefix.is_default(&self.tag),
        })
    }
}

/// A package that has a newer version.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct BrewOutdated {
    pub name: String,
    pub installed: String,
    pub available: String,
    pub pinned: bool,
    /// The one installed is the last one Homebrew compiled for Intel Macs: the other one is
    /// not for this machine.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub last_intel: bool,
    /// The other one is compiled for this system: if it cannot come, what it needs is not.
    #[serde(skip)]
    pub compiled: bool,
}

/// A package put in place.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct BrewDone {
    pub name: String,
    pub version: String,
    /// The version it took over from.
    pub replaces: Option<String>,
    pub on_request: bool,
    /// Its commands are in the prefix.
    pub linked: bool,
    pub commands: Vec<String>,
    /// A step that comes after its files failed, or a cache it needs: a note says which.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unfinished: bool,
    /// What the user should know: a file kept beside theirs, a step that failed.
    pub notes: Vec<String>,
    /// What Homebrew says about using it.
    pub caveats: Option<String>,
}

/// What is known about a package of Homebrew.
#[derive(Clone, PartialEq, Debug)]
pub struct BrewInfo {
    pub formula: BrewFormula,
    pub installed: Option<Installed>,
    /// Why it cannot be installed here.
    pub refusal: Option<String>,
    /// All that would be installed for it.
    pub closure: Vec<String>,
    /// Why it is on its way out, if it is, and the day of the catalog that says it.
    pub retired: Option<(Retirement, String)>,
    /// The one of this name that is installed comes from another source: it is another
    /// package, of which the catalog says nothing.
    pub elsewhere: bool,
    /// Where the one that is described comes from (`acme/tools`, or `file`), when it is the
    /// one that is installed and not one of Homebrew's catalog.
    pub from: Option<String>,
    /// The catalog has another one of the same name.
    pub namesake: bool,
    /// The day of the catalog that describes it, when it is not the one there is now: that
    /// one no longer has it, or cannot be had.
    pub kept: Option<String>,
    /// The last one Homebrew compiled for Intel Macs, when none of today can be installed:
    /// its version, and the day of its catalog. It can be the one that is installed.
    pub last_intel: Option<(String, String)>,
}

/// Packages of a plan that could not be prepared: their place in it, and why.
pub(crate) type Failed = Vec<(usize, Error)>;

/// What a thread that prepares packages says.
enum Said {
    Step(usize, Step),
    Bytes(usize, u64, Option<u64>),
    Ready(usize, Result<Staged, Error>),
}

/// What to say when a program of this package would not start: a library it loads is not here.
fn lacking(prefix: &Prefix, package: &Installed) -> Option<String> {
    let linkage = Linkage::of(prefix, package);
    let libraries = linkage.absent();
    let first = libraries.first()?;
    let more = match libraries.len() {
        1 => String::new(),
        count => format!(" and {} more", count - 1),
    };
    Some(format!(
        "a library that its programs load is not here: {first}{more} (`ferro brew linkage \
         --reverse {}` says which programs)",
        package.keg.name
    ))
}

/// Says of the packages that did not follow the new version of a library (pinned, or of another
/// source) that they do not find it.
fn left_without(prefix: &Prefix, placed: &mut [Placed]) {
    let replaced = |p: &Placed| p.package.replaces.is_some();
    if !placed.iter().any(replaced) {
        return;
    }
    for package in prefix.all() {
        let name = &package.keg.name;
        if placed.iter().any(|p| p.package.name == *name) {
            continue;
        }
        let needs = prefix.dependencies(&package);
        let is_of = |p: &&mut Placed| replaced(p) && needs.contains(&p.package.name);
        let Some(library) = placed.iter_mut().find(is_of) else {
            continue;
        };
        if let Some(first) = Linkage::of(prefix, &package).absent().first() {
            library.package.notes.push(format!(
                "{name} {} stays, and does not find {first}: it may not start \
                 (`ferro brew linkage {name}`)",
                package.keg.version
            ));
        }
    }
}

impl Ferro {
    // ----- Where they are ----------------------------------------------------------------

    /// The system of the catalog.
    pub fn brew_catalog_tag(&self) -> Result<Tag, Error> {
        self.brew_tag()
    }

    pub(crate) fn brew_tag(&self) -> Result<Tag, Error> {
        if !self.brew_enabled() {
            return Err(Error::HomebrewDisabled);
        }
        Tag::of(self.platform, self.macos_version().as_deref()).ok_or(Error::NoHomebrew)
    }

    pub(crate) fn macos_version(&self) -> Option<String> {
        if self.platform.os == Os::Linux {
            return None;
        }
        let output = std::process::Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output();
        String::from_utf8(output.ok()?.stdout).ok()
    }

    /// Every other Homebrew of this machine that has packages, and why FERRO leaves it.
    pub(crate) fn brew_aside(&self, place: &Place) -> Vec<(PathBuf, String)> {
        // One that cannot be read may have some.
        let has_some = |path: PathBuf| match std::fs::read_dir(path) {
            Ok(mut entries) => entries.next().is_some(),
            Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        };
        let mut aside = Vec::new();
        for homebrew in discover::discover(&place.tag, &Env::current(&place.tag)) {
            let root = homebrew.prefix.root();
            let cellar = homebrew.prefix.cellar().to_path_buf();
            if root == place.prefix.root() || !(has_some(cellar) || has_some(homebrew.caskroom)) {
                continue;
            }
            let known = place.passed_over.iter().find(|(path, _)| path == root);
            let why = known.map_or_else(
                || format!("FERRO uses {}", place.prefix.root().display()),
                |(_, why)| why.clone(),
            );
            aside.push((root.to_path_buf(), why));
        }
        aside
    }

    /// The Homebrews of this machine whose packages are not shown, and why: the others, and
    /// the one of `place` as long as FERRO does not take care of it.
    pub(crate) fn brew_passed_over(
        &self,
        place: &Place,
        taken: bool,
    ) -> Result<Vec<(PathBuf, String)>, Error> {
        let mut passed_over = self.brew_aside(place);
        if !taken && !(place.prefix.names().is_empty() && self.cask_list()?.is_empty()) {
            let root = place.prefix.root();
            let why = format!(
                "FERRO does not take care of it (`ferro config set homebrew.prefix {}`)",
                root.display()
            );
            passed_over.insert(0, (root.to_path_buf(), why));
        }
        Ok(passed_over)
    }

    pub(crate) fn brew_directory(&self) -> PathBuf {
        self.paths.root.join("homebrew")
    }

    /// Where the packages of Homebrew are, or will be: the prefix of the settings; the
    /// one used so far; the installation of Homebrew of this machine; else FERRO's own
    /// directory.
    pub fn brew_place(&self) -> Result<Place, Error> {
        let tag = self.brew_tag()?;
        let chosen = &self.config.homebrew.prefix;
        let mut env = Env::current(&tag);
        if !chosen.is_empty() {
            // Not on the PATH of every program that runs FERRO.
            env.homebrew_prefix = Some(PathBuf::from(chosen));
        }
        let found = discover::discover(&tag, &env);
        let own = |prefix: &Prefix| {
            found
                .iter()
                .find(|h| h.prefix.root() == prefix.root())
                .cloned()
        };
        let mut place = Place {
            prefix: Prefix::new(&self.paths.root),
            tag: tag.clone(),
            homebrew: None,
            passed_over: Vec::new(),
        };
        if !chosen.is_empty() {
            place.prefix = Prefix::new(Path::new(chosen));
            place.homebrew = own(&place.prefix);
            if let Some(homebrew) = &place.homebrew {
                place.prefix = homebrew.prefix.clone();
            }
            return Ok(place);
        }
        // Packages are already in FERRO's directory: they stay together.
        if holds_something(&place.prefix) {
            place.passed_over = found
                .iter()
                .map(|h| {
                    let why = "FERRO already has packages of its own".to_owned();
                    (h.prefix.root().to_path_buf(), why)
                })
                .collect();
            return Ok(place);
        }
        let native = if tag.is_linux() || tag.as_str().starts_with("arm64_") {
            "arm64"
        } else {
            "x86_64"
        };
        let user = if found.is_empty() {
            None
        } else {
            discover::user()
        };
        for homebrew in &found {
            let root = homebrew.prefix.root().to_path_buf();
            if !tag.is_linux() && homebrew.arch.as_deref().is_some_and(|arch| arch != native) {
                let why = "it is for Macs with an Intel processor".to_owned();
                place.passed_over.push((root, why));
                continue;
            }
            if user.is_some_and(|user| user == 0 && homebrew.owner != 0) {
                let why = "it belongs to another user: run FERRO as this user, without sudo";
                place.passed_over.push((root, why.to_owned()));
                continue;
            }
            if let Some(path) = discover::unwritable(&homebrew.prefix).first() {
                let why = format!("{} cannot be written by this user", path.display());
                place.passed_over.push((root, why));
                continue;
            }
            place.prefix = homebrew.prefix.clone();
            place.homebrew = Some(homebrew.clone());
            return Ok(place);
        }
        // The place every compiled package works in, prepared for this user.
        let default = Path::new(tag.default_prefix());
        if default.join("Cellar").is_dir() {
            let prefix = Prefix::new(default);
            if discover::unwritable(&prefix).is_empty() {
                place.prefix = prefix;
            }
        }
        Ok(place)
    }

    /// Whether Homebrew's packages may be used: neither the settings nor the policy
    /// say otherwise.
    pub fn brew_enabled(&self) -> bool {
        self.config.homebrew.enabled
            && std::env::var_os("FERRO_HOMEBREW").is_none_or(|value| value != "0")
    }

    pub(crate) fn brew_system<'a>(
        &self,
        place: &'a Place,
        index: Option<&Index>,
        today: &'a str,
    ) -> Result<System<'a>, Error> {
        let linux = place.tag.is_linux();
        let survey = survey::survey(&place.as_homebrew(), index, today)?;
        let held = survey.formulas.into_iter().filter_map(|f| match f.fate {
            Fate::Held { reason } => Some((f.name, reason.to_string())),
            _ => None,
        });
        Ok(System {
            held: held.collect(),
            moving: self.brew_moving.clone(),
            prefix: &place.prefix,
            tag: &place.tag,
            needs: self.brew_lacks(),
            today,
            command_line_tools: linux
                || Path::new("/Library/Developer/CommandLineTools/usr/bin").is_dir()
                || Path::new("/Applications/Xcode.app").is_dir(),
            xcode: match linux {
                // What asks for it there does without.
                true => Some(String::new()),
                false => ferro_brew::xcode::here(),
            },
        })
    }

    /// What this system lacks, which packages then bring.
    pub(crate) fn brew_lacks(&self) -> Needs {
        self.brew_runtime.unwrap_or_else(missing_runtime)
    }

    // ----- The catalog -------------------------------------------------------------------

    pub(crate) fn brew_store(&self, tag: &Tag) -> Store {
        Store::new(&self.brew_directory(), tag).signed_with(self.brew_key.clone())
    }

    /// Downloads the catalog of Homebrew if a newer one is published.
    pub fn brew_update(&self) -> Result<Refreshed, Error> {
        Ok(self.brew_update_with_news()?.0)
    }

    /// The same, with what the new catalog has that the one before it had not.
    pub fn brew_update_with_news(&self) -> Result<(Refreshed, News), Error> {
        let store = self.brew_store(&self.brew_tag()?);
        let before = store.open().ok().flatten();
        if let Some(current) = &before {
            self.brew_keep_all(current);
        }
        let refreshed =
            self.brew_refresh(&store, &self.downloader_with(self.brew_patience(false))?)?;
        let mut news = News::default();
        if let Some(index) = store.open()? {
            self.brew_keep_all(&index);
            self.brew_from_mirror(refreshed, &index);
            if let (Some(before), Refreshed::New | Refreshed::Mirrored) = (&before, refreshed) {
                news = News::between(before, &index)?;
            }
        }
        Ok((refreshed, news))
    }

    /// From the first address that answers.
    fn brew_refresh(&self, store: &Store, downloader: &Downloader) -> Result<Refreshed, BrewError> {
        let mut asked = self.brew_catalogs().into_iter().peekable();
        loop {
            let api = asked.next().unwrap_or_default();
            match store.refresh(downloader, &api) {
                Err(error) if asked.peek().is_some() => {
                    tracing::warn!("the next address is asked, {api} having failed: {error}");
                }
                done => return done,
            }
        }
    }

    /// Says so when the catalog that serves is the one of the mirror, which nobody knows to be
    /// the last one. One command does not ask for that one again.
    fn brew_from_mirror(&self, refreshed: Refreshed, index: &Index) {
        let made = made_on(index);
        match refreshed {
            Refreshed::Mirrored => {
                tracing::warn!(
                    "the catalog of Homebrew used now is the one of the mirror, of {made}"
                );
            }
            Refreshed::NotNewer => tracing::warn!(
                "the catalog of Homebrew used now is the one here, of {made}: the mirror has no newer one"
            ),
            Refreshed::New | Refreshed::Same | Refreshed::Older | Refreshed::Gone => return,
        }
        // Nothing failed when nobody else is to be asked.
        if !self.config.download.mirror_only {
            self.brew_access.note(format!(
                "only the mirror could be asked, for the one of {made}"
            ));
        }
    }

    /// The catalog of Homebrew, looked at again when it is more than a day old. Without
    /// a network, the one there is.
    pub fn brew_index(&self) -> Result<Index, Error> {
        let store = self.brew_store(&self.brew_tag()?);
        let index = self.brew_index_of(&store)?;
        if store.is_gone() && !self.brew_gone_said.replace(true) {
            tracing::warn!("{}", without_catalog(&index)?);
        }
        Ok(index)
    }

    fn brew_index_of(&self, store: &Store) -> Result<Index, Error> {
        let mut turn = None;
        loop {
            let current = store.open()?;
            if current.is_some() && self.brew_is_fresh(store) {
                return current.ok_or(Error::NoHomebrew);
            }
            // Without a network, one command does not wait for it several times.
            if let Some(problem) = self.brew_access.problem() {
                return current.ok_or_else(|| unusable(problem));
            }
            if !self.brew_waits {
                return current.ok_or_else(|| unusable("it is not downloaded yet"));
            }
            // Nor do several commands, one after the other, for a server that says nothing.
            if current.is_some()
                && let Some(problem) = self.brew_access.missed(store)
            {
                tracing::warn!("Homebrew's catalog could not be refreshed: {problem}");
                self.brew_access.note(problem);
                return current.ok_or(Error::NoHomebrew);
            }
            if turn.is_none() {
                // Another one may bring it meanwhile.
                turn = Some(self.brew_turn()?);
                continue;
            }
            // It may be the last one to describe what is installed.
            if let Some(current) = &current {
                self.brew_keep_all(current);
            }
            let begun = Instant::now();
            let patience = self.brew_patience(current.is_some());
            return match self.brew_refresh(store, &self.downloader_with(patience)?) {
                Ok(refreshed) => {
                    let index = store.open()?.ok_or(Error::NoHomebrew)?;
                    self.brew_keep_all(&index);
                    self.brew_from_mirror(refreshed, &index);
                    Ok(index)
                }
                Err(error) => {
                    // That this one was stopped says nothing of the network.
                    if !self.stop.asked() {
                        let problem = match &error {
                            BrewError::Catalog(problem) => problem.clone(),
                            other => other.to_string(),
                        };
                        // A network that is missing says so at once: it can be back at once.
                        if begun.elapsed() >= LONG {
                            store.miss(&problem);
                        }
                        if current.is_some() {
                            tracing::warn!("Homebrew's catalog could not be refreshed: {problem}");
                        }
                        self.brew_access.note(problem);
                    }
                    current.ok_or_else(|| error.into())
                }
            };
        }
    }

    /// The catalog as it was last downloaded, without any network.
    pub fn brew_known(&self) -> Result<Option<Index>, Error> {
        Ok(self.brew_store(&self.brew_tag()?).open()?)
    }

    /// The names among `names` Homebrew has a package for.
    pub fn brew_has(&self, name: &str) -> Result<bool, Error> {
        Ok(matches!(
            self.brew_index()?.resolve(name)?,
            Lookup::Formula(_) | Lookup::Renamed { .. } | Lookup::Cask(_)
        ))
    }

    pub fn brew_search(&self, query: &str, limit: usize) -> Result<Vec<Hit>, Error> {
        Ok(self.brew_index()?.search(query, &today(), limit)?)
    }

    /// Why nothing is found under the exact name `query`: Homebrew disabled the package, or
    /// the application, that has it. A search finds the rest all the same when this cannot
    /// be read.
    pub fn brew_refused(&self, query: &str, packages: bool, applications: bool) -> Option<String> {
        let kinds = (packages, applications);
        let index = self.brew_index().ok()?;
        index.refused(query, kinds, &today()).ok()?
    }

    /// What is known of the package `name`: the one that is installed, else the one of
    /// Homebrew's catalog, which `homebrew/core/<name>` always is.
    pub fn brew_info(&self, name: &str) -> Result<BrewInfo, Error> {
        if let Some(info) = self.brew_other_info(name)? {
            return Ok(info);
        }
        let index = match self.brew_index() {
            Ok(index) => index,
            Err(error) => return self.brew_kept_info(name, false)?.ok_or(error),
        };
        let formula = match index.resolve(name)? {
            Lookup::Formula(formula) | Lookup::Renamed { formula, .. } => *formula,
            Lookup::Cask(name) => return Err(BrewError::Cask { name }.into()),
            Lookup::Unknown => {
                let void = index.is_void()?;
                if let Some(mut info) = self.brew_kept_info(name, true)? {
                    if void {
                        info.refusal = Some(NO_CATALOG.to_owned());
                    }
                    return Ok(info);
                }
                if let Some(info) = self.brew_last_info(&index, name)? {
                    return Ok(info);
                }
                if void {
                    return Err(unusable(NO_CATALOG));
                }
                return Err(match self.brew_installed(name)? {
                    Some(package) => BrewError::Gone {
                        name: package.keg.name,
                        version: package.keg.version,
                    },
                    None => BrewError::Missing {
                        name: name.to_owned(),
                        needed_by: None,
                    },
                }
                .into());
            }
        };
        let place = self.brew_place()?;
        let today = today();
        let refusal = plan::refusal(&formula, &self.brew_system(&place, Some(&index), &today)?);
        let closure = index.closure(std::slice::from_ref(&formula.name))?;
        let retired = leaving::formula(&index, &formula, &today);
        let installed = place.prefix.installed(&formula.name);
        let last = index.last_of(&formula.name, &today)?;
        Ok(BrewInfo {
            last_intel: last.and_then(|last| Some((last.version, last.last?))),
            from: None,
            namesake: false,
            kept: None,
            retired: retired.map(|retired| (retired, made_on(&index))),
            elsewhere: installed.as_ref().is_some_and(|here| {
                !health::is_homebrews(health::source(here).as_deref(), Kind::Package)
            }),
            installed,
            refusal: refusal.map(|r| r.to_string()),
            closure: closure
                .into_iter()
                .map(|f| f.name)
                .filter(|n| *n != formula.name)
                .collect(),
            formula,
        })
    }

    /// The same of an installed package that the catalog there is does not describe, as it
    /// was described when it did. `gone`: that catalog does not have it.
    fn brew_kept_info(&self, name: &str, gone: bool) -> Result<Option<BrewInfo>, Error> {
        let installed = self.brew_installed(name)?.filter(plan::is_published);
        let Some(installed) = installed else {
            return Ok(None);
        };
        let Keg { name, version, .. } = &installed.keg;
        let index = self.brew_known().ok().flatten();
        let Some(kept) = self.brew_kept_formula(index.as_ref(), name, version) else {
            return Ok(None);
        };
        Ok(Some(BrewInfo {
            last_intel: (kept.entry.last.clone()).map(|day| (version.clone(), day)),
            kept: Some(kept.day()),
            formula: kept.entry,
            refusal: gone.then(|| {
                "Homebrew no longer publishes it: only the version that is here can be put back"
                    .to_owned()
            }),
            closure: self.brew_place()?.prefix.dependencies(&installed),
            retired: None,
            elsewhere: false,
            from: None,
            namesake: false,
            installed: Some(installed),
        }))
    }

    // ----- What is installed -------------------------------------------------------------

    pub fn brew_list(&self) -> Result<Vec<Installed>, Error> {
        Ok(self.brew_place()?.prefix.all())
    }

    /// An installed package, by its name or another name of it.
    pub fn brew_installed(&self, name: &str) -> Result<Option<Installed>, Error> {
        let prefix = self.brew_place()?.prefix;
        if let Some((tap, name)) = full_name(name) {
            let of_tap = |here: &Installed| plan::other_tap(here).as_ref() == Some(&tap);
            return Ok(prefix.installed(name).filter(of_tap));
        }
        // `homebrew/jq` is the one of Homebrew, whether its catalog still has it or not.
        if let Some(name) = of_homebrew(name) {
            let theirs = |here: &Installed| !plan::is_another(here);
            return Ok(self.brew_installed(name)?.filter(theirs));
        }
        if let Some(installed) = prefix.installed(name) {
            return Ok(Some(installed));
        }
        // An alias, as the prefix knows it; then as the catalog does.
        if ferro_brew::valid_name(name)
            && let Some(keg) = prefix.owner(&prefix.opt(name))
        {
            return Ok(prefix.installed(&keg.name));
        }
        let Some(index) = self.brew_known()? else {
            return Ok(None);
        };
        Ok(match index.resolve(name)? {
            // Another name of the one of Homebrew, which can have the name of one of another tap.
            Lookup::Formula(formula) | Lookup::Renamed { formula, .. } => prefix
                .installed(&formula.name)
                .filter(|here| !plan::is_another(here)),
            _ => None,
        })
    }

    /// What an installed package needs to run, as its receipt says, by the names they have
    /// here.
    pub fn brew_needs(&self, package: &Installed) -> Result<Vec<String>, Error> {
        Ok(self.brew_place()?.prefix.dependencies(package))
    }

    /// The name that Homebrew gives now to an installed package or application, when it is
    /// another one than here.
    pub fn brew_new_name(&self, name: &str) -> Result<Option<String>, Error> {
        if let Some(package) = self.brew_installed(name)? {
            let here = package.keg.name.clone();
            if ferro_brew::plan::is_another(&package) {
                return Ok(None);
            }
            return Ok(match self.brew_index()?.resolve(&here)? {
                Lookup::Renamed { formula, .. } => Some(formula.name),
                _ => None,
            });
        }
        if !self.cask_list()?.iter().any(|cask| cask.token == name) {
            let name = name.to_owned();
            return Err(BrewError::NotInstalled { name }.into());
        }
        Ok(match self.brew_index()?.resolve_cask(name)? {
            ferro_brew::CaskLookup::Renamed { cask, .. } => Some(cask.token),
            _ => None,
        })
    }

    /// All that an installed package needs; as its receipt says when it is not the version
    /// that Homebrew publishes, or when Homebrew no longer publishes it, or never did.
    pub fn brew_needs_now(
        &self,
        index: Option<&Index>,
        installed: &Installed,
    ) -> Result<Vec<String>, Error> {
        let name = &installed.keg.name;
        let Some(index) = index.filter(|_| !ferro_brew::plan::is_another(installed)) else {
            return self.brew_needs(installed);
        };
        let current = index.get(name)?;
        if current.is_none_or(|f| f.version != installed.keg.version)
            && installed.receipt.needed().is_some()
        {
            return self.brew_needs(installed);
        }
        match index.closure(std::slice::from_ref(name)) {
            Ok(all) => {
                let all = all.into_iter().map(|f| f.name);
                Ok(all.filter(|n| n != name).collect())
            }
            Err(BrewError::Missing { .. }) => self.brew_needs(installed),
            Err(error) => Err(error.into()),
        }
    }

    /// The name of a package given by any of its names, installed or not.
    pub fn brew_name(&self, name: &str) -> Result<String, Error> {
        match self.brew_installed(name)? {
            Some(package) => Ok(package.keg.name),
            None => Ok(self.brew_info(name)?.formula.name),
        }
    }

    pub(crate) fn brew_need(&self, name: &str) -> Result<Installed, Error> {
        self.brew_not_theirs(name)?;
        self.brew_installed(name)?.ok_or_else(|| {
            BrewError::NotInstalled {
                name: name.to_owned(),
            }
            .into()
        })
    }

    /// Those Homebrew disabled apart: they can no longer be upgraded.
    pub fn brew_outdated(&self) -> Result<Vec<BrewOutdated>, Error> {
        // Nothing installed: its catalog is not even asked for.
        match self.brew_place()?.prefix.names().is_empty() {
            true => Ok(Vec::new()),
            false => self.brew_behind(&self.brew_index()?, false),
        }
    }

    /// Those that have a newer version, whether it can still be installed or not.
    pub(crate) fn brew_behind(
        &self,
        index: &Index,
        disabled: bool,
    ) -> Result<Vec<BrewOutdated>, Error> {
        let prefix = self.brew_place()?.prefix;
        let today = today();
        let mut outdated = Vec::new();
        for package in prefix.all() {
            let formula = match index.resolve(&package.keg.name)? {
                Lookup::Formula(formula) if formula.name == package.keg.name => formula,
                // It goes on under its new name, unless both are here.
                Lookup::Renamed { formula, .. } if prefix.kegs(&formula.name).is_empty() => formula,
                _ => continue,
            };
            if is_outdated(&package, &formula) && (disabled || !formula.is_disabled(&today)) {
                outdated.push(BrewOutdated {
                    last_intel: brewlast::is_last(index, &package, &today)?,
                    name: package.keg.name,
                    installed: package.keg.version,
                    available: formula.version.clone(),
                    pinned: package.pinned.is_some(),
                    compiled: formula.bottle.is_some(),
                });
            }
        }
        Ok(outdated)
    }

    // ----- Installing --------------------------------------------------------------------

    /// What installing or upgrading `names` comes to. For an upgrade, no name means
    /// all that is outdated and not pinned.
    pub fn brew_plan(&self, names: &[String], mode: Mode) -> Result<Plan, Error> {
        self.policy_usable()?;
        if mode == Mode::Reinstall {
            let (theirs, ours) = self.brew_tap_names(names, mode, None)?;
            let plan = self.brew_plan_again(self.brew_index(), &ours)?;
            if theirs.is_empty() {
                return Ok(plan);
            }
            return self.brew_allowed(self.brew_tap_plan(
                &self.brew_index()?,
                &theirs,
                mode,
                plan,
            )?);
        }
        let index = self.brew_index()?;
        let mut plan = self.brew_plan_with(&index, names, mode)?;
        if mode == Mode::Upgrade {
            // Only told: a plan is made without it.
            let _ = self.brew_over(&index, &mut plan);
        }
        Ok(plan)
    }

    /// The same for packages that something needs, and that nobody asks for by name: they go
    /// with what needs them.
    pub fn brew_plan_as_needed(&self, names: &[String]) -> Result<Plan, Error> {
        self.policy_usable()?;
        if names.is_empty() {
            return Ok(Plan::default());
        }
        self.brew_plan_for(&self.brew_index()?, names, Mode::Install, true)
    }

    /// The same for packages that are named, and whose commands stay out of the prefix.
    /// `needed`: as what another one needs.
    pub fn brew_plan_unlinked(
        &self,
        names: &[String],
        mode: Mode,
        needed: bool,
    ) -> Result<Plan, Error> {
        self.policy_usable()?;
        self.brew_plan_made(&self.brew_index()?, names, mode, (needed, true))
    }

    /// Says of those Homebrew disabled at the version they have that they stay there, and
    /// why, rather than that they are up to date.
    fn brew_over(&self, index: &Index, plan: &mut Plan) -> Result<(), Error> {
        let today = today();
        let mut over = Vec::new();
        for (name, _) in &plan.already {
            let formula = index.get(name)?;
            if formula.is_some_and(|f| f.is_disabled(&today)) {
                over.push(name.clone());
            }
        }
        if over.is_empty() {
            return Ok(());
        }
        let place = self.brew_place()?;
        let held = self.brew_system(&place, Some(index), &today)?.held;
        for name in over {
            // The name it has here can still be a former one.
            let former = plan.renames.iter().find(|(_, now)| *now == name);
            let here = former.map_or(&name, |(former, _)| former);
            // What comes from another source, or a file, is another package.
            let installed = place.prefix.installed(here);
            let ours = installed.is_some_and(|here| plan::is_published(&here));
            if let Some(why) = held.get(here).filter(|_| ours) {
                plan.warnings.push(format!("{name} stays as it is: {why}"));
                plan.over.push(name);
            }
        }
        Ok(())
    }

    /// The same with this catalog, without any network.
    pub(crate) fn brew_plan_with(
        &self,
        index: &Index,
        names: &[String],
        mode: Mode,
    ) -> Result<Plan, Error> {
        self.brew_plan_for(index, names, mode, false)
    }

    /// The same. `needed`: something needs these packages, and nobody asks for them by name.
    pub(crate) fn brew_plan_for(
        &self,
        index: &Index,
        names: &[String],
        mode: Mode,
        needed: bool,
    ) -> Result<Plan, Error> {
        self.brew_plan_made(index, names, mode, (needed, false))
    }

    fn brew_plan_made(
        &self,
        index: &Index,
        names: &[String],
        mode: Mode,
        (needed, unlinked): (bool, bool),
    ) -> Result<Plan, Error> {
        let place = self.brew_place()?;
        let today = today();
        let system = self.brew_system(&place, Some(index), &today)?;
        if names.is_empty() && mode == Mode::Upgrade {
            let plan = self.brew_plan_all(index, &system)?;
            // What Homebrew has does not wait for the others.
            return self
                .brew_tap_plan_all(index, plan.clone())
                .or_else(|error| {
                    tracing::warn!("what comes from other sources stays as it is: {error}");
                    Ok(plan)
                });
        }
        let (theirs, names) = self.brew_tap_names(names, mode, Some(index))?;
        let names = names.iter().map(|name| self.brew_short(name));
        let names = &names.collect::<Result<Vec<_>, _>>()?;
        let planner = Planner::new(index, &system)?.unlinked(unlinked);
        let plan = planner.plan(names, mode);
        let mut plan = plan.map_err(|error| self.brew_or_ours(error, &planner, names, mode))?;
        if mode == Mode::Install {
            let new = |step: &&plan::Step| step.on_request && step.replaces.is_none();
            let new: Vec<_> = plan.steps.iter().filter(new).collect();
            let twins = new.iter().map(|step| self.brew_twin(&step.formula.name));
            let twins = twins.collect::<Result<Vec<_>, _>>()?;
            plan.warnings.extend(twins.into_iter().flatten());
        }
        plan = self.brew_tap_plan(index, &theirs, mode, plan)?;
        if needed {
            for step in &mut plan.steps {
                // One that its user asked for before stays so.
                let here = place.prefix.installed(&step.formula.name);
                step.on_request = here.is_some_and(|here| here.receipt.on_request());
            }
            plan.to_keep.clear();
        }
        self.brew_allowed(plan)
    }

    /// A plan, unless the policy refuses a package of it.
    pub(crate) fn brew_allowed(&self, plan: Plan) -> Result<Plan, Error> {
        self.brew_plan_allowed(&plan).map(|()| plan)
    }

    /// An error for the first package of a plan that the policy refuses.
    pub(crate) fn brew_plan_allowed(&self, plan: &Plan) -> Result<(), Error> {
        for step in &plan.steps {
            let (name, version) = (&step.formula.name, &step.formula.version);
            let needed = !step.on_request;
            let license = step.formula.license.as_deref();
            let tap = step.theirs().map(|theirs| theirs.file.tap.as_str());
            let settings = self.brew_settings();
            let forbidden = settings.forbids_formula_of(tap, name, license);
            let forbidden = forbidden.or_else(|| tap.and_then(|tap| self.brew_tap_refusal(tap)));
            let asked = Asked {
                registry: tap.unwrap_or(policy::HOMEBREW),
                others: &self.brew_other_names(&self.policies(), name, false),
                last_intel: step.formula.last.is_some(),
                // Refused before anything changes, if it is not.
                attested: step.theirs().is_none_or(|theirs| {
                    matches!(theirs.source, ferro_brew::elsewhere::Source::Bottle { .. })
                }),
                ..Asked::brewed(name, version, needed)
            };
            let Some(reason) = forbidden.or_else(|| self.brew_refusal(asked)) else {
                continue;
            };
            // Of a dependency, the user knows the package that brings it.
            let mut brings = name;
            for _ in plan.steps.iter().filter(|_| needed) {
                let mut steps = plan.steps.iter().map(|step| &step.formula);
                if let Some(needing) = steps.find(|f| f.dependencies.contains(brings)) {
                    brings = &needing.name;
                }
            }
            let name = step.full_name();
            return Err(match *brings == step.formula.name {
                true => BrewError::Unavailable { name, reason },
                false => {
                    let of = brings.clone();
                    BrewError::Dependency { name, of, reason }
                }
            }
            .into());
        }
        for name in &plan.to_keep {
            let asked = Asked {
                others: &self.brew_other_names(&self.policies(), name, false),
                attested: true,
                ..Asked::brewed(name, "", false)
            };
            if let Some(reason) = self.policy_asking_refusal(asked) {
                let name = name.clone();
                return Err(BrewError::Unavailable { name, reason }.into());
            }
        }
        Ok(())
    }

    /// Whether one package can be installed, or brought to its current version.
    pub(crate) fn brew_possible(&self, planner: &Planner<'_>, name: &str) -> Result<(), Error> {
        let plan = planner.plan(&[name.to_owned()], Mode::Install)?;
        self.brew_allowed(plan).map(drop)
    }

    /// Upgrades all that can be: what cannot is said, and does not keep the rest back.
    fn brew_plan_all(&self, index: &Index, system: &System<'_>) -> Result<Plan, Error> {
        let mut names = Vec::new();
        let mut left = Vec::new();
        // Those Homebrew cannot bring to their new version may go on with FERRO's own.
        let mut over = Vec::new();
        for package in self.brew_behind(index, true)? {
            let name = package.name;
            if package.pinned {
                let version = package.installed;
                left.push(format!("{name} is pinned at {version}: left alone"));
            } else if let Some(why) = system.held.get(&name) {
                left.push(format!("{name} stays as it is: {why}"));
                let formula = index.get(&name)?;
                if formula.is_some_and(|f| plan::refusal(&f, system).is_some()) {
                    over.push(name);
                }
            } else {
                names.push(name);
            }
        }
        let planner = Planner::new(index, system)?;
        let attempt = |names: &[String]| match names {
            [] => Ok(Plan::default()),
            names => self.brew_allowed(planner.plan(names, Mode::Upgrade)?),
        };
        // Those that cannot are found one by one first, which is quick: with them, the
        // plan of all the others would be made again and again.
        let mut refused = Vec::new();
        let mut good = Vec::new();
        for name in names {
            match planner.is_stuck(&name)? {
                true => match attempt(std::slice::from_ref(&name)) {
                    Ok(_) => good.push(name),
                    Err(error) => refused.push((name, error)),
                },
                false => good.push(name),
            }
        }
        let mut plan = match attempt(&good) {
            Ok(plan) => plan,
            Err(_) => {
                let (names, others) = possible(&good, &|names| attempt(names).map(drop));
                refused.extend(others);
                attempt(&names)?
            }
        };
        let impossible = refused.iter().filter(|(_, error)| match error {
            Error::Homebrew(error) => planner.is_impossible(error),
            _ => false,
        });
        over.extend(impossible.map(|(name, _)| name.clone()));
        over.sort();
        // Often one package keeps many back: it is said once.
        let mut why: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (name, error) in refused {
            let error = match error {
                // It is the same for all that need it.
                Error::Homebrew(error) => match *error {
                    BrewError::Dependency { name, reason, .. } => {
                        BrewError::Unavailable { name, reason }.into()
                    }
                    error => error.into(),
                },
                error => error,
            };
            why.entry(error.to_string()).or_default().push(name);
        }
        left.extend(why.into_iter().map(|(why, names)| match names.as_slice() {
            [name] => format!("{name} stays as it is: {why}"),
            names => format!("{} stay as they are: {why}", names.join(", ")),
        }));
        left.extend(self.ours_instead(&over));
        plan.warnings.splice(0..0, left);
        Ok(plan)
    }

    /// Installs what a plan says. The packages are all downloaded, verified and
    /// prepared before anything changes; each is then put in place, and one that
    /// cannot be leaves everything as it was before it. Asked to stop, it does so while
    /// they are prepared, or before the next one.
    pub fn brew_install(
        &mut self,
        plan: &Plan,
        overwrite: bool,
        progress: &mut dyn Progress,
    ) -> Result<Vec<BrewDone>, Error> {
        self.go_on(0, plan.steps.len())?;
        self.lock()?;
        self.brew_still_allowed(plan)?;
        let place = self.brew_place()?;
        let prefix = &place.prefix;
        // Nothing to do, nor to put back in order: nothing is written either.
        if plan.is_empty() && !prefix.staging().is_dir() {
            return Ok(Vec::new());
        }
        let _alone = self.brew_alone(&place)?;
        prefix.prepare()?;
        self.brew_recover(&place)?;
        if let Some((_, tasks)) = unfinished::left(prefix) {
            // Only one installation at a time is written as unfinished.
            let name = tasks.first().map(|task| task.name.clone());
            return Err(BrewError::Busy(name.unwrap_or_default()).into());
        }
        let mut names: Vec<String> = plan.steps.iter().map(|s| s.formula.name.clone()).collect();
        // What they need is locked too, as Homebrew does: its cleaning up, at the same
        // moment, would find that nothing uses it and remove it.
        let index = self.brew_catalog(plan)?;
        let current = plan.steps.iter().filter(|step| step.kept.is_none());
        let current: Vec<String> = current.map(|s| s.formula.name.clone()).collect();
        let needed = match &index {
            Some(index) => index.closure_but(&current, |f| stays(prefix, f))?,
            None => Vec::new(),
        };
        let needed = needed.into_iter().map(|f| f.name);
        let needed: Vec<String> = needed.filter(|n| !names.contains(n)).collect();
        // Those of a package only put back were perhaps not there: it was told.
        for need in plan.steps.iter().filter_map(|s| s.kept.as_ref()) {
            let need = need.needs.iter().filter_map(|n| n.name.rsplit('/').next());
            let need = need.map(|name| prefix.current_name(name.to_owned()));
            names.extend(need.filter(|name| prefix.installed(name).is_some()));
        }
        names.extend(plan.steps.iter().flat_map(|s| s.unlink.iter().cloned()));
        names.extend(plan.to_keep.iter().cloned());
        names.extend(needed.iter().cloned());
        for (former, now) in &plan.renames {
            names.extend([former.clone(), now.clone()]);
        }
        let locks = survey::locked(prefix, &names)?;
        // Under its former name, until it is given the new one below.
        let is_here = |name: &str| {
            let former = plan.renames.iter().find(|(_, now)| now == name);
            let former = former.and_then(|(former, _)| prefix.installed(former));
            former.is_some() || prefix.installed(name).is_some()
        };
        if let Some(gone) = needed.iter().find(|name| !is_here(name)) {
            let what = format!("{gone}, which is needed, has just been removed: try again");
            return Err(BrewError::Refused(what).into());
        }
        let staged = self.brew_stage(&place, plan, progress)?;
        pour::flush(&staged)?;
        self.brew_keep_steps(index.as_ref(), plan);
        let undoes = Undoes::default();
        for (former, now) in &plan.renames {
            self.brew_rename(&place, former, now)?;
        }
        let mut done = Vec::new();
        let staged = (staged, overwrite);
        let placed = self.brew_put_all(&place, plan, staged, &undoes, &mut done, progress);
        if placed.is_ok() {
            for name in &plan.to_keep {
                if let Some(mut installed) = prefix.installed(name) {
                    installed.receipt.set_on_request(true);
                    installed.receipt.write(&installed.keg.path)?;
                }
            }
        }
        drop(locks);
        // From now on the commands about all packages are about these too.
        if !done.is_empty() && !self.brew_adopted()? {
            self.brew_adopt()?;
        }
        if let Some(index) = &index {
            self.brew_keep_all(index);
        }
        for step in plan.steps.iter().take(done.len()) {
            if let Some(theirs) = step.theirs() {
                self.brew_tap_remember(&theirs.file, &step.formula.name, &step.formula.version);
            }
        }
        if placed.is_ok() {
            self.brew_sweep(&place);
        }
        if let Err(error) = self.trim_cache() {
            tracing::warn!("the cache could not be trimmed: {error}");
        }
        match placed {
            Ok(()) => Ok(done),
            // They are the first ones of the plan.
            Err(error @ Error::Stopped { .. }) => Err(error),
            Err(error) => {
                let done = done.iter().map(|d| format!("{} {}", d.name, d.version));
                Err(partly(done.collect(), "installed", error))
            }
        }
    }

    /// Whether the shell does not find the commands of what was just installed.
    pub fn brew_hidden(&self, done: &[BrewDone]) -> Result<bool, Error> {
        let prefix = self.brew_place()?.prefix;
        let path = std::env::var_os("PATH").unwrap_or_default();
        let path: Vec<_> = std::env::split_paths(&path).collect();
        Ok(["bin", "sbin"].into_iter().any(|name| {
            let directory = prefix.root().join(name);
            let mut commands = done.iter().filter(|p| p.on_request && p.linked);
            commands.any(|p| prefix.opt(&p.name).join(name).is_dir()) && !path.contains(&directory)
        }))
    }

    /// Puts the packages of a plan in place one after the other. One that cannot be
    /// stops there, and those before it, in `done`, are finished all the same.
    pub(crate) fn brew_put_all(
        &mut self,
        place: &Place,
        plan: &Plan,
        (staged, overwrite): (Vec<Staged>, bool),
        undoes: &Undoes,
        done: &mut Vec<BrewDone>,
        progress: &mut dyn Progress,
    ) -> Result<(), Error> {
        let (addresses, tag) = (self.brew_addresses(), &place.tag);
        let task = |step: &plan::Step| Task {
            name: step.formula.name.clone(),
            version: step.formula.version.clone(),
            steps: match plan.steps_later.contains(&step.formula.name) {
                true => Vec::new(),
                false => step.formula.steps.clone(),
            },
            url: match step.theirs() {
                Some(theirs) => theirs.source.url().to_owned(),
                None => (addresses.of(&step.formula, tag).into_iter())
                    .next()
                    .unwrap_or_default(),
            },
            sha256: digest(&step.formula, step.theirs())
                .unwrap_or_default()
                .to_owned(),
        };
        let tasks: Vec<Task> = plan.steps.iter().map(task).collect();
        let mut after = After {
            unfinished: Unfinished::begin(&place.prefix, tasks.clone())?,
            caches: Caches::default(),
            later: plan.steps_later.clone(),
        };
        let certificates = certificates(&plan.steps, place.tag.is_linux());
        let mut placed: Vec<Placed> = Vec::new();
        let mut failure = None;
        let of = plan.steps.len();
        for (i, (step, staged)) in plan.steps.iter().zip(staged).enumerate() {
            // Those before are finished below, as after a failure.
            if let Err(stopped) = self.go_on(i, of) {
                failure = Some(stopped);
                break;
            }
            let formula = &step.formula;
            progress.step(&formula.name, Step::Install);
            let action = match &step.replaces {
                // Not a newer version: one that comes back.
                Some(_) if undoes.goes_back => "brew-switch",
                Some(_) => "brew-upgrade",
                None => "brew-install",
            };
            let undoing = undoes.packages.contains_key(&formula.name)
                || undoes.parts.contains_key(&formula.name);
            let before = Before::of(&place.prefix, &formula.name)
                .asking(step.on_request)
                .undoing(undoing)
                .whole(undoes.whole);
            let id = self.brew_begin(action, (&formula.name, &formula.version), &before)?;
            match self.brew_put(place, step, staged, overwrite) {
                Ok(package) => {
                    // Before the history says that it is undone: a pin is not to be lost.
                    if undoes.pinned.get(&formula.name) == Some(&formula.version)
                        && let Err(error) = pour::pin(&place.prefix, &package.keg, true)
                    {
                        tracing::warn!("{} is not pinned: {error}", formula.name);
                    }
                    let detail = step.replaces.as_ref().map(|v| format!("from {v}"));
                    self.brew_done(id, detail.as_deref(), undoes.packages.get(&formula.name))?;
                    self.brew_look_again(&place.prefix, &formula.name);
                    if let Some(undone) = undoes.parts.get(&formula.name) {
                        self.db.mark_part(*undone, id)?;
                    }
                    placed.push(package);
                }
                Err(error) => {
                    let detail = error.to_string();
                    let failed = TransactionStatus::Failed;
                    self.db.finish(id, failed, Some(&detail))?;
                    failure = Some(self.or_stopped(error, i, of));
                    break;
                }
            }
            if certificates.is_none_or(|(waiting, _)| waiting != i) {
                self.brew_finish(place, step, &mut placed[i], &mut after);
            }
            if let Some((waiting, openssl)) = certificates
                && openssl == i
            {
                self.brew_finish(
                    place,
                    &plan.steps[waiting],
                    &mut placed[waiting],
                    &mut after,
                );
            }
        }
        // `openssl` did not come: they are those of the system, or Homebrew's alone.
        if let Some((waiting, openssl)) = certificates
            && placed.len() > waiting
            && placed.len() <= openssl
        {
            self.brew_finish(
                place,
                &plan.steps[waiting],
                &mut placed[waiting],
                &mut after,
            );
        }
        self.brew_share(place, &mut placed, &tasks, after);
        left_without(&place.prefix, &mut placed);
        done.extend(placed.into_iter().map(|p| p.package));
        let Some(error) = failure else {
            return Ok(());
        };
        // Only the names of those that are in place are said with the error.
        for package in done {
            for note in &package.notes {
                tracing::warn!("{}: {note}", package.name);
            }
        }
        Err(error)
    }

    /// Makes the caches that the packages of a plan share, and remembers the files of
    /// all of them as they are then: a cache may be in the directory of any.
    fn brew_share(&self, place: &Place, placed: &mut [Placed], tasks: &[Task], after: After) {
        let Some(last) = placed.last() else {
            after.unfinished.end();
            return;
        };
        let context = Context::new(&place.prefix, &last.keg, place.tag.is_linux());
        let unmade = after.caches.finish(&context);
        for failed in unmade {
            let note = unmade_note(&failed);
            let wants = |p: &&mut Placed| failed.packages.contains(&p.package.name);
            if let Some(package) = placed.iter_mut().rev().find(wants) {
                package.package.notes.push(note);
                package.package.unfinished = true;
            }
        }
        let packages: Vec<_> = placed.iter().map(|p| &p.keg).zip(tasks).collect();
        for (name, error) in self.brew_record(&packages, after.unfinished.since()) {
            if let Some(package) = placed.iter_mut().find(|p| p.keg.name == name) {
                let note = format!("`ferro verify` will not know its files: {error}");
                package.package.notes.push(note);
            }
        }
        let kegs = placed.iter().map(|p| &p.keg);
        self.brew_settled(place, kegs, tasks, after.unfinished.since());
        after.unfinished.end();
    }

    /// Writes to the disk what was done in the prefix and outside of any journal, before
    /// it is forgotten that it was to be done. What a step wrote elsewhere (the home of
    /// the user, another package) is not known.
    fn brew_settled<'a>(
        &self,
        place: &Place,
        kegs: impl IntoIterator<Item = &'a Keg>,
        tasks: &[Task],
        since: SystemTime,
    ) {
        const SHARED: [&str; 9] = [
            "bin",
            "etc",
            "Frameworks",
            "include",
            "lib",
            "opt",
            "sbin",
            "share",
            "var",
        ];
        let root = place.prefix.root();
        // Without steps, only what the programs need from the system.
        let shared: &[&str] = match tasks.iter().all(|task| task.steps.is_empty()) {
            true => &["lib/ld.so", "etc/ld.so.conf.d", "etc/ld.so.cache"],
            false => &SHARED,
        };
        let shared: Vec<PathBuf> = shared.iter().map(|name| root.join(name)).collect();
        let kegs = kegs.into_iter().map(|keg| keg.path.as_path());
        let paths: Vec<&Path> = shared.iter().map(PathBuf::as_path).chain(kegs).collect();
        if let Err(error) = ferro_platform::flush_since(&paths, since) {
            tracing::warn!("what was done may not survive a power cut: {error}");
        }
    }

    /// Opens a line of the history, with what was there before.
    pub(crate) fn brew_begin(
        &mut self,
        action: &str,
        (name, version): (&str, &str),
        before: &Before,
    ) -> Result<i64, Error> {
        let before = before.to_json();
        Ok(self.db.begin_from(action, name, version, &before)?)
    }

    /// Closes the line of an operation that was done, and those that it undid.
    pub(crate) fn brew_done(
        &mut self,
        id: i64,
        detail: Option<&str>,
        undone: Option<&Vec<i64>>,
    ) -> Result<(), Error> {
        let undone = undone.map_or(&[][..], Vec::as_slice);
        if undone.is_empty() {
            return Ok(self.db.finish(id, TransactionStatus::Committed, detail)?);
        }
        // All or nothing: it would be undone twice, or never.
        self.db.together(|db| {
            db.finish(id, TransactionStatus::Committed, detail)?;
            for one in undone {
                db.mark_reverted(*one, id)?;
            }
            Ok(())
        })
    }

    /// Gives a package its new name in Homebrew's catalog.
    pub(crate) fn brew_rename(
        &mut self,
        place: &Place,
        former: &str,
        now: &str,
    ) -> Result<(), Error> {
        // Its service is known by the former name.
        if Manager::for_system(&place.prefix, &home()).stop(former)? {
            tracing::warn!(
                "the service of {former} was stopped: `ferro services start {now}` starts it under its new name"
            );
        }
        let version = place.prefix.active(former).map(|k| k.version);
        let id = self
            .db
            .begin("brew-rename", now, &version.unwrap_or_default())?;
        let renamed = pour::rename(&place.prefix, former, now);
        let (status, detail) = match &renamed {
            Ok(_) => (TransactionStatus::Committed, format!("from {former}")),
            Err(error) => (TransactionStatus::Failed, error.to_string()),
        };
        self.db.finish(id, status, Some(&detail))?;
        renamed?;
        self.brew_forget(former);
        self.brew_unkeep::<BrewFormula>(former);
        Ok(())
    }

    /// Makes this FERRO the only one changing the prefix, until the result is dropped.
    pub(crate) fn brew_alone(&self, place: &Place) -> Result<Alone, Error> {
        // `sudo` may leave the home of the user, and so these settings: the files it
        // would make here could no longer be changed without it.
        if let Some(homebrew) = &place.homebrew
            && homebrew.owner != 0
            && std::env::var_os("SUDO_UID").is_some()
            && discover::user() == Some(0)
        {
            let root = place.prefix.root().display();
            return Err(BrewError::Refused(format!(
                "{root} belongs to another user: run FERRO as this user, without sudo"
            ))
            .into());
        }
        let alone = pour::lock(&place.prefix)?;
        ferro_platform::watch([place.prefix.root(), &place.prefix.staging()]);
        Ok(alone)
    }

    /// The same, with what an interruption left put back in order. Everything that
    /// changes packages goes through here, before it looks at them.
    pub(crate) fn brew_settle(&self, place: &Place) -> Result<Alone, Error> {
        let alone = self.brew_alone(place)?;
        self.brew_recover(place)?;
        Ok(alone)
    }

    /// The same, before what an installation changes is looked at to plan it: a package or an
    /// application whose replacement was interrupted would seem not to be there, or to be
    /// damaged. Only when there is something to put back; nothing stays locked for it.
    pub fn brew_put_right(&mut self) -> Result<(), Error> {
        if !self.brew_is_interrupted()? {
            return Ok(());
        }
        self.brew_late = self.brew_cut_late()?;
        let place = self.brew_place()?;
        let held = self.lock.is_some();
        self.lock()?;
        let settled = self.brew_settle(&place);
        if !held {
            self.lock = None;
        }
        settled.map(drop)
    }

    /// Whether an operation on the packages of Homebrew was interrupted, or is under way.
    pub fn brew_is_interrupted(&self) -> Result<bool, Error> {
        Ok(self.brew_enabled() && pour::is_interrupted(&self.brew_place()?.prefix))
    }

    /// The same, for commands about packages that are installed. With nothing to put back in
    /// order, they are looked for before anything is written: the prefix may be of someone
    /// else, or not be there.
    fn brew_settle_for<'a>(
        &self,
        place: &Place,
        names: impl IntoIterator<Item = &'a str>,
    ) -> Result<Alone, Error> {
        if !pour::is_interrupted(&place.prefix) {
            for name in names {
                self.brew_need(name)?;
            }
        }
        self.brew_settle(place)
    }

    /// Puts back in order what an interruption left.
    pub(crate) fn brew_recover(&self, place: &Place) -> Result<(), Error> {
        for recovered in pour::recover(&place.prefix)? {
            tracing::warn!(
                "an operation on {} had been interrupted: {}",
                recovered.name,
                match recovered.version {
                    Some(version) => format!("{version} is in use"),
                    // A journal that cannot be read does not say.
                    None if !recovered.problems.is_empty() => "it is not undone yet".to_owned(),
                    None => "it is not installed".to_owned(),
                }
            );
            for problem in &recovered.problems {
                tracing::warn!(
                    "{}: {problem}: nothing of it is removed, and the next command tries again",
                    recovered.name
                );
            }
            for note in &recovered.notes {
                tracing::warn!("{}: {note}", recovered.name);
            }
        }
        let (prefix, linux) = (&place.prefix, place.tag.is_linux());
        let Some((since, tasks)) = unfinished::left(prefix) else {
            return Ok(unfinished::forget(prefix)?);
        };
        // As the installation itself: Homebrew may be removing one of them.
        let names: Vec<String> = tasks.iter().map(|task| task.name.clone()).collect();
        let locks = survey::locked(prefix, &names);
        if let Err(BrewError::Busy(name)) = &locks {
            tracing::warn!(
                "Homebrew is working on {name}: the next command finishes its installation"
            );
            return Ok(());
        }
        let mut caches = Caches::default();
        for task in &tasks {
            if !task.steps.is_empty() {
                tracing::warn!("the installation of {} is being finished", task.name);
            }
            let keg = prefix.keg(&task.name, &task.version);
            let context = steps_of(prefix, &keg, linux);
            if let Err(error) = steps::run_sharing(&context, &task.steps, &mut caches) {
                tracing::warn!("{}", step_note(&task.name, &error));
            }
        }
        if let Some(task) = tasks.last() {
            let keg = prefix.keg(&task.name, &task.version);
            for failed in caches.finish(&Context::new(prefix, &keg, linux)) {
                tracing::warn!("{}", unmade_note(&failed));
            }
        }
        let kegs: Vec<Keg> = tasks
            .iter()
            .map(|task| prefix.keg(&task.name, &task.version))
            .collect();
        let packages: Vec<_> = kegs.iter().zip(&tasks).collect();
        for (name, error) in self.brew_record(&packages, since) {
            tracing::warn!("`ferro verify` will not know the files of {name}: {error}");
        }
        self.brew_settled(place, &kegs, &tasks, since);
        Ok(unfinished::forget(prefix)?)
    }

    /// What each package of a plan is prepared with.
    fn brew_jobs<'a>(
        &self,
        prefix: &Prefix,
        plan: &'a Plan,
        index: Option<&'a Index>,
    ) -> Result<Vec<Job<'a>>, Error> {
        let arch = match self.platform.arch {
            Arch::Aarch64 => "arm64",
            Arch::X86_64 => "x86_64",
        };
        let time = ferro_db::now();
        let mut jobs = Vec::new();
        for step in &plan.steps {
            let formula = &step.formula;
            if let Some(kept) = &step.kept {
                let origin = Origin {
                    homebrew_version: &kept.homebrew_version,
                    on_request: step.on_request,
                    time,
                    arch,
                    dependencies: kept.needs.clone(),
                    theirs: step.theirs(),
                };
                let now = index.and_then(|index| index.get(&formula.name).ok().flatten());
                let now = now.and_then(|now| now.bottle);
                let current = now.is_some_and(|now| {
                    (formula.bottle.as_ref()).is_some_and(|bottle| bottle.sha256 == now.sha256)
                });
                jobs.push(Job {
                    formula,
                    origin,
                    current,
                });
                continue;
            }
            let index = index.ok_or(Error::NoHomebrew)?;
            let named = std::slice::from_ref(&formula.name);
            // Not what the namesake of one that is there would need.
            let needs = index.closure_but(named, |f| f.name != formula.name && stays(prefix, f))?;
            let needs = needs.into_iter().filter(|d| d.name != formula.name);
            // It is with the one that is there that this one goes.
            let needs = needs.map(|d| match prefix.installed(&d.name) {
                Some(here) if !plan::is_published(&here) => BrewFormula {
                    compatibility: here.receipt.compatibility(),
                    version: here.keg.version,
                    rebuild: 0,
                    ..d
                },
                _ => d,
            });
            jobs.push(Job {
                formula,
                current: true,
                origin: Origin {
                    homebrew_version: index.source_of(formula).homebrew_version(),
                    on_request: step.on_request,
                    time,
                    arch,
                    dependencies: needs
                        .map(|d| Need {
                            direct: formula.dependencies.contains(&d.name),
                            name: d.name,
                            version: d.version,
                            rebuild: d.rebuild,
                            compatibility: d.compatibility,
                        })
                        .collect(),
                    theirs: None,
                },
            });
        }
        Ok(jobs)
    }

    /// Downloads, verifies and prepares the packages of a plan, several at a time: all of
    /// them, or none.
    fn brew_stage(
        &self,
        place: &Place,
        plan: &Plan,
        progress: &mut dyn Progress,
    ) -> Result<Vec<Staged>, Error> {
        let count = plan.steps.len();
        let (staged, missing) = self.brew_stage_all(place, plan, false, progress)?;
        match missing.into_iter().next() {
            Some((_, error)) => Err(self.or_stopped(error, 0, count)),
            // Some may not have been begun.
            None => self.go_on(0, count).map(|()| staged),
        }
    }

    /// The same, with those that cannot be: their place in the plan, and why. `every`: the
    /// others are prepared all the same.
    pub(crate) fn brew_stage_all(
        &self,
        place: &Place,
        plan: &Plan,
        every: bool,
        progress: &mut dyn Progress,
    ) -> Result<(Vec<Staged>, Failed), Error> {
        let count = plan.steps.len();
        let parallel = self.brew_parallel().clamp(1, count.max(1));
        let downloader = self.downloader()?;
        let cache = ArtifactCache::new(self.paths.cache());
        let cache = self.config.cache.enabled.then_some(cache);
        let absent = |step: &plan::Step| {
            let digest = digest(&step.formula, step.theirs());
            let digest = digest.and_then(|digest| Sha256Hex::parse(digest).ok());
            !cache
                .as_ref()
                .zip(digest)
                .is_some_and(|(cache, digest)| cache.has(&digest))
        };
        let absent: Vec<bool> = plan.steps.iter().map(absent).collect();
        let downloads = absent.iter().filter(|absent| **absent).count();
        if count > 1 && downloads > 0 {
            progress.prefetching(downloads, parallel.min(downloads));
        }
        let index = self.brew_catalog(plan)?;
        let jobs = self.brew_jobs(&place.prefix, plan, index.as_ref())?;
        let downloads = self.paths.downloads();
        let workshop = Workshop {
            place,
            bottles: Bottles {
                downloader: &downloader,
                cache: cache.as_ref(),
                downloads: &downloads,
                addresses: self.brew_addresses(),
                tag: &place.tag,
                proofs: self.brew_proofs(&place.tag),
            },
            environments: (self.paths.environments().into_iter())
                .map(|environment| environment.root)
                .collect(),
        };
        let next = AtomicUsize::new(0);
        // One of them failed: the others are of no use.
        let stop = AtomicBool::new(false);
        let mut ready: Vec<Option<Staged>> = Vec::new();
        ready.resize_with(count, || None);
        let mut missing = Vec::new();
        std::thread::scope(|scope| {
            let (sender, receiver) = std::sync::mpsc::channel();
            for _ in 0..parallel {
                let sender = sender.clone();
                let (next, stop, jobs, workshop) = (&next, &stop, &jobs, &workshop);
                scope.spawn(move || {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= count
                            || stop.load(Ordering::Relaxed)
                            || workshop.bottles.downloader.is_stopped()
                        {
                            break;
                        }
                        let tell = |step| drop(sender.send(Said::Step(i, step)));
                        let staged = workshop.prepare(&jobs[i], &tell, &mut |received, total| {
                            let _ = sender.send(Said::Bytes(i, received, total));
                        });
                        let _ = sender.send(Said::Ready(i, staged));
                    }
                });
            }
            drop(sender);
            for said in receiver {
                let name = |i: usize| plan.steps[i].formula.name.as_str();
                match said {
                    Said::Step(i, step) if count == 1 => progress.step(name(i), step),
                    Said::Bytes(i, received, total) if count == 1 => {
                        progress.downloading(name(i), received, total);
                    }
                    Said::Bytes(i, received, total) => {
                        progress.receiving(name(i), received, total);
                    }
                    Said::Step(..) => {}
                    Said::Ready(i, result) => {
                        match absent[i] || result.is_err() {
                            _ if count == 1 => {}
                            true => progress.prefetched(name(i), result.is_ok()),
                            false => progress.step(name(i), Step::Cached),
                        }
                        match result {
                            Ok(staged) => ready[i] = Some(staged),
                            Err(error) => {
                                stop.store(!every, Ordering::Relaxed);
                                missing.push((i, error));
                            }
                        }
                    }
                }
            }
        });
        Ok((ready.into_iter().flatten().collect(), missing))
    }

    /// The catalog there is, which a plan needs unless it only puts packages back.
    pub(crate) fn brew_catalog(&self, plan: &Plan) -> Result<Option<Index>, Error> {
        // As the plan was made: with what they need in the last catalog for Intel Macs.
        let lasts = plan.steps.iter().filter(|step| step.kept.is_none());
        let lasts = lasts.filter(|step| step.formula.last.is_some()).count() > 0;
        let index = match self.brew_known() {
            Ok(Some(index)) if lasts => Some(index.taking_last(&today())),
            Ok(index) => index,
            Err(_) if plan.steps.iter().all(|step| step.kept.is_some()) => None,
            Err(error) => return Err(error),
        };
        match index.is_none() && plan.steps.iter().any(|step| step.kept.is_none()) {
            true => Err(Error::NoHomebrew),
            false => Ok(index),
        }
    }

    /// Keeps what is known of the packages about to be put in place.
    pub(crate) fn brew_keep_steps(&self, index: Option<&Index>, plan: &Plan) {
        let current = plan.steps.iter().filter(|step| step.kept.is_none());
        let current = current.map(|step| step.formula.clone()).collect();
        if let Some(index) = index {
            self.brew_keep(index, current);
        }
        // What another tap has is not to be mixed with what Homebrew has under the same name.
        let kept = |step: &&plan::Step| step.kept.is_some() && step.theirs().is_none();
        for step in plan.steps.iter().filter(kept) {
            let (name, version) = (&step.formula.name, &step.formula.version);
            // One that comes back at the version of today may not be kept yet.
            let same = |formula: &BrewFormula| formula.version == *version;
            if self.brew_kept::<BrewFormula>(name, version).is_none()
                && let Some(index) = index
                && let Some(formula) = index.get(name).ok().flatten().filter(same)
            {
                self.brew_keep(index, vec![formula]);
            }
            // This environment may not have it yet.
            self.brew_keep_other::<BrewFormula>(name, version);
        }
    }

    /// An installed package prepared again but not put in place, if the archive of this
    /// digest is one that Homebrew signed, today or when it was installed.
    pub(crate) fn brew_again(
        &self,
        installed: &Installed,
        digest: &str,
    ) -> Result<Option<Staged>, Error> {
        let name = &installed.keg.name;
        let same = |f: &BrewFormula| f.bottle.as_ref().is_some_and(|b| b.sha256 == digest);
        let version = &installed.keg.version;
        let current = self
            .brew_known()?
            .map(|index| index.describes(name, version));
        let current = current.transpose()?.flatten().filter(same);
        let (formula, kept) = if let Some(formula) = current {
            (formula, None)
        } else {
            let kept = self.brew_kept::<BrewFormula>(name, &installed.keg.version);
            let Some(kept) = kept.filter(|kept| same(&kept.entry)) else {
                return Ok(None);
            };
            let origin = plan::Kept {
                made: kept.made,
                homebrew_version: kept.homebrew_version,
                needs: installed.receipt.needs(),
                theirs: None,
            };
            (kept.entry, Some(origin))
        };
        let plan = Plan {
            steps: vec![plan::Step {
                formula,
                replaces: None,
                on_request: false,
                linking: pour::Linking::OptOnly,
                unlink: Vec::new(),
                kept,
            }],
            ..Plan::default()
        };
        let place = self.brew_place()?;
        let staged = self.brew_stage(&place, &plan, &mut ferro_installer::Silent);
        match staged {
            Ok(mut staged) => Ok(staged.pop()),
            Err(error @ Error::Stopped { .. }) => Err(error),
            // Its archive may no longer be anywhere: there is still what was put in place.
            Err(error) if plan.steps.iter().any(|step| step.kept.is_some()) => {
                tracing::warn!("{name}: the archive it came from cannot be had again: {error}");
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn brew_put(
        &self,
        place: &Place,
        step: &plan::Step,
        staged: Staged,
        overwrite: bool,
    ) -> Result<Placed, Error> {
        let formula = &step.formula;
        let (prefix, linux) = (&place.prefix, place.tag.is_linux());
        let home = home();
        let placement = Placement {
            formula,
            linking: step.linking,
            unlink: &step.unlink,
            overwrite,
            linux,
            home: &home,
        };
        let poured = pour::place(prefix, staged, &placement)?;
        let mut notes = Vec::new();
        if let Some(conflict) = &poured.conflict {
            notes.push(format!(
                "its commands are not linked: {} {}",
                conflict.path.display(),
                match &conflict.owner {
                    Some(owner) => format!("belongs to {}", owner.name),
                    None => format!(
                        "is not from Homebrew (`ferro brew link --overwrite {}` replaces it)",
                        formula.name
                    ),
                }
            ));
        }
        if let Some(links) = &poured.links {
            for (was, now) in &links.replaced {
                notes.push(format!("{} was moved to {}", was.display(), now.display()));
            }
        }
        for command in commands(&poured.keg.path) {
            if ferro_brew::link::is_ferro(prefix, &prefix.root().join("bin").join(&command)) {
                notes.push(format!(
                    "`{command}` stays FERRO's own; this one is {}",
                    prefix
                        .opt(&formula.name)
                        .join("bin")
                        .join(&command)
                        .display()
                ));
            }
        }
        for file in &poured.configuration {
            notes.push(format!(
                "your configuration is kept; the new default is {}",
                file.display()
            ));
        }
        let linked = poured.links.is_some();
        let commands = if linked {
            commands(&poured.keg.path)
        } else {
            Vec::new()
        };
        let package = BrewDone {
            name: formula.name.clone(),
            version: formula.version.clone(),
            replaces: step.replaces.clone(),
            on_request: step.on_request,
            linked,
            commands,
            unfinished: false,
            notes,
            caveats: formula
                .caveats
                .as_ref()
                .map(|text| text.replace("$HOMEBREW_PREFIX", &prefix.root().to_string_lossy())),
        };
        Ok(Placed {
            keg: poured.keg,
            previous: poured.previous,
            package,
        })
    }

    /// What has to be done once a package is in place. If it fails the package stays:
    /// it can be done again, and often only an accessory is missing.
    fn brew_finish(
        &self,
        place: &Place,
        step: &plan::Step,
        placed: &mut Placed,
        after: &mut After,
    ) {
        let formula = &step.formula;
        let (prefix, linux) = (&place.prefix, place.tag.is_linux());
        let home = home();
        let notes = &mut placed.package.notes;
        let context = steps_of(prefix, &placed.keg, linux);
        let later = after.later.contains(&formula.name);
        let last = if later { &[][..] } else { &formula.steps };
        match steps::run_sharing(&context, last, &mut after.caches) {
            Ok(messages) => notes.extend(messages),
            Err(error) => {
                notes.push(step_note(&formula.name, &error));
                placed.package.unfinished = true;
            }
        }
        let installed = prefix.installed(&formula.name);
        notes.extend(installed.and_then(|installed| lacking(prefix, &installed)));
        // A service goes on with the new version.
        if step.replaces.is_some()
            && let Some(service) = Service::read(formula, prefix, &home, linux)
        {
            let ready = || after.caches.make(&context);
            notes.extend(self.brew_goes_on(prefix, &service, &placed.keg, ready));
        }
        // One version back is kept; those before it go.
        let previous = placed.previous.as_deref();
        // As in Homebrew, both keep them all.
        let settings = self.brew_settings();
        let all = settings.is_set("NO_INSTALL_CLEANUP")
            || (self.brew_not_cleaned()).is_ok_and(|left| left.contains(&formula.name));
        let kegs = prefix.kegs(&formula.name);
        let versions: Vec<&str> = kegs.iter().map(|keg| keg.version.as_str()).collect();
        for keg in &kegs {
            if !all
                && keg.version != placed.keg.version
                && !is_left(&placed.keg.version, &versions, &keg.version)
                && needing(keg).is_empty()
                && Some(keg.version.as_str()) != previous
                && previous.is_some()
                && let Err(error) = pour::remove_version(prefix, keg)
            {
                notes.push(format!("{} {} stays: {error}", keg.name, keg.version));
            }
        }
        if !after.caches.wants(&formula.name) {
            after.unfinished.done(&formula.name);
        }
    }

    /// Restarts the service of a package whose version changed, if it is running; what there
    /// is to say of it. `ready`: what is to be done just before.
    pub(crate) fn brew_goes_on(
        &self,
        prefix: &Prefix,
        service: &Service,
        keg: &Keg,
        ready: impl FnOnce(),
    ) -> Vec<String> {
        let manager = Manager::for_system(prefix, &home());
        if !matches!(manager.state(&keg.name), State::Running { .. }) {
            return Vec::new();
        }
        ready();
        match manager.restart(service, keg) {
            Ok(messages) => {
                let mut notes = vec!["its service was restarted".to_owned()];
                notes.extend(messages);
                // The old version would run meanwhile, and the new one at the next login.
                notes.extend(
                    self.brew_service_refusal()
                        .map(|reason| crate::services::breaks(&keg.name, &reason)),
                );
                notes
            }
            Err(error) => vec![format!("its service was not restarted: {error}")],
        }
    }

    /// Does again what has to be done once a package is in place: the steps of the version
    /// that is installed, which are not those of another one.
    pub fn brew_postinstall(&mut self, name: &str) -> Result<Vec<String>, Error> {
        self.lock()?;
        let place = self.brew_place()?;
        let _alone = self.brew_settle_for(&place, [name])?;
        let installed = self.brew_need(name)?;
        let keg = &installed.keg;
        let unfinished = |reason: String| {
            Error::from(BrewError::Unfinished {
                name: keg.name.clone(),
                reason,
            })
        };
        if !plan::is_published(&installed) {
            let Some(formula) = self.brew_tap_told(keg) else {
                return Err(unfinished(plan::why_other(&installed)));
            };
            let _locks = survey::locked(&place.prefix, std::slice::from_ref(&keg.name))?;
            let context = steps_of(&place.prefix, keg, place.tag.is_linux()).of_another(true);
            return steps::run(&context, &formula.steps)
                .map_err(|error| unfinished(error.to_string()));
        }
        let index = self.brew_index();
        let _locks = survey::locked(&place.prefix, std::slice::from_ref(&keg.name))?;
        let Some((formula, kept)) = self.brew_described(index.as_ref().ok(), keg)? else {
            // Without a catalog, that is what is in the way.
            let (name, version) = (&keg.name, &keg.version);
            let now = match index?.get(name)? {
                Some(formula) => format!(
                    "Homebrew's catalog has {} now: `ferro upgrade {name}`",
                    formula.version
                ),
                None => "Homebrew no longer publishes it".to_owned(),
            };
            return Err(unfinished(format!(
                "nothing is kept of the steps of {version}, and {now}"
            )));
        };
        let context = Context::new(&place.prefix, keg, place.tag.is_linux());
        let mut messages: Vec<String> = Vec::new();
        if let Some(day) = kept {
            let from = kept_from(&keg.version, &day);
            messages.push(format!("{}: the steps are those of {from}", keg.name));
        }
        messages.extend(
            steps::run(&context, &formula.steps).map_err(|error| unfinished(error.to_string()))?,
        );
        Ok(messages)
    }

    // ----- Removing ----------------------------------------------------------------------

    /// Removes packages, all their versions. Without `force`, not those that others
    /// need.
    pub fn brew_uninstall(
        &mut self,
        names: &[String],
        force: bool,
    ) -> Result<Vec<Installed>, Error> {
        self.lock()?;
        let place = self.brew_place()?;
        let _alone = self.brew_settle_for(&place, names.iter().map(String::as_str))?;
        // Before looking at what needs them: Homebrew may be installing such a package.
        let going = names.iter().map(|name| Ok(self.brew_need(name)?.keg.name));
        let going = going.collect::<Result<Vec<_>, Error>>()?;
        let locks = survey::locked(&place.prefix, &going)?;
        let packages = self.brew_removal(names, force)?;
        let index = self.brew_known()?;
        for (i, package) in packages.iter().enumerate() {
            let removed = self.brew_remove(&place, package, index.as_ref(), &Undoes::default());
            if let Err(error) = removed {
                let done = packages[..i].iter();
                let done = done.map(|p| format!("{} {}", p.keg.name, p.keg.version));
                return Err(partly(done.collect(), "removed", error));
            }
        }
        drop(locks);
        Ok(packages)
    }

    /// The packages that uninstalling `names` removes, unless others need them.
    pub fn brew_removal(&self, names: &[String], force: bool) -> Result<Vec<Installed>, Error> {
        let mut packages: Vec<Installed> = Vec::new();
        for name in names {
            let package = self.brew_need(name)?;
            if !packages.iter().any(|p| p.keg.name == package.keg.name) {
                packages.push(package);
            }
        }
        if force {
            return Ok(packages);
        }
        let prefix = self.brew_place()?.prefix;
        let going: HashSet<&str> = packages.iter().map(|p| p.keg.name.as_str()).collect();
        // What each of those that stay needs, read once for all.
        let mut needed: HashMap<String, Vec<String>> = HashMap::new();
        let (all, casks) = (prefix.all(), self.cask_list()?);
        let index = self.brew_known()?;
        // What an old receipt does not say, the catalog does.
        let unsaid = all.iter().any(|p| p.receipt.needed().is_none())
            || casks.iter().any(|c| c.needed.is_none());
        let names = match unsaid {
            true => Some(Names::new(&prefix, index.as_ref(), &all, &casks)?),
            false => None,
        };
        let mut published = |needs: Vec<(String, bool)>, by: &str| {
            for (id, _) in needs {
                if let Some(name) = id.strip_prefix("homebrew/") {
                    let all = needed.entry(name.to_owned()).or_default();
                    all.push(by.to_owned());
                }
            }
        };
        if let Some(names) = &names {
            let stay = all.iter().filter(|p| !going.contains(p.keg.name.as_str()));
            for other in stay.filter(|p| p.receipt.needed().is_none()) {
                published(names.published(other)?, &other.keg.name);
            }
            for cask in casks.iter().filter(|cask| cask.needed.is_none()) {
                published(names.cask_published(cask)?, &cask.token);
            }
        }
        for other in &all {
            if !going.contains(other.keg.name.as_str()) {
                for name in prefix.dependencies(other) {
                    let by = needed.entry(name).or_default();
                    by.push(other.keg.name.clone());
                }
            }
        }
        for cask in &casks {
            for name in &cask.dependencies {
                needed
                    .entry(prefix.called_here(name))
                    .or_default()
                    .push(cask.token.clone());
            }
        }
        // What this Linux is too old to give, that no receipt names.
        if self.brew_place()?.tag.is_linux() && self.brew_lacks().any() {
            let mut own: Vec<String> = RUNTIME.map(str::to_owned).to_vec();
            let mut theirs = HashSet::new();
            while let Some(name) = own.pop() {
                let here = prefix.installed(&name).filter(|_| theirs.insert(name));
                own.extend(here.into_iter().flat_map(|here| prefix.dependencies(&here)));
            }
            let mut others = prefix.names();
            others.retain(|name| !theirs.contains(name) && !going.contains(name.as_str()));
            if !others.is_empty() {
                for name in RUNTIME {
                    needed
                        .entry(name.to_owned())
                        .or_insert_with(|| others.clone());
                }
            }
        }
        for package in &packages {
            let name = package.keg.name.as_str();
            if let Some(mut needed_by) = needed.remove(name) {
                needed_by.sort();
                needed_by.dedup();
                return Err(Error::BrewNeeded {
                    name: name.to_owned(),
                    needed_by,
                });
            }
        }
        Ok(packages)
    }

    /// `undoes`: the operations that removing it undoes.
    pub(crate) fn brew_remove(
        &mut self,
        place: &Place,
        package: &Installed,
        index: Option<&Index>,
        undoes: &Undoes,
    ) -> Result<(), Error> {
        let keg = &package.keg;
        let undone = undoes.packages.get(&keg.name);
        // For it to come back.
        if let Some(index) = index.filter(|_| plan::is_published(package)) {
            self.brew_keep_here(index, package);
        }
        // A service does not outlive its package.
        Manager::for_system(&place.prefix, &home()).stop(&keg.name)?;
        // What the catalog undoes is what another package did.
        let described = match is_other(&place.prefix, &keg.name) {
            true => None,
            false => self.brew_described_or_near(index, keg)?,
        };
        if let Some((formula, _)) = described {
            let context = Context::new(&place.prefix, keg, place.tag.is_linux());
            if let Err(error) = steps::uninstall(&context, &formula.steps) {
                tracing::warn!("{}: {error}", keg.name);
            }
        }
        let before = Before::of(&place.prefix, &keg.name).undoing(undone.is_some());
        let before = before.whole(undoes.whole);
        let id = self.brew_begin("brew-uninstall", (&keg.name, &keg.version), &before)?;
        if let Err(error) = pour::remove(&place.prefix, &keg.name) {
            let failed = TransactionStatus::Failed;
            self.db.finish(id, failed, Some(&error.to_string()))?;
            return Err(error.into());
        }
        self.brew_done(id, None, undone)?;
        self.brew_look_again(&place.prefix, &keg.name);
        self.brew_forget(&keg.name);
        self.brew_unkeep::<BrewFormula>(&keg.name);
        Ok(())
    }

    /// The packages that `HOMEBREW_NO_CLEANUP_FORMULAE` names, whatever name it gives them.
    fn brew_not_cleaned(&self) -> Result<HashSet<String>, Error> {
        let mut left = HashSet::new();
        for name in self.brew_settings().list("NO_CLEANUP_FORMULAE") {
            let short = name.rsplit('/').next().unwrap_or(name);
            let here = self.brew_installed(short)?;
            left.insert(here.map_or(short.to_owned(), |here| here.keg.name));
        }
        Ok(left)
    }

    /// The packages installed only for others that are gone.
    pub fn brew_orphans(&self) -> Result<Vec<Installed>, Error> {
        let place = self.brew_place()?;
        let all = place.prefix.all();
        let mut needed: HashSet<String> = HashSet::new();
        let mut waiting: Vec<String> = Vec::new();
        let left = self.brew_not_cleaned()?;
        for package in &all {
            // What was compiled here, or comes from elsewhere, was wanted by someone.
            if package.receipt.on_request()
                || package.pinned.is_some()
                || !package.receipt.poured_from_bottle()
                || left.contains(&package.keg.name)
            {
                waiting.push(package.keg.name.clone());
            }
            // Its next version may have to be compiled too.
            if !package.receipt.poured_from_bottle() {
                waiting.extend(compiled_with(&package.keg));
            }
        }
        if place.tag.is_linux() && self.brew_lacks().any() {
            waiting.extend(RUNTIME.map(str::to_owned));
        }
        let index = self.brew_known()?;
        let survey = survey::survey(&place.as_homebrew(), None, &today())?;
        let names = Names::new(&place.prefix, index.as_ref(), &all, &survey.casks)?;
        for cask in &survey.casks {
            waiting.extend(cask.dependencies.iter().cloned());
            // Its receipt does not say: what Homebrew says of it.
            if cask.needed.is_none() {
                let needs = names.cask_published(cask)?.into_iter();
                waiting.extend(needs.map(|(id, _)| id));
            }
        }
        // What each needs today, if its receipt is incomplete.
        // And the names they still have here, by those of the catalog.
        let mut today: HashMap<&str, Vec<String>> = HashMap::new();
        let mut former: HashMap<String, String> = HashMap::new();
        if let Some(index) = &index {
            for package in &all {
                let name = package.keg.name.as_str();
                match index.resolve(name)? {
                    Lookup::Formula(formula) if formula.name == name => {
                        today.insert(name, formula.dependencies);
                    }
                    Lookup::Renamed { formula, .. } => {
                        former.insert(formula.name, name.to_owned());
                        today.insert(name, formula.dependencies);
                    }
                    _ => {}
                }
            }
        }
        while let Some(name) = waiting.pop() {
            // By the name it has here, whatever it is called there.
            let id = names.package(&name)?;
            let name = id.trim_start_matches("homebrew/").to_owned();
            if !needed.insert(name.clone()) {
                continue;
            }
            if let Some(package) = all.iter().find(|p| p.keg.name == name) {
                waiting.extend(place.prefix.dependencies(package));
            }
            waiting.extend(today.remove(name.as_str()).unwrap_or_default());
            waiting.extend(former.get(&name).cloned());
        }
        Ok(all
            .into_iter()
            .filter(|p| !needed.contains(&p.keg.name))
            .collect())
    }

    /// Removes them. One that cannot be removed stays, with what it needs, and the others
    /// go all the same.
    pub fn brew_autoremove(&mut self) -> Result<(Vec<Installed>, Vec<Left>), Error> {
        let (mut removed, mut left) = (Vec::new(), Vec::new());
        if self.brew_orphans()?.is_empty() {
            return Ok((removed, left));
        }
        self.lock()?;
        let place = self.brew_place()?;
        let _alone = self.brew_settle(&place)?;
        let mut waiting = self.brew_orphans()?;
        let names: Vec<String> = waiting.iter().map(|p| p.keg.name.clone()).collect();
        let _locks = survey::locked(&place.prefix, &names)?;
        let index = self.brew_known()?;
        let needs: HashMap<String, Vec<String>> = waiting
            .iter()
            .map(|p| (p.keg.name.clone(), place.prefix.dependencies(p)))
            .collect();
        let needs = |one: &str, other: &str| {
            one != other
                && needs
                    .get(one)
                    .is_some_and(|all| all.iter().any(|n| n == other))
        };
        while !waiting.is_empty() {
            // What needs the others goes before them.
            let free = |name: &str| !waiting.iter().any(|p| needs(&p.keg.name, name));
            let next = waiting.iter().position(|p| free(&p.keg.name));
            let package = waiting.remove(next.unwrap_or_default());
            let name = &package.keg.name;
            let by = left.iter().find(|stays: &&Left| needs(&stays.name, name));
            let reason = match by {
                Some(by) => format!("{} needs it, and stays", by.name),
                None => {
                    match self.brew_remove(&place, &package, index.as_ref(), &Undoes::default()) {
                        Ok(()) => {
                            removed.push(package);
                            continue;
                        }
                        Err(error) => error.to_string(),
                    }
                }
            };
            left.push(Left {
                name: name.clone(),
                version: package.keg.version.clone(),
                reason,
                failed: true,
            });
        }
        Ok((removed, left))
    }

    /// Removes the versions kept to go back to; returns what they were.
    pub fn brew_cleanup(&mut self, dry_run: bool) -> Result<Vec<(String, String)>, Error> {
        self.brew_cleanup_of(&[], dry_run)
    }

    /// Removes the links of the prefix that lead nowhere and its empty directories, and says
    /// which; or which it would, with `dry_run`.
    pub fn brew_prune(&mut self, dry_run: bool) -> Result<Vec<PathBuf>, Error> {
        if dry_run {
            self.hold_to_look()?;
            return Ok(ferro_brew::link::prunable(&self.brew_place()?.prefix));
        }
        self.lock_to_clean()?;
        let place = self.brew_place()?;
        // No package at all: the prefix may not even be possible to write in.
        if !place.prefix.cellar().is_dir() {
            return Ok(Vec::new());
        }
        let _alone = self.brew_settle(&place)?;
        Ok(ferro_brew::link::prune(&place.prefix)?)
    }

    /// Removes what Homebrew left when it was stopped, or when another one worked at the same
    /// moment, and says where it was; or where it is, with `dry_run`.
    pub fn brew_clear(&mut self, dry_run: bool) -> Result<Vec<PathBuf>, Error> {
        if dry_run {
            self.hold_to_look()?;
        } else {
            self.lock_to_clean()?;
        }
        let place = self.brew_place()?;
        if !place.prefix.cellar().is_dir() {
            return Ok(Vec::new());
        }
        if dry_run {
            let found = halfway::halfway(&place.prefix);
            return Ok(found.into_iter().map(|one| one.path).collect());
        }
        let _alone = self.brew_settle(&place)?;
        // What was interrupted is put right now: what is left halfway may not be the same.
        let found = halfway::halfway(&place.prefix);
        let mut removed = Vec::new();
        for one in found {
            match halfway::remove(&place.prefix, &one) {
                Ok(()) => {
                    if let Some(name) = &one.package {
                        self.brew_look_again(&place.prefix, name);
                    }
                    removed.push(one.path);
                }
                Err(error) => tracing::warn!("{} stays: {error}", one.path.display()),
            }
        }
        Ok(removed)
    }

    /// The same of these packages alone; of none, of all.
    pub fn brew_cleanup_of(
        &mut self,
        names: &[String],
        dry_run: bool,
    ) -> Result<Vec<(String, String)>, Error> {
        let named = names.iter().map(|name| self.brew_need(name));
        let named = named.collect::<Result<Vec<_>, _>>()?;
        if dry_run {
            self.hold_to_look()?;
        } else {
            self.lock_to_clean()?;
        }
        let place = self.brew_place()?;
        // No package at all: the prefix may not even be possible to write in.
        if !place.prefix.cellar().is_dir() {
            return Ok(Vec::new());
        }
        let _alone = match dry_run {
            true => None,
            false => Some(self.brew_settle(&place)?),
        };
        let mut removed = Vec::new();
        let left = self.brew_not_cleaned()?;
        if let Some(name) = named.iter().find(|n| left.contains(&n.keg.name)) {
            return Err(BrewError::Refused(format!(
                "{} is not cleaned up: HOMEBREW_NO_CLEANUP_FORMULAE names it",
                name.keg.name
            ))
            .into());
        }
        for package in place.prefix.all() {
            if left.contains(&package.keg.name)
                || !names.is_empty() && !named.iter().any(|n| n.keg.name == package.keg.name)
            {
                continue;
            }
            let versions: Vec<&str> = package.others.iter().map(String::as_str).collect();
            // Not the one its user holds, nor the one other packages are led to.
            let kept = [package.pinned, place.prefix.in_opt(&package.keg.name)];
            for version in package.others.iter() {
                if kept.iter().flatten().any(|kept| kept == version) {
                    continue;
                }
                // Not one to go back to: `brew_clear` says what it is.
                if names.is_empty() && halfway::is_aside(&place.prefix, &package.keg.name, version)
                {
                    continue;
                }
                let (name, now) = (&package.keg.name, &package.keg.version);
                if is_left(now, &versions, version) {
                    continue;
                }
                let needing = needing(&place.prefix.keg(name, version));
                if !needing.is_empty() {
                    let by = needing.join(", ");
                    tracing::warn!("{name} {version} stays: it is needed by {by}");
                    continue;
                }
                if !dry_run {
                    let names = std::slice::from_ref(&package.keg.name);
                    let _locks = survey::locked(&place.prefix, names)?;
                    let keg = place.prefix.keg(&package.keg.name, version);
                    pour::remove_version(&place.prefix, &keg)?;
                }
                removed.push((package.keg.name.clone(), version.clone()));
            }
        }
        if !dry_run {
            self.brew_sweep(&place);
        }
        Ok(removed)
    }

    // ----- Versions ----------------------------------------------------------------------

    /// Goes back to a version still there (the one before an upgrade).
    pub fn brew_switch(&mut self, name: &str, version: &str) -> Result<Installed, Error> {
        self.lock()?;
        let place = self.brew_place()?;
        let _alone = self.brew_settle_for(&place, [name])?;
        let installed = self.brew_need(name)?;
        let name = installed.keg.name;
        if let Some(reason) = self.keg_refusal(&place.prefix.keg(&name, version)) {
            let version = version.to_owned();
            return Err(Error::NotActive {
                name,
                version,
                reason,
            });
        }
        let _locks = survey::locked(&place.prefix, std::slice::from_ref(&name))?;
        let before = Before::of(&place.prefix, &name);
        let id = self.brew_begin("brew-switch", (&name, version), &before)?;
        let switched = pour::switch(&place.prefix, &name, version);
        let (status, detail) = match &switched {
            Ok(_) => (
                TransactionStatus::Committed,
                format!("from {}", installed.keg.version),
            ),
            Err(error) => (TransactionStatus::Failed, error.to_string()),
        };
        self.db.finish(id, status, Some(&detail))?;
        switched?;
        self.brew_need(&name)
    }

    /// Holds a package at its version, or releases it.
    pub fn brew_pin(&mut self, name: &str, pin: bool) -> Result<Installed, Error> {
        self.lock()?;
        let place = self.brew_place()?;
        let _alone = self.brew_settle_for(&place, [name])?;
        let installed = self.brew_need(name)?;
        let names = std::slice::from_ref(&installed.keg.name);
        let _locks = survey::locked(&place.prefix, names)?;
        pour::pin(&place.prefix, &installed.keg, pin)?;
        self.brew_need(&installed.keg.name)
    }

    /// Writes down that the user wants a package for itself, or that it is only there for what
    /// needs it. Returns whether that is new.
    pub fn brew_ask_for(&mut self, name: &str, asked: bool) -> Result<bool, Error> {
        self.lock()?;
        let place = self.brew_place()?;
        let _alone = self.brew_settle_for(&place, [name])?;
        let mut installed = self.brew_need(name)?;
        let names = std::slice::from_ref(&installed.keg.name);
        let _locks = survey::locked(&place.prefix, names)?;
        if installed.receipt.on_request() == asked {
            return Ok(false);
        }
        installed.receipt.set_on_request(asked);
        installed.receipt.write(&installed.keg.path)?;
        Ok(true)
    }

    /// Links the commands and libraries of a package in the prefix, or takes them
    /// away (`opt/<name>` stays: other packages use it). Those that [`Self::brew_unlinked_for`]
    /// names give it their place.
    pub fn brew_link(
        &mut self,
        name: &str,
        link: bool,
        overwrite: bool,
    ) -> Result<Installed, Error> {
        self.lock()?;
        let place = self.brew_place()?;
        let _alone = self.brew_settle_for(&place, [name])?;
        let installed = self.brew_need(name)?;
        if link && installed.halfway {
            return Err(Error::Halfway(installed.keg.name));
        }
        let unlink = match link {
            true => self.brew_unlinked_for(&installed.keg.name)?,
            false => Vec::new(),
        };
        let mut names = unlink.clone();
        names.push(installed.keg.name.clone());
        let _locks = survey::locked(&place.prefix, &names)?;
        let kept = pour::relink(&place.prefix, &installed.keg, link, &unlink, overwrite)?;
        for (was, now) in kept {
            tracing::warn!("{} was moved to {}", was.display(), now.display());
        }
        self.brew_need(&installed.keg.name)
    }

    /// Why Homebrew does not link this one, that is not linked: macOS has it already, or it is
    /// not linked by default, unless it is with `force`.
    pub fn brew_not_linked(&self, name: &str, force: bool) -> Result<Option<String>, Error> {
        let installed = self.brew_need(name)?;
        let place = self.brew_place()?;
        // Without a catalog, what there is to know of it is not known: it links all the same.
        let known = self.brew_known().ok().flatten();
        let Some(index) = known.filter(|_| !installed.linked && plan::is_published(&installed))
        else {
            return Ok(None);
        };
        let name = &installed.keg.name;
        let Some(why) = index.get(name)?.and_then(|formula| formula.keg_only) else {
            return Ok(None);
        };
        Ok(match ferro_brew::api::keg_only_kind(&why) {
            ferro_brew::api::KegOnly::Version => None,
            ferro_brew::api::KegOnly::OfMacos if place.prefix.is_default(&place.tag) => {
                let opt = place.prefix.opt(name);
                Some(format!(
                    "{name} is not linked: {why}, and it would take its place. For your shell \
                     alone: export PATH=\"{}:$PATH\"",
                    opt.join("bin").display()
                ))
            }
            _ if force => None,
            _ => Some(format!(
                "{name} is not linked by default: {why}. `ferro brew link --force {name}` links it"
            )),
        })
    }

    /// The other versions of an installed package whose links go when it is linked, as
    /// `node` for `node@22`.
    pub fn brew_unlinked_for(&self, name: &str) -> Result<Vec<String>, Error> {
        let installed = self.brew_need(name)?;
        // Without a catalog, what there is to know of it is not known: it links all the same.
        let Ok(index) = self.brew_index() else {
            return Ok(Vec::new());
        };
        if installed.linked {
            return Ok(Vec::new());
        }
        let prefix = self.brew_place()?.prefix;
        let is_linked = |name: &str| prefix.installed(name).is_some_and(|other| other.linked);
        let unlinked = plan::unlinked_for(&index, &installed.keg.name, &is_linked)?;
        Ok(unlinked)
    }

    /// What [`Self::brew_link`] would link, or take out of the prefix, and what is in the way:
    /// nothing is changed.
    pub fn brew_link_preview(&self, name: &str, link: bool) -> Result<LinkPreview, Error> {
        let prefix = self.brew_place()?.prefix;
        let keg = self.brew_need(name)?.keg;
        if !link {
            let links = ferro_brew::link::links(&prefix, &keg);
            return Ok(LinkPreview {
                links,
                occupied: Vec::new(),
            });
        }
        // What only says that it is linked is not one of its files.
        let records = ["opt", "var/homebrew/linked"].map(|name| prefix.root().join(name));
        let mut links = ferro_brew::link::missing(&prefix, &keg)?;
        links.retain(|link| !records.iter().any(|record| link.starts_with(record)));
        let conflicts = ferro_brew::link::conflicts(&prefix, &keg)?;
        // What gives it its place is not in the way.
        let unlink = self.brew_unlinked_for(&keg.name)?;
        let (free, occupied): (Vec<_>, Vec<_>) = conflicts
            .into_iter()
            .partition(|c| c.owner.as_ref().is_some_and(|o| unlink.contains(&o.name)));
        if !free.is_empty() {
            links.extend(free.into_iter().map(|c| c.path));
            links.sort();
        }
        Ok(LinkPreview {
            links,
            occupied: occupied.into_iter().map(|c| c.path).collect(),
        })
    }

    /// The place that the versions of a package take.
    pub fn brew_size(&self, name: &str) -> Result<u64, Error> {
        let prefix = self.brew_place()?.prefix;
        Ok(size_of(&prefix.rack(&self.brew_need(name)?.keg.name)))
    }

    /// The place that an application takes, where it was put too.
    pub fn cask_size(&self, token: &str) -> Result<u64, Error> {
        let here = self.cask_installed(token)?;
        let token = here.map_or_else(|| token.to_owned(), |here| here.token);
        let room = self
            .brew_place()?
            .prefix
            .root()
            .join("Caskroom")
            .join(token);
        let read = |path: &Path| std::fs::read_dir(path).into_iter().flatten().flatten();
        let inside = read(&room).flat_map(|version| read(&version.path()));
        let links = inside.filter(|entry| entry.path().is_symlink());
        // What was put in place left a link here.
        let targets = links.filter_map(|link| std::fs::canonicalize(link.path()).ok());
        Ok(size_of(&room) + targets.map(|target| size_of(&target)).sum::<u64>())
    }
}

/// What linking a package, or taking it out of the prefix, comes to.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct LinkPreview {
    /// The links that would be made, or removed.
    pub links: Vec<PathBuf>,
    /// What is in the way.
    pub occupied: Vec<PathBuf>,
}

/// The names that `attempt` accepts together, and why each of the others is refused.
/// By halves: there are often none, or few, of these.
pub(crate) fn possible(
    names: &[String],
    attempt: &dyn Fn(&[String]) -> Result<(), Error>,
) -> (Vec<String>, Vec<(String, Error)>) {
    match (attempt(names), names) {
        (Ok(()), _) => (names.to_vec(), Vec::new()),
        (Err(error), [name]) => (Vec::new(), vec![(name.clone(), error)]),
        (Err(_), _) => {
            let (first, second) = names.split_at(names.len() / 2);
            let (mut good, mut refused) = possible(first, attempt);
            let (more, others) = possible(second, attempt);
            good.extend(more);
            refused.extend(others);
            (good, refused)
        }
    }
}

/// Whether what is installed under the name of `formula` is not the published one, and stays.
fn stays(prefix: &Prefix, formula: &BrewFormula) -> bool {
    let here = prefix.installed(&formula.name);
    here.is_some_and(|here| !plan::is_published(&here))
}

/// Whether there are packages, or applications, in `prefix`.
pub(crate) fn holds_something(prefix: &Prefix) -> bool {
    !prefix.names().is_empty() || ferro_brew::caskroom::any(prefix)
}

/// Whether what is installed under `name` is another package than Homebrew's own.
pub(crate) fn is_other(prefix: &Prefix, name: &str) -> bool {
    let here = prefix.installed(name);
    here.is_some_and(|here| plan::is_another(&here))
}

/// `error`, with what was done before it.
pub(crate) fn partly(done: Vec<String>, what: &'static str, error: Error) -> Error {
    if done.is_empty() {
        return error;
    }
    Error::BrewPartly {
        done,
        what,
        source: Box::new(error),
    }
}

/// Whether cleaning a package at the version `now` leaves its version `other`, as Homebrew
/// does: one that was compiled here from the newest sources, which nothing brings back; or,
/// beside such a one, the last of `others` that was published: they are in their order.
pub(crate) fn is_left(now: &str, others: &[&str], other: &str) -> bool {
    let head = |version: &str| version == "HEAD" || version.starts_with("HEAD-");
    let last = others.iter().rfind(|version| !head(version));
    match head(now) {
        true => last == Some(&other),
        false => head(other),
    }
}

/// What a package that was compiled here was compiled with, as its definition says, which
/// is in it: `depends_on "cmake" => [:build, :test]`.
fn compiled_with(keg: &Keg) -> Vec<String> {
    let definition = keg.path.join(".brew").join(format!("{}.rb", keg.name));
    let text = std::fs::read_to_string(definition).unwrap_or_default();
    let needs = text.lines().filter_map(|line| {
        let need = line.trim_start().strip_prefix("depends_on")?.trim_start();
        let quote = need.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (name, tags) = need[1..].split_once(quote)?;
        let is_build = tags.contains(":build");
        is_build.then(|| name.rsplit('/').next().unwrap_or(name).to_owned())
    });
    needs.collect()
}

/// What still needs a version, as its `.keepme` says: paths that are there.
pub(crate) fn needing(keg: &Keg) -> Vec<String> {
    let text = std::fs::read_to_string(keg.path.join(".keepme")).unwrap_or_default();
    let paths = text.lines().map(str::trim).filter(|path| !path.is_empty());
    let there = paths.filter(|path| Path::new(path).exists());
    there.map(str::to_owned).collect()
}

/// A package put in place, and what is known of it to finish its installation.
struct Placed {
    keg: Keg,
    /// The version it took over from.
    previous: Option<String>,
    package: BrewDone,
}

/// What comes after the packages of a plan.
struct After {
    unfinished: Unfinished,
    caches: Caches,
    /// Those whose last steps are not to be run.
    later: Vec<String>,
}

/// Where `ca-certificates` is in a plan, and the `openssl` after which its step is to
/// be done, if it comes with it: without one, that step leaves out the certificates
/// this system trusts, such as those of a company. `openssl` itself only makes a link to
/// them. Nothing of the sort on macOS, which has all the step uses.
fn certificates(steps: &[plan::Step], linux: bool) -> Option<(usize, usize)> {
    let place = |wanted: &dyn Fn(&plan::Step) -> bool| steps.iter().position(wanted);
    let certificates = place(&|s| s.formula.name == "ca-certificates")?;
    // Linked: the step looks for its command.
    let openssl =
        place(&|s| s.formula.name.starts_with("openssl@") && s.linking == pour::Linking::Full)?;
    (linux && openssl > certificates).then_some((certificates, openssl))
}

/// For the steps of `keg`, as whoever publishes it may do them.
fn steps_of<'a>(prefix: &'a Prefix, keg: &'a Keg, linux: bool) -> Context<'a> {
    let tap = keg.receipt().and_then(|receipt| receipt.tap());
    Context::new(prefix, keg, linux).of_another(tap.is_some_and(|tap| tap != "homebrew/core"))
}

fn step_note(name: &str, error: &StepError) -> String {
    format!("{error}. `ferro brew postinstall {name}` does it again")
}

fn unmade_note(failed: &Unmade) -> String {
    let again = failed.packages.last().map_or("", String::as_str);
    format!(
        "a cache shared by {} could not be made: {}. `ferro brew postinstall {again}` does it again",
        failed.packages.join(", "),
        failed.problem
    )
}

/// What the threads that prepare packages share.
struct Workshop<'a> {
    place: &'a Place,
    bottles: Bottles<'a>,
    /// Where each environment of FERRO is.
    environments: Vec<PathBuf>,
}

/// Where compiled packages come from, and where they are kept.
pub(crate) struct Bottles<'a> {
    pub downloader: &'a Downloader,
    pub cache: Option<&'a ArtifactCache>,
    pub downloads: &'a Path,
    pub addresses: Addresses,
    /// The system of the catalog.
    pub tag: &'a Tag,
    pub proofs: Proofs,
}

/// A compiled package, checked.
pub(crate) struct Archive {
    pub path: PathBuf,
    pub digest: Sha256Hex,
    /// It was not in the cache.
    pub downloaded: bool,
}

/// A package to prepare, and what its receipt will say.
struct Job<'a> {
    formula: &'a BrewFormula,
    origin: Origin<'a>,
    /// Homebrew has nothing newer of it, for what FERRO knows.
    current: bool,
}

impl Bottles<'_> {
    /// The compiled package of `formula`: the one of the cache, or downloaded; with what there
    /// is to say of who made it. `current`: it is the one Homebrew has now.
    pub(crate) fn get(
        &self,
        formula: &BrewFormula,
        theirs: Option<&Theirs>,
        current: bool,
        tell: &dyn Fn(Step),
        received: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<Archive, Error> {
        // Read, and not only seen: one that is damaged is downloaded again, as if it were new.
        let cached = || {
            let digest = Sha256Hex::parse(digest(formula, theirs)?).ok()?;
            self.cache?.lookup(&digest)
        };
        let bottle = Bottle::of(formula, theirs, self.tag);
        let Some(mut bottle) = bottle else {
            return match self.proofs.asks_again() {
                true => Err(self.proofs.none(&formula.name)),
                false => self.archive(formula, theirs, cached(), tell, received),
            };
        };
        bottle.current &= current;
        let cached = cached();
        if cached.is_some() && !self.proofs.asks_again() {
            return self.archive(formula, theirs, cached, tell, received);
        }
        let urls = match theirs {
            Some(theirs) => vec![theirs.source.url().to_owned()],
            None => self.addresses.of(formula, self.tag),
        };
        let usual = usual(&urls, self.downloader);
        // Both at the same time: neither needs the other.
        std::thread::scope(|scope| {
            let found = scope.spawn(|| self.proofs.find(&bottle, &urls, self.downloader));
            let archive = self.archive(formula, theirs, cached, tell, received);
            let found = found
                .join()
                .unwrap_or_else(|_| Found::Unreached("it stopped".to_owned()));
            let archive = archive?;
            let settled = self.proofs.settle(&bottle, &found, usual).and_then(|()| {
                let proofs = &self.proofs;
                proofs.settle_with_its_tap(&bottle, &found, self.downloader)
            });
            match settled {
                Ok(()) => Ok(archive),
                Err(error) => {
                    if archive.downloaded {
                        let _ = std::fs::remove_file(&archive.path);
                    }
                    Err(error)
                }
            }
        })
    }

    fn archive(
        &self,
        formula: &BrewFormula,
        theirs: Option<&Theirs>,
        cached: Option<PathBuf>,
        tell: &dyn Fn(Step),
        received: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<Archive, Error> {
        let bottle = |problem: String| BrewError::Bottle {
            name: formula.name.clone(),
            problem,
        };
        let urls = match theirs {
            Some(theirs) => vec![theirs.source.url().to_owned()],
            None => self.addresses.of(formula, self.tag),
        };
        if urls.is_empty() {
            let why = match formula.bottle {
                None => "there is none for this system",
                Some(_) => "the mirror of `HOMEBREW_ARTIFACT_DOMAIN` cannot be used",
            };
            return Err(bottle(why.to_owned()).into());
        }
        let digest = Sha256Hex::parse(digest(formula, theirs).unwrap_or_default())
            .map_err(|_| bottle("its digest cannot be read".to_owned()))?;
        let downloaded = cached.is_none();
        let path = match cached {
            Some(path) => {
                tell(Step::Cached);
                path
            }
            None => {
                tell(Step::Download);
                let path = self.downloads.join(digest.as_str());
                let mut urls = urls.iter().peekable();
                let file = loop {
                    let url = urls.next().map_or("", String::as_str);
                    let answer = self.downloader.known(url, &digest, &path, received);
                    // What a mirror does not have, or has wrong, is asked where it comes from.
                    match answer {
                        Ok(file) if file.sha256 != digest && urls.peek().is_some() => {
                            tracing::warn!("{url} is not what Homebrew signed: not used");
                            let _ = std::fs::remove_file(&path);
                        }
                        Err(error) if urls.peek().is_some() => {
                            tracing::debug!("{url}: {error}");
                        }
                        answer => {
                            let of = theirs.map_or("homebrew", |theirs| theirs.file.tap.as_str());
                            let of = format!("{of}/{}", formula.name);
                            break answer.map_err(|error| error.of(&of))?;
                        }
                    }
                };
                tell(Step::Verify);
                if file.sha256 != digest {
                    let _ = std::fs::remove_file(&path);
                    // Of the last catalog for Intel Macs, there is no signature of Homebrew.
                    let said = match (theirs, &formula.last) {
                        (Some(_), _) => "its formula says",
                        (None, Some(_)) => "the formula Homebrew had of it said",
                        (None, None) => "Homebrew signed",
                    };
                    return Err(bottle(format!(
                        "its SHA-256 is {}, and {said} {digest}",
                        file.sha256
                    ))
                    .into());
                }
                path
            }
        };
        Ok(Archive {
            path,
            digest,
            downloaded,
        })
    }
}

impl Workshop<'_> {
    fn prepare(
        &self,
        job: &Job<'_>,
        tell: &dyn Fn(Step),
        received: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<Staged, Error> {
        let formula = job.formula;
        let theirs = job.origin.theirs;
        let archive = (self.bottles).get(formula, theirs, job.current, tell, received)?;
        tell(Step::Extract);
        let place = self.place;
        // In this prefix, and in those FERRO made for its other environments.
        let racks = [place.prefix.rack(&formula.name)]
            .into_iter()
            .chain((self.environments.iter()).map(|root| Prefix::new(root).rack(&formula.name)));
        let twins = Twins::among(racks, &formula.version);
        let staged = pour::stage(
            &place.prefix,
            &place.tag,
            formula,
            &archive.path,
            &job.origin,
            twins,
        )?;
        if archive.downloaded {
            if let Some(cache) = self.bottles.cache
                && let Err(error) = cache.store(&archive.path, &archive.digest)
            {
                tracing::warn!("the package of {} is not kept: {error}", formula.name);
            }
            let _ = std::fs::remove_file(&archive.path);
        }
        Ok(staged)
    }
}

/// The SHA-256 of what is downloaded for a package.
fn digest<'a>(formula: &'a BrewFormula, theirs: Option<&'a Theirs>) -> Option<&'a str> {
    match theirs.map(|theirs| &theirs.source) {
        Some(Source::Archive { sha256, .. }) => Some(sha256),
        _ => formula.bottle.as_ref().map(|bottle| bottle.sha256.as_str()),
    }
}

/// The commands of a package.
fn commands(keg: &Path) -> Vec<String> {
    let mut commands: Vec<String> = ["bin", "sbin"]
        .iter()
        .filter_map(|directory| std::fs::read_dir(keg.join(directory)).ok())
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    commands.sort();
    commands.dedup();
    commands
}

/// The day Homebrew made this catalog.
pub(crate) fn made_on(index: &Index) -> String {
    ferro_model::format_date(index.generated_at())
}

/// Today, as in the catalog of Homebrew (`2026-12-23`).
pub fn today() -> String {
    ferro_model::format_date(ferro_db::now())
}

pub(crate) fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

#[cfg(test)]
mod tests;
