//! Files that are already on the disk, cloned instead of written again.
//!
//! A clone (`clonefile` on APFS, `FICLONE` on Btrfs, XFS and others) is a file of its own
//! that shares the blocks of another until one of them changes: changing one never changes
//! the other, which a hard link would do.
//!
//! What looks the same is not known to be: whoever owns the file may have changed it, or
//! be changing it. So the clone is made first, when nobody else has it, and what was to be
//! written is then compared with it, byte by byte, as it comes: [`Draft`] keeps what is
//! the same and writes the rest. The file holds what was given to it, wherever its blocks
//! come from.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::OFlags;

/// Makes a file at the path that is a clone of another, open to be read and written;
/// `None` if this one is not to be cloned. An error is a disk that cannot.
type Clone = fn(&File, &Path) -> io::Result<Option<File>>;

/// Smaller files are written: thousands of them take longer to clone and to read again,
/// one by one, than to write, for little room (measured: `docs/development`).
const WORTH_IT: u64 = 32 * 1024;

/// Where files about to be written may already be.
#[derive(Debug)]
pub struct Twins {
    /// Copies of what is being written: the same names, below each.
    directories: Vec<PathBuf>,
    /// What the names are below, in what is being written.
    below: PathBuf,
    clone: Clone,
    least: u64,
    pub files: u64,
    pub bytes: u64,
}

impl Twins {
    /// Looks for each file in these directories, in that order.
    pub fn new(directories: Vec<PathBuf>) -> Twins {
        Twins {
            directories,
            below: PathBuf::new(),
            clone: system::clone,
            least: WORTH_IT,
            files: 0,
            bytes: 0,
        }
    }

    /// Looks for each file in the installed copies of a package: those of the same version
    /// first, then the latest of the others. Each of `racks` has a directory for each
    /// version.
    pub fn among(racks: impl IntoIterator<Item = PathBuf>, version: &str) -> Twins {
        /// Each may be looked at for every file.
        const ENOUGH: usize = 4;
        let mut found: Vec<_> = racks
            .into_iter()
            .filter_map(|rack| fs::read_dir(rack).ok())
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let meta = entry.metadata().ok().filter(fs::Metadata::is_dir)?;
                let same = entry.file_name() == version;
                Some((same, meta.modified().ok(), entry.path()))
            })
            .collect();
        found.sort();
        found.dedup();
        let latest = found.into_iter().rev().take(ENOUGH);
        Twins::new(latest.map(|(_, _, directory)| directory).collect())
    }

    /// None: every file is written.
    pub fn none() -> Twins {
        Twins::new(Vec::new())
    }

    /// The directories correspond to `below` in what is being written.
    #[must_use]
    pub fn below(mut self, below: impl Into<PathBuf>) -> Twins {
        self.below = below.into();
        self
    }

    /// Clones in another way, files of any size: for the tests, whose disk may have no
    /// such thing.
    #[must_use]
    pub fn cloning(mut self, clone: Clone) -> Twins {
        self.clone = clone;
        self.least = 1;
        self
    }

    /// Opens the file `path` to write `size` bytes in it: a clone of one of these
    /// directories, where it is `name`, or an empty file. Its permissions are the business
    /// of the caller, once it is written.
    pub fn create(&mut self, name: &Path, path: &Path, size: u64) -> io::Result<Draft> {
        let clone = match size >= self.least {
            true => self.clone_of(name, path, size),
            false => None,
        };
        let same = clone.is_some();
        let file = match clone {
            Some(file) => file,
            None => empty(path)?,
        };
        Ok(Draft {
            file,
            same,
            at: 0,
            read: Vec::new(),
        })
    }

    fn clone_of(&mut self, name: &Path, path: &Path, size: u64) -> Option<File> {
        let name = name.strip_prefix(&self.below).ok()?;
        let mut index = 0;
        while let Some(directory) = self.directories.get(index) {
            let Some(twin) = candidate(&directory.join(name), size) else {
                index += 1;
                continue;
            };
            match (self.clone)(&twin, path) {
                Ok(Some(file)) => return Some(file),
                Ok(None) => index += 1,
                // Another disk, or one that cannot: it would say so for each file.
                Err(_) => drop(self.directories.remove(index)),
            }
        }
        None
    }

    /// Ends a file: it holds what was written to it, and nothing else.
    pub fn finish(&mut self, draft: Draft) -> io::Result<File> {
        let Draft { file, same, at, .. } = draft;
        // One that grew since it was looked at.
        if same && file.metadata()?.len() != at {
            file.set_len(at)?;
        }
        if same {
            self.files += 1;
            self.bytes += at;
        }
        Ok(file)
    }
}

