//! What other taps than Homebrew's own have (`hashicorp/tap/vault`), installed as the rest.
//! Their files are programs in Ruby that nobody signs: FERRO runs none of them. It reads what
//! nearly all of them say ([`elsewhere`]), checks what they lead to by the SHA-256 they give,
//! and refuses what it cannot follow. Naming one in full is what lets it in.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ferro_brew::cask::Greedy;
use ferro_brew::elsewhere::{self, Item, Package, TapFile};
use ferro_brew::plan::{self, Kept, Mode, Plan, System};
use ferro_brew::survey::Cask;
use ferro_brew::tapfiles::{self, NoRepository};
use ferro_brew::tapversion::{LARGEST, Sort};
use ferro_brew::{BrewError, BrewFormula, CaskEntry, Index, Installed, Keg, Lookup, Need, Prefix};
use ferro_downloader::{DownloadError, Small};

use crate::brew::{BrewInfo, today};
use crate::brewback::BrewState;
use crate::brewcask::{CaskInfo, Ground};
use crate::graph::Kind;
use crate::othertap::full_name;
use crate::tapversions::{Look, PARALLEL, TIME, TapOutdated};
use crate::tapwent::{Gone, Went};
use crate::{Error, Ferro};

/// How long a file that was read serves again: a command asks for it several times.
const FRESH: Duration = Duration::from_secs(5 * 60);

/// How many packages of a tap can need one another in turn.
const DEPTH: u32 = 8;

/// The files that were read, by their tap, their name and what they were looked for as.
#[derive(Debug, Default)]
pub(crate) struct TapFiles(Mutex<HashMap<Asked, (Instant, Read)>>);

/// The file, or why there is none.
type Read = Result<TapFile, String>;

type Asked = (String, String, Option<Sort>);

/// Something of a tap: `acme/tools`, `app`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Wanted {
    pub tap: String,
    pub name: String,
    /// Its file, as its receipt says.
    from: Option<String>,
    /// It is installed.
    here: bool,
    /// Its tap said that this is its name now.
    renamed: bool,
    /// It is what another name leads to: not one more name.
    aliased: bool,
}

impl Wanted {
    fn new(tap: &str, name: &str) -> Wanted {
        Wanted {
            tap: tap.to_owned(),
            name: name.to_owned(),
            from: None,
            here: false,
            renamed: false,
            aliased: false,
        }
    }

    fn installed(tap: String, here: &Installed) -> Wanted {
        Wanted {
            tap,
            name: here.keg.name.clone(),
            from: here.receipt.formula_file().map(str::to_owned),
            here: true,
            renamed: false,
            aliased: false,
        }
    }

    pub(crate) fn full_name(&self) -> String {
        format!("{}/{}", self.tap, self.name)
    }

    fn refused(&self, reason: String) -> BrewError {
        BrewError::Unavailable {
            name: self.full_name(),
            reason,
        }
    }
}

/// An application of a tap, as it is there now.
pub(crate) struct TapCask {
    pub file: TapFile,
    pub cask: CaskEntry,
    /// The one that is installed.
    pub here: Option<Cask>,
}

/// `one` and `other` as one plan, `one` first.
fn joined(mut one: Plan, other: Plan) -> Plan {
    let is_there = |steps: &[plan::Step], name: &str| steps.iter().any(|s| s.formula.name == name);
    for step in other.steps {
        if !is_there(&one.steps, &step.formula.name) {
            one.steps.push(step);
        }
    }
    for warning in other.warnings {
        if !one.warnings.contains(&warning) {
            one.warnings.push(warning);
        }
    }
    for rename in other.renames {
        if !one.renames.contains(&rename) {
            one.renames.push(rename);
        }
    }
    one.already.extend(other.already);
    one.over.extend(other.over);
    one.to_keep.extend(other.to_keep);
    one
}

const OFF: &str = "`homebrew.taps` is off: FERRO reads no other tap than Homebrew's own";

/// Whether nothing is known of what was asked, rather than that it is not there.
fn is_of_the_network(error: &Error) -> bool {
    match error {
        Error::Homebrew(error) => {
            matches!(&**error, BrewError::Unavailable { reason, .. } if reason == LATE)
        }
        _ => true,
    }
}

const LATE: &str = "github.com did not answer in time";

impl Ferro {
    // ----- Their files -------------------------------------------------------------------

