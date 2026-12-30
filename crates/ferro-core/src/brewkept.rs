//! What Homebrew's catalog said of each package and each application that is installed,
//! at the version it has. The catalog of the next day describes another version, or no
//! longer has the package at all: what the installed one still needs (the steps after its
//! installation, its service, the address and the digest of its file) would be lost.
//!
//! `homebrew/entries/formula/<name>/<version>` and `homebrew/entries/cask/<token>/<version>`
//! of an environment, never in Homebrew's prefix, where it is nothing of Homebrew's. An
//! entry describes a version, whatever the prefix it is in: that of another environment
//! serves too.

use std::cell::OnceCell;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use ferro_brew::plan::{self, Mode, Plan, Planner};
use ferro_brew::survey::{self, Cask};
use ferro_brew::{
    BrewError, BrewFormula, CaskEntry, Index, Installed, Keg, Lookup, Prefix, Tag, fs, leaving,
    shellenv, valid_name, valid_version,
};
use ferro_security::Hasher;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::brew::{Place, today};
use crate::{Error, Ferro};

/// The first words of a kept entry, before the SHA-256 of what follows. What is kept must
/// be read for as long as the package stays: a field of [`BrewFormula`] or of [`CaskEntry`]
/// never changes its meaning without a new number here, and the old one goes on being read.
const FORMAT: &str = "ferro-homebrew-entry 1";

/// What the catalog has one of for each version.
pub(crate) trait Described: Serialize + DeserializeOwned {
    const KIND: &str;
    /// The directory of a prefix that has `<name>/<version>`.
    const PLACE: &str;
    fn name(&self) -> &str;
    fn version(&self) -> &str;
    /// Takes off what would command the terminal.
    fn clean(&mut self);
    /// What `index` says today of this version, if it is the one it has.
    fn find(index: &Index, name: &str, version: &str) -> Result<Option<Self>, BrewError>;
    /// The catalog it is of, when `index` gave it to be installed.
    fn catalog<'a>(&self, index: &'a Index) -> &'a Index;
}

impl Described for BrewFormula {
    const KIND: &str = "formula";
    const PLACE: &str = "Cellar";
    fn name(&self) -> &str {
        &self.name
    }
    fn version(&self) -> &str {
        &self.version
    }
    fn clean(&mut self) {
        BrewFormula::clean(self);
    }
    fn find(index: &Index, name: &str, version: &str) -> Result<Option<BrewFormula>, BrewError> {
        index.describes(name, version)
    }
    fn catalog<'a>(&self, index: &'a Index) -> &'a Index {
        index.source_of(self)
    }
}

impl Described for CaskEntry {
    const KIND: &str = "cask";
    const PLACE: &str = "Caskroom";
    fn name(&self) -> &str {
        &self.token
    }
    fn version(&self) -> &str {
        &self.version
    }
    fn clean(&mut self) {
        CaskEntry::clean(self);
    }
    fn find(index: &Index, name: &str, version: &str) -> Result<Option<CaskEntry>, BrewError> {
        Ok(index.cask(name)?.filter(|cask| cask.version == version))
    }
    fn catalog<'a>(&self, index: &'a Index) -> &'a Index {
        index
    }
}

/// An entry of the signed catalog, and of which one.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub(crate) struct Entry<T> {
    /// The system that catalog is for.
    tag: String,
    /// When it was made, in seconds since 1970.
    pub made: i64,
    /// The version of Homebrew that made it.
    pub homebrew_version: String,
    /// The prefixes that have this version: with the last of them the entry goes.
    #[serde(default)]
    prefixes: Vec<String>,
    /// When it was kept, in seconds since 1970. A package put in place later by another
    /// program is not the one it was kept for.
    #[serde(default)]
    kept: i64,
    pub entry: T,
}

impl<T> Entry<T> {
    /// The day of its catalog.
    pub fn day(&self) -> String {
        ferro_model::format_date(self.made)
    }
}

/// Whether what is compiled for one is for the other: a directory of the user can be shared
/// by machines with another processor.
fn is_alike(tag: &str, other: &str) -> bool {
    let kind = |tag: &str| (tag.ends_with("_linux"), tag.starts_with("arm64"));
    kind(tag) == kind(other)
}

