//! Changes to files that can be undone, and the way Homebrew reads links.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::{fs, io};

use crate::BrewError;

pub(crate) fn failed(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> BrewError {
    let path = path.display().to_string();
    move |source| BrewError::Io {
        action,
        path,
        source,
    }
}

/// `.` and `..` taken away in the text alone, without looking at the disk.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Where a link leads, one step only; the path itself when it is not a link.
pub fn resolved(path: &Path) -> PathBuf {
    match fs::read_link(path) {
        Ok(target) => normalize(&path.parent().unwrap_or(Path::new("/")).join(target)),
        Err(_) => path.to_path_buf(),
    }
}

/// Whether there is something at `path`, a broken link included.
pub fn present(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

pub fn is_link(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_symlink())
}

/// A directory itself, not a link to one.
pub fn is_real_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// `target` as seen from the directory `from`, both absolute and normalized:
/// `../Cellar/jq/1.8.2`.
pub fn relative(from: &Path, target: &Path) -> PathBuf {
    let from: Vec<_> = from.components().collect();
    let to: Vec<_> = target.components().collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    for part in &to[common..] {
        out.push(part);
    }
    out
}

/// Writes a file in one step, with the mode and the owner it had. A power cut leaves
/// the old one or the new one.
pub fn write_atomically(path: &Path, content: &[u8]) -> Result<(), BrewError> {
    use std::os::unix::fs::{MetadataExt, chown};
    let mut name = path.file_name().map(OsString::from).unwrap_or_default();
    name.push(format!(".ferro-{}", std::process::id()));
    let aside = path.with_file_name(name);
    let write = || -> io::Result<()> {
        ferro_platform::write_flushed(&aside, content)?;
        if let Ok(meta) = fs::metadata(path) {
            // Only root can keep another owner.
            let _ = chown(&aside, Some(meta.uid()), Some(meta.gid()));
            fs::set_permissions(&aside, meta.permissions())?;
        }
        fs::rename(&aside, path)
    };
    write().map_err(|source| {
        let _ = fs::remove_file(&aside);
        failed("write", path)(source)
    })
}

/// Removes a file, a link or a whole directory; nothing there is fine.
pub fn remove_any(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_dir() => remove_tree(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Removes a directory, those inside it that cannot be written included (some
/// packages have them).
fn remove_tree(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if fs::remove_dir_all(path).is_ok() {
        return Ok(());
    }
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(meta) = fs::symlink_metadata(&dir) {
            let mode = meta.permissions().mode();
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(mode | 0o700));
        }
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(entry.path());
            }
        }
    }
    fs::remove_dir_all(path)
}

/// Copies the content of a file. A new file gets the mode of the source, as far as the
/// user's umask allows; one that is there keeps its own.
pub(crate) fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut source = fs::File::open(from)?;
    let mode = source.metadata()?.permissions().mode() & 0o777;
    let mut target = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(to)?;
    io::copy(&mut source, &mut target).map(drop)
}

/// A name next to `path`, for what is not finished.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(suffix);
    path.with_file_name(name)
}

/// What a move to another disk makes before it is complete, and before what was moved
/// is gone.
const PARTIAL: &str = ".ferro-new";
const GONE: &str = ".ferro-old";

/// Copies anything as `cp -pR` does: on macOS, with the attributes and the access lists
/// that applications have.
pub(crate) fn copy_all(from: &Path, to: &Path) -> io::Result<()> {
    let program = if cfg!(target_os = "macos") {
        "/bin/cp"
    } else {
        "cp"
    };
    let output = std::process::Command::new(program)
        .args(["-pR", "--"])
        .args([from, to])
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let printed = String::from_utf8_lossy(&output.stderr);
    let text = printed.lines().next().unwrap_or("`cp` failed").to_owned();
    Err(match printed {
        p if p.contains("Permission denied") => {
            io::Error::new(io::ErrorKind::PermissionDenied, text)
        }
        _ => io::Error::other(text),
    })
}

/// Moves something, to another disk if need be (the applications of a Mac may be on
/// another one than the packages): at any moment, one of the two places has it whole.
pub(crate) fn move_any(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => move_by_copy(from, to),
        result => result,
    }
}