    /// The repositories that taps were taken from, for those that FERRO alone knows.
    fn brew_tap_sources(&self) -> BTreeMap<String, String> {
        let text = std::fs::read(self.brew_directory().join("sources.json"));
        text.ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    /// Remembers where a tap is, once something of it is installed: the lists of new versions
    /// then look there.
    pub(crate) fn brew_tap_remember(&self, file: &TapFile, name: &str, version: &str) {
        // To bring this version back once its tap has another one.
        let to = self.brew_tap_kept(&file.tap, name, version);
        let text = serde_json::to_vec(file).unwrap_or_default();
        let made = to.parent().map(std::fs::create_dir_all).transpose();
        let kept = made.map_err(|error| error.to_string()).and_then(|_| {
            ferro_brew::fs::write_atomically(&to, &text).map_err(|error| error.to_string())
        });
        if let Err(error) = kept {
            tracing::warn!("what describes {name} {version} is not kept: {error}");
        }
        let mut sources = self.brew_tap_sources();
        if sources.get(&file.tap) == Some(&file.repository) {
            return;
        }
        sources.insert(file.tap.clone(), file.repository.clone());
        if let Err(error) = self.brew_tap_keep(&sources) {
            tracing::warn!("where {} is taken from is not kept: {error}", file.tap);
        }
    }

    fn brew_tap_kept(&self, tap: &str, name: &str, version: &str) -> PathBuf {
        let name = format!("{name}-{}.json", version.replace('/', "_"));
        self.brew_directory().join("taps").join(tap).join(name)
    }

    /// Whether this version can be brought back whatever its tap has now.
    pub(crate) fn brew_tap_knows(&self, tap: &str, name: &str, version: &str) -> bool {
        self.brew_tap_kept(tap, name, version).is_file()
    }

    fn brew_tap_keep(&self, sources: &BTreeMap<String, String>) -> Result<(), BrewError> {
        let kept = serde_json::to_vec_pretty(sources).unwrap_or_default();
        ferro_brew::fs::write_atomically(&self.brew_directory().join("sources.json"), &kept)
    }

    /// The repository of `tap`, as Homebrew or FERRO recorded it.
    pub(crate) fn brew_tap_repository(&self, tap: &str) -> Result<String, NoRepository> {
        let homebrews = self.homebrews().unwrap_or_default();
        match tapfiles::repository(&homebrews, tap) {
            Ok(repository) => Ok(repository.as_str().to_owned()),
            Err(NoRepository::NotRecorded) => {
                let known = self.brew_tap_sources().remove(tap);
                known.ok_or(NoRepository::NotRecorded)
            }
            Err(why) => Err(why),
        }
    }

    /// The repository of `tap`, if one of its files was read by this command.
    pub(crate) fn brew_tap_just_read(&self, tap: &str) -> Option<String> {
        let files = (self.tap_read.0.lock()).unwrap_or_else(PoisonError::into_inner);
        let mut files = files.values().filter_map(|(_, file)| file.as_ref().ok());
        let file = files.find(|file| file.tap == tap)?;
        Some(file.repository.clone())
    }

    /// The file of `wanted`; looked for among the formulas, then the casks, when `sort` does
    /// not say.
    fn brew_tap_file(&self, wanted: &Wanted, sort: Option<Sort>) -> Result<TapFile, Error> {
        let Wanted {
            tap, name, from, ..
        } = wanted;
        let base = &self.config.homebrew.taps;
        if base == "off" {
            return Err(wanted.refused(OFF.to_owned()).into());
        }
        let key = (tap.clone(), name.clone(), sort);
        let files = || {
            self.tap_read
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        if let Some((at, file)) = files().get(&key)
            && at.elapsed() < FRESH
        {
            return file.clone().map_err(|why| wanted.refused(why).into());
        }
        let repository = match self.brew_tap_repository(tap) {
            Ok(repository) => repository,
            // The one its full name says, as for Homebrew.
            Err(NoRepository::NotRecorded) => {
                let usual = tap.replacen('/', "/homebrew-", 1);
                if wanted.here {
                    // That can be the one of someone else.
                    return Err(wanted
                        .refused(format!(
                            "nothing here says where {tap} was taken from: `ferro brew tap {tap}` \
                             says that it is github.com/{usual}"
                        ))
                        .into());
                }
                usual
            }
            Err(NoRepository::NotOnGithub) => {
                let why = format!("{tap} is not on GitHub, and FERRO only reads the taps that are");
                return Err(wanted.refused(why).into());
            }
        };
        let homebrews = self.homebrews()?;
        let sorts = match sort {
            Some(sort) => vec![sort],
            None => vec![Sort::Formula, Sort::Cask],
        };
        let files_of =
            |sort: Sort| tapfiles::files(&homebrews, tap, name, sort, from.as_deref()).into_iter();
        let formulas = sorts.contains(&Sort::Formula);
        let mut paths: Vec<String> = sorts.into_iter().flat_map(files_of).collect();
        // Another name of a formula is a link to its file, which GitHub gives as a text.
        let alias = format!("Aliases/{name}");
        paths.extend((formulas && !wanted.aliased).then(|| alias.clone()));
        let addresses = paths.iter().map(|path| {
            format!(
                "{base}/{repository}/HEAD/{}",
                crate::brewcask::encoded(path)
            )
        });
        let time = TIME.min(Duration::from_secs(self.config.download.timeout_secs));
        let answer = self
            .downloader()?
            .first_of(vec![addresses.collect()], PARALLEL, LARGEST, time)
            .pop();
        let (at, content) = match answer {
            Some(Small::Found { at, content }) => (at, content),
            Some(Small::Absent) => {
                let gone = Gone {
                    repository: &repository,
                    name,
                    sort: sort.unwrap_or(Sort::Formula),
                };
                let went = match wanted.renamed {
                    false => self.brew_tap_went(&[gone])?.pop().flatten(),
                    true => None,
                };
                let why = match went {
                    // As for Homebrew: it is what was asked for.
                    Some(Went::Renamed(new)) if !wanted.here => {
                        let new = Wanted {
                            renamed: true,
                            ..Wanted::new(tap, &new)
                        };
                        let file = self.brew_tap_file(&new, sort)?;
                        files().insert(key, (Instant::now(), Ok(file.clone())));
                        return Ok(file);
                    }
                    Some(went) => went.told(tap, name, wanted.here),
                    None => format!("github.com/{repository} has no public file of this name"),
                };
                files().insert(key, (Instant::now(), Err(why.clone())));
                return Err(wanted.refused(why).into());
            }
            Some(Small::Failed(DownloadError::TooLarge { .. })) => {
                return Err(wanted.refused("its file is too large".to_owned()).into());
            }
            Some(Small::Failed(error)) => return Err(error.of(&wanted.full_name()).into()),
            Some(Small::NotAsked) | None => {
                return Err(wanted.refused(LATE.to_owned()).into());
            }
        };
        let text = String::from_utf8(content)
            .map_err(|_| wanted.refused("its file is not a text".to_owned()))?;
        let place = self.brew_place()?;
        let homebrew = place.homebrew.and_then(|homebrew| homebrew.repository);
        let taps = homebrew.unwrap_or_else(|| place.prefix.root().to_path_buf());
        let path = paths.into_iter().nth(at).unwrap_or_default();
        if path == alias {
            let target = text.trim().rsplit('/').next();
            let target = target.and_then(|file| file.strip_suffix(".rb"));
            let target = target.filter(|target| ferro_brew::valid_name(target) && target != name);
            let Some(target) = target else {
                let why = "the link that has this name leads nowhere".to_owned();
                return Err(wanted.refused(why).into());
            };
            let target = Wanted {
                aliased: true,
                ..Wanted::new(tap, target)
            };
            let file = self.brew_tap_file(&target, Some(Sort::Formula))?;
            files().insert(key, (Instant::now(), Ok(file.clone())));
            return Ok(file);
        }
        let directory = taps
            .join("Library/Taps")
            .join(tap.replacen('/', "/homebrew-", 1));
        let file = TapFile {
            tap: tap.clone(),
            repository,
            place: directory.join(&path).to_string_lossy().into_owned(),
            path,
            text,
        };
        files().insert(key, (Instant::now(), Ok(file.clone())));
        Ok(file)
    }

    /// What the tap has under this name, for this system.
    fn brew_tap_item(&self, wanted: &Wanted, sort: Option<Sort>) -> Result<(TapFile, Item), Error> {
        let file = self.brew_tap_file(wanted, sort)?;
        let item = self.brew_tap_read(wanted, &file)?;
        Ok((file, item))
    }

    fn brew_tap_read(&self, wanted: &Wanted, file: &TapFile) -> Result<Item, Error> {
        let place = self.brew_place()?;
        let macos = self.macos_version();
        let system = elsewhere::System {
            tag: &place.tag,
            prefix: &place.prefix,
            avx2: has_avx2(),
            macos: macos.as_deref(),
            tap: Some((&file.path, &|path| self.brew_tap_beside(file, path))),
        };
        // It was asked for by another name, maybe.
        let name = file.path.rsplit('/').next().unwrap_or_default();
        let name = name.strip_suffix(".rb").unwrap_or(&wanted.name);
        let item = elsewhere::read(name, &file.text, &system);
        Ok(item.map_err(|why| wanted.refused(why.to_string()))?)
    }

    /// The text that the tap of `file` has at `path`.
    fn brew_tap_beside(&self, file: &TapFile, path: &str) -> Option<String> {
        // A path is never the name of a package.
        let key = (file.tap.clone(), path.to_owned(), None);
        let read = &self.tap_read.0;
        let files = || read.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, Ok(known))) = files().get(&key)
            && at.elapsed() < FRESH
        {
            return Some(known.text.clone());
        }
        let base = &self.config.homebrew.taps;
        let address = format!(
            "{base}/{}/HEAD/{}",
            file.repository,
            crate::brewcask::encoded(path)
        );
        let time = TIME.min(Duration::from_secs(self.config.download.timeout_secs));
        let mut answers =
            self.downloader()
                .ok()?
                .first_of(vec![vec![address]], PARALLEL, LARGEST, time);
        let Some(Small::Found { content, .. }) = answers.pop() else {
            return None;
        };
        let text = String::from_utf8(content).ok()?;
        let known = TapFile {
            path: path.to_owned(),
            text: text.clone(),
            ..file.clone()
        };
        files().insert(key, (Instant::now(), Ok(known)));
        Some(text)
    }

