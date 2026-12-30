//! `ferro formula check`: whether formulas can be published. Each level has the one before
//! it: what they say (their format, their place, where their artifacts come from, the rules
//! their registry follows); `deep`, what their addresses give, on every platform; `run`, an
//! installation in a home that is thrown away, and their `[test]` commands. Everything is
//! checked and every problem is given: one bad formula does not hide the others.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use ferro_build::Isolation;
use ferro_cache::ArtifactCache;
use ferro_config::{Attestations, Paths, Sandbox};
use ferro_db::Database;
use ferro_downloader::Downloader;
use ferro_installer::{InstallError, Progress};
use ferro_model::{Binary, Dependency, Formula, PackageName, Platform, Version, parse_version};
use ferro_registry::{
    OFFICIAL_REGISTRY, Projects, RegistrySet, Withdrawal, carried, manifest, projects,
    read_registry, rules,
};
use ferro_security::printable;
use serde::Serialize;

use crate::bump::unfit;
use crate::followed::Lost;
use crate::plan::Roles;
use crate::policy::carried_problem;
use crate::tested::{Bench, NO_TEST, PackageTests, Trying, Work};
use crate::{Error, Ferro};

/// How far [`Ferro::check_formulas`] goes.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct CheckOptions {
    /// Download the artifacts of every platform, and look at them.
    pub deep: bool,
    /// Install for this platform and run the test commands; `deep` too.
    pub run: bool,
    /// With `run`: build from source what has no binary here.
    pub build: bool,
    /// The rules of the official registry, whatever the registry says.
    pub strict: bool,
    /// A registry, by its directory or its address: a formula it has, letter for letter, is
    /// neither downloaded nor run.
    pub against: Option<String>,
    /// Added registries that its packages may need, beside itself and the official one.
    pub with: Vec<String>,
    pub trying: Trying,
}

/// What a formula gives on a platform: `binary`, `build` or `none`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Given {
    pub platform: String,
    pub how: &'static str,
}

/// Where an artifact comes from, compared with the repository of its formula.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct ArtifactOrigin {
    pub url: String,
    pub origin: ferro_model::Origin,
}

/// An artifact that was downloaded.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct ArtifactCheck {
    pub url: String,
    /// The platforms it is for; none: a source.
    pub platforms: Vec<String>,
    pub problems: Vec<String>,
    /// Who built it, from its build attestation, verified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attested: Option<String>,
}

/// A file that was checked: a formula, or the withdrawal of a version.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct FormulaCheck {
    pub file: String,
    /// Nothing is wrong with it.
    pub valid: bool,
    pub withdrawal: bool,
    /// What is said is not of one of its files, but of the registry or the directory itself.
    pub registry: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Every problem, on one line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub problems: Vec<String>,
    /// What keeps nobody from using it for now.
    pub notes: Vec<String>,
    pub platforms: Vec<Given>,
    pub repository: Option<String>,
    pub provenance: Vec<ArtifactOrigin>,
    /// The files it writes itself in its package.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub adds: Vec<ferro_model::AddedText>,
    /// The registry it was compared with has the same: it was not looked at further.
    pub unchanged: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<ArtifactCheck>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tests: Option<PackageTests>,
}

impl FormulaCheck {
    /// Whether the registry is to be signed again, as its notes say.
    pub fn to_sign(&self) -> bool {
        self.registry && self.file.ends_with(manifest::MANIFEST) && !self.notes.is_empty()
    }

    /// Whether it is the file about the projects of the packages.
    pub fn about_projects(&self) -> bool {
        self.registry && Path::new(&self.file).file_name() == Path::new(projects::PLACE).file_name()
    }

    /// Whether it is the policy that the registry carries.
    pub fn is_a_policy(&self) -> bool {
        self.registry && Path::new(&self.file).file_name() == Path::new(carried::PLACE).file_name()
    }
}

/// A file to check.
struct Item {
    check: FormulaCheck,
    file: PathBuf,
    /// The registry it is in, and its path from there.
    registry: Option<(PathBuf, String)>,
    text: String,
    formula: Option<Formula>,
    /// What it is cannot be tried: it does not read, or its artifacts are not good.
    blocked: bool,
}

impl Item {
    fn new(shown: String, file: PathBuf, registry: Option<(PathBuf, String)>) -> Item {
        let withdrawal = file
            .extension()
            .is_some_and(|e| e == ferro_registry::withdrawn::EXTENSION);
        Item {
            check: FormulaCheck {
                file: shown,
                withdrawal,
                ..FormulaCheck::default()
            },
            file,
            registry,
            text: String::new(),
            formula: None,
            blocked: false,
        }
    }

    /// The registry itself, or a directory: `file` is what there is something to say of.
    fn about(file: PathBuf, registry: Option<(PathBuf, String)>) -> Item {
        let shown = printable(&file.display().to_string(), 1_000);
        let mut item = Item::new(shown, file, registry);
        (item.check.registry, item.check.withdrawal) = (true, false);
        item
    }

    /// A registry with a link cannot be signed, and nothing is read through it.
    fn linked(shown: String, file: PathBuf, place: (PathBuf, String)) -> Item {
        let problem = manifest::TrustError::Link(place.1.clone()).to_string();
        let mut item = Item::new(shown, file, Some(place));
        item.refuse(problem);
        item
    }

    /// Whether it is what the registry in `root` says of the projects of its packages.
    fn about_projects(&self) -> bool {
        self.is_at(projects::PLACE)
    }

    /// Whether it is the file of its registry that is at `place`.
    fn is_at(&self, place: &str) -> bool {
        (self.registry.as_ref()).is_some_and(|(_, relative)| relative == place)
    }

