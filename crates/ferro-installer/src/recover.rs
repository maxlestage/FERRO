//! What an interruption leaves (a power cut, a killed process), put back in order.
//!
//! The history opens a line before an operation changes anything, and closes it once all
//! is on the disk: a line still open names what was interrupted. The database says
//! which versions are installed, and changes in one step; the files and the links of
//! the package are made to be what it says, the old state or the new one.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use ferro_config::Paths;
use ferro_db::Database;
use ferro_formula::command_name;
use ferro_model::{InstalledFile, InstalledPackage, TransactionRecord, TransactionStatus};

use crate::{InstallError, io_error};

/// The directories an operation has in `tmp/`.
#[derive(Debug)]
pub(crate) struct Room {
    id: i64,
    /// Where its files are prepared; what they traded places with, afterwards.
    pub staging: PathBuf,
    /// What was at their place, on a disk where two directories do not trade places.
    pub replaced: PathBuf,
    /// What it removes.
    pub removed: PathBuf,
    /// Where FERRO 0.39 and older put what an installation replaced: the version in use,
    /// then what was not recorded and in the way.
    pub former: [PathBuf; 2],
    /// What was found where the files of before go back.
    other: PathBuf,
    /// The files of the user that `--force` has it take the place of, in `bin/`: by the
    /// name of the command.
    pub displaced: PathBuf,
    /// What it builds from.
    pub sources: PathBuf,
    pub build: PathBuf,
}

/// In the directory of files being installed, until they are recorded: it tells them from
/// those they take the place of.
const MARK: &str = ".ferro-txn-";

const DISPLACED: &str = "-displaced";
const SOURCES: &str = "-sources";
const BUILD: &str = "-build-tmp";

/// Whether something in `tmp/` holds files of the user, which nothing may remove.
pub fn is_displaced(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    name.starts_with("txn-") && name.ends_with(DISPLACED) && holds(path)
}

/// Whether a file found in a package is that mark, which a power cut may leave: it is not
/// of the package, and it is empty.
pub fn is_mark(path: &str, digest: &str) -> bool {
    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    let id = path.strip_prefix(MARK).unwrap_or_default();
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && digest == EMPTY
}

/// The module of the package whose compiled form Python keeps in `path`: `os.py` for
/// `__pycache__/os.cpython-315.pyc`. `has`: whether a file was installed with the package.
fn module_of(path: &str, has: impl Fn(&str) -> bool) -> Option<String> {
    let (cache, file) = path.rsplit_once('/')?;
    let directory = match cache.rsplit_once('/') {
        Some((directory, "__pycache__")) => format!("{directory}/"),
        None if cache == "__pycache__" => String::new(),
        _ => return None,
    };
    let module = file.strip_suffix(".pyc")?.split('.').next()?;
    Some(format!("{directory}{module}.py")).filter(|module| has(module))
}

/// Whether `path`, in the package `root`, is as Python writes by itself what it compiled of a
/// module of the package, once it ran it: for the source beside it as it is now. It writes it,
/// and writes it again, when it likes, and runs it in place of the source. Its header is all
/// that this looks at: anybody can write the same, and what follows it is not verified. But the
/// other kinds, which Python runs without a look at the source, are never its own doing.
/// `has`: whether a file was installed with the package.
pub fn compiled_by_python(root: &Path, path: &str, has: impl Fn(&str) -> bool) -> bool {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    let Some(module) = module_of(path, has) else {
        return false;
    };
    let is_file = |path: &Path| {
        fs::symlink_metadata(path)
            .ok()
            .filter(|file| file.is_file())
    };
    let (compiled, source) = (root.join(path), is_file(&root.join(module)));
    let (Some(_), Some(source)) = (is_file(&compiled), source) else {
        return false;
    };
    // Its version, its kind (0: by the date), then the date and the size of the source, as
    // four bytes each.
    let mut header = [0; 16];
    let read = fs::File::open(&compiled).and_then(|mut file| file.read_exact(&mut header));
    let low = |number: u64| u32::try_from(number & 0xffff_ffff).unwrap_or_default();
    let date = low(source.mtime().cast_unsigned()).to_le_bytes();
    let size = low(source.size()).to_le_bytes();
    read.is_ok() && header[4..] == [[0; 4], date, size].concat()
}

