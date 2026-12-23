//! Two builds of the same source, compared: what is there, what each file holds, its
//! permissions, where its links lead.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::causes::{Explanation, dates, explain, times, window, zip_dates};
use crate::toolchain::Record;

/// What a build made, and how when it is known.
#[derive(Clone, Copy, Debug)]
pub struct Side<'a> {
    pub directory: &'a Path,
    pub record: Option<&'a Record>,
}

/// What is not the same.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Difference {
    /// Made by the first build only.
    OnlyFirst { path: String },
    /// Made by the second build only.
    OnlySecond { path: String },
    /// A file, a directory or a link, and something else in the other build.
    Type {
        path: String,
        first: &'static str,
        second: &'static str,
    },
    /// Its permissions.
    Mode {
        path: String,
        first: String,
        second: String,
    },
    /// Where it leads.
    Link {
        path: String,
        first: String,
        second: String,
    },
    Content {
        path: String,
        #[serde(flatten)]
        explanation: Explanation,
    },
}

impl Difference {
    pub fn path(&self) -> &str {
        match self {
            Difference::OnlyFirst { path }
            | Difference::OnlySecond { path }
            | Difference::Type { path, .. }
            | Difference::Mode { path, .. }
            | Difference::Link { path, .. }
            | Difference::Content { path, .. } => path,
        }
    }
}

#[derive(PartialEq, Eq)]
enum Node {
    File { path: PathBuf, mode: u32 },
    Directory { mode: u32 },
    Link { target: PathBuf },
}

impl Node {
    fn kind(&self) -> &'static str {
        match self {
            Node::File { .. } => "a file",
            Node::Directory { .. } => "a directory",
            Node::Link { .. } => "a link",
        }
    }
}

/// Everything under `directory`, by path inside it.
fn nodes(directory: &Path) -> io::Result<BTreeMap<String, Node>> {
    let mut nodes = BTreeMap::new();
    let mut pending = vec![(String::new(), directory.to_path_buf())];
    while let Some((prefix, directory)) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let path = entry.path();
            let relative = format!("{prefix}{}", entry.file_name().to_string_lossy());
            let meta = fs::symlink_metadata(&path)?;
            let mode = meta.permissions().mode() & 0o7777;
            let node = if meta.file_type().is_symlink() {
                Node::Link {
                    target: fs::read_link(&path)?,
                }
            } else if meta.is_dir() {
                pending.push((format!("{relative}/"), path));
                Node::Directory { mode }
            } else {
                Node::File { path, mode }
            };
            nodes.insert(relative, node);
        }
    }
    Ok(nodes)
}

/// How many files and links are under `directory`.
pub fn count(directory: &Path) -> io::Result<usize> {
    let nodes = nodes(directory)?;
    let files = nodes
        .values()
        .filter(|n| !matches!(n, Node::Directory { .. }));
    Ok(files.count())
}

/// Compares what two builds made, file by file.
pub fn compare(first: Side<'_>, second: Side<'_>) -> io::Result<Vec<Difference>> {
    let (one, mut other) = (nodes(first.directory)?, nodes(second.directory)?);
    let mut differences = Vec::new();
    for (path, node) in one {
        let Some(twin) = other.remove(&path) else {
            differences.push(Difference::OnlyFirst { path });
            continue;
        };
        match (&node, &twin) {
            (Node::Link { target: a }, Node::Link { target: b }) => {
                if a != b {
                    differences.push(Difference::Link {
                        path,
                        first: a.display().to_string(),
                        second: b.display().to_string(),
                    });
                }
            }
            (Node::Directory { mode: a }, Node::Directory { mode: b }) => {
                differences.extend(modes(&path, *a, *b));
            }
            (Node::File { path: a, mode: m }, Node::File { path: b, mode: n }) => {
                differences.extend(modes(&path, *m, *n));
                let (a, b) = (fs::read(a)?, fs::read(b)?);
                if a != b {
                    let explanation = explain(&a, &b, (first.record, second.record));
                    differences.push(Difference::Content { path, explanation });
                }
            }
            _ => differences.push(Difference::Type {
                path,
                first: node.kind(),
                second: twin.kind(),
            }),
        }
    }
    let new = other
        .into_keys()
        .map(|path| Difference::OnlySecond { path });
    differences.extend(new);
    differences.sort_by(|a, b| a.path().cmp(b.path()));
    Ok(differences)
}

fn modes(path: &str, first: u32, second: u32) -> Option<Difference> {
    (first != second).then(|| Difference::Mode {
        path: path.to_owned(),
        first: format!("{first:04o}"),
        second: format!("{second:04o}"),
    })
}

/// Whether what `mine` has of other than `first` in the file `path` is only what the
/// two new builds, `first` and `second`, do not agree on either: the same causes, each
/// time the only ones, or bytes that are not the same for them. When it cannot be shown,
/// it is not said.
pub fn only_unstable(
    mine: Side<'_>,
    first: Side<'_>,
    second: Side<'_>,
    path: &str,
) -> io::Result<bool> {
    let read = |side: Side<'_>| -> io::Result<Option<Vec<u8>>> {
        let path = side.directory.join(path);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => fs::read(path).map(Some),
            _ => Ok(None),
        }
    };
    let (Some(a), Some(b), Some(c)) = (read(mine)?, read(first)?, read(second)?) else {
        return Ok(false);
    };
    if a.len() == b.len() && b.len() == c.len() {
        let mut bytes = a.iter().zip(&b).zip(&c);
        if bytes.all(|((a, b), c)| a == b || b != c) {
            return Ok(true);
        }
    }
    let known = explain(&b, &c, (first.record, second.record));
    let found = explain(&a, &b, (mine.record, first.record));
    let same = found
        .causes
        .iter()
        .all(|cause| known.causes.contains(cause));
    Ok(known.complete && found.complete && same)
}