    fn refuse(&mut self, problem: impl Into<String>) {
        self.blocked = true;
        // Names of files, words of a formula: nothing a terminal obeys.
        let problem = problem.into();
        let clean = |c: char| if c.is_control() && c != '\n' { ' ' } else { c };
        self.check
            .problems
            .push(problem.chars().map(clean).collect());
    }
}

/// The formulas and withdrawals that `paths` name, files or directories, each once.
fn items_of(paths: &[PathBuf]) -> Vec<Item> {
    let mut items = Vec::new();
    for path in paths {
        if path.is_dir() {
            collect_in(path, &mut items);
        } else {
            let shown = path.display().to_string();
            // `formulas/*` names it too, and it is not a formula.
            let about = place_in(path).filter(|(_, relative)| {
                [projects::PLACE, carried::PLACE].contains(&&**relative)
                    && path.symlink_metadata().is_ok()
            });
            if let Some(place) = about {
                items.push(match is_link(path) {
                    true => Item::linked(shown, path.clone(), place),
                    false => Item::about(path.clone(), Some(place)),
                });
                continue;
            }
            // A link of a registry, named itself, is no more a file of it.
            if let Some(place) = place_of(path).filter(|_| is_link(path)) {
                items.push(Item::linked(shown, path.clone(), place));
                continue;
            }
            let registry = path.canonicalize().ok().and_then(|real| place_of(&real));
            items.push(Item::new(shown, path.clone(), registry));
        }
    }
    // A link does not stand for the file it leads to.
    let mut seen = HashSet::new();
    items.retain(|item| {
        let whole = match is_link(&item.file) {
            true => None,
            false => item.file.canonicalize().ok(),
        };
        seen.insert(whole.unwrap_or_else(|| item.file.clone()))
    });
    items
}

/// The registry `file` is in, and its path from there.
fn place_in(file: &Path) -> Option<(PathBuf, String)> {
    let directory = match file.parent()? {
        here if here == Path::new("") => Path::new("."),
        directory => directory,
    };
    let file = directory.canonicalize().ok()?.join(file.file_name()?);
    let root = registry_above(file.parent()?)?;
    let relative = file.strip_prefix(&root).ok()?.display().to_string();
    Some((root, relative))
}

/// The same, when FERRO reads a formula or a withdrawal there.
fn place_of(file: &Path) -> Option<(PathBuf, String)> {
    place_in(file).filter(|(_, relative)| {
        ferro_registry::is_formula(relative) || ferro_registry::is_withdrawal(relative)
    })
}

/// The text of a formula or of a withdrawal, as it is read in a registry: of a reasonable
/// size, and in a plain file. A link that the user names, and that no registry has, stands for
/// what it leads to.
pub(crate) fn text_of(file: &Path) -> Result<String, String> {
    let real = file.canonicalize().map_err(|error| error.to_string())?;
    ferro_registry::read_text(&real)
}

pub(crate) fn formula_of(file: &Path) -> Result<(String, Formula), Error> {
    let shown = file.display().to_string();
    let text = text_of(file).map_err(|problem| Error::Io {
        action: "read",
        path: shown.clone(),
        source: std::io::Error::other(problem),
    })?;
    let formula = ferro_formula::parse(&text, &shown)?;
    Ok((text, formula))
}

fn is_link(file: &Path) -> bool {
    file.symlink_metadata().is_ok_and(|kind| kind.is_symlink())
}

/// The formulas `paths` name, to be written, and whether each was named itself. A link in a
/// directory is left out, and one that is named is the file it leads to.
pub(crate) fn collect(paths: &[PathBuf]) -> Vec<(PathBuf, bool)> {
    let mut formulas = Vec::new();
    let mut seen = HashSet::new();
    for item in items_of(paths) {
        let named = paths.contains(&item.file);
        let formula = item.check.registry || item.file.extension().is_some_and(|e| e == "toml");
        let link = is_link(&item.file);
        let other = item.check.withdrawal || item.about_projects() || item.is_at(carried::PLACE);
        if !named && (link || !formula) || other {
            continue;
        }
        let file = match link {
            true => item.file.canonicalize().unwrap_or(item.file),
            false => item.file,
        };
        if seen.insert(file.canonicalize().unwrap_or_else(|_| file.clone())) {
            formulas.push((file, named));
        }
    }
    formulas
}

/// The registry that `directory` is, or is a part of: `formulas`, `formulas/<package>`.
pub(crate) fn registry_above(directory: &Path) -> Option<PathBuf> {
    let named = |path: &Path| path.file_name().is_some_and(|name| name == "formulas");
    let parent = directory.parent()?;
    if ferro_registry::is_registry(directory) {
        Some(directory.to_path_buf())
    } else if named(directory) {
        Some(parent.to_path_buf())
    } else {
        parent.parent().filter(|_| named(parent)).map(Into::into)
    }
}

