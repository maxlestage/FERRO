//! A prefix laid out as Homebrew's: the packages in `Cellar/<name>/<version>`, the
//! version in use at `opt/<name>`, and links to their files in `bin`, `lib`,
//! `share`… It may be Homebrew's own, which FERRO shares with it: what is on disk is
//! the only truth, and it is read again each time.

use std::fs;
use std::path::{Path, PathBuf};

use crate::fs::{failed, is_link, is_real_dir, normalize, present, resolved};
use crate::{BrewError, Receipt, Tag, version};

/// The directories every prefix has, kept even when empty.
pub const DIRECTORIES: [&str; 8] = [
    "bin",
    "etc",
    "include",
    "lib",
    "sbin",
    "share",
    "opt",
    "var/homebrew/linked",
];

/// Whether `name` can be a package's: what Homebrew accepts, and safe as the name of
/// a directory.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with(['.', '-'])
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-' | b'.' | b'@'))
}

/// Whether `version` can be the name of a package's directory. Some casks have digests
/// in theirs, of 140 characters and more.
pub fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 200
        && !version.starts_with('.')
        && version
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'/' | b'\\' | b'"' | b'\'' | b'`'))
}

/// An installed version of a package ("keg").
#[derive(Clone, PartialEq, Eq, Debug, Hash)]
pub struct Keg {
    pub name: String,
    /// With its revision.
    pub version: String,
    pub path: PathBuf,
}

impl Keg {
    pub fn receipt(&self) -> Option<Receipt> {
        Receipt::read(&self.path)
    }
}

/// An installed package, with the version in use.
#[derive(Clone, PartialEq, Debug)]
pub struct Installed {
    pub keg: Keg,
    pub receipt: Receipt,
    /// Its commands and libraries are in the prefix, not only under `opt`.
    pub linked: bool,
    /// Kept at this version.
    pub pinned: Option<String>,
    /// The other versions still there, oldest first.
    pub others: Vec<String>,
    /// Its files are there, and nothing leads to them: what installed it was stopped before
    /// it was ready to run. Whoever installs or unlinks a package leaves it in `opt`.
    pub halfway: bool,
}