/// What two builds that give the same files do not show, and that another day or
/// another machine would: the path of the build, which FERRO makes the same for every
/// isolated build of Linux, the date of today and the minute, which both builds share,
/// and the directories of the user.
pub fn hidden(side: Side<'_>) -> io::Result<Vec<String>> {
    let mut notes = Vec::new();
    let Some(record) = side.record else {
        return Ok(notes);
    };
    let today = record.started_at / 86_400;
    let personal = personal();
    for (name, node) in nodes(side.directory)? {
        let Node::File { path, .. } = node else {
            continue;
        };
        let data = fs::read(path)?;
        let holds = |text: &String| contains(&data, text.as_bytes());
        // `rustc` writes other names in their place, where it can: a path that is there is
        // one it could not replace (`env!`), or that another compiler wrote.
        if let Some(path) = record.paths.iter().find(|p| holds(p)) {
            notes.push(format!(
                "{name} holds the path of its build ({path}): the same for every build isolated by bubblewrap, another one elsewhere"
            ));
        }
        if let Some(path) = personal.iter().find(|p| holds(p)) {
            notes.push(format!(
                "{name} holds a directory of your home ({path}): built by another user, it may not be the same"
            ));
        }
        // With its year only: `Dec 23` alone is in many a text.
        let year = &ferro_model::format_date(i64::try_from(today * 86_400).unwrap_or(0))[..4];
        let written = dates(today);
        let mut full = written.iter().filter(|d| d.contains(year));
        let day = full.find(|d| holds(d)).cloned().or_else(|| {
            let mut zipped = zip_dates(&data).into_iter();
            let found = zipped.any(|(_, at)| at / 86_400 == today);
            let iso = written.last().filter(|_| found)?;
            Some(format!("{iso}, of a file in an archive"))
        });
        if let Some(date) = day {
            // Its source may be what the date comes from.
            let doubt = if record.source_date / 86_400 == today {
                ", which is also that of its source: if it is that of the build, another day gives another file"
            } else {
                ": built another day, it may not be the same"
            };
            notes.push(format!("{name} holds the date of today ({date}){doubt}"));
        } else if let Some(time) = minute(&data, record) {
            notes.push(format!(
                "{name} holds {time}, the hour and minute of its build: built another time, it may not be the same"
            ));
        }
    }
    Ok(notes)
}

/// The time of the build, without its seconds, in `data`.
fn minute(data: &[u8], record: &Record) -> Option<String> {
    times(data, &window(record))
        .into_iter()
        .map(|range| String::from_utf8_lossy(&data[range]).into_owned())
        .find(|text| text.contains(':'))
}

/// The directories of the user's home a build is shown: those of its tools.
fn personal() -> Vec<String> {
    let var = |name: &str| std::env::var_os(name).unwrap_or_default();
    let home = PathBuf::from(var("HOME"));
    let mut found: Vec<String> = std::env::split_paths(&var("PATH"))
        .chain(crate::rustup_home())
        .filter(|path| home.parent().is_some() && *path != home && path.starts_with(&home))
        .map(|path| path.display().to_string())
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Whether `data` holds `text`.
fn contains(data: &[u8], text: &[u8]) -> bool {
    !text.is_empty() && data.windows(text.len()).any(|w| w == text)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use ferro_testkit::TempDir;

    use super::*;

    #[test]
    fn two_trees_are_compared_by_name_content_permissions_and_link() {
        let dir = TempDir::new("compare");
        let (one, other) = (dir.path().join("one"), dir.path().join("other"));
        for (tree, text, mode, target, extra) in [
            (&one, "a", 0o755, "tool", "first"),
            (&other, "b", 0o644, "data", "second"),
        ] {
            fs::create_dir_all(tree.join("share/empty")).unwrap();
            for name in ["same", "tool", "data", extra] {
                fs::write(tree.join(name), "x").unwrap();
                fs::set_permissions(tree.join(name), fs::Permissions::from_mode(0o644)).unwrap();
            }
            fs::set_permissions(tree.join("tool"), fs::Permissions::from_mode(mode)).unwrap();
            fs::write(tree.join("share/text"), text).unwrap();
            symlink("same", tree.join("steady")).unwrap();
            symlink(target, tree.join("alias")).unwrap();
        }
        fs::write(one.join("thing"), "").unwrap();
        fs::create_dir(other.join("thing")).unwrap();
        let side = |directory| Side {
            directory,
            record: None,
        };
        let found = compare(side(&one), side(&other)).unwrap();
        let paths: Vec<&str> = found.iter().map(Difference::path).collect();
        assert_eq!(
            paths,
            ["alias", "first", "second", "share/text", "thing", "tool"]
        );
        assert_eq!(
            found[0],
            Difference::Link {
                path: "alias".to_owned(),
                first: "tool".to_owned(),
                second: "data".to_owned(),
            }
        );
        assert!(matches!(found[1], Difference::OnlyFirst { .. }));
        assert!(matches!(found[2], Difference::OnlySecond { .. }));
        assert!(matches!(found[3], Difference::Content { .. }));
        assert!(matches!(found[4], Difference::Type { .. }));
        assert_eq!(
            found[5],
            Difference::Mode {
                path: "tool".to_owned(),
                first: "0755".to_owned(),
                second: "0644".to_owned(),
            }
        );
        assert_eq!(compare(side(&one), side(&one)).unwrap(), []);
        assert_eq!(count(&one).unwrap(), 8);
    }
}