fn move_by_copy(from: &Path, to: &Path) -> io::Result<()> {
    let (partial, gone) = (beside(to, PARTIAL), beside(from, GONE));
    remove_any(&partial)?;
    remove_any(&gone)?;
    let result = copy_all(from, &partial)
        .and_then(|()| ferro_platform::flush(&[&partial], &[]))
        .and_then(|()| fs::rename(&partial, to));
    if result.is_err() {
        let _ = remove_any(&partial);
        return result;
    }
    // The other disk does not wait for this one: the only whole one could be lost.
    ferro_platform::flush_alone(to.parent())?;
    if let Err(error) = fs::rename(from, &gone) {
        let _ = remove_any(to);
        return Err(error);
    }
    // It is moved: what cannot be removed of the old place (files of another user) is
    // not a failure, which would have the only whole one thrown away.
    if let Err(error) = remove_any(&gone) {
        tracing::warn!("{} could not be removed: {error}", gone.display());
    }
    Ok(())
}

/// Starts a program, again if it is "busy": another one, started at the same moment,
/// holds for an instant the files that were being written.
pub(crate) fn start<T>(mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..20 {
        match attempt() {
            Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => return result,
        }
    }
    attempt()
}

/// Whether `path` is a file that can be run.
pub(crate) fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Undo {
    /// Something that was not there.
    Remove(PathBuf),
    /// A directory that was not there: removed if it is empty again.
    RemoveDir(PathBuf),
    /// A link that was not there: removed if it still leads to `target`.
    Unlink { path: PathBuf, target: PathBuf },
    /// A link that was there.
    Link { path: PathBuf, target: PathBuf },
    /// Something moved: `now` goes back to `before`.
    Move { before: PathBuf, now: PathBuf },
    /// An empty directory that was there.
    Dir { path: PathBuf, mode: u32 },
    /// What was at `path`, known by its number on the disk, traded places with `aside`.
    Trade {
        path: PathBuf,
        aside: PathBuf,
        inode: u64,
    },
}

/// The number of a file or a directory on its disk, which it keeps when it moves.
fn inode(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    path.symlink_metadata().ok().map(|meta| meta.ino())
}

impl Undo {
    /// As it is written in the file of the journal: a letter, then paths, each ended
    /// by a NUL, which no path holds.
    fn encode(&self) -> Vec<u8> {
        let number;
        let (letter, paths): (u8, &[&Path]) = match self {
            Undo::Remove(path) => (b'r', &[path]),
            Undo::RemoveDir(path) => (b'd', &[path]),
            Undo::Unlink { path, target } => (b'u', &[path, target]),
            Undo::Link { path, target } => (b'l', &[path, target]),
            Undo::Move { before, now } => (b'm', &[before, now]),
            Undo::Dir { path, mode: bits } => {
                number = bits.to_string();
                (b'e', &[path, Path::new(&number)])
            }
            Undo::Trade { path, aside, inode } => {
                number = inode.to_string();
                (b't', &[path, aside, Path::new(&number)])
            }
        };
        let mut line = vec![letter];
        for path in paths {
            line.extend_from_slice(path.as_os_str().as_bytes());
            line.push(0);
        }
        line
    }
}

/// What was done to the prefix, to undo it in reverse if the rest fails. What it
/// replaces is kept aside until [`Journal::commit`].
///
/// Made by [`Journal::open`], it is also in a file, each change written before it is
/// made: after an interruption, [`Journal::resume`] undoes it all the same.
///
/// The machine itself may stop. What takes something away is on the disk before it is
/// done; what only adds a link is not, one by one that would take longer than the rest:
/// such a link would be left leading nowhere, and [`crate::link::sweep_lost`] removes it.
#[derive(Debug)]
pub struct Journal {
    backup: PathBuf,
    next: usize,
    done: Vec<Undo>,
    file: Option<fs::File>,
    /// Whether it is what an interruption left.
    resumed: bool,
}

/// Where changes were made: what is new with all that is in it, and the directories
/// where only names changed.
#[derive(Default)]
struct Places {
    whole: Vec<PathBuf>,
    names: BTreeSet<PathBuf>,
}

