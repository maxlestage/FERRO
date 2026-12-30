//! What a Homebrew has installed, and what FERRO will do of each thing. Nothing is
//! changed: the disk is read, the catalog is asked.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, TryLockError};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::{fmt, io};

use serde::Serialize;
use serde_json::{Map, Value};

use crate::fs::{failed, is_link, is_real_dir, present, resolved};
use crate::{BrewError, BrewFormula, Homebrew, Index, Installed, Lookup, Prefix, version};
use crate::{receipt, shellenv, valid_name};

/// What FERRO does of an installed formula.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(tag = "fate", rename_all = "snake_case")]
pub enum Fate {
    /// It is upgraded as any other package.
    Followed,
    /// It is upgraded under the name it has now.
    Renamed { to: String },
    /// Homebrew has it as an application now: it stays as it is, the user installs
    /// the other when they like.
    MovedToCask { to: String },
    /// It stays as it is, and works; FERRO neither upgrades it nor removes it unless
    /// asked to.
    Held { reason: Reason },
    /// There is no catalog to say.
    Unknown,
}

/// Why a package stays as it is.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reason {
    /// Compiled from the development version.
    Head { commit: Option<String> },
    /// Compiled with options the published package does not have.
    Options { options: Vec<String> },
    /// Its formula is a file of this machine.
    File,
    /// Its formula is in Ruby, in another source than Homebrew's own.
    Tap { tap: String },
    /// Homebrew publishes no precompiled package of it for this system.
    NoBottle,
    /// Homebrew no longer has it.
    Gone,
    /// Homebrew no longer installs it.
    Disabled {
        because: String,
        replacement: Option<String>,
    },
    /// Its name now leads to another formula, maybe of another major version.
    Alias { of: String, instead: Option<String> },
    /// It has a database that the version published now cannot read as it is.
    Data {
        directory: PathBuf,
        made_by: String,
        offered: String,
        instead: Option<String>,
    },
    /// Files of it belong to root, for a service started with `sudo`.
    Root { paths: Vec<PathBuf> },
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let instead = |f: &mut fmt::Formatter<'_>, name: &Option<String>| match name {
            Some(name) => write!(f, "; `{name}` goes on with this version"),
            None => Ok(()),
        };
        match self {
            Reason::Head { .. } => f.write_str("compiled from its development version"),
            Reason::Options { options } => {
                write!(f, "compiled with {}", options.join(" "))
            }
            Reason::File => f.write_str("installed from a file"),
            Reason::Tap { tap } => write!(f, "from {tap}, which FERRO does not read"),
            // Homebrew stopped compiling for them: it is not one package that is missing.
            Reason::NoBottle if cfg!(all(target_os = "macos", target_arch = "x86_64")) => {
                f.write_str("Homebrew no longer compiles it for Intel Macs")
            }
            Reason::NoBottle => f.write_str("no precompiled package for this system"),
            Reason::Gone => f.write_str("no longer in Homebrew"),
            Reason::Disabled {
                because,
                replacement,
            } => {
                write!(f, "disabled by Homebrew: {because}")?;
                match replacement {
                    Some(name) => write!(f, "; replaced by `{name}`"),
                    None => Ok(()),
                }
            }
            Reason::Alias { of, instead: name } => {
                write!(f, "its name now means {of}")?;
                instead(f, name)
            }
            Reason::Data {
                directory,
                made_by,
                offered,
                instead: name,
            } => {
                write!(
                    f,
                    "{} was made by version {made_by}, and {offered} is published",
                    directory.display()
                )?;
                instead(f, name)
            }
            Reason::Root { .. } => f.write_str("part of it belongs to root"),
        }
    }
}

/// An installed formula.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct Formula {
    pub name: String,
    pub version: String,
    /// The other versions still there.
    pub others: Vec<String>,
    /// Where its formula comes from; `None` when its receipt does not say.
    pub tap: Option<String>,
    /// Asked for by name, not only needed by another.
    pub on_request: bool,
    pub linked: bool,
    /// Linked or not against what Homebrew does by default: `Some(true)` for one it
    /// leaves out of the prefix. Known only with a catalog.
    pub link: Option<bool>,
    pub pinned: Option<String>,
    /// Compiled here rather than downloaded.
    pub compiled: bool,
    pub options: Vec<String>,
    /// Seconds since 1970.
    pub time: Option<i64>,
    pub dependencies: Vec<String>,
    /// The version Homebrew publishes now.
    pub offered: Option<String>,
    #[serde(flatten)]
    pub fate: Fate,
}

/// An installed application, font or command of the Caskroom.
#[derive(Clone, PartialEq, Debug, Default, Serialize)]
pub struct Cask {
    pub token: String,
    /// `None` when what Homebrew wrote about it is damaged.
    pub version: Option<String>,
    pub tap: Option<String>,
    pub on_request: bool,
    pub pinned: Option<String>,
    pub time: Option<i64>,
    /// What it put on the machine, as Homebrew writes it (`{"app":["Foo.app"]}`).
    pub artifacts: Vec<Value>,
    /// Where things go (`appdir`, `fontdir`…).
    pub directories: BTreeMap<String, String>,
    /// Those of them the user chose.
    pub chosen: BTreeMap<String, String>,
    /// The formulas it needs.
    pub dependencies: Vec<String>,
    /// The packages, then the casks, it needs, as [`Receipt::needed`](crate::Receipt::needed)
    /// gives them; `None` when its receipt does not say.
    #[serde(skip)]
    pub needed: Option<[Vec<(String, bool)>; 2]>,
    /// Whether its receipt tells which of them it names itself.
    #[serde(skip)]
    pub tells_direct: bool,
    /// It was a file: Homebrew does not publish it.
    #[serde(skip)]
    pub from_file: bool,
    /// An installation, or an upgrade, that was stopped left it so: its receipt, which comes
    /// last, is not there, or is the one of the version before.
    #[serde(skip)]
    pub halfway: bool,
}

/// Another source of formulas.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Tap {
    /// `user/repo`.
    pub name: String,
    /// `None` when packages come from it but it is no longer there.
    pub path: Option<PathBuf>,
    pub remote: Option<String>,
    /// How many installed packages come from it.
    pub installed: usize,
    /// The commands it adds to `brew`, which FERRO cannot run.
    pub commands: Vec<String>,
}

/// All that a Homebrew has.
#[derive(Clone, PartialEq, Debug, Default, Serialize)]
pub struct Survey {
    pub prefix: PathBuf,
    pub repository: Option<PathBuf>,
    pub formulas: Vec<Formula>,
    pub casks: Vec<Cask>,
    pub taps: Vec<Tap>,
    /// Former names of installed packages, and their names now.
    pub former: BTreeMap<String, String>,
    /// What interrupted installations left.
    pub incomplete: Vec<PathBuf>,
    /// Links to something that is gone.
    pub dangling: Vec<PathBuf>,
    /// Files among the commands that no package put there.
    pub foreign: Vec<PathBuf>,
}

fn entries(path: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths
}

