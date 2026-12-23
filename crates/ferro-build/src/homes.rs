//! Tools of the user that find their own files from the home directory, which a build
//! does not have (`HOME` is an empty directory of its own). They are told where these
//! are, each by a variable of its own: only when the build can see the place already, or
//! by `build.readable`. The home directory itself is given to none.

use std::fs;
use std::path::{Path, PathBuf};

/// Where the tools of the user are, and what they need to be told.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Homes {
    pub variables: Vec<(&'static str, PathBuf)>,
    /// The versions `asdf` uses when a directory says nothing: a file of the home, copied
    /// into that of the build.
    pub versions: Option<PathBuf>,
}

/// The variables of the user that move these places.
const MOVED: [&str; 4] = [
    "PYTHONUSERBASE",
    "MISE_DATA_DIR",
    "MISE_CONFIG_DIR",
    "ASDF_DATA_DIR",
];

impl Homes {
    /// Those of the user, that a build `sees`.
    pub fn of_user(sees: &dyn Fn(&Path) -> bool) -> Homes {
        let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let Some(home) = var("HOME").map(PathBuf::from) else {
            return Homes::default();
        };
        let path = var("PATH").unwrap_or_default();
        let path: Vec<PathBuf> = std::env::split_paths(&path).collect();
        let moved = |name: &str| {
            let known = MOVED.contains(&name);
            var(name)
                .map(PathBuf::from)
                .filter(|p| known && p.is_absolute())
        };
        Homes::of(&home, &path, &moved, sees)
    }

    fn of(
        home: &Path,
        path: &[PathBuf],
        moved: &dyn Fn(&str) -> Option<PathBuf>,
        sees: &dyn Fn(&Path) -> bool,
    ) -> Homes {
        let mut homes = Homes::default();
        let at = |name: &str, usual: &str| moved(name).unwrap_or_else(|| home.join(usual));
        let seen = |directory: &Path| directory.is_dir() && sees(directory);
        // `pip install --user`: its modules are in `lib`.
        let base = moved("PYTHONUSERBASE").unwrap_or_else(|| python_base(home, path));
        if seen(&base.join("lib")) {
            homes.variables.push(("PYTHONUSERBASE", base));
        }
        let (data, config) = (
            at("MISE_DATA_DIR", ".local/share/mise"),
            at("MISE_CONFIG_DIR", ".config/mise"),
        );
        if seen(&data) && seen(&config) {
            homes.variables.push(("MISE_DATA_DIR", data));
            homes.variables.push(("MISE_CONFIG_DIR", config));
        }
        let data = at("ASDF_DATA_DIR", ".asdf");
        if seen(&data) {
            homes.variables.push(("ASDF_DATA_DIR", data));
            let versions = home.join(".tool-versions");
            homes.versions = versions.is_file().then_some(versions);
        }
        homes
    }

    /// Puts in the `home` of a build what it has to find there.
    pub fn prepare(&self, home: &Path) {
        if let Some(versions) = &self.versions {
            let _ = fs::copy(versions, home.join(".tool-versions"));
        }
    }
}

/// Where `pip install --user` puts what it installs: `~/.local`, or, for the Python of
/// macOS, the directory of the version whose commands are in the `PATH`.
fn python_base(home: &Path, path: &[PathBuf]) -> PathBuf {
    let versions = home.join("Library/Python");
    path.iter()
        .filter(|directory| directory.ends_with("bin"))
        .filter_map(|directory| directory.parent())
        .find(|base| base.parent() == Some(&versions))
        .map_or_else(|| home.join(".local"), Path::to_path_buf)
}

/// The directories of the home that `tool`, a command found in the `PATH`, needs and a
/// build does not see: what to give to `build.readable`.
pub(crate) fn missing(tool: &Path, sees: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    missing_in(&home, tool, sees)
}