impl Places {
    fn flush(&self) -> io::Result<()> {
        let whole: Vec<&Path> = self.whole.iter().map(PathBuf::as_path).collect();
        let names: Vec<&Path> = self.names.iter().map(PathBuf::as_path).collect();
        ferro_platform::flush(&whole, &names)
    }
}

/// The name of the file, in the directory of the operation.
const JOURNAL: &str = "journal";
const UNDONE: u8 = b'-';
const FINISHED: u8 = b'!';

impl Journal {
    /// `backup`: a directory of its own, on the same disk as the prefix. Made when it
    /// is needed.
    pub fn new(backup: PathBuf) -> Journal {
        Journal {
            backup,
            next: 0,
            done: Vec::new(),
            file: None,
            resumed: false,
        }
    }

    /// The journal of an operation on the package `name`, in `directory`, which is its
    /// own.
    pub fn open(directory: &Path, name: &str) -> Result<Journal, BrewError> {
        fs::create_dir_all(directory).map_err(failed("create", directory))?;
        let path = directory.join(JOURNAL);
        let start = || {
            let mut file = fs::File::create_new(&path)?;
            file.write_all(name.as_bytes())?;
            file.write_all(&[0])?;
            Ok(file)
        };
        Ok(Journal {
            file: Some(start().map_err(failed("write", &path))?),
            ..Journal::new(directory.join("aside"))
        })
    }

