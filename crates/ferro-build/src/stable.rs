//! The same conditions for every build: where it sees itself, which date it is told,
//! which language, time zone and permissions it runs with. What a machine, a user or a
//! moment would otherwise leave in the files it makes.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use crate::Step;

/// Where every build isolated by bubblewrap sees its directory, its temporary directory
/// and the Cargo cache, wherever they are on the disk.
pub(crate) const SEEN: [&str; 3] = ["/ferro/build", "/ferro/tmp", "/ferro/cargo"];

/// The date a build is told when its source has none: 1 January 1980, the first one a
/// `.zip` can hold.
const NO_DATE: u64 = 315_532_800;

/// A directory a build may write: where it is on the disk, and where the build sees it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Place {
    pub(crate) real: PathBuf,
    pub(crate) seen: PathBuf,
}

impl Place {
    /// A directory the build sees where it is.
    pub(crate) fn at(real: PathBuf) -> Place {
        Place {
            seen: real.clone(),
            real,
        }
    }
}

/// The date given to a build (`SOURCE_DATE_EPOCH`): that of the newest file of its
/// source.
pub fn source_date(newest: Option<u64>) -> u64 {
    newest.unwrap_or(0).max(NO_DATE)
}

/// The variables that are the same on every machine.
pub(crate) fn variables(source_date: u64) -> Vec<(&'static str, String)> {
    // The one that exists everywhere: macOS has no `C.UTF-8` before 15.
    let locale = if cfg!(target_os = "macos") {
        "en_US.UTF-8"
    } else {
        "C.UTF-8"
    };
    let mut variables = vec![
        ("LANG", locale.to_owned()),
        ("LC_ALL", locale.to_owned()),
        ("TZ", "UTC".to_owned()),
        ("SOURCE_DATE_EPOCH", source_date.to_string()),
        ("USER", "ferro".to_owned()),
        ("LOGNAME", "ferro".to_owned()),
        ("TERM", "dumb".to_owned()),
    ];
    if cfg!(target_os = "macos") {
        // `ar` and `ld` of Apple: no dates in archives, nor of them in programs.
        variables.push(("ZERO_AR_DATE", "1".to_owned()));
    }
    variables
}

/// The flags that keep the real paths of a build out of what `rustc` makes, for
/// `CARGO_BUILD_RUSTFLAGS`: added to those of the package, which win when it has some
/// for its target. `None` when the build sees the same paths everywhere already, or
/// when a path has a space, which the variable cannot hold.
pub(crate) fn rust_flags(places: &[Place]) -> Option<OsString> {
    let mut flags = Vec::new();
    for (place, stable) in places.iter().zip(SEEN) {
        if place.seen != place.real {
            return None;
        }
        let path = place.real.to_str().filter(|p| !p.contains([' ', '=']))?;
        flags.push(format!("--remap-path-prefix={path}={stable}"));
    }
    (!flags.is_empty()).then(|| flags.join(" ").into())
}

/// `step`, run with the usual permissions for new files, whatever those of the user.
pub(crate) fn with_umask(step: &Step) -> Step {
    let mut args = ["-c", "umask 022; exec \"$@\"", "sh"]
        .map(str::to_owned)
        .to_vec();
    args.push(step.program.clone());
    args.extend(step.args.iter().cloned());
    Step {
        program: "/bin/sh".to_owned(),
        args,
        network: step.network,
    }
}

/// The names of `directory`, in the order the disk lists them.
fn listed(directory: &Path) -> std::io::Result<Vec<OsString>> {
    fs::read_dir(directory)?
        .map(|entry| Ok(entry?.file_name()))
        .collect()
}

/// Puts the entries of `directory`, and of those under it, back in the opposite order,
/// for a file system that lists them in the order they came. `true` when that changed
/// the order of some: ext4, among others, sorts them its own way.
pub fn list_otherwise(directory: &Path) -> std::io::Result<bool> {
    let names = listed(directory)?;
    let aside = directory.with_extension("ferro-order");
    fs::create_dir(&aside)?;
    let mut changed = false;
    for name in names.iter().rev() {
        let path = directory.join(name);
        if fs::symlink_metadata(&path)?.is_dir() {
            changed |= list_otherwise(&path)?;
        }
        fs::rename(&path, aside.join(name))?;
    }
    fs::remove_dir(directory)?;
    fs::rename(&aside, directory)?;
    Ok(changed || listed(directory)? != names)
}
