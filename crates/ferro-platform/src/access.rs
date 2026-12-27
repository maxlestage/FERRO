//! What a file has beside its content, its mode and its owner: access lists and extended
//! attributes, for the one that is to take its place.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// Makes a file, that only this user can read and write yet, with what another one has. What
/// it holds is still to be written, and its owner and its mode to be set. `Unsupported`,
/// or [`is_like`] afterwards, tells that this user or this disk cannot.
pub fn make_like(there: &Path, made: &Path) -> io::Result<()> {
    match fs::remove_file(made) {
        // A directory is refused below, by all systems in the same way.
        Err(error) if error.kind() != io::ErrorKind::NotFound && !made.is_dir() => {
            return Err(error);
        }
        _ => {}
    }
    system::make_like(there, made)?;
    fs::set_permissions(made, fs::Permissions::from_mode(0o600))
}

/// Whether a file made by [`make_like`], with its owner and its mode, has all that the other has.
pub fn is_like(there: &Path, made: &Path) -> io::Result<bool> {
    system::is_like(there, made)
}

/// The access lists are extended attributes here.
#[cfg(target_os = "linux")]
mod system {
    use std::collections::BTreeMap;
    use std::ffi::{CStr, CString};
    use std::fs::File;
    use std::io;
    use std::path::Path;

    use rustix::fs::{
        XattrFlags, getxattr, getxattr_query, listxattr, listxattr_query, removexattr, setxattr,
    };
    use rustix::io::Errno;

    pub fn make_like(there: &Path, made: &Path) -> io::Result<()> {
        File::create_new(made)?;
        let (wanted, has) = (attributes(there)?, attributes(made)?);
        // The access list last: it can take from its owner the right to write, which the others
        // need. What cannot be set may be the same already: compared once all is done.
        let is_list = |name: &CStr| name.to_bytes().starts_with(b"system.");
        for lists in [false, true] {
            for (name, value) in wanted.iter().filter(|(name, _)| is_list(name) == lists) {
                let _ = setxattr(made, name.as_c_str(), value, XattrFlags::empty());
            }
        }
        // A directory can give an access list to each new file.
        for name in has.keys().filter(|name| !wanted.contains_key(*name)) {
            let _ = removexattr(made, name.as_c_str());
        }
        Ok(())
    }

    pub fn is_like(there: &Path, made: &Path) -> io::Result<bool> {
        Ok(attributes(there)? == attributes(made)?)
    }

    fn attributes(path: &Path) -> io::Result<BTreeMap<CString, Vec<u8>>> {
        let mut names = match listxattr_query(path) {
            Ok(size) => vec![0; size],
            // A disk without them.
            Err(Errno::NOTSUP) => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        if !names.is_empty() {
            let size = listxattr(path, &mut names[..])?;
            names.truncate(size);
        }
        let mut attributes = BTreeMap::new();
        for name in names.split_inclusive(|byte| *byte == 0) {
            let name = CStr::from_bytes_with_nul(name).map_err(io::Error::other)?;
            let mut value = vec![0; getxattr_query(path, name)?];
            if !value.is_empty() {
                let size = getxattr(path, name, &mut value[..])?;
                value.truncate(size);
            }
            attributes.insert(name.to_owned(), value);
        }
        Ok(attributes)
    }
}

/// A clone has them all; nothing else gives an access list without a program or `unsafe`.
#[cfg(target_os = "macos")]
mod system {
    use std::fs::File;
    use std::io;
    use std::path::Path;

    use rustix::fs::{CWD, CloneFlags, fclonefileat};
    use rustix::io::Errno;

    /// `CLONE_ACL`: refused by a system that does not have it.
    const WITH_ACCESS_LIST: CloneFlags = CloneFlags::from_bits_retain(4);

    pub fn make_like(there: &Path, made: &Path) -> io::Result<()> {
        let flags = CloneFlags::NOFOLLOW | CloneFlags::NOOWNERCOPY | WITH_ACCESS_LIST;
        fclonefileat(File::open(there)?, CWD, made, flags).map_err(|error| match error {
            Errno::NOTSUP | Errno::OPNOTSUPP | Errno::NOSYS | Errno::INVAL | Errno::XDEV => {
                io::ErrorKind::Unsupported.into()
            }
            error => error.into(),
        })
    }

    pub fn is_like(_: &Path, _: &Path) -> io::Result<bool> {
        Ok(true)
    }
}