fn name_of(path: &Path) -> &str {
    path.file_name().and_then(|n| n.to_str()).unwrap_or("")
}

/// Directories only: links are former names.
fn directories(path: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    entries(path)
        .into_iter()
        .filter(|p| !name_of(p).starts_with('.') && is_real_dir(p))
}

/// Reads all that `brew` has. `today` is `2026-12-23`.
pub fn survey(brew: &Homebrew, index: Option<&Index>, today: &str) -> Result<Survey, BrewError> {
    let prefix = &brew.prefix;
    let mut formulas = Vec::new();
    for installed in prefix.all() {
        formulas.push(formula(brew, index, today, &installed)?);
    }
    let casks: Vec<Cask> = directories(&brew.caskroom)
        .filter(|path| valid_name(name_of(path)))
        .map(|path| cask(prefix, &path))
        .collect();

    let mut former = BTreeMap::new();
    let mut incomplete = Vec::new();
    for rack in entries(prefix.cellar()) {
        let name = name_of(&rack);
        if name.starts_with('.') {
            continue;
        }
        if is_link(&rack) {
            let target = resolved(&rack);
            if target.parent() == Some(prefix.cellar()) && target.is_dir() {
                former.insert(name.to_owned(), name_of(&target).to_owned());
            }
        } else if rack.is_dir() {
            let kegs: Vec<PathBuf> = directories(&rack).collect();
            if kegs.is_empty() {
                incomplete.push(rack);
            } else {
                incomplete.extend(
                    kegs.into_iter()
                        .filter(|keg| !keg.join(crate::receipt::FILE).is_file()),
                );
            }
        }
    }

    let root = prefix.root();
    let dangling = [
        "opt",
        "var/homebrew/linked",
        "var/homebrew/pinned",
        "var/homebrew/pinned_casks",
        "bin",
        "sbin",
    ]
    .iter()
    .flat_map(|dir| entries(&root.join(dir)))
    .filter(|path| is_link(path) && !path.exists())
    .collect();

    Ok(Survey {
        prefix: root.to_path_buf(),
        repository: brew.repository.clone(),
        taps: taps(brew, &formulas, &casks),
        foreign: foreign(brew, &casks),
        former,
        incomplete,
        dangling,
        formulas,
        casks,
    })
}

fn formula(
    brew: &Homebrew,
    index: Option<&Index>,
    today: &str,
    installed: &Installed,
) -> Result<Formula, BrewError> {
    let Installed { keg, receipt, .. } = installed;
    let known = index.map(|i| i.resolve(&keg.name)).transpose()?;
    // The catalog is about homebrew/core only: elsewhere the same name is another
    // package.
    let fate = match own_reason(installed) {
        Some(reason) => Fate::Held { reason },
        None => {
            let fate = match (&known, index) {
                (Some(known), Some(index)) => published(brew, index, today, installed, known)?,
                _ => Fate::Unknown,
            };
            let paths = of_root(brew, installed);
            if paths.is_empty() || matches!(fate, Fate::Held { .. }) {
                fate
            } else {
                Fate::Held {
                    reason: Reason::Root { paths },
                }
            }
        }
    };
    let elsewhere = matches!(
        fate,
        Fate::Held {
            reason: Reason::File | Reason::Tap { .. } | Reason::Alias { .. }
        }
    ) || receipt.tap().is_some_and(|t| t != "homebrew/core");
    let current = match &known {
        Some(Lookup::Formula(formula) | Lookup::Renamed { formula, .. }) if !elsewhere => {
            Some(formula)
        }
        _ => None,
    };
    Ok(Formula {
        name: keg.name.clone(),
        version: keg.version.clone(),
        others: installed.others.clone(),
        tap: receipt.tap(),
        on_request: receipt.on_request(),
        linked: installed.linked,
        link: current
            .and_then(|f| (installed.linked == f.keg_only.is_some()).then_some(installed.linked)),
        pinned: installed.pinned.clone(),
        compiled: receipt.as_value().get("poured_from_bottle") == Some(&Value::Bool(false)),
        options: receipt.options(),
        time: receipt.time(),
        dependencies: receipt.dependencies(),
        offered: current.map(|f| f.version.clone()),
        fate,
    })
}

/// Why a package stays as it is, whatever Homebrew publishes.
fn own_reason(installed: &Installed) -> Option<Reason> {
    let Installed { keg, receipt, .. } = installed;
    let receipt_value = receipt.as_value();
    let source = receipt_value.get("source");
    if receipt.is_head() || keg.version == "HEAD" || keg.version.starts_with("HEAD-") {
        let commit = source
            .and_then(|s| s.get("scm_revision")?.as_str())
            .map(str::to_owned);
        return Some(Reason::Head { commit });
    }
    let options = receipt.options();
    if !options.is_empty() {
        return Some(Reason::Options { options });
    }
    match receipt.tap() {
        Some(tap) if tap == "homebrew/core" => None,
        Some(tap) => Some(Reason::Tap { tap }),
        None => receipt.from_file().then_some(Reason::File),
    }
}

/// What becomes of a package of homebrew/core.
fn published(
    brew: &Homebrew,
    index: &Index,
    today: &str,
    installed: &Installed,
    known: &Lookup,
) -> Result<Fate, BrewError> {
    let keg = &installed.keg;
    let held = |reason| Ok(Fate::Held { reason });
    let (formula, fate) = match known {
        Lookup::Unknown => return held(Reason::Gone),
        Lookup::Cask(token) => return Ok(Fate::MovedToCask { to: token.clone() }),
        // Only an alias: it moves to the next major version from one day to the next,
        // and would take the data of this one with it.
        Lookup::Formula(formula) if formula.name != keg.name => {
            return held(Reason::Alias {
                of: formula.name.clone(),
                instead: same_major(index, &keg.name, &keg.version, formula)?,
            });
        }
        Lookup::Formula(formula) => (formula, Fate::Followed),
        Lookup::Renamed { formula, .. } => (
            formula,
            Fate::Renamed {
                to: formula.name.clone(),
            },
        ),
    };
    if let Some(disabled) = formula
        .disabled
        .as_ref()
        .filter(|_| formula.is_disabled(today))
    {
        return held(Reason::Disabled {
            because: disabled.because.clone(),
            replacement: disabled.replacement.clone(),
        });
    }
    if formula.bottle.is_none() || formula.incompatible {
        return held(Reason::NoBottle);
    }
    for directory in data_directories(brew.prefix.root(), formula) {
        let made_by = made_by(&directory).unwrap_or_else(|| keg.version.clone());
        if major(&made_by) != major(&formula.version) {
            return held(Reason::Data {
                instead: same_major(index, &formula.name, &made_by, formula)?,
                directory,
                made_by,
                offered: formula.version.clone(),
            });
        }
    }
    Ok(fate)
}

fn major(version: &str) -> &str {
    version.split(['.', '_', '-']).next().unwrap_or(version)
}

