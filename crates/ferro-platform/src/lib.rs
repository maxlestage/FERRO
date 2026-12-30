//! What depends on the operating system: which platform this is, where the home
//! directory is, symbolic links and executable files, what is really on the disk,
//! files cloned rather than written. The engine goes through this crate instead of calling the system itself.

use std::io;
use std::path::{Path, PathBuf};

use ferro_model::{Arch, Os, Platform};

mod access;
mod boot;
mod disk;
mod pipes;
mod processes;
mod twins;
pub use access::{NotKept, make_like, not_kept};
pub use boot::{Boot, boot};
pub use disk::{
    exchange, flush, flush_alone, flush_file, flush_since, flushing, replace_flushed, watch,
    write_flushed,
};
/// The columns of the terminal that the standard output is, when it is one.
pub fn columns() -> Option<usize> {
    let size = rustix::termios::tcgetwinsize(std::io::stdout()).ok()?;
    Some(usize::from(size.ws_col)).filter(|columns| *columns > 0)
}

pub use pipes::{leave_terminal, take_pipes};
pub use processes::{end_all, is_interrupted, is_running, output};
pub use twins::{Draft, Twins};

#[cfg(not(unix))]
compile_error!("FERRO supports macOS and Linux.");

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error(
        "FERRO does not support this system ({os} {arch}): it runs on macOS and Linux, x86_64 and aarch64"
    )]
    Unsupported {
        os: &'static str,
        arch: &'static str,
    },
    #[error(
        "the home directory is unknown: set HOME, or FERRO_HOME to the directory FERRO should use"
    )]
    NoHome,
    #[error("no profile has the name that FERRO_PROFILE gives: it is not UTF-8")]
    ProfileName,
}

/// The platform FERRO was built for, which is the one it runs on.
pub fn current_platform() -> Result<Platform, PlatformError> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    Platform::parse(os, arch).ok_or(PlatformError::Unsupported { os, arch })
}

/// A short description of the system, for diagnostics.
pub fn describe() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

/// The home directory of the user.
pub fn home_dir() -> Result<PathBuf, PlatformError> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or(PlatformError::NoHome)
}

/// Whether `dir` is one of the directories of `PATH`.
pub fn path_contains(dir: &Path) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    let wanted = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    std::env::split_paths(&path)
        .any(|entry| entry == dir || entry.canonicalize().is_ok_and(|entry| entry == wanted))
}

/// Reads a file that this program wrote, of `most` bytes at the most. Something else in its
/// place is an error: a pipe would be waited for, and what never ends would fill the memory.
pub fn read_ordinary(path: &Path, most: u64) -> io::Result<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let refused = |why| Err(io::Error::new(io::ErrorKind::InvalidData, why));
    let flags = rustix::fs::OFlags::NONBLOCK.bits().cast_signed();
    let mut options = std::fs::OpenOptions::new();
    let file = options.read(true).custom_flags(flags).open(path)?;
    if !file.metadata()?.is_file() {
        return refused("it is not a file");
    }
    let mut read = Vec::new();
    file.take(most + 1).read_to_end(&mut read)?;
    match read.len() as u64 > most {
        true => refused("it is too long"),
        false => Ok(read),
    }
}

/// Opens for writing a file of this program, made when there is none, and empties nothing. A
/// link is an error: what it leads to is not of this program. So is what is not a file.
pub fn open_ordinary(path: &Path) -> io::Result<std::fs::File> {
    let flags = rustix::fs::OFlags::NOFOLLOW;
    open_file(path, true, flags).map_err(|error| match is_a_link(path) {
        true => io::Error::new(io::ErrorKind::InvalidData, "it is a link"),
        false => error,
    })
}

/// The same for a lock, which may be a link to a file of the same user: where the home is on a
/// network, it can be kept on a disk that has locks.
pub fn open_lock(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::MetadataExt;
    if !is_a_link(path) {
        return open_ordinary(path);
    }
    let refused = |why: &str| {
        let why = format!("it is a link{why}: remove it, or have it lead to a file of yours");
        io::Error::new(io::ErrorKind::InvalidData, why)
    };
    let owner = std::fs::symlink_metadata(path)?.uid();
    let file = open_file(path, false, rustix::fs::OFlags::empty()).map_err(|error| match error
        .kind()
    {
        io::ErrorKind::NotFound => refused(" to nothing"),
        io::ErrorKind::InvalidData => refused(" to something else than a file"),
        _ => refused(&format!(" to what cannot be opened ({error})")),
    })?;
    match file.metadata()?.uid() == owner {
        true => Ok(file),
        false => Err(refused(" to a file of another user")),
    }
}

fn is_a_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink())
}

fn open_file(path: &Path, create: bool, flags: rustix::fs::OFlags) -> io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let flags = flags | rustix::fs::OFlags::NONBLOCK;
    let mut options = std::fs::OpenOptions::new();
    let options = options
        .read(true)
        .write(true)
        .create(create)
        .truncate(false);
    let file = options
        .custom_flags(flags.bits().cast_signed())
        .open(path)?;
    match file.metadata()?.is_file() {
        true => Ok(file),
        false => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "it is not a file",
        )),
    }
}

/// Creates the symbolic link `link` pointing to `target`.
pub fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Gives a file the permissions of an executable (`rwxr-xr-x`).
pub fn make_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

/// Removes a directory and what it holds, the directories that cannot be written included:
/// a build or a package may leave some (the module cache of Go is made of them). One that
/// is not there is no error.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(_) => make_removable(path),
    }
    std::fs::remove_dir_all(path)
}

