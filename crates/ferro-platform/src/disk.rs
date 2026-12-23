//! What a power cut may not take away. The system keeps what is written in memory for
//! a while, and writes names and links before what the files hold: after a cut, a file
//! that was made a moment ago is there, and empty. So before anything says that a
//! change is done, the change is written to the disk.
//!
//! A disk that has no such request does not make an operation fail; one that could not
//! write does.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

/// Between two flushes of [`flushing`]: measured, shorter ones disturb the work more than
/// they save.
const PAUSE: Duration = Duration::from_millis(250);

/// What a disk answers to a request it does not have (or, over the network, does not
/// pass on): then it is as good as it gets.
fn accepted(result: io::Result<()>) -> io::Result<()> {
    /// The same number on Linux and macOS: not a request for this file.
    const ENOTTY: i32 = 25;
    match result {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::Unsupported
                    | io::ErrorKind::InvalidInput
                    | io::ErrorKind::PermissionDenied
                    | io::ErrorKind::ReadOnlyFilesystem
            ) || e.raw_os_error() == Some(ENOTTY) =>
        {
            Ok(())
        }
        result => result,
    }
}

/// One directory for each disk that `paths` are on: the closest there is. A link counts
/// for the disk it is on and for the one it leads to.
fn disks<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Vec<File> {
    let mut seen = BTreeSet::new();
    let mut disks = Vec::new();
    let places = paths
        .into_iter()
        .flat_map(|path| [Some(path), path.parent()]);
    for place in places.flatten() {
        // Only directories are opened: a pipe would wait for someone to write in it.
        let nearest = place.ancestors().find_map(|at| {
            let meta = fs::metadata(at).ok()?;
            meta.is_dir().then_some((at, meta.dev()))
        });
        let Some((at, disk)) = nearest else { continue };
        if !seen.contains(&disk)
            && let Ok(directory) = File::open(at)
        {
            seen.insert(disk);
            disks.push(directory);
        }
    }
    disks
}

/// Writes to the disk all there is under `paths`, and the names made, moved or removed in
/// `directories`. On Linux that is one request for the whole disk, far cheaper than one
/// for each file.
pub fn flush(paths: &[&Path], directories: &[&Path]) -> io::Result<()> {
    let all = paths.iter().chain(directories).copied();
    if cfg!(target_os = "linux") {
        return flush_disks(all);
    }
    flush_each(paths, directories)?;
    disks(all).iter().try_for_each(|d| accepted(d.sync_all()))
}

/// Writes to the disk everything the disks of `paths` have waiting, for when it is not
/// known what was changed.
pub fn flush_disks<'a>(paths: impl IntoIterator<Item = &'a Path>) -> io::Result<()> {
    let disks = disks(paths);
    #[cfg(target_os = "linux")]
    for disk in &disks {
        accepted(rustix::fs::syncfs(disk).map_err(io::Error::from))?;
    }
    #[cfg(not(target_os = "linux"))]
    {
        rustix::fs::sync();
        // `sync` only hands it all to the disk: this waits until it is written.
        for disk in &disks {
            accepted(disk.sync_all())?;
        }
    }
    Ok(())
}

/// Does `work`, which makes a lot of files in `directory`, while those it has made go to
/// the disk: the [`flush`] that follows has little left to wait for. A short work is not
/// disturbed.
pub fn flushing<T, E>(
    directory: &Path,
    work: impl FnOnce() -> Result<T, E>,
    failed: impl FnOnce(io::Error) -> E,
) -> Result<T, E> {
    if !cfg!(target_os = "linux") {
        return work();
    }
    /// One at a time is enough for the packages prepared together.
    static BUSY: Mutex<()> = Mutex::new(());
    let (working, done) = mpsc::channel::<()>();
    std::thread::scope(|scope| {
        let flusher = scope.spawn(move || {
            while done.recv_timeout(PAUSE) == Err(mpsc::RecvTimeoutError::Timeout) {
                if let Ok(_alone) = BUSY.try_lock() {
                    // Said here or never: a disk tells an error once.
                    flush_disks([directory])?;
                }
            }
            Ok(())
        });
        let result = work();
        drop(working);
        match flusher.join() {
            Ok(Err(error)) => result.and(Err(failed(error))),
            _ => result,
        }
    })
}

/// Writes to the disk files or directories, each by itself: what a file holds, and the
/// names made, moved or removed in a directory, not what is behind them.
pub fn flush_alone<'a>(paths: impl IntoIterator<Item = &'a Path>) -> io::Result<()> {
    for path in paths {
        if let Ok(file) = File::open(path) {
            accepted(file.sync_all())?;
        }
    }
    Ok(())
}