fn directory(root: &Path, kind: &str, name: &str) -> PathBuf {
    root.join("homebrew/entries").join(kind).join(name)
}

/// No entry is near it.
const MOST: u64 = 4 << 20;

/// Why what is in the place of an entry cannot be used.
struct Unusable {
    why: String,
    /// Nobody can use it.
    spoilt: bool,
}

fn hash(text: &str) -> String {
    let mut hasher = Hasher::new();
    hasher.update(text.as_bytes());
    hasher.finish().to_string()
}

/// What is kept of this version in the environment at `root`. An error says why what is
/// there cannot be used.
fn read<T: Described>(
    root: &Path,
    tag: &Tag,
    name: &str,
    version: &str,
) -> Result<Option<Entry<T>>, String> {
    let read = read_any(root, name, version).map_err(|unusable| unusable.why)?;
    Ok(read.filter(|entry| is_alike(&entry.tag, tag.as_str())))
}

/// The same, whatever the system it is for. Its digest tells one that is damaged, or was
/// changed by hand; who can write here can also change the catalog itself, once it is
/// verified.
fn read_any<T: Described>(
    root: &Path,
    name: &str,
    version: &str,
) -> Result<Option<Entry<T>>, Unusable> {
    if !valid_name(name) || !valid_version(version) {
        return Ok(None);
    }
    let path = directory(root, T::KIND, name).join(version);
    let unusable = |spoilt, why: &str| Unusable {
        why: format!("{} is not used: {why}", path.display()),
        spoilt,
    };
    let refused = |why: &str| unusable(true, why);
    let text = match ferro_platform::read_ordinary(&path, MOST).map(String::from_utf8) {
        Ok(Ok(text)) => text,
        Ok(Err(_)) => return Err(refused("it is not as FERRO wrote it")),
        Err(error) if error.kind() == ErrorKind::NotFound && !fs::is_link(&path) => {
            return Ok(None);
        }
        Err(error) => {
            // It may be only for now, or for this user.
            let other = matches!(error.kind(), ErrorKind::InvalidData | ErrorKind::NotFound);
            return Err(unusable(other || path.is_dir(), &error.to_string()));
        }
    };
    let (header, body) = text.split_once('\n').unwrap_or((&text, ""));
    let digest = header.strip_prefix(FORMAT).map(str::trim);
    let digest = digest.ok_or_else(|| {
        let newer = header.starts_with("ferro-homebrew-entry ");
        unusable(!newer, "this version of FERRO cannot read it")
    })?;
    if digest != hash(body) {
        return Err(refused("it is not as FERRO wrote it"));
    }
    let mut entry: Entry<T> = serde_json::from_str(body).map_err(|e| refused(&e.to_string()))?;
    if entry.entry.name() != name || entry.entry.version() != version {
        return Err(refused("it is about something else"));
    }
    entry.entry.clean();
    Ok(Some(entry))
}

/// Writes an entry. It is on the disk, with its name, before what it describes is put in
/// place: a power cut leaves at most one that serves nothing.
fn write<T: Described>(root: &Path, entry: &Entry<T>) -> Result<(), String> {
    let (name, version) = (entry.entry.name(), entry.entry.version());
    if !valid_name(name) || !valid_version(version) {
        return Err(format!("{name} {version} is not a name of file"));
    }
    let directory = directory(root, T::KIND, name);
    let path = directory.join(version);
    let failed = |why: String| format!("{} cannot be written: {why}", path.display());
    let body = serde_json::to_string(entry).map_err(|e| failed(e.to_string()))?;
    let text = format!("{FORMAT} {}\n{body}", hash(&body));
    let there = ferro_platform::read_ordinary(&path, MOST);
    if there.is_ok_and(|there| there == text.as_bytes()) {
        return Ok(());
    }
    // A file takes the place of anything but a directory.
    if fs::is_real_dir(&path) {
        fs::remove_any(&path).map_err(|e| failed(e.to_string()))?;
    }
    std::fs::create_dir_all(&directory).map_err(|e| failed(e.to_string()))?;
    fs::write_atomically(&path, text.as_bytes()).map_err(|e| failed(e.to_string()))?;
    let above = directory.ancestors().take(4);
    ferro_platform::flush_alone(above).map_err(|e| failed(e.to_string()))
}