fn collect_in(named: &Path, items: &mut Vec<Item>) {
    let shown = named.display().to_string();
    let Ok(directory) = named.canonicalize() else {
        items.push(Item::new(shown, named.to_path_buf(), None));
        return;
    };
    let root = registry_above(&directory);
    let from = match &root {
        // What is beside `formulas` is not of the registry.
        Some(root) if *root == directory => directory.join("formulas"),
        _ => directory.clone(),
    };
    let before = items.len();
    let mut pending = vec![from];
    while let Some(directory_) = pending.pop() {
        let entries = std::fs::read_dir(&directory_)
            .into_iter()
            .flatten()
            .flatten();
        for entry in entries {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                pending.push(path);
                continue;
            }
            let extension = path.extension().unwrap_or_default();
            let ours = extension == "toml" || extension == ferro_registry::withdrawn::EXTENSION;
            let file = named.join(path.strip_prefix(&directory).unwrap_or(&path));
            let shown = printable(&file.display().to_string(), 1_000);
            let relative = |root: &PathBuf| {
                let relative = path.strip_prefix(root).unwrap_or(&path);
                (root.clone(), relative.display().to_string())
            };
            let place = root.as_ref().map(relative);
            if kind.is_symlink() {
                if let Some(place) = place {
                    items.push(Item::linked(shown, file, place));
                }
                continue;
            }
            if !kind.is_file() {
                // Read, a pipe could keep everyone waiting.
                let mut item = Item::new(shown.clone(), file, place);
                item.refuse(format!("{shown}: it is not a plain file"));
                items.push(item);
                continue;
            }
            // What a later FERRO writes there is not a formula put in the wrong place.
            let known = |(_, relative): &(PathBuf, String)| relative == "formulas/REGISTRY.toml";
            let named = |(_, relative): &(PathBuf, String)| manifest::safe_path(relative);
            let ours = ours && !place.as_ref().is_some_and(known);
            if ours || !place.as_ref().is_none_or(named) {
                items.push(Item::new(shown, file, place));
            }
        }
    }
    items[before..].sort_by(|a, b| a.file.cmp(&b.file));
    // The registry of a company can hold nothing but its policy.
    let policy = root.as_ref().map(|root| root.join(carried::PLACE));
    if items.len() == before
        && let (Some(root), Some(policy)) = (&root, policy)
        && let Ok(from_here) = policy.strip_prefix(&directory)
        && (policy.symlink_metadata().is_ok() || carried::misnamed(root).is_some())
    {
        let place = (root.clone(), carried::PLACE.to_owned());
        items.push(Item::about(named.join(from_here), Some(place)));
    } else if items.len() == before {
        let mut item = Item::about(named.to_path_buf(), root.map(|root| (root, String::new())));
        item.refuse(format!("{shown}: there is no formula in it"));
        items.push(item);
    }
}

/// What is known of a registry while its files are checked.
struct Known {
    settings: rules::Settings,
    /// What is wrong with each of its files, as whoever signs it is told.
    found: manifest::Found,
    /// Those that are checked.
    asked: Vec<String>,
    delegates: bool,
}

impl Ferro {
    /// Checks the formulas `paths` name: files, or directories (a registry, or any other).
    /// Nothing that is installed here changes.
    pub fn check_formulas(
        &mut self,
        paths: &[PathBuf],
        options: &CheckOptions,
        progress: &mut dyn Progress,
    ) -> Result<Vec<FormulaCheck>, Error> {
        // Said before anything is downloaded.
        self.known_registries(&options.with)?;
        let isolation = match options.run {
            true => self.trying(options.trying)?,
            false => None,
        };
        let mut items = items_of(paths);
        let whole = paths.iter().any(|path| path.is_dir());
        let registries = registries_of(&mut items, whole);
        for item in &mut items {
            let known = item.registry.as_ref();
            let known = known.and_then(|(root, _)| registries.get(root));
            read(item, known, options.strict);
        }
        if options.deep || options.run {
            self.hold()?;
            if let Some(against) = &options.against {
                let same = self.texts_of(against)?;
                for item in &mut items {
                    item.check.unchanged = item.formula.is_some() && same.contains(&item.text);
                }
            }
            self.look_deeper(&mut items, options.run, progress)?;
        }
        if options.run {
            let mut sets: HashMap<Option<PathBuf>, (String, RegistrySet)> = HashMap::new();
            for item in &mut items {
                let Some(formula) = item.formula.take().filter(|_| !item.check.unchanged) else {
                    continue;
                };
                if item.blocked {
                    let why = "what is wrong with it comes first".to_owned();
                    item.check.tests = Some(not_run(&formula, why));
                    continue;
                }
                let root = item.registry.as_ref().map(|(root, _)| root.clone());
                let (name, set) = sets.entry(root).or_insert_with_key(|root| {
                    self.registries_beside(root.as_deref(), &options.with)
                });
                let trial = Trial {
                    registry: name,
                    registries: set,
                    isolation: isolation.as_ref(),
                    build: options.build,
                    attested: true,
                    trying: options.trying,
                };
                match self.try_formula(&formula, &trial, progress) {
                    Ok(tests) => {
                        item.check.problems.extend(problems_of(&tests));
                        item.check.tests = Some(tests);
                    }
                    Err(problem) => item.check.problems.push(problem),
                }
            }
            if let Err(error) = self.trim_cache() {
                tracing::warn!("the cache could not be trimmed: {error}");
            }
        }
        Ok(items
            .into_iter()
            .map(|item| {
                let mut check = item.check;
                check.valid = check.problems.is_empty();
                check.error = (!check.valid).then(|| check.problems.join("; "));
                check
            })
            .collect())
    }

    /// The texts of the formulas of a registry, by its directory or its address.
    fn texts_of(&self, source: &str) -> Result<HashSet<String>, Error> {
        let (kind, source) = crate::taps::classify(source)?;
        let fetched = match kind {
            ferro_model::TapKind::Local => None,
            kind => Some(Work(self.fetch("against", kind, &source)?)),
        };
        let directory = fetched.as_ref().map_or(Path::new(&source), |work| &work.0);
        if !ferro_registry::is_registry(directory) {
            return Err(Error::NotARegistry { origin: source });
        }
        let mut items = items_of(&[directory.to_path_buf()]);
        items.retain(|item| !item.blocked);
        let texts = items
            .iter()
            .map(|item| ferro_registry::read_text(&item.file));
        Ok(texts.filter_map(Result::ok).collect())
    }

