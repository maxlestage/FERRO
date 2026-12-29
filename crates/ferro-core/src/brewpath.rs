//! What the shell runs instead of the commands of a package of Homebrew.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use ferro_brew::prefix::{Installed, Prefix};
use ferro_platform::is_executable;
use serde::Serialize;

use crate::Ferro;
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

impl Ferro {
    /// The commands of an installed package that the shell does not run, because it finds
    /// others of these names first. The user can tell Homebrew not to look
    /// (`HOMEBREW_NO_PATH_SHADOW_CHECK`).
    pub fn brew_shadows(&self, name: &str) -> Result<Vec<BrewShadow>, Error> {
        if self.brew_settings().is_set("NO_PATH_SHADOW_CHECK") {
            return Ok(Vec::new());
        }
        let prefix = self.brew_place()?.prefix;
        let Some(package) = prefix.installed(name) else {
            return Ok(Vec::new());
        };
        let path = std::env::var_os("PATH").unwrap_or_default();
        // What is asked for by a project is there only while its directory is the current one.
        let path = std::env::split_paths(&path).filter(|p| !self.paths.is_tools(p));
        Ok(shadows(&prefix, &package, &path.collect::<Vec<_>>()))
    }
}
