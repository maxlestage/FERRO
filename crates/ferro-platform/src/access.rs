//! What a file has beside its content, its mode and its owner: access lists and extended
//! attributes, for the one that is to take its place.

use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use rustix::fs::{
    XattrFlags, getxattr, getxattr_query, listxattr, listxattr_query, removexattr, setxattr,
};
use rustix::io::Errno;

/// What a file does not have of the one whose place it is to take.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct NotKept {
    /// As it is said to a person: `its access list`, `its attribute user.team`.
    pub what: Vec<String>,
    /// Without the access list there was, it could be written by somebody who could not write
    /// the other one.
    pub opens: bool,
}

/// Makes a file, that only this user can read and write yet, with what another one has, as far
/// as this user and this disk can: [`not_kept`] says the rest, once its owner and its mode are
/// set. What it holds is still to be written. Nothing may be under its name.
pub fn make_like(there: &Path, made: &Path) -> io::Result<()> {
    if !system::cloned(there, made)? {
        File::create_new(made)?;
        // A directory can give an access list to each new file.
        system::without_list(made);
        let (wanted, has) = (attributes(there)?, attributes(made)?);
        // The access list last: it can take from its owner the right to write, which the others
        // need. What cannot be set may be the same already: compared once all is done.
        for lists in [false, true] {
            for (name, value) in wanted.iter().filter(|(name, _)| is_list(name) == lists) {
                if let Some(value) = value {
                    let _ = setxattr(made, name.as_c_str(), value, XattrFlags::empty());
                }
            }
        }
        for name in has.keys().filter(|name| !wanted.contains_key(*name)) {
            let _ = removexattr(made, name.as_c_str());
        }
    }
    fs::set_permissions(made, fs::Permissions::from_mode(0o600))
}

/// What a file made by [`make_like`], with its owner and its mode, does not have of the other.
pub fn not_kept(there: &Path, made: &Path) -> io::Result<NotKept> {
    let (wanted, has) = (attributes(there)?, attributes(made)?);
    let mut not_kept = NotKept::default();
    let names: std::collections::BTreeSet<&CString> = wanted.keys().chain(has.keys()).collect();
    for name in names {
        let same =
            matches!((wanted.get(name), has.get(name)), (Some(Some(a)), Some(Some(b))) if a == b);
        if !same && !is_list(name) {
            let name = name.to_string_lossy();
            not_kept.what.push(format!("its attribute {name}"));
        }
    }
    if let Some(opens) = system::list_not_kept(there, made, &wanted, &has)? {
        not_kept.what.push("its access list".to_owned());
        not_kept.opens = opens;
    }
    Ok(not_kept)
}

/// Those of Linux are extended attributes, which only the system names so.
fn is_list(name: &CStr) -> bool {
    name.to_bytes().starts_with(b"system.")
}

/// By their name; `None`: this user may not read it.
type Attributes = BTreeMap<CString, Option<Vec<u8>>>;

fn attributes(path: &Path) -> io::Result<Attributes> {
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
    let value = |name: &CStr| {
        let mut value = vec![0; getxattr_query(path, name)?];
        if !value.is_empty() {
            let size = getxattr(path, name, &mut value[..])?;
            value.truncate(size);
        }
        Ok::<_, Errno>(value)
    };
    let mut attributes = BTreeMap::new();
    for name in names.split_inclusive(|byte| *byte == 0) {
        let name = CStr::from_bytes_with_nul(name).map_err(io::Error::other)?;
        if !system::IS_ITS_OWN.contains(&name.to_bytes()) {
            attributes.insert(name.to_owned(), value(name).ok());
        }
    }
    Ok(attributes)
}

#[cfg(target_os = "linux")]
mod system {
    use std::ffi::CStr;
    use std::io;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use super::{Attributes, is_list};

    const LIST: &CStr = c"system.posix_acl_access";
    pub const IS_ITS_OWN: [&[u8]; 0] = [];

    pub fn cloned(_: &Path, _: &Path) -> io::Result<bool> {
        Ok(false)
    }

    /// It is an attribute, which goes with the others.
    pub fn without_list(_: &Path) {}

    /// Whether an access list was not kept, and then whether the file is open to more users.
    pub fn list_not_kept(
        _: &Path,
        made: &Path,
        wanted: &Attributes,
        has: &Attributes,
    ) -> io::Result<Option<bool>> {
        let lists = |all: &Attributes| -> Attributes {
            let lists = all.iter().filter(|(name, _)| is_list(name));
            lists.map(|(a, b)| (a.clone(), b.clone())).collect()
        };
        let (wanted, has) = (lists(wanted), lists(has));
        if wanted == has && wanted.values().all(Option::is_some) {
            return Ok(None);
        }
        // Only this kind can be read, and only a file without any is judged by its mode.
        let only = wanted.len() == 1 && has.is_empty();
        let list = wanted.get(LIST).and_then(Option::as_deref);
        let mode = std::fs::metadata(made)?.permissions().mode();
        Ok(Some(match list {
            Some(list) if only => opens(list, mode),
            _ => true,
        }))
    }