    /// What the formula kept beside an installed package says of it, when it is of another
    /// tap: its service, its last steps, its description.
    pub(crate) fn brew_tap_told(&self, keg: &Keg) -> Option<BrewFormula> {
        let place = self.brew_place().ok()?;
        let macos = self.macos_version();
        let system = elsewhere::System {
            tag: &place.tag,
            prefix: &place.prefix,
            avx2: has_avx2(),
            macos: macos.as_deref(),
            tap: None,
        };
        let file = keg.path.join(".brew").join(format!("{}.rb", keg.name));
        let text = std::fs::read_to_string(file).ok()?;
        match elsewhere::read(&keg.name, &text, &system).ok()? {
            Item::Package(package) => Some(package.formula),
            Item::Application(_) => None,
        }
    }

    // ----- The taps the user added -------------------------------------------------------

    /// The other taps that are known: those of Homebrew here, and those added to FERRO.
    pub fn brew_taps(&self) -> Result<Vec<String>, Error> {
        let mut taps: Vec<String> = self.brew_tap_sources().into_keys().collect();
        let here = self.brew_status()?.survey.taps.into_iter();
        taps.extend(here.map(|tap| tap.name));
        taps.sort();
        taps.dedup();
        Ok(taps)
    }

    /// Whether FERRO itself knows `tap`: the others are those of the Homebrew that is here.
    pub fn brew_tap_is_added(&self, tap: &str) -> bool {
        self.brew_tap_source(tap).is_some()
    }

