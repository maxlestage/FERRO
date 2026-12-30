//! An installed cask taken from a prefix to another: what is in the `Caskroom`, and the links
//! that lead there. The application itself, in `/Applications`, does not move.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::fs::{failed, is_link, is_real_dir, move_any, normalize, present, write_atomically};
use crate::{BrewError, Prefix};

/// Where a cask has links, and where the versions that are held are.
const PLACES: [&str; 5] = ["bin", "sbin", "etc", "share", "var/homebrew/pinned_casks"];
/// What is longer is not a script.
const SCRIPT: u64 = 1024 * 1024;

/// Whether a cask is recorded in `prefix`.
pub fn any(prefix: &Prefix) -> bool {
    let rooms = fs::read_dir(prefix.root().join("Caskroom"));
    let mut rooms = rooms.into_iter().flatten().flatten();
    rooms.any(|room| !is_link(&room.path()) && is_real_dir(&room.path().join(".metadata")))
}

/// Takes the cask `token` of `from` to `to`. Its links are made first, and what it says of its
/// place is written; then it moves, in one step. Stopped before, it is still among those of
/// `from`, and this goes on.
/// Returns what was in the way of a link there, which stays.
pub fn relocate(from: &Prefix, to: &Prefix, token: &str) -> Result<Vec<PathBuf>, BrewError> {
    let (old, new) = (from.root(), to.root());
    let (room, there) = (rooms(from).join(token), rooms(to).join(token));
    if present(&there) {
        return Err(BrewError::Refused(format!(
            "{token} is in {} too, already: `ferro brew uninstall` takes one of them away",
            new.display()
        )));
    }
    let mut leads = vec![room.clone()];
    outside(&room, old, &mut leads);
    let mut links = Vec::new();
    for place in PLACES {
        find(&old.join(place), &leads, &mut links);
    }
    // The names it had before.
    let former = fs::read_dir(rooms(from)).into_iter().flatten().flatten();
    links.extend(
        former
            .map(|entry| entry.path())
            .filter(|path| is_link(path) && lead(path) == room),
    );

    let mut in_the_way = Vec::new();
    for link in &links {
        let (Ok(within), Ok(target)) = (link.strip_prefix(old), fs::read_link(link)) else {
            continue;
        };
        let (at, target) = (new.join(within), renamed(&target, old, new));
        if present(&at) {
            if fs::read_link(&at).ok().as_ref() != Some(&target) {
                in_the_way.push(at);
            }
            continue;
        }
        let parent = at.parent().unwrap_or(new);
        fs::create_dir_all(parent).map_err(failed("create", parent))?;
        ferro_platform::symlink(&target, &at).map_err(failed("link", &at))?;
    }
    fs::create_dir_all(rooms(to)).map_err(failed("create", &rooms(to)))?;
    rewrite(&room, old, new)?;
    move_any(&room, &there).map_err(failed("move", &room))?;
    for link in &links {
        // It leads nowhere now.
        let _ = fs::remove_file(link);
    }
    Ok(in_the_way)
}

fn rooms(prefix: &Prefix) -> PathBuf {
    prefix.root().join("Caskroom")
}

/// `path`, in the new place when it was in the old one.
fn renamed(path: &Path, old: &Path, new: &Path) -> PathBuf {
    match path.strip_prefix(old) {
        Ok(within) => new.join(within),
        Err(_) => path.to_path_buf(),
    }
}

/// Where a link says it leads, one step away.
fn lead(link: &Path) -> PathBuf {
    let target = fs::read_link(link).unwrap_or_default();
    normalize(&link.parent().unwrap_or(link).join(target))
}

fn entries(directory: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(directory).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).collect()
}

/// What the links of the versions of a cask lead to, out of the prefix: its application.
fn outside(directory: &Path, prefix: &Path, leads: &mut Vec<PathBuf>) {
    for path in entries(directory) {
        if is_link(&path) {
            let lead = lead(&path);
            if !lead.starts_with(prefix)
                && lead.parent().is_some_and(|above| above.parent().is_some())
            {
                leads.push(lead);
            }
        } else if is_real_dir(&path) && path.extension().is_none_or(|kind| kind != "app") {
            outside(&path, prefix, leads);
        }
    }
}

