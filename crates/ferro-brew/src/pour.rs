//! Putting a bottle in place, and taking a package away.
//!
//! A bottle is prepared aside ([`stage`]: unpacked, its paths changed for this
//! prefix), several at a time and without anything to see; then put in place one
//! after the other ([`place`]): the previous version unlinked, the new one linked, and
//! everything put back if something fails. The previous version stays in the `Cellar`,
//! as with Homebrew, until it is cleaned up: going back to it is a matter of links.
//!
//! What an interruption leaves is a directory in [`Prefix::staging`], with the journal
//! of what was being done: [`recover`] undoes it.

use std::fs;
use std::path::{Path, PathBuf};

use ferro_archive::{ArchiveError, InPrefix, Limits};
use ferro_model::ArchiveFormat;
use ferro_platform::Twins;

use crate::elsewhere::Source;
use crate::fs::{Journal, failed, is_real_dir, present, relative, remove_any, resolved};
use crate::link::{self, Conflict, Links};
use crate::relocate::{self, Recipe, Relocation};
use crate::{
    BrewError, BrewFormula, Keg, Origin, Prefix, Receipt, Tag, defaults, elsewhere, runtime,
    service,
};

/// The largest package of Homebrew (`texlive`) has 200,000 files and 4.5 GB; its
/// digest, signed with the catalog, was checked before it is unpacked.
const LIMITS: Limits = Limits {
    max_entries: 2_000_000,
    max_bytes: 64 * 1024 * 1024 * 1024,
};

/// A package ready to be put in place.
#[derive(Debug)]
pub struct Staged {
    /// The directory of this operation in [`Prefix::staging`].
    directory: PathBuf,
    /// The package in it.
    path: PathBuf,
    pub relocation: Relocation,
    /// What it could not undo is still in it.
    keep: bool,
}

impl Staged {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.keep {
            let _ = remove_any(&self.directory);
        }
    }
}

/// How a package is to be linked in the prefix.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Linking {
    /// Its commands and libraries in the shared directories.
    Full,
    /// Only `opt/<name>`, where the packages that need it look.
    OptOnly,
}

/// What to put in place.
#[derive(Clone, Debug)]
pub struct Placement<'a> {
    pub formula: &'a BrewFormula,
    pub linking: Linking,
    /// Packages that give it their place in the prefix.
    pub unlink: &'a [String],
    /// Replace files that belong to nobody or to another package.
    pub overwrite: bool,
    pub linux: bool,
    pub home: &'a Path,
}

/// A package put in place.
#[derive(Debug)]
pub struct Poured {
    pub keg: Keg,
    /// The version it takes over from.
    pub previous: Option<String>,
    pub links: Option<Links>,
    /// Why it is not linked although it should be.
    pub conflict: Option<Conflict>,
    /// New versions of configuration files, written beside those the user changed.
    pub configuration: Vec<PathBuf>,
}

/// A number of its own for an operation.
pub(crate) fn operation(prefix: &Prefix, name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    prefix
        .staging()
        .join(format!("{name}-{}-{next}", std::process::id()))
}

/// Unpacks the bottle `archive`, whose digest was verified, and makes it one of
/// `prefix`. `twins`: other installed copies of the package.
pub fn stage(
    prefix: &Prefix,
    tag: &Tag,
    formula: &BrewFormula,
    archive: &Path,
    origin: &Origin<'_>,
    twins: Twins,
) -> Result<Staged, BrewError> {
    let directory = operation(prefix, &formula.name);
    let result = ferro_platform::flushing(&prefix.staging(), || {
        prepare(prefix, tag, formula, (archive, origin), twins, &directory)
    });
    if result.is_err() {
        let _ = remove_any(&directory);
    }
    result
}

