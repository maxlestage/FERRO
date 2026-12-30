//! What the shell runs instead of the commands of a package of Homebrew.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use ferro_brew::prefix::{Installed, Prefix};
use ferro_platform::is_executable;
use serde::Serialize;

use crate::Ferro;
use crate::doctor::{Check, Status};
use crate::error::Error;

/// Commands of a package of which the shell runs others, that come first on the `PATH`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct BrewShadow {
    pub package: String,
    pub commands: Vec<String>,
    /// Where those that run are.
    pub directory: PathBuf,
    /// Where those of the package are.
    pub own: PathBuf,
    /// Another version of the same program, whose links are in the way: `node` for `node@24`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl fmt::Display for BrewShadow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        /// More are counted: some packages have a hundred.
        const NAMED: usize = 8;
        let named: Vec<String> = (self.commands.iter().take(NAMED))
            .map(|command| format!("`{command}`"))
            .collect();
        write!(f, "{}", named.join(", "))?;
        if let Some(more @ 1..) = self.commands.len().checked_sub(NAMED) {
            write!(f, " and {more} more")?;
        }
        let run = if self.commands.len() == 1 {
            "runs the one"
        } else {
            "run those"
        };
        let of = self.version.as_ref();
        let of = of.map_or_else(String::new, |version| format!(" of {version},"));
        let directory = self.directory.display();
        write!(f, " {run}{of} in {directory}, not of {}", self.package)
    }
}

/// The name of a program, whatever its version: `node` for `node@24`.
fn family(name: &str) -> &str {
    name.split_once('@').map_or(name, |(family, _)| family)
}

/// The package in whose directory `path` leads.
fn owner(prefix: &Prefix, path: &Path) -> Option<String> {
    let cellar = prefix.cellar().canonicalize().ok()?;
    let path = path.canonicalize().ok()?;
    let name = path.strip_prefix(cellar).ok()?.components().next()?;
    name.as_os_str().to_str().map(str::to_owned)
}

fn shadows(prefix: &Prefix, package: &Installed, path: &[PathBuf]) -> Vec<BrewShadow> {
    let name = &package.keg.name;
    let mut found: BTreeMap<(PathBuf, Option<String>, PathBuf), Vec<String>> = BTreeMap::new();
    for directory in ["bin", "sbin"] {
        let own = prefix.root().join(directory);
        // When the shell does not look there at all, that is what is to be told.
        if !path.contains(&own) {
            continue;
        }
        let commands = std::fs::read_dir(prefix.opt(name).join(directory));
        for command in commands.into_iter().flatten().flatten() {
            let (file, Ok(command)) = (command.path(), command.file_name().into_string()) else {
                continue;
            };
            if !is_executable(&file) {
                continue;
            }
            let mut first = path.iter().filter(|at| is_executable(&at.join(&command)));
            let Some(first) = first.next() else { continue };
            let runs = first.join(&command);
            if runs.canonicalize().ok() == file.canonicalize().ok() {
                continue;
            }
            let version = owner(prefix, &runs);
            let version = version.filter(|other| other != name && family(other) == family(name));
            // One without links has none of its commands there, which was told.
            if package.linked || version.is_some() {
                let place = (first.clone(), version, own.clone());
                found.entry(place).or_default().push(command);
            }
        }
    }
    let shadow = |((directory, version, own), mut commands): (_, Vec<String>)| {
        commands.sort_unstable();
        BrewShadow {
            package: name.clone(),
            commands,
            directory,
            own,
            version,
        }
    };
    found.into_iter().map(shadow).collect()
}

/// The commands that are in `directory`, by name.
fn commands(directory: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
    let commands = entries.filter(|entry| is_executable(&entry.path()));
    let mut names: Vec<String> = commands
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort_unstable();
    names
}