impl Room {
    pub fn new(paths: &Paths, id: i64) -> Room {
        let of = |end: &str| paths.tmp().join(format!("txn-{id}{end}"));
        Room {
            id,
            staging: of(""),
            replaced: of("-replaced"),
            removed: of("-removed"),
            former: ["0", "1"].map(|index| of("-previous").join(index)),
            other: of("-other"),
            displaced: of(DISPLACED),
            sources: of(SOURCES),
            build: of(BUILD),
        }
    }

    pub fn mark(&self, directory: &Path) -> PathBuf {
        directory.join(format!("{MARK}{}", self.id))
    }

    /// Takes the mark off files that are recorded, or were put back. It is written to the
    /// disk before the history says that the operation is done: nothing would look for it
    /// afterwards, and a power cut brings it back on Btrfs, which writes what was asked for
    /// and not all that was done before it.
    pub fn unmark(&self, place: &Path) {
        if fs::remove_file(self.mark(place)).is_ok()
            && let Err(error) = ferro_platform::flush_alone([place])
        {
            tracing::warn!("{} was not written to the disk: {error}", place.display());
        }
    }

    /// Nothing of it outlives the operation, once all is in its place.
    pub fn clear(&self) {
        for directory in [
            &self.staging,
            &self.replaced,
            &self.removed,
            &self.other,
            &self.sources,
            &self.build,
        ]
        .into_iter()
        .chain(self.former[0].parent().map(Path::to_path_buf).as_ref())
        {
            let _ = ferro_platform::remove_tree(directory);
        }
        // Not what the user has in it.
        let _ = fs::remove_dir(&self.displaced);
    }

    /// Takes what the user has at `link` out of the way of a command of a package, to be
    /// put back, or kept once the package is installed. What FERRO made is no loss.
    pub fn displace(&self, paths: &Paths, link: &Path) -> Result<(), InstallError> {
        let ours = fs::read_link(link).is_ok_and(|to| to.starts_with(paths.packages()));
        // A directory is no command: that it is in the way is an error.
        if ours || !present(link) || is_dir(link) {
            return Ok(());
        }
        let command = link.file_name().unwrap_or_default();
        move_any(link, &self.displaced.join(command))?;
        ferro_platform::flush_alone([&*self.displaced, &paths.tmp(), &paths.bin()])
            .map_err(|e| io_error("write to the disk", &self.displaced, e))
    }

    /// Puts back what [`Room::displace`] took, unless someone put something else there.
    fn put_back_displaced(&self, paths: &Paths, own: &Path) -> Result<(), InstallError> {
        for entry in fs::read_dir(&self.displaced)
            .into_iter()
            .flatten()
            .flatten()
        {
            let link = paths.bin().join(entry.file_name());
            if !present(&link) || fs::read_link(&link).is_ok_and(|to| to.starts_with(own)) {
                move_any(&entry.path(), &link)?;
            }
        }
        Ok(())
    }

    /// Moves to where the user finds it what a package took the place of; says where.
    pub fn keep_displaced(&self, paths: &Paths, name: &str) -> Result<Vec<String>, InstallError> {
        let mut settled = Settled::default();
        let what = "what was in the place of its commands";
        self.keep_these(vec![&*self.displaced], what, paths, name, &mut settled)?;
        Ok(settled.notes)
    }

    /// Where something that was installed may be: everywhere but in what is known to be
    /// the files being installed.
    fn places(&self) -> Vec<&Path> {
        let [former, other] = &self.former;
        let mut all: Vec<&Path> = vec![&self.removed, &self.replaced, former, other];
        if !present(&self.mark(&self.staging)) {
            all.push(&self.staging);
        }
        all
    }