fn missing_in(home: &Path, tool: &Path, sees: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    if !tool.starts_with(home) {
        return Vec::new();
    }
    let needed = if tool.starts_with(home.join(".asdf")) {
        vec![home.join(".asdf")]
    } else if tool.parent().is_some_and(|p| p.ends_with("mise/shims")) {
        vec![home.join(".local/share/mise"), home.join(".config/mise")]
    } else {
        // `pipx`: a link into an environment of its own; then `pip install --user`.
        let real = tool.canonicalize().unwrap_or_else(|_| tool.to_path_buf());
        let linked = real.parent() != tool.parent().and_then(|p| p.canonicalize().ok()).as_deref();
        let base = if linked { real.as_path() } else { tool };
        let base = base.parent().and_then(Path::parent).unwrap_or(base);
        vec![if linked {
            base.to_path_buf()
        } else {
            base.join("lib")
        }]
    };
    let mut missing = needed;
    missing.retain(|directory| directory.is_dir() && !sees(directory));
    missing
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use ferro_testkit::TempDir;

    use super::*;

    #[test]
    fn tools_are_told_where_their_files_are_when_the_build_sees_them() {
        let dir = TempDir::new("homes");
        let home = dir.path().join("me");
        for directory in [
            ".local/bin",
            ".local/lib/python3.13/site-packages",
            ".local/share/mise/shims",
            ".local/share/pipx/venvs/meson/bin",
            ".config/mise",
            ".asdf/shims",
        ] {
            fs::create_dir_all(home.join(directory)).unwrap();
        }
        fs::write(home.join(".tool-versions"), "meson 1.0\n").unwrap();
        let none = |_: &str| None;
        let of = |sees: &dyn Fn(&Path) -> bool| Homes::of(&home, &[], &none, sees);
        // Nothing of the home is seen but what is in the `PATH`: as before.
        assert_eq!(of(&|p| p.ends_with("bin")), Homes::default());
        let within = |place: &'static str| {
            let place = home.join(place);
            move |p: &Path| p.starts_with(&place)
        };
        let names = |homes: &Homes| homes.variables.iter().map(|v| v.0).collect::<Vec<_>>();
        let python = of(&within(".local/lib"));
        assert_eq!(python.variables, [("PYTHONUSERBASE", home.join(".local"))]);
        assert_eq!(names(&of(&within(".local"))), ["PYTHONUSERBASE"]);
        let asdf = of(&within(".asdf"));
        assert_eq!(names(&asdf), ["ASDF_DATA_DIR"]);
        let build = dir.path().join("build");
        fs::create_dir(&build).unwrap();
        asdf.prepare(&build);
        assert!(build.join(".tool-versions").is_file());
        let all = of(&|_| true);
        assert_eq!(
            names(&all)[1..],
            ["MISE_DATA_DIR", "MISE_CONFIG_DIR", "ASDF_DATA_DIR"]
        );
        // Not where they usually are: said by the user, or by the `PATH` on macOS.
        let elsewhere = dir.path().join("python");
        fs::create_dir_all(elsewhere.join("lib")).unwrap();
        let moved = |name: &str| (name == "PYTHONUSERBASE").then(|| elsewhere.clone());
        let homes = Homes::of(&home, &[], &moved, &|_| true);
        assert_eq!(homes.variables[0].1, elsewhere);
        let versioned = home.join("Library/Python/3.11");
        let path = [PathBuf::from("/usr/bin"), versioned.join("bin")];
        assert_eq!(python_base(&home, &path), versioned);

        // What to show, for a tool that does not run.
        let bin = home.join(".local/bin");
        let venv = home.join(".local/share/pipx/venvs/meson");
        fs::write(bin.join("meson"), "").unwrap();
        fs::write(venv.join("bin/meson"), "").unwrap();
        symlink(venv.join("bin/meson"), bin.join("linked")).unwrap();
        let hidden = |tool: &Path| missing_in(&home, tool, &|_| false);
        assert_eq!(hidden(&bin.join("meson")), [home.join(".local/lib")]);
        assert_eq!(hidden(&bin.join("linked")), [venv.canonicalize().unwrap()]);
        assert_eq!(
            hidden(&home.join(".asdf/shims/meson")),
            [home.join(".asdf")]
        );
        assert_eq!(hidden(&home.join(".local/share/mise/shims/meson")).len(), 2);
        assert!(hidden(Path::new("/usr/bin/meson")).is_empty());
        assert!(missing_in(&home, &bin.join("meson"), &|_| true).is_empty());
    }
}