fn prepare(
    prefix: &Prefix,
    tag: &Tag,
    formula: &BrewFormula,
    (archive, origin): (&Path, &Origin<'_>),
    twins: Twins,
    directory: &Path,
) -> Result<Staged, BrewError> {
    let refused = |problem: String| BrewError::Bottle {
        name: formula.name.clone(),
        problem,
    };
    let unpacked = directory.join("new");
    if let Some(theirs) = origin.theirs
        && matches!(theirs.source, Source::Archive { .. })
    {
        let path = elsewhere::prepared(formula, theirs, archive, directory)?;
        Receipt::poured(formula, origin).write(&path)?;
        return Ok(Staged {
            directory: directory.to_path_buf(),
            path,
            relocation: Relocation::default(),
            keep: false,
        });
    }
    let mut twins = twins.below(Path::new(&formula.name).join(&formula.version));
    ferro_archive::extract_beside(
        archive,
        ArchiveFormat::TarGz,
        &unpacked,
        &ferro_archive::Options {
            strip_components: 0,
            limits: LIMITS,
            hard_links: true,
            // `<name>/<version>`, as in the `Cellar`: the prefix is one level up.
            prefix: Some(InPrefix { levels: 1 }),
            dates: true,
        },
        &mut twins,
    )
    .map_err(|error| match error {
        // The disk, not the package.
        ArchiveError::Io {
            action,
            path,
            source,
        } => BrewError::Io {
            action,
            path,
            source,
        },
        error => refused(error.to_string()),
    })?;
    // Exactly the package it is said to be.
    let only = |dir: &Path| -> Option<String> {
        let mut entries = fs::read_dir(dir).ok()?.flatten();
        let entry = entries.next()?;
        (entries.next().is_none() && entry.file_type().ok()?.is_dir())
            .then(|| entry.file_name().into_string().ok())?
    };
    let name = only(&unpacked);
    let version = name.as_ref().and_then(|n| only(&unpacked.join(n)));
    if name.as_deref() != Some(&formula.name) || version.as_deref() != Some(&formula.version) {
        return Err(refused(format!(
            "it holds {} {}, not {} {}",
            name.unwrap_or_default(),
            version.unwrap_or_default(),
            formula.name,
            formula.version
        )));
    }
    let path = unpacked.join(&formula.name).join(&formula.version);
    let relocation = relocate::relocate(
        &path,
        &Recipe::new(formula, &origin.dependencies, prefix, tag)?,
        &mut twins.below(""),
    )?;
    if let Some(theirs) = origin.theirs {
        elsewhere::prepared(formula, theirs, archive, directory)?;
    }
    Receipt::poured(formula, origin).write(&path)?;
    Ok(Staged {
        directory: directory.to_path_buf(),
        path,
        relocation,
        keep: false,
    })
}

/// Writes prepared packages to the disk, all at once, before the first is put in place:
/// what is in the `Cellar` is an installed package, whatever happens to the machine.
pub fn flush(staged: &[Staged]) -> Result<(), BrewError> {
    let Some(first) = staged.first() else {
        return Ok(());
    };
    let paths: Vec<&Path> = staged.iter().map(|s| s.path.as_path()).collect();
    ferro_platform::flush(&paths, &[]).map_err(failed("write to the disk", &first.path))
}

/// Puts a prepared package in place and links it. If it fails, everything is as it
/// was. After [`flush`].
pub fn place(
    prefix: &Prefix,
    mut staged: Staged,
    placement: &Placement<'_>,
) -> Result<Poured, BrewError> {
    let formula = placement.formula;
    let keg = prefix.keg(&formula.name, &formula.version);
    let previous = prefix.active(&formula.name);
    let mut journal = Journal::open(&staged.directory, &keg.name)?;
    match put(
        prefix,
        &staged,
        placement,
        &keg,
        previous.as_ref(),
        &mut journal,
    )
    .and_then(|poured| finished(&mut journal, poured))
    {
        Ok(poured) => {
            journal.commit();
            Ok(poured)
        }
        Err(error) => {
            let problems = journal.undo();
            if problems.is_empty() {
                return Err(error);
            }
            staged.keep = true;
            Err(BrewError::NotUndone {
                error: error.to_string(),
                problems,
            })
        }
    }
}

fn put(
    prefix: &Prefix,
    staged: &Staged,
    placement: &Placement<'_>,
    keg: &Keg,
    previous: Option<&Keg>,
    journal: &mut Journal,
) -> Result<Poured, BrewError> {
    let formula = placement.formula;
    // Before it is in its place, where it is never seen without them.
    if let Some(service) = service::Service::read(formula, prefix, placement.home, placement.linux)
    {
        let keg = Keg {
            path: staged.path.clone(),
            ..keg.clone()
        };
        service::write_into_keg(&service, &keg, placement.linux)?;
        ferro_platform::flush_alone([&*staged.path])
            .map_err(failed("write to the disk", &staged.path))?;
    }
    prefix.prepare()?;
    journal
        .linking(&keg.path)
        .map_err(failed("write to", &staged.directory))?;
    if placement.linux {
        runtime::dynamic_linker(prefix)?;
    }
    if let Some(previous) = previous {
        link::unlink(prefix, previous, journal)?;
    }
    give_way(prefix, placement.unlink, journal)?;
    let rack = prefix.rack(&keg.name);
    journal
        .create_dir_all(&rack)
        .map_err(failed("create", &rack))?;
    // The same version may be there already, or what an interruption left.
    journal
        .replace(&keg.path, &staged.path, &staged.directory.join("old"))
        .map_err(failed("move", &staged.path))?;

    let (mut links, mut conflict) = (None, None);
    match placement.linking {
        Linking::OptOnly => link::optlink(prefix, keg, journal)?,
        Linking::Full => {
            let options = link::Options {
                overwrite: placement.overwrite,
            };
            match link::link(
                prefix,
                keg,
                Some(formula),
                &options,
                &replaced(prefix),
                journal,
            )? {
                Ok(made) => links = Some(made),
                Err(found) => conflict = Some(found),
            }
        }
    }
    if placement.linux {
        runtime::dynamic_linker(prefix)?;
        runtime::compiler_libraries(prefix)?;
    }
    let configuration = defaults::install(prefix, keg, journal)?;
    Ok(Poured {
        keg: keg.clone(),
        previous: previous
            .map(|k| k.version.clone())
            .filter(|v| *v != keg.version),
        links,
        conflict,
        configuration,
    })
}

/// Makes `version`, which is still in the `Cellar`, the one in use.
pub fn switch(prefix: &Prefix, name: &str, version: &str) -> Result<Keg, BrewError> {
    let kegs = prefix.kegs(name);
    let keg = kegs
        .iter()
        .find(|k| k.version == version)
        .cloned()
        .ok_or_else(|| BrewError::NotInstalled {
            name: format!("{name} {version}"),
        })?;
    let linked = prefix.linked(name).is_some();
    in_a_journal(prefix, name, |journal| {
        journal
            .linking(&keg.path)
            .map_err(failed("write to", journal.directory()))?;
        if let Some(active) = prefix.active(name) {
            link::unlink(prefix, &active, journal)?;
        }
        if !linked {
            return link::optlink(prefix, &keg, journal);
        }
        link_or_fail(prefix, &keg, false, journal).map(drop)
    })?;
    Ok(keg)
}

/// Removes every version of a package. Its configuration and its data (`etc`, `var`)
/// stay.
pub fn remove(prefix: &Prefix, name: &str) -> Result<Vec<Keg>, BrewError> {
    let kegs = prefix.kegs(name);
    if kegs.is_empty() {
        return Err(BrewError::NotInstalled {
            name: name.to_owned(),
        });
    }
    in_a_journal(prefix, name, |journal| {
        for keg in &kegs {
            link::unlink(prefix, keg, journal)?;
            link::forget(prefix, keg, journal)?;
        }
        let rack = prefix.rack(name);
        journal.remove(&rack).map_err(failed("remove", &rack))?;
        // Its former names, or a package that takes one could not be installed.
        for link in links_to(prefix.cellar(), &rack) {
            journal.remove(&link).map_err(failed("remove", &link))?;
        }
        sweep(prefix, name, journal)
    })?;
    Ok(kegs)
}

/// The links of a directory that lead to `target`.
pub(crate) fn links_to(directory: &Path, target: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(directory).into_iter().flatten().flatten();
    entries
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_symlink()))
        .map(|entry| entry.path())
        .filter(|path| resolved(path) == target)
        .collect()
}

/// Gives a package the name Homebrew has for it now, as `brew migrate`: its versions
/// move to the `Cellar` of this name, linked and pinned as they were. The former name
/// leads to it, for the packages made with it.
pub fn rename(prefix: &Prefix, former: &str, name: &str) -> Result<Keg, BrewError> {
    let active = prefix
        .active(former)
        .ok_or_else(|| BrewError::NotInstalled {
            name: former.to_owned(),
        })?;
    let (linked, pinned) = (prefix.linked(former).is_some(), prefix.pinned(former));
    let (from, to) = (prefix.rack(former), prefix.rack(name));
    if !crate::valid_name(name) || !prefix.kegs(name).is_empty() {
        return Err(BrewError::Refused(format!(
            "{former} is now called {name}, which is installed already"
        )));
    }
    // All the names it is found by: programs were made with the first ones too.
    let opt = prefix.root().join("opt");
    let entries = fs::read_dir(&opt).into_iter().flatten().flatten();
    let known: Vec<(PathBuf, String)> = entries
        .map(|entry| entry.path())
        .filter_map(|link| Some((prefix.owner(&link)?, link)))
        .filter(|(keg, _)| keg.name == former)
        .map(|(keg, link)| (link, keg.version))
        .collect();
    in_a_journal(prefix, name, |journal| {
        link::unlink(prefix, &active, journal)?;
        for keg in prefix.kegs(former) {
            link::forget(prefix, &keg, journal)?;
        }
        if present(&to) {
            // Without a receipt: what an interruption left.
            journal.remove(&to).map_err(failed("remove", &to))?;
        }
        journal.rename(&from, &to).map_err(failed("move", &from))?;
        let mut names = links_to(prefix.cellar(), &from);
        names.push(from.clone());
        for link in names {
            journal
                .remove(&link)
                .and_then(|()| journal.symlink(Path::new(name), &link))
                .map_err(failed("write", &link))?;
        }
        let keg = prefix.keg(name, &active.version);
        if linked {
            link_or_fail(prefix, &keg, false, journal)?;
        } else {
            link::optlink(prefix, &keg, journal)?;
        }
        let links = [
            Some((opt.join(former), &active.version)),
            pinned.as_ref().map(|v| (prefix.pin_record(name), v)),
        ];
        let known = known.iter().map(|(link, version)| (link.clone(), version));
        for (link, version) in known.chain(links.into_iter().flatten()) {
            if !present(&link) {
                let directory = link.parent().unwrap_or(prefix.root());
                let target = relative(directory, &prefix.keg(name, version).path);
                journal
                    .symlink(&target, &link)
                    .map_err(failed("write", &link))?;
            }
        }
        Ok(keg)
    })
}

/// Removes the links that led to a package that is gone and are not those of
/// [`link::link`]: its installation made them (`psql-18` of PostgreSQL).
fn sweep(prefix: &Prefix, name: &str, journal: &mut Journal) -> Result<(), BrewError> {
    let (rack, opt) = (prefix.rack(name), prefix.opt(name));
    let mut stack: Vec<PathBuf> = ["bin", "sbin", "lib", "include", "share"]
        .iter()
        .map(|directory| prefix.root().join(directory))
        .filter(|directory| is_real_dir(directory))
        .collect();
    while let Some(directory) = stack.pop() {
        for entry in fs::read_dir(&directory).into_iter().flatten().flatten() {
            let (path, kind) = (entry.path(), entry.file_type());
            if kind.as_ref().is_ok_and(fs::FileType::is_dir) {
                stack.push(path);
            } else if kind.is_ok_and(|k| k.is_symlink()) {
                let target = resolved(&path);
                if (target.starts_with(&rack) || target.starts_with(&opt)) && !path.exists() {
                    journal.remove(&path).map_err(failed("remove", &path))?;
                }
            }
        }
    }
    Ok(())
}