    /// Takes the files that were being installed away from `place`, where what they took
    /// the place of comes back.
    fn take_back(&self, place: &Path) -> Result<(), InstallError> {
        if present(&self.mark(place)) {
            if present(&self.staging) {
                return ferro_platform::exchange(&self.staging, place)
                    .map_err(|e| io_error("move", &self.staging, e));
            }
            rename(place, &self.staging)?;
        }
        if present(&self.replaced) && !present(place) {
            rename(&self.replaced, place)?;
        }
        Ok(())
    }

    /// An older FERRO may have been installing `package` again: it marked nothing, but the
    /// files of before are aside. What is at `at` and is not them may be of the user.
    fn put_back_former(
        &self,
        paths: &Paths,
        at: &Path,
        package: &InstalledPackage,
        settled: &mut Settled,
    ) -> Result<(), InstallError> {
        let former = &self.former[0];
        if !holds(former) || is_whole(at, package) {
            return Ok(());
        }
        if is_whole(former, package) {
            rename(at, &self.other)?;
            rename(former, at)?;
        }
        self.keep(paths, &package.name, settled)
    }

    /// Moves all that could be of an installed version to where the user finds it.
    fn keep(&self, paths: &Paths, name: &str, settled: &mut Settled) -> Result<(), InstallError> {
        let mut places = self.places();
        places.extend([&*self.other, &*self.displaced]);
        self.keep_these(places, "what was found", paths, name, settled)
    }

    fn keep_these(
        &self,
        places: Vec<&Path>,
        what: &str,
        paths: &Paths,
        name: &str,
        settled: &mut Settled,
    ) -> Result<(), InstallError> {
        let kept = paths.recovered().join(format!("{name}-{}", self.id));
        for place in places {
            if holds(place) {
                let from = place.strip_prefix(paths.tmp()).unwrap_or(place);
                rename(place, &kept.join(from.to_string_lossy().replace('/', "-")))?;
            }
        }
        if is_dir(&kept) {
            ferro_platform::flush_alone([&*kept, &paths.recovered(), &paths.root])
                .map_err(|e| io_error("write to the disk", &kept, e))?;
            settled
                .notes
                .push(format!("{what} is kept in {}", kept.display()));
        }
        Ok(())
    }
}

/// An operation that had been interrupted.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Recovered {
    pub id: i64,
    pub name: String,
    pub action: String,
    /// It had been recorded: only what comes after was missing, and is done.
    pub done: bool,
    /// The version in use now, if any is left.
    pub version: Option<String>,
    /// The recorded versions whose files are nowhere to be put back from.
    pub missing: Vec<String>,
    /// It is not put right yet: the next FERRO tries again, and nothing of it may be
    /// removed meanwhile.
    pub open: bool,
    /// The history still says that it is interrupted: the next FERRO tries again.
    pub unclosed: bool,
    /// What the user should know, where things are kept among others.
    pub notes: Vec<String>,
}

/// What [`settle`] found.
#[derive(Default, Debug)]
pub(crate) struct Settled {
    pub missing: Vec<String>,
    pub notes: Vec<String>,
    /// What an interruption left and FERRO does not know: it stays.
    strays: Vec<String>,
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
    let commands = commands_in(text, &package.name)?;
    // A package that was built holds its commands by their name alone.
    let place = |(command, bin): (String, String)| match package.built {
        true => (command.clone(), command),
        false => (command, bin),
    };
    Ok(commands.into_iter().map(place).collect())
}

fn commands_in(formula: &str, name: &str) -> Result<Vec<(String, String)>, String> {
    let formula = ferro_formula::parse_kept(formula, name).map_err(|e| e.to_string())?;
    let bins = formula.install.bin.iter();
    bins.map(|bin| {
        let command = command_name(bin).ok_or(format!("`{bin}` is not a path inside the package"));
        command.map(|command| (command.to_owned(), bin.clone()))
    })
    .collect()
}

/// What [`point`] calls a link before it takes the place of another.
const ASIDE: &str = ".ferro-";