    /// Downloads what the formulas give, on every platform, and looks at it: several
    /// artifacts at a time, thrown away one after the other. `keep`: those of this platform
    /// stay in the cache, to be installed.
    fn look_deeper(
        &self,
        items: &mut [Item],
        keep: bool,
        progress: &mut dyn Progress,
    ) -> Result<(), Error> {
        let downloader = self.downloader()?;
        let work = Work::new(
            self.paths
                .tmp()
                .join(format!("deep-{}", std::process::id())),
        )?;
        let cache =
            (keep && self.config.cache.enabled).then(|| ArtifactCache::new(self.paths.cache()));
        let mut found: Vec<(usize, Artifact, ArtifactCheck)> = {
            let mut jobs: Vec<(usize, &Formula, Artifact)> = Vec::new();
            for (index, item) in items.iter().enumerate() {
                if let Some(formula) = item.formula.as_ref().filter(|_| !item.check.unchanged) {
                    let artifacts = artifacts_of(formula).into_iter();
                    jobs.extend(artifacts.map(|artifact| (index, formula, artifact)));
                }
            }
            let parallel = (self.config.download.parallel as usize).clamp(1, jobs.len().max(1));
            if !jobs.is_empty() {
                progress.prefetching(jobs.len(), parallel);
            }
            let next = AtomicUsize::new(0);
            let (sender, receiver) = std::sync::mpsc::channel();
            let platform = self.platform;
            let mut done = std::thread::scope(|scope| {
                for number in 0..parallel {
                    let sender = sender.clone();
                    let (jobs, next, downloader) = (&jobs, &next, &downloader);
                    let (cache, place) = (cache.as_ref(), work.0.join(number.to_string()));
                    scope.spawn(move || {
                        loop {
                            let job = next.fetch_add(1, Ordering::Relaxed);
                            let Some((_, formula, artifact)) = jobs.get(job) else {
                                break;
                            };
                            let check = artifact.look(formula, downloader, &place, cache, platform);
                            let _ = sender.send((job, check));
                        }
                    });
                }
                drop(sender);
                let mut done: BTreeMap<usize, ArtifactCheck> = BTreeMap::new();
                for (job, check) in receiver {
                    let package = &jobs[job].1.package;
                    done.insert(job, check);
                    // Said once, when all that the formula gives is there and good.
                    let mut of_it = (jobs.iter().enumerate())
                        .filter(|(_, other)| other.0 == jobs[job].0)
                        .map(|(other, _)| done.get(&other));
                    if of_it.all(|check| check.is_some_and(|c| c.problems.is_empty())) {
                        progress.prefetched(&package.name, true);
                    }
                }
                done
            });
            jobs.into_iter()
                .enumerate()
                .filter_map(|(job, (index, _, artifact))| {
                    Some((index, artifact, done.remove(&job)?))
                })
                .collect()
        };
        for (index, artifact, check) in &mut found {
            let item = &mut items[*index];
            let Some(formula) = &item.formula else {
                continue;
            };
            if check.problems.is_empty() && self.config.security.attestations != Attestations::Off {
                self.look_at_attestations(formula, artifact, check, &downloader);
            }
            for problem in &check.problems {
                let problem = format!("{}: {problem}", check.url);
                item.blocked = true;
                item.check.problems.push(problem);
            }
            item.check.artifacts.push(check.clone());
        }
        Ok(())
    }

    /// The build attestation of an artifact, where there is one: a false one is a problem,
    /// and so is one that the formula names and that is not there.
    fn look_at_attestations(
        &self,
        formula: &Formula,
        artifact: &Artifact,
        check: &mut ArtifactCheck,
        downloader: &Downloader,
    ) {
        for (sha256, declared) in &artifact.digests() {
            let wanted = (artifact.url.clone(), sha256.clone(), declared.clone());
            match self.attest_artifact(formula, &wanted, downloader) {
                Ok(Some(text)) => {
                    let attestation = serde_json::from_str::<ferro_attest::Attestation>(&text);
                    check.attested = attestation.ok().map(|a| a.to_string());
                }
                Ok(None) => {
                    if let Some(declared) = declared {
                        let problem = format!(
                            "no attestation of it could be verified at {declared}, which the formula names"
                        );
                        check.problems.push(problem);
                    }
                }
                Err(error) => check.problems.push(error.to_string()),
            }
        }
    }

    /// Whether registries of these names were added here.
    pub(crate) fn known_registries(&self, names: &[String]) -> Result<(), Error> {
        let known = |name: &String| {
            let mut there = self.registries.registries().into_iter();
            there.any(|(other, _)| other == name)
        };
        let Some(name) = names.iter().find(|name| !known(name)) else {
            return Ok(());
        };
        let name = name.clone();
        // A name that is none could be the path of anything.
        let lost = match PackageName::new(&name) {
            Ok(_) => self.unused(&name)?,
            Err(_) => None,
        };
        Err(match lost {
            Some(Lost::Aside(why)) => Error::TapAside { name, why },
            _ => Error::UnknownTap(name),
        })
    }

