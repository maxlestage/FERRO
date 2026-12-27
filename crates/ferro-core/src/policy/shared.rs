//! The file of a policy, written where another one was: a team can share it, and each of them
//! still reads or changes it afterwards as its owner decided.

use std::fs;
use std::io::{self, ErrorKind};
use std::os::unix::fs::{MetadataExt, chown};
use std::path::Path;

use crate::Error;

/// Writes it in one step where that leaves its mode, its owner, its group, its access list and
/// its attributes as they were, and in place otherwise. One cut short in between is no policy: it is refused when it is read.
pub(super) fn write(path: &Path, text: &str) -> Result<(), Error> {
    let written = match replace(path, text) {
        Ok(true) => Ok(()),
        Ok(false) => ferro_platform::write_flushed(path, text),
        Err(error) if path.is_file() && is_only_there(&error) => {
            ferro_platform::write_flushed(path, text)
        }
        Err(error) => Err(error),
    };
    written.map_err(|source| Error::Io {
        action: "write",
        path: path.display().to_string(),
        source,
    })
}

/// Whether the directory is what refuses, and not the file: this user cannot write in it, or
/// the file is mounted there on its own, as containers do.
fn is_only_there(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::PermissionDenied | ErrorKind::ResourceBusy | ErrorKind::ReadOnlyFilesystem
    )
}

/// Puts a new file in its place; `false`, with nothing changed, when this user cannot give it
/// all that the one that is there has.
fn replace(path: &Path, text: &str) -> io::Result<bool> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temporary = path.with_file_name(format!(".{name}.ferro.tmp"));
    // What is not a file has nothing to keep.
    let there = fs::metadata(path).ok().filter(fs::Metadata::is_file);
    let put = || {
        if there.is_some() {
            match ferro_platform::make_like(path, &temporary) {
                Err(error) if error.kind() == ErrorKind::Unsupported => return Ok(false),
                made => made?,
            }
        }
        // On the disk before it takes the place of the other.
        ferro_platform::write_flushed(&temporary, text)?;
        if let Some(there) = &there {
            let whose = |meta: &fs::Metadata| (meta.uid(), meta.gid());
            // Each on its own: a user can give a file to a group of theirs, and to nobody else.
            let _ = chown(&temporary, None, Some(there.gid()));
            let _ = chown(&temporary, Some(there.uid()), None);
            if whose(&fs::metadata(&temporary)?) != whose(there) {
                return Ok(false);
            }
            fs::set_permissions(&temporary, there.permissions())?;
            if !matches!(ferro_platform::is_like(path, &temporary), Ok(true)) {
                return Ok(false);
            }
        }
        fs::rename(&temporary, path)?;
        Ok(true)
    };
    let put = put();
    if !matches!(put, Ok(true)) {
        let _ = fs::remove_file(&temporary);
    }
    put
}
