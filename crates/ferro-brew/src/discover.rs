//! Finds the Homebrew of a machine from its files alone: running `brew` would need
//! Ruby, and could update it.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::fs::{is_link, is_real_dir, present, resolved};
use crate::{Prefix, Receipt, Tag, shellenv};

/// Where Homebrew installs on an Intel Mac, next to other software.
const USR_LOCAL: &str = "/usr/local";

/// A Homebrew found on this machine.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Homebrew {
    pub prefix: Prefix,
    /// Homebrew's own code; `None` when it is gone, or was put aside by FERRO.
    pub repository: Option<PathBuf>,
    pub caskroom: PathBuf,
    /// What its packages are for: `arm64` or `x86_64`.
    pub arch: Option<String>,
    /// The user it belongs to.
    pub owner: u32,
    /// Whether it is where Homebrew installs by default on this system, where every
    /// bottle works.
    pub default: bool,
}

/// Where to look.
#[derive(Clone, Debug, Default)]
pub struct Env {
    /// `HOMEBREW_PREFIX`: a hint only, Homebrew itself does not read it.
    pub homebrew_prefix: Option<PathBuf>,
    pub path: Option<OsString>,
    pub home: PathBuf,
    /// Where Homebrew installs by default, the place for this system first.
    pub defaults: Vec<PathBuf>,
}

impl Env {
    /// The environment of this process, on the system of `tag`.
    pub fn current(tag: &Tag) -> Env {
        let mut defaults = vec![PathBuf::from(tag.default_prefix())];
        // What a Mac with an Apple processor may have kept from an Intel one.
        if !tag.is_linux() && tag.default_prefix() != USR_LOCAL {
            defaults.push(USR_LOCAL.into());
        }
        Env {
            homebrew_prefix: std::env::var_os("HOMEBREW_PREFIX").map(PathBuf::from),
            path: std::env::var_os("PATH"),
            home: std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default(),
            defaults,
        }
    }
}

/// Every Homebrew of this machine: the one of the environment first, then those of
/// `PATH`, then those in the usual places.
pub fn discover(tag: &Tag, env: &Env) -> Vec<Homebrew> {
    let mut found: Vec<Place> = Vec::new();
    let mut add = |place: Option<Place>| {
        if let Some(place) = place.map(|p| p.under_known_name(&env.defaults))
            && place.is_homebrew()
            && !found.iter().any(|f| same(&f.prefix, &place.prefix))
        {
            found.push(place);
        }
    };
    if let Some(prefix) = &env.homebrew_prefix {
        add(Place::of_prefix(prefix));
    }
    for dir in env.path.iter().flat_map(std::env::split_paths) {
        add(Place::of_brew(&dir.join("brew")));
    }
    for default in &env.defaults {
        add(Place::of_prefix(default));
    }
    add(Place::of_prefix(&env.home.join(".linuxbrew")));

    // A `brew` reached by another way (a link in `~/bin`, the directory of its code)
    // is not another Homebrew: the one that has the packages in it is.
    let all = found.clone();
    found.retain(|place| {
        place.has_packages_inside()
            || !all.iter().any(|other| {
                !same(&other.prefix, &place.prefix)
                    && other.has_packages_inside()
                    && (same(&other.cellar, &place.cellar)
                        || (!place.has_packages()
                            && place.repository.is_some()
                            && other.repository == place.repository))
            })
    });
    found
        .into_iter()
        .map(|place| place.described(tag, env))
        .collect()
}

/// Whether two paths are the same directory.
fn same(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => a == b,
    }
}

#[derive(Clone, Debug)]
struct Place {
    prefix: PathBuf,
    repository: Option<PathBuf>,
    cellar: PathBuf,
}

fn is_repository(path: &Path) -> bool {
    path.join("Library/Homebrew").is_dir()
}