/// What Homebrew's own doctor says of the `PATH`: the commands of the packages are not on it,
/// or the system has some of the same names before them, or it leads to another `brew`.
/// `own`: where FERRO lives, whose commands come first on purpose.
fn on_the_path(prefix: &Path, own: &Path, path: &[PathBuf]) -> Option<Check> {
    /// More are counted.
    const NAMED: usize = 10;
    let (mut absent, mut told) = (Vec::new(), Vec::new());
    for name in ["bin", "sbin"] {
        let directory = prefix.join(name);
        let there = commands(&directory);
        if !there.iter().any(|command| command != "brew") {
            continue;
        }
        let Some(place) = path.iter().position(|p| *p == directory) else {
            absent.push(directory.display().to_string());
            continue;
        };
        // Programs of the user can come before, as those that choose a version do.
        let system = (path[..place].iter())
            .filter(|p| ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].contains(&&*p.to_string_lossy()))
            .collect::<Vec<_>>();
        let mut hidden = there
            .iter()
            .filter(|command| system.iter().any(|p| is_executable(&p.join(command))));
        let named: Vec<&str> = hidden.by_ref().take(NAMED).map(String::as_str).collect();
        if !named.is_empty() {
            let more = match hidden.count() {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            told.push(format!(
                "the system comes before {} on your PATH, and its own run: {}{more}",
                directory.display(),
                named.join(", ")
            ));
        }
    }
    if !absent.is_empty() {
        let are = if absent.len() == 1 { "is" } else { "are" };
        let absent = absent.join(" and ");
        told.insert(
            0,
            format!("{absent} {are} not on your PATH: the shell does not find the commands there"),
        );
    }
    let brew = prefix.join("bin/brew").canonicalize().ok();
    let first = path
        .iter()
        .map(|p| p.join("brew"))
        .find(|p| is_executable(p));
    if let (Some(brew), Some(first)) = (brew, first)
        && !first.starts_with(own)
        && first.canonicalize().is_ok_and(|first| first != brew)
    {
        told.push(format!(
            "`brew` runs {}, not the one of {}",
            first.display(),
            prefix.display()
        ));
    }
    let mut check = Check::new("shell", Status::Warning, told.join("; "));
    check.fix = Some(
        "put `eval \"$(ferro brew shellenv)\"` at the end of the file of your shell (fish: \
         `ferro brew shellenv fish | source`)"
            .to_owned(),
    );
    (!told.is_empty()).then_some(check)
}

/// The directories where the shell looks for a command.
fn searched() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).collect()
}

impl Ferro {
    /// Whether the shell finds the commands of the packages of Homebrew. In FERRO's own
    /// directory, that is what is said of its own commands.
    pub(crate) fn check_brew_path(&self, prefix: &Prefix) -> Option<Check> {
        let root = &self.paths.root;
        (prefix.root() != root)
            .then(|| on_the_path(prefix.root(), root, &searched()))
            .flatten()
    }

    /// The commands of an installed package that the shell does not run, because it finds
    /// others of these names first. The user can tell Homebrew not to look
    /// (`HOMEBREW_NO_PATH_SHADOW_CHECK`).
    pub fn brew_shadows(&self, name: &str) -> Result<Vec<BrewShadow>, Error> {
        if self.brew_settings().is_true("NO_PATH_SHADOW_CHECK") {
            return Ok(Vec::new());
        }
        let prefix = self.brew_place()?.prefix;
        let Some(package) = prefix.installed(name) else {
            return Ok(Vec::new());
        };
        let mut path = searched();
        // What is asked for by a project is there only while its directory is the current one.
        path.retain(|p| !self.paths.is_tools(p));
        Ok(shadows(&prefix, &package, &path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_doctor_looks_at_the_path_as_homebrews_does() {
        let world = ferro_testkit::TempDir::new("brewpath");
        let (prefix, own) = (world.path().join("brew"), world.path().join("ferro"));
        let other = world.path().join("other");
        let (bin, sbin) = (prefix.join("bin"), prefix.join("sbin"));
        for directory in [&bin, &sbin, &own.join("bin"), &other] {
            std::fs::create_dir_all(directory).unwrap();
        }
        let program = |place: PathBuf| {
            std::fs::copy("/bin/sh", place).unwrap();
        };
        let said = |path: &[&Path]| {
            let path: Vec<PathBuf> = path.iter().map(|p| p.to_path_buf()).collect();
            on_the_path(&prefix, &own, &path).map_or_else(String::new, |check| check.detail)
        };
        let system = Path::new("/bin");
        program(bin.join("brew"));
        // Nothing is installed.
        assert_eq!(said(&[system]), "");
        for name in ["sh", "ferro-only-here"] {
            program(bin.join(name));
        }
        let absent = "is not on your PATH: the shell does not find the commands there";
        assert_eq!(said(&[system]), format!("{} {absent}", bin.display()));
        assert_eq!(said(&[&bin, system]), "");
        // Those the user put first are theirs to choose.
        program(other.join("ferro-only-here"));
        assert_eq!(said(&[&other, &bin, system]), "");
        let after = "on your PATH, and its own run: sh";
        let after = format!("the system comes before {} {after}", bin.display());
        assert_eq!(said(&[system, &bin]), after);
        program(sbin.join("server"));
        assert_eq!(said(&[&bin]), format!("{} {absent}", sbin.display()));
        // The `brew` of FERRO is one that is meant.
        program(own.join("bin/brew"));
        assert_eq!(said(&[&own.join("bin"), &bin, &sbin]), "");
        program(other.join("brew"));
        let another = other.join("brew");
        let another = format!("`brew` runs {}, not the one of", another.display());
        assert!(said(&[&other, &bin, &sbin]).starts_with(&another));
    }
}