    /// What someone who adds the registry in `root` has: its name, and it beside the
    /// official one and those `with` names. `root` is `None` for a formula alone.
    pub(crate) fn registries_beside(
        &self,
        root: Option<&Path>,
        with: &[String],
    ) -> (String, RegistrySet) {
        let Some(root) = root else {
            let set = self.registries.beside_official("file", None, with);
            return ("file".to_owned(), set);
        };
        let settings = rules::Settings::read(root).unwrap_or_default();
        let name = settings.name.filter(|name| PackageName::new(name).is_ok());
        let name = name.unwrap_or_else(|| "checked".to_owned());
        let set = self.registries.beside_official(&name, Some(root), with);
        (name, set)
    }

    /// Installs `formula` in a home that is thrown away, with what it needs, and runs its
    /// test commands there. What is installed here, and the history, do not change; only the
    /// cache is shared. `Err`: it cannot be installed, and why.
    pub(crate) fn try_formula(
        &self,
        formula: &Formula,
        trial: &Trial<'_>,
        progress: &mut dyn Progress,
    ) -> Result<PackageTests, String> {
        let package = &formula.package;
        if !formula.platform.supports(self.platform) {
            let why = format!("it is not published for {}", self.platform);
            return Ok(not_run(formula, why));
        }
        let said = |error: Error| error.to_string();
        let name = format!("check-{}", std::process::id());
        let work = Work::new(self.paths.tmp().join(&name)).map_err(said)?;
        let paths = Paths {
            root: work.0.join("ferro"),
            base: self.paths.base.clone(),
            // Its services, if it ever had some, would not be those of the user.
            profile: Some(name),
            // What is tried is not kept: no policy is asked.
            machine_policy: None,
        };
        paths.ensure().map_err(|e| e.to_string())?;
        let mut config = self.config.clone();
        config.homebrew.enabled = false;
        // The cache is that of the user: it is not for this home to say what is of use.
        config.cache.max_size_mb = 0;
        config.build.enabled = trial.build;
        if trial.attested {
            config.security.attestations = Attestations::Off;
        }
        config.build.sandbox = match trial.isolation {
            Some(_) => Sandbox::Required,
            None => Sandbox::Off,
        };
        let db = Database::open(&paths.db_file()).map_err(|e| said(e.into()))?;
        let mut home = Ferro {
            registries: trial.registries.clone(),
            ..Ferro::bare(paths, config, db, self.platform)
        };
        let fixed = (trial.registry.to_owned(), formula.clone());
        let fixed = HashMap::from([(package.name.clone(), vec![fixed])]);
        let cannot = |error: Error| match error {
            Error::Policy { name, reason } if name == package.name => {
                format!("it cannot be installed: {reason}")
            }
            error => format!("it cannot be installed: {error}"),
        };
        let plan = match home.plan_fixed(
            fixed,
            HashMap::new(),
            std::slice::from_ref(&package.name),
            Roles::default(),
        ) {
            Ok(plan) => plan,
            Err(error) => {
                return match self.not_here(formula, &error, trial) {
                    Some(why) => why.map(|why| not_run(formula, why)),
                    None => Err(cannot(error)),
                };
            }
        };
        if !trial.build
            && let Some(step) = plan.builds().next()
        {
            let built = &step.formula.package.name;
            let what = match *built == package.name {
                true => "it is built from source here".to_owned(),
                false => format!("it needs {built}, which is built from source here"),
            };
            return Ok(not_run(formula, format!("{what} (--build does it)")));
        }
        let installed = match home.install(&plan, progress) {
            Ok(installed) => installed,
            Err(error) => return Err(self.keep_logs(&home.paths, &cannot(error))),
        };
        let own = installed.iter().find(|p| p.name == package.name);
        let own = own.map_or(&[][..], |package| &package.bins);
        let bench = Bench::new(&home.paths, trial.isolation.cloned(), trial.trying.limit);
        let commands = formula.test.as_ref();
        let commands = commands.map_or(&[][..], |test| &test.commands);
        let tests = bench.run(own, commands, &work.0.join("home"));
        Ok(PackageTests {
            not_run: tests.is_empty().then(|| NO_TEST.to_owned()),
            tests,
            // What was withdrawn, and is tried all the same or was passed over.
            notes: plan.notes.clone(),
            ..not_run(formula, String::new())
        })
    }

    /// Why the package `name` cannot be installed when that is not a fault of its formula:
    /// nothing in it is for this machine, or it needs another registry. `Err`: what it needs
    /// is nowhere.
    fn not_here(
        &self,
        formula: &Formula,
        error: &Error,
        trial: &Trial<'_>,
    ) -> Option<Result<String, String>> {
        let name = formula.package.name.as_str();
        let nothing = |of: &str, what: String| match of == name {
            true => format!("it has {what}"),
            false => format!("it needs {of}, which has {what}"),
        };
        match error {
            Error::Install(InstallError::NoBinary { name: of, platform }) => {
                let what = format!("neither a binary nor a build for {platform}");
                Some(Ok(nothing(of, what)))
            }
            Error::Unsupported {
                name: of, platform, ..
            } => Some(Ok(nothing(of, format!("nothing for {platform}")))),
            Error::MissingDependency { dependency, .. } => {
                // The official registry may have it, for another FERRO.
                if trial.registry != OFFICIAL_REGISTRY
                    && let Some(why) = self.official_aside(dependency)
                {
                    return Some(Ok(format!("it needs {dependency}, and {why}")));
                }
                Some(self.another_has(formula, dependency, trial))
            }
            _ => None,
        }
    }