/// Makes `link` lead to `target`, in one step: what it led to before is never missing.
pub(crate) fn point(link: &Path, target: &Path) -> Result<(), InstallError> {
    let name = link.file_name().unwrap_or_default().to_string_lossy();
    let aside = link.with_file_name(format!(".{name}{ASIDE}{}", std::process::id()));
    let _ = fs::remove_file(&aside);
    ferro_platform::symlink(target, &aside)
        .and_then(|()| fs::rename(&aside, link))
        .map_err(|e| {
            let _ = fs::remove_file(&aside);
            io_error("link", link, e)
        })
}

fn is_aside(name: &str) -> bool {
    let parts = name.strip_prefix('.').and_then(|n| n.rsplit_once(ASIDE));
    parts.is_some_and(|(_, id)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

/// Puts back in order what was interrupted, and closes it in the history. Only while no
/// other FERRO changes the installation. One that cannot be put right stays open and
/// keeps none of the others from it.
pub fn recover(paths: &Paths, db: &mut Database) -> Result<Vec<Recovered>, InstallError> {
    // A build that was stopped may have left directories that cannot be written: whatever
    // removes them next can. Not those of packages, which may go back in their place.
    for entry in fs::read_dir(paths.tmp()).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let transaction = name.strip_prefix("txn-").unwrap_or_default();
        if name.starts_with("reproduce-")
            || transaction.ends_with(SOURCES)
            || transaction.ends_with(BUILD)
        {
            ferro_platform::make_removable(&entry.path());
        }
    }
    let mut recovered = Vec::new();
    // The oldest first.
    for record in db.interrupted()?.into_iter().rev() {
        let Some(done) = is_recorded(db, &record)? else {
            continue;
        };
        let (mut settled, open) = match settle(paths, db, &record) {
            Ok(mut settled) => {
                if !done && settled.notes.is_empty() {
                    // They may have been put back before, by one that was interrupted too.
                    settled.notes.extend(changed(paths, db, &record.package)?);
                }
                settled.notes.append(&mut settled.strays);
                (settled, false)
            }
            Err(error) => {
                let notes = vec![format!("it could not be put right yet: {error}")];
                (
                    Settled {
                        notes,
                        ..Settled::default()
                    },
                    true,
                )
            }
        };
        let mut unclosed = open;
        if !open && let Err(error) = close(db, record.id, done, &settled) {
            // The disk may be full: `cleanup` has to go on, which makes room.
            unclosed = true;
            let note = format!("it is put right, but the history could not say so: {error}");
            settled.notes.push(note);
        }
        recovered.push(Recovered {
            id: record.id,
            version: db
                .installed(&record.package)?
                .map(|package| package.version),
            name: record.package,
            action: record.action,
            done,
            missing: settled.missing,
            open,
            unclosed,
            notes: settled.notes,
        });
    }
    Ok(recovered)
}

fn not_as_installed(package: &InstalledPackage) -> String {
    format!(
        "the files of {} are there, but not all as they were installed: see `ferro verify {}`",
        package.version, package.name
    )
}

/// What to say of the version in use, if its files are not those that were installed.
fn changed(paths: &Paths, db: &Database, name: &str) -> Result<Option<String>, InstallError> {
    let Some(mut package) = db.installed(name)? else {
        return Ok(None);
    };
    package.files = db.files(name)?;
    let at = paths.package_dir(name, &package.version);
    // In quarantine, they cannot be read.
    let unknown = package.files.is_empty() || !at.is_dir() || db.quarantine(name)?.is_some();
    Ok((!unknown && !is_whole(&at, &package)).then(|| not_as_installed(&package)))
}

fn close(db: &Database, id: i64, done: bool, settled: &Settled) -> Result<(), InstallError> {
    let mut detail = match done {
        true => String::new(),
        false => "interrupted: FERRO stopped before the end".to_owned(),
    };
    for note in &settled.notes {
        detail.push_str(if detail.is_empty() { "" } else { "; " });
        detail.push_str(note);
    }
    let status = match done && settled.missing.is_empty() {
        true => TransactionStatus::Committed,
        false => TransactionStatus::Failed,
    };
    let detail = (!detail.is_empty()).then_some(detail);
    Ok(db.finish(id, status, detail.as_deref())?)
}

/// Whether the database already holds what an operation was to change; `None` for one
/// that is not about the packages here.
fn is_recorded(db: &Database, record: &TransactionRecord) -> Result<Option<bool>, InstallError> {
    let (name, version) = (&record.package, &record.version);
    Ok(Some(match record.action.as_str() {
        // Recorded in the same step as the package.
        // An older FERRO recorded the package first.
        "install" => {
            let after =
                |p: InstalledPackage| p.version == *version && p.installed_at > record.started_at;
            db.snapshot(record.id)?.is_some() || db.installed(name)?.is_some_and(after)
        }
        "uninstall" => db.snapshot(record.id)?.is_some() || db.installed(name)?.is_none(),
        "keep" => db.kept(name, version)?.is_some(),
        "remove-kept" => db.kept(name, version)?.is_none(),
        "switch" => db.installed(name)?.is_some_and(|p| p.version == *version),
        _ => return Ok(None),
    }))
}

/// A directory itself, which can be moved. One that the user keeps on another disk, with a
/// link in its place, is in its place too: `Path::is_dir` says that.
fn is_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

fn present(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Whether there is something in a directory.
fn holds(path: &Path) -> bool {
    is_dir(path) && fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some())
}

/// Moves a file or a link of the user, to another disk too: `bin/` may be on one.
fn move_any(from: &Path, to: &Path) -> Result<(), InstallError> {
    if let Err(error) = rename(from, to) {
        if !matches!(&error, InstallError::Io { source, .. }
            if source.kind() == std::io::ErrorKind::CrossesDevices)
            || from.symlink_metadata().is_ok_and(|meta| meta.is_dir())
        {
            return Err(error);
        }
        match fs::read_link(from) {
            Ok(target) => ferro_platform::symlink(&target, to),
            Err(_) => fs::copy(from, to).map(drop),
        }
        .and_then(|()| ferro_platform::flush(&[to], &[]))
        .and_then(|()| fs::remove_file(from))
        .map_err(|e| io_error("move", from, e))?;
    }
    Ok(())
}

fn rename(from: &Path, to: &Path) -> Result<(), InstallError> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(|e| io_error("create", parent, e))?;
    }
    fs::rename(from, to).map_err(|e| io_error("move", from, e))
}

