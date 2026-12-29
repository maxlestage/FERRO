//! What Homebrew downloaded and kept: it goes by the rules of `brew cleanup`, since nobody
//! else removes it once FERRO works in its place.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::BrewError;
use crate::fs::{failed, is_real_dir, remove_any};
use crate::version::compare;

/// After that many days, a download goes whatever it is.
pub const MAX_AGE: u64 = 120;
/// The same of what was written while something was compiled, and of what has no version.
const MONTH: u64 = 30;
/// Before that, somebody may still be downloading it.
const RECENT: Duration = Duration::from_secs(3600);
/// What the names of archives end with.
const ENDINGS: [&str; 12] = [
    ".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tgz", ".zip", ".gz", ".xz", ".bz2", ".zst",
    ".git", ".json",
];

/// What is to go.
#[derive(Clone, Debug)]
pub struct Rules<'a> {
    /// The downloads of what is not installed too.
    pub scrub: bool,
    /// Only what is older, in days, and all that is.
    pub prune: Option<u64>,
    /// What goes in any case once it is older, in days.
    pub max_age: u64,
    /// Of these packages and applications alone, when it is said.
    pub only: Option<&'a [String]>,
}

/// What is known of a package or of an application.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Known {
    pub installed: Vec<String>,
    /// The version of the catalog.
    pub latest: Option<String>,
}

/// One download, or the notes of a compilation.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Kept {
    pub path: PathBuf,
    pub bytes: u64,
    /// The file it leads to, which nothing else names.
    #[serde(skip)]
    target: Option<PathBuf>,
}

/// The downloads in the cache of Homebrew that are to go, and the notes in `logs`. `known`: by
/// name, a package or (`true`) an application.
pub fn stale(
    cache: &Path,
    logs: &Path,
    rules: &Rules,
    known: &mut dyn FnMut(&str, bool) -> Option<Known>,
) -> Vec<Kept> {
    let downloads = cache.join("downloads");
    let (mut going, mut staying) = (Vec::new(), HashSet::new());
    for (directory, is_cask) in [(cache.to_path_buf(), false), (cache.join("Cask"), true)] {
        for path in inside(&directory) {
            let target = target(&path, &downloads);
            match is_stale(&path, is_cask, rules, known) {
                true => going.push((path, target)),
                false => staying.extend(target),
            }
        }
    }
    let mut counted = HashSet::new();
    let mut all: Vec<Kept> = going
        .into_iter()
        .map(|(path, target)| {
            let target = target.filter(|target| !staying.contains(target));
            let own = target
                .as_ref()
                .filter(|target| counted.insert((*target).clone()));
            let bytes = weight(own.unwrap_or(&path));
            Kept {
                path,
                bytes,
                target,
            }
        })
        .collect();
    // Those that nothing names any more.
    for path in inside(&downloads) {
        let is_its = name(&path).split_once("--").is_some_and(|(digest, _)| {
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
        });
        if is_its
            && !staying.contains(&path)
            && !counted.contains(&path)
            && changed(&path).is_some_and(|at| age(at) > RECENT)
        {
            let bytes = weight(&path);
            all.push(Kept {
                path,
                bytes,
                target: None,
            });
        }
    }
    if rules.only.is_none() {
        let days = rules.prune.unwrap_or(rules.max_age).min(MONTH);
        let old = inside(logs).into_iter();
        let old = old.filter(|path| is_real_dir(path) && is_older(path, days));
        all.extend(old.map(|path| Kept {
            bytes: weight(&path),
            path,
            target: None,
        }));
    }
    all.sort_by(|a, b| a.path.cmp(&b.path));
    all
}

/// Removes one that [`stale`] found.
pub fn remove(kept: &Kept) -> Result<(), BrewError> {
    for path in std::iter::once(&kept.path).chain(&kept.target) {
        remove_any(path).map_err(failed("remove", path))?;
    }
    Ok(())
}