    /// Which registry added here has a version of `dependency` that would do for `formula`:
    /// the one to name with `--with`. `Err`: none has, and why.
    fn another_has(
        &self,
        formula: &Formula,
        dependency: &str,
        trial: &Trial<'_>,
    ) -> Result<String, String> {
        // By package that asks for it, among all that the formula leads to, what each of its
        // versions accepts.
        let mut needs: Vec<Vec<Dependency>> = Vec::new();
        let mut known = vec![formula.package.name.clone()];
        let mut left = vec![vec![formula]];
        while let Some(versions) = left.pop() {
            let mut accepted = Vec::new();
            for text in versions.iter().flat_map(|f| &f.dependencies.packages) {
                let Ok(needed) = Dependency::parse(text) else {
                    continue;
                };
                let name = needed.name.as_str();
                if name == dependency {
                    accepted.push(needed);
                } else if !known.iter().any(|known| known == name) {
                    known.push(name.to_owned());
                    let all = trial.registries.formulas().map(|(_, formula)| formula);
                    left.push(all.filter(|f| f.package.name == name).collect());
                }
            }
            if !accepted.is_empty() {
                needs.push(accepted);
            }
        }
        let fits = |version: &str| {
            let accepts = |v: &Version| needs.iter().all(|any| any.iter().any(|n| n.accepts(v)));
            parse_version(version).is_ok_and(|version| accepts(&version))
        };
        let others = || {
            let all = self.registries.formulas();
            all.filter(|(registry, formula)| {
                *registry != trial.registry && formula.package.name == dependency
            })
        };
        let mut taps: Vec<&str> = others()
            .filter(|(_, formula)| fits(&formula.package.version))
            .map(|(registry, _)| registry)
            .collect();
        taps.dedup();
        let none =
            format!("it needs {dependency}, which neither this registry nor the official one has");
        match taps.as_slice() {
            [tap] => {
                return Ok(format!(
                    "{none}; `{tap}` has it here (--with {tap} uses it)"
                ));
            }
            [first, ..] => {
                return Ok(format!(
                    "{none}; `{}` have it here: name one (--with {first}, for example)",
                    taps.join("`, `")
                ));
            }
            [] => {}
        }
        let mut withdrawn = self.registries.withdrawals().filter(|(registry, w)| {
            *registry != trial.registry
                && w.name == dependency
                && (w.is_whole() || fits(&w.version))
        });
        let more = match (withdrawn.next(), others().next()) {
            (Some((registry, withdrawal)), _) => format!("; {}", withdrawal.told(registry)),
            (None, Some((tap, _))) => format!("; `{tap}` has it here, but no version that fits"),
            (None, None) => String::new(),
        };
        Err(format!("it cannot be installed: {none}{more}"))
    }

    /// The logs of the builds of a home about to go, kept with those of this one; `said`,
    /// with where they are now.
    fn keep_logs(&self, home: &Paths, said: &str) -> String {
        let mut said = said.to_owned();
        let logs = std::fs::read_dir(home.logs())
            .into_iter()
            .flatten()
            .flatten();
        for log in logs.map(|entry| entry.path()) {
            let name = log.file_stem().unwrap_or_default().to_string_lossy();
            if !name.starts_with("build-") {
                continue;
            }
            let kept = self.paths.logs().join(format!("{name}-check.log"));
            if std::fs::copy(&log, &kept).is_ok() {
                said = said.replace(&log.display().to_string(), &kept.display().to_string());
            }
        }
        said
    }
}

/// How formulas are tried.
pub(crate) struct Trial<'a> {
    pub(crate) registry: &'a str,
    pub(crate) registries: &'a RegistrySet,
    /// `None`: the user accepted that there is none.
    pub(crate) isolation: Option<&'a Isolation>,
    pub(crate) build: bool,
    /// The build attestations were looked at already.
    pub(crate) attested: bool,
    pub(crate) trying: Trying,
}

/// What is wrong in `tests`, each on a line.
pub(crate) fn problems_of(tests: &PackageTests) -> Vec<String> {
    let failed = tests.tests.iter();
    failed
        .filter_map(|test| Some(format!("`{}`: {}", test.command, test.problem.as_ref()?)))
        .collect()
}

fn not_run(formula: &Formula, why: String) -> PackageTests {
    PackageTests {
        name: formula.package.name.clone(),
        version: formula.package.version.clone(),
        not_run: Some(why),
        ..PackageTests::default()
    }
}

/// The registries `items` are in. What is to be said of one itself, its settings or its
/// manifests, gets a line of its own; its signature when it is checked as a `whole`.
fn registries_of(items: &mut Vec<Item>, whole: bool) -> HashMap<PathBuf, Known> {
    let mut paths: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    for (root, relative) in items.iter().filter_map(|item| item.registry.as_ref()) {
        paths
            .entry(root.clone())
            .or_default()
            .push(relative.clone());
    }
    let mut known = HashMap::new();
    for (root, files) in paths {
        let mut about = |file: &str, said: &dyn Fn(&mut Item)| {
            let mut item = Item::about(root.join(file), None);
            said(&mut item);
            items.insert(0, item);
        };
        let settings = rules::Settings::read(&root).unwrap_or_else(|problem| {
            about(rules::SETTINGS, &|item| {
                item.refuse(format!("{}: {problem}", item.check.file));
            });
            rules::Settings::default()
        });
        if let Err(error) = manifest::check_manifests(&root) {
            about(manifest::MANIFEST, &|item| {
                item.refuse(format!("{}: {error}", item.check.file));
            });
        } else if whole
            && let Some((why, delegation)) = manifest::out_of_date(&root, ferro_db::now())
        {
            let how = delegation.map_or_else(String::new, |name| {
                format!(" (`ferro tap sign --delegation {name}`)")
            });
            let note = format!("to sign again before it is published{how}: {why}");
            about(manifest::MANIFEST, &|item| {
                item.check.notes.push(note.clone())
            });
        }
        look_at_what_projects_say(items, &root, whole);
        look_at_the_policy(items, &root);
        let entry = Known {
            settings,
            found: manifest::look_around(&root),
            asked: files,
            delegates: manifest::delegates(&root),
        };
        known.insert(root, entry);
    }
    known
}