/// Takes `prefix` off an entry, and those the packages were moved from, or that lost this
/// version: it goes with the last one it was kept for. `sure`: the version was there, and is not any more. Else one that is said to be of no prefix, or that
/// only a newer FERRO reads, stays.
fn forget<T: Described>(root: &Path, name: &str, version: &str, prefix: &str, sure: bool) {
    let path = directory(root, T::KIND, name).join(version);
    let goes = match read_any::<T>(root, name, version) {
        Ok(None) => false,
        Err(unusable) => unusable.spoilt,
        Ok(Some(mut entry)) => {
            let had = entry.prefixes.len();
            entry.prefixes.retain(|other| {
                let place = Path::new(other).join(T::PLACE);
                // What cannot be looked at may still have it.
                let has = !place.is_dir() || place.join(name).join(version).is_dir();
                other != prefix && has
            });
            match (entry.prefixes.is_empty(), had) {
                (true, 0) => sure,
                (true, _) => true,
                // It is still true of the others: that it could not be written is no matter.
                (false, there) => {
                    if there != entry.prefixes.len() {
                        let _ = write(root, &entry);
                    }
                    false
                }
            }
        }
    };
    if goes {
        let _ = fs::remove_any(&path);
    }
}

/// How a prefix is written in the entries: the same by whatever link it is reached.
fn written(prefix: &Prefix) -> String {
    let root = prefix.root();
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    root.to_string_lossy().into_owned()
}

/// The names in a directory.
fn inside(directory: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
    let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
    names.collect()
}

fn installed(keg: Keg) -> Installed {
    Installed {
        halfway: false,
        receipt: keg.receipt().unwrap_or_default(),
        keg,
        linked: false,
        pinned: None,
        others: Vec::new(),
    }
}

impl Ferro {
    /// What the catalog said of an installed version, in this environment or in another one.
    pub(crate) fn brew_kept<T: Described>(&self, name: &str, version: &str) -> Option<Entry<T>> {
        let tag = self.brew_tag().ok()?;
        let others = self.paths.environments().into_iter();
        let others = others.map(|paths| paths.root);
        let others = others.filter(|root| *root != self.paths.root);
        for root in std::iter::once(self.paths.root.clone()).chain(others) {
            match read(&root, &tag, name, version) {
                Ok(None) => {}
                Ok(entry) => return entry,
                Err(problem) => tracing::warn!("{problem}"),
            }
        }
        None
    }

    /// The same, in the environment at `root` alone.
    pub(crate) fn brew_kept_in<T: Described>(
        &self,
        root: &Path,
        name: &str,
        version: &str,
    ) -> Option<Entry<T>> {
        let tag = self.brew_tag().ok()?;
        read(root, &tag, name, version).ok().flatten()
    }

    /// The same of a package. One that an earlier FERRO kept does not say that it is the last
    /// one compiled for Intel Macs: `index`, beside which that catalog is, does.
    pub(crate) fn brew_kept_formula(
        &self,
        index: Option<&Index>,
        name: &str,
        version: &str,
    ) -> Option<Entry<BrewFormula>> {
        let mut kept = self.brew_kept::<BrewFormula>(name, version)?;
        let digest = |formula: &BrewFormula| formula.bottle.as_ref().map(|b| b.sha256.clone());
        if kept.entry.last.is_none()
            && let Some(last) = index.and_then(|index| index.last_of(name, &today()).ok()?)
            && last.version == version
            && digest(&last) == digest(&kept.entry)
        {
            kept.entry.last = last.last;
        }
        Some(kept)
    }

    /// Keeps what `index` says of these, which are about to be put in place. That it cannot
    /// be does not prevent an installation.
    pub(crate) fn brew_keep<T: Described>(&self, index: &Index, entries: Vec<T>) {
        for entry in entries {
            if !self.brew_keep_of(entry.catalog(index), entry) {
                return;
            }
        }
    }

    /// Keeps what the catalog `of` says of one.
    fn brew_keep_of<T: Described>(&self, of: &Index, entry: T) -> bool {
        let Ok(tag) = self.brew_tag() else {
            return false;
        };
        self.brew_write(Entry {
            tag: tag.as_str().to_owned(),
            made: of.generated_at(),
            homebrew_version: of.homebrew_version().to_owned(),
            prefixes: Vec::new(),
            kept: ferro_db::now(),
            entry,
        })
    }