    /// The journal an interrupted operation left in `directory`: the package it was
    /// about, and what is left to undo; `None` for it when it was finished.
    pub fn resume(directory: &Path) -> Result<Option<(String, Option<Journal>)>, BrewError> {
        let path = directory.join(JOURNAL);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failed("read", &path)(error)),
        };
        // The end may be missing: what it was about to say was not done.
        let mut at = 0;
        let field = |at: &mut usize| -> Option<PathBuf> {
            let length = bytes.get(*at..)?.iter().position(|b| *b == 0)?;
            let field = OsStr::from_bytes(&bytes[*at..*at + length]);
            *at += length + 1;
            Some(PathBuf::from(field))
        };
        let Some(name) = field(&mut at) else {
            return Ok(None);
        };
        let name = name.to_string_lossy().into_owned();
        let mut journal = Journal::new(directory.join("aside"));
        let mut whole = at;
        while let Some(letter) = bytes.get(at) {
            at += 1;
            let mut step = || {
                Some(match letter {
                    b'r' => Undo::Remove(field(&mut at)?),
                    b'd' => Undo::RemoveDir(field(&mut at)?),
                    b'u' => Undo::Unlink {
                        path: field(&mut at)?,
                        target: field(&mut at)?,
                    },
                    b'l' => Undo::Link {
                        path: field(&mut at)?,
                        target: field(&mut at)?,
                    },
                    b'm' => Undo::Move {
                        before: field(&mut at)?,
                        now: field(&mut at)?,
                    },
                    b'e' => Undo::Dir {
                        path: field(&mut at)?,
                        mode: field(&mut at)?.to_str()?.parse().ok()?,
                    },
                    b't' => Undo::Trade {
                        path: field(&mut at)?,
                        aside: field(&mut at)?,
                        inode: field(&mut at)?.to_str()?.parse().ok()?,
                    },
                    _ => return None,
                })
            };
            match *letter {
                FINISHED => return Ok(Some((name, None))),
                UNDONE => drop(journal.done.pop()),
                _ => match step() {
                    Some(step) => journal.done.push(step),
                    None => break,
                },
            }
            whole = at;
        }
        let reopen = || {
            let file = fs::OpenOptions::new().append(true).open(&path)?;
            file.set_len(whole as u64)?;
            Ok(file)
        };
        journal.file = Some(reopen().map_err(failed("write", &path))?);
        journal.next = journal.done.len();
        journal.resumed = true;
        Ok(Some((name, Some(journal))))
    }

    fn note(&mut self, line: &[u8]) -> io::Result<()> {
        match &mut self.file {
            Some(file) => file.write_all(line),
            None => Ok(()),
        }
    }

    /// Writes changes about to be made. One that would take something away, or be taken
    /// for a file of the user, must be known even after a power cut.
    fn announce(&mut self, changes: &[Undo]) -> io::Result<()> {
        let lines: Vec<u8> = changes.iter().flat_map(Undo::encode).collect();
        self.note(&lines)?;
        let matters = |undo: &Undo| {
            matches!(
                undo,
                Undo::Move { .. } | Undo::Trade { .. } | Undo::Link { .. } | Undo::Remove(_)
            )
        };
        match &self.file {
            Some(file) if changes.iter().any(matters) => file.sync_data(),
            _ => Ok(()),
        }
    }

    /// Makes a change that `undo` undoes, once it is written that it is about to be.
    fn change(&mut self, undo: Undo, change: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        #[cfg(test)]
        interruption::point();
        self.announce(std::slice::from_ref(&undo))?;
        change().inspect_err(|_| {
            let _ = self.note(&[UNDONE]);
        })?;
        self.done.push(undo);
        Ok(())
    }

    /// Creates a directory and those above it.
    pub fn create_dir_all(&mut self, path: &Path) -> io::Result<()> {
        let mut missing = Vec::new();
        let mut at = Some(path);
        while let Some(dir) = at {
            if dir.is_dir() {
                break;
            }
            missing.push(dir.to_path_buf());
            at = dir.parent();
        }
        for dir in missing.into_iter().rev() {
            match self.change(Undo::RemoveDir(dir.clone()), || fs::create_dir(&dir)) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => {}
                other => other?,
            }
        }
        Ok(())
    }

    /// Creates a link holding exactly `target`; fails if something is there.
    pub fn symlink(&mut self, target: &Path, path: &Path) -> io::Result<()> {
        let undo = Undo::Unlink {
            path: path.to_path_buf(),
            target: target.to_path_buf(),
        };
        self.change(undo, || std::os::unix::fs::symlink(target, path))
    }

    /// Takes away whatever is at `path`, to be put back if undone.
    pub fn remove(&mut self, path: &Path) -> io::Result<()> {
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if meta.is_symlink() {
            let undo = Undo::Link {
                path: path.to_path_buf(),
                target: fs::read_link(path)?,
            };
            return self.change(undo, || fs::remove_file(path));
        }
        fs::create_dir_all(&self.backup)?;
        let kept = loop {
            let kept = self.backup.join(self.next.to_string());
            self.next += 1;
            if !present(&kept) {
                break kept;
            }
        };
        self.rename(path, &kept)
    }

    /// Takes away links, all announced at once: a package may have thousands.
    pub fn remove_links(&mut self, links: &[PathBuf]) -> Result<(), (PathBuf, io::Error)> {
        let undo = |path: &PathBuf| {
            Ok(Undo::Link {
                path: path.clone(),
                target: fs::read_link(path).map_err(|e| (path.clone(), e))?,
            })
        };
        let changes = links.iter().map(undo).collect::<Result<Vec<_>, _>>()?;
        let Some(first) = links.first() else {
            return Ok(());
        };
        self.announce(&changes).map_err(|e| (first.clone(), e))?;
        // All of them are to undo, even if one fails: those still there stay the same.
        self.done.extend(changes);
        for link in links {
            #[cfg(test)]
            interruption::point();
            fs::remove_file(link).map_err(|e| (link.clone(), e))?;
        }
        Ok(())
    }

    /// Removes a directory if it is empty; anything else is left as it is.
    pub fn remove_empty_dir(&mut self, path: &Path) {
        // `.DS_Store` is what macOS leaves in a directory it showed.
        let only_noise = fs::read_dir(path).is_ok_and(|entries| {
            entries
                .flatten()
                .all(|entry| entry.file_name() == ".DS_Store")
        });
        if only_noise {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::remove_file(path.join(".DS_Store"));
            let Ok(meta) = path.symlink_metadata() else {
                return;
            };
            let undo = Undo::Dir {
                path: path.to_path_buf(),
                mode: meta.permissions().mode() & 0o7777,
            };
            let _ = self.change(undo, || fs::remove_dir(path));
        }
    }

    /// Moves something to a place where there is nothing, on another disk too.
    pub fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        let undo = Undo::Move {
            before: from.to_path_buf(),
            now: to.to_path_buf(),
        };
        self.change(undo, || move_any(from, to))
    }

    /// Puts `new`, from the same disk, in place of what is at `path`, which goes to
    /// `aside`. In one step where the disk can: at any moment, one of them is there.
    pub fn replace(&mut self, path: &Path, new: &Path, aside: &Path) -> io::Result<()> {
        if let Some(inode) = inode(path) {
            let undo = Undo::Trade {
                path: path.to_path_buf(),
                aside: new.to_path_buf(),
                inode,
            };
            if self
                .change(undo, || ferro_platform::exchange(new, path))
                .is_ok()
            {
                return Ok(());
            }
            self.rename(path, aside)?;
        }
        self.rename(new, path)
    }

    /// Writes a file; the one it replaces is kept until the end.
    pub fn write(&mut self, path: &Path, content: &[u8]) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path).ok().map(|m| m.permissions().mode());
        self.remove(path)?;
        self.change(Undo::Remove(path.to_path_buf()), || {
            fs::write(path, content)?;
            match mode {
                Some(mode) => fs::set_permissions(path, fs::Permissions::from_mode(mode)),
                None => Ok(()),
            }
        })
    }

    /// Something about to be made by other means at `path`, to remove if undone.
    pub fn created(&mut self, path: &Path) {
        let undo = Undo::Remove(path.to_path_buf());
        // Not written: it would only stay after an interruption.
        let _ = self.announce(std::slice::from_ref(&undo));
        self.done.push(undo);
    }

    /// Whether what is at `path` is what was there first, although it is written that it
    /// was moved away: it is nowhere it would have gone. It came back already, or a
    /// power cut kept the journal and not the move.
    fn never_left(&self, path: &Path) -> bool {
        let mut taken: Vec<&Path> = Vec::new();
        for undo in &self.done {
            if let Undo::Move { before, now } = undo
                && (before == path || taken.contains(&before.as_path()))
            {
                taken.push(now);
            }
        }
        self.resumed && !taken.is_empty() && !taken.iter().any(|path| present(path))
    }

    /// Where something was changed.
    fn places(&self) -> Places {
        let parent = |path: &Path| path.parent().unwrap_or(path).to_path_buf();
        let mut places = Places::default();
        for undo in &self.done {
            match undo {
                Undo::Remove(path) => places.whole.push(path.clone()),
                Undo::Move { before, now } => {
                    places.names.insert(parent(before));
                    // What is kept aside is going away.
                    if !now.starts_with(&self.backup) {
                        places.whole.push(now.clone());
                    }
                }
                Undo::Trade { path, .. } => places.whole.push(path.clone()),
                Undo::RemoveDir(path)
                | Undo::Unlink { path, .. }
                | Undo::Link { path, .. }
                | Undo::Dir { path, .. } => drop(places.names.insert(parent(path))),
            }
        }
        places
    }

    /// The directory of the operation.
    pub(crate) fn directory(&self) -> &Path {
        self.backup.parent().unwrap_or(&self.backup)
    }

    /// Where it is now, for [`Journal::undo_to`].
    pub fn mark(&self) -> usize {
        self.done.len()
    }

    /// Everything as it was, as far as it can be; what could not be is returned, and
    /// what was replaced is then still aside.
    pub fn undo(mut self) -> Vec<String> {
        let places = self.places();
        let problems = self.undo_to(0);
        if problems.is_empty() {
            // Before the journal goes away.
            if self.file.is_some()
                && let Err(error) = places.flush()
            {
                tracing::warn!("what was undone may not survive a power cut: {error}");
            }
            let _ = remove_any(&self.backup);
        }
        problems
    }

    /// Undoes what was done since `mark`, and goes on from there.
    pub fn undo_to(&mut self, mark: usize) -> Vec<String> {
        let mut problems = Vec::new();
        while self.done.len() > mark {
            let Some(step) = self.done.pop() else { break };
            let kept = match &step {
                Undo::Remove(path) | Undo::Move { now: path, .. } => self.never_left(path),
                _ => false,
            };
            if !kept && let Err((path, error)) = undo_one(&step) {
                problems.push(format!("{}: {error}", path.display()));
            }
            let _ = self.note(&[UNDONE]);
        }
        problems
    }

    /// It is done for good, but for what is left to do outside of the journal: an
    /// interruption does not undo it any more. It is all on the disk first: if that
    /// fails, it is still to be undone.
    pub(crate) fn finish(&mut self) -> io::Result<()> {
        let places = self.places();
        let Some(file) = &mut self.file else {
            return Ok(());
        };
        places.flush()?;
        file.write_all(&[FINISHED])?;
        file.sync_data()?;
        self.file = None;
        Ok(())
    }

    /// What was replaced goes away, once [`Journal::finish`] said that it can.
    pub fn commit(self) {
        debug_assert!(self.file.is_none(), "not finished");
        let _ = remove_any(&self.backup);
    }
}