/// Checks the file about the projects of the registry in `root`: a line of its own when it is
/// named, or when there is something to say of it.
fn look_at_what_projects_say(items: &mut Vec<Item>, root: &Path, whole: bool) {
    let its = |item: &Item| {
        item.about_projects() && item.registry.as_ref().is_some_and(|(of, _)| of == root)
    };
    let named = items.iter().position(its);
    // What it is was enough to refuse it: a link, a pipe.
    if named.is_some_and(|place| items[place].blocked) {
        return;
    }
    let (problem, notes) = match Projects::load(root) {
        Ok(None) => return,
        Ok(Some(said)) if whole || named.is_some() => (None, strangers(&said, root)),
        Ok(Some(_)) => return,
        Err(problem) => (Some(problem), Vec::new()),
    };
    let place = match named {
        Some(place) => place,
        None if problem.is_none() && notes.is_empty() => return,
        None => {
            items.insert(0, Item::about(root.join(projects::PLACE), None));
            0
        }
    };
    let item = &mut items[place];
    item.check.notes = notes;
    if let Some(problem) = problem {
        item.refuse(format!("{}: {problem}", item.check.file));
    }
}

/// Checks the policy that the registry in `root` carries for those who follow it: a line of its
/// own when it is named, or when nobody could follow it.
fn look_at_the_policy(items: &mut Vec<Item>, root: &Path) {
    let its = |item: &Item| {
        item.is_at(carried::PLACE) && item.registry.as_ref().is_some_and(|(of, _)| of == root)
    };
    let named = items.iter().position(its);
    // What it is was enough to refuse it: a link, a pipe.
    if named.is_some_and(|place| items[place].blocked) {
        return;
    }
    let signs = carried::delegation(root);
    let Some(problem) = carried_problem(root, signs.as_deref()) else {
        return;
    };
    let place = named.unwrap_or_else(|| {
        items.insert(0, Item::about(root.join(carried::PLACE), None));
        0
    });
    let item = &mut items[place];
    item.refuse(format!("{}: {problem}", item.check.file));
}

/// What the file about the projects names that the registry in `root` does not have: it is
/// said to nobody. A package that is withdrawn may come back.
fn strangers(said: &Projects, root: &Path) -> Vec<String> {
    let read = read_registry(root, manifest::delegates(root));
    let has = |name: &str| (read.formulas.iter()).any(|formula| formula.package.name == name);
    let had = |name: &str| read.withdrawals.iter().any(|w| w.name == name);
    let place = projects::PLACE;
    let mut notes = Vec::new();
    for (name, project) in &said.packages {
        if !has(name) && !had(name) {
            notes.push(format!(
                "{place} is about `{name}`, which this registry does not have"
            ));
        }
        let instead = project.instead.as_deref();
        if let Some(instead) = instead.filter(|i| !i.starts_with("homebrew/") && !has(i)) {
            notes.push(format!(
                "{place} says to use `{instead}` in place of `{name}`: this registry does not have it"
            ));
        }
    }
    notes
}

/// What the file says, without the network.
fn read(item: &mut Item, known: Option<&Known>, strict: bool) {
    if item.blocked || item.check.registry {
        return;
    }
    let relative = item.registry.as_ref().map(|(_, relative)| relative.clone());
    // What whoever signs the registry is told of a file.
    let told = |path: &String| -> Vec<String> {
        let found = known.map(|known| (&known.found, &known.asked));
        let of = found.into_iter().flat_map(|(found, asked)| {
            let others = found.others.iter().filter(|(file, _)| file == path);
            // The other file of the two is not checked, or has it.
            let pairs = found.pairs.iter();
            let pairs = pairs.filter(|(file, other, _)| file == path && !asked.contains(other));
            others
                .map(|(_, said)| said)
                .chain(pairs.map(|(_, _, said)| said))
        });
        of.cloned().collect()
    };
    if let Some(path) = relative.as_ref().filter(|path| !manifest::safe_path(path)) {
        for problem in told(path) {
            item.refuse(problem);
        }
        return;
    }
    match text_of(&item.file) {
        Ok(text) => item.text = text,
        Err(error) => {
            item.refuse(format!("cannot read {}: {error}", item.check.file));
            return;
        }
    }
    if let Some(path) = relative.as_deref()
        && !ferro_registry::is_formula(path)
        && !ferro_registry::is_withdrawal(path)
    {
        item.refuse(format!(
            "{path} is not read there: a formula belongs in formulas/<package>/"
        ));
        return;
    }
    if item.check.withdrawal {
        match Withdrawal::check(&item.text, &item.check.file) {
            Ok(withdrawal) => {
                item.check.name = Some(withdrawal.name);
                item.check.version = Some(withdrawal.version);
            }
            Err(problem) => item.refuse(format!("{}: {problem}", item.check.file)),
        }
    } else {
        match ferro_formula::parse(&item.text, &item.check.file) {
            Ok(formula) => item.formula = Some(formula),
            Err(error) => item.refuse(error.to_string()),
        }
    }
    if item.blocked {
        return;
    }
    if let (Some(path), Some(known)) = (&relative, known) {
        let mut misplaced = known.found.misplaced.iter();
        if let Some((_, problem)) = misplaced.find(|(file, _)| file == path) {
            match known.delegates {
                true => item.refuse(problem),
                false => item.check.notes.push(format!(
                    "{problem}. It is used as long as the registry delegates no package"
                )),
            }
        }
        for problem in told(path) {
            item.refuse(problem);
        }
    }
    let Some(formula) = &item.formula else { return };
    let package = &formula.package;
    let platforms = Ferro::formula_platforms(formula).into_iter();
    item.check.name = Some(package.name.clone());
    item.check.version = Some(package.version.clone());
    item.check.repository = package.repository.clone();
    item.check.adds = formula.added_texts();
    item.check.platforms = platforms
        .map(|(platform, how)| Given { platform, how })
        .collect();
    let binaries = formula.binaries.iter().map(|b| b.url.clone());
    let source = formula.source.as_ref().and_then(|s| s.url.clone());
    item.check.provenance = binaries
        .chain(source)
        .map(|url| {
            let origin = ferro_model::origin(&url, package.repository.as_deref());
            ArtifactOrigin { url, origin }
        })
        .collect();
    let settings = known.map(|known| &known.settings);
    if strict || settings.is_some_and(rules::Settings::strict) {
        let none = BTreeMap::new();
        let hosts = settings.map_or(&none, |settings| &settings.hosts);
        // What is asked of a registry keeps nobody from trying its formulas.
        item.check.problems.extend(rules::problems(formula, hosts));
    }
}