    /// Keeps an entry for this prefix, and for those it was kept for. False when nothing can
    /// be written, which is said once: it is the same for all of them.
    fn brew_write<T: Described>(&self, mut entry: Entry<T>) -> bool {
        let Ok(place) = self.brew_place() else {
            return false;
        };
        let root = &self.paths.root;
        let there = read_any::<T>(root, entry.entry.name(), entry.entry.version());
        if let Ok(Some(there)) = there {
            entry.prefixes = there.prefixes;
        } else {
            entry.prefixes.clear();
        }
        let prefix = written(&place.prefix);
        if !entry.prefixes.contains(&prefix) {
            entry.prefixes.push(prefix);
        }
        let Err(problem) = write(root, &entry) else {
            return true;
        };
        if !self.brew_unkept.replace(true) {
            tracing::warn!("what Homebrew's catalog says of the packages is not kept: {problem}");
        }
        false
    }

    /// Keeps what `index` says of all that is installed at the version it describes, and is
    /// not kept yet: before another catalog takes its place, and for what Homebrew itself
    /// installed. Only when FERRO takes care of these packages, or is alone to.
    pub(crate) fn brew_keep_all(&self, index: &Index) {
        let Ok(prefix) = self.brew_place().map(|place| place.prefix) else {
            return;
        };
        let retired = shellenv::is_shim(&prefix.root().join("bin/brew"));
        if !(retired || self.brew_adopted().unwrap_or_default()) {
            return;
        }
        let mine = written(&prefix);
        for name in prefix.names() {
            for keg in prefix.kegs(&name) {
                let here = installed(keg);
                let (version, since) = (&here.keg.version, here.receipt.time());
                if plan::is_published(&here) {
                    self.brew_keep_one::<BrewFormula>(index, &name, version, since, &mine);
                }
            }
        }
        for cask in self.cask_list().unwrap_or_default() {
            if let Some(version) = cask.version.as_ref().filter(|_| cask.is_published()) {
                self.brew_keep_one::<CaskEntry>(index, &cask.token, version, cask.time, &mine);
            }
        }
    }

    /// Keeps what `index` says of a package that is about to go, if it is not kept yet.
    pub(crate) fn brew_keep_here(&self, index: &Index, here: &Installed) {
        let Ok(place) = self.brew_place() else { return };
        let (name, version) = (&here.keg.name, &here.keg.version);
        let (since, mine) = (here.receipt.time(), written(&place.prefix));
        self.brew_keep_one::<BrewFormula>(index, name, version, since, &mine);
    }

    /// The same of an application.
    pub(crate) fn cask_keep_here(&self, index: &Index, here: &Cask) {
        let Ok(place) = self.brew_place() else { return };
        if let Some(version) = &here.version {
            let mine = written(&place.prefix);
            self.brew_keep_one::<CaskEntry>(index, &here.token, version, here.time, &mine);
        }
    }

    /// `since`: when this version was put in the prefix `mine`.
    fn brew_keep_one<T: Described>(
        &self,
        index: &Index,
        name: &str,
        version: &str,
        since: Option<i64>,
        mine: &str,
    ) {
        // It would be refused as the one before was.
        if self.brew_unkept.get() {
            return;
        }
        let Ok(tag) = self.brew_tag() else { return };
        let there = read::<T>(&self.paths.root, &tag, name, version);
        // The one it was installed with stays: the same version can be compiled again. Unless
        // another program has put it in place since.
        if let Ok(Some(there)) = &there
            && since.is_none_or(|since| since <= there.kept)
            && there.prefixes.iter().any(|prefix| prefix == mine)
        {
            return;
        }
        let replaced = match &there {
            Ok(Some(there)) => since.is_some_and(|since| since > there.kept),
            _ => true,
        };
        match (T::find(index, name, version), there) {
            (Ok(Some(entry)), _) if replaced => {
                self.brew_keep_of(index, entry);
            }
            (_, Ok(Some(there))) => {
                if !there.prefixes.iter().any(|prefix| prefix == mine) {
                    self.brew_write(there);
                }
            }
            _ => {
                if let Some(entry) = self.brew_kept::<T>(name, version) {
                    self.brew_write(entry);
                }
            }
        }
    }