    /// Whether what comes from `tap` has its new versions from there.
    pub(crate) fn brew_tap_is_followed(&self, tap: &str) -> bool {
        self.config.homebrew.taps != "off" && self.brew_tap_repository(tap).is_ok()
    }

    /// Its repository then: `acme/homebrew-tools`.
    pub fn brew_tap_source(&self, tap: &str) -> Option<String> {
        self.brew_tap_sources().remove(tap)
    }

    /// Adds `tap` to those where a name that Homebrew's catalog does not have is looked for.
    /// `address`: where it is, when its name does not say it. Returns its repository.
    pub fn brew_tap_add(&mut self, tap: &str, address: Option<&str>) -> Result<String, Error> {
        self.lock()?;
        let refused = |why: String| Error::from(BrewError::Refused(format!("{tap}: {why}")));
        let repository = match address {
            None => tap.replacen('/', "/homebrew-", 1),
            Some(address) => tapfiles::on_github(address)
                .map(|repository| repository.as_str().to_owned())
                .ok_or_else(|| {
                    refused(format!(
                        "{address} is not on GitHub, and FERRO only reads the taps that are"
                    ))
                })?,
        };
        if self.config.homebrew.taps == "off" {
            return Err(refused(OFF.to_owned()));
        }
        if let Some(why) = self.brew_tap_refusal(tap) {
            return Err(refused(why));
        }
        let mut sources = self.brew_tap_sources();
        sources.insert(tap.to_owned(), repository.clone());
        self.brew_tap_keep(&sources)
            .map_err(|error| refused(error.to_string()))?;
        Ok(repository)
    }

    /// The packages and the applications that came from `tap`.
    pub fn brew_tap_installed(&self, tap: &str) -> Result<Vec<String>, Error> {
        let packages = self.brew_list()?.into_iter();
        let packages = packages.filter(|p| plan::other_tap(p).as_deref() == Some(tap));
        let casks = self.cask_list()?.into_iter();
        let casks = casks.filter(|cask| cask.other_tap() == Some(tap));
        let names = packages.map(|package| package.keg.name);
        Ok(names.chain(casks.map(|cask| cask.token)).collect())
    }

    /// Takes `tap` away from those FERRO knows, unless something of it is installed.
    pub fn brew_tap_drop(&mut self, tap: &str) -> Result<(), Error> {
        self.lock()?;
        let mut sources = self.brew_tap_sources();
        let refused = |why: String| Error::from(BrewError::Refused(format!("{tap}: {why}")));
        if sources.remove(tap).is_none() {
            return Err(refused("FERRO has no source of this name".to_owned()));
        }
        let names = self.brew_tap_installed(tap)?;
        if !names.is_empty() {
            return Err(refused(format!(
                "{} came from it: `ferro uninstall {}` first",
                names.join(", "),
                names.join(" ")
            )));
        }
        self.brew_tap_keep(&sources)
            .map_err(|error| refused(error.to_string()))
    }

    /// The full name of what `name` is in one of the taps that were added, when neither
    /// Homebrew's catalog nor what is installed has it.
    pub(crate) fn brew_tap_has(&self, name: &str) -> Result<Option<String>, Error> {
        let sources = self.brew_tap_sources();
        if sources.is_empty() || !ferro_brew::valid_name(name) || self.config.homebrew.taps == "off"
        {
            return Ok(None);
        }
        let mut found = Vec::new();
        for tap in sources.keys() {
            let wanted = Wanted::new(tap, name);
            match self.brew_tap_file(&wanted, None) {
                Ok(_) => found.push(wanted.full_name()),
                Err(error) if is_of_the_network(&error) => return Err(error),
                Err(_) => {}
            }
        }
        if found.len() > 1 {
            let several = found.join(" or ");
            let reason = format!("several sources have it: {several}?");
            let name = name.to_owned();
            return Err(BrewError::Unavailable { name, reason }.into());
        }
        Ok(found.pop())
    }

