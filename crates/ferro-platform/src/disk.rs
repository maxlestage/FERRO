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
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(target_os = "linux")]
use std::sync::{Mutex, mpsc};
use std::time::{Duration, SystemTime};

/// Between two flushes of [`flushing`]: measured, shorter ones disturb the work more than
/// they save.
#[cfg(target_os = "linux")]
const PAUSE: Duration = Duration::from_millis(250);

/// What a disk answers to a request it does not have (or, over the network, does not
/// pass on).
fn refused(error: &io::Error) -> bool {
    /// The same number on Linux and macOS: not a request for this file.
    const ENOTTY: i32 = 25;
    match error.kind() {
        io::ErrorKind::Unsupported
        | io::ErrorKind::InvalidInput
        | io::ErrorKind::PermissionDenied => true,
        // On Linux, a disk that broke down answers so: what was asked was not done.
        io::ErrorKind::ReadOnlyFilesystem => !cfg!(target_os = "linux"),
        _ => error.raw_os_error() == Some(ENOTTY),
    }
}

/// A disk that does not have the request is as good as it gets.
fn accepted(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if refused(&error) => Ok(()),
        result => result,
    }
}

/// Writes to the disk what a file being written holds.
pub fn flush_file(file: &File) -> io::Result<()> {
    match file.sync_all() {
        // macOS: the disk itself cannot be asked, the system can.
        Err(error) if refused(&error) => accepted(rustix::fs::fsync(file).map_err(io::Error::from)),
        result => result,
    }
}

/// A disk, by one of its directories.
struct Disk {
    number: u64,
    directory: File,
}

/// The disk something is on, or would be: that of the closest directory there is. Only
/// directories are opened: a pipe would wait for someone to write in it.
fn nearest(path: &Path) -> Option<(&Path, u64)> {
    path.ancestors().find_map(|at| {
        let meta = fs::metadata(at).ok()?;
        meta.is_dir().then_some((at, meta.dev()))
    })
}

/// The disks of a path. A link counts for the one it is on and for the one it leads to.
fn places(path: &Path) -> impl Iterator<Item = (&Path, u64)> {
    let all = [Some(path), path.parent()];
    all.into_iter().flatten().filter_map(nearest)
}

/// The disks that `paths` are on, each once.
fn disks<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Vec<Disk> {
    let mut disks: Vec<Disk> = Vec::new();
    for (at, number) in paths.into_iter().flat_map(places) {
        if !disks.iter().any(|disk| disk.number == number)
            && let Ok(directory) = File::open(at)
        {
            disks.push(Disk { number, directory });
        }
    }
    disks
}

/// The request for a whole disk of Linux, far cheaper than one for each file, and what it
/// does not say.
///
/// It says that something could not be written, not what, and only once to each
/// descriptor, about what happened since it was opened. So the disks FERRO works on are
/// opened before anything is written ([`watch`]) and stay so; and once a disk said that,
/// each file is asked, which knows about itself. Nor does every system say it, or even
/// write: only those known to do both are asked, the others file by file.
#[cfg(target_os = "linux")]
mod whole {
    use std::collections::BTreeMap;
    use std::fs::File;
    use std::io;
    use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

    use super::Disk;

    pub struct Watched {
        directory: File,
        /// It said that something was not written: whose, it did not say.
        failed: bool,
    }

    static WATCHED: Mutex<BTreeMap<u64, Watched>> = Mutex::new(BTreeMap::new());

    fn watched() -> MutexGuard<'static, BTreeMap<u64, Watched>> {
        WATCHED.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub fn watch_as(number: u64, directory: File, failed: bool) {
        watched().insert(number, Watched { directory, failed });
    }

    pub fn watch(disks: Vec<Disk>) {
        for disk in disks {
            watched().entry(disk.number).or_insert(Watched {
                directory: disk.directory,
                failed: false,
            });
        }
    }

    /// Before Linux 5.8, the request always answers that all is well.
    static SPEAKS: LazyLock<bool> =
        LazyLock::new(|| speaks(&rustix::system::uname().release().to_string_lossy()));

    pub fn speaks(release: &str) -> bool {
        let mut numbers = release.split(['.', '-']).map(str::parse::<u32>);
        match (numbers.next(), numbers.next()) {
            (Some(Ok(major)), Some(Ok(minor))) => (major, minor) >= (5, 8),
            _ => false,
        }
    }