    /// Keeps under the name `now` too what is kept of an application whose name was `former`.
    pub(crate) fn cask_keep_as(&self, former: &str, now: &str, version: &str) {
        if let Some(mut kept) = self.brew_kept::<CaskEntry>(former, version) {
            now.clone_into(&mut kept.entry.token);
            self.brew_write(kept);
        }
    }

    /// Keeps here too what another environment has of this version, about to be put in place.
    pub(crate) fn brew_keep_other<T: Described>(&self, name: &str, version: &str) {
        if let Some(entry) = self.brew_kept::<T>(name, version) {
            self.brew_write(Entry {
                kept: ferro_db::now(),
                ..entry
            });
        }
    }

    /// Removes what is kept of versions that are gone from this prefix, by FERRO or by
    /// Homebrew. Only by the one that has the lock of the environment: another one keeps an
    /// entry before it puts its package in place.
    ///
    /// Not those that `ferro rollback` or a snapshot may bring back: they are looked for once
    /// there is something to remove.
    pub(crate) fn brew_sweep(&self, place: &Place) {
        let (prefix, caskroom) = (&place.prefix, place.as_homebrew().caskroom);
        let wanted = OnceCell::new();
        let wanted = || wanted.get_or_init(|| self.brew_may_come_back());
        let mine = written(prefix);
        // Not there for now (another disk): what is in it is not gone.
        if prefix.cellar().is_dir() {
            self.brew_sweep_of::<BrewFormula>(&mine, |name, version| {
                prefix.keg(name, version).path.is_dir() || wanted().package(name, version)
            });
        }
        if caskroom.is_dir() {
            self.brew_sweep_of::<CaskEntry>(&mine, |token, version| {
                caskroom.join(token).join(version).is_dir() || wanted().application(token, version)
            });
        }
    }

    fn brew_sweep_of<T: Described>(&self, prefix: &str, there: impl Fn(&str, &str) -> bool) {
        let root = &self.paths.root;
        for name in inside(&directory(root, T::KIND, "")) {
            let directory = directory(root, T::KIND, &name);
            for version in inside(&directory) {
                let path = directory.join(&version);
                if version.contains(fs::ASIDE) {
                    if fs::is_left_over(&path) {
                        let _ = std::fs::remove_file(path);
                    }
                } else if !there(&name, &version) {
                    forget::<T>(root, &name, &version, prefix, false);
                }
            }
            // Unless it still has some.
            let _ = std::fs::remove_dir(&directory);
        }
    }

    /// Forgets all that is kept of a package or of an application that is removed, but for
    /// what may bring it back.
    pub(crate) fn brew_unkeep<T: Described>(&self, name: &str) {
        let Ok(place) = self.brew_place() else { return };
        let (root, prefix) = (&self.paths.root, written(&place.prefix));
        if valid_name(name) {
            let directory = directory(root, T::KIND, name);
            let wanted = self.brew_may_come_back();
            for version in inside(&directory) {
                if wanted.has(T::KIND, name, &version) {
                    continue;
                }
                forget::<T>(root, name, &version, &prefix, true);
            }
            let _ = std::fs::remove_dir(&directory);
        }
    }

    /// What Homebrew says of the version that is installed: its catalog of today when it
    /// still has it, else what was kept, with the day of the catalog it is from.
    pub(crate) fn brew_described(
        &self,
        index: Option<&Index>,
        keg: &Keg,
    ) -> Result<Option<(BrewFormula, Option<String>)>, Error> {
        let known = index.map(|i| i.describes(&keg.name, &keg.version));
        if let Some(formula) = known.transpose()?.flatten() {
            return Ok(Some((formula, None)));
        }
        let kept = self.brew_kept::<BrewFormula>(&keg.name, &keg.version);
        Ok(kept.map(|kept| {
            let day = kept.day();
            (kept.entry, Some(day))
        }))
    }

    /// The same for what works, more or less, with another version too, when nothing is
    /// known of this one; what there is to say of where it is from.
    pub(crate) fn brew_described_or_near(
        &self,
        index: Option<&Index>,
        keg: &Keg,
    ) -> Result<Option<(BrewFormula, Option<String>)>, Error> {
        let version = &keg.version;
        if let Some((formula, day)) = self.brew_described(index, keg)? {
            let from = day.map(|day| kept_from(version, &day));
            return Ok(Some((formula, from)));
        }
        let other = index.map(|i| i.get(&keg.name)).transpose()?.flatten();
        Ok(other.map(|formula| {
            let from = format!(
                "that of {}: nothing is kept of what Homebrew said of {version}",
                formula.version
            );
            (formula, Some(from))
        }))
    }

