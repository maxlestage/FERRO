//! What Homebrew leaves behind when it is stopped, or when another one works at the same
//! moment; and what it remembers of the packages that FERRO changes.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value};

use crate::BrewError;
use crate::fs::{failed, is_real_dir, remove_any, write_atomically};
use crate::prefix::Prefix;
use crate::receipt;
use crate::survey::{busy, locked};

/// What it opened before it puts it in place: a Homebrew at work may still need it.
const OPENED: [&str; 2] = ["var/homebrew/tmp/.cellar", "var/homebrew/tmp/.caskroom"];
/// What the version that it installs again is called meanwhile.
const ASIDE: &str = ".reinstall";
/// After that long, nobody works on it any more.
const ABANDONED: Duration = Duration::from_secs(3600);
/// More than what it remembers of thousands of packages.
const LARGEST: u64 = 256 << 20;

/// One thing that serves nothing.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Halfway {
    pub path: PathBuf,
    /// The package in whose directory it is.
    pub package: Option<String>,
}

/// What Homebrew opened and did not put in place, the version it put aside to install it
/// again, and the second copy of a package that it put inside the first one, because that one
/// came while it was downloading its own.
pub fn halfway(prefix: &Prefix) -> Vec<Halfway> {
    let mut all = Vec::new();
    // It holds the locks of what it is changing or downloading.
    if busy(prefix).is_empty() {
        for place in OPENED.map(|place| prefix.root().join(place)) {
            let paths = inside(&place).into_iter().filter(|path| is_abandoned(path));
            all.extend(paths.map(|path| Halfway {
                path,
                package: None,
            }));
        }
    }
    for package in prefix.all() {
        let name = &package.keg.name;
        for keg in prefix.kegs(name) {
            let aside = format!("{}{ASIDE}", keg.version);
            let twice = keg.path.join(&keg.version);
            let aside = Some(keg.path.with_file_name(aside)).filter(|path| is_keg(path));
            // As it was opened: Homebrew wrote the receipt of the one it is in.
            let recipe = twice.join(".brew").join(format!("{name}.rb"));
            let twice = Some(twice).filter(|path| is_real_dir(path) && recipe.is_file());
            all.extend(aside.into_iter().chain(twice).map(|path| Halfway {
                path,
                package: Some(name.clone()),
            }));
        }
    }
    all.sort_by(|a, b| a.path.cmp(&b.path));
    all
}

/// Whether this version is one that Homebrew put aside, while the version itself is there.
pub fn is_aside(prefix: &Prefix, name: &str, version: &str) -> bool {
    let of = version.strip_suffix(ASIDE);
    of.is_some_and(|version| is_keg(&prefix.keg(name, version).path))
}

/// Removes one that [`halfway`] found.
pub fn remove(prefix: &Prefix, one: &Halfway) -> Result<(), BrewError> {
    let _locks = locked(prefix, one.package.as_slice())?;
    remove_any(&one.path).map_err(failed("remove", &one.path))
}

fn inside(directory: &Path) -> Vec<PathBuf> {
    if !is_real_dir(directory) {
        return Vec::new();
    }
    let entries = fs::read_dir(directory).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).collect()
}

fn is_keg(path: &Path) -> bool {
    is_real_dir(path) && path.join(receipt::FILE).is_file()
}

fn is_abandoned(path: &Path) -> bool {
    let written = path.symlink_metadata().and_then(|meta| meta.modified());
    let age = written.ok().and_then(|written| written.elapsed().ok());
    age.is_some_and(|age| age > ABANDONED)
}