    /// Whether the request does on this disk what it is for. Others answer that all is
    /// well without passing it on (FUSE), or lose what the disk below them says
    /// (overlayfs).
    pub fn can(directory: &File) -> bool {
        const EXT4: u64 = 0xEF53;
        const XFS: u64 = 0x5846_5342;
        const BTRFS: u64 = 0x9123_683E;
        /// In memory: there is nothing to write.
        const TMPFS: u64 = 0x0102_1994;
        let kind = rustix::fs::fstatfs(directory).map(|stat| {
            // Of another width, and signed, on some machines.
            #[allow(clippy::cast_sign_loss, clippy::unnecessary_cast)]
            let kind = stat.f_type as u64;
            kind & 0xFFFF_FFFF
        });
        *SPEAKS && kind.is_ok_and(|kind| [EXT4, XFS, BTRFS, TMPFS].contains(&kind))
    }

    pub fn request(directory: &File) -> io::Result<()> {
        rustix::fs::syncfs(directory).map_err(io::Error::from)
    }

    /// Whether everything written on this disk since it is watched is known to be on it.
    /// If not, each file is to be asked.
    pub fn flush(disk: &Disk) -> bool {
        if !can(&disk.directory) {
            return false;
        }
        // An error may have been told to another program already.
        let mut all = watched();
        let Some(watched) = all.get_mut(&disk.number) else {
            return false;
        };
        watched.failed |= request(&watched.directory).is_err();
        !watched.failed
    }
}

/// Opens the disks of `paths`, before anything is written on them: what goes wrong from
/// then on is known to [`flush`].
pub fn watch<'a>(paths: impl IntoIterator<Item = &'a Path>) {
    #[cfg(target_os = "linux")]
    whole::watch(disks(paths));
    #[cfg(not(target_os = "linux"))]
    let _ = paths.into_iter();
}

/// Writes to the disk all there is under `paths`, and the names made, moved or removed in
/// `directories`. It fails if some of it could not be written, not for what another
/// program could not write.
pub fn flush(paths: &[&Path], directories: &[&Path]) -> io::Result<()> {
    flush_all(paths, directories, None)
}

fn flush_all(paths: &[&Path], directories: &[&Path], since: Option<SystemTime>) -> io::Result<()> {
    let all = disks(paths.iter().chain(directories).copied());
    #[cfg(target_os = "linux")]
    {
        let silent: Vec<u64> = all
            .iter()
            .filter(|disk| !whole::flush(disk))
            .map(|disk| disk.number)
            .collect();
        if silent.is_empty() {
            return Ok(());
        }
        let there = |path: &&&Path| places(path).any(|(_, disk)| silent.contains(&disk));
        let paths: Vec<&Path> = paths.iter().filter(there).copied().collect();
        let directories: Vec<&Path> = directories.iter().filter(there).copied().collect();
        flush_each(&paths, &directories, since)
    }
    #[cfg(not(target_os = "linux"))]
    {
        flush_each(paths, directories, since)?;
        all.iter().try_for_each(|disk| flush_file(&disk.directory))
    }
}

/// Writes to the disk what changed under `paths` since then, for when what was changed is
/// not known: files are looked at, those of before are not asked. Only the disks FERRO
/// works on, never all those of the machine.
pub fn flush_since(paths: &[&Path], since: SystemTime) -> io::Result<()> {
    // The time that files get is a little behind that of the clock.
    let since = since - Duration::from_secs(1);
    flush_all(paths, &[], Some(since))
}

/// Does `work`, which makes a lot of files in `directory`, while those it has made go to
/// the disk: the [`flush`] that follows has little left to wait for, and says what went
/// wrong. A short work is not disturbed.
pub fn flushing<T>(directory: &Path, work: impl FnOnce() -> T) -> T {
    #[cfg(not(target_os = "linux"))]
    let _ = directory;
    #[cfg(target_os = "linux")]
    if let Some(disk) = disks([directory]).pop()
        && whole::can(&disk.directory)
    {
        /// One at a time is enough for the packages prepared together.
        static BUSY: Mutex<()> = Mutex::new(());
        let (working, done) = mpsc::channel::<()>();
        return std::thread::scope(|scope| {
            scope.spawn(move || {
                while done.recv_timeout(PAUSE) == Err(mpsc::RecvTimeoutError::Timeout) {
                    if let Ok(_alone) = BUSY.try_lock() {
                        // Not the descriptor that is watched, which still has to say it.
                        let _ = whole::request(&disk.directory);
                    }
                }
            });
            let result = work();
            drop(working);
            result
        });
    }
    work()
}