/// Opens a new file, or an old one emptied, for this user alone until its permissions are
/// set.
fn empty(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

/// Opens a file that could be the same: an ordinary one, of this user, of that size.
fn candidate(path: &Path, size: u64) -> Option<File> {
    // A pipe would wait for someone to write in it.
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    let mine = meta.uid() == rustix::process::geteuid().as_raw();
    (meta.is_file() && meta.len() == size && mine).then_some(file)
}

/// A file being written that started as the clone of another.
#[derive(Debug)]
pub struct Draft {
    file: File,
    /// All that was given to it so far was in it already.
    same: bool,
    at: u64,
    read: Vec<u8>,
}

impl Draft {
    /// Whether the clone goes on with these bytes. One that cannot be read does not.
    fn holds(&mut self, bytes: &[u8]) -> bool {
        self.read.resize(bytes.len().max(self.read.len()), 0);
        let read = &mut self.read[..bytes.len()];
        self.file.read_exact(read).is_ok() && *read == *bytes
    }
}

impl Write for Draft {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.same {
            if self.holds(bytes) {
                self.at += bytes.len() as u64;
                return Ok(bytes.len());
            }
            // From here on, it is written as any other.
            self.same = false;
            self.file.set_len(self.at)?;
            self.file.seek(SeekFrom::Start(self.at))?;
        }
        self.file.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;

    /// The blocks alone: nothing else of the file comes with them.
    pub fn clone(twin: &File, path: &Path) -> io::Result<Option<File>> {
        let file = empty(path)?;
        rustix::fs::ioctl_ficlone(&file, twin)?;
        Ok(Some(file))
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::os::macos::fs::MetadataExt as _;
    use std::os::unix::fs::PermissionsExt;
    use std::time::SystemTime;

    use rustix::fs::{CWD, CloneFlags, fclonefileat};

    use super::*;

    /// Everything comes with the blocks here: a file that has more than what it holds
    /// (attributes, such as a quarantine or a signature; flags, such as one that forbids
    /// to change it) is not one that an archive makes.
    pub fn clone(twin: &File, path: &Path) -> io::Result<Option<File>> {
        if twin.metadata()?.st_flags() != 0 {
            return Ok(None);
        }
        let flags = CloneFlags::NOFOLLOW | CloneFlags::NOOWNERCOPY;
        // A clone does not take the place of a file, as opening one to write it does. What
        // cannot be removed is refused below.
        let _ = fs::remove_file(path);
        fclonefileat(twin, CWD, path, flags)?;
        let made = open(path);
        if !matches!(made, Ok(Some(_))) {
            fs::remove_file(path)?;
        }
        Ok(made.ok().flatten())
    }

    fn open(path: &Path) -> io::Result<Option<File>> {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        file.set_modified(SystemTime::now())?;
        Ok(plain(&file)?.then_some(file))
    }

    /// Whether it has no attribute but the one the system gives to every new file.
    fn plain(file: &File) -> io::Result<bool> {
        let mut names = vec![0_u8; 4096];
        let length = rustix::fs::flistxattr(file, &mut names)?;
        Ok(names[..length]
            .split(|byte| *byte == 0)
            .all(|name| name.is_empty() || name == b"com.apple.provenance"))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::os::unix::fs::{FileExt, PermissionsExt, chown, symlink};
    use std::process::Command;

    use super::*;

    /// Removed at the end.
    struct Directory(PathBuf);

    impl Directory {
        fn new(name: &str) -> Directory {
            let name = format!("ferro-twins-{name}-{}", std::process::id());
            let directory = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&directory);
            fs::create_dir_all(directory.join("old")).unwrap();
            Directory(directory)
        }

        /// A copy that is there already.
        fn old(&self, content: impl AsRef<[u8]>) -> PathBuf {
            let old = self.0.join("old/file");
            fs::write(&old, content).unwrap();
            old
        }

        fn twins(&self) -> Twins {
            Twins::new(vec![self.0.join("old")]).cloning(copy)
        }

        /// Writes `content` where it may be cloned, a few bytes at a time.
        fn write(&self, twins: &mut Twins, content: &[u8]) -> PathBuf {
            let new = self.0.join("new");
            let mut draft = twins
                .create(Path::new("file"), &new, content.len() as u64)
                .unwrap();
            for bytes in content.chunks(1000) {
                draft.write_all(bytes).unwrap();
            }
            twins.finish(draft).unwrap();
            assert_eq!(fs::read(&new).unwrap(), content);
            new
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    thread_local! {
        static ASKED: Cell<usize> = const { Cell::new(0) };
    }

    /// What a disk that clones would do, on any disk.
    fn copy(mut twin: &File, path: &Path) -> io::Result<Option<File>> {
        ASKED.set(ASKED.get() + 1);
        let mut file = empty(path)?;
        io::copy(&mut twin, &mut file)?;
        file.rewind()?;
        Ok(Some(file))
    }

    fn content() -> Vec<u8> {
        (0..10_000_u32).flat_map(u32::to_le_bytes).collect()
    }

    #[test]
    fn a_file_already_there_is_cloned() {
        let directory = Directory::new("same");
        let old = directory.old(content());
        let mut twins = directory.twins();
        let new = directory.write(&mut twins, &content());
        assert_eq!((twins.files, twins.bytes), (1, 40_000));
        // For its owner alone, until its permissions are given.
        assert_eq!(
            fs::metadata(&new).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // Two files, not two names of one.
        fs::write(&new, "changed").unwrap();
        assert_eq!(fs::read(old).unwrap(), content());
    }

    /// Wherever it differs, what is written is what was given.
    #[test]
    fn a_file_that_was_changed_is_no_twin() {
        let directory = Directory::new("changed");
        for at in [0, 1, 999, 1000, 4096, 25_000, 39_999] {
            let mut changed = content();
            changed[at] ^= 1;
            directory.old(changed);
            let mut twins = directory.twins();
            directory.write(&mut twins, &content());
            assert_eq!((twins.files, twins.bytes), (0, 0), "{at}");
        }
    }

    /// It is looked at, then someone writes in it, then it is cloned.
    #[test]
    fn a_file_that_changes_meanwhile_is_no_twin() {
        fn grown(twin: &File, path: &Path) -> io::Result<Option<File>> {
            let file = copy(twin, path)?.unwrap();
            file.write_all_at(b"more", file.metadata()?.len())?;
            Ok(Some(file))
        }
        fn cut(twin: &File, path: &Path) -> io::Result<Option<File>> {
            let file = copy(twin, path)?.unwrap();
            file.set_len(1500)?;
            Ok(Some(file))
        }
        let directory = Directory::new("meanwhile");
        directory.old(content());
        directory.write(&mut directory.twins().cloning(grown), &content());
        let mut twins = directory.twins().cloning(cut);
        directory.write(&mut twins, &content());
        assert_eq!(twins.files, 0);
    }

    /// The archive may hold less, or more, than it says.
    #[test]
    fn a_size_that_was_wrong_changes_nothing() {
        let directory = Directory::new("size");
        directory.old(content());
        let other = vec![b'x'; 1234];
        for given in [&content()[..1234], &[content(), content()].concat(), &other] {
            let mut twins = directory.twins();
            let new = directory.0.join("new");
            let mut draft = twins.create(Path::new("file"), &new, 40_000).unwrap();
            draft.write_all(given).unwrap();
            twins.finish(draft).unwrap();
            assert_eq!(fs::read(&new).unwrap(), given);
        }
    }

    /// A hole reads as zeros, and is as good.
    #[test]
    fn a_file_with_holes_is_a_twin() {
        let directory = Directory::new("holes");
        let old = directory.old("");
        File::options()
            .write(true)
            .open(old)
            .unwrap()
            .set_len(100_000)
            .unwrap();
        let mut twins = directory.twins();
        directory.write(&mut twins, &[0; 100_000]);
        assert_eq!(twins.files, 1);
    }

    /// The disk is asked once, not for each file; the next directory may be on another.
    #[test]
    fn a_disk_that_cannot_is_asked_once() {
        fn refuse(_: &File, path: &Path) -> io::Result<Option<File>> {
            ASKED.set(ASKED.get() + 1);
            // On Linux, the file is made first.
            empty(path)?;
            Err(io::Error::from_raw_os_error(95))
        }
        let directory = Directory::new("refused");
        directory.old(content());
        let mut twins = directory.twins().cloning(refuse);
        ASKED.set(0);
        for _ in 0..3 {
            directory.write(&mut twins, &content());
        }
        assert_eq!((ASKED.get(), twins.files), (1, 0));

        let old = directory.0.join("old");
        let mut twins = Twins::new(vec![directory.0.join("none"), old.clone(), old]);
        twins = twins.cloning(|twin, path| match ASKED.get() {
            0 => refuse(twin, path),
            _ => copy(twin, path),
        });
        ASKED.set(0);
        directory.write(&mut twins, &content());
        directory.write(&mut twins, &content());
        assert_eq!((ASKED.get(), twins.files), (3, 2));
    }

    #[test]
    fn small_files_are_written() {
        let directory = Directory::new("small");
        let mut twins = directory.twins();
        twins.least = WORTH_IT;
        let worth_it = usize::try_from(WORTH_IT).unwrap();
        for (size, cloned) in [(0, 0), (worth_it - 1, 0), (worth_it, 1)] {
            directory.old(&content()[..size]);
            directory.write(&mut twins, &content()[..size]);
            assert_eq!(twins.files, cloned, "{size}");
        }
    }

    #[test]
    fn only_a_file_of_this_user_and_of_that_size_is_a_candidate() {
        let directory = Directory::new("candidate");
        let old = directory.old("content");
        assert!(candidate(&old, 7).is_some());
        assert!(candidate(&old, 8).is_none());
        assert!(candidate(&directory.0.join("gone"), 7).is_none());
        assert!(candidate(&directory.0, directory.0.metadata().unwrap().len()).is_none());
        let link = directory.0.join("link");
        symlink(&old, &link).unwrap();
        assert!(candidate(&link, 7).is_none());
        // It would wait for ever.
        let pipe = directory.0.join("pipe");
        assert!(
            Command::new("mkfifo")
                .arg(&pipe)
                .status()
                .unwrap()
                .success()
        );
        assert!(candidate(&pipe, 0).is_none());
        // Only root can give a file away.
        let other = old.metadata().unwrap().uid() + 1;
        match chown(&old, Some(other), None) {
            Ok(()) => assert!(candidate(&old, 7).is_none()),
            Err(_) => eprintln!("skipped: a file of another user, which only root can make"),
        }
    }

    #[test]
    fn the_same_version_comes_first_then_the_latest() {
        let directory = Directory::new("among");
        let racks = [directory.0.join("one"), directory.0.join("two")];
        for (index, version) in ["one/1", "one/2", "two/1", "two/3", "two/4"]
            .iter()
            .enumerate()
        {
            let at = directory.0.join(version);
            fs::create_dir_all(&at).unwrap();
            let date = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000 + index as u64);
            File::open(&at).unwrap().set_modified(date).unwrap();
        }
        fs::write(directory.0.join("one/5"), "no directory").unwrap();
        let twins = Twins::among([racks[0].clone(), racks[1].clone(), racks[1].clone()], "1");
        let found = ["two/1", "one/1", "two/4", "two/3"].map(|name| directory.0.join(name));
        assert_eq!(twins.directories, found);
    }

    /// With what the system does, where the disk of the temporary directory can.
    #[test]
    fn a_real_clone() {
        let directory = Directory::new("real");
        let old = directory.old(content());
        fs::set_permissions(&old, fs::Permissions::from_mode(0o4555)).unwrap();
        let mut twins = Twins::new(vec![directory.0.join("old")]);
        let before = std::time::SystemTime::now() - std::time::Duration::from_secs(1);
        let date = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        File::open(&old).unwrap().set_modified(date).unwrap();
        let new = directory.write(&mut twins, &content());
        let meta = fs::metadata(&new).unwrap();
        assert_eq!(meta.permissions().mode() & 0o7777, 0o600);
        assert!(meta.modified().unwrap() >= before);
        if twins.files == 0 {
            eprintln!("skipped: {} is on a disk that has no clones", new.display());
            return;
        }
        fs::write(&new, "changed").unwrap();
        assert_eq!(fs::read(&old).unwrap(), content());
        // The other way too, and where they differ at the end only.
        let new = directory.write(&mut twins, &content());
        fs::set_permissions(&old, fs::Permissions::from_mode(0o644)).unwrap();
        let mut changed = content();
        *changed.last_mut().unwrap() ^= 1;
        fs::write(&old, changed).unwrap();
        assert_eq!(fs::read(new).unwrap(), content());
        directory.write(&mut twins, &content());
        assert_eq!(twins.files, 2);
    }

    /// What macOS keeps beside the content of a file does not come with it.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_with_attributes_or_flags_is_written() {
        let directory = Directory::new("attributes");
        let old = directory.old(content());
        let run = |command: &str, arguments: &[&str]| {
            let status = Command::new(command).args(arguments).arg(&old).status();
            assert!(status.unwrap().success(), "{command}");
        };
        run(
            "/usr/bin/xattr",
            &["-w", "com.apple.quarantine", "0081;0;x;"],
        );
        let mut twins = Twins::new(vec![directory.0.join("old")]);
        let new = directory.write(&mut twins, &content());
        assert_eq!(twins.files, 0);
        let listed = Command::new("/usr/bin/xattr").arg(&new).output().unwrap();
        assert!(!String::from_utf8_lossy(&listed.stdout).contains("quarantine"));
        run("/usr/bin/xattr", &["-d", "com.apple.quarantine"]);
        run("/usr/bin/chflags", &["uchg"]);
        directory.write(&mut twins, &content());
        run("/usr/bin/chflags", &["nouchg"]);
        assert_eq!(twins.files, 0);
    }
}