/// Makes the files and the links of a package what the database says, after an operation
/// that was interrupted or that failed, and clears what the operation left.
///
/// Nothing that could be the only copy of a recorded version goes away: if one is not in
/// its place and cannot be put back, everything the operation had is kept for the user.
/// What FERRO did not make stays too: the links and the files of the user.
///
/// Any of it may be interrupted: done again, it ends the same.
pub(crate) fn settle(
    paths: &Paths,
    db: &Database,
    record: &TransactionRecord,
) -> Result<Settled, InstallError> {
    let (name, action) = (record.package.as_str(), record.action.as_str());
    let done = is_recorded(db, record)?.unwrap_or_default();
    let room = Room::new(paths, record.id);
    let own = paths.packages().join(name);
    let place = paths.package_dir(name, &record.version);
    let installs = matches!(action, "install" | "keep");
    let mut settled = Settled::default();

    // The version to go back to may be gone, and nothing of it be left: the new one works,
    // and stays.
    let alone = action == "install"
        && !done
        && present(&room.mark(&place))
        && !room.places().into_iter().any(holds)
        && db.installed(name)?.is_some_and(|package| {
            package.version != record.version
                && !present(&paths.package_dir(name, &package.version))
        });
    if installs && !done && !alone {
        room.take_back(&place)?;
    }
    if done || alone {
        settled.notes.extend(room.keep_displaced(paths, name)?);
    } else {
        room.put_back_displaced(paths, &own)?;
    }

    // An older FERRO recorded the version now in use, then forgot that it was beside.
    if action == "switch" && done && db.kept(name, &record.version)?.is_some() {
        db.forget_kept(name, &record.version)?;
    }

    // The recorded versions, each in its place if it can be.
    let mut versions = Vec::new();
    if let Some(mut active) = db.installed(name)? {
        active.files = db.files(name)?;
        versions.push((active, true));
    }
    versions.extend(
        db.kept_versions(name)?
            .into_iter()
            .map(|kept| (kept, false)),
    );
    for (package, active) in &versions {
        let at = paths.package_dir(name, &package.version);
        let same = package.version == record.version;
        if at.is_dir() {
            // An older FERRO that was installing it again: the files of before are aside.
            // (To the second: the operation itself may have recorded these.)
            if action == "install" && same && *active && package.installed_at <= record.started_at {
                room.put_back_former(paths, &at, package, &mut settled)?;
            }
            continue;
        }
        if present(&at) {
            settled.missing.push(package.version.clone());
            continue;
        }
        // Where it is known to be, whatever became of its files.
        let known: Vec<&PathBuf> = match action {
            "uninstall" | "remove-kept" if same => vec![&room.removed],
            // Recorded before this operation, not by it or by a later one.
            "install" if *active && package.installed_at < record.started_at + i64::from(!same) => {
                vec![&room.replaced, &room.former[0], &room.removed]
            }
            "install" | "keep" if same => vec![&room.replaced],
            _ => Vec::new(),
        };
        let all = room.places();
        let whole = all.iter().copied().find(|aside| is_whole(aside, package));
        let known = known
            .into_iter()
            .map(PathBuf::as_path)
            .find(|aside| holds(aside));
        match whole.or(known) {
            Some(aside) => {
                rename(aside, &at)?;
                if whole.is_none() {
                    settled.notes.push(not_as_installed(package));
                }
            }
            None => settled.missing.push(package.version.clone()),
        }
    }

    if holds(&room.other) || holds(&room.displaced) {
        room.keep(paths, name, &mut settled)?;
    }

    links(paths, db, record, &versions, (done, alone), &mut settled)?;

    if settled.missing.is_empty() {
        // The version this operation removed or replaced: no longer recorded, but there.
        let gone = match action {
            "uninstall" | "remove-kept" if done => Some(record.version.clone()),
            "install" if done => db
                .snapshot(record.id)?
                .and_then(|snapshot| Some(snapshot.previous?.version)),
            _ => None,
        };
        if let Some(at) = gone.map(|version| paths.package_dir(name, &version))
            && at.is_dir()
            && !versions
                .iter()
                .any(|(p, _)| paths.package_dir(name, &p.version) == at)
            && let Err(error) = fs::remove_dir_all(&at)
        {
            let note = format!("{} could not be removed: {error}", at.display());
            settled.notes.push(note);
        }
    }
    for entry in fs::read_dir(&own).into_iter().flatten().flatten() {
        let (at, version) = (entry.path(), entry.file_name());
        if at.is_dir() && !versions.iter().any(|(p, _)| *p.version == *version) {
            let stray = format!("{} is not recorded: it stays there", at.display());
            settled.strays.push(stray);
        }
    }
    let _ = fs::remove_dir(&own);
    ferro_platform::flush_alone([&*own, &paths.packages(), &paths.bin()])
        .map_err(|e| io_error("write to the disk", &own, e))?;

    if !settled.missing.is_empty() {
        room.keep(paths, name, &mut settled)?;
        for version in &settled.missing {
            settled.notes.push(format!(
                "the files of {version} are not there: `ferro install --force {name}` installs \
                 it again"
            ));
        }
    }
    room.unmark(&place);
    room.clear();
    Ok(settled)
}