/// Writes to the disk files or directories, each by itself: what a file holds, and the
/// names made, moved or removed in a directory, not what is behind them.
pub fn flush_alone<'a>(paths: impl IntoIterator<Item = &'a Path>) -> io::Result<()> {
    for path in paths {
        if let Ok(file) = File::open(path) {
            flush_file(&file)?;
        }
    }
    Ok(())
}

/// Opens a file to flush it, one that is closed to its own owner too.
fn open(path: &Path, meta: &fs::Metadata) -> io::Result<File> {
    use std::os::unix::fs::PermissionsExt;
    match File::open(path) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            let mode = meta.permissions().mode();
            fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o400))?;
            let file = File::open(path);
            fs::set_permissions(path, meta.permissions())?;
            file
        }
        result => result,
    }
}

/// The files and the directories under `paths` that changed since then, all of them
/// without `since`. Links are in their directory.
fn under(
    paths: &[&Path],
    since: Option<SystemTime>,
) -> impl Iterator<Item = (PathBuf, fs::Metadata)> {
    let mut stack: Vec<_> = paths.iter().map(|path| path.to_path_buf()).collect();
    std::iter::from_fn(move || {
        while let Some(path) = stack.pop() {
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                let entries = fs::read_dir(&path).into_iter().flatten().flatten();
                stack.extend(entries.map(|entry| entry.path()));
            }
            if (meta.is_dir() || meta.is_file())
                && since.is_none_or(|since| changed(&meta) >= since)
            {
                return Some((path, meta));
            }
        }
        None
    })
}

/// Hands each file and each directory under `paths` to the disk, one by one, then
/// `directories` without what is in them. On macOS this is the cheap request: the disk
/// itself is asked to write only once, after. With `since`, only what changed from then on.
fn flush_each(paths: &[&Path], directories: &[&Path], since: Option<SystemTime>) -> io::Result<()> {
    let above = paths.iter().filter_map(|path| path.parent());
    let above: BTreeSet<&Path> = above.chain(directories.iter().copied()).collect();
    let hand = |path: &Path, meta: &fs::Metadata| match open(path, meta) {
        Ok(file) => accepted(rustix::fs::fsync(&file).map_err(io::Error::from))
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
        // Gone, or closed by another user: nothing more can be done.
        Err(_) => Ok(()),
    };
    under(paths, since).try_for_each(|(path, meta)| hand(&path, &meta))?;
    above
        .into_iter()
        .try_for_each(|path| match fs::metadata(path) {
            Ok(meta) => hand(path, &meta),
            Err(_) => Ok(()),
        })
}

/// When what a file or a directory holds changed last, or its name.
fn changed(meta: &fs::Metadata) -> SystemTime {
    let seconds = u64::try_from(meta.ctime()).unwrap_or(0);
    let nanos = u32::try_from(meta.ctime_nsec()).unwrap_or(0);
    SystemTime::UNIX_EPOCH + Duration::new(seconds, nanos)
}

/// Writes a file that is on the disk when this returns: for one that is about to take
/// the place of another.
pub fn write_flushed(path: &Path, content: impl AsRef<[u8]>) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(content.as_ref())?;
    flush_file(&file)
}