/// Undoes a change, which may not have been made or may be undone already.
fn undo_one(step: &Undo) -> Result<(), (&Path, io::Error)> {
    let parent = |path: &Path| path.parent().map_or(Ok(()), fs::create_dir_all);
    let (path, result) = match step {
        Undo::Remove(path) => (path, remove_any(path)),
        Undo::RemoveDir(path) => {
            let _ = fs::remove_dir(path);
            (path, Ok(()))
        }
        Undo::Unlink { path, target } => {
            let ours = fs::read_link(path).is_ok_and(|now| now == *target);
            (path, if ours { fs::remove_file(path) } else { Ok(()) })
        }
        Undo::Link { path, target } => {
            let restore = || {
                parent(path)?;
                remove_any(path)?;
                std::os::unix::fs::symlink(target, path)
            };
            (path, restore())
        }
        Undo::Dir { path, mode } => {
            use std::os::unix::fs::PermissionsExt;
            let restore = || {
                if path.is_dir() {
                    return Ok(());
                }
                fs::create_dir_all(path)?;
                fs::set_permissions(path, fs::Permissions::from_mode(*mode))
            };
            (path, restore())
        }
        Undo::Trade { path, aside, inode } => {
            let away = self::inode(aside) == Some(*inode);
            let back = || ferro_platform::exchange(aside, path);
            (path, if away { back() } else { Ok(()) })
        }
        Undo::Move { before, now } => {
            let restore = || {
                // An interrupted move to another disk may have left them. The rest does
                // not depend on it.
                for path in [now, before] {
                    let _ = remove_any(&beside(path, PARTIAL));
                    let _ = remove_any(&beside(path, GONE));
                }
                if !present(now) {
                    return Ok(());
                }
                parent(before)?;
                remove_any(before)?;
                move_any(now, before)
            };
            (before, restore())
        }
    };
    result.map_err(|error| (path.as_path(), error))
}