/// Removes a version that is not the one in use, nor the one `opt` leads other
/// packages to.
pub fn remove_version(prefix: &Prefix, keg: &Keg) -> Result<(), BrewError> {
    if prefix.active(&keg.name).as_ref() == Some(keg)
        || prefix.in_opt(&keg.name).as_ref() == Some(&keg.version)
    {
        return Err(BrewError::InUse {
            name: keg.name.clone(),
            version: keg.version.clone(),
        });
    }
    // Moved first: what is left of an interruption is not a package.
    in_a_journal(prefix, &keg.name, |journal| {
        journal
            .remove(&keg.path)
            .map_err(failed("remove", &keg.path))
    })
}

/// `value`, once it is on the disk that the work is done.
pub(crate) fn finished<T>(journal: &mut Journal, value: T) -> Result<T, BrewError> {
    journal
        .finish()
        .map_err(failed("write to the disk", journal.directory()))?;
    Ok(value)
}

pub(crate) fn in_a_journal<T>(
    prefix: &Prefix,
    name: &str,
    work: impl FnOnce(&mut Journal) -> Result<T, BrewError>,
) -> Result<T, BrewError> {
    let directory = operation(prefix, name);
    let mut journal = Journal::open(&directory, name)?;
    match work(&mut journal).and_then(|value| finished(&mut journal, value)) {
        Ok(value) => {
            journal.commit();
            let _ = remove_any(&directory);
            Ok(value)
        }
        Err(error) => {
            let problems = journal.undo();
            if problems.is_empty() {
                let _ = remove_any(&directory);
                return Err(error);
            }
            Err(BrewError::NotUndone {
                error: error.to_string(),
                problems,
            })
        }
    }
}

/// An operation that had been interrupted.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Recovered {
    pub name: String,
    /// The version in use now, if any is left.
    pub version: Option<String>,
    /// What could not be undone yet: it stays, and the next FERRO tries again.
    pub problems: Vec<String>,
    /// What the user should know, where things are kept among others.
    pub notes: Vec<String>,
}

/// Held while a FERRO is the only one changing a prefix.
#[derive(Debug)]
pub struct Alone(fs::File);

impl Drop for Alone {
    fn drop(&mut self) {
        // Closing the file is not enough while a program just started still has it.
        let _ = self.0.unlock();
    }
}

/// Only one FERRO changes a prefix at a time, whatever its own directory. Until the
/// result is dropped.
pub fn lock(prefix: &Prefix) -> Result<Alone, BrewError> {
    let staging = prefix.staging();
    fs::create_dir_all(&staging).map_err(failed("create", &staging))?;
    let path = staging.join("lock");
    let file = ferro_platform::open_lock(&path).map_err(failed("lock", &path))?;
    match file.try_lock() {
        Ok(()) => Ok(Alone(file)),
        Err(fs::TryLockError::WouldBlock) => Err(BrewError::Working),
        Err(fs::TryLockError::Error(error)) => Err(failed("lock", &path)(error)),
    }
}

/// The directories of the operations that were interrupted, the last one first: it may
/// have come after one that could not be undone.
fn interrupted_ones(prefix: &Prefix) -> Vec<PathBuf> {
    let entries = fs::read_dir(prefix.staging())
        .into_iter()
        .flatten()
        .flatten();
    let mut all: Vec<_> = entries
        .map(|entry| entry.path())
        .filter(|path| is_real_dir(path))
        .map(|path| {
            let meta = path.symlink_metadata();
            let made = meta.and_then(|meta| meta.created().or_else(|_| meta.modified()));
            (made.ok(), path)
        })
        .collect();
    all.sort();
    all.into_iter().rev().map(|(_, path)| path).collect()
}

/// Whether [`recover`] has something to do. Changes nothing.
pub fn is_interrupted(prefix: &Prefix) -> bool {
    !interrupted_ones(prefix).is_empty() || crate::unfinished::left(prefix).is_some()
}

/// Puts back in order what an interruption (a power cut, a killed process) left half
/// done: undone, or finished when there is nothing left to go back to. To call with
/// [`lock`] held. One that cannot be put right stays, and keeps none of the others from
/// it.
pub fn recover(prefix: &Prefix) -> Result<Vec<Recovered>, BrewError> {
    let all = interrupted_ones(prefix).into_iter();
    Ok(all
        .filter_map(|directory| recover_one(prefix, &directory))
        .collect())
}

fn recover_one(prefix: &Prefix, directory: &Path) -> Option<Recovered> {
    let mut found = None;
    let mut done = || -> Result<(), BrewError> {
        let resumed = Journal::resume(directory).inspect_err(|_| {
            let name = directory.file_name().unwrap_or_default();
            found = Some(Recovered {
                name: name.to_string_lossy().into_owned(),
                version: None,
                problems: Vec::new(),
                notes: Vec::new(),
            });
        })?;
        // Done, but for what comes after it, which nothing repeats.
        if let Some((name, None)) = &resumed {
            let notes = crate::caskroom::left(directory);
            found = (!notes.is_empty()).then(|| Recovered {
                name: name.clone(),
                version: crate::caskroom::installed(prefix, name).and_then(|cask| cask.version),
                problems: Vec::new(),
                notes,
            });
        }
        if let Some((name, Some(journal))) = resumed {
            let found = found.insert(Recovered {
                version: None,
                problems: Vec::new(),
                notes: Vec::new(),
                name,
            });
            // Homebrew may be changing it, or relying on it, at this moment.
            let names = std::slice::from_ref(&found.name);
            let locks = [
                crate::survey::locked(prefix, names),
                crate::survey::casks_locked(prefix, names),
            ];
            if locks
                .iter()
                .any(|lock| matches!(lock, Err(BrewError::Busy(_))))
            {
                found.problems.push("Homebrew is working on it".to_owned());
            } else {
                put_right(prefix, directory, journal, found)?;
            }
            found.version = prefix.active(&found.name).map(|k| k.version).or_else(|| {
                // The casks are prepared in the same place.
                crate::caskroom::installed(prefix, &found.name)?.version
            });
            if !found.problems.is_empty() {
                return Ok(());
            }
        }
        remove_any(directory).map_err(failed("remove", directory))
    };
    let result = done();
    match (result, &mut found) {
        (Err(error), Some(found)) => found.problems.push(error.to_string()),
        // Nothing depends on what could not be removed.
        (Err(error), None) => tracing::warn!("{error}"),
        (Ok(()), _) => {}
    }
    found
}

/// Undoes an operation, or finishes it if what it takes the place of is gone.
fn put_right(
    prefix: &Prefix,
    directory: &Path,
    journal: Journal,
    found: &mut Recovered,
) -> Result<(), BrewError> {
    let kept = if let Some(new) = journal.only_one_left(&prefix.rack(&found.name)) {
        let version = new.file_name().unwrap_or_default().to_string_lossy();
        let keg = prefix.keg(&found.name, &version);
        let record = prefix.linked_record(&keg.name);
        let linked = journal.had_link(&record) || present(&record);
        finish(prefix, &keg, linked, directory, found)?;
        found.notes.push(format!(
            "the version before is not there any more: {version} stays, and its installation \
             was finished"
        ));
        journal.keep().map_err(failed("move", directory))?
    } else {
        let undone = journal.undo_left();
        found.problems = undone.problems;
        found.notes = undone.notes;
        if !found.problems.is_empty() {
            return Ok(());
        }
        let changed = link::sweep_lost(prefix, &undone.placed);
        ferro_platform::flush_alone(changed.iter().map(PathBuf::as_path))
            .map_err(failed("write to the disk", prefix.root()))?;
        undone.kept
    };
    // Before the journal goes away.
    let Some(kept) = kept else { return Ok(()) };
    let place = replaced(prefix);
    let above = place.parent().unwrap_or(prefix.root());
    fs::create_dir_all(above).map_err(failed("create", above))?;
    fs::rename(&kept, &place).map_err(failed("move", &kept))?;
    ferro_platform::flush_alone([&*place, above, above.parent().unwrap_or(above)])
        .map_err(failed("write to the disk", &place))?;
    let note = format!("what was there before is kept in {}", place.display());
    found.notes.push(note);
    Ok(())
}