/// Whether a directory holds exactly what was recorded, which an old FERRO did not do.
pub(crate) fn is_whole(at: &Path, package: &InstalledPackage) -> bool {
    !package.files.is_empty()
        && at.is_dir()
        && crate::installed_files(at).is_ok_and(|found| {
            let known: HashSet<&str> = package.files.iter().map(|f| f.path.as_str()).collect();
            // What Python may have written since, whatever it holds.
            let lasting =
                |file: &&InstalledFile| module_of(&file.path, |p| known.contains(p)).is_none();
            let recorded = package.files.iter().filter(lasting);
            found.iter().filter(lasting).eq(recorded)
        })
}

/// The links of a package: those of the recorded versions there, no other of FERRO's.
fn links(
    paths: &Paths,
    db: &Database,
    record: &TransactionRecord,
    versions: &[(InstalledPackage, bool)],
    (done, alone): (bool, bool),
    settled: &mut Settled,
) -> Result<(), InstallError> {
    let name = record.package.as_str();
    let own = paths.packages().join(name);
    let mut quarantine = db.quarantine(name)?;
    if let Some(former) = &quarantine {
        let of = |package: &InstalledPackage| package.version == former.version;
        let again = done
            && record.action == "install"
            && record.version == former.version
            && former.at <= record.started_at;
        if again || !versions.iter().any(|(package, _)| of(package)) {
            // It was about files that are no longer there.
            db.quarantine_remove(name)?;
        }
        if again
            || !versions
                .iter()
                .any(|(package, active)| *active && of(package))
        {
            quarantine = None;
        }
    }
    // The links there should be, and the names of all that FERRO makes.
    let mut expected: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let both = |command: &str, version: &str| [command.to_owned(), format!("{command}@{version}")];
    for (package, active) in versions {
        let directory = paths.package_dir(name, &package.version);
        let Ok(commands) = commands_of(package) else {
            continue;
        };
        for (command, path) in commands {
            let all = both(&command, &package.version);
            let link = paths.bin().join(&all[usize::from(!active)]);
            // Its commands were taken off the PATH.
            let hidden = *active && quarantine.is_some();
            if !hidden && !settled.missing.contains(&package.version) {
                expected.push((link, directory.join(path)));
            } else if alone && !hidden && *active {
                // The same command of the version that stays.
                let target = paths.package_dir(name, &record.version).join(path);
                if target.exists() {
                    expected.push((link, target));
                }
            }
            names.extend(all);
        }
    }
    if let Some(snapshot) = db.snapshot(record.id)? {
        for state in snapshot.previous.iter().chain([&snapshot.package]) {
            let formula = state.formula.as_deref().unwrap_or_default();
            for (command, _) in commands_in(formula, name).unwrap_or_default() {
                names.extend(both(&command, &state.version));
            }
        }
    }

    // The version a link leads into.
    let leads = |link: &Path| -> Option<String> {
        let target = fs::read_link(link).ok()?;
        let version = target.strip_prefix(&own).ok()?.components().next()?;
        Some(version.as_os_str().to_string_lossy().into_owned())
    };
    for (link, target) in &expected {
        // A file of the user under that name is not FERRO's to replace.
        if fs::read_link(link).ok().as_ref() != Some(target)
            && (!present(link) || leads(link).is_some())
        {
            point(link, target)?;
        }
    }
    let beside = format!("@{}", record.version);
    for entry in fs::read_dir(paths.bin()).into_iter().flatten().flatten() {
        let (link, file) = (
            entry.path(),
            entry.file_name().to_string_lossy().into_owned(),
        );
        let Some(version) = leads(&link) else {
            continue;
        };
        if expected.iter().any(|(expected, _)| *expected == link) {
            continue;
        }
        let recorded = versions.iter().find(|(p, _)| p.version == version);
        let ours = match recorded {
            // Its files may come back.
            Some((package, _)) if settled.missing.contains(&package.version) => false,
            // Its commands are only known by their links.
            Some((package, _)) if commands_of(package).is_err() => !package.bins.contains(&file),
            Some(_) => names.contains(&file),
            // Only the operation could have made one to the version it was installing.
            None if alone && version == record.version => false,
            None => {
                names.contains(&file)
                    || version == record.version && (!done || file.ends_with(&beside))
            }
        };
        if (ours || is_aside(&file))
            && let Err(error) = fs::remove_file(&link)
        {
            settled
                .notes
                .push(format!("{} could not be removed: {error}", link.display()));
        }
    }
    Ok(())
}