/// A file has another content in one step, which is on the disk when this returns, and the
/// permissions it had. What is written beside it first has a name of its own: nothing that
/// somebody put there is followed or written over.
pub fn replace_flushed(path: &Path, content: impl AsRef<[u8]>) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let (aside, mut file) = loop {
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let aside = path.with_file_name(format!(".{name}.{}-{next}.tmp", std::process::id()));
        match File::create_new(&aside) {
            Ok(file) => break (aside, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    };
    let done = file
        .write_all(content.as_ref())
        .and_then(|()| match fs::metadata(path) {
            Ok(there) if there.is_file() => file.set_permissions(there.permissions()),
            _ => Ok(()),
        })
        .and_then(|()| flush_file(&file))
        .and_then(|()| fs::rename(&aside, path));
    if done.is_err() {
        let _ = fs::remove_file(&aside);
    }
    done
}

/// Two things take each other's place in one step: at any moment, both names lead to
/// something whole. Not every disk can.
pub fn exchange(one: &Path, other: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, one, CWD, other, RenameFlags::EXCHANGE)?)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_file_is_replaced_whole_and_nothing_else_is_written() {
        let dir = std::env::temp_dir().join(format!("ferro-replace-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (file, other) = (dir.join("ferro.toml"), dir.join("other"));
        fs::write(&other, "of somebody").unwrap();
        // The names that FERRO used before, and that anyone can guess.
        for name in ["ferro.toml.tmp", ".ferro.toml.ferro.tmp"] {
            symlink(&other, dir.join(name)).unwrap();
        }
        replace_flushed(&file, "one").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        replace_flushed(&file, "two").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "two");
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o640);
        assert_eq!(fs::read_to_string(&other).unwrap(), "of somebody");
        // A failure leaves nothing.
        fs::create_dir(dir.join("full")).unwrap();
        fs::write(dir.join("full/file"), "").unwrap();
        assert!(replace_flushed(&dir.join("full"), "three").is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 5);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Before 5.8 the request for a whole disk says nothing, and FUSE does nothing of it.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_whole_disk_is_asked_only_where_it_answers() {
        for (release, speaks) in [
            ("6.18.44-fc-v5705", true),
            ("5.8.0", true),
            ("5.7.19", false),
            ("4.18.0-553.el8_10.x86_64", false),
            ("unknown", false),
        ] {
            assert_eq!(whole::speaks(release), speaks, "{release}");
        }
        // One that is not among those known to write.
        assert!(!whole::can(&File::open("/proc").unwrap()));
        // Nor one that was not open when the writing began.
        let unwatched = Disk {
            number: u64::MAX,
            directory: File::open("/").unwrap(),
        };
        assert!(!whole::flush(&unwatched));
        // Nor one that said, once and to one caller, that something was not written.
        let broken = |failed| {
            whole::watch_as(
                u64::MAX - 1,
                File::open(std::env::temp_dir()).unwrap(),
                failed,
            );
            let directory = File::open(std::env::temp_dir()).unwrap();
            whole::flush(&Disk {
                number: u64::MAX - 1,
                directory,
            })
        };
        assert!(!broken(true));
        let trusted = whole::can(&File::open(std::env::temp_dir()).unwrap());
        assert_eq!(broken(false), trusted);
    }

    fn directory(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ferro-disk-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("a/b")).unwrap();
        dir
    }

    /// The disk is really asked, and what is not there or cannot be read is no failure.
    /// Where the whole disk cannot be asked, only what changed is: not each file of the
    /// prefix, and nothing outside of it.
    #[test]
    fn only_what_changed_since_is_asked() {
        let dir = directory("since");
        for name in ["old", "new"] {
            fs::create_dir(dir.join(name)).unwrap();
            fs::write(dir.join(name).join("file"), "x").unwrap();
        }
        std::thread::sleep(Duration::from_millis(30));
        let since = SystemTime::now();
        std::thread::sleep(Duration::from_millis(30));
        fs::write(dir.join("new/file"), "y").unwrap();
        let found = |since| {
            under(&[&dir], since)
                .map(|(path, _)| path)
                .collect::<Vec<_>>()
        };
        assert_eq!(found(Some(since)), [dir.join("new/file")]);
        assert!(found(None).len() >= 5);
        fs::remove_dir_all(&dir).unwrap();
    }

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
        // File by file, then the whole disk at once where it can.
        flush(&paths, &[&dir]).unwrap();
        watch(paths);
        flush(&paths, &[&dir]).unwrap();
        let mode = |name: &str| fs::metadata(dir.join(name)).unwrap().permissions().mode();
        assert_eq!(mode("a/closed") & 0o777, 0);
        flush_since(&paths, SystemTime::now()).unwrap();
        flush_alone(paths).unwrap();
        flush_each(&paths, &[&dir], None).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_disk_that_has_no_such_request_is_no_failure_and_a_broken_one_is() {
        for refusal in [22, 25, 1, 13] {
            assert!(accepted(Err(io::Error::from_raw_os_error(refusal))).is_ok());
        }
        assert!(accepted(Err(io::ErrorKind::Unsupported.into())).is_ok());
        // EIO, ENOSPC, and on Linux the disk that broke down: it was not written.
        let broken = if cfg!(target_os = "linux") { 30 } else { 5 };
        for failure in [5, 28, broken] {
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
            flushing(&dir, || {
                fs::write(&file, "content").unwrap();
                std::thread::sleep(Duration::from_millis(500));
                if good { Ok(7) } else { Err("no") }
            })
        };
        assert_eq!(work(true), Ok(7));
        assert_eq!(work(false), Err("no"));
        fs::remove_dir_all(&dir).unwrap();
    }
}