    /// `names`, each in full when only a tap that was added has it.
    pub fn brew_in_full(&self, names: &[String]) -> Result<Vec<String>, Error> {
        if self.brew_tap_sources().is_empty() {
            return Ok(names.to_vec());
        }
        let index = self.brew_known()?;
        let full = |name: &String| -> Result<String, Error> {
            let here = name.contains('/')
                || self.brew_installed(name)?.is_some()
                || self.cask_installed(name)?.is_some();
            let known = match &index {
                Some(index) if !here => {
                    !matches!(index.resolve(name)?, Lookup::Unknown) || self.cask_has(name)?
                }
                _ => here,
            };
            let full = match known {
                true => None,
                false => self.brew_tap_has(name)?,
            };
            Ok(full.unwrap_or_else(|| name.clone()))
        };
        names.iter().map(full).collect()
    }

    /// Whether `acme/tools/app`, which is not installed, is a package or an application.
    pub fn brew_tap_kind(&self, text: &str) -> Result<Option<Kind>, Error> {
        let Some((tap, name)) = full_name(text) else {
            return Ok(None);
        };
        let (_, item) = self.brew_tap_item(&Wanted::new(&tap, name), None)?;
        Ok(Some(match item {
            Item::Package(_) => Kind::Package,
            Item::Application(_) => Kind::Cask,
        }))
    }

    /// The package `text` of a tap, as it is there now, when it is not installed.
    pub(crate) fn brew_tap_package(&self, text: &str) -> Result<Option<(TapFile, Package)>, Error> {
        let Some((tap, name)) = full_name(text) else {
            return Ok(None);
        };
        if self.brew_installed(text)?.is_some() || self.cask_installed(text)?.is_some() {
            return Ok(None);
        }
        match self.brew_tap_item(&Wanted::new(&tap, name), None)? {
            (file, Item::Package(package)) => Ok(Some((file, *package))),
            (_, Item::Application(_)) => Ok(None),
        }
    }

    /// What a tap says of a package that is not here, named in full.
    pub(crate) fn brew_tap_info(&self, name: &str) -> Result<Option<BrewInfo>, Error> {
        let Some((file, package)) = self.brew_tap_package(name)? else {
            // Not another one that would have the end of this name.
            self.brew_called(name)?;
            return Ok(None);
        };
        let place = self.brew_place()?;
        let index = self.brew_known().ok().flatten();
        let formula = package.formula;
        let ours = |index: &Index| {
            let ours = formula.dependencies.iter();
            let ours = ours.filter_map(|name| match index.resolve(name).ok()? {
                Lookup::Formula(f) | Lookup::Renamed { formula: f, .. } => Some(f.name),
                _ => None,
            });
            let ours: Vec<String> = ours.collect();
            index.closure(&ours).ok()
        };
        let closure = index.as_ref().and_then(ours).unwrap_or_default();
        let namesake = match &index {
            Some(index) => index.get(&formula.name)?.is_some(),
            None => false,
        };
        let today = today();
        let system = self.brew_system(&place, index.as_ref(), &today)?;
        let refusal = elsewhere::refusal(&formula, &package.source, &system);
        Ok(Some(BrewInfo {
            installed: None,
            refusal: refusal.map(|refusal| refusal.to_string()),
            closure: closure.into_iter().map(|f| f.name).collect(),
            retired: None,
            elsewhere: false,
            from: Some(file.tap),
            namesake,
            kept: None,
            last_intel: None,
            formula,
        }))
    }

    /// The same of an application.
    pub(crate) fn brew_tap_cask_info(&self, name: &str) -> Result<Option<CaskInfo>, Error> {
        let named = full_name(name).is_some() && self.brew_installed(name)?.is_none();
        let Some(theirs) = (named
            .then(|| self.brew_tap_cask(name, Mode::Install))
            .transpose()?)
        .flatten() else {
            self.brew_called(name)?;
            return Ok(None);
        };
        let place = self.brew_place()?;
        let cask = theirs.cask.localised(&[])?;
        let refusal = self.cask_system(&place, |system| {
            Ok(ferro_brew::cask::refusal(&cask, system))
        })?;
        let index = self.brew_known().ok().flatten();
        let index = index.map(|index| index.cask(&cask.token)).transpose()?;
        Ok(Some(CaskInfo {
            refusal: refusal.map(|refusal| refusal.to_string()),
            retired: None,
            kept: None,
            elsewhere: false,
            from: Some(theirs.file.tap),
            namesake: index.flatten().is_some(),
            moved_to: None,
            installed: None,
            cask,
        }))
    }