/// An address of a formula, with what it should give.
struct Artifact {
    url: String,
    /// For which platforms.
    binaries: Vec<Binary>,
    /// Its SHA-256 and its attestation, as a source.
    source: Option<(String, Option<String>)>,
}

/// The addresses of `formula`, each once: a file may be for several platforms.
fn artifacts_of(formula: &Formula) -> Vec<Artifact> {
    let mut artifacts: Vec<Artifact> = Vec::new();
    for binary in &formula.binaries {
        match artifacts.iter_mut().find(|a| a.url == binary.url) {
            Some(known) => known.binaries.push(binary.clone()),
            None => artifacts.push(Artifact {
                url: binary.url.clone(),
                binaries: vec![binary.clone()],
                source: None,
            }),
        }
    }
    let source = formula.source.as_ref();
    if let Some((url, sha256, attestation)) =
        source.and_then(|s| Some((s.url.clone()?, s.sha256.clone()?, s.attestation.clone())))
    {
        artifacts.push(Artifact {
            url,
            binaries: Vec::new(),
            source: Some((sha256, attestation)),
        });
    }
    artifacts
}

impl Artifact {
    /// The digests the formula gives it, each with the attestation it names.
    fn digests(&self) -> Vec<(String, Option<String>)> {
        let mut digests: Vec<(String, Option<String>)> = Vec::new();
        let binaries = self.binaries.iter();
        let all = binaries.map(|b| (b.sha256.clone(), b.attestation.clone()));
        for (sha256, attestation) in all.chain(self.source.clone()) {
            if !digests.iter().any(|(known, _)| *known == sha256) {
                digests.push((sha256, attestation));
            }
        }
        digests
    }

    /// Downloads it in `place`, which goes at the end, and compares it with the formula.
    fn look(
        &self,
        formula: &Formula,
        downloader: &Downloader,
        place: &Path,
        cache: Option<&ArtifactCache>,
        here: Platform,
    ) -> ArtifactCheck {
        let platforms = self.binaries.iter().map(|b| b.platform().to_string());
        let mut check = ArtifactCheck {
            url: self.url.clone(),
            platforms: platforms.collect(),
            problems: Vec::new(),
            attested: None,
        };
        let work = match Work::new(place.to_path_buf()) {
            Ok(work) => work,
            Err(error) => {
                check.problems.push(error.to_string());
                return check;
            }
        };
        let file = work.0.join("artifact");
        let digest = match downloader.download(&self.url, &file, &mut |_, _| {}) {
            Ok(downloaded) => downloaded.sha256,
            Err(error) => {
                check
                    .problems
                    .push(format!("it cannot be downloaded: {error}"));
                return check;
            }
        };
        for (sha256, _) in self.digests() {
            if !sha256.eq_ignore_ascii_case(digest.as_str()) {
                check.problems.push(format!(
                    "the file at this address is not, or is no longer, the one of the formula: its SHA-256 is {digest}, and the formula says {sha256}"
                ));
            }
        }
        if !check.problems.is_empty() {
            return check;
        }
        // The same said of several platforms is said once.
        let mut unfits: Vec<(String, Vec<String>)> = Vec::new();
        for binary in &self.binaries {
            let unpacked = Work(work.0.join("unpacked"));
            if let Some(problem) = unfit(formula, binary, &file, &unpacked.0) {
                let platform = binary.platform().to_string();
                match unfits.iter_mut().find(|(said, _)| *said == problem) {
                    Some((_, platforms)) => platforms.push(platform),
                    None => unfits.push((problem, vec![platform])),
                }
            }
        }
        for (problem, platforms) in unfits {
            let platforms = platforms.join(", ");
            check.problems.push(format!("for {platforms}: {problem}"));
        }
        // What is installed here, or built here.
        let is_here = match self.source {
            Some(_) => formula.binary_for(here).is_none(),
            None => self.binaries.iter().any(|b| b.platform() == here),
        };
        if let Some(cache) = cache.filter(|_| is_here && check.problems.is_empty())
            && let Err(error) = cache.store(&file, &digest)
        {
            tracing::warn!("{}: not kept in the cache: {error}", self.url);
        }
        check
    }
}
