//! `ferro watch`: the installed packages kept under watch. A first look records,
//! for each file of each package, what the file system says of it (size, time of
//! change, permissions); each next look compares, and digests again only the files
//! that changed: a file whose SHA-256 is no longer the one recorded at installation
//! is reported, once, as are files gone, files added, commands that no longer lead
//! into their package, and packages installed, upgraded or removed meanwhile. A
//! file put back as it was is reported too.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;

use crate::{Error, Ferro};

/// What the file system says of a file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    mode: u32,
}

fn stamp(path: &Path) -> Option<Stamp> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    Some(Stamp {
        len: meta.len(),
        modified: meta.modified().ok(),
        mode: meta.permissions().mode(),
    })
}

/// One package, as last seen.
#[derive(Clone, Debug, Default)]
struct Seen {
    version: String,
    /// Each file: its stamp, and whether it was last reported as changed.
    files: BTreeMap<String, (Option<Stamp>, bool)>,
    /// Files found that were not installed, already reported.
    unexpected: BTreeSet<String>,
    /// Commands already reported as leading elsewhere.
    commands: BTreeSet<String>,
}

/// What the watch has seen so far.
#[derive(Clone, Debug, Default)]
pub struct Watch {
    /// The packages watched; empty: all of them.
    names: Vec<String>,
    seen: BTreeMap<String, Seen>,
}

/// Something that happened to an installed package.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct WatchEvent {
    /// When it was seen (seconds since 1970).
    pub at: i64,
    pub package: String,
    /// `modified`, `missing`, `unexpected`, `restored`, `command`, `installed`,
    /// `upgraded` or `removed`.
    pub kind: &'static str,
    /// The file (inside the package), the command, or the version.
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
}

impl WatchEvent {
    /// A change to what was installed (as opposed to an operation of FERRO).
    pub fn is_tampering(&self) -> bool {
        matches!(self.kind, "modified" | "missing" | "unexpected" | "command")
    }
}

/// What FERRO records of a file: the SHA-256 of its content, or `link:<target>` for
/// a symbolic link (as `ferro verify` reads it).
fn digest_of(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(path).ok()?;
        return Some(format!("link:{}", target.display()));
    }
    let digest = ferro_security::hash_plain_file(path).ok()?;
    Some(digest.map_or(ferro_security::NOT_A_FILE.to_owned(), |d| d.to_string()))
}

/// Every regular file under `directory`, relative to it.
fn files_under(directory: &Path) -> BTreeSet<String> {
    fn walk(root: &Path, directory: &Path, found: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                walk(root, &path, found);
            } else if let Ok(relative) = path.strip_prefix(root) {
                found.insert(relative.to_string_lossy().into_owned());
            }
        }
    }
    let mut found = BTreeSet::new();
    walk(directory, directory, &mut found);
    found
}

impl Ferro {
    /// Starts watching the packages named (all of them when none is): what is
    /// there now is what the next looks compare with. Files already different from
    /// what was installed are reported by the first look.
    pub fn watch_start(&self, names: &[String]) -> Result<(Watch, Vec<WatchEvent>), Error> {
        for name in names {
            if self.db.installed(name)?.is_none() {
                return Err(Error::Install(
                    ferro_installer::InstallError::NotInstalled { name: name.clone() },
                ));
            }
        }
        let mut watch = Watch {
            names: names.to_vec(),
            seen: BTreeMap::new(),
        };
        let events = self.watch_look(&mut watch, true)?;
        Ok((watch, events))
    }

    /// Looks again: what changed since the last look.
    pub fn watch_next(&self, watch: &mut Watch) -> Result<Vec<WatchEvent>, Error> {
        self.watch_look(watch, false)
    }