    /// The application `name` of a tap, when that is what is meant: in full, or because the
    /// one that is here is from there.
    pub(crate) fn brew_tap_cask(&self, name: &str, mode: Mode) -> Result<Option<TapCask>, Error> {
        let here = self.cask_installed(name)?;
        let wanted = match (&here, full_name(name)) {
            (Some(here), named) => {
                let Some(tap) = here.other_tap() else {
                    return Ok(None);
                };
                let namesake = named.is_none()
                    && mode == Mode::Install
                    && self.brew_index()?.cask(&here.token)?.is_some();
                if namesake || self.config.homebrew.taps == "off" {
                    return Ok(None);
                }
                Wanted {
                    here: true,
                    renamed: false,
                    aliased: false,
                    ..Wanted::new(tap, &here.token)
                }
            }
            (None, None) => return Ok(None),
            // A package has this name.
            (None, Some(_)) if self.brew_installed(name)?.is_some() => return Ok(None),
            (None, Some(_)) if mode == Mode::Upgrade => {
                let name = name.to_owned();
                return Err(BrewError::NotInstalled { name }.into());
            }
            (None, Some((tap, name))) => Wanted::new(&tap, name),
        };
        let (file, item) = self.brew_tap_item(&wanted, Some(Sort::Cask))?;
        let Item::Application(cask) = item else {
            let why = "it is a package, not an application".to_owned();
            return Err(wanted.refused(why).into());
        };
        let other = match &here {
            Some(_) => None,
            None => self.cask_installed(&wanted.name)?,
        };
        if let Some(other) = other {
            let from = other.other_tap().unwrap_or("Homebrew's own catalog");
            let why = format!(
                "one of this name is here, from {from}: `ferro uninstall {}` first",
                wanted.name
            );
            return Err(wanted.refused(why).into());
        }
        Ok(Some(TapCask {
            file,
            cask: *cask,
            here,
        }))
    }

    /// The applications of other taps that have a newer version there.
    pub(crate) fn brew_tap_casks_behind(&self, greedy: Greedy) -> Result<Vec<TapOutdated>, Error> {
        let casks = |kind, _: &str| kind == Kind::Cask;
        let look = Look {
            wanted: &casks,
            greedy,
            ask: true,
        };
        Ok(self.brew_elsewhere(&look)?.newer)
    }

    /// Whether the application `here` is to be brought to what its tap has.
    pub(crate) fn cask_goes_on(
        &self,
        ground: &Ground,
        here: &Cask,
        cask: &CaskEntry,
    ) -> Result<bool, Error> {
        if !ferro_brew::cask::has_another(here, cask, true) {
            return Ok(false);
        }
        let ahead = ferro_brew::caskroom::ahead(&ground.context(), here, &cask.version);
        Ok(!(cask.auto_updates && ahead.is_some()))
    }

    // ----- In a plan ---------------------------------------------------------------------

    /// Those of `names` that are of other taps, and the others. `with`: the catalog, which can
    /// have a package of the same name as one that is here.
    pub(crate) fn brew_tap_names(
        &self,
        names: &[String],
        mode: Mode,
        with: Option<&Index>,
    ) -> Result<(Vec<Wanted>, Vec<String>), Error> {
        let (mut theirs, mut ours) = (Vec::new(), Vec::new());
        let reads = self.config.homebrew.taps != "off";
        for text in names {
            let named = full_name(text);
            let here = match &named {
                Some(_) => self.brew_installed(text)?,
                None => self.brew_installed(text)?.filter(|_| {
                    // Another one is meant, that is not here: it is told.
                    !(text.starts_with("homebrew/"))
                }),
            };
            let from = here
                .as_ref()
                .and_then(|here| Some((plan::other_tap(here)?, here)))
                .filter(|(_, here)| !here.keg.version.starts_with("HEAD"));
            let namesake = match (&from, with) {
                (Some((_, here)), Some(index)) if named.is_none() && mode == Mode::Install => {
                    index.get(&here.keg.name)?.is_some()
                }
                _ => false,
            };
            match (from, named) {
                (Some((tap, here)), _) if reads && !namesake => {
                    theirs.push(Wanted::installed(tap, here));
                }
                (None, Some((tap, name))) if here.is_none() => {
                    if self.cask_installed(text)?.is_some() {
                        return Err(BrewError::Refused(format!(
                            "{text} is an application of Homebrew (a cask), not a package"
                        ))
                        .into());
                    }
                    if mode == Mode::Upgrade {
                        let name = text.clone();
                        return Err(BrewError::NotInstalled { name }.into());
                    }
                    theirs.push(Wanted::new(&tap, name));
                }
                _ => ours.push(text.clone()),
            }
        }
        Ok((theirs, ours))
    }

    /// Adds to `plan` what puts `wanted` in place, after what they need.
    pub(crate) fn brew_tap_plan(
        &self,
        index: &Index,
        wanted: &[Wanted],
        mode: Mode,
        mut plan: Plan,
    ) -> Result<Plan, Error> {
        let place = self.brew_place()?;
        let today = today();
        let system = self.brew_system(&place, Some(index), &today)?;
        for one in wanted {
            let here = place.prefix.installed(&one.name);
            let here = here.filter(|here| plan::other_tap(here).as_ref() == Some(&one.tap));
            let brought = self.brew_tap_bring(index, &system, one, (mode, true), &plan, DEPTH);
            match (brought, here) {
                (Ok(brought), _) => plan = joined(plan, brought),
                (Err(error), Some(here)) if mode != Mode::Reinstall => {
                    let why = reason(&error);
                    let name = here.keg.name;
                    plan.warnings.push(format!("{name} stays as it is: {why}"));
                    if mode == Mode::Upgrade {
                        plan.over.push(name.clone());
                    } else if !here.receipt.on_request() {
                        plan.to_keep.push(name.clone());
                    }
                    plan.already.push((name, here.keg.version));
                }
                (Err(error), _) => return Err(error),
            }
        }
        Ok(plan)
    }