/// Does what an interrupted operation had left to do for a package that is in its place.
/// Any of it may be done already, or interrupted again.
fn finish(
    prefix: &Prefix,
    keg: &Keg,
    linked: bool,
    directory: &Path,
    found: &mut Recovered,
) -> Result<(), BrewError> {
    // Not in a file: the one of the operation says that it is to be finished.
    let mut journal = Journal::new(directory.join("finish"));
    let mut work = || -> Result<(), BrewError> {
        link::unlink(prefix, keg, &mut journal)?;
        if !linked {
            link::optlink(prefix, keg, &mut journal)?;
        } else if let Err(error) = link_or_fail(prefix, keg, false, &mut journal) {
            let BrewError::Occupied { .. } = error else {
                return Err(error);
            };
            found.notes.push(error.to_string());
        }
        for path in defaults::install(prefix, keg, &mut journal)? {
            let note = format!("the new configuration is in {}", path.display());
            found.notes.push(note);
        }
        journal
            .flush()
            .map_err(failed("write to the disk", &keg.path))
    };
    match work() {
        Ok(()) => {
            journal.commit();
            Ok(())
        }
        Err(error) => {
            found.problems.extend(journal.undo());
            Err(error)
        }
    }
}

/// Links a package in the prefix, or leaves only `opt/<name>`.
/// `unlink`: the other versions that give it their place. Returns the files that were in the
/// way, and where they are kept.
pub fn relink(
    prefix: &Prefix,
    keg: &Keg,
    linked: bool,
    unlink: &[String],
    overwrite: bool,
) -> Result<Vec<(PathBuf, PathBuf)>, BrewError> {
    in_a_journal(prefix, &keg.name, |journal| {
        journal
            .linking(&keg.path)
            .map_err(failed("write to", journal.directory()))?;
        link::unlink(prefix, keg, journal)?;
        give_way(prefix, unlink, journal)?;
        if linked {
            link_or_fail(prefix, keg, overwrite, journal)
        } else {
            link::optlink(prefix, keg, journal).map(|()| Vec::new())
        }
    })
}

/// Takes the links of other versions away.
fn give_way(prefix: &Prefix, unlink: &[String], journal: &mut Journal) -> Result<(), BrewError> {
    for other in unlink {
        if let Some(other) = prefix.active(other) {
            link::unlink(prefix, &other, journal)?;
            // Still there for the packages that need it.
            link::optlink(prefix, &other, journal)?;
        }
    }
    Ok(())
}

/// Holds a package at its version (as `brew pin`), or releases it.
pub fn pin(prefix: &Prefix, keg: &Keg, pinned: bool) -> Result<(), BrewError> {
    let record = prefix.pin_record(&keg.name);
    hold(prefix, &keg.name, &record, &keg.path, pinned)
}

/// The same for a cask, at the version that is installed.
pub fn pin_cask(
    prefix: &Prefix,
    token: &str,
    version: &str,
    pinned: bool,
) -> Result<(), BrewError> {
    let record = prefix.root().join("var/homebrew/pinned_casks").join(token);
    let room = prefix.root().join("Caskroom").join(token);
    hold(prefix, token, &record, &room.join(version), pinned)
}

/// Makes `record` say, or no longer, that `held` stays.
fn hold(
    prefix: &Prefix,
    name: &str,
    record: &Path,
    held: &Path,
    pinned: bool,
) -> Result<(), BrewError> {
    in_a_journal(prefix, name, |journal| {
        journal.remove(record).map_err(failed("remove", record))?;
        if !pinned {
            return Ok(());
        }
        let directory = record.parent().unwrap_or(prefix.root());
        journal
            .create_dir_all(directory)
            .map_err(failed("create", directory))?;
        journal
            .symlink(&relative(directory, held), record)
            .map_err(failed("write", record))
    })
}

fn link_or_fail(
    prefix: &Prefix,
    keg: &Keg,
    overwrite: bool,
    journal: &mut Journal,
) -> Result<Vec<(PathBuf, PathBuf)>, BrewError> {
    let options = link::Options { overwrite };
    match link::link(prefix, keg, None, &options, &replaced(prefix), journal)? {
        Ok(links) => Ok(links.replaced),
        Err(conflict) => Err(BrewError::Occupied {
            name: keg.name.clone(),
            path: conflict.path.display().to_string(),
            owner: conflict.owner.map(|k| k.name),
        }),
    }
}

/// Where the files that packages may replace are kept: elsewhere each time, the first
/// ones are not lost.
pub(crate) fn replaced(prefix: &Prefix) -> PathBuf {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = now.map_or(0, |now| now.as_millis());
    let directory = prefix.root().join("var/homebrew/ferro-replaced");
    let mut place = directory.join(now.to_string());
    while present(&place) {
        place.as_mut_os_string().push("-");
    }
    place
}

#[cfg(test)]
mod tests {
    use ferro_model::{Arch, Os, Platform};
    use ferro_testkit::TempDir;
    use ferro_testkit::{Entry, tar_gz};

    use super::*;
    use crate::fs::interruption;

    fn tag() -> Tag {
        Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap()
    }

    fn formula(name: &str, version: &str) -> BrewFormula {
        BrewFormula {
            name: name.into(),
            version: version.into(),
            bottle: Some(crate::Bottle {
                sha256: "0".repeat(64),
                cellar: ":any".into(),
                tag: None,
            }),
            service: Some(serde_json::json!({
                "service_run_args": [["$HOMEBREW_PREFIX/opt/tool/bin/tool"]],
            })),
            ..BrewFormula::default()
        }
    }

    /// A bottle of `tool`, with a command, a page of manual and a configuration.
    fn staged(dir: &Path, prefix: &Prefix, formula: &BrewFormula) -> Result<Staged, BrewError> {
        staged_beside(dir, prefix, formula, Twins::none())
    }

    fn staged_beside(
        dir: &Path,
        prefix: &Prefix,
        formula: &BrewFormula,
        twins: Twins,
    ) -> Result<Staged, BrewError> {
        let (name, version) = (&formula.name, &formula.version);
        let at = |path: &str| format!("{name}/{version}/{path}");
        let run = format!("#!/bin/sh\necho {version} @@HOMEBREW_PREFIX@@\n");
        let archive = tar_gz(&[
            Entry::bin(&at("bin/tool"), &run),
            Entry::file(&at("share/man/man1/tool.1"), version),
            Entry::file(&at(".bottle/etc/tool.conf"), version),
        ]);
        let path = dir.join(format!("{name}-{version}.tar.gz"));
        fs::write(&path, archive).unwrap();
        let origin = Origin {
            homebrew_version: "7.0.0",
            arch: "x86_64",
            on_request: true,
            ..Origin::default()
        };
        stage(prefix, &tag(), formula, &path, &origin, twins)
    }

    fn put_in(dir: &Path, prefix: &Prefix, name: &str, version: &str, overwrite: bool) -> Poured {
        let formula = formula(name, version);
        let staged = staged(dir, prefix, &formula).unwrap();
        let placement = Placement {
            formula: &formula,
            linking: Linking::Full,
            unlink: &[],
            overwrite,
            linux: false,
            home: dir,
        };
        place(prefix, staged, &placement).unwrap()
    }