/// Whether there is a directory in `path`, those hidden left out.
fn has_directory(path: &Path) -> bool {
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            entry.file_type().is_ok_and(|t| t.is_dir())
                && !entry.file_name().as_encoded_bytes().starts_with(b".")
        })
}

impl Place {
    /// As `bin/brew` finds its own way.
    fn of_brew(brew: &Path) -> Option<Place> {
        let meta = fs::metadata(brew).ok()?;
        if !brew.is_absolute() || !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
            return None;
        }
        if shellenv::is_shim(brew) {
            return None;
        }
        let bin = brew.parent()?.canonicalize().ok()?;
        let prefix = bin.parent().unwrap_or(Path::new("/")).to_path_buf();
        let brew = bin.join(brew.file_name()?);
        let repository = if is_link(&brew) {
            let target = resolved(&brew).parent()?.canonicalize().ok()?;
            target.parent().unwrap_or(Path::new("/")).to_path_buf()
        } else {
            prefix.clone()
        };
        // `/usr/local/Homebrew/bin` in the PATH: its prefix is `/usr/local`.
        let local = Path::new(USR_LOCAL).join("bin/brew");
        if prefix != Path::new(USR_LOCAL)
            && is_link(&local)
            && !is_link(&prefix.join("Cellar"))
            && resolved(&local).parent().and_then(Path::parent) == Some(&repository)
        {
            return Some(Place::new(USR_LOCAL.into(), Some(repository)));
        }
        // A link to `brew` outside of any prefix (`~/bin/brew`).
        if prefix != repository
            && !prefix.join("var/homebrew").is_dir()
            && repository.join("Cellar").is_dir()
        {
            return Place::of_prefix(&repository);
        }
        Some(Place::new(prefix, Some(repository)))
    }

    fn of_prefix(prefix: &Path) -> Option<Place> {
        if !prefix.is_absolute() || !prefix.is_dir() {
            return None;
        }
        if let Some(place) = Place::of_brew(&prefix.join("bin/brew")) {
            return Some(place);
        }
        // No `brew`: damaged, or put aside. What there is still counts.
        let prefix = prefix.canonicalize().ok()?;
        let repository = [prefix.clone(), prefix.join("Homebrew")]
            .into_iter()
            .find(|r| is_repository(r));
        Some(Place::new(prefix, repository))
    }

    fn new(prefix: PathBuf, repository: Option<PathBuf>) -> Place {
        let cellar = repository
            .iter()
            .chain([&prefix])
            .map(|dir| dir.join("Cellar"))
            .find(|cellar| cellar.is_dir())
            .unwrap_or_else(|| prefix.join("Cellar"));
        Place {
            repository: repository.filter(|r| is_repository(r)),
            prefix,
            cellar,
        }
    }

    /// The paths as Homebrew writes them where `/home` is a link (Fedora
    /// Silverblue): those of its default place, not where they really are.
    fn under_known_name(self, defaults: &[PathBuf]) -> Place {
        for default in defaults {
            let Ok(real) = default.canonicalize() else {
                continue;
            };
            if real != *default && self.prefix == real {
                let known = |path: PathBuf| match path.strip_prefix(&real) {
                    Ok(rest) if rest.as_os_str().is_empty() => default.clone(),
                    Ok(rest) => default.join(rest),
                    Err(_) => path,
                };
                return Place {
                    prefix: default.clone(),
                    repository: self.repository.map(known),
                    cellar: known(self.cellar),
                };
            }
        }
        self
    }

    fn has_packages(&self) -> bool {
        has_directory(&self.cellar) || has_directory(&self.prefix.join("Caskroom"))
    }

    fn has_packages_inside(&self) -> bool {
        self.has_packages() && self.cellar.starts_with(&self.prefix)
    }

    /// `/usr/local` with its `bin` and `lib` is not one.
    fn is_homebrew(&self) -> bool {
        self.repository.is_some() || self.has_packages()
    }

    fn described(self, tag: &Tag, env: &Env) -> Homebrew {
        let default = env.defaults.first().is_some_and(|d| *d == self.prefix);
        let arch = arch(&self.cellar).or_else(|| match self.prefix.to_str() {
            Some("/opt/homebrew") => Some("arm64".to_owned()),
            Some(USR_LOCAL) => Some("x86_64".to_owned()),
            _ if default && tag.as_str().starts_with("arm64_") => Some("arm64".to_owned()),
            _ if default => Some("x86_64".to_owned()),
            _ => None,
        });
        let uid = |path: &Path| fs::metadata(path).ok().map(|m| m.uid());
        let caskroom = self.prefix.join("Caskroom");
        // `/usr/local` is always root's: it is what is in it that counts.
        let owner = match uid(&self.prefix) {
            Some(0) => uid(&self.cellar)
                .or_else(|| uid(&caskroom))
                .or_else(|| uid(self.repository.as_ref()?))
                .unwrap_or(0),
            other => other.unwrap_or(0),
        };
        Homebrew {
            default: default && self.cellar == self.prefix.join("Cellar"),
            caskroom,
            prefix: Prefix::with_cellar(&self.prefix, &self.cellar),
            repository: self.repository,
            arch,
            owner,
        }
    }
}

