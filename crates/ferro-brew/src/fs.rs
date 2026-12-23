//! Changes to files that can be undone, and the way Homebrew reads links.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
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
    let partial = copy_beside(from, to)?;
    take_over(from, &partial, to)
}

/// Copies something next to where it goes, on another disk; whole when this returns.
fn copy_beside(from: &Path, to: &Path) -> io::Result<PathBuf> {
    let partial = beside(to, PARTIAL);
    remove_any(&partial)?;
    copy_all(from, &partial)
        .and_then(|()| ferro_platform::flush(&[&partial], &[]))
        .inspect_err(|_| drop(remove_any(&partial)))?;
    Ok(partial)
}

/// Puts a copy in its place, then removes what it is a copy of.
fn take_over(from: &Path, partial: &Path, to: &Path) -> io::Result<()> {
    let gone = beside(from, GONE);
    if let Err(error) = remove_any(&gone).and_then(|()| fs::rename(partial, to)) {
        let _ = remove_any(partial);
        return Err(error);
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

/// What tells a file or a directory from another that takes its place: its number on the
/// disk, and when it was made, as the number is given again. It keeps both when it moves.
/// Empty: it is not known.
type Mark = String;

fn mark(path: &Path) -> Mark {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = path.symlink_metadata() else {
        return Mark::new();
    };
    let since = |time: std::time::SystemTime| {
        let since = time.duration_since(std::time::UNIX_EPOCH);
        since.map_or(0, |since| since.as_nanos())
    };
    // Not every disk knows.
    match meta.created() {
        Ok(made) => format!("{}.{}", meta.ino(), since(made)),
        Err(_) => meta.ino().to_string(),
    }
}

/// Whether what is at `path` is known to be what `known` says.
fn is_that(path: &Path, known: &Mark) -> bool {
    !known.is_empty() && mark(path) == *known
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Undo {
    /// Something that was not there, made by others than the journal. After an
    /// interruption, what it is then, if it is what was made.
    Remove { path: PathBuf, made: Option<Mark> },
    /// A directory that was not there: removed if it is empty again.
    RemoveDir(PathBuf),
    /// A link that was not there: removed if it still leads to `target`.
    Unlink { path: PathBuf, target: PathBuf },
    /// A link that was there.
    Link { path: PathBuf, target: PathBuf },
    /// Something moved: `now` goes back to `before`. `was`: what was moved. `is`: what
    /// is at `now`, a copy on another disk.
    Move {
        before: PathBuf,
        now: PathBuf,
        was: Mark,
        is: Mark,
    },
    /// An empty directory that was there.
    Dir { path: PathBuf, mode: u32 },
    /// What was at `path` traded places with `is`, which was at `aside`.
    Trade {
        path: PathBuf,
        aside: PathBuf,
        was: Mark,
        is: Mark,
    },
}

impl Undo {
    /// As it is written in the file of the journal: a letter, then paths and marks, each
    /// ended by a NUL, which none of them holds.
    fn encode(&self) -> Vec<u8> {
        let number;
        let (letter, fields): (u8, &[&Path]) = match self {
            Undo::Remove { path, made: None } => (b'r', &[path]),
            Undo::Remove {
                path,
                made: Some(made),
            } => (b'R', &[path, Path::new(made)]),
            Undo::RemoveDir(path) => (b'd', &[path]),
            Undo::Unlink { path, target } => (b'u', &[path, target]),
            Undo::Link { path, target } => (b'l', &[path, target]),
            Undo::Move {
                before,
                now,
                was,
                is,
            } => (b'M', &[before, now, Path::new(was), Path::new(is)]),
            Undo::Dir { path, mode: bits } => {
                number = bits.to_string();
                (b'e', &[path, Path::new(&number)])
            }
            Undo::Trade {
                path,
                aside,
                was,
                is,
            } => (b'T', &[path, aside, Path::new(was), Path::new(is)]),
        };
        let mut line = vec![letter];
        for field in fields {
            line.extend_from_slice(field.as_os_str().as_bytes());
            line.push(0);
        }
        line
    }
}

/// What was done to the prefix, to undo it in reverse if the rest fails. What it
/// replaces is kept aside until [`Journal::commit`].
///
/// Made by [`Journal::open`], it is also in a file, each change written before it is
/// made: after an interruption, [`Journal::resume`] undoes it all the same. Others may
/// have changed the same places meanwhile (Homebrew, the user): then only what is known
/// to be of the operation is undone. What they put there stays, and what was there first
/// stays aside, for the user.
///
/// The machine itself may stop. What takes something away is on the disk before it is
/// done; what only adds a link is not, one by one that would take longer than the rest:
/// such a link would be left leading nowhere, and [`crate::link::sweep_lost`] removes it.
#[derive(Debug)]
pub struct Journal {
    /// The package it is about.
    name: String,
    /// What is replaced.
    backup: PathBuf,
    next: usize,
    done: Vec<Undo>,
    file: Option<fs::File>,
    /// Of the file.
    length: u64,
    /// Whether it is what an interruption left.
    resumed: bool,
    /// Where something was put, undone or not, or was to be linked: links of the
    /// operation may still lead there.
    placed: BTreeSet<PathBuf>,
    /// When the interruption was, at the latest.
    since: Duration,
    /// What was left as others had made it.
    notes: Vec<String>,
}

/// What [`Journal::undo_left`] could do.
#[derive(Debug, Default)]
pub(crate) struct Undone {
    /// What failed, still in the journal: to be tried again.
    pub problems: Vec<String>,
    pub notes: Vec<String>,
    /// Where something was put, and may not be any more.
    pub placed: BTreeSet<PathBuf>,
    /// A directory of what could not go back to its place, and may be the only copy.
    pub kept: Option<PathBuf>,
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
const PLACED: u8 = b'p';
const SINCE: u8 = b's';

/// What changed this long after the last line of the journal is of someone else. The
/// lines that only add a link may be lost, and may have been written for a while.
const AFTER: Duration = Duration::from_secs(60);

impl Journal {
    /// `backup`: a directory of its own, on the same disk as the prefix. Made when it
    /// is needed.
    pub fn new(backup: PathBuf) -> Journal {
        Journal {
            name: String::new(),
            backup,
            next: 0,
            done: Vec::new(),
            file: None,
            length: 0,
            resumed: false,
            placed: BTreeSet::new(),
            since: Duration::MAX,
            notes: Vec::new(),
        }
    }

    /// The journal of an operation on the package `name`, in `directory`, which is its
    /// own.
    pub fn open(directory: &Path, name: &str) -> Result<Journal, BrewError> {
        fs::create_dir_all(directory).map_err(failed("create", directory))?;
        let path = directory.join(JOURNAL);
        let mut journal = Journal {
            name: name.to_owned(),
            file: Some(fs::File::create_new(&path).map_err(failed("write", &path))?),
            ..Journal::new(directory.join("aside"))
        };
        let header = journal.header();
        journal.note(&header).map_err(failed("write", &path))?;
        Ok(journal)
    }

    fn header(&self) -> Vec<u8> {
        let mut bytes = self.name.as_bytes().to_vec();
        bytes.push(0);
        bytes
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
        // Last, or else it could not be finished, and was undone.
        if bytes.len() > at && bytes.last() == Some(&FINISHED) {
            return Ok(Some((name, None)));
        }
        let mut journal = Journal::new(directory.join("aside"));
        journal.name.clone_from(&name);
        journal.since = written(&path).saturating_add(AFTER);
        let since = journal.since;
        // What is written without a mark, by an older FERRO among others.
        let ours = |path: &Path| match path.starts_with(directory) || changed(path) <= since {
            true => mark(path),
            false => Mark::new(),
        };
        let (mut again, mut dated) = (false, false);
        let mut whole = at;
        while let Some(letter) = bytes.get(at) {
            at += 1;
            let text = |field: PathBuf| field.to_string_lossy().into_owned();
            let mut step = || {
                Some(match letter {
                    b'r' => {
                        let path = field(&mut at)?;
                        let made = Some(ours(&path));
                        Undo::Remove { path, made }
                    }
                    b'R' => Undo::Remove {
                        path: field(&mut at)?,
                        made: Some(text(field(&mut at)?)),
                    },
                    b'd' => Undo::RemoveDir(field(&mut at)?),
                    b'u' => Undo::Unlink {
                        path: field(&mut at)?,
                        target: field(&mut at)?,
                    },
                    b'l' => Undo::Link {
                        path: field(&mut at)?,
                        target: field(&mut at)?,
                    },
                    b'm' => {
                        let (before, now) = (field(&mut at)?, field(&mut at)?);
                        // Not moved, if it is not there.
                        let was = match present(&now) {
                            true => Mark::new(),
                            false => mark(&before),
                        };
                        let is = ours(&now);
                        Undo::Move {
                            before,
                            now,
                            was,
                            is,
                        }
                    }
                    b'M' => Undo::Move {
                        before: field(&mut at)?,
                        now: field(&mut at)?,
                        was: text(field(&mut at)?),
                        is: text(field(&mut at)?),
                    },
                    b'e' => Undo::Dir {
                        path: field(&mut at)?,
                        mode: field(&mut at)?.to_str()?.parse().ok()?,
                    },
                    b't' => {
                        let (path, aside) = (field(&mut at)?, field(&mut at)?);
                        let number = format!("{}.", field(&mut at)?.to_str()?);
                        let is_it = |path: &Path| format!("{}.", mark(path)).starts_with(&number);
                        let (was, is) = match (is_it(&aside), is_it(&path)) {
                            (true, _) => (mark(&aside), ours(&path)),
                            (_, true) => (mark(&path), mark(&aside)),
                            _ => (Mark::new(), Mark::new()),
                        };
                        Undo::Trade {
                            path,
                            aside,
                            was,
                            is,
                        }
                    }
                    b'T' => Undo::Trade {
                        path: field(&mut at)?,
                        aside: field(&mut at)?,
                        was: text(field(&mut at)?),
                        is: text(field(&mut at)?),
                    },
                    _ => return None,
                })
            };
            match *letter {
                FINISHED => {}
                UNDONE => drop(journal.done.pop()),
                PLACED => match field(&mut at) {
                    Some(path) => drop(journal.placed.insert(path)),
                    None => break,
                },
                SINCE => {
                    let seconds = field(&mut at).and_then(|f| f.to_str()?.parse().ok());
                    let Some(seconds) = seconds else { break };
                    journal.since = Duration::from_secs(seconds);
                    dated = true;
                }
                0 | b'r' | b'R' | b'd' | b'u' | b'l' | b'm' | b'M' | b'e' | b't' | b'T' => {
                    let Some(step) = step() else { break };
                    again |= matches!(letter, b'r' | b'm' | b't');
                    journal.put(step);
                }
                // Of a newer FERRO, or damaged: not to be guessed about.
                _ => {
                    let odd = io::Error::new(io::ErrorKind::InvalidData, "it cannot be read");
                    return Err(failed("read", &path)(odd));
                }
            }
            whole = at;
        }
        journal.next = journal.done.len();
        journal.resumed = true;
        let reopen = || {
            let file = fs::OpenOptions::new().append(true).open(&path)?;
            file.set_len(whole as u64)?;
            Ok(file)
        };
        journal.file = Some(reopen().map_err(failed("write", &path))?);
        journal.length = whole as u64;
        // What was found out now is not later.
        if again || !dated {
            journal.rewrite().map_err(failed("write", &path))?;
        }
        Ok(Some((name, Some(journal))))
    }

    /// Writes the journal again, with what is left to undo.
    fn rewrite(&mut self) -> io::Result<()> {
        if self.file.is_none() {
            return Ok(());
        }
        let path = self.directory().join(JOURNAL);
        let aside = path.with_extension("new");
        let mut bytes = self.header();
        if self.resumed {
            bytes.push(SINCE);
            bytes.extend_from_slice(self.since.as_secs().to_string().as_bytes());
            bytes.push(0);
        }
        for path in &self.placed {
            bytes.push(PLACED);
            bytes.extend_from_slice(path.as_os_str().as_bytes());
            bytes.push(0);
        }
        bytes.extend(self.done.iter().flat_map(Undo::encode));
        ferro_platform::write_flushed(&aside, &bytes)?;
        fs::rename(&aside, &path)?;
        self.file = Some(fs::OpenOptions::new().append(true).open(&path)?);
        self.length = bytes.len() as u64;
        ferro_platform::flush_alone([self.directory()])
    }

    /// Says that links are going to lead into `place`: to call before the first change
    /// that takes something away, which has it written to the disk.
    pub fn linking(&mut self, place: &Path) -> io::Result<()> {
        let mut line = vec![PLACED];
        line.extend_from_slice(place.as_os_str().as_bytes());
        line.push(0);
        self.note(&line)?;
        self.placed.insert(place.to_path_buf());
        Ok(())
    }

    /// Takes note of a change.
    fn put(&mut self, undo: Undo) {
        if let Undo::Move { now: path, .. } | Undo::Trade { path, .. } = &undo
            && !path.starts_with(self.directory())
        {
            self.placed.insert(path.clone());
        }
        self.done.push(undo);
    }

    /// Writes a line whole, or nothing.
    fn note(&mut self, line: &[u8]) -> io::Result<()> {
        let Some(file) = &mut self.file else {
            return Ok(());
        };
        file.write_all(line).inspect_err(|_| {
            let _ = file.set_len(self.length);
        })?;
        self.length += line.len() as u64;
        Ok(())
    }

    /// Writes changes about to be made. One that would take something away, or be taken
    /// for a file of the user, must be known even after a power cut.
    fn announce(&mut self, changes: &[Undo]) -> io::Result<()> {
        let lines: Vec<u8> = changes.iter().flat_map(Undo::encode).collect();
        let before = self.length;
        self.note(&lines)?;
        let matters = |undo: &Undo| {
            matches!(
                undo,
                Undo::Move { .. } | Undo::Trade { .. } | Undo::Link { .. } | Undo::Remove { .. }
            )
        };
        if let Some(file) = &self.file
            && changes.iter().any(matters)
        {
            // Not to be made: not to be undone.
            ferro_platform::flush_file(file).inspect_err(|_| {
                let _ = file.set_len(before);
                self.length = before;
            })?;
        }
        Ok(())
    }

    /// Makes a change that `undo` undoes, once it is written that it is about to be.
    fn change(&mut self, undo: Undo, change: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        #[cfg(test)]
        interruption::point();
        self.announce(std::slice::from_ref(&undo))?;
        change().inspect_err(|_| {
            let _ = self.note(&[UNDONE]);
        })?;
        self.put(undo);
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
        let kept = self.free(&self.backup.clone());
        self.rename(path, &kept)
    }

    /// A name that nothing has in `directory`.
    fn free(&mut self, directory: &Path) -> PathBuf {
        loop {
            let name = directory.join(self.next.to_string());
            self.next += 1;
            if !present(&name) {
                return name;
            }
        }
    }

    /// Where files are made before they are put in their place.
    fn made(&self) -> PathBuf {
        self.backup.with_extension("made")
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
        let undo = |is: Mark| Undo::Move {
            before: from.to_path_buf(),
            now: to.to_path_buf(),
            was: mark(from),
            is,
        };
        match self.change(undo(mark(from)), || fs::rename(from, to)) {
            Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {}
            result => return result,
        }
        // What the copy is known by is only known once it is made.
        self.change(undo(Mark::new()), || Ok(()))?;
        let partial = copy_beside(from, to).inspect_err(|_| {
            self.done.pop();
            let _ = self.note(&[UNDONE]);
        })?;
        self.change(undo(mark(&partial)), || take_over(from, &partial, to))
    }

    /// Puts `new`, from the same disk, in place of what is at `path`, which goes to
    /// `aside`. In one step where the disk can: at any moment, one of them is there.
    pub fn replace(&mut self, path: &Path, new: &Path, aside: &Path) -> io::Result<()> {
        if present(path) {
            let undo = Undo::Trade {
                path: path.to_path_buf(),
                aside: new.to_path_buf(),
                was: mark(path),
                is: mark(new),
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
        self.make(path, |new| {
            fs::write(new, content)?;
            match mode {
                Some(mode) => fs::set_permissions(new, fs::Permissions::from_mode(mode)),
                None => Ok(()),
            }
        })
    }

    /// Puts at `path` the file that `make` makes elsewhere, whole at any moment; the one
    /// it replaces is kept until the end.
    pub fn make(
        &mut self,
        path: &Path,
        make: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        let made = self.made();
        fs::create_dir_all(&made)?;
        let new = self.free(&made);
        let result = make(&new)
            .and_then(|()| self.remove(path))
            .and_then(|()| self.rename(&new, path));
        if result.is_err() {
            let _ = remove_any(&new);
        }
        result
    }

    /// Something about to be made by other means at `path`, to remove if undone.
    pub fn created(&mut self, path: &Path) {
        let undo = Undo::Remove {
            path: path.to_path_buf(),
            made: None,
        };
        // Not written: it would only stay after an interruption.
        let _ = self.announce(std::slice::from_ref(&undo));
        self.put(undo);
    }

    /// Whether what is at `path` is what was there first, although it is written that it
    /// was moved away: it is known, or it is nowhere it would have gone. It came back
    /// already, or a power cut kept the journal and not the move.
    fn never_left(&self, path: &Path) -> bool {
        let mut taken: Vec<&Path> = Vec::new();
        for undo in &self.done {
            match undo {
                Undo::Trade { path: of, was, .. } if of == path && is_that(path, was) => {
                    return self.resumed;
                }
                Undo::Move {
                    before, now, was, ..
                } if before == path || taken.contains(&before.as_path()) => {
                    if is_that(path, was) {
                        return self.resumed;
                    }
                    taken.push(now);
                }
                _ => {}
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
                Undo::Remove { path, .. } => places.whole.push(path.clone()),
                Undo::Move { before, now, .. } => {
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
    pub fn undo(self) -> Vec<String> {
        let mut undone = self.undo_left();
        if let Some(kept) = undone.kept {
            undone.problems.append(&mut undone.notes);
            let still = format!("what was there before is still in {}", kept.display());
            undone.problems.push(still);
        }
        undone.problems
    }

    /// The same, for what an interruption left.
    pub(crate) fn undo_left(mut self) -> Undone {
        let places = self.places();
        let problems = self.undo_to(0);
        // Before the journal goes away.
        if self.file.is_some()
            && let Err(error) = places.flush()
        {
            tracing::warn!("what was undone may not survive a power cut: {error}");
        }
        if problems.is_empty() {
            let _ = remove_any(&self.made());
            let _ = fs::remove_dir(&self.backup);
        }
        Undone {
            problems,
            notes: self.notes,
            placed: self.placed,
            // Nothing is there once everything is back.
            kept: present(&self.backup).then_some(self.backup),
        }
    }

    /// Undoes what was done since `mark`, and goes on from there. What fails stays to be
    /// undone.
    pub fn undo_to(&mut self, mark: usize) -> Vec<String> {
        let foreign = self.foreign();
        let (mut problems, mut left) = (Vec::new(), Vec::new());
        while self.done.len() > mark {
            let Some(step) = self.done.pop() else { break };
            #[cfg(test)]
            interruption::point();
            match self.undo_one(&step, &foreign) {
                // The last ones first, in the file too: not once one stays.
                Ok(()) if left.is_empty() => drop(self.note(&[UNDONE])),
                Ok(()) => {}
                Err((path, error)) => {
                    problems.push(format!("{}: {error}", path.display()));
                    left.push(step);
                }
            }
        }
        if !left.is_empty() {
            self.done.extend(left.into_iter().rev());
            // If it cannot be: what is undone already may be undone again.
            if let Err(error) = self.rewrite() {
                tracing::warn!("the journal could not be written: {error}");
            }
        }
        problems
    }

    /// Where someone else put something since the interruption.
    fn foreign(&self) -> Vec<PathBuf> {
        if !self.resumed {
            return Vec::new();
        }
        let mut marks: Vec<&Mark> = Vec::new();
        let mut unknown: Vec<&Path> = Vec::new();
        for undo in &self.done {
            match undo {
                Undo::Move { was, is, .. } | Undo::Trade { was, is, .. } => {
                    marks.extend([was, is].into_iter().filter(|mark| !mark.is_empty()));
                }
                Undo::Remove { path, .. } | Undo::RemoveDir(path) => unknown.push(path),
                Undo::Unlink { path, target }
                    if fs::read_link(path).ok().as_ref() == Some(target) =>
                {
                    unknown.push(path);
                }
                _ => {}
            }
        }
        let mut foreign: Vec<PathBuf> = Vec::new();
        for undo in &self.done {
            let places = match undo {
                Undo::Move { before, now, .. } => vec![before, now],
                Undo::Trade { path, .. } => vec![path],
                _ => continue,
            };
            for path in places {
                if !path.starts_with(self.directory())
                    && !unknown.contains(&path.as_path())
                    && present(path)
                    && !marks.contains(&&mark(path))
                {
                    foreign.push(path.clone());
                }
            }
        }
        foreign
    }

    /// Moves something aside, for the user.
    fn set_aside(&mut self, path: &Path) -> io::Result<()> {
        if path.starts_with(&self.backup) {
            return Ok(());
        }
        fs::create_dir_all(&self.backup)?;
        let kept = self.free(&self.backup.clone());
        move_any(path, &kept)
    }

    /// Undoes a change, which may not have been made or may be undone already.
    fn undo_one<'a>(
        &mut self,
        step: &'a Undo,
        foreign: &[PathBuf],
    ) -> Result<(), (&'a Path, io::Error)> {
        let parent = |path: &Path| path.parent().map_or(Ok(()), fs::create_dir_all);
        let into_foreign = |link: &Path| {
            let target = resolved(link);
            foreign.iter().any(|path| target.starts_with(path))
        };
        let (path, result) = match step {
            Undo::Remove { path, made } => {
                let mut restore = || {
                    if !present(path) || self.never_left(path) {
                        return Ok(());
                    }
                    if self.resumed && !made.as_ref().is_some_and(|made| is_that(path, made)) {
                        self.notes.push(format!(
                            "{} may be of the interrupted operation or not",
                            path.display()
                        ));
                        return self.set_aside(path);
                    }
                    remove_any(path)
                };
                (path, restore())
            }
            Undo::RemoveDir(path) => {
                let _ = fs::remove_dir(path);
                (path, Ok(()))
            }
            Undo::Unlink { path, target } => {
                let ours = fs::read_link(path).is_ok_and(|now| now == *target);
                let later = self.resumed && changed(path) > self.since;
                let remove = ours && !later && !into_foreign(path);
                (
                    path,
                    if remove {
                        fs::remove_file(path)
                    } else {
                        Ok(())
                    },
                )
            }
            Undo::Link { path, target } => {
                let restore = || {
                    parent(path)?;
                    if is_link(path) {
                        let ours = || {
                            let now = resolved(path);
                            changed(path) <= self.since
                                && !into_foreign(path)
                                && self.placed.iter().any(|place| now.starts_with(place))
                        };
                        if self.resumed && path.exists() && !ours() {
                            return Ok(());
                        }
                        fs::remove_file(path)?;
                    } else if present(path) {
                        if self.resumed {
                            return Ok(());
                        }
                        remove_any(path)?;
                    }
                    std::os::unix::fs::symlink(target, path)?;
                    // Whoever put a package there made the links it wants.
                    let now = resolved(path);
                    let beside = |place: &PathBuf| {
                        self.placed.contains(place)
                            && place.parent().is_some_and(|rack| now.starts_with(rack))
                    };
                    if into_foreign(path) || foreign.iter().any(beside) {
                        fs::remove_file(path)?;
                    }
                    Ok(())
                };
                (path, restore())
            }
            Undo::Dir { path, mode } => {
                use std::os::unix::fs::PermissionsExt;
                let restore = || {
                    if present(path) {
                        return Ok(());
                    }
                    fs::create_dir_all(path)?;
                    fs::set_permissions(path, fs::Permissions::from_mode(*mode))
                };
                (path, restore())
            }
            Undo::Trade {
                path,
                aside,
                was,
                is,
            } => {
                let mut restore = || {
                    if !is_that(aside, was) {
                        // Not traded, or not any more. If it is not known, it is kept.
                        let known = is_that(path, was) || is_that(aside, is) || !present(aside);
                        return if known {
                            Ok(())
                        } else {
                            self.conflict(path, aside)
                        };
                    }
                    if !present(path) {
                        parent(path)?;
                        return fs::rename(aside, path);
                    }
                    if self.resumed && !is_that(path, is) {
                        return self.conflict(path, aside);
                    }
                    ferro_platform::exchange(aside, path)
                };
                (path, restore())
            }
            Undo::Move {
                before,
                now,
                was,
                is,
            } => (before, self.move_back(before, now, was, is)),
        };
        result.map_err(|error| (path.as_path(), error))
    }

    /// Something else is at `path`: what was there first is kept for the user.
    fn conflict(&mut self, path: &Path, first: &Path) -> io::Result<()> {
        self.set_aside(first)?;
        self.notes.push(format!(
            "{} was put there after the interruption: it stays",
            path.display()
        ));
        Ok(())
    }

    fn move_back(&mut self, before: &Path, now: &Path, was: &Mark, is: &Mark) -> io::Result<()> {
        // An interrupted move to another disk may have left them. The rest does not
        // depend on it.
        let gone = beside(before, GONE);
        if !present(before) && !present(now) && present(&gone) {
            fs::rename(&gone, before)?;
        }
        for path in [now, before] {
            let _ = remove_any(&beside(path, PARTIAL));
            let _ = remove_any(&beside(path, GONE));
        }
        if !present(now) {
            return Ok(());
        }
        if self.never_left(now) {
            return Ok(());
        }
        if self.resumed && !is_that(now, is) {
            self.notes.push(format!(
                "{} was put there after the interruption: it stays",
                now.display()
            ));
            return Ok(());
        }
        // Made to be put there, or not moved after all: a copy on another disk.
        if before.starts_with(self.made()) || is_that(before, was) {
            return remove_any(now);
        }
        // Empty again, it is of no use.
        let _ = fs::remove_dir(before);
        if present(before) {
            if self.resumed {
                return self.conflict(before, now);
            }
            // Made since by a program of the operation.
            remove_any(before)?;
        }
        before.parent().map_or(Ok(()), fs::create_dir_all)?;
        move_any(now, before)
    }

    /// It is done for good, but for what is left to do outside of the journal: an
    /// interruption does not undo it any more. It is all on the disk first: if that
    /// fails, it is still to be undone.
    pub(crate) fn finish(&mut self) -> io::Result<()> {
        if self.file.is_none() {
            return Ok(());
        }
        self.places().flush()?;
        let before = self.length;
        self.note(&[FINISHED])?;
        let path = self.directory().join(JOURNAL);
        let Some(file) = self.file.take() else {
            return Ok(());
        };
        let Err(error) = ferro_platform::flush_file(&file) else {
            return Ok(());
        };
        // Undone or finished, not both: it is only undone if that word is taken back.
        let back = file.set_len(before);
        if back
            .and_then(|()| ferro_platform::flush_file(&file))
            .is_ok()
        {
            self.file = Some(file);
            self.length = before;
            return Err(error);
        }
        // Without its journal, it is finished too.
        let gone =
            fs::remove_file(&path).and_then(|()| ferro_platform::flush_alone([self.directory()]));
        if let Err(error) = gone {
            tracing::warn!("what was done may not survive a power cut: {error}");
        }
        Ok(())
    }

    /// What was replaced goes away, once [`Journal::finish`] said that it can.
    pub fn commit(self) {
        debug_assert!(self.file.is_none(), "not finished");
        let _ = remove_any(&self.made());
        let _ = remove_any(&self.backup);
    }
}

/// When a file was written last.
fn written(path: &Path) -> Duration {
    let time = path.symlink_metadata().and_then(|meta| meta.modified());
    time.ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .unwrap_or_default()
}

/// When a file or a directory changed last: what it holds, its name, its place.
fn changed(path: &Path) -> Duration {
    use std::os::unix::fs::MetadataExt;
    let meta = path.symlink_metadata();
    let time = meta.map(|meta| (meta.ctime(), meta.ctime_nsec()));
    let (seconds, nanos) = time.unwrap_or_default();
    Duration::new(
        u64::try_from(seconds).unwrap_or(0),
        u32::try_from(nanos).unwrap_or(0),
    )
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
        let at = |name: &str| root.join(name);
        let moved = |from: PathBuf, to: PathBuf| Undo::Move {
            was: mark(&from),
            is: mark(&from),
            before: from,
            now: to,
        };
        let announced = [
            moved(at("file"), operation.join("aside/0")),
            Undo::Remove {
                path: at("file"),
                made: None,
            },
            moved(at("tree"), operation.join("old")),
            moved(operation.join("new"), at("tree")),
            Undo::Trade {
                path: at("tree"),
                aside: operation.join("new"),
                was: mark(&at("tree")),
                is: Mark::new(),
            },
            Undo::Link {
                path: at("link"),
                target: "file".into(),
            },
        ];
        // As an older FERRO wrote them, without the marks.
        let number = mark(&at("tree")).split('.').next().unwrap().to_owned();
        let older: [&[&Path]; 6] = [
            &[Path::new("m"), &at("file"), &operation.join("aside/0")],
            &[Path::new("r"), &at("file")],
            &[Path::new("m"), &at("tree"), &operation.join("old")],
            &[Path::new("m"), &operation.join("new"), &at("tree")],
            &[
                Path::new("t"),
                &at("tree"),
                &operation.join("new"),
                Path::new(&number),
            ],
            &[Path::new("l"), &at("link"), Path::new("file")],
        ];
        let older = older.iter().flat_map(|fields| {
            let mut line = fields[0].as_os_str().as_bytes().to_vec();
            for field in &fields[1..] {
                line.extend_from_slice(field.as_os_str().as_bytes());
                line.push(0);
            }
            line
        });
        for lines in [
            announced.iter().flat_map(Undo::encode).collect::<Vec<u8>>(),
            older.collect(),
        ] {
            let mut journal = Journal::open(&operation, "jq").unwrap();
            journal.note(&lines).unwrap();
            drop(journal);
            // Read twice, as when the undoing is interrupted too.
            drop(Journal::resume(&operation).unwrap().unwrap());
            let (_, journal) = Journal::resume(&operation).unwrap().unwrap();
            let undone = journal.unwrap().undo_left();
            assert_eq!(undone.problems, Vec::<String>::new());
            assert_eq!(undone.notes, Vec::<String>::new());
            assert_eq!(undone.kept, None);
            assert_eq!(picture(&root), before);
            fs::remove_dir_all(&operation).unwrap();
        }
    }

    /// What someone else put there after the interruption stays, and so does what was
    /// there first, aside.
    #[test]
    fn what_others_put_there_meanwhile_is_not_undone() {
        for older in [false, true] {
            let dir = TempDir::new("brew-foreign");
            let (root, operation) = (dir.path().join("prefix"), dir.path().join("operation"));
            let at = |name: &str| root.join(name);
            for name in ["jq/1.0", "jq/1.1", "fd/1.0"] {
                fs::create_dir_all(at("Cellar").join(name)).unwrap();
                fs::write(at("Cellar").join(name).join("mine"), "first").unwrap();
            }
            fs::create_dir(at("bin")).unwrap();
            let link = |target: &str, name: &str| {
                let _ = fs::remove_file(at(name));
                std::os::unix::fs::symlink(target, at(name)).unwrap();
            };
            link("../Cellar/jq/1.0/mine", "bin/jq");
            link("../Cellar/jq/1.0/mine", "bin/jq-old");
            let mut journal = Journal::open(&operation, "jq").unwrap();
            fs::create_dir_all(operation.join("new/jq")).unwrap();
            fs::create_dir_all(operation.join("new/bat")).unwrap();
            journal.remove(&at("bin/jq")).unwrap();
            journal.remove(&at("bin/jq-old")).unwrap();
            let (new, old) = (operation.join("new/jq"), operation.join("old"));
            journal.replace(&at("Cellar/jq/1.1"), &new, &old).unwrap();
            journal
                .symlink(Path::new("../Cellar/jq/1.1/mine"), &at("bin/jq"))
                .unwrap();
            journal.remove(&at("Cellar/fd/1.0")).unwrap();
            let bat = operation.join("new/bat");
            journal.rename(&bat, &at("Cellar/bat")).unwrap();
            let done = std::mem::take(&mut journal.done);
            drop(journal);
            if older {
                let mut bytes = b"jq\0".to_vec();
                for step in done {
                    let mut line = step.encode();
                    let marks = match line[0] {
                        b'M' | b'T' => 2,
                        _ => 0,
                    };
                    line[0] = line[0].to_ascii_lowercase();
                    for _ in 0..marks {
                        line.pop();
                        line.truncate(line.iter().rposition(|b| *b == 0).unwrap() + 1);
                    }
                    if let Undo::Trade { was, .. } = &step {
                        line.extend_from_slice(was.split('.').next().unwrap().as_bytes());
                        line.push(0);
                    }
                    bytes.extend(line);
                }
                fs::write(operation.join(JOURNAL), bytes).unwrap();
                // Without marks, only the time tells: what comes is later.
                let before = std::time::SystemTime::now() - AFTER * 2;
                let file = fs::OpenOptions::new()
                    .append(true)
                    .open(operation.join(JOURNAL));
                file.unwrap().set_modified(before).unwrap();
            }
            // Homebrew: the same versions, with its own links to them.
            for name in ["jq/1.1", "fd/1.0", "bat"] {
                fs::remove_dir_all(at("Cellar").join(name)).ok();
                fs::create_dir_all(at("Cellar").join(name)).unwrap();
                fs::write(at("Cellar").join(name).join("mine"), "Homebrew").unwrap();
            }
            link("../Cellar/jq/1.1/mine", "bin/jq");
            link("../Cellar/jq/1.1/mine", "bin/other");
            let after = picture(&root);
            // Read again, as when the undoing is interrupted.
            drop(Journal::resume(&operation).unwrap().unwrap());
            let (_, journal) = Journal::resume(&operation).unwrap().unwrap();
            let undone = journal.unwrap().undo_left();
            assert_eq!(undone.problems, Vec::<String>::new());
            assert_eq!(picture(&root), after, "older: {older}");
            assert_eq!(undone.notes.len(), 3, "{:?}", undone.notes);
            let kept = picture(&undone.kept.unwrap());
            let first = kept.iter().filter(|line| line.ends_with("mine first"));
            assert_eq!(first.count(), 2, "{kept:?}");
        }
    }

    /// The line that says a link was made may be lost, not the link: where links were to
    /// lead is known. One made much later is of someone else.
    #[test]
    fn a_link_whose_line_is_lost_is_undone() {
        for later in [false, true] {
            let dir = TempDir::new("brew-lost-line");
            let (root, operation) = (dir.path().join("prefix"), dir.path().join("operation"));
            for version in ["1.0", "1.1"] {
                fs::create_dir_all(root.join("jq").join(version)).unwrap();
            }
            let link = root.join("link");
            std::os::unix::fs::symlink("jq/1.0", &link).unwrap();
            let mut journal = Journal::open(&operation, "jq").unwrap();
            journal.linking(&root.join("jq/1.1")).unwrap();
            journal.remove(&link).unwrap();
            if later {
                let before = std::time::SystemTime::now() - AFTER * 2;
                journal.file.as_ref().unwrap().set_modified(before).unwrap();
            }
            drop(journal);
            std::os::unix::fs::symlink("jq/1.1", &link).unwrap();
            for _ in 0..2 {
                let (_, journal) = Journal::resume(&operation).unwrap().unwrap();
                assert_eq!(journal.unwrap().undo(), Vec::<String>::new());
                let leads = fs::read_link(&link).unwrap();
                assert_eq!(leads.ends_with("1.1"), later, "{}", leads.display());
            }
        }
    }

    /// What could not be undone is still in the journal, and what was replaced aside.
    #[test]
    fn what_fails_is_tried_again() {
        let dir = TempDir::new("brew-again");
        let (root, operation) = (dir.path().join("prefix"), dir.path().join("operation"));
        fs::create_dir_all(root.join("tree")).unwrap();
        fs::write(root.join("tree/inside"), "kept").unwrap();
        fs::write(root.join("file"), "old").unwrap();
        let before = picture(&root);
        let mut journal = Journal::open(&operation, "jq").unwrap();
        journal.write(&root.join("file"), b"new").unwrap();
        journal.remove(&root.join("tree/inside")).unwrap();
        journal.write(&root.join("other"), b"new").unwrap();
        // A file where its directory was.
        fs::remove_dir(root.join("tree")).unwrap();
        fs::write(root.join("tree"), "").unwrap();
        let problems = journal.undo();
        assert!(problems[0].contains("tree"), "{problems:?}");
        assert_eq!(fs::read_to_string(root.join("file")).unwrap(), "old");
        for repaired in [false, true] {
            if repaired {
                fs::remove_file(root.join("tree")).unwrap();
            }
            let (_, journal) = Journal::resume(&operation).unwrap().unwrap();
            let undone = journal.unwrap().undo_left();
            assert_eq!(undone.problems.is_empty(), repaired);
            assert_eq!(undone.kept.is_none(), repaired);
        }
        assert_eq!(picture(&root), before);
    }

    /// Finished is the last word, or it is not: a journal that went on was undone.
    #[test]
    fn what_was_undone_after_the_last_word_is_not_finished() {
        let dir = TempDir::new("brew-last-word");
        let operation = dir.path().join("operation");
        let file = dir.path().join("file");
        fs::write(&file, "old").unwrap();
        let mut journal = Journal::open(&operation, "jq").unwrap();
        journal.write(&file, b"new").unwrap();
        journal.create_dir_all(&dir.path().join("made")).unwrap();
        let steps = journal.done.len();
        drop(journal);
        let path = operation.join(JOURNAL);
        let whole = fs::read(&path).unwrap();
        fs::write(&path, [&whole[..], b"!"].concat()).unwrap();
        assert!(Journal::resume(&operation).unwrap().unwrap().1.is_none());
        // It could not be written to the disk, and the undoing had begun.
        fs::write(&path, [&whole[..], b"!-"].concat()).unwrap();
        let journal = Journal::resume(&operation).unwrap().unwrap().1.unwrap();
        assert_eq!(journal.done.len(), steps - 1);
        assert_eq!(journal.undo(), Vec::<String>::new());
        assert_eq!(fs::read_to_string(&file).unwrap(), "old");
        // What cannot be read is not guessed about.
        fs::write(&path, [&whole[..], b"?"].concat()).unwrap();
        assert!(Journal::resume(&operation).is_err());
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