fn find(directory: &Path, leads: &[PathBuf], links: &mut Vec<PathBuf>) {
    for path in entries(directory) {
        if is_link(&path) {
            let lead = lead(&path);
            if leads.iter().any(|one| lead.starts_with(one)) {
                links.push(path);
            }
        } else if is_real_dir(&path) {
            find(&path, leads, links);
        }
    }
}

/// Names the new place where the old one was named: in links, in what is recorded of the cask
/// and in the scripts made to run it.
fn rewrite(directory: &Path, old: &Path, new: &Path) -> Result<(), BrewError> {
    let recorded = directory
        .components()
        .any(|part| part.as_os_str() == ".metadata");
    for path in entries(directory) {
        if is_link(&path) {
            let target = fs::read_link(&path).map_err(failed("read", &path))?;
            if target.starts_with(old) {
                let again = || -> io::Result<()> {
                    fs::remove_file(&path)?;
                    ferro_platform::symlink(&renamed(&target, old, new), &path)
                };
                again().map_err(failed("link", &path))?;
            }
        } else if is_real_dir(&path) {
            // What is signed is not touched.
            if path.extension().is_none_or(|kind| kind != "app") {
                rewrite(&path, old, new)?;
            }
        } else if path
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() <= SCRIPT)
        {
            let content = fs::read(&path).map_err(failed("read", &path))?;
            let Ok(text) = String::from_utf8(content) else {
                continue;
            };
            let named = format!("{}/", old.display());
            if (recorded || text.starts_with("#!")) && text.contains(&named) {
                let text = text.replace(&named, &format!("{}/", new.display()));
                write_atomically(&path, text.as_bytes())?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use ferro_testkit::TempDir;

    use super::*;

    #[test]
    fn a_cask_moves_with_what_leads_to_it() {
        let dir = TempDir::new("moved");
        let root = dir.path().canonicalize().unwrap();
        let (old, new) = (root.join("old"), root.join("new"));
        let apps = root.join("Applications");
        let write = |path: &Path, text: &str| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        let link = |target: &Path, path: &Path| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            symlink(target, path).unwrap();
        };
        let room = old.join("Caskroom/x");
        write(&apps.join("X.app/x"), "x");
        write(&room.join("1/tool"), "tool");
        let script =
            |root: &Path| format!("#!/bin/sh\nexec {}/Caskroom/x/1/tool\n", root.display());
        write(&room.join("1/x.sh"), &script(&old));
        let record = |root: &Path| format!("{{\"target\": \"{}/bin/x\"}}", root.display());
        write(&room.join(".metadata/r.json"), &record(&old));
        write(&old.join("packages/mine"), "mine");
        link(&apps.join("X.app"), &room.join("1/X.app"));
        link(&room.join("1/x.sh"), &old.join("bin/x"));
        link(&apps.join("X.app/x"), &old.join("bin/app"));
        link(&old.join("packages/mine"), &old.join("bin/mine"));
        link(
            Path::new("../../../Caskroom/x/1"),
            &old.join("var/homebrew/pinned_casks/x"),
        );
        link(Path::new("x"), &old.join("Caskroom/former"));
        write(&new.join("bin/app"), "someone else's");

        let (from, to) = (Prefix::new(&old), Prefix::new(&new));
        assert!(any(&from) && !any(&to));
        assert_eq!(relocate(&from, &to, "x").unwrap(), [new.join("bin/app")]);
        assert!(any(&to) && !any(&from));
        let read = |path: &str| fs::read_to_string(new.join(path)).unwrap();
        assert_eq!(read("bin/x"), script(&new));
        assert_eq!(read("Caskroom/x/.metadata/r.json"), record(&new));
        assert_eq!(read("Caskroom/x/1/X.app/x"), "x");
        assert_eq!(read("var/homebrew/pinned_casks/x/tool"), "tool");
        assert_eq!(read("Caskroom/former/1/tool"), "tool");
        assert_eq!(read("bin/app"), "someone else's");
        assert!(present(&old.join("bin/mine")) && !present(&old.join("bin/x")));
        relocate(&from, &to, "x").unwrap_err();
    }
}