/// What the packages are for, as the first receipt that says it.
fn arch(cellar: &Path) -> Option<String> {
    let dirs = |path: &Path| fs::read_dir(path).into_iter().flatten().flatten();
    dirs(cellar)
        .filter(|rack| is_real_dir(&rack.path()))
        .flat_map(|rack| dirs(&rack.path()))
        .find_map(|keg| Receipt::read(&keg.path())?.arch().map(str::to_owned))
}

/// The directories FERRO must be able to write in, that this user cannot: nothing
/// can be installed while there is one. Nothing is written to find out.
pub fn unwritable(prefix: &Prefix) -> Vec<PathBuf> {
    const OPTIONAL: [&str; 23] = [
        "Frameworks",
        "libexec",
        "etc/bash_completion.d",
        "lib/pkgconfig",
        "lib/cps",
        "share/aclocal",
        "share/cps",
        "share/doc",
        "share/info",
        "share/locale",
        "share/man",
        "share/zsh",
        "share/zsh/site-functions",
        "share/fish",
        "share/fish/vendor_completions.d",
        "share/fish/vendor_functions.d",
        "share/pwsh",
        "share/pwsh/completions",
        "var/log",
        "var/homebrew",
        "var/homebrew/locks",
        "var/homebrew/pinned",
        "Caskroom",
    ];
    let root = prefix.root();
    let mut wanted: Vec<PathBuf> = crate::prefix::DIRECTORIES
        .iter()
        .map(|dir| root.join(dir))
        .chain([prefix.cellar().to_path_buf()])
        .collect();
    let mut optional: Vec<PathBuf> = OPTIONAL.iter().map(|dir| root.join(dir)).collect();
    optional.extend((1..=8).map(|n| root.join(format!("share/man/man{n}"))));
    for entry in fs::read_dir(root.join("lib"))
        .into_iter()
        .flatten()
        .flatten()
    {
        if entry.file_name().as_encoded_bytes().starts_with(b"python") {
            optional.push(entry.path().join("site-packages"));
        }
    }
    wanted.extend(optional.into_iter().filter(|dir| dir.is_dir()));
    // One that is not there yet: it is where it will be made that counts.
    let tested: Vec<&Path> = wanted
        .iter()
        .map(|dir| dir.ancestors().find(|a| present(a)).unwrap_or(dir))
        .collect();
    let writable = writable(&tested);
    wanted
        .iter()
        .zip(writable)
        .filter(|(_, writable)| !writable)
        .map(|(dir, _)| dir.clone())
        .collect()
}