/// The formula that goes on with `version`: `postgresql@17` for 17.4, `mysql@9.7`
/// for 9.5.
fn same_major(
    index: &Index,
    name: &str,
    version: &str,
    now: &BrewFormula,
) -> Result<Option<String>, BrewError> {
    let base = |name: &str| name.split('@').next().unwrap_or(name).to_owned();
    let mut candidates: BTreeSet<String> = now.versioned.iter().cloned().collect();
    candidates.insert(format!("{}@{}", base(name), major(version)));
    candidates.insert(now.name.clone());
    let mut best: Option<BrewFormula> = None;
    for candidate in candidates {
        if base(&candidate) != base(name) {
            continue;
        }
        let Some(formula) = index.get(&candidate)? else {
            continue;
        };
        // Data of a version is not read by an older one; the nearest is the safest.
        if major(&formula.version) == major(version)
            && version::compare(&formula.version, version).is_ge()
            && best
                .as_ref()
                .is_none_or(|b| version::compare(&formula.version, &b.version).is_lt())
        {
            best = Some(formula);
        }
    }
    Ok(best.map(|f| f.name))
}

/// The databases `formula` would find already made: where it keeps its own, and where
/// it takes it from when an older version kept it elsewhere (mariadb, in `mysql`).
fn data_directories(root: &Path, formula: &BrewFormula) -> Vec<PathBuf> {
    let place = |step: &Value, key: &str| {
        let place = step.get(key)?;
        let path = place
            .get("path")?
            .as_str()?
            .replace("{{formula_name}}", &formula.name)
            .replace("{{version.major}}", major(&formula.version));
        (place.get("base")?.as_str()? == "var").then(|| root.join("var").join(path))
    };
    let mut directories: Vec<PathBuf> = formula
        .steps
        .iter()
        .filter(|step| step.get("type").and_then(Value::as_str) == Some("init_data_dir"))
        .filter_map(|step| place(step, "path"))
        .collect();
    let former: Vec<PathBuf> = formula
        .steps
        .iter()
        .filter(|step| place(step, "target").is_some_and(|to| directories.contains(&to)))
        .filter_map(|step| place(step, "source"))
        .collect();
    directories.extend(former);
    directories.retain(|dir| fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some()));
    directories
}

/// The databases that `formula` would find made already, and the version that made each,
/// where it says it: an older version may not read what a newer one wrote.
pub fn data(root: &Path, formula: &BrewFormula) -> Vec<(PathBuf, Option<String>)> {
    let directories = data_directories(root, formula).into_iter();
    directories
        .map(|directory| {
            let made_by = made_by(&directory);
            (directory, made_by)
        })
        .collect()
}

/// Whether two versions are of the same major one, whose databases are the same.
pub fn is_same_major(one: &str, other: &str) -> bool {
    major(one) == major(other)
}