    // ----- Installing again --------------------------------------------------------------

    /// From now on, installing again brings the version of today, as with Homebrew: the one
    /// that is there only comes back when its catalog has none that can be installed.
    pub fn brew_reinstall_latest(&mut self) {
        self.brew_latest = true;
    }

    /// What installing `names` again comes to. What is installed is put back at the version
    /// it has: with the catalog of today when it has this version, else with what was kept
    /// of the one it was installed from, without a network too. `index`: the catalog, or why
    /// there is none.
    pub(crate) fn brew_plan_again(
        &self,
        index: Result<Index, Error>,
        names: &[String],
    ) -> Result<Plan, Error> {
        let (index, problem) = match index {
            Ok(index) => (Some(index), None),
            Err(error) => (None, Some(error)),
        };
        let index = index.as_ref();
        let place = self.brew_place()?;
        let today = today();
        let system = self.brew_system(&place, index, &today)?;
        let mut rest = Vec::new();
        let mut again: Vec<(plan::Step, String)> = Vec::new();
        for name in names {
            let name = self.brew_short(name)?;
            let here = self.brew_installed(&name)?;
            // What was compiled with options has no compiled package to come back from.
            let here = here.filter(|h| plan::is_published(h) && h.receipt.options().is_empty());
            // Nothing of what the catalog says is in the way of this, but that is.
            let root = here.as_ref();
            let root = root.and_then(|here| survey::root_has(&place.as_homebrew(), here));
            if let (Some(here), Some(why)) = (&here, root) {
                return Err(BrewError::Unavailable {
                    name: here.keg.name.clone(),
                    reason: format!("it stays as it is: {why}"),
                }
                .into());
            }
            let step = match &here {
                Some(here) => self.brew_step_again(index, problem.as_ref(), here, &system)?,
                None => None,
            };
            match step {
                Some(step)
                    if again
                        .iter()
                        .any(|(s, _)| s.formula.name == step.0.formula.name) => {}
                Some(step) => again.push(step),
                None => rest.push(name),
            }
        }
        let mut plan = match (index, problem) {
            _ if rest.is_empty() => Plan::default(),
            (Some(index), _) => self.brew_plan_with(index, &rest, Mode::Reinstall)?,
            (None, problem) => return Err(problem.unwrap_or(Error::NoHomebrew)),
        };
        for step in &plan.steps {
            let name = &step.formula.name;
            let asked = rest
                .iter()
                .any(|r| r == name || r.ends_with(&format!("/{name}")));
            if let Some(before) = step
                .replaces
                .as_ref()
                .filter(|_| asked && !self.brew_latest)
            {
                plan.warnings.push(format!(
                    "{name}: nothing is kept of what Homebrew said of {before}, so {} takes its place",
                    step.formula.version
                ));
            }
        }
        // What the others need comes before them.
        let needs = |step: &plan::Step| step.kept.as_ref().map_or(0, |kept| kept.needs.len());
        again.sort_by_key(|(step, _)| needs(step));
        let mut more = Plan::default();
        self.brew_missing(index, &place.prefix, &again, &system, &mut more)?;
        more.steps.retain(|step| {
            !plan
                .steps
                .iter()
                .any(|s| s.formula.name == step.formula.name)
        });
        plan.steps.splice(0..0, more.steps);
        plan.renames.extend(more.renames);
        plan.warnings.extend(more.warnings);
        for (step, warning) in again {
            let other = plan
                .steps
                .iter()
                .find(|s| s.formula.name == step.formula.name);
            // Something else that is asked for needs its version of today.
            if let Some(other) = other {
                plan.warnings.push(format!(
                    "{} is brought to {}, which another package needs",
                    step.formula.name, other.formula.version
                ));
                continue;
            }
            plan.warnings.push(warning);
            plan.steps.push(step);
        }
        self.brew_allowed(plan)
    }