    /// Whether a file with this mode alone can be written by somebody this list does not let.
    pub fn opens(list: &[u8], mode: u32) -> bool {
        const WRITE: u16 = 2;
        let mut entries = Vec::new();
        for entry in list.get(4..).unwrap_or_default().chunks(8) {
            let [a, b, c, d, ..] = *entry else {
                return true;
            };
            entries.push((u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d])));
        }
        let of = |wanted: u16| entries.iter().find(|(tag, _)| *tag == wanted);
        let mask = of(0x10).map_or(WRITE, |(_, may)| *may);
        // `true`: some of those that the entries with this tag are about cannot write.
        let kept_out = |wanted: u16, mask: u16| {
            let mut those = entries.iter().filter(|(tag, _)| *tag == wanted);
            those.any(|(_, may)| may & mask & WRITE == 0)
        };
        let (group, others) = (mode & 0o020 != 0, mode & 0o002 != 0);
        let (user_named, group_named) = (kept_out(0x02, mask), kept_out(0x08, mask));
        (group && kept_out(0x04, mask))
            || (others && kept_out(0x20, WRITE))
            || ((group || others) && (user_named || group_named))
    }

    #[cfg(test)]
    mod tests {
        use super::opens;

        #[test]
        fn a_mode_can_open_what_a_list_closed() {
            let list = |entries: &[(u16, u16)]| {
                let mut list = 2u32.to_le_bytes().to_vec();
                for (tag, may) in entries {
                    list.extend([tag.to_le_bytes(), may.to_le_bytes(), [0; 2], [0; 2]].concat());
                }
                list
            };
            // A reader that is named: nobody more can write without the list.
            let reader = list(&[(1, 6), (2, 4), (4, 4), (0x10, 4), (0x20, 0)]);
            assert!(!opens(&reader, 0o640));
            // A writer that is named: the mode shows what the mask lets, and not the group.
            let writer = list(&[(1, 6), (2, 6), (4, 4), (0x10, 6), (0x20, 0)]);
            assert!(opens(&writer, 0o660));
            let both = list(&[(1, 6), (2, 6), (4, 6), (0x10, 6), (0x20, 0)]);
            assert!(!opens(&both, 0o660));
            // Somebody that is kept out, of those the mode lets write.
            let out = list(&[(1, 6), (2, 0), (4, 6), (0x10, 6), (0x20, 6)]);
            assert!(opens(&out, 0o666));
            assert!(opens(b"\x02\0\0\0?", 0o600));
        }
    }
}

/// A clone has them all; nothing else gives an access list without a program or `unsafe`.
#[cfg(target_os = "macos")]
mod system {
    use std::ffi::OsStr;
    use std::fs::File;
    use std::io;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use rustix::fs::{CWD, CloneFlags, fclonefileat};
    use rustix::io::Errno;

    use super::Attributes;

    /// `CLONE_ACL`: refused by a system that does not have it.
    const WITH_ACCESS_LIST: CloneFlags = CloneFlags::from_bits_retain(4);
    /// What the system writes itself, for each file.
    pub const IS_ITS_OWN: [&[u8]; 3] = [
        b"com.apple.provenance",
        b"com.apple.macl",
        b"com.apple.lastuseddate#PS",
    ];

    /// `false`: this disk, or this user, cannot.
    pub fn cloned(there: &Path, made: &Path) -> io::Result<bool> {
        let flags = CloneFlags::NOFOLLOW | CloneFlags::NOOWNERCOPY | WITH_ACCESS_LIST;
        let Ok(there) = File::open(there) else {
            return Ok(false);
        };
        match fclonefileat(there, CWD, made, flags) {
            Ok(()) => Ok(true),
            Err(Errno::EXIST) => Err(io::ErrorKind::AlreadyExists.into()),
            // What stops it is met again by the file that is made instead.
            Err(_) => Ok(false),
        }
    }

    pub fn without_list(made: &Path) {
        let mut chmod = Command::new("/bin/chmod");
        chmod.arg("-N").arg(made).stdin(Stdio::null());
        // One that stays is seen afterwards.
        let _ = chmod.output();
    }

    /// Whether an access list was not kept, and then whether the file is open to more users.
    pub fn list_not_kept(
        there: &Path,
        made: &Path,
        _: &Attributes,
        _: &Attributes,
    ) -> io::Result<Option<bool>> {
        let (wanted, has) = (list(there)?, list(made)?);
        if wanted == has {
            return Ok(None);
        }
        // One that lets in more is lost without harm.
        let denies = wanted.iter().any(|entry| !entry.contains(" allow "));
        Ok(Some(denies || !has.is_empty()))
    }

    /// The entries of the list, as `ls` writes them: ` 0: user:bob allow read,write`.
    fn list(path: &Path) -> io::Result<Vec<String>> {
        let mut ls = Command::new("/bin/ls");
        // By its name alone: that of its directory is not read back.
        let directory = path.parent().unwrap_or(Path::new("/"));
        ls.current_dir(directory).args(["-led", "--"]);
        ls.arg(path.file_name().unwrap_or(OsStr::new(".")));
        ls.env("LC_ALL", "C").stdin(Stdio::null());
        let shown = ls.output()?;
        if !shown.status.success() {
            let said = String::from_utf8_lossy(&shown.stderr);
            return Err(io::Error::other(format!("ls: {}", said.trim())));
        }
        let shown = String::from_utf8_lossy(&shown.stdout);
        let entries = shown.lines().skip(1);
        let entries = entries.map(|line| line.trim().to_owned());
        Ok(entries.filter(|line| !line.is_empty()).collect())
    }
}
