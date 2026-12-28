//! The file of a policy, written where another one was: a team can share it, and each of them
//! still reads or changes it afterwards as its owner decided.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
use std::path::Path;

use super::machine::beside;
use crate::Error;

/// Writes it whole beside the one that is there, then puts it in its place in one step: one cut
/// short could still be a policy, with fewer rules. Returns what could not be kept of the file
/// that was there: its owner, its group, its access list, its attributes.
pub(super) fn write(path: &Path, text: &str) -> Result<Vec<String>, Error> {
    replace(path, text).map_err(|source| Error::Io {
        action: "write",
        path: path.display().to_string(),
        source,
    })
}

fn replace(path: &Path, text: &str) -> io::Result<Vec<String>> {
    // What is not a file has nothing to keep.
    let there = fs::metadata(path).ok().filter(fs::Metadata::is_file);
    let made = beside(path, |made| match there {
        Some(_) => ferro_platform::make_like(path, made),
        None => OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(made)
            .map(drop),
    });
    let (made, ()) = made.map_err(|error| told(error, path))?;
    let put = || {
        // On the disk before it takes the place of the other.
        ferro_platform::write_flushed(&made, text)?;
        match &there {
            Some(there) => keep(path, there, &made),
            None => Ok(Vec::new()),
        }
    };
    let put = put().and_then(|lost| match fs::rename(&made, path) {
        Ok(()) => Ok(lost),
        Err(error) => Err(told(error, path)),
    });
    if put.is_err() {
        let _ = fs::remove_file(&made);
    }
    put
}

/// Gives the file that was `made` the owner, the group and the mode of the one that is `there`,
/// at `path`. Returns what cannot be kept, and refuses when more users could then write it.
fn keep(path: &Path, there: &fs::Metadata, made: &Path) -> io::Result<Vec<String>> {
    let mut lost = Vec::new();
    // Each on its own: a user can give a file to a group of theirs, and to nobody else.
    let _ = chown(made, None, Some(there.gid()));
    let _ = chown(made, Some(there.uid()), None);
    let now = fs::metadata(made)?;
    if now.uid() != there.uid() {
        // A directory that lets a user replace it does not make it theirs.
        if let Err(error) = OpenOptions::new().write(true).open(path) {
            return Err(refused(
                error.kind(),
                &format!(
                    "it is that of user {}, and you may not write it",
                    there.uid()
                ),
            ));
        }
        lost.push(format!("its owner (user {})", there.uid()));
    }
    let mut mode = there.permissions().mode();
    if now.gid() != there.gid() {
        let group = format!("its group (group {})", there.gid());
        // This other group is let do what everybody is.
        let more = mode & 0o070 & !((mode & 0o007) << 3);
        if more & 0o020 != 0 {
            return Err(opened(&group));
        }
        mode &= !more;
        lost.push(group);
    }
    fs::set_permissions(made, fs::Permissions::from_mode(mode))?;
    let not_kept = ferro_platform::not_kept(path, made)?;
    if not_kept.opens {
        return Err(opened(&not_kept.what.join(" and ")));
    }
    lost.extend(not_kept.what);
    Ok(lost)
}

fn opened(what: &str) -> io::Error {
    let why =
        format!("{what} cannot be kept, and others could then write it: ask its owner to apply it");
    refused(ErrorKind::PermissionDenied, &why)
}

fn refused(kind: ErrorKind, why: &str) -> io::Error {
    io::Error::new(kind, why)
}

/// Says why another file cannot take its place, when what is around it is what refuses.
fn told(error: io::Error, path: &Path) -> io::Error {
    let why = match error.kind() {
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => format!(
            "you cannot replace it in {}",
            path.parent().unwrap_or(path).display()
        ),
        ErrorKind::ResourceBusy => {
            "it is mounted there on its own: change it where it comes from".to_owned()
        }
        _ => return error,
    };
    let why = format!("{why} ({error}), and a policy is never written over the one there is");
    refused(error.kind(), &why)
}