impl Installed {
    /// Its name, with its source when that is not Homebrew's own: `acme/tools/app`.
    pub fn full_name(&self) -> String {
        match self.receipt.tap() {
            Some(tap) if tap != "homebrew/core" => format!("{tap}/{}", self.keg.name),
            _ => self.keg.name.clone(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Prefix {
    root: PathBuf,
    cellar: PathBuf,
}

impl Prefix {
    /// The prefix at `root`, an absolute path.
    pub fn new(root: &Path) -> Prefix {
        let root = normalize(root);
        Prefix {
            cellar: root.join("Cellar"),
            root,
        }
    }

    /// One whose packages are elsewhere (`/usr/local/Homebrew/Cellar`, once).
    pub fn with_cellar(root: &Path, cellar: &Path) -> Prefix {
        Prefix {
            root: normalize(root),
            cellar: normalize(cellar),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn cellar(&self) -> &Path {
        &self.cellar
    }

    /// Whether it is where Homebrew installs by default, where every bottle works.
    pub fn is_default(&self, tag: &Tag) -> bool {
        self.root == Path::new(tag.default_prefix()) && self.cellar == self.root.join("Cellar")
    }

    /// `Cellar/<name>`, all the versions of a package.
    pub fn rack(&self, name: &str) -> PathBuf {
        self.cellar.join(name)
    }

    pub fn keg(&self, name: &str, version: &str) -> Keg {
        Keg {
            name: name.to_owned(),
            version: version.to_owned(),
            path: self.rack(name).join(version),
        }
    }

    pub fn opt(&self, name: &str) -> PathBuf {
        self.root.join("opt").join(name)
    }

    /// The link that says a package is linked in the prefix.
    pub fn linked_record(&self, name: &str) -> PathBuf {
        self.root.join("var/homebrew/linked").join(name)
    }

    pub fn pin_record(&self, name: &str) -> PathBuf {
        self.root.join("var/homebrew/pinned").join(name)
    }

    /// Where packages are prepared, out of Homebrew's sight and on the same disk.
    pub fn staging(&self) -> PathBuf {
        self.cellar.join(".ferro")
    }

    /// The directories every prefix has, those only macOS uses included, each after
    /// the one it is in.
    pub fn directories() -> impl Iterator<Item = &'static str> {
        let own = ["Cellar", "Caskroom", "Frameworks", "var", "var/homebrew"];
        own.into_iter().chain(DIRECTORIES)
    }

    /// Creates the directories every prefix has.
    pub fn prepare(&self) -> Result<(), BrewError> {
        for dir in DIRECTORIES {
            let path = self.root.join(dir);
            fs::create_dir_all(&path).map_err(failed("create", &path))?;
        }
        if cfg!(target_os = "macos") {
            let path = self.root.join("Frameworks");
            fs::create_dir_all(&path).map_err(failed("create", &path))?;
        }
        fs::create_dir_all(&self.cellar).map_err(failed("create", &self.cellar))
    }

    /// The names of the packages installed, sorted.
    pub fn names(&self) -> Vec<String> {
        let mut names = self.racks();
        names.retain(|name| !self.kegs(name).is_empty());
        names
    }

    /// Those of the directories of packages, sorted; there may be nothing in one.
    fn racks(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.cellar)
            .into_iter()
            .flatten()
            .flatten()
            // A link is the former name of a package.
            .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| valid_name(name))
            .collect();
        names.sort();
        names
    }

    /// The versions of a package there are, oldest first. One without a receipt is
    /// what an interrupted installation left: not installed.
    pub fn kegs(&self, name: &str) -> Vec<Keg> {
        if !valid_name(name) || !is_real_dir(&self.rack(name)) {
            return Vec::new();
        }
        let mut kegs: Vec<Keg> = fs::read_dir(self.rack(name))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|version| valid_version(version))
            .map(|version| self.keg(name, &version))
            .filter(|keg| keg.path.join(crate::receipt::FILE).is_file())
            .collect();
        // Most have one version: its receipt says nothing about an order.
        if kegs.len() < 2 {
            return kegs;
        }
        kegs.sort_by(|a, b| a.version.cmp(&b.version));
        let found = kegs
            .into_iter()
            .map(|keg| (keg.receipt().map_or(0, |r| r.version_scheme()), keg));
        // One by one: for some versions the order of Homebrew goes round in a circle,
        // which a sort does not accept.
        let mut kegs: Vec<(u32, Keg)> = Vec::new();
        for (scheme, keg) in found {
            let after = kegs.iter().rposition(|(s, k)| {
                s.cmp(&scheme)
                    .then_with(|| version::compare(&k.version, &keg.version))
                    .is_le()
            });
            kegs.insert(after.map_or(0, |i| i + 1), (scheme, keg));
        }
        kegs.into_iter().map(|(_, keg)| keg).collect()
    }

    /// The keg a record (`opt/<name>`, `var/homebrew/linked/<name>`) points to, if it
    /// is one of `name`.
    fn target(&self, record: &Path, name: &str) -> Option<String> {
        if !is_link(record) || !record.is_dir() {
            return None;
        }
        let target = resolved(record);
        (target.parent()? == self.rack(name))
            .then(|| target.file_name()?.to_str().map(str::to_owned))?
    }

    /// The version linked in the prefix.
    pub fn linked(&self, name: &str) -> Option<String> {
        self.target(&self.linked_record(name), name)
    }

    /// The version other packages use.
    pub fn in_opt(&self, name: &str) -> Option<String> {
        self.target(&self.opt(name), name)
    }

    /// The version a package is kept at; the active one when its record is broken.
    pub fn pinned(&self, name: &str) -> Option<String> {
        // The record may have a former name: it is its target that counts.
        let rack = self.rack(name);
        fs::read_dir(self.root.join("var/homebrew/pinned"))
            .into_iter()
            .flatten()
            .flatten()
            .find_map(|entry| {
                let target = resolved(&entry.path());
                (target.parent() == Some(&rack))
                    .then(|| target.file_name()?.to_str().map(str::to_owned))?
            })
    }

    /// The version in use: the one linked, else the one of `opt`, else the newest.
    pub fn active(&self, name: &str) -> Option<Keg> {
        self.active_of(name, &self.kegs(name))
    }

    fn active_of(&self, name: &str, kegs: &[Keg]) -> Option<Keg> {
        let find = |version: String| kegs.iter().find(|k| k.version == version).cloned();
        self.linked(name)
            .and_then(find)
            .or_else(|| self.in_opt(name).and_then(find))
            .or_else(|| kegs.last().cloned())
    }

    /// An installed package.
    pub fn installed(&self, name: &str) -> Option<Installed> {
        let kegs = self.kegs(name);
        let keg = self.active_of(name, &kegs)?;
        let receipt = keg.receipt().unwrap_or_default();
        Some(Installed {
            linked: self.linked(name).as_deref() == Some(&keg.version),
            pinned: self.pinned(name),
            halfway: !present(&self.opt(name)) && receipt.poured_from_bottle(),
            others: kegs
                .into_iter()
                .map(|k| k.version)
                .filter(|v| *v != keg.version)
                .collect(),
            keg,
            receipt,
        })
    }

    /// Every installed package, by name.
    pub fn all(&self) -> Vec<Installed> {
        self.racks()
            .iter()
            .filter_map(|name| self.installed(name))
            .collect()
    }

    /// The package a path of the prefix belongs to, following every link.
    pub fn owner(&self, path: &Path) -> Option<Keg> {
        let real = path.canonicalize().ok()?;
        let cellar = self.cellar.canonicalize().ok()?;
        let mut parts = real.strip_prefix(&cellar).ok()?.components();
        let name = parts.next()?.as_os_str().to_str()?;
        let version = parts.next()?.as_os_str().to_str()?;
        Some(self.keg(name, version))
    }

    /// The name a package has here, when `name` is a former one: a link in the
    /// `Cellar` leads from one to the other.
    pub fn current_name(&self, name: String) -> String {
        let rack = self.rack(&name);
        if !valid_name(&name) || !is_link(&rack) {
            return name;
        }
        let target = resolved(&rack);
        match target.file_name().and_then(|n| n.to_str()) {
            Some(current) if target.parent() == Some(&self.cellar) && is_real_dir(&target) => {
                current.to_owned()
            }
            _ => name,
        }
    }

    /// The name here of a package that is called with its source, or by a former name.
    pub fn called_here(&self, name: &str) -> String {
        self.current_name(name.rsplit('/').next().unwrap_or(name).to_owned())
    }

    /// What a package needs to run, by the names they have here: its receipt has those
    /// of the day it was installed.
    pub fn dependencies(&self, package: &Installed) -> Vec<String> {
        let needs = package.receipt.dependencies().into_iter();
        needs.map(|name| self.current_name(name)).collect()
    }

    /// The names of the packages that need `name` to run.
    pub fn dependents(&self, name: &str) -> Vec<String> {
        self.all()
            .into_iter()
            .filter(|p| p.keg.name != name)
            .filter(|p| self.dependencies(p).iter().any(|d| d == name))
            .map(|p| p.keg.name)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use ferro_testkit::TempDir;

    use super::*;

    fn keg(prefix: &Prefix, name: &str, version: &str, receipt: &str) {
        let path = prefix.keg(name, version).path;
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join(crate::receipt::FILE), receipt).unwrap();
    }

    #[test]
    fn a_prefix_says_what_is_installed() {
        let dir = TempDir::new("brew-prefix");
        let prefix = Prefix::new(dir.path());
        prefix.prepare().unwrap();
        assert!(prefix.names().is_empty());
        keg(
            &prefix,
            "jq",
            "1.9",
            r#"{"runtime_dependencies":[{"full_name":"oniguruma"}]}"#,
        );
        keg(&prefix, "jq", "1.10", "{}");
        keg(
            &prefix,
            "oniguruma",
            "6.9",
            r#"{"installed_on_request":false}"#,
        );
        keg(&prefix, "app", "1", r#"{"source":{"tap":"Acme/tools"}}"#);
        keg(
            &prefix,
            "core",
            "1",
            r#"{"source":{"tap":"homebrew/core"}}"#,
        );
        let names: Vec<_> = prefix.all().iter().map(Installed::full_name).collect();
        assert_eq!(names, ["acme/tools/app", "core", "jq", "oniguruma"]);
        fs::remove_dir_all(prefix.rack("app")).unwrap();
        fs::remove_dir_all(prefix.rack("core")).unwrap();
        // A former name, something being prepared, an interrupted installation.
        symlink("jq", prefix.cellar().join("jayq")).unwrap();
        fs::create_dir_all(prefix.staging().join("x/1")).unwrap();
        fs::create_dir_all(prefix.keg("half", "1").path).unwrap();
        assert_eq!(prefix.names(), ["jq", "oniguruma"]);

        // Neither linked nor in opt: the newest.
        assert_eq!(prefix.active("jq").unwrap().version, "1.10");
        symlink("../Cellar/jq/1.9", prefix.opt("jq")).unwrap();
        assert_eq!(prefix.active("jq").unwrap().version, "1.9");
        symlink("../../../Cellar/jq/1.10", prefix.linked_record("jq")).unwrap();
        fs::create_dir_all(dir.path().join("var/homebrew/pinned")).unwrap();
        symlink("../../../Cellar/jq/1.10", prefix.pin_record("jayq")).unwrap();
        let jq = prefix.installed("jq").unwrap();
        assert_eq!((jq.keg.version.as_str(), jq.linked), ("1.10", true));
        assert_eq!(jq.pinned.as_deref(), Some("1.10"));
        assert_eq!(jq.others, ["1.9"]);
        assert!(jq.receipt.on_request());
        assert!(!prefix.installed("oniguruma").unwrap().receipt.on_request());

        fs::remove_file(prefix.linked_record("jq")).unwrap();
        assert_eq!(prefix.dependents("oniguruma"), ["jq"]);
        // The library has another name now, which its dependents did not record.
        fs::rename(prefix.rack("oniguruma"), prefix.rack("onig")).unwrap();
        symlink("onig", prefix.rack("oniguruma")).unwrap();
        assert_eq!(prefix.dependents("onig"), ["jq"]);
        fs::write(prefix.keg("jq", "1.9").path.join("x"), "").unwrap();
        assert_eq!(
            prefix.owner(&prefix.opt("jq").join("x")).unwrap(),
            prefix.keg("jq", "1.9")
        );
        assert_eq!(prefix.owner(&dir.path().join("bin")), None);
        assert_eq!(prefix.installed("../x"), None);
    }

    #[test]
    fn names_and_versions_are_safe_as_directories() {
        for name in ["jq", "openssl@4", "gtk+3", "c", "0mq", "node.js", "x265_1"] {
            assert!(valid_name(name), "{name}");
        }
        for name in ["", ".", "..", ".ferro", "a/b", "-x", "a b", "é"] {
            assert!(!valid_name(name), "{name}");
        }
        assert!(valid_version("1.8.2_1") && valid_version("HEAD-1a2b"));
        assert!(!valid_version("..") && !valid_version("1/2") && !valid_version(""));
    }
}
