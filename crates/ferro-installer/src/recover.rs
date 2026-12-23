//! What an interruption leaves (a power cut, a killed process), put back in order.
//!
//! The history opens a line before an operation changes anything, and closes it once all
//! is on the disk: a line still open names what was interrupted. The database says
//! which versions are installed, and changes in one step; the files and the links of
//! the package are made to be what it says, the old state or the new one.

use std::fs;
use std::path::{Path, PathBuf};

use ferro_config::Paths;
use ferro_db::Database;
use ferro_formula::command_name;
use ferro_model::{InstalledPackage, TransactionRecord, TransactionStatus};

use crate::{InstallError, io_error};

/// The directories an operation has in `tmp/`.
#[derive(Debug)]
pub(crate) struct Room {
    /// Where its files are prepared.
    pub staging: PathBuf,
    /// What it replaces.
    pub backup: PathBuf,
    /// What it removes.
    pub removed: PathBuf,
    /// What it builds from.
    pub sources: PathBuf,
    pub build: PathBuf,
}

impl Room {
    pub fn new(paths: &Paths, transaction: i64) -> Room {
        let of = |end: &str| paths.tmp().join(format!("txn-{transaction}{end}"));
        Room {
            staging: of(""),
            backup: of("-previous"),
            removed: of("-removed"),
            sources: of("-sources"),
            build: of("-build-tmp"),
        }
    }

    /// Nothing of it outlives the operation.
    pub fn clear(&self) {
        for directory in [
            &self.staging,
            &self.backup,
            &self.removed,
            &self.sources,
            &self.build,
        ] {
            let _ = fs::remove_dir_all(directory);
        }
    }
}

/// An operation that had been interrupted.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Recovered {
    pub name: String,
    pub action: String,
    /// It had been recorded: only what comes after was missing, and is done.
    pub done: bool,
    /// The version in use now, if any is left.
    pub version: Option<String>,
}

/// The commands of a package, by name, with their path inside it; why not when they
/// are not known.
pub(crate) fn commands_of(package: &InstalledPackage) -> Result<Vec<(String, String)>, String> {
    let text = package.formula.as_deref().ok_or_else(|| {
        format!(
            "{} {} was installed without its formula being kept",
            package.name, package.version
        )
    })?;
    let formula = ferro_formula::parse(text, &package.name).map_err(|e| e.to_string())?;
    let bins = formula.install.bin.iter();
    bins.map(|bin| {
        let command = command_name(bin).ok_or(format!("`{bin}` is not a path inside the package"));
        // A package that was built holds its commands by their name alone.
        command.map(|command| match package.built {
            true => (command.to_owned(), command.to_owned()),
            false => (command.to_owned(), bin.clone()),
        })
    })
    .collect()
}

/// Makes `link` lead to `target`, in one step: what it led to before is never missing.
pub(crate) fn point(link: &Path, target: &Path) -> Result<(), InstallError> {
    let name = link.file_name().unwrap_or_default().to_string_lossy();
    let aside = link.with_file_name(format!(".{name}.ferro-{}", std::process::id()));
    let _ = fs::remove_file(&aside);
    ferro_platform::symlink(target, &aside)
        .and_then(|()| fs::rename(&aside, link))
        .map_err(|e| {
            let _ = fs::remove_file(&aside);
            io_error("link", link, e)
        })
}

/// Puts back in order what was interrupted, and closes it in the history. Only while no
/// other FERRO changes the installation.
pub fn recover(paths: &Paths, db: &mut Database) -> Result<Vec<Recovered>, InstallError> {
    let mut recovered = Vec::new();
    // The oldest first.
    for record in db.interrupted()?.into_iter().rev() {
        let Some(done) = is_recorded(db, &record)? else {
            continue;
        };
        let (name, room) = (&record.package, Room::new(paths, record.id));
        settle(paths, db, name, &[&room.staging, &room.backup])?;
        room.clear();
        let version = db.installed(name)?.map(|package| package.version);
        let (status, detail) = match done {
            true => (TransactionStatus::Committed, None),
            false => (
                TransactionStatus::Failed,
                Some("interrupted: FERRO stopped before the end"),
            ),
        };
        db.finish(record.id, status, detail)?;
        recovered.push(Recovered {
            name: name.clone(),
            action: record.action,
            done,
            version,
        });
    }
    Ok(recovered)
}