    /// `here`, put in place again at its own version, and what to say of it; `None` when
    /// the catalog of today does it as for any other package, or when nothing is kept.
    fn brew_step_again(
        &self,
        index: Option<&Index>,
        problem: Option<&Error>,
        here: &Installed,
        system: &plan::System<'_>,
    ) -> Result<Option<(plan::Step, String)>, Error> {
        let Keg { name, version, .. } = &here.keg;
        let current = index.map(|i| i.get(name)).transpose()?.flatten();
        if let (true, Some(index)) = (self.brew_latest, index)
            && let Lookup::Formula(latest)
            | Lookup::Renamed {
                formula: latest, ..
            } = index.resolve(name)?
            && latest.version != *version
            && plan::refusal(&latest, system).is_none()
        {
            return Ok(None);
        }
        if let Some(formula) = current.as_ref().filter(|f| f.version == *version) {
            let disabled = formula.disabled.as_ref();
            let Some(disabled) = disabled.filter(|_| formula.is_disabled(system.today)) else {
                return Ok(None);
            };
            let said = format!(
                "{name} {version} is only put back: {}",
                leaving::refused(disabled)
            );
            let step = plan::again(here, formula.clone(), None, system)?;
            return Ok(Some((step, said)));
        }
        let Some(kept) = self.brew_kept_formula(index, name, version) else {
            return Ok(None);
        };
        // As for any other installation of it, it is asked for.
        if kept.entry.last.is_some() && index.is_none_or(|index| !index.takes_last()) {
            return Ok(None);
        }
        let now = match (&current, problem) {
            (Some(formula), _) if formula.is_disabled(system.today) => {
                "Homebrew has disabled it since".to_owned()
            }
            (Some(formula), _) => has_now(name, &formula.version),
            (None, Some(problem)) => problem.to_string(),
            (None, None) => match index.map(|i| i.resolve(name)).transpose()? {
                Some(Lookup::Renamed { formula, .. }) => {
                    format!("it is called {} now (`ferro upgrade {name}`)", formula.name)
                }
                _ => "Homebrew no longer publishes it".to_owned(),
            },
        };
        let said = put_back(name, version, &kept.day(), &now);
        let needs = here.receipt.needs();
        let origin = plan::Kept {
            made: kept.made,
            homebrew_version: kept.homebrew_version.clone(),
            needs,
            theirs: None,
        };
        let step = plan::again(here, kept.entry, Some(origin), system)?;
        Ok(Some((step, said)))
    }

    /// Plans what packages put in place again need and that is not there. What cannot come
    /// is told: they come back all the same, as they were.
    fn brew_missing(
        &self,
        index: Option<&Index>,
        prefix: &Prefix,
        again: &[(plan::Step, String)],
        system: &plan::System<'_>,
        plan: &mut Plan,
    ) -> Result<(), Error> {
        let mut missing: Vec<(String, &str)> = Vec::new();
        for (step, _) in again {
            let formula = &step.formula;
            let needs = step.kept.iter().flat_map(|kept| &kept.needs);
            let needs = needs.filter_map(|need| need.name.rsplit('/').next());
            for need in needs.chain(formula.dependencies.iter().map(String::as_str)) {
                let need = prefix.current_name(need.to_owned());
                let known = missing.iter().any(|(name, _)| *name == need);
                if !known && self.brew_installed(&need)?.is_none() {
                    missing.push((need, &formula.name));
                }
            }
        }
        for (need, by) in missing {
            let was = again.iter().filter_map(|(step, _)| step.kept.as_ref());
            let was = was.flat_map(|kept| &kept.needs).find(|was| {
                let name = was.name.rsplit('/').next().unwrap_or_default();
                prefix.current_name(name.to_owned()) == need && !was.version.is_empty()
            });
            let Some(index) = index else {
                plan.warnings
                    .push(format!("{by} needs {need}, which is not installed"));
                continue;
            };
            let planned = Planner::new(index, system)
                .and_then(|p| p.plan(std::slice::from_ref(&need), Mode::Install));
            match planned {
                Ok(planned) => {
                    for mut step in planned.steps {
                        let name = &step.formula.name;
                        let now = &step.formula.version;
                        if let Some(was) = was.filter(|was| *name == need && was.version != *now) {
                            plan.warnings.push(format!(
                                "{by} was installed with {need} {}, which is not here any more: \
                                 {now} takes its place",
                                was.version
                            ));
                        }
                        if !plan.steps.iter().any(|s| s.formula.name == *name) {
                            step.on_request = false;
                            plan.steps.push(step);
                        }
                    }
                    plan.renames.extend(planned.renames);
                    plan.warnings.extend(planned.warnings);
                }
                Err(error) => plan.warnings.push(format!(
                    "{by} needs {need}, which is not installed and cannot be: {error}"
                )),
            }
        }
        Ok(())
    }