/// The number of the user FERRO runs as.
pub fn user() -> Option<u32> {
    let output = Command::new("/bin/sh")
        .args(["-c", "id -u"])
        .output()
        .ok()?;
    std::str::from_utf8(&output.stdout)
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Whether this user can write in each of these directories, as the system says it:
/// owner, group, access lists and disks mounted read-only included.
pub(crate) fn writable(dirs: &[&Path]) -> Vec<bool> {
    let output = Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"for d; do if [ -d "$d" ] && [ -w "$d" ] && [ -x "$d" ]; then echo y; else echo n; fi; done"#)
        .arg("sh")
        .args(dirs)
        .output();
    let said = output.map(|o| o.stdout).unwrap_or_default();
    let mut lines = said.split(|b| *b == b'\n');
    dirs.iter().map(|_| lines.next() == Some(b"y")).collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use ferro_model::{Arch, Os, Platform};
    use ferro_testkit::TempDir;

    use super::*;

    fn linux() -> Tag {
        Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap()
    }

    fn brew(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/bin/bash\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn package(cellar: &Path, arch: &str) {
        let keg = cellar.join("jq/1.8.2");
        fs::create_dir_all(&keg).unwrap();
        fs::write(
            keg.join(crate::receipt::FILE),
            format!(r#"{{"arch":{arch}}}"#),
        )
        .unwrap();
    }

    /// `<root>/Homebrew` with its link in `bin`, as on Linux.
    fn linux_like(root: &Path) {
        fs::create_dir_all(root.join("Homebrew/Library/Homebrew")).unwrap();
        brew(&root.join("Homebrew/bin/brew"));
        fs::create_dir_all(root.join("bin")).unwrap();
        symlink("../Homebrew/bin/brew", root.join("bin/brew")).unwrap();
        fs::create_dir_all(root.join("var/homebrew/linked")).unwrap();
        package(&root.join("Cellar"), r#""x86_64""#);
    }

    fn env(root: &Path, path: &[&str], defaults: &[&str]) -> Env {
        Env {
            homebrew_prefix: None,
            path: Some(std::env::join_paths(path.iter().map(|p| root.join(p))).unwrap()),
            home: root.join("home"),
            defaults: defaults.iter().map(|p| root.join(p)).collect(),
        }
    }

    #[test]
    fn a_homebrew_is_found_by_every_way_but_once() {
        let dir = TempDir::new("brew-discover");
        let root = dir.path();
        linux_like(&root.join("p"));
        fs::create_dir_all(root.join("home/bin")).unwrap();
        symlink(root.join("p/bin/brew"), root.join("home/bin/brew")).unwrap();
        symlink(root.join("p"), root.join("home/.linuxbrew")).unwrap();
        // By its bin, a link elsewhere, the directory of its code, the default, home.
        let mut env = env(root, &["home/bin", "p/Homebrew/bin", "p/bin"], &["p"]);
        env.homebrew_prefix = Some(root.join("p"));
        for hint in [None, Some(root.join("p")), Some("relative".into())] {
            env.homebrew_prefix = hint;
            let found = discover(&linux(), &env);
            assert_eq!(found.len(), 1, "{found:?}");
            let one = &found[0];
            assert_eq!(one.prefix, Prefix::new(&root.join("p")));
            assert_eq!(one.repository, Some(root.join("p/Homebrew")));
            assert_eq!(one.caskroom, root.join("p/Caskroom"));
            assert_eq!(one.arch.as_deref(), Some("x86_64"));
            assert!(one.default);
            assert_eq!(one.owner, fs::metadata(root.join("p")).unwrap().uid());
        }
    }

    #[test]
    fn its_code_may_be_the_prefix_itself_or_gone() {
        let dir = TempDir::new("brew-discover-same");
        let root = dir.path();
        let p = root.join("opt");
        fs::create_dir_all(p.join("Library/Homebrew")).unwrap();
        brew(&p.join("bin/brew"));
        let env = env(root, &["opt/bin"], &["elsewhere"]);
        let found = discover(&linux(), &env);
        assert_eq!(found[0].repository, Some(p.clone()));
        assert!(!found[0].default && found[0].arch.is_none());

        // Gone, with nothing installed: not a Homebrew any more.
        fs::remove_dir_all(p.join("Library")).unwrap();
        fs::remove_file(p.join("bin/brew")).unwrap();
        let mut hinted = env;
        hinted.homebrew_prefix = Some(p.clone());
        assert!(discover(&linux(), &hinted).is_empty());
        // With packages, or applications only: it is still one.
        fs::create_dir_all(p.join("Caskroom/font-hack")).unwrap();
        assert_eq!(discover(&linux(), &hinted)[0].repository, None);
        package(&p.join("Cellar"), "null");
        assert_eq!(discover(&linux(), &hinted)[0].arch, None);

        // The program FERRO puts at `bin/brew` is not Homebrew's.
        let shim = p.join("bin/brew");
        fs::write(&shim, shellenv::shim(Path::new("/usr/bin/ferro"))).unwrap();
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
        hinted.homebrew_prefix = None;
        assert!(discover(&linux(), &hinted).is_empty());
        hinted.homebrew_prefix = Some(p);
        assert_eq!(discover(&linux(), &hinted)[0].repository, None);
    }

    #[test]
    fn two_are_two_and_an_ordinary_directory_is_none() {
        let dir = TempDir::new("brew-discover-two");
        let root = dir.path();
        linux_like(&root.join("a"));
        linux_like(&root.join("home/.linuxbrew"));
        fs::create_dir_all(root.join("local/bin")).unwrap();
        brew(&root.join("local/bin/brew"));
        let env = env(root, &["local/bin", "none", "a/bin"], &["local"]);
        let found: Vec<_> = discover(&linux(), &env)
            .into_iter()
            .map(|h| h.prefix.root().to_path_buf())
            .collect();
        assert_eq!(found, [root.join("a"), root.join("home/.linuxbrew")]);
    }

    #[test]
    fn the_paths_are_those_homebrew_writes() {
        let dir = TempDir::new("brew-discover-link");
        let root = dir.path();
        linux_like(&root.join("var/home/brew"));
        symlink("var/home", root.join("home")).unwrap();
        let env = env(root, &["home/brew/bin"], &["home/brew"]);
        let found = discover(&linux(), &env);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].prefix, Prefix::new(&root.join("home/brew")));
        assert_eq!(found[0].repository, Some(root.join("home/brew/Homebrew")));
        assert!(found[0].default);
    }

    #[test]
    fn packages_kept_with_the_code_are_found() {
        let dir = TempDir::new("brew-discover-cellar");
        let root = dir.path();
        linux_like(&root.join("p"));
        fs::rename(root.join("p/Cellar"), root.join("p/Homebrew/Cellar")).unwrap();
        let found = discover(&linux(), &env(root, &["p/bin"], &["p"]));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].prefix.root(), root.join("p"));
        assert_eq!(found[0].prefix.cellar(), root.join("p/Homebrew/Cellar"));
        assert!(!found[0].default);
    }

    #[test]
    fn what_cannot_be_written_is_said() {
        let dir = TempDir::new("brew-unwritable");
        let prefix = Prefix::new(dir.path());
        // Directories not made yet can be.
        assert!(unwritable(&prefix).is_empty());
        prefix.prepare().unwrap();
        assert!(unwritable(&prefix).is_empty());
        // A file where a directory must be: not even root can write in it.
        fs::remove_dir(dir.path().join("sbin")).unwrap();
        fs::write(dir.path().join("sbin"), "").unwrap();
        fs::create_dir_all(dir.path().join("lib/python3.14/site-packages")).unwrap();
        assert_eq!(unwritable(&prefix), [dir.path().join("sbin")]);
        let locked = dir.path().join("lib/python3.14/site-packages");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        let root = fs::metadata(dir.path()).unwrap().uid() == 0;
        assert_eq!(unwritable(&prefix).contains(&locked), !root);
    }
}