    fn watch_look(&self, watch: &mut Watch, first: bool) -> Result<Vec<WatchEvent>, Error> {
        let at = ferro_db::now();
        let mut events = Vec::new();
        let event = |package: &str, kind, path: String, expected, actual| WatchEvent {
            at,
            package: package.to_owned(),
            kind,
            path,
            expected,
            actual,
        };
        let installed: Vec<_> = self
            .db
            .all_installed()?
            .into_iter()
            .filter(|p| watch.names.is_empty() || watch.names.contains(&p.name))
            .collect();

        // Packages removed meanwhile.
        let present: BTreeSet<&str> = installed.iter().map(|p| p.name.as_str()).collect();
        let gone: Vec<String> = watch
            .seen
            .keys()
            .filter(|name| !present.contains(name.as_str()))
            .cloned()
            .collect();
        for name in gone {
            let seen = watch.seen.remove(&name).unwrap_or_default();
            events.push(event(&name, "removed", seen.version, None, None));
        }

        for package in &installed {
            let directory = self.paths.package_dir(&package.name, &package.version);
            let recorded: BTreeMap<String, String> = self
                .db
                .files(&package.name)?
                .into_iter()
                .map(|f| (f.path, f.digest))
                .collect();
            let seen = match watch.seen.get_mut(&package.name) {
                Some(seen) if seen.version == package.version => seen,
                previous => {
                    if !first {
                        let kind = if previous.is_some() {
                            "upgraded"
                        } else {
                            "installed"
                        };
                        let before = previous.map(|s| s.version.clone());
                        events.push(event(
                            &package.name,
                            kind,
                            package.version.clone(),
                            before,
                            None,
                        ));
                    }
                    watch.seen.insert(
                        package.name.clone(),
                        Seen {
                            version: package.version.clone(),
                            ..Seen::default()
                        },
                    );
                    watch.seen.get_mut(&package.name).expect("just inserted")
                }
            };

            // Its files: digested again only when the file system says they changed.
            let is_compiled = |path: &str| {
                ferro_installer::compiled_by_python(&directory, path, |p| recorded.contains_key(p))
            };
            for (path, digest) in &recorded {
                let file = directory.join(path);
                let now = stamp(&file);
                let (before, reported) = seen.files.get(path).copied().unwrap_or((None, false));
                let known = seen.files.contains_key(path);
                if known && now == before {
                    continue;
                }
                let changed = match now {
                    None => Some(("missing", None)),
                    Some(_) => match digest_of(&file) {
                        Some(actual) if actual == *digest => None,
                        // Python wrote it again.
                        Some(_) if is_compiled(path) => None,
                        Some(actual) => Some(("modified", Some(actual))),
                        None => Some(("missing", None)),
                    },
                };
                match changed {
                    Some((kind, actual)) => {
                        // A file that changes again is reported again.
                        events.push(event(
                            &package.name,
                            kind,
                            path.clone(),
                            Some(digest.clone()),
                            actual,
                        ));
                        seen.files.insert(path.clone(), (now, true));
                    }
                    None => {
                        if reported {
                            events.push(event(
                                &package.name,
                                "restored",
                                path.clone(),
                                Some(digest.clone()),
                                None,
                            ));
                        }
                        seen.files.insert(path.clone(), (now, false));
                    }
                }
            }

            // Files that were not installed.
            for path in files_under(&directory) {
                let unexpected = !recorded.contains_key(&path) && !is_compiled(&path);
                if unexpected && seen.unexpected.insert(path.clone()) {
                    events.push(event(&package.name, "unexpected", path, None, None));
                }
            }

            // Its commands lead into it (not while it is in quarantine).
            if self.db.quarantine(&package.name)?.is_none() {
                for command in &package.bins {
                    let link = self.paths.bin().join(command);
                    let target = std::fs::read_link(&link).ok();
                    let inside = target
                        .as_ref()
                        .is_some_and(|t| crate::is_inside(t, &directory));
                    if inside {
                        seen.commands.remove(command);
                    } else if seen.commands.insert(command.clone()) {
                        events.push(event(
                            &package.name,
                            "command",
                            format!("bin/{command}"),
                            Some(directory.display().to_string()),
                            target.map(|t| t.display().to_string()),
                        ));
                    }
                }
            }
        }
        Ok(events)
    }
}