/// Gives the user the right to remove what `path` holds: to write its directories, and
/// nothing else. No link is followed.
pub fn make_removable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut left = vec![path.to_path_buf()];
    while let Some(directory) = left.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&directory) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let mode = meta.permissions().mode();
        if mode & 0o700 != 0o700 {
            let mode = std::fs::Permissions::from_mode(mode | 0o700);
            let _ = std::fs::set_permissions(&directory, mode);
        }
        let entries = std::fs::read_dir(&directory)
            .into_iter()
            .flatten()
            .flatten();
        let directories = entries.filter(|e| e.file_type().is_ok_and(|kind| kind.is_dir()));
        left.extend(directories.map(|entry| entry.path()));
    }
}

/// Whether `path` is a file its owner can execute.
pub fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o100 != 0)
}

/// Whether what `meta` is about belongs to the account this program runs as.
pub fn is_mine(meta: &std::fs::Metadata) -> bool {
    std::os::unix::fs::MetadataExt::uid(meta) == rustix::process::geteuid().as_raw()
}

/// Whether this user can change what `path` leads to: a file, or what a directory has in it.
/// Nothing is written to know it.
pub fn may_write(path: &Path) -> bool {
    rustix::fs::access(path, rustix::fs::Access::WRITE_OK).is_ok()
}

/// The bytes that this user can still write where `path` is, when the system says it.
pub fn room(path: &Path) -> Option<u64> {
    let disk = rustix::fs::statvfs(path).ok()?;
    disk.f_bavail.checked_mul(disk.f_frsize)
}

/// Has the system let this program have `count` files open at once besides those of the rest
/// of its work: it raises its own limit when that is too low, and no further than its user may.
/// The limit there is, when it is still too low.
pub fn allow_open_files(count: usize) -> Result<(), u64> {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    // For downloads and the database, comfortably, and at least.
    const REST: (u64, u64) = (128, 32);
    let count = count as u64;
    let is_below = |limit: Rlimit, wanted: u64| limit.current.filter(|now| *now < wanted);
    let limit = getrlimit(Resource::Nofile);
    if is_below(limit, count + REST.0).is_none() {
        return Ok(());
    }
    let wanted = count + 2 * REST.0;
    let raised = Rlimit {
        current: Some(limit.maximum.map_or(wanted, |most| most.min(wanted))),
        ..limit
    };
    // Whether it did is looked at.
    let _ = setrlimit(Resource::Nofile, raised);
    is_below(getrlimit(Resource::Nofile), count + REST.1).map_or(Ok(()), Err)
}

/// Whether the current user can create files in `dir`.
pub fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".ferro-write-test-{}", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// The platform of an operating system and an architecture, for tests and messages.
pub fn platform(os: Os, arch: Arch) -> Platform {
    Platform::new(os, arch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_system_is_supported() {
        let platform = current_platform().unwrap();
        assert!(Platform::ALL.contains(&platform));
        assert!(describe().contains(platform.arch.as_str()));
    }

    #[test]
    fn only_a_file_of_the_expected_size_is_read() {
        let dir = std::env::temp_dir().join(format!("ferro-ordinary-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("file");
        std::fs::write(&file, "12345").unwrap();
        assert_eq!(read_ordinary(&file, 5).unwrap(), b"12345");
        let refused = |path: &Path, most| read_ordinary(path, most).unwrap_err().kind();
        for path in [&*file, &*dir, Path::new("/dev/zero")] {
            assert_eq!(refused(path, 4), io::ErrorKind::InvalidData);
        }
        assert_eq!(refused(&dir.join("none"), 4), io::ErrorKind::NotFound);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// What it holds can be removed by a user who is not root; nothing else changes.
    #[test]
    fn closed_directories_are_removed_and_no_link_is_followed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ferro-remove-{}", std::process::id()));
        let (tree, other) = (dir.join("tree"), dir.join("other"));
        let mode = |path: &Path, mode: Option<u32>| {
            if let Some(mode) = mode {
                let mode = std::fs::Permissions::from_mode(mode);
                std::fs::set_permissions(path, mode).unwrap();
            }
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        };
        std::fs::create_dir_all(tree.join("a/b")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let file = tree.join("a/b/file");
        std::fs::write(&file, "x").unwrap();
        symlink(&other, &tree.join("a/link")).unwrap();
        for (path, bits) in [(&file, 0o400), (&other, 0o555), (&tree.join("a/b"), 0o500)] {
            mode(path, Some(bits));
        }
        mode(&tree.join("a"), Some(0o000));
        make_removable(&tree);
        assert_eq!(mode(&tree.join("a"), None), 0o700);
        assert_eq!(mode(&tree.join("a/b"), None), 0o700);
        assert_eq!((mode(&file, None), mode(&other, None)), (0o400, 0o555));

        mode(&tree.join("a/b"), Some(0o500));
        mode(&tree.join("a"), Some(0o500));
        remove_tree(&tree).unwrap();
        assert!(!tree.exists() && other.exists());
        remove_tree(&tree).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn links_and_executables() {
        let dir = std::env::temp_dir().join(format!("ferro-platform-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(is_writable(&dir));
        let file = dir.join("tool");
        std::fs::write(&file, "#!/bin/sh\n").unwrap();
        assert!(!is_executable(&file));
        make_executable(&file).unwrap();
        assert!(is_executable(&file));
        let link = dir.join("link");
        symlink(&file, &link).unwrap();
        assert_eq!(std::fs::read_link(&link).unwrap(), file);
        assert!(is_executable(&link));
        assert!(!is_executable(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