    /// The file `tap` had for this version when it was installed here, else the one it has now;
    /// `None` when it is about another version since.
    fn brew_tap_of(
        &self,
        tap: &str,
        state: &BrewState,
        sort: Sort,
    ) -> Result<(TapFile, Item), String> {
        let wanted = Wanted::new(tap, &state.name);
        let version = |item: &Item| match item {
            Item::Package(package) => package.formula.version.clone(),
            Item::Application(cask) => cask.version.clone(),
        };
        let kept = std::fs::read(self.brew_tap_kept(tap, &state.name, &state.version)).ok();
        let kept = kept.and_then(|text| serde_json::from_slice::<TapFile>(&text).ok());
        let kept = kept.and_then(|file| {
            let item = self.brew_tap_read(&wanted, &file).ok()?;
            (version(&item) == state.version).then_some((file, item))
        });
        if let Some(kept) = kept {
            return Ok(kept);
        }
        let now = self
            .brew_tap_item(&wanted, Some(sort))
            .map_err(|error| reason(&error))?;
        match version(&now.1) {
            version if version == state.version => Ok(now),
            version => Err(format!("it came from {tap}, which only has {version} now")),
        }
    }

    /// What puts back the application of `tap` that was here.
    pub(crate) fn brew_tap_cask_again(
        &self,
        tap: &str,
        wanted: &BrewState,
    ) -> Result<(CaskEntry, TapFile), String> {
        match self.brew_tap_of(tap, wanted, Sort::Cask)? {
            (file, Item::Application(cask)) => Ok((*cask, file)),
            _ => Err(format!("{tap} has a package of this name now")),
        }
    }

    /// What puts back the package of `tap` that was here.
    pub(crate) fn brew_tap_again(
        &self,
        index: Option<&Index>,
        system: &System<'_>,
        tap: &str,
        wanted: &BrewState,
    ) -> Result<(BrewFormula, Kept), String> {
        let index = index.ok_or_else(|| "Homebrew's catalog cannot be had".to_owned())?;
        let (file, Item::Package(package)) = self.brew_tap_of(tap, wanted, Sort::Formula)? else {
            return Err(format!("{tap} has an application of this name now"));
        };
        let kept = Kept {
            made: index.generated_at(),
            homebrew_version: index.homebrew_version().to_owned(),
            needs: Vec::new(),
            theirs: None,
        };
        let step = elsewhere::step(
            *package,
            file,
            (Mode::Reinstall, wanted.explicit),
            kept,
            system,
            &Plan::default(),
        );
        let step = step.map_err(|error| reason(&error.into()))?;
        let step = step.ok_or_else(|| "it is here".to_owned())?;
        let kept = step.kept.ok_or_else(|| "nothing says how".to_owned())?;
        Ok((step.formula, kept))
    }

    /// What `wanted` comes to, with what it needs that is not here nor in `before`.
    fn brew_tap_bring(
        &self,
        index: &Index,
        system: &System<'_>,
        wanted: &Wanted,
        (mode, asked): (Mode, bool),
        before: &Plan,
        depth: u32,
    ) -> Result<Plan, Error> {
        let (file, item) = self.brew_tap_item(wanted, Some(Sort::Formula))?;
        let Item::Package(package) = item else {
            let name = wanted.full_name();
            return Err(BrewError::Cask { name }.into());
        };
        let mut plan = Plan::default();
        let refused = |reason: String| wanted.refused(reason);
        let (mut ours, mut needs) = (Vec::new(), Vec::new());
        for name in &package.formula.dependencies {
            let named = full_name(name);
            let short = name.rsplit('/').next().unwrap_or(name);
            let found = match &named {
                Some(_) => Lookup::Unknown,
                None => index.resolve(short)?,
            };
            if let Lookup::Formula(formula) | Lookup::Renamed { formula, .. } = found {
                ours.push(formula.name);
                continue;
            }
            let tap = named.map_or_else(|| wanted.tap.clone(), |(tap, _)| tap);
            let need = Wanted::new(&tap, short);
            let there = |package: &Installed| plan::other_tap(package).as_ref() == Some(&tap);
            let here = system.prefix.installed(short).filter(there);
            if tap != wanted.tap && here.is_none() {
                // Only the one that was named is let in.
                let full = need.full_name();
                return Err(refused(format!(
                    "it needs {full}, which is of another source: `ferro install {full}` first"
                ))
                .into());
            }
            if depth == 0 {
                return Err(refused("what it needs never ends".to_owned()).into());
            }
            let is_there = |plan: &Plan| plan.steps.iter().any(|s| s.formula.name == *short);
            if !is_there(before) && !is_there(&plan) {
                let way = (Mode::Install, false);
                match self.brew_tap_bring(index, system, &need, way, before, depth - 1) {
                    Ok(more) => plan = joined(plan, more),
                    // The one that is here goes on.
                    Err(_) if here.is_some() => {}
                    Err(error) => return Err(because_of(error, wanted)),
                }
            }
            let step = plan.steps.iter().chain(&before.steps);
            let step = step.map(|s| &s.formula).find(|f| f.name == *short);
            let version = step.map(|f| f.version.clone());
            let version = version.or_else(|| here.map(|here| here.keg.version));
            needs.push(Need {
                name: need.full_name(),
                version: version.unwrap_or_default(),
                direct: true,
                ..Need::default()
            });
        }
        let missing = ours.iter().filter(|name| {
            // One of another source serves, as for what Homebrew publishes.
            let here = system.prefix.installed(name);
            here.is_none_or(|here| plan::is_published(&here))
        });
        let missing: Vec<String> = missing.cloned().collect();
        if !missing.is_empty() {
            let mut more = self
                .brew_plan_for(index, &missing, Mode::Install, true)
                .map_err(|error| because_of(error, wanted))?;
            more.already.clear();
            plan = joined(more, plan);
        }
        needs.extend(needs_of(system.prefix, index, &ours)?);
        let kept = Kept {
            made: index.generated_at(),
            homebrew_version: index.homebrew_version().to_owned(),
            needs,
            theirs: None,
        };
        if !self.brew_artifact(package.source.url()).1 {
            let why = "it is not on the mirror, and `HOMEBREW_ARTIFACT_DOMAIN_NO_FALLBACK` says \
                       to ask nobody else";
            return Err(refused(why.to_owned()).into());
        }
        let notes = package.notes.clone();
        let version = package.formula.version.clone();
        let all = joined(before.clone(), plan.clone());
        let step = elsewhere::step(*package, file, (mode, asked), kept, system, &all)
            .map_err(|error| wanted.named(error))?;
        match step {
            Some(step) => {
                let name = wanted.full_name();
                let notes = notes.into_iter().map(|note| format!("{name}: {note}"));
                plan.warnings.extend(notes);
                plan.steps.push(step);
            }
            None if asked => {
                let here = system.prefix.installed(&wanted.name);
                if mode == Mode::Install
                    && here.as_ref().is_some_and(|here| !here.receipt.on_request())
                {
                    plan.to_keep.push(wanted.name.clone());
                }
                let version = here.map_or(version, |here| here.keg.version);
                // Only for itself: it has all that it needs.
                plan.steps.clear();
                plan.already.push((wanted.name.clone(), version));
            }
            None => plan.steps.clear(),
        }
        Ok(plan)
    }