fn is_stale(
    path: &Path,
    is_cask: bool,
    rules: &Rules,
    known: &mut dyn FnMut(&str, bool) -> Option<Known>,
) -> bool {
    let file = name(path);
    let Some((of, version)) = file.split_once("--") else {
        return false;
    };
    let (of, is_manifest) = match of.strip_suffix("_bottle_manifest") {
        Some(of) if !is_cask => (of, true),
        _ => (of, false),
    };
    if of.is_empty() || of.starts_with('.') {
        return false;
    }
    if rules
        .only
        .is_some_and(|only| !only.iter().any(|name| name == of))
    {
        return false;
    }
    if file.ends_with(".incomplete") {
        return changed(path).is_some_and(|at| age(at) > RECENT);
    }
    let days = rules.prune.unwrap_or(rules.max_age);
    if !path.exists() || is_older(path, days) {
        return true;
    }
    // The copy of a repository goes by its age alone.
    if rules.prune.is_some() || path.is_dir() {
        return false;
    }
    let Some(known) = known(of, is_cask) else {
        return false;
    };
    let Some(latest) = &known.latest else {
        return false;
    };
    let is_there = known.installed.contains(latest);
    if is_cask {
        let rest = version.strip_prefix(latest.as_str());
        return !rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
            || rules.scrub && !is_there
            || latest == "latest" && is_older(path, MONTH);
    }
    // A part of its sources, or a correction to them.
    if version.contains("--") {
        return rules.scrub && !is_there;
    }
    let ending = ENDINGS
        .iter()
        .find_map(|ending| version.strip_suffix(ending));
    let version = ending.unwrap_or(version);
    // `1.2-1`: the version 1.2, compiled once more.
    let compiled = version.rsplit_once('-').filter(|(_, times)| {
        is_manifest && !times.is_empty() && times.bytes().all(|b| b.is_ascii_digit())
    });
    let is = |one: &String| one == version || compiled.is_some_and(|(version, _)| one == version);
    if known.installed.iter().any(is) {
        return false;
    }
    match is(latest) {
        true => rules.scrub && !is_there,
        false => is_there || rules.scrub || compare(version, latest) == Ordering::Less,
    }
}

/// The file among the downloads that this link leads to.
fn target(link: &Path, downloads: &Path) -> Option<PathBuf> {
    let to = fs::read_link(link).ok()?;
    let to = link.parent()?.join(to);
    let real = |directory: &Path| directory.canonicalize().ok();
    let is_there = real(to.parent()?)? == real(downloads)?;
    is_there.then(|| to.file_name().map(|name| downloads.join(name)))?
}

fn name(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
}

fn inside(directory: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(directory).into_iter().flatten().flatten();
    let mut all: Vec<PathBuf> = entries.map(|entry| entry.path()).collect();
    all.sort();
    all
}

/// When it was last touched, itself or its content. A download may have the date that its
/// server gave it.
fn changed(path: &Path) -> Option<SystemTime> {
    let meta = path.metadata().or_else(|_| path.symlink_metadata()).ok()?;
    let at = |seconds: i64| UNIX_EPOCH + Duration::from_secs(seconds.try_into().unwrap_or(0));
    Some(at(meta.mtime()).max(at(meta.ctime())))
}

fn age(at: SystemTime) -> Duration {
    at.elapsed().unwrap_or_default()
}

fn is_older(path: &Path, days: u64) -> bool {
    let day = Duration::from_secs(24 * 3600);
    let limit = day.saturating_mul(u32::try_from(days).unwrap_or(u32::MAX));
    days == 0 || changed(path).is_some_and(|at| age(at) > limit)
}