/// For the tests: a process that ends at a given change, as if it were killed.
#[cfg(test)]
pub(crate) mod interruption {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static LEFT: AtomicUsize = AtomicUsize::new(usize::MAX);
    pub const CODE: i32 = 77;

    pub fn after(changes: usize) {
        LEFT.store(changes, Ordering::Relaxed);
    }

    pub fn point() {
        if LEFT.load(Ordering::Relaxed) == usize::MAX {
            return;
        }
        if LEFT.fetch_sub(1, Ordering::Relaxed) == 0 {
            std::process::exit(CODE);
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;

    #[test]
    fn a_move_to_another_disk_leaves_one_place() {
        let dir = TempDir::new("brew-fs-disks");
        let (from, to) = (dir.path().join("X.app"), dir.path().join("Apps/X.app"));
        fs::create_dir_all(from.join("Contents")).unwrap();
        fs::create_dir(dir.path().join("Apps")).unwrap();
        fs::write(from.join("Contents/x"), "x").unwrap();
        std::os::unix::fs::symlink("Contents/x", from.join("link")).unwrap();
        // What an interruption left.
        fs::create_dir(dir.path().join("Apps/.X.app.ferro-new")).unwrap();
        move_by_copy(&from, &to).unwrap();
        assert_eq!(fs::read_to_string(to.join("link")).unwrap(), "x");
        assert!(is_link(&to.join("link")));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(fs::read_dir(dir.path().join("Apps")).unwrap().count(), 1);
        assert!(move_by_copy(&from, &dir.path().join("Y.app")).is_err());
        assert!(!present(&dir.path().join("Y.app")));
    }

    #[test]
    fn links_are_read_one_step_at_a_time() {
        let dir = TempDir::new("brew-fs");
        let root = dir.path();
        fs::create_dir_all(root.join("Cellar/jq/1.0/bin")).unwrap();
        fs::create_dir(root.join("bin")).unwrap();
        let target = relative(&root.join("bin"), &root.join("Cellar/jq/1.0/bin/jq"));
        assert_eq!(target, Path::new("../Cellar/jq/1.0/bin/jq"));
        std::os::unix::fs::symlink(&target, root.join("bin/jq")).unwrap();
        assert_eq!(
            resolved(&root.join("bin/jq")),
            root.join("Cellar/jq/1.0/bin/jq")
        );
        assert!(present(&root.join("bin/jq")) && !root.join("bin/jq").exists());
        assert_eq!(normalize(Path::new("/a/./b/../c")), Path::new("/a/c"));
    }

    #[test]
    fn a_journal_puts_everything_back() {
        let dir = TempDir::new("brew-journal");
        let root = dir.path();
        fs::write(root.join("file"), "old").unwrap();
        fs::create_dir(root.join("tree")).unwrap();
        fs::write(root.join("tree/inside"), "kept").unwrap();
        std::os::unix::fs::symlink("file", root.join("link")).unwrap();
        let mut journal = Journal::new(root.join("backup"));
        journal.write(&root.join("file"), b"new").unwrap();
        journal.write(&root.join("other"), b"new").unwrap();
        journal.remove(&root.join("link")).unwrap();
        journal
            .symlink(Path::new("other"), &root.join("link"))
            .unwrap();
        journal.remove(&root.join("tree")).unwrap();
        journal.create_dir_all(&root.join("tree/a/b")).unwrap();
        journal
            .symlink(Path::new("x"), &root.join("tree/a/b/c"))
            .unwrap();
        assert_eq!(fs::read_to_string(root.join("file")).unwrap(), "new");
        assert!(journal.undo().is_empty());
        assert_eq!(fs::read_to_string(root.join("file")).unwrap(), "old");
        assert_eq!(
            fs::read_to_string(root.join("tree/inside")).unwrap(),
            "kept"
        );
        assert_eq!(fs::read_link(root.join("link")).unwrap(), Path::new("file"));
        assert!(!root.join("other").exists() && !root.join("backup").exists());
        assert!(!root.join("tree/a").exists());

        let mut journal = Journal::new(root.join("backup"));
        journal.remove(&root.join("tree")).unwrap();
        journal.commit();
        assert!(!root.join("tree").exists() && !root.join("backup").exists());
    }

    /// Everything under `root`, in text.
    fn picture(root: &Path) -> Vec<String> {
        let mut found = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                let what = if is_link(&path) {
                    format!("-> {}", fs::read_link(&path).unwrap().display())
                } else if path.is_dir() {
                    stack.push(path.clone());
                    "directory".to_owned()
                } else {
                    fs::read_to_string(&path).unwrap()
                };
                found.push(format!("{} {what}", path.display()));
            }
        }
        found.sort();
        found
    }