/// Hands each file and each directory under `paths` to the disk, one by one, then
/// `directories` without what is in them. On macOS this is the cheap request: the disk
/// itself is asked to write only once, after.
fn flush_each(paths: &[&Path], directories: &[&Path]) -> io::Result<()> {
    let mut stack: Vec<_> = paths.iter().map(|path| path.to_path_buf()).collect();
    let above = paths.iter().filter_map(|path| path.parent());
    let above: BTreeSet<&Path> = above.chain(directories.iter().copied()).collect();
    let hand = |path: &Path| match File::open(path) {
        Ok(file) => accepted(rustix::fs::fsync(&file).map_err(io::Error::from)),
        // Gone, or closed to its own owner: nothing more can be done.
        Err(_) => Ok(()),
    };
    while let Some(path) = stack.pop() {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            let entries = fs::read_dir(&path).into_iter().flatten().flatten();
            stack.extend(entries.map(|entry| entry.path()));
        }
        // A link is in its directory.
        if meta.is_dir() || meta.is_file() {
            hand(&path)?;
        }
    }
    above.into_iter().try_for_each(hand)
}

/// Writes a file that is on the disk when this returns: for one that is about to take
/// the place of another.
pub fn write_flushed(path: &Path, content: impl AsRef<[u8]>) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(content.as_ref())?;
    accepted(file.sync_all())
}

/// Two things take each other's place in one step: at any moment, both names lead to
/// something whole. Not every disk can.
pub fn exchange(one: &Path, other: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, one, CWD, other, RenameFlags::EXCHANGE)?)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn directory(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ferro-disk-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("a/b")).unwrap();
        dir
    }

    /// The disk is really asked, and what is not there or cannot be read is no failure.
    #[test]
    fn everything_can_be_flushed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = directory("flush");
        fs::write(dir.join("a/file"), "x").unwrap();
        fs::write(dir.join("a/closed"), "x").unwrap();
        fs::set_permissions(dir.join("a/closed"), fs::Permissions::from_mode(0o000)).unwrap();
        symlink("nowhere", dir.join("a/link")).unwrap();
        let (a, link, gone) = (dir.join("a"), dir.join("a/link"), dir.join("a/gone/too"));
        let paths = [a.as_path(), &link, &gone];
        assert_eq!(disks(paths).len(), 1);
        flush(&paths, &[&dir]).unwrap();
        flush_disks(paths).unwrap();
        flush_alone(paths).unwrap();
        flush_each(&paths, &[&dir]).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_disk_that_has_no_such_request_is_no_failure_and_a_broken_one_is() {
        for refusal in [22, 25, 1, 13, 30] {
            assert!(accepted(Err(io::Error::from_raw_os_error(refusal))).is_ok());
        }
        assert!(accepted(Err(io::ErrorKind::Unsupported.into())).is_ok());
        // EIO, ENOSPC: it was not written.
        for failure in [5, 28] {
            assert!(accepted(Err(io::Error::from_raw_os_error(failure))).is_err());
        }
    }

    #[test]
    fn a_file_is_written_and_two_directories_trade_places() {
        let dir = directory("write");
        write_flushed(&dir.join("a/file"), "new").unwrap();
        assert_eq!(fs::read_to_string(dir.join("a/file")).unwrap(), "new");
        fs::create_dir(dir.join("c")).unwrap();
        match exchange(&dir.join("a"), &dir.join("c")) {
            Ok(()) => assert!(dir.join("c/file").exists() && !dir.join("a/file").exists()),
            // Not every disk can: then nothing has moved.
            Err(_) => assert!(dir.join("a/file").exists()),
        }
        assert!(exchange(&dir.join("a"), &dir.join("gone")).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_work_keeps_its_answer_while_it_is_flushed() {
        let dir = directory("flushing");
        let work = |good: bool| {
            let file = dir.join("file");
            flushing(
                &dir,
                || {
                    fs::write(&file, "content").unwrap();
                    std::thread::sleep(PAUSE * 2);
                    if good { Ok(7) } else { Err("no".to_owned()) }
                },
                |e| e.to_string(),
            )
        };
        assert_eq!(work(true), Ok(7));
        assert_eq!(work(false), Err("no".to_owned()));
        fs::remove_dir_all(&dir).unwrap();
    }
}