/// Whether the database already holds what an operation was to change; `None` for one
/// that is not about the packages here.
fn is_recorded(db: &Database, record: &TransactionRecord) -> Result<Option<bool>, InstallError> {
    let (name, version) = (&record.package, &record.version);
    Ok(Some(match record.action.as_str() {
        // Recorded in the same step as the package.
        "install" | "uninstall" => db.snapshot(record.id)?.is_some(),
        "keep" => db.kept(name, version)?.is_some(),
        "remove-kept" => db.kept(name, version)?.is_none(),
        "switch" => db.installed(name)?.is_some_and(|p| p.version == *version),
        _ => return Ok(None),
    }))
}

/// Makes the files and the links of a package what the database says. `asides`: where a
/// version that was being replaced may be.
pub(crate) fn settle(
    paths: &Paths,
    db: &Database,
    name: &str,
    asides: &[&Path],
) -> Result<(), InstallError> {
    let own = paths.packages().join(name);
    let mut versions = Vec::new();
    // Every link there should be; `None` when it is not known.
    let mut links = Some(Vec::new());
    let quarantined = db.quarantine(name)?.is_some();
    let mut expect = |package: &InstalledPackage, end: &str| {
        let directory = paths.package_dir(name, &package.version);
        match commands_of(package) {
            Ok(commands) => links.iter_mut().for_each(|links| {
                links.extend(commands.iter().map(|(command, path)| {
                    let link = paths.bin().join(format!("{command}{end}"));
                    (link, directory.join(path))
                }));
            }),
            Err(_) => links = None,
        }
    };
    if let Some(active) = db.installed(name)? {
        put_back(paths, name, &active.version, &db.files(name)?, asides)?;
        // Its commands were taken off the PATH.
        if !quarantined {
            expect(&active, "");
        }
        versions.push(active.version);
    }
    for kept in db.kept_versions(name)? {
        put_back(paths, name, &kept.version, &kept.files, asides)?;
        expect(&kept, &format!("@{}", kept.version));
        versions.push(kept.version);
    }

    let leads_here = |link: &Path| fs::read_link(link).is_ok_and(|to| to.starts_with(&own));
    for (link, target) in links.iter().flatten() {
        let there = fs::symlink_metadata(link).is_ok();
        // A file of the user under that name is not FERRO's to replace.
        if fs::read_link(link).ok().as_ref() != Some(target) && (!there || leads_here(link)) {
            point(link, target)?;
        }
    }
    for entry in fs::read_dir(paths.bin()).into_iter().flatten().flatten() {
        let link = entry.path();
        let expected = match &links {
            Some(links) => links.iter().any(|(expected, _)| *expected == link),
            None => link.exists(),
        };
        if !expected && leads_here(&link) {
            fs::remove_file(&link).map_err(|e| io_error("remove", &link, e))?;
        }
    }
    for entry in fs::read_dir(&own).into_iter().flatten().flatten() {
        let recorded = |version: &String| entry.file_name() == version.as_str();
        if !versions.iter().any(recorded) {
            let path = entry.path();
            fs::remove_dir_all(&path).map_err(|e| io_error("remove", &path, e))?;
        }
    }
    if versions.is_empty() {
        let _ = fs::remove_dir(&own);
    }
    ferro_platform::flush(&[], &[&own, &paths.packages(), &paths.bin()])
        .map_err(|e| io_error("write to the disk", &own, e))
}

/// Puts a version back in its place when what is there is not what was recorded, and
/// one of `asides` is.
fn put_back(
    paths: &Paths,
    name: &str,
    version: &str,
    files: &[ferro_model::InstalledFile],
    asides: &[&Path],
) -> Result<(), InstallError> {
    let directory = paths.package_dir(name, version);
    let is_whole = |at: &Path| crate::installed_files(at).is_ok_and(|found| found == files);
    let aside = match is_whole(&directory) {
        true => None,
        // Not known by an old FERRO: then something is better than nothing.
        false if files.is_empty() && directory.exists() => None,
        false => asides
            .iter()
            .find(|aside| is_whole(aside) || (files.is_empty() && aside.is_dir())),
    };
    let Some(aside) = aside else { return Ok(()) };
    if directory.exists() {
        fs::remove_dir_all(&directory).map_err(|e| io_error("replace", &directory, e))?;
    }
    if let Some(parent) = directory.parent() {
        fs::create_dir_all(parent).map_err(|e| io_error("create", parent, e))?;
    }
    fs::rename(aside, &directory).map_err(|e| io_error("move", aside, e))
}