/// What a PostgreSQL database says of the version that made it.
fn made_by(directory: &Path) -> Option<String> {
    let text = fs::read_to_string(directory.join("PG_VERSION")).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Why this user can neither replace nor remove `installed`, when files of it are of root.
pub fn root_has(brew: &Homebrew, installed: &Installed) -> Option<Reason> {
    let paths = of_root(brew, installed);
    (!paths.is_empty()).then_some(Reason::Root { paths })
}

/// The files `sudo brew services start` gives to root, when they are: this user can
/// neither replace nor remove them.
fn of_root(brew: &Homebrew, installed: &Installed) -> Vec<PathBuf> {
    if brew.owner == 0 {
        return Vec::new();
    }
    let keg = &installed.keg;
    owned_by(
        &[
            keg.path.clone(),
            keg.path.join("bin"),
            keg.path.join("sbin"),
            brew.prefix.opt(&keg.name),
            brew.prefix.linked_record(&keg.name),
        ],
        0,
    )
}

fn owned_by(paths: &[PathBuf], user: u32) -> Vec<PathBuf> {
    paths
        .iter()
        .filter(|path| path.symlink_metadata().is_ok_and(|m| m.uid() == user))
        .cloned()
        .collect()
}

pub(crate) fn read_json(path: &Path) -> Map<String, Value> {
    match fs::read(path)
        .ok()
        .and_then(|t| serde_json::from_slice(&t).ok())
    {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// The version of a cask, from the path of what was saved when it was installed, and
/// that file.
pub(crate) fn installed_version(room: &Path, token: &str) -> Option<(String, PathBuf)> {
    // Not only the visible names: a version can start with a dot.
    let mut saves: Vec<PathBuf> = entries(&room.join(".metadata"))
        .iter()
        .flat_map(|version| entries(version))
        .collect();
    saves.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    // The latest one that has something: a Homebrew that was stopped may have only made the
    // directory of the next one.
    let (latest, saved) = saves.iter().find_map(|save| {
        let mut files = ["json", "internal.json", "rb"]
            .iter()
            .map(|kind| save.join("Casks").join(format!("{token}.{kind}")));
        Some((save, files.find(|file| file.is_file())?))
    })?;
    let version = name_of(latest.parent()?);
    (!version.is_empty()).then(|| (version.to_owned(), saved))
}

/// What Homebrew saved of a cask under its `former` name, with what each is under `name`:
/// its path, and what it says.
pub(crate) fn definitions(
    room: &Path,
    former: &str,
    name: &str,
) -> Vec<(PathBuf, PathBuf, Vec<u8>)> {
    let saves = entries(&room.join(".metadata"));
    let saves = saves.iter().flat_map(|version| entries(version));
    let kinds = ["json", "internal.json", "rb"];
    let all = saves.flat_map(|save| kinds.map(|kind| (save.join("Casks"), kind)));
    all.filter_map(|(directory, kind)| {
        let path = directory.join(format!("{former}.{kind}"));
        let mut text = fs::read(&path).ok()?;
        if kind == "rb" {
            let said = String::from_utf8_lossy(&text).into_owned();
            text = ["\"", "'"]
                .iter()
                .fold(said, |said, quote| {
                    let header = |token: &str| format!("cask {quote}{token}{quote} do");
                    said.replacen(&header(former), &header(name), 1)
                })
                .into_bytes();
        } else if let Ok(mut said) = serde_json::from_slice::<Map<String, Value>>(&text)
            && said.contains_key("token")
        {
            said.insert("token".to_owned(), name.into());
            text = serde_json::to_vec(&said).ok()?;
        }
        Some((path, directory.join(format!("{name}.{kind}")), text))
    })
    .collect()
}

/// The cask installed in `Caskroom/<token>`.
pub(crate) fn cask(prefix: &Prefix, room: &Path) -> Cask {
    let token = name_of(room).to_owned();
    let saved = installed_version(room, &token);
    let receipt = read_json(&room.join(".metadata").join(crate::receipt::FILE));
    let config = read_json(&room.join(".metadata/config.json"));

    let list = |value: Option<&Value>| {
        value
            .and_then(Value::as_array)
            .filter(|items| !items.is_empty())
            .cloned()
    };
    let artifacts = list(receipt.get("uninstall_artifacts"))
        .or_else(|| {
            let (_, file) = saved.as_ref()?;
            // The internal format is another one.
            if file.to_str()?.ends_with(".internal.json") {
                return None;
            }
            list(read_json(file).get("artifacts"))
        })
        .unwrap_or_default();

    let halfway = saved.as_ref().is_some_and(|(version, file)| {
        let told = receipt
            .get("source")
            .and_then(|s| s.get("version")?.as_str());
        match (receipt.is_empty(), told) {
            (false, told) => told.is_some_and(|told| told != version),
            // An older Homebrew wrote no receipt, and saved all of the definition: today's
            // leaves to the receipt what there is to remove.
            (true, _) => {
                let there = present(&room.join(".metadata").join(crate::receipt::FILE));
                let text = fs::read(file).unwrap_or_default();
                let little =
                    serde_json::from_slice(&text).is_ok_and(|saved: Map<String, Value>| {
                        saved.keys().all(|key| key == "url_specs")
                    });
                !there && little
            }
        }
    });

    let chosen = |kind: &str| -> BTreeMap<String, String> {
        config
            .get(kind)
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(key, value)| {
                let value = match value {
                    Value::String(text) => text.clone(),
                    // `languages`
                    Value::Array(items) => {
                        let texts: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
                        texts.join(",")
                    }
                    _ => return None,
                };
                Some((key.clone(), value))
            })
            .collect()
    };
    let mut directories = chosen("default");
    directories.extend(chosen("env"));
    directories.extend(chosen("explicit"));

    let pinned = entries(&prefix.root().join("var/homebrew/pinned_casks"))
        .iter()
        .map(|record| resolved(record))
        .find(|target| target.parent() == Some(room))
        .map(|target| name_of(&target).to_owned());
    let needs = receipt.get("runtime_dependencies");
    let needs = needs.filter(|needs| needs.is_object());
    let kinds = ["formula", "cask"];
    let needed = needs.map(|n| kinds.map(|kind| receipt::needed(n.get(kind))));
    let tells_direct = |n: &Value| kinds.iter().all(|kind| receipt::tells_direct(n.get(kind)));
    let tells_direct = needs.is_some_and(tells_direct);
    let formulas = needed.iter().flat_map(|[formulas, _]| formulas);
    Cask {
        version: saved.map(|(version, _)| version),
        tap: receipt
            .get("source")
            .and_then(|s| s.get("tap")?.as_str())
            .map(str::to_lowercase),
        on_request: receipt.get("installed_on_request") != Some(&Value::Bool(false)),
        time: receipt.get("time").and_then(Value::as_i64),
        dependencies: formulas.map(|(name, _)| name.clone()).collect(),
        needed,
        tells_direct,
        from_file: receipt::no_tap(&receipt),
        halfway,
        chosen: chosen("explicit"),
        token,
        pinned,
        artifacts,
        directories,
    }
}

impl Cask {
    /// Whether it is one of Homebrew's own: what comes from another tap, or a file, is
    /// another cask, even under the same name.
    pub fn is_published(&self) -> bool {
        let tap = self.tap.as_deref();
        !self.from_file && tap.is_none_or(|tap| tap == "homebrew/cask")
    }

    /// Its source, when it is another tap.
    pub fn other_tap(&self) -> Option<&str> {
        self.tap.as_deref().filter(|tap| *tap != "homebrew/cask")
    }

    /// Why nothing of Homebrew's catalog takes its place, when it is not of it.
    pub fn why_other(&self) -> String {
        match self.other_tap() {
            Some(tap) => format!("it comes from {tap}"),
            None => "it was installed from a file".to_owned(),
        }
    }

    /// Where its applications are.
    fn applications(&self) -> Vec<PathBuf> {
        let dir = self
            .directories
            .get("appdir")
            .map_or("/Applications", String::as_str);
        self.artifacts
            .iter()
            .filter_map(|artifact| {
                let items = artifact.get("app").or_else(|| artifact.get("suite"))?;
                let items = items.as_array()?;
                let target = items
                    .iter()
                    .find_map(|item| item.get("target")?.as_str())
                    .or_else(|| items.first()?.as_str())?;
                let target = Path::new(target);
                Some(if target.is_absolute() {
                    target.to_path_buf()
                } else {
                    Path::new(dir).join(target.file_name()?)
                })
            })
            .collect()
    }
}

/// Where the taps are: `<repository>/Library/Taps/<user>/homebrew-<repo>`.
fn taps(brew: &Homebrew, formulas: &[Formula], casks: &[Cask]) -> Vec<Tap> {
    let mut taps: BTreeMap<String, Tap> = BTreeMap::new();
    let repository = brew.repository.iter();
    for path in repository
        .flat_map(|r| directories(&r.join("Library/Taps")))
        .flat_map(|user| directories(&user))
    {
        let user = path.parent().map(name_of).unwrap_or_default();
        let repo = name_of(&path);
        let repo = ["homebrew-", "linuxbrew-"]
            .iter()
            .find_map(|p| repo.strip_prefix(p))
            .unwrap_or(repo);
        let name = format!("{user}/{repo}").to_lowercase();
        // `brew-hello` or `hello.rb`: both are `brew hello`.
        let commands = entries(&path.join("cmd"))
            .iter()
            .filter(|p| p.is_file() && !name_of(p).starts_with('.'))
            .filter_map(|p| p.file_stem()?.to_str())
            .map(|name| name.strip_prefix("brew-").unwrap_or(name).to_owned())
            .collect();
        taps.insert(
            name.clone(),
            Tap {
                remote: remote(&path),
                path: Some(path),
                installed: 0,
                commands,
                name,
            },
        );
    }
    // Those of Homebrew are its catalog, not sources of their own.
    taps.retain(|name, _| !is_own(name));
    let origins = formulas
        .iter()
        .map(|f| &f.tap)
        .chain(casks.iter().map(|c| &c.tap));
    for name in origins.flatten().filter(|name| !is_own(name)) {
        taps.entry(name.clone())
            .or_insert_with(|| Tap {
                name: name.clone(),
                path: None,
                remote: None,
                installed: 0,
                commands: Vec::new(),
            })
            .installed += 1;
    }
    taps.into_values().collect()
}

fn is_own(tap: &str) -> bool {
    matches!(tap, "homebrew/core" | "homebrew/cask")
}

/// The address a tap was cloned from, read in `.git/config`.
pub(crate) fn remote(tap: &Path) -> Option<String> {
    let text = fs::read_to_string(tap.join(".git/config")).ok()?;
    let mut in_origin = false;
    for line in text.lines().map(str::trim) {
        if let Some(section) = line.strip_prefix('[') {
            let section = section.split(']').next().unwrap_or("");
            in_origin = section
                .split_once(char::is_whitespace)
                .is_some_and(|(kind, name)| {
                    kind.eq_ignore_ascii_case("remote") && name.trim() == "\"origin\""
                });
        } else if in_origin
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            let url = value.trim().trim_matches('"');
            // `https://<token>@github.com/…`: a secret, not to be shown nor written.
            return Some(match url.split_once("://") {
                Some((scheme @ ("https" | "http"), rest)) => {
                    let host = rest.find('/').unwrap_or(rest.len());
                    let rest = match rest[..host].rfind('@') {
                        Some(at) => &rest[at + 1..],
                        None => rest,
                    };
                    format!("{scheme}://{rest}")
                }
                _ => url.to_owned(),
            });
        }
    }
    None
}

/// What is in `bin` and `sbin` without a package: installed by hand, by `npm -g` or
/// `gem`, or by other software on `/usr/local`.
fn foreign(brew: &Homebrew, casks: &[Cask]) -> Vec<PathBuf> {
    let root = brew.prefix.root();
    let mut homes = vec![
        brew.prefix.cellar().to_path_buf(),
        brew.caskroom.clone(),
        root.join("opt"),
        // `npm` itself comes with node, which puts it there.
        root.join("lib/node_modules/npm"),
    ];
    homes.extend(brew.repository.clone().filter(|r| r != root));
    homes.extend(casks.iter().flat_map(Cask::applications));
    let real: Vec<PathBuf> = homes.iter().filter_map(|h| h.canonicalize().ok()).collect();

    ["bin", "sbin"]
        .iter()
        .flat_map(|dir| entries(&root.join(dir)))
        .filter(|path| {
            let name = name_of(path);
            if is_real_dir(path) || matches!(name, ".DS_Store" | ".keepme") {
                return false;
            }
            if name == "brew" && (!is_link(path) || shellenv::is_shim(path)) {
                return !(shellenv::is_shim(path) || brew.repository.as_deref() == Some(root));
            }
            if !is_link(path) {
                return true;
            }
            let Ok(end) = path.canonicalize() else {
                // Said apart, as a link to something gone.
                return false;
            };
            let next = resolved(path);
            !homes.iter().any(|home| next.starts_with(home))
                && !real.iter().any(|home| end.starts_with(home))
        })
        .collect()
}

/// The locks of packages, held until this is dropped: neither `brew` nor another
/// FERRO changes them meanwhile.
#[derive(Debug)]
#[must_use = "the locks are released when this is dropped"]
pub struct Locks(Vec<File>);

impl Drop for Locks {
    fn drop(&mut self) {
        for file in &self.0 {
            // Not only closed: a program being started at this instant has a copy of
            // the open file, and would hold the lock with it.
            let _ = file.unlock();
        }
    }
}

fn locks(prefix: &Prefix) -> PathBuf {
    prefix.root().join("var/homebrew/locks")
}

/// Takes the locks Homebrew itself takes to change the formulas `names`, all or none,
/// without waiting. The standard library locks files as `flock(2)` does, on Linux and
/// on macOS, which is what Homebrew uses.
pub fn locked(prefix: &Prefix, names: &[String]) -> Result<Locks, BrewError> {
    lock_all(prefix, names, ".formula.lock")
}

/// The same for casks.
pub fn casks_locked(prefix: &Prefix, tokens: &[String]) -> Result<Locks, BrewError> {
    lock_all(prefix, tokens, ".cask.lock")
}

/// The lock of `brew update`.
pub(crate) fn update_locked(prefix: &Prefix) -> Result<Locks, BrewError> {
    lock_all(prefix, &["update".to_owned()], "").map_err(|problem| match problem {
        BrewError::Busy(_) => BrewError::Busy("its own update".to_owned()),
        other => other,
    })
}

fn lock_all(prefix: &Prefix, names: &[String], suffix: &str) -> Result<Locks, BrewError> {
    let dir = locks(prefix);
    fs::create_dir_all(&dir).map_err(failed("create", &dir))?;
    // In the same order for all: two FERRO cannot each hold what the other wants.
    let names: BTreeSet<&String> = names.iter().collect();
    // Each lock is an open file, as Homebrew looks for it. A terminal of macOS allows 256.
    if let Err(limit) = ferro_platform::allow_open_files(names.len()) {
        return Err(BrewError::Refused(format!(
            "{} packages are held at once, each by an open file, and this system allows {limit} \
             to a program (`ulimit -Hn`): raise that limit, or change fewer at once",
            names.len()
        )));
    }
    let mut held = Locks(Vec::new());
    for name in names {
        if !valid_name(name) {
            return Err(BrewError::Refused(format!(
                "`{name}` cannot be the name of a package"
            )));
        }
        held.0
            .push(lock(&dir.join(format!("{name}{suffix}")), name)?);
    }
    Ok(held)
}

fn lock(path: &Path, name: &str) -> Result<File, BrewError> {
    loop {
        if is_link(path) {
            return Err(failed("lock", path)(io::Error::other("it is a link")));
        }
        let file = ferro_platform::open_ordinary(path).map_err(failed("lock", path))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(BrewError::Busy(name.to_owned())),
            Err(TryLockError::Error(error)) => return Err(failed("lock", path)(error)),
        }
        // Removed and made again by another meanwhile: this lock would hold nothing.
        let same = |a: io::Result<fs::Metadata>, b: io::Result<fs::Metadata>| matches!((a, b), (Ok(a), Ok(b)) if (a.dev(), a.ino()) == (b.dev(), b.ino()));
        if same(file.metadata(), path.symlink_metadata()) {
            return Ok(file);
        }
    }
}