    /// A power cut may keep the journal and not the changes it announced: what is still
    /// in its place is not taken for what replaced it.
    #[test]
    fn what_was_announced_and_not_done_is_left_alone() {
        let dir = TempDir::new("brew-announced");
        let (root, operation) = (dir.path().join("prefix"), dir.path().join("operation"));
        fs::create_dir_all(root.join("tree")).unwrap();
        fs::write(root.join("tree/inside"), "kept").unwrap();
        fs::write(root.join("file"), "old").unwrap();
        std::os::unix::fs::symlink("file", root.join("link")).unwrap();
        let before = picture(&root);
        let mut journal = Journal::open(&operation, "jq").unwrap();
        let at = |name: &str| root.join(name);
        let moved = |from: PathBuf, to: &str| Undo::Move {
            before: from,
            now: operation.join(to),
        };
        let announced = [
            moved(at("file"), "aside/0"),
            Undo::Remove(at("file")),
            moved(at("tree"), "old"),
            Undo::Move {
                before: operation.join("new"),
                now: at("tree"),
            },
            Undo::Trade {
                path: at("tree"),
                aside: operation.join("new"),
                inode: inode(&at("tree")).unwrap(),
            },
            Undo::Link {
                path: at("link"),
                target: "file".into(),
            },
        ];
        journal.announce(&announced).unwrap();
        drop(journal);
        let (_, journal) = Journal::resume(&operation).unwrap().unwrap();
        let journal = journal.unwrap();
        assert_eq!(journal.done, announced);
        assert_eq!(journal.undo(), Vec::<String>::new());
        assert_eq!(picture(&root), before);
    }