    /// The entry an installed application was put in place with, for it to be again at the
    /// version it has. Without a digest, nothing says that the file at its address still is
    /// the one of this version.
    pub(crate) fn cask_kept(&self, here: &Cask) -> Option<Entry<CaskEntry>> {
        let version = here.version.as_ref().filter(|_| here.is_published())?;
        let kept = self.brew_kept::<CaskEntry>(&here.token, version)?;
        kept.entry.sha256.is_some().then_some(kept)
    }
}

/// Where what is used of an older version comes from.
pub(crate) fn kept_from(version: &str, day: &str) -> String {
    format!("{version}, as Homebrew's catalog of {day} described it")
}

/// The same of what is installed again. `now`: why not from the catalog of today.
pub(crate) fn put_back(name: &str, version: &str, day: &str, now: &str) -> String {
    format!("{name} is put back at {}: {now}", kept_from(version, day))
}

/// That Homebrew has another version, and how to have it.
pub(crate) fn has_now(name: &str, version: &str) -> String {
    format!("Homebrew has {version} now (`ferro upgrade {name}`)")
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;

    /// As the first FERRO that kept them wrote them. They are never changed: those of an
    /// installed package are as old as it is.
    const OLD: [(&str, &str, &str); 2] = [
        (
            "formula/jq/1.8.2",
            "ferro-homebrew-entry 1 @",
            r#"{"tag":"x86_64_linux","made":1796083200,"homebrew_version":"7.0.22","entry":{"name":"jq","version":"1.8.2","version_scheme":0,"rebuild":1,"description":"JSON processor","bottle":{"sha256":"000","cellar":":any"},"dependencies":["oniguruma"],"steps":[{"type":"mkdir_p"}],"service":{"service_run_args":[["jq"]]}}}"#,
        ),
        (
            "cask/font-test/6.2",
            "ferro-homebrew-entry 1 @",
            r#"{"tag":"x86_64_linux","made":1796083200,"homebrew_version":"7.0.22","entry":{"token":"font-test","version":"6.2","names":["Test"],"description":"","urls":["https://example.com/6.2.zip"],"url_specs":{},"sha256":"000","artifacts":[{"font":["Test.ttf"]}],"depends_on":{}}}"#,
        ),
    ];

    #[test]
    fn what_was_kept_long_ago_is_still_read() {
        let dir = TempDir::new("kept");
        for (path, header, body) in OLD {
            let path = dir.path().join("homebrew/entries").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let header = header.replace('@', &hash(body));
            std::fs::write(path, format!("{header}\n{body}")).unwrap();
        }
        let machine = |os, arch| Tag::of(ferro_model::Platform::new(os, arch), Some("26.0"));
        let linux = machine(ferro_model::Os::Linux, ferro_model::Arch::X86_64).unwrap();
        let formula = read::<BrewFormula>(dir.path(), &linux, "jq", "1.8.2");
        let formula = formula.unwrap().unwrap();
        assert_eq!(formula.day(), "2026-12-01");
        assert_eq!(formula.entry.dependencies, ["oniguruma"]);
        assert_eq!(formula.entry.bottle.unwrap().sha256, "000");
        assert!(formula.entry.steps.len() == 1 && formula.entry.service.is_some());
        let cask = read::<CaskEntry>(dir.path(), &linux, "font-test", "6.2");
        let cask = cask.unwrap().unwrap().entry;
        assert_eq!(cask.urls, ["https://example.com/6.2.zip"]);
        assert_eq!(cask.sha256.as_deref(), Some("000"));
        assert_eq!(cask.artifacts.len(), 1);

        // What a machine of another kind left in the same directory is not for this one.
        let other = machine(ferro_model::Os::Macos, ferro_model::Arch::Aarch64).unwrap();
        let formula = read::<BrewFormula>(dir.path(), &other, "jq", "1.8.2");
        assert!(formula.unwrap().is_none());
    }
}