/// What Homebrew is working on now, by the locks that are held.
pub(crate) fn busy(prefix: &Prefix) -> Vec<String> {
    entries(&locks(prefix))
        .iter()
        .filter(|path| {
            // Taken and released at once; opened to read: nothing is made. A pipe would be
            // waited for.
            let file = path.is_file().then(|| File::open(path).ok());
            file.flatten().is_some_and(|file| match file.try_lock() {
                Ok(()) => file.unlock().is_err(),
                Err(error) => matches!(error, TryLockError::WouldBlock),
            })
        })
        .map(|path| {
            let name = name_of(path);
            if name == "update" {
                return "its own update".to_owned();
            }
            let name = name.strip_suffix(".lock").unwrap_or(name);
            [".formula", ".cask", ".download"]
                .iter()
                .find_map(|kind| name.strip_suffix(kind))
                .unwrap_or(name)
                .to_owned()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use ferro_model::{Arch, Os, Platform};
    use ferro_testkit::TempDir;
    use serde_json::json;

    use super::*;
    use crate::{Bottle, Catalog, Tag, api};

    const TODAY: &str = "2026-12-23";

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn homebrew(root: &Path) -> Homebrew {
        let prefix = Prefix::new(root);
        prefix.prepare().unwrap();
        Homebrew {
            caskroom: root.join("Caskroom"),
            repository: Some(root.join("Homebrew")),
            arch: None,
            // As root, everything here belongs to it: not what is tested.
            owner: 0,
            default: false,
            prefix,
        }
    }

    fn install(brew: &Homebrew, name: &str, version: &str, receipt: &Value) {
        let keg = brew.prefix.keg(name, version).path;
        write(&keg.join(crate::receipt::FILE), &receipt.to_string());
    }

    fn core() -> Value {
        json!({"poured_from_bottle": true, "source": {"tap": "homebrew/core", "spec": "stable"}})
    }

    fn index(dir: &Path) -> Index {
        let tag = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
        let bottle = Some(Bottle {
            sha256: "0".repeat(64),
            cellar: ":any".to_owned(),
            tag: None,
        });
        let formula = |name: &str, version: &str| BrewFormula {
            name: name.to_owned(),
            version: version.to_owned(),
            bottle: bottle.clone(),
            ..BrewFormula::default()
        };
        let data = |path: &str| {
            vec![json!({"path": {"base": "var", "path": path}, "type": "init_data_dir"})]
        };
        let versioned = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
        let catalog = Catalog {
            formulas: vec![
                formula("jq", "1.8.2"),
                formula("new", "3.0"),
                BrewFormula {
                    keg_only: Some("macOS has it".to_owned()),
                    ..formula("curl", "8.0")
                },
                BrewFormula {
                    bottle: None,
                    ..formula("source-only", "1.0")
                },
                BrewFormula {
                    disabled: Some(api::Retired {
                        date: "2026-01-01".to_owned(),
                        because: "unmaintained".to_owned(),
                        replacement: Some("jq".to_owned()),
                    }),
                    ..formula("old", "1.0")
                },
                BrewFormula {
                    versioned: versioned(&["postgresql@14", "postgresql@17"]),
                    ..formula("postgresql@19", "19.0")
                },
                BrewFormula {
                    steps: data("{{formula_name}}"),
                    ..formula("postgresql@17", "17.12")
                },
                formula("postgresql@14", "14.25"),
                BrewFormula {
                    steps: data("mysql"),
                    versioned: versioned(&["mysql@9.7", "mysql@8.4", "mysql@8.0"]),
                    ..formula("mysql", "26.10.0.1_1")
                },
                BrewFormula {
                    steps: vec![
                        json!({"source": {"base": "var", "path": "mysql"},
                            "target": {"base": "var", "path": "mariadb"}, "type": "symlink"}),
                        data("mariadb").remove(0),
                    ],
                    versioned: versioned(&["mariadb@12.3"]),
                    ..formula("mariadb", "13.1.2")
                },
                formula("mariadb@12.3", "12.3.4"),
                formula("mysql@9.7", "9.7.4.1"),
                formula("mysql@8.4", "8.4.13.1"),
                formula("mysql@8.0", "8.0.46_7"),
            ],
            aliases: [("postgresql".to_owned(), "postgresql@19".to_owned())].into(),
            renames: [("former".to_owned(), "new".to_owned())].into(),
            migrations: [
                ("azure-cli".to_owned(), "homebrew/cask".to_owned()),
                ("app".to_owned(), "homebrew/cask/application".to_owned()),
            ]
            .into(),
            ..Catalog::default()
        };
        let path = dir.join("index.db");
        Index::write(&path, &catalog, &tag).unwrap();
        Index::open(&path, &tag).unwrap().unwrap()
    }

    fn fate(survey: &Survey, name: &str) -> Fate {
        let formula = survey.formulas.iter().find(|f| f.name == name);
        formula.unwrap_or_else(|| panic!("no {name}")).fate.clone()
    }

    #[test]
    fn each_formula_has_its_fate() {
        let dir = TempDir::new("brew-survey");
        let root = &dir.path().join("p");
        let brew = homebrew(root);
        for name in [
            "jq",
            "former",
            "azure-cli",
            "app",
            "curl",
            "source-only",
            "old",
            "lost",
        ] {
            install(&brew, name, "1.0", &core());
        }
        install(&brew, "postgresql", "14.2", &core());
        install(
            &brew,
            "tool",
            "HEAD-1a2b",
            &json!({"source": {
            "tap": "acme/tools", "spec": "head", "scm_revision": "1a2b3c"}}),
        );
        install(
            &brew,
            "opts",
            "1",
            &json!({"used_options": ["--with-x"],
            "poured_from_bottle": false, "source": {"tap": "homebrew/core"}}),
        );
        install(&brew, "from-file", "1", &json!({"source": {"tap": null}}));
        // The same name as one of Homebrew's, from elsewhere.
        install(&brew, "new", "1", &json!({"source": {"tap": "Acme/Tools"}}));
        symlink("../Cellar/jq/1.0", root.join("opt/jq")).unwrap();
        symlink(
            "../../../Cellar/curl/1.0",
            root.join("var/homebrew/linked/curl"),
        )
        .unwrap();

        let index = index(dir.path());
        let survey = survey(&brew, Some(&index), TODAY).unwrap();
        assert_eq!(fate(&survey, "jq"), Fate::Followed);
        assert_eq!(fate(&survey, "former"), Fate::Renamed { to: "new".into() });
        let moved = |to: &str| Fate::MovedToCask { to: to.into() };
        assert_eq!(fate(&survey, "azure-cli"), moved("azure-cli"));
        assert_eq!(fate(&survey, "app"), moved("application"));
        let reason = |name: &str| match fate(&survey, name) {
            Fate::Held { reason } => reason,
            other => panic!("{name}: {other:?}"),
        };
        assert_eq!(reason("source-only"), Reason::NoBottle);
        assert_eq!(reason("lost"), Reason::Gone);
        assert!(matches!(reason("old"), Reason::Disabled { .. }));
        assert_eq!(
            reason("postgresql").to_string(),
            "its name now means postgresql@19; `postgresql@14` goes on with this version"
        );
        let commit = Some("1a2b3c".to_owned());
        assert_eq!(reason("tool"), Reason::Head { commit });
        assert_eq!(reason("opts").to_string(), "compiled with --with-x");
        assert_eq!(reason("from-file"), Reason::File);
        assert_eq!(
            reason("new"),
            Reason::Tap {
                tap: "acme/tools".into()
            }
        );

        let get = |name: &str| survey.formulas.iter().find(|f| f.name == name).unwrap();
        // Not linked though it could be, and linked though it is not by default.
        assert_eq!(get("jq").link, Some(false));
        assert_eq!(get("curl").link, Some(true));
        assert_eq!(get("jq").offered.as_deref(), Some("1.8.2"));
        assert_eq!(get("new").offered, None);
        assert_eq!(get("postgresql").offered, None);
        assert!(get("opts").compiled && !get("jq").compiled);

        // Without a catalog, what the disk says is said.
        let survey = super::survey(&brew, None, TODAY).unwrap();
        assert_eq!(fate(&survey, "jq"), Fate::Unknown);
        assert!(matches!(fate(&survey, "tool"), Fate::Held { .. }));
        let json = serde_json::to_value(&survey).unwrap();
        assert_eq!(json["formulas"][0]["fate"], "unknown");
    }

    #[test]
    fn a_receipt_that_says_nothing_is_not_one_of_a_file() {
        let dir = TempDir::new("brew-survey-old");
        let brew = homebrew(&dir.path().join("p"));
        // Before 2016, without `source`; then empty; then damaged.
        install(
            &brew,
            "jq",
            "1.0",
            &json!({"used_options": [], "HEAD": "x"}),
        );
        write(
            &brew.prefix.keg("curl", "1").path.join(crate::receipt::FILE),
            "",
        );
        write(
            &brew.prefix.keg("new", "1").path.join(crate::receipt::FILE),
            "{",
        );
        install(&brew, "old", "1", &json!({"tapped_from": "path or URL"}));
        let survey = survey(&brew, Some(&index(dir.path())), TODAY).unwrap();
        for name in ["jq", "curl", "new"] {
            assert_eq!(fate(&survey, name), Fate::Followed, "{name}");
        }
        assert_eq!(
            fate(&survey, "old"),
            Fate::Held {
                reason: Reason::File
            }
        );
    }

    #[test]
    fn a_database_keeps_its_version() {
        let dir = TempDir::new("brew-survey-data");
        let root = &dir.path().join("p");
        let brew = homebrew(root);
        let index = index(dir.path());
        install(&brew, "mysql", "9.5.0", &core());
        install(&brew, "postgresql@17", "17.4", &core());
        let survey = || super::survey(&brew, Some(&index), TODAY).unwrap();
        // Nothing made yet, or an empty directory: nothing to lose.
        fs::create_dir_all(root.join("var/mysql")).unwrap();
        assert_eq!(fate(&survey(), "mysql"), Fate::Followed);

        write(&root.join("var/mysql/ibdata1"), "");
        write(&root.join("var/postgresql@17/PG_VERSION"), "17\n");
        let after = survey();
        assert_eq!(fate(&after, "postgresql@17"), Fate::Followed);
        let Fate::Held { reason } = fate(&after, "mysql") else {
            panic!("followed")
        };
        assert_eq!(
            reason.to_string(),
            format!(
                "{} was made by version 9.5.0, and 26.10.0.1_1 is published; `mysql@9.7` goes on with this version",
                root.join("var/mysql").display()
            )
        );
        // What the database itself says counts more than what is installed.
        write(&root.join("var/postgresql@17/PG_VERSION"), "16\n");
        assert!(matches!(
            fate(&survey(), "postgresql@17"),
            Fate::Held { reason: Reason::Data { made_by, instead: None, .. } } if made_by == "16"
        ));
        // 8.0 goes on as 8.0, not as 8.4.
        let now = index.get("mysql").unwrap().unwrap();
        for (version, name) in [("8.0.33", "mysql@8.0"), ("8.1.0", "mysql@8.4")] {
            let found = same_major(&index, "mysql", version, &now).unwrap();
            assert_eq!(found.as_deref(), Some(name));
        }
        assert_eq!(same_major(&index, "mysql", "5.7.1", &now).unwrap(), None);

        // The new version would take the data from where the old one kept it.
        fs::remove_dir_all(root.join("var/mysql")).unwrap();
        install(&brew, "mariadb", "12.0.2", &core());
        assert_eq!(fate(&survey(), "mariadb"), Fate::Followed);
        write(&root.join("var/mysql/aria_log_control"), "");
        assert!(matches!(
            fate(&survey(), "mariadb"),
            Fate::Held { reason: Reason::Data { directory, instead: Some(instead), .. } }
                if directory == root.join("var/mysql") && instead == "mariadb@12.3"
        ));
    }

    #[test]
    fn files_of_root_are_seen() {
        let dir = TempDir::new("brew-survey-root");
        let mut brew = homebrew(dir.path());
        install(&brew, "jq", "1.0", &core());
        symlink("../Cellar/jq/1.0", dir.path().join("opt/jq")).unwrap();
        let me = fs::metadata(dir.path()).unwrap().uid();
        let keg = brew.prefix.keg("jq", "1.0").path;
        let paths = [keg.clone(), keg.join("bin"), brew.prefix.opt("jq")];
        assert_eq!(owned_by(&paths, me), [keg, brew.prefix.opt("jq")]);
        assert!(owned_by(&paths, me + 1).is_empty());
        // The Homebrew of someone else than root, with a keg of root.
        brew.owner = 1000;
        let held = matches!(
            fate(&survey(&brew, None, TODAY).unwrap(), "jq"),
            Fate::Held {
                reason: Reason::Root { .. }
            }
        );
        assert_eq!(held, me == 0);
    }

    #[test]
    fn casks_are_read_from_what_homebrew_kept() {
        let dir = TempDir::new("brew-survey-casks");
        let brew = homebrew(dir.path());
        let room = |token: &str| brew.caskroom.join(token).join(".metadata");
        let font = room("font-hack");
        write(
            &font.join("3.002/20250101000000.000/Casks/font-hack.json"),
            "{}",
        );
        write(
            &font.join("3.003/20261223101125.048/Casks/font-hack.json"),
            "{}",
        );
        write(
            &font.join(crate::receipt::FILE),
            &json!({
                "installed_on_request": false, "time": 5,
                "source": {"tap": "homebrew/cask", "version": "3.003"},
                "runtime_dependencies": {"formula": [{"full_name": "jq"}]},
                "uninstall_artifacts": [{"font": ["ttf/Hack-Bold.ttf"]}],
            })
            .to_string(),
        );
        write(
            &font.join("config.json"),
            r#"{"default":{"fontdir":"/a","appdir":"/b"},"env":{},"explicit":{"fontdir":"/c","languages":["fr","en"]}}"#,
        );
        // Before receipts; damaged; a former name.
        write(
            &room("aged").join("1.0/20250101000000.000/Casks/aged.json"),
            r#"{"artifacts":[{"app":["Aged.app"]}]}"#,
        );
        fs::create_dir_all(brew.caskroom.join("broken/1.0")).unwrap();
        symlink("aged", brew.caskroom.join("ancient")).unwrap();
        let pins = dir.path().join("var/homebrew/pinned_casks");
        fs::create_dir_all(&pins).unwrap();
        symlink("../../../Caskroom/aged/1.0", pins.join("aged")).unwrap();

        let casks = survey(&brew, None, TODAY).unwrap().casks;
        let tokens: Vec<_> = casks.iter().map(|c| c.token.as_str()).collect();
        assert_eq!(tokens, ["aged", "broken", "font-hack"]);
        let [aged, broken, font] = &casks[..] else {
            panic!()
        };
        assert_eq!(aged.version.as_deref(), Some("1.0"));
        assert_eq!(aged.pinned.as_deref(), Some("1.0"));
        assert_eq!(aged.applications(), [Path::new("/Applications/Aged.app")]);
        assert!(aged.on_request);
        assert_eq!(broken.version, None);
        assert_eq!(font.version.as_deref(), Some("3.003"));
        assert_eq!(font.artifacts, [json!({"font": ["ttf/Hack-Bold.ttf"]})]);
        assert_eq!(font.directories["fontdir"], "/c");
        assert_eq!(font.directories["appdir"], "/b");
        assert_eq!(font.chosen["languages"], "fr,en");
        assert_eq!(font.dependencies, ["jq"]);
        assert!(!font.on_request && font.pinned.is_none());
    }

    #[test]
    fn taps_are_read_without_their_secrets() {
        let dir = TempDir::new("brew-survey-taps");
        let brew = homebrew(dir.path());
        let taps = dir.path().join("Homebrew/Library/Taps");
        let tool = taps.join("acme/homebrew-tools");
        write(
            &tool.join(".git/config"),
            "[remote \"fork\"]\n\turl = https://no\n[Remote \"origin\"]\n\tfetch = x\n\tURL = https://me:secret@git.example.com/a@b.git\n",
        );
        write(&tool.join("cmd/brew-hello.rb"), "");
        write(&tool.join("cmd/bye.rb"), "");
        write(&tool.join("cmd/lib/part.rb"), "");
        write(&taps.join("homebrew/homebrew-core/.git/config"), "");
        fs::create_dir_all(taps.join("acme/homebrew-plain")).unwrap();
        install(&brew, "foo", "1", &json!({"source": {"tap": "acme/tools"}}));
        install(&brew, "bar", "1", &json!({"source": {"tap": "gone/away"}}));
        install(&brew, "jq", "1", &core());
        let taps = survey(&brew, None, TODAY).unwrap().taps;
        let names: Vec<_> = taps
            .iter()
            .map(|t| (t.name.as_str(), t.installed))
            .collect();
        assert_eq!(
            names,
            [("acme/plain", 0), ("acme/tools", 1), ("gone/away", 1)]
        );
        assert_eq!(
            taps[1].remote.as_deref(),
            Some("https://git.example.com/a@b.git")
        );
        assert_eq!(taps[1].commands, ["hello", "bye"]);
        assert_eq!((&taps[0].remote, &taps[2].path), (&None, &None));
        write(
            &tool.join(".git/config"),
            "[remote \"origin\"]\nurl = git@github.com:a/b.git",
        );
        assert_eq!(remote(&tool).as_deref(), Some("git@github.com:a/b.git"));
    }

    #[test]
    fn what_is_out_of_place_is_said() {
        let dir = TempDir::new("brew-survey-odd");
        let root = &dir.path().join("p");
        let brew = homebrew(root);
        install(&brew, "jq", "1.0", &core());
        let keg = brew.prefix.keg("jq", "1.0").path;
        write(&keg.join("bin/jq"), "");
        fs::create_dir_all(brew.prefix.keg("jq", "1.1").path).unwrap();
        fs::create_dir_all(brew.prefix.rack("empty")).unwrap();
        fs::create_dir_all(brew.prefix.staging().join("x/1")).unwrap();
        symlink("jq", brew.prefix.rack("jayq")).unwrap();
        symlink("../Cellar/gone/1", root.join("opt/gone")).unwrap();
        write(&root.join("Homebrew/bin/brew"), "");
        write(&dir.path().join("Apps/X.app/bin/x"), "");
        write(&root.join("lib/node_modules/npm/bin/npm-cli.js"), "");
        write(&root.join("lib/node_modules/mine/cli.js"), "");
        write(&brew.caskroom.join("x/1/tool"), "");
        let config = json!({"default": {"appdir": dir.path().join("Apps")}});
        write(
            &brew.caskroom.join("x/.metadata/config.json"),
            &config.to_string(),
        );
        write(
            &brew.caskroom.join("x/.metadata").join(crate::receipt::FILE),
            r#"{"uninstall_artifacts":[{"app":["dir/Y.app",{"target":"X.app"}]}]}"#,
        );
        let bin = |name: &str| root.join("bin").join(name);
        for (target, name) in [
            ("../Homebrew/bin/brew", "brew"),
            ("../Cellar/jq/1.0/bin/jq", "jq"),
            ("../opt/jq/bin/jq", "jq2"),
            ("../../Apps/X.app/bin/x", "x"),
            ("../Caskroom/x/1/tool", "tool"),
            ("../lib/node_modules/npm/bin/npm-cli.js", "npm"),
            ("../lib/node_modules/mine/cli.js", "mine"),
            ("../Cellar/jq/0.9/bin/jq", "broken"),
        ] {
            symlink(target, bin(name)).unwrap();
        }
        symlink("../Cellar/jq/1.0", root.join("opt/jq")).unwrap();
        write(&bin("by-hand"), "");
        fs::create_dir(bin("directory")).unwrap();

        let odd = survey(&brew, None, TODAY).unwrap();
        assert_eq!(odd.former["jayq"], "jq");
        assert_eq!(
            odd.incomplete,
            [
                brew.prefix.rack("empty"),
                brew.prefix.rack("jq").join("1.1")
            ]
        );
        assert_eq!(odd.dangling, [root.join("opt/gone"), bin("broken")]);
        assert_eq!(odd.foreign, [bin("by-hand"), bin("mine")]);
    }

    #[test]
    fn locks_are_those_of_homebrew() {
        let dir = TempDir::new("brew-locks");
        let prefix = Prefix::new(dir.path());
        let names = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        let held = locked(&prefix, &names(&["jq", "curl", "jq"])).unwrap();
        let locks = dir.path().join("var/homebrew/locks");
        assert_eq!(
            entries(&locks),
            [
                locks.join("curl.formula.lock"),
                locks.join("jq.formula.lock")
            ]
        );
        assert_eq!(busy(&prefix), ["curl", "jq"]);
        // All or none: `a` is released when `jq` cannot be had.
        let error = locked(&prefix, &names(&["a", "jq"])).unwrap_err();
        assert!(error.to_string().contains("working on jq"), "{error}");
        drop(locked(&prefix, &names(&["a"])).unwrap());
        drop(casks_locked(&prefix, &names(&["jq"])).unwrap());
        drop(held);
        assert!(busy(&prefix).is_empty());
        drop(locked(&prefix, &names(&["jq"])).unwrap());
        // The files stay, for those who wait on them.
        assert!(locks.join("jq.formula.lock").is_file());
        assert!(locked(&prefix, &names(&["../x"])).is_err());
        symlink("elsewhere", locks.join("link.formula.lock")).unwrap();
        assert!(locked(&prefix, &names(&["link"])).is_err());
        assert!(!locks.join("elsewhere").exists());
        // A pipe would be waited for: neither what holds it nor whether it is held is asked.
        for pipe in [
            locks.join("pipe.formula.lock"),
            prefix.staging().join("lock"),
        ] {
            fs::create_dir_all(pipe.parent().unwrap()).unwrap();
            let made = std::process::Command::new("mkfifo").arg(pipe).status();
            assert!(made.unwrap().success());
        }
        assert!(busy(&prefix).is_empty());
        assert!(locked(&prefix, &names(&["pipe"])).is_err());
        assert!(crate::pour::lock(&prefix).is_err());
    }

    #[test]
    fn a_lock_released_is_released_at_once() {
        let dir = TempDir::new("brew-locks-fork");
        let prefix = Prefix::new(dir.path());
        let names = ["jq".to_owned()];
        // A program being started has a copy of every open file, for an instant.
        let done = std::sync::atomic::AtomicBool::new(false);
        let ended = std::thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = std::process::Command::new("/bin/sh")
                        .args(["-c", ":"])
                        .output();
                }
            });
            let ended = (0..3000).all(|_| {
                let taken = locked(&prefix, &names).is_ok();
                taken && busy(&prefix).is_empty()
            });
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            ended
        });
        assert!(ended);
    }
}