fn weight(path: &Path) -> u64 {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_dir() => inside(path).iter().map(|path| weight(path)).sum(),
        Ok(meta) => meta.len(),
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{File, FileTimes};
    use std::os::unix::fs::symlink;

    use ferro_testkit::TempDir;

    use super::*;

    struct Cache(TempDir);

    impl Cache {
        /// `jq` 1.8 is installed and the latest; `lua` 5.4 is, not 5.5; `old` is not.
        fn new() -> Cache {
            let cache = Cache(TempDir::new("downloads"));
            fs::create_dir_all(cache.0.path().join("downloads")).unwrap();
            fs::create_dir_all(cache.0.path().join("Cask")).unwrap();
            cache
        }

        fn add(&self, link: &str) {
            let digest = format!("{:064x}", link.len() * 7 + usize::from(link.as_bytes()[0]));
            let file = format!("{digest}--{}", link.rsplit('/').next().unwrap());
            let root = self.0.path();
            fs::write(root.join("downloads").join(&file), "1234").unwrap();
            let up = if link.contains('/') { "../" } else { "" };
            symlink(format!("{up}downloads/{file}"), root.join(link)).unwrap();
        }

        fn stale(&self, scrub: bool, prune: Option<u64>, only: Option<&[String]>) -> Vec<Kept> {
            let mut known = |name: &str, is_cask: bool| {
                let (installed, latest): (&[&str], _) = match (name, is_cask) {
                    ("jq", false) => (&["1.8"], "1.8"),
                    ("lua", false) => (&["5.4"], "5.5"),
                    ("old", false) => (&[], "2.0"),
                    ("font", true) => (&["3.1"], "3.1"),
                    ("app", true) => (&[], "7"),
                    _ => return None,
                };
                Some(Known {
                    installed: installed.iter().map(|&v| v.to_owned()).collect(),
                    latest: Some(latest.to_owned()),
                })
            };
            let max_age = MAX_AGE;
            let rules = Rules {
                scrub,
                prune,
                max_age,
                only,
            };
            let (cache, logs) = (self.0.path(), self.0.path().join("Logs"));
            stale(cache, &logs, &rules, &mut known)
        }

        fn names(&self, scrub: bool, prune: Option<u64>) -> Vec<String> {
            let found = self.stale(scrub, prune, None);
            found
                .iter()
                .map(|kept| name(&kept.path).to_owned())
                .collect()
        }
    }

    #[test]
    fn downloads_go_by_what_is_installed_and_what_is_published() {
        let cache = Cache::new();
        for link in [
            "jq--1.7",
            "jq--1.8",
            "jq_bottle_manifest--1.7-2",
            "jq_bottle_manifest--1.8-1",
            "lua--5.3",
            "lua--5.4",
            "lua--5.5",
            "lua--5.5.tar.gz",
            "old--1.9",
            "old--2.0",
            "old--patch--abc.diff",
            "mine--0.1",
            "Cask/font--3.0.zip",
            "Cask/font--3.1.zip",
            "Cask/app--7.dmg",
        ] {
            cache.add(link);
        }
        fs::write(cache.0.path().join("descriptions.json"), "{}").unwrap();
        let usual = [
            "font--3.0.zip",
            "jq--1.7",
            "jq_bottle_manifest--1.7-2",
            "lua--5.3",
            "old--1.9",
        ];
        assert_eq!(cache.names(false, None), usual);
        let scrubbed = [
            "app--7.dmg",
            "font--3.0.zip",
            "jq--1.7",
            "jq_bottle_manifest--1.7-2",
            "lua--5.3",
            "lua--5.5",
            "lua--5.5.tar.gz",
            "old--1.9",
            "old--2.0",
            "old--patch--abc.diff",
        ];
        assert_eq!(cache.names(true, None), scrubbed);
        assert_eq!(cache.names(true, Some(3)), [""; 0]);
        let only = ["jq".to_owned()];
        assert_eq!(cache.stale(false, None, Some(&only)).len(), 2);

        for kept in cache.stale(false, None, None) {
            assert_eq!(kept.bytes, 4);
            remove(&kept).unwrap();
        }
        assert_eq!(cache.names(false, None), [""; 0]);
        let left = |place: &str| inside(&cache.0.path().join(place)).len();
        assert_eq!((left("downloads"), left("Cask")), (10, 2));
        // All of them, but what is no download.
        assert_eq!(cache.names(false, Some(0)).len(), 10);
        cache
            .stale(false, Some(0), None)
            .iter()
            .for_each(|kept| remove(kept).unwrap());
        assert_eq!((left("downloads"), left("Cask")), (0, 0));
        assert!(cache.0.path().join("descriptions.json").exists());
    }

    #[test]
    fn a_file_that_two_links_name_stays_with_the_second() {
        let cache = Cache::new();
        cache.add("jq--1.7");
        let root = cache.0.path();
        let to = fs::read_link(root.join("jq--1.7")).unwrap();
        symlink(&to, root.join("jq--1.8")).unwrap();
        let [one] = cache.stale(false, None, None).try_into().unwrap();
        remove(&one).unwrap();
        assert!(root.join("jq--1.8").exists());
        // One that leads elsewhere takes nothing with it.
        let mine = root.join("mine.txt");
        fs::write(&mine, "mine").unwrap();
        symlink(&mine, root.join("jq--1.6")).unwrap();
        let [one] = cache.stale(false, None, None).try_into().unwrap();
        remove(&one).unwrap();
        assert!(mine.exists() && !root.join("jq--1.6").is_symlink());
    }

    #[test]
    fn what_is_being_downloaded_stays() {
        let cache = Cache::new();
        let downloads = cache.0.path().join("downloads");
        let digest = "ab".repeat(32);
        for file in [
            format!("{digest}--jq--1.8.incomplete"),
            "notes--mine".into(),
        ] {
            fs::write(downloads.join(file), "1").unwrap();
        }
        fs::write(cache.0.path().join("jq--1.8.incomplete"), "1").unwrap();
        assert_eq!(cache.names(true, None), [""; 0]);
        // A date that its server gave it says nothing: it came now.
        cache.add("jq--1.8");
        let file = File::open(cache.0.path().join("jq--1.8")).unwrap();
        let old = SystemTime::now() - Duration::from_secs(400 * 24 * 3600);
        file.set_times(FileTimes::new().set_modified(old)).unwrap();
        assert_eq!(cache.names(false, None), [""; 0]);
    }
}