    /// The process killed at any moment, while it works or while it undoes: the file
    /// of the journal cut anywhere, with the changes made up to there.
    #[test]
    fn an_interruption_at_any_moment_is_undone() {
        let dir = TempDir::new("brew-interrupted");
        let root = dir.path().join("prefix");
        let operation = dir.path().join("operation");
        let work = |stop: usize| -> Option<Journal> {
            let mut left = stop;
            let mut tick = move || {
                left = left.checked_sub(1)?;
                Some(())
            };
            let mut journal = Journal::open(&operation, "jq").unwrap();
            fs::create_dir(operation.join("new")).unwrap();
            fs::write(operation.join("new/inside"), "newer").unwrap();
            let mut go = |journal: &mut Journal| -> Option<()> {
                tick()?;
                let (new, old) = (operation.join("new"), operation.join("old"));
                journal.replace(&root.join("tree"), &new, &old).unwrap();
                tick()?;
                journal.write(&root.join("file"), b"new").unwrap();
                tick()?;
                journal.remove_links(&[root.join("link")]).unwrap();
                tick()?;
                journal.symlink(Path::new("x"), &root.join("link")).unwrap();
                tick()?;
                journal.remove(&root.join("tree")).unwrap();
                tick()?;
                journal.create_dir_all(&root.join("tree/a")).unwrap();
                tick()?;
                journal
                    .rename(&root.join("file"), &root.join("tree/a/f"))
                    .unwrap();
                tick()
            };
            go(&mut journal);
            Some(journal)
        };
        fs::create_dir_all(root.join("tree")).unwrap();
        fs::write(root.join("file"), "old").unwrap();
        fs::write(root.join("tree/inside"), "kept").unwrap();
        std::os::unix::fs::symlink("file", root.join("link")).unwrap();
        let before = picture(&root);
        for stop in 0..=8 {
            for undone in 0..12 {
                drop(work(stop));
                // Undone in part, and interrupted again.
                let (name, journal) = Journal::resume(&operation).unwrap().unwrap();
                assert_eq!(name, "jq");
                let mut journal = journal.unwrap();
                let mark = journal.mark().saturating_sub(undone);
                assert_eq!(journal.undo_to(mark), Vec::<String>::new());
                drop(journal);
                let mut file = fs::OpenOptions::new()
                    .append(true)
                    .open(operation.join(JOURNAL))
                    .unwrap();
                // A line begun and not finished.
                file.write_all(b"r/etc/pass").unwrap();
                drop(file);
                let (_, journal) = Journal::resume(&operation).unwrap().unwrap();
                assert_eq!(journal.unwrap().undo(), Vec::<String>::new());
                assert_eq!(picture(&root), before, "stopped after {stop}, {undone}");
                remove_any(&operation).unwrap();
            }
        }
        // Finished: nothing to undo.
        let mut journal = work(8).unwrap();
        journal.finish().unwrap();
        journal.commit();
        let after = picture(&root);
        let (_, journal) = Journal::resume(&operation).unwrap().unwrap();
        assert!(journal.is_none());
        assert_eq!(picture(&root), after);
        assert!(!operation.join("aside").exists());
        // Never begun.
        assert!(Journal::resume(&root).unwrap().is_none());
    }
}