    fn run(prefix: &Prefix) -> Option<String> {
        let command = prefix.root().join("bin/tool");
        let output = std::process::Command::new("/bin/sh").arg(command).output();
        let output = String::from_utf8(output.unwrap().stdout).unwrap();
        output
            .split(' ')
            .next()
            .map(str::to_owned)
            .filter(|s| !s.is_empty())
    }

    #[test]
    fn a_package_comes_is_replaced_goes_back_and_goes() {
        let dir = TempDir::new("brew-pour");
        let prefix = Prefix::new(&dir.path().join("prefix"));
        let first = put_in(dir.path(), &prefix, "tool", "1.0", false);
        assert_eq!((first.previous, first.conflict.is_none()), (None, true));
        assert_eq!(first.links.unwrap().made, 2);
        assert_eq!(run(&prefix).as_deref(), Some("1.0"));
        let text = fs::read_to_string(prefix.root().join("bin/tool")).unwrap();
        assert!(text.contains(&prefix.root().display().to_string()));
        let conf = prefix.root().join("etc/tool.conf");
        fs::write(&conf, "mine").unwrap();

        // The new version, beside the previous one; the configuration of the user stays.
        let second = put_in(dir.path(), &prefix, "tool", "1.1_1", false);
        assert_eq!(second.previous.as_deref(), Some("1.0"));
        assert_eq!(second.configuration.len(), 1);
        assert_eq!(fs::read_to_string(&conf).unwrap(), "mine");
        assert_eq!(run(&prefix).as_deref(), Some("1.1_1"));
        assert_eq!(prefix.kegs("tool").len(), 2);

        let old = switch(&prefix, "tool", "1.0").unwrap();
        assert_eq!(run(&prefix).as_deref(), Some("1.0"));
        assert!(matches!(
            remove_version(&prefix, &old),
            Err(BrewError::InUse { .. })
        ));
        remove_version(&prefix, &prefix.keg("tool", "1.1_1")).unwrap();
        assert_eq!(prefix.kegs("tool").len(), 1);

        pin(&prefix, &old, true).unwrap();
        assert_eq!(prefix.pinned("tool").as_deref(), Some("1.0"));
        relink(&prefix, &old, false, &[], false).unwrap();
        assert!(run(&prefix).is_none() && prefix.opt("tool").exists());
        relink(&prefix, &old, true, &[], false).unwrap();

        // A link its installation made goes with it; the configuration does not.
        std::os::unix::fs::symlink("../opt/tool/bin/tool", prefix.root().join("bin/tool-1"))
            .unwrap();
        std::os::unix::fs::symlink("nowhere", prefix.root().join("bin/other")).unwrap();
        assert_eq!(remove(&prefix, "tool").unwrap().len(), 1);
        let left: Vec<_> = fs::read_dir(prefix.root().join("bin"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(!present(&prefix.rack("tool")) && !present(&prefix.opt("tool")));
        assert!(!present(&prefix.pin_record("tool")));
        assert_eq!(fs::read_to_string(&conf).unwrap(), "mine");
        assert!(remove(&prefix, "tool").is_err());
        assert_eq!(fs::read_dir(prefix.staging()).unwrap().count(), 0);
    }

    /// From the version before, in the same prefix, or from another prefix: a file whose
    /// paths were changed is the same only in the first case.
    #[test]
    fn files_of_another_copy_are_cloned_when_they_are_the_same() {
        use std::os::unix::fs::MetadataExt;
        use std::sync::atomic::{AtomicU64, Ordering};
        static CLONED: AtomicU64 = AtomicU64::new(0);
        /// What a disk that clones would do, on any disk.
        fn copy(mut twin: &fs::File, path: &Path) -> std::io::Result<Option<fs::File>> {
            CLONED.fetch_add(1, Ordering::Relaxed);
            fs::write(path, "")?;
            let mut file = fs::File::options().read(true).write(true).open(path)?;
            std::io::copy(&mut twin, &mut file)?;
            std::io::Seek::rewind(&mut file)?;
            Ok(Some(file))
        }
        let dir = TempDir::new("brew-pour-twins");
        let [one, other] = ["one", "another"].map(|name| Prefix::new(&dir.path().join(name)));
        let tool = formula("tool", "1.0");
        put_in(dir.path(), &one, "tool", "1.0", false);
        // Changed since, its size the same.
        fs::write(
            one.keg("tool", "1.0").path.join("share/man/man1/tool.1"),
            "1.9",
        )
        .unwrap();
        let picture = |keg: &Path, name: &str| {
            let meta = fs::metadata(keg.join(name)).unwrap();
            let content = fs::read_to_string(keg.join(name)).unwrap();
            (content, meta.mode(), meta.mtime())
        };
        let files = ["bin/tool", "share/man/man1/tool.1", ".bottle/etc/tool.conf"];
        // In the archive, the command is not what it was made in the prefix: only there.
        for (prefix, cloned) in [(&one, 3), (&other, 2)] {
            CLONED.store(0, Ordering::Relaxed);
            let written = staged(dir.path(), prefix, &tool).unwrap();
            let twins = Twins::among([one.rack("tool")], "1.0").cloning(copy);
            let made = staged_beside(dir.path(), prefix, &tool, twins).unwrap();
            for name in files {
                let (made, written) = (made.path(), written.path());
                assert_eq!(picture(made, name), picture(written, name), "{name}");
            }
            assert_eq!(CLONED.load(Ordering::Relaxed), cloned);
            let root = prefix.root().display().to_string();
            assert!(picture(made.path(), "bin/tool").0.contains(&root));
        }
    }

    #[test]
    fn a_package_takes_the_name_homebrew_has_for_it_now() {
        let dir = TempDir::new("brew-pour-rename");
        let prefix = Prefix::new(&dir.path().join("prefix"));
        put_in(dir.path(), &prefix, "tool", "1.0", false);
        let keg = put_in(dir.path(), &prefix, "tool", "1.1", false).keg;
        pin(&prefix, &keg, true).unwrap();
        // One more former name.
        std::os::unix::fs::symlink("tool", prefix.cellar().join("first")).unwrap();

        rename(&prefix, "tool", "utensil").unwrap();
        assert_eq!(prefix.names(), ["utensil"]);
        let now = prefix.installed("utensil").unwrap();
        assert_eq!((now.keg.version.as_str(), now.linked), ("1.1", true));
        assert_eq!(now.pinned.as_deref(), Some("1.1"));
        assert_eq!(now.others, ["1.0"]);
        assert_eq!(run(&prefix).as_deref(), Some("1.1"));
        // What was made with the former names still finds it.
        assert_eq!(prefix.owner(&prefix.opt("tool")).unwrap(), now.keg);
        for former in ["tool", "first"] {
            assert_eq!(prefix.current_name(former.to_owned()), "utensil");
            assert!(prefix.rack(former).join("1.1/bin/tool").is_file());
        }

        put_in(dir.path(), &prefix, "other", "1", true);
        assert!(rename(&prefix, "other", "utensil").is_err());
        assert_eq!(prefix.names(), ["other", "utensil"]);

        // Its former names go with it, and can be used again.
        remove(&prefix, "utensil").unwrap();
        for name in ["tool", "first"] {
            assert!(!present(&prefix.rack(name)) && !present(&prefix.opt(name)));
        }
        put_in(dir.path(), &prefix, "tool", "3.0", true);
        assert_eq!(prefix.names(), ["other", "tool"]);
    }

    #[test]
    fn the_version_other_packages_use_is_not_removed() {
        let dir = TempDir::new("brew-pour-opt");
        let prefix = Prefix::new(&dir.path().join("prefix"));
        put_in(dir.path(), &prefix, "tool", "1.0", false);
        let new = put_in(dir.path(), &prefix, "tool", "1.1", false).keg;
        let record = prefix.linked_record("tool");
        fs::remove_file(&record).unwrap();
        std::os::unix::fs::symlink(prefix.keg("tool", "1.0").path, &record).unwrap();
        assert_eq!(prefix.active("tool").unwrap().version, "1.0");
        assert!(matches!(
            remove_version(&prefix, &new),
            Err(BrewError::InUse { .. })
        ));
    }

    #[test]
    fn what_is_not_the_package_said_is_refused() {
        let dir = TempDir::new("brew-pour-other");
        let prefix = Prefix::new(&dir.path().join("prefix"));
        let other = formula("tool", "2.0");
        drop(staged(dir.path(), &prefix, &other).unwrap());
        // The archive of 2.0, said to be 3.0.
        let error = stage(
            &prefix,
            &tag(),
            &formula("tool", "3.0"),
            &dir.path().join("tool-2.0.tar.gz"),
            &Origin::default(),
            Twins::none(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("it holds tool 2.0"), "{error}");
        assert_eq!(fs::read_dir(prefix.staging()).unwrap().count(), 0);
        assert!(prefix.names().is_empty());
    }

    #[test]
    fn a_file_of_someone_else_is_not_replaced_unless_asked() {
        let dir = TempDir::new("brew-pour-conflict");
        let prefix = Prefix::new(&dir.path().join("prefix"));
        fs::create_dir_all(prefix.root().join("bin")).unwrap();
        let mine = prefix.root().join("bin/tool");
        fs::write(&mine, "echo mine\n").unwrap();
        let poured = put_in(dir.path(), &prefix, "tool", "1.0", false);
        assert_eq!(poured.conflict.unwrap().path, mine);
        assert_eq!(run(&prefix).as_deref(), Some("mine\n"));
        assert!(prefix.opt("tool").exists());
        put_in(dir.path(), &prefix, "tool", "1.0", true);
        assert_eq!(run(&prefix).as_deref(), Some("1.0"));
    }

    /// The other half of the next test: it does `what`, and is killed on the way.
    #[test]
    #[ignore = "run by an_interruption_is_undone_or_finished"]
    fn interrupted() {
        let (Some(root), Ok(what), Ok(changes)) = (
            std::env::var_os("FERRO_TEST_ROOT"),
            std::env::var("FERRO_TEST_WHAT"),
            std::env::var("FERRO_TEST_CHANGES"),
        ) else {
            return;
        };
        let dir = PathBuf::from(root);
        let prefix = Prefix::new(&dir.join("prefix"));
        interruption::after(changes.parse().unwrap());
        match what.as_str() {
            "upgrade" => drop(put_in(&dir, &prefix, "tool", "2.0", true)),
            "recover" => drop(recover(&prefix).unwrap()),
            "again" => drop(put_in(&dir, &prefix, "tool", "1.0", true)),
            "rename" => drop(rename(&prefix, "tool", "utensil").unwrap()),
            _ => drop(remove(&prefix, "tool").unwrap()),
        }
    }

    /// Everything but the staging directory, in text.
    fn picture(root: &Path) -> Vec<String> {
        let mut found = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(directory) = stack.pop() {
            for entry in fs::read_dir(&directory).unwrap().flatten() {
                let path = entry.path();
                let kind = entry.file_type().unwrap();
                if path.starts_with(Prefix::new(root).staging())
                    || path.starts_with(root.join("var/homebrew/locks"))
                {
                    continue;
                }
                let what = if kind.is_symlink() {
                    format!("-> {}", fs::read_link(&path).unwrap().display())
                } else if kind.is_dir() {
                    stack.push(path);
                    // Empty directories are not worth a difference.
                    continue;
                } else {
                    fs::read_to_string(&path).unwrap()
                };
                found.push(format!("{} {what}", path.display()));
            }
        }
        found.sort();
        found
    }

    #[test]
    fn an_interruption_is_undone_or_finished() {
        for what in ["upgrade", "again", "rename", "remove"] {
            let mut after = 0;
            loop {
                let dir = TempDir::new("brew-pour-cut");
                let prefix = Prefix::new(&dir.path().join("prefix"));
                put_in(dir.path(), &prefix, "tool", "1.0", false);
                fs::write(prefix.root().join("etc/tool.conf"), "mine").unwrap();
                // A file in the way of the new version, which is asked to replace it.
                let man = prefix.root().join("share/man/man1/tool.1");
                if what != "rename" {
                    fs::remove_file(&man).unwrap();
                    fs::write(&man, "a page of mine").unwrap();
                }
                let before = picture(prefix.root());
                let run = |what: &str, changes: usize| {
                    std::process::Command::new(std::env::current_exe().unwrap())
                        .args(["--exact", "--ignored", "pour::tests::interrupted"])
                        .env("FERRO_TEST_ROOT", dir.path())
                        .env("FERRO_TEST_WHAT", what)
                        .env("FERRO_TEST_CHANGES", changes.to_string())
                        .output()
                        .unwrap()
                };
                let child = run(what, after);
                let whole = child.status.success();
                assert!(whole || child.status.code() == Some(interruption::CODE));
                let done = picture(prefix.root());
                // The one that undoes it is interrupted too.
                run("recover", after / 2);
                let _alone = lock(&prefix).unwrap();
                recover(&prefix).unwrap();
                let now = picture(prefix.root());
                assert_eq!(fs::read_dir(prefix.staging()).unwrap().count(), 1);
                if whole {
                    assert_eq!(now, done, "{what}: finished");
                    break;
                }
                assert_eq!(now, before, "{what}: stopped after {after} changes");
                after += 1;
            }
            assert!(after > 3, "{what}: {after}");
        }
    }

    /// A power cut may keep a link and not the journal that said it was coming.
    #[test]
    fn links_to_what_never_came_go_away() {
        let dir = TempDir::new("brew-pour-lost");
        let prefix = Prefix::new(&dir.path().join("prefix"));
        put_in(dir.path(), &prefix, "tool", "1.0", false);
        let link = |target: &str, path: &str| {
            std::os::unix::fs::symlink(target, prefix.root().join(path)).unwrap();
        };
        // The user's own, which leads nowhere either.
        link("../gone", "bin/mine");
        let before = picture(prefix.root());
        let directory = operation(&prefix, "tool");
        let mut journal = Journal::open(&directory, "tool").unwrap();
        fs::create_dir(directory.join("new")).unwrap();
        let keg = prefix.keg("tool", "2.0").path;
        journal.rename(&directory.join("new"), &keg).unwrap();
        // The keg came, or not, or went already when the undoing was interrupted.
        assert!(journal.undo().is_empty());
        link("../Cellar/tool/2.0/bin/tool", "bin/tool2");
        link("../Cellar/tool/2.0", "opt/tool@2");
        let recovered = recover(&prefix).unwrap();
        assert_eq!(recovered[0].version.as_deref(), Some("1.0"));
        assert_eq!(picture(prefix.root()), before);
    }

    /// `tool` 1.0 in use, and its upgrade to 2.0 interrupted before the last word, or after
    /// so many changes.
    fn cut_upgrade(dir: &TempDir, changes: Option<usize>) -> (Prefix, PathBuf) {
        let prefix = Prefix::new(&dir.path().join("prefix"));
        put_in(dir.path(), &prefix, "tool", "1.0", false);
        if let Some(changes) = changes {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "--ignored", "pour::tests::interrupted"])
                .env("FERRO_TEST_ROOT", dir.path())
                .env("FERRO_TEST_WHAT", "upgrade")
                .env("FERRO_TEST_CHANGES", changes.to_string())
                .output()
                .unwrap();
            assert_eq!(child.status.code(), Some(interruption::CODE));
        } else {
            unfinished(dir.path(), &prefix, "2.0");
        }
        let mut left = interrupted_ones(&prefix);
        assert_eq!(left.len(), 1);
        (prefix, left.remove(0))
    }

    /// Puts `tool` in place, all but the last word.
    fn unfinished(dir: &Path, prefix: &Prefix, version: &str) {
        let formula = formula("tool", version);
        let mut staged = staged(dir, prefix, &formula).unwrap();
        let placement = Placement {
            formula: &formula,
            linking: Linking::Full,
            unlink: &[],
            overwrite: false,
            linux: false,
            home: dir,
        };
        let keg = prefix.keg("tool", version);
        let previous = prefix.active("tool");
        let mut journal = Journal::open(&staged.directory, "tool").unwrap();
        let previous = previous.as_ref();
        put(prefix, &staged, &placement, &keg, previous, &mut journal).unwrap();
        staged.keep = true;
    }

    /// What Homebrew does, without a journal.
    fn by_homebrew(dir: &Path, prefix: &Prefix, version: &str) {
        let elsewhere = TempDir::new("brew-pour-homebrew");
        let other = Prefix::new(&elsewhere.path().join("prefix"));
        put_in(dir, &other, "tool", version, false);
        fs::create_dir_all(prefix.rack("tool")).unwrap();
        let (from, to) = (other.keg("tool", version), prefix.keg("tool", version));
        let copied = std::process::Command::new("cp")
            .args([Path::new("-R"), &from.path, &to.path])
            .status();
        assert!(copied.unwrap().success());
        let mut journal = Journal::new(elsewhere.path().join("aside"));
        link::unlink(prefix, &to, &mut journal).unwrap();
        link_or_fail(prefix, &to, true, &mut journal).unwrap();
        journal.commit();
    }

    fn recovered(prefix: &Prefix) -> Recovered {
        let _alone = lock(prefix).unwrap();
        let mut all = recover(prefix).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(recover(prefix).unwrap(), []);
        all.remove(0)
    }

    /// The only thing that was kept for the user.
    fn kept(recovered: &Recovered) -> PathBuf {
        let place = recovered.notes.last().unwrap().rsplit(' ').next().unwrap();
        let mut found = fs::read_dir(place).unwrap().flatten();
        let first = found.next().unwrap().path();
        assert!(found.next().is_none(), "{recovered:?}");
        first
    }

    fn copy_the_disk(prefix: &Prefix) {
        let copy = prefix.root().with_extension("copy");
        let copied = std::process::Command::new("cp")
            .args([Path::new("-a"), prefix.root(), &copy])
            .status();
        assert!(copied.unwrap().success());
        fs::remove_dir_all(prefix.root()).unwrap();
        fs::rename(&copy, prefix.root()).unwrap();
    }

    /// `brew upgrade` right after the interruption, before FERRO had put its version there:
    /// what Homebrew did is in use, whether it removed the version before or not.
    #[test]
    fn what_homebrew_did_at_once_stays() {
        for cleaned in [true, false] {
            for changes in 0..6 {
                let dir = TempDir::new("brew-pour-at-once");
                let (prefix, _) = cut_upgrade(&dir, Some(changes));
                assert!(!prefix.keg("tool", "2.0").path.exists(), "{changes}");
                by_homebrew(dir.path(), &prefix, "2.0");
                if cleaned {
                    fs::remove_dir_all(prefix.keg("tool", "1.0").path).unwrap();
                }
                let before = picture(prefix.root());
                let recovered = recovered(&prefix);
                assert_eq!(recovered.version.as_deref(), Some("2.0"));
                assert_eq!(picture(prefix.root()), before, "{cleaned} {changes}");
                assert_eq!(run(&prefix).as_deref(), Some("2.0"));
            }
        }
    }

    /// From the moment it is in its place, a package has all its files, those of its
    /// service included, which FERRO writes itself.
    #[test]
    fn a_package_is_never_in_its_place_without_all_its_files() {
        let files = |prefix: &Prefix| {
            let keg = prefix.keg("tool", "2.0").path;
            let found = picture(prefix.root()).into_iter();
            let of_it = |line: &String| line.starts_with(&*keg.to_string_lossy());
            let relative = |line: String| line.replace(&*prefix.root().to_string_lossy(), "");
            found.filter(of_it).map(relative).collect::<Vec<_>>()
        };
        let whole = {
            let dir = TempDir::new("brew-pour-whole");
            files(&cut_upgrade(&dir, None).0)
        };
        assert!(whole.iter().any(|line| line.contains(".service ")));
        let mut seen = 0;
        for changes in 0..12 {
            let dir = TempDir::new("brew-pour-whole");
            let (prefix, _) = cut_upgrade(&dir, Some(changes));
            let found = files(&prefix);
            seen += usize::from(!found.is_empty());
            assert!(found.is_empty() || found == whole, "{changes}: {found:?}");
        }
        assert!(seen > 2, "{seen}");
    }

    /// `brew cleanup` removed the version before: the new one is the only one, and stays,
    /// with what its installation had left to do. Stopped anywhere from there on.
    #[test]
    fn the_only_version_left_is_not_undone() {
        let mut tried = 0;
        for changes in 0.. {
            let dir = TempDir::new("brew-pour-only");
            let prefix = Prefix::new(&dir.path().join("prefix"));
            put_in(dir.path(), &prefix, "tool", "1.0", false);
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "--ignored", "pour::tests::interrupted"])
                .env("FERRO_TEST_ROOT", dir.path())
                .env("FERRO_TEST_WHAT", "upgrade")
                .env("FERRO_TEST_CHANGES", changes.to_string())
                .output()
                .unwrap();
            if child.status.success() {
                break;
            }
            if !prefix.keg("tool", "2.0").path.exists() {
                continue;
            }
            tried += 1;
            fs::remove_dir_all(prefix.keg("tool", "1.0").path).unwrap();
            let recovered = recovered(&prefix);
            assert_eq!(recovered.version.as_deref(), Some("2.0"), "{changes}");
            assert!(recovered.problems.is_empty(), "{recovered:?}");
            let said = recovered.notes.iter().any(|n| n.contains("2.0 stays"));
            assert!(said, "{recovered:?}");
            assert_eq!(run(&prefix).as_deref(), Some("2.0"));
            for link in [
                "opt/tool",
                "var/homebrew/linked/tool",
                "share/man/man1/tool.1",
            ] {
                let link = prefix.root().join(link);
                assert!(link.exists(), "{changes}: {}", link.display());
            }
            let conf = prefix.root().join("etc/tool.conf");
            assert!(conf.exists());
            assert_eq!(interrupted_ones(&prefix), Vec::<PathBuf>::new());
        }
        assert!(tried > 3, "{tried}");
    }

    /// A copy of the disk gives every file another number and another time.
    #[test]
    fn a_disk_that_was_copied_is_put_back_in_order_too() {
        for changes in (0..).step_by(2) {
            let dir = TempDir::new("brew-pour-copy");
            let prefix = Prefix::new(&dir.path().join("prefix"));
            put_in(dir.path(), &prefix, "tool", "1.0", false);
            let before = picture(prefix.root());
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "--ignored", "pour::tests::interrupted"])
                .env("FERRO_TEST_ROOT", dir.path())
                .env(
                    "FERRO_TEST_WHAT",
                    if changes % 4 == 0 {
                        "upgrade"
                    } else {
                        "remove"
                    },
                )
                .env("FERRO_TEST_CHANGES", changes.to_string())
                .output()
                .unwrap();
            if child.status.success() {
                assert!(changes > 6);
                break;
            }
            copy_the_disk(&prefix);
            let recovered = recovered(&prefix);
            assert_eq!(recovered.version.as_deref(), Some("1.0"), "{changes}");
            assert_eq!(picture(prefix.root()), before, "{changes}: {recovered:?}");
        }
    }

    /// What was moved into the directory of the operation comes back after a copy, whatever
    /// its name there; if its place is taken, it is kept.
    #[test]
    fn what_an_operation_had_put_aside_is_never_lost() {
        for taken in [false, true] {
            let dir = TempDir::new("brew-pour-bundle");
            let prefix = Prefix::new(&dir.path().join("prefix"));
            put_in(dir.path(), &prefix, "tool", "1.0", false);
            let application = prefix.root().join("Tool.app");
            fs::create_dir_all(application.join("Contents")).unwrap();
            fs::write(application.join("Contents/file"), "of the application").unwrap();
            let directory = operation(&prefix, "tool");
            let mut journal = Journal::open(&directory, "tool").unwrap();
            let aside = directory.join("bundle-0");
            fs::create_dir(&aside).unwrap();
            let contents = application.join("Contents");
            journal.rename(&contents, &aside.join("Contents")).unwrap();
            drop(journal);
            if taken {
                fs::create_dir(&contents).unwrap();
                fs::write(contents.join("file"), "of another").unwrap();
            }
            copy_the_disk(&prefix);
            let recovered = recovered(&prefix);
            let now = fs::read_to_string(contents.join("file")).unwrap();
            if taken {
                assert_eq!(now, "of another");
                let kept = fs::read_to_string(kept(&recovered).join("file"));
                assert_eq!(kept.unwrap(), "of the application");
            } else {
                assert_eq!(now, "of the application");
            }
        }
    }

    /// The user went on with what the interrupted operation had installed, and edited its
    /// configuration, in place or as most editors do.
    #[test]
    fn a_configuration_edited_since_stays_and_is_said() {
        use std::io::Write;
        for (first, in_place, copied) in [
            (true, true, false),
            (false, true, false),
            (false, false, false),
            (false, true, true),
        ] {
            let dir = TempDir::new("brew-pour-edited");
            let prefix = Prefix::new(&dir.path().join("prefix"));
            if !first {
                put_in(dir.path(), &prefix, "tool", "1.0", false);
            }
            unfinished(dir.path(), &prefix, "2.0");
            let conf = prefix.root().join("etc/tool.conf");
            assert_eq!(fs::read_to_string(&conf).unwrap(), "2.0");
            if in_place {
                let file = fs::OpenOptions::new().append(true).open(&conf);
                file.unwrap().write_all(b"mine").unwrap();
            } else {
                let new = conf.with_extension("new");
                fs::write(&new, "2.0mine").unwrap();
                fs::rename(&new, &conf).unwrap();
            }
            if copied {
                copy_the_disk(&prefix);
            }
            let recovered = recovered(&prefix);
            assert_eq!(recovered.version.as_deref(), (!first).then_some("1.0"));
            assert_eq!(fs::read_to_string(&conf).unwrap(), "2.0mine");
            let said = |text: &str| recovered.notes.iter().any(|note| note.contains(text));
            assert!(
                said("etc/tool.conf was ") && said("it stays"),
                "{recovered:?}"
            );
            if !first {
                assert_eq!(fs::read_to_string(kept(&recovered)).unwrap(), "1.0");
            }
        }
    }

    /// Homebrew holds the lock of the package: nothing of it changes, and the next command
    /// puts it back in order.
    #[test]
    fn a_package_homebrew_is_working_on_is_left_alone() {
        let dir = TempDir::new("brew-pour-locked");
        let (prefix, left) = cut_upgrade(&dir, None);
        let before = picture(prefix.root());
        let homebrew = crate::survey::locked(&prefix, &["tool".to_owned()]).unwrap();
        let waiting = recover(&prefix).unwrap().remove(0);
        assert_eq!(waiting.version.as_deref(), Some("2.0"));
        assert_eq!(waiting.problems, ["Homebrew is working on it"]);
        assert_eq!(picture(prefix.root()), before);
        assert!(left.exists());
        drop(homebrew);
        assert_eq!(recovered(&prefix).version.as_deref(), Some("1.0"));
        assert_eq!(run(&prefix).as_deref(), Some("1.0"));
    }

    /// One that cannot be undone stays whole, and the others are undone.
    #[test]
    fn an_operation_that_cannot_be_undone_waits_alone() {
        let dir = TempDir::new("brew-pour-alone");
        let prefix = Prefix::new(&dir.path().join("prefix"));
        put_in(dir.path(), &prefix, "tool", "1.0", false);
        put_in(dir.path(), &prefix, "other", "1.0", false);
        let before = picture(prefix.root());
        let mut left = Vec::new();
        for name in ["tool", "other"] {
            let directory = operation(&prefix, name);
            let mut journal = Journal::open(&directory, name).unwrap();
            journal.remove(&prefix.keg(name, "1.0").path).unwrap();
            left.push(directory);
        }
        let rack = prefix.rack("tool");
        fs::remove_dir(&rack).unwrap();
        fs::write(&rack, "").unwrap();
        let odd = operation(&prefix, "odd");
        fs::create_dir(&odd).unwrap();
        fs::write(odd.join("journal"), "odd\0?").unwrap();
        for _ in 0..2 {
            let recovered = recover(&prefix).unwrap();
            let of = |name: &str| recovered.iter().find(|r| r.name.starts_with(name));
            assert!(!of("tool").unwrap().problems.is_empty());
            assert!(!of("odd").unwrap().problems.is_empty());
            assert!(of("other").is_none_or(|r| r.problems.is_empty()));
        }
        assert!(prefix.keg("other", "1.0").path.exists() && !left[1].exists());
        assert!(left[0].join("aside/0").exists() && odd.exists());
        fs::remove_file(&rack).unwrap();
        fs::remove_dir_all(&odd).unwrap();
        assert!(recover(&prefix).unwrap()[0].problems.is_empty());
        assert_eq!(picture(prefix.root()), before);
    }

    /// Homebrew installed the package again after the interruption: it is its own, and
    /// what was there before is kept for the user.
    #[test]
    fn what_homebrew_did_meanwhile_stays() {
        let dir = TempDir::new("brew-pour-meanwhile");
        let prefix = Prefix::new(&dir.path().join("prefix"));
        put_in(dir.path(), &prefix, "tool", "1.0", false);
        let keg = prefix.keg("tool", "1.0").path;
        let directory = operation(&prefix, "tool");
        let mut journal = Journal::open(&directory, "tool").unwrap();
        journal.remove(&keg).unwrap();
        drop(journal);
        let aside = directory.join("aside/0");
        let copied = std::process::Command::new("cp")
            .args([Path::new("-pR"), &aside, &keg])
            .status();
        assert!(copied.unwrap().success());
        fs::write(keg.join("new"), "of Homebrew").unwrap();
        let after = picture(prefix.root());
        let recovered = recover(&prefix).unwrap().remove(0);
        assert_eq!(recovered.version.as_deref(), Some("1.0"));
        let kept = recovered.notes.last().unwrap().rsplit(' ').next().unwrap();
        assert!(Path::new(kept).join("0/bin/tool").exists(), "{recovered:?}");
        fs::remove_dir_all(prefix.root().join("var/homebrew/ferro-replaced")).unwrap();
        assert_eq!(picture(prefix.root()), after);
    }

    /// Homebrew leaves `opt/first`, which leads there by `Cellar/tool`: programs made when
    /// the package had its first name load its libraries from it.
    #[test]
    fn a_package_renamed_twice_is_found_by_its_first_name() {
        let dir = TempDir::new("brew-pour-twice");
        let prefix = Prefix::new(&dir.path().join("prefix"));
        put_in(dir.path(), &prefix, "tool", "1.0", false);
        rename(&prefix, "tool", "second").unwrap();
        // Control: after one, it is.
        assert!(prefix.opt("tool").join("bin/tool").is_file());
        rename(&prefix, "second", "third").unwrap();
        assert!(prefix.opt("second").join("bin/tool").is_file());
        assert!(prefix.opt("tool").join("bin/tool").is_file());
    }
}
