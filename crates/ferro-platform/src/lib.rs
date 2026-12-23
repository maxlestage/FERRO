//! What depends on the operating system: which platform this is, where the home
//! directory is, symbolic links and executable files, what is really on the disk,
//! files cloned rather than written. The engine goes through this crate instead of calling the system itself.

use std::io;
use std::path::{Path, PathBuf};

use ferro_model::{Arch, Os, Platform};

mod boot;
mod disk;
mod twins;
pub use boot::{Boot, boot};
pub use disk::{
    exchange, flush, flush_alone, flush_file, flush_since, flushing, watch, write_flushed,
};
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

/// Creates the symbolic link `link` pointing to `target`.
pub fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Gives a file the permissions of an executable (`rwxr-xr-x`).
pub fn make_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

/// Whether `path` is a file its owner can execute.
pub fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o100 != 0)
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