    /// What of other taps has a newer version there, brought up to date with the rest.
    pub(crate) fn brew_tap_plan_all(&self, index: &Index, mut plan: Plan) -> Result<Plan, Error> {
        let packages = |kind, _: &str| kind == Kind::Package;
        let look = Look {
            wanted: &packages,
            greedy: Greedy::default(),
            ask: true,
        };
        for one in self.brew_elsewhere(&look)?.newer {
            let name = one.full_name();
            if one.pinned {
                plan.warnings
                    .push(format!("{name} is pinned at {}: left alone", one.installed));
                continue;
            }
            let (wanted, _) = self.brew_tap_names(&[name], Mode::Upgrade, None)?;
            plan = self.brew_tap_plan(index, &wanted, Mode::Upgrade, plan)?;
        }
        Ok(plan)
    }
}

impl Wanted {
    /// The same error, about the full name.
    fn named(&self, error: BrewError) -> BrewError {
        match error {
            BrewError::Unavailable { name, reason } if name == self.name => self.refused(reason),
            error => error,
        }
    }
}

/// Why something cannot be, without its name.
pub(crate) fn reason(error: &Error) -> String {
    if let Error::Homebrew(error) = error
        && let BrewError::Unavailable { reason, .. } = &**error
    {
        return reason.clone();
    }
    error.to_string()
}

/// Why `wanted` cannot be, when it is because of something it needs.
fn because_of(error: Error, wanted: &Wanted) -> Error {
    let Error::Homebrew(error) = error else {
        return error;
    };
    match *error {
        BrewError::Unavailable { name, reason } | BrewError::Dependency { name, reason, .. } => {
            let of = wanted.full_name();
            BrewError::Dependency { name, of, reason }.into()
        }
        error => error.into(),
    }
}

/// All that the packages `direct` of Homebrew's catalog bring, with themselves, for a receipt.
fn needs_of(prefix: &Prefix, index: &Index, direct: &[String]) -> Result<Vec<Need>, Error> {
    let stays = |formula: &BrewFormula| {
        let here = prefix.installed(&formula.name);
        here.is_some_and(|here| !plan::is_published(&here))
    };
    let needs = index.closure_but(direct, stays)?.into_iter().map(|f| {
        let here = prefix.installed(&f.name);
        let direct = direct.contains(&f.name);
        match here.filter(|here| !plan::is_published(here)) {
            // It is with the one that is there that this one goes.
            Some(here) => Need {
                compatibility: here.receipt.compatibility(),
                version: here.keg.version,
                name: f.name,
                rebuild: 0,
                direct,
            },
            None => Need {
                name: f.name,
                version: f.version,
                rebuild: f.rebuild,
                compatibility: f.compatibility,
                direct,
            },
        }
    });
    Ok(needs.collect())
}

/// Whether the processor has the instructions some programs are compiled for apart.
fn has_avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    let has = std::is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    let has = false;
    has
}
