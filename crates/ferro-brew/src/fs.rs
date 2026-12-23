//! Changes to files that can be undone, and the way Homebrew reads links.

use std::ffi::OsString;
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

/// Writes a file in one step, with the mode it had.
pub fn write_atomically(path: &Path, content: &[u8]) -> Result<(), BrewError> {
    let mut name = path.file_name().map(OsString::from).unwrap_or_default();
    name.push(format!(".ferro-{}", std::process::id()));
    let aside = path.with_file_name(name);
    let write = || -> io::Result<()> {
        fs::write(&aside, content)?;
        if let Ok(meta) = fs::metadata(path) {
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

#[derive(Debug)]
enum Undo {
    /// A file or a link that was not there.
    Remove(PathBuf),
    /// A directory that was not there: removed if it is empty again.
    RemoveDir(PathBuf),
    /// A link that was there.
    Link { path: PathBuf, target: PathBuf },
    /// Something moved: `now` goes back to `before`.
    Move { before: PathBuf, now: PathBuf },
}

/// What was done to the prefix, to undo it in reverse if the rest fails. What it
/// replaces is kept in `backup` until [`Journal::commit`].
#[derive(Debug)]
pub struct Journal {
    backup: PathBuf,
    next: usize,
    done: Vec<Undo>,
}

impl Journal {
    /// `backup`: a directory of its own, on the same disk as the prefix. Made when it
    /// is needed.
    pub fn new(backup: PathBuf) -> Journal {
        Journal {
            backup,
            next: 0,
            done: Vec::new(),
        }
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
            match fs::create_dir(&dir) {
                Ok(()) => self.done.push(Undo::RemoveDir(dir)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Creates a link holding exactly `target`; fails if something is there.
    pub fn symlink(&mut self, target: &Path, path: &Path) -> io::Result<()> {
        std::os::unix::fs::symlink(target, path)?;
        self.done.push(Undo::Remove(path.to_path_buf()));
        Ok(())
    }

    /// Takes away whatever is at `path`, to be put back if undone.
    pub fn remove(&mut self, path: &Path) -> io::Result<()> {
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if meta.is_symlink() {
            let target = fs::read_link(path)?;
            fs::remove_file(path)?;
            self.done.push(Undo::Link {
                path: path.to_path_buf(),
                target,
            });
            return Ok(());
        }
        fs::create_dir_all(&self.backup)?;
        let kept = self.backup.join(self.next.to_string());
        self.next += 1;
        self.rename(path, &kept)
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
            let _ = fs::remove_file(path.join(".DS_Store"));
            // Not undone: links put back make the directories they need.
            let _ = fs::remove_dir(path);
        }
    }

    pub fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)?;
        self.done.push(Undo::Move {
            before: from.to_path_buf(),
            now: to.to_path_buf(),
        });
        Ok(())
    }

    /// Writes a file; the one it replaces is kept until the end.
    pub fn write(&mut self, path: &Path, content: &[u8]) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path).ok().map(|m| m.permissions().mode());
        self.remove(path)?;
        fs::write(path, content)?;
        self.done.push(Undo::Remove(path.to_path_buf()));
        if let Some(mode) = mode {
            fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        }
        Ok(())
    }

    /// Something made by other means at `path`, to remove if undone.
    pub fn created(&mut self, path: &Path) {
        self.done.push(Undo::Remove(path.to_path_buf()));
    }

    /// Where it is now, for [`Journal::undo_to`].
    pub fn mark(&self) -> usize {
        self.done.len()
    }

    /// Everything as it was, as far as it can be; what could not be is returned.
    pub fn undo(mut self) -> Vec<String> {
        let problems = self.undo_to(0);
        let _ = remove_any(&self.backup);
        problems
    }

    /// Undoes what was done since `mark`, and goes on from there.
    pub fn undo_to(&mut self, mark: usize) -> Vec<String> {
        let mut problems = Vec::new();
        let mut attempt = |path: &Path, result: io::Result<()>| {
            if let Err(error) = result {
                problems.push(format!("{}: {error}", path.display()));
            }
        };
        while self.done.len() > mark {
            let Some(step) = self.done.pop() else { break };
            match step {
                Undo::Remove(path) => attempt(&path, remove_any(&path)),
                Undo::RemoveDir(path) => {
                    let _ = fs::remove_dir(&path);
                }
                Undo::Link { path, target } => {
                    let restore = || {
                        if let Some(parent) = path.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        remove_any(&path)?;
                        std::os::unix::fs::symlink(&target, &path)
                    };
                    attempt(&path, restore());
                }
                Undo::Move { before, now } => {
                    let restore = || {
                        if let Some(parent) = before.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        remove_any(&before)?;
                        fs::rename(&now, &before)
                    };
                    attempt(&before, restore());
                }
            }
        }
        problems
    }

    /// It is done for good: what was replaced goes away.
    pub fn commit(self) {
        let _ = remove_any(&self.backup);
    }
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;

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
}