/// Makes Homebrew look again at the libraries that the package `name` loads: it remembers
/// them by the directory of the package, and would believe what it saw of the one before.
pub fn forget_linkage(cache: &Path, prefix: &Prefix, name: &str) -> Result<(), BrewError> {
    let path = cache.join("linkage.json");
    let usual = |meta: fs::Metadata| meta.is_file() && meta.len() <= LARGEST;
    if !path.symlink_metadata().is_ok_and(usual) {
        return Ok(());
    }
    let content = fs::read(&path).map_err(failed("read", &path))?;
    // Homebrew makes nothing of what it cannot read either.
    let Ok(mut known) = serde_json::from_slice::<Map<String, Value>>(&content) else {
        return Ok(());
    };
    let before = known.len();
    let rack = prefix.rack(name);
    known.retain(|keg, _| Path::new(keg).parent() != Some(&rack));
    if known.len() == before {
        return Ok(());
    }
    write_atomically(&path, Value::Object(known).to_string().as_bytes())
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use ferro_testkit::TempDir;

    use super::*;

    fn keg(path: &Path) {
        fs::create_dir_all(path).unwrap();
        fs::write(path.join(receipt::FILE), "{}").unwrap();
    }

    fn paths(prefix: &Prefix) -> Vec<String> {
        let root = prefix.root();
        let short = |one: Halfway| one.path.strip_prefix(root).unwrap().display().to_string();
        halfway(prefix).into_iter().map(short).collect()
    }

    #[test]
    fn what_an_interrupted_homebrew_leaves_is_found_and_removed() {
        let dir = TempDir::new("halfway");
        let prefix = Prefix::new(dir.path());
        let at = |path: &str| dir.path().join(path);
        for path in [
            "Cellar/tool/1.0",
            "Cellar/tool/1.0.reinstall",
            // The only one there is.
            "Cellar/alone/2.0.reinstall",
            "var/homebrew/tmp/.cellar/old--1/1.0",
            "var/homebrew/tmp/.cellar/new--1/1.0",
        ] {
            keg(&at(path));
        }
        fs::create_dir_all(at("Cellar/tool/1.0/1.0/.brew")).unwrap();
        fs::write(at("Cellar/tool/1.0/1.0/.brew/tool.rb"), "").unwrap();
        // A directory of the package, and not the package again.
        fs::create_dir_all(at("Cellar/other/3")).unwrap();
        keg(&at("Cellar/other/3"));
        fs::create_dir_all(at("Cellar/other/3/3")).unwrap();
        let old = fs::File::open(at("var/homebrew/tmp/.cellar/old--1")).unwrap();
        old.set_modified(SystemTime::now() - 2 * ABANDONED).unwrap();

        let own = ["Cellar/tool/1.0/1.0", "Cellar/tool/1.0.reinstall"];
        let all = [own[0], own[1], "var/homebrew/tmp/.cellar/old--1"];
        assert_eq!(paths(&prefix), all);
        assert!(is_aside(&prefix, "tool", "1.0.reinstall"));
        assert!(!is_aside(&prefix, "alone", "2.0.reinstall") && !is_aside(&prefix, "tool", "1.0"));
        // A Homebrew works on something: what it opened is its own.
        let lock = locked(&prefix, &["elsewhere".to_owned()]).unwrap();
        assert_eq!(paths(&prefix), own);
        drop(lock);
        // And what it works on stays.
        let lock = locked(&prefix, &["tool".to_owned()]).unwrap();
        let first = &halfway(&prefix)[0];
        assert!(remove(&prefix, first).is_err() && first.path.is_dir());
        drop(lock);

        for one in halfway(&prefix) {
            remove(&prefix, &one).unwrap();
        }
        assert!(paths(&prefix).is_empty());
        for left in [
            "Cellar/tool/1.0/INSTALL_RECEIPT.json",
            "Cellar/alone/2.0.reinstall",
            "Cellar/other/3/3",
            "var/homebrew/tmp/.cellar/new--1",
        ] {
            assert!(at(left).exists(), "{left}");
        }
    }

    #[test]
    fn homebrew_looks_again_at_what_changed() {
        let dir = TempDir::new("linkage-cache");
        let prefix = Prefix::new(dir.path());
        let file = dir.path().join("linkage.json");
        // Nothing is made for one who has none.
        forget_linkage(dir.path(), &prefix, "tool").unwrap();
        assert!(!file.exists());
        fs::write(&file, "not this").unwrap();
        forget_linkage(dir.path(), &prefix, "tool").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "not this");

        let key = |name: &str| prefix.keg(name, "1.0").path.display().to_string();
        let known = serde_json::json!({ key("tool"): { "a": 1 }, key("tool-more"): { "b": 2 } });
        fs::write(&file, known.to_string()).unwrap();
        forget_linkage(dir.path(), &prefix, "tool").unwrap();
        let left: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(left, serde_json::json!({ key("tool-more"): { "b": 2 } }));
    }
}
