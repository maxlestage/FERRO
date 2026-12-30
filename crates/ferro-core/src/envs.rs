//! Isolated profiles (`ferro profile create`, `switch`): whole environments side by
//! side in `~/.ferro/envs/<name>/`, each with its own packages and versions, its own
//! settings (`config.toml`, security included), its own registries and its own
//! services; only the cache of verified artifacts is shared. The default
//! environment is `~/.ferro` itself. The one in use is remembered, and
//! `~/.ferro/active` points at it, so that `~/.ferro/active/bin` on the PATH gives
//! the commands of whichever profile is in use.

use std::fs;
use std::path::PathBuf;

use ferro_config::{DEFAULT_PROFILE, Paths};
use ferro_model::PackageName;
use serde::{Deserialize, Serialize};

use crate::{Error, Ferro};

/// An environment: the default one, or an isolated profile.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct EnvironmentInfo {
    pub name: String,
    pub description: String,
    pub active: bool,
    pub packages: usize,
    pub path: PathBuf,
}

/// What a profile says about itself (`envs/<name>/profile.toml`).
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
struct About {
    #[serde(default)]
    description: String,
    #[serde(default)]
    created: String,
}

impl Ferro {
    /// The environments: the default one first, then the isolated profiles.
    pub fn environments(&self) -> Result<Vec<EnvironmentInfo>, Error> {
        let base = self.paths.base.clone();
        let mut list = vec![self.environment_info(&Paths::at(base.clone()), DEFAULT_PROFILE)];
        let mut names: Vec<String> = fs::read_dir(self.paths.envs())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for name in names {
            list.push(self.environment_info(&Paths::profile(&base, &name), &name));
        }
        Ok(list)
    }

    fn environment_info(&self, paths: &Paths, name: &str) -> EnvironmentInfo {
        let about: About = fs::read_to_string(paths.root.join("profile.toml"))
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default();
        let packages = if paths.db_file().is_file() {
            ferro_db::Database::open(&paths.db_file())
                .and_then(|db| db.all_installed())
                .map_or(0, |p| p.len())
        } else {
            0
        };
        EnvironmentInfo {
            name: name.to_owned(),
            description: if name == DEFAULT_PROFILE && about.description.is_empty() {
                "the default environment".to_owned()
            } else {
                about.description
            },
            active: self.paths.profile.as_deref().unwrap_or(DEFAULT_PROFILE) == name,
            packages,
            path: paths.root.clone(),
        }
    }

    /// Creates an isolated profile, empty: the official registry, the default
    /// settings, no package.
    pub fn environment_create(&self, name: &str, description: &str) -> Result<PathBuf, Error> {
        let name = PackageName::new(name)?;
        let name = name.as_str();
        if name == DEFAULT_PROFILE {
            return Err(Error::ProfileExists(name.to_owned()));
        }
        let paths = Paths::profile(&self.paths.base, name);
        if paths.root.exists() {
            return Err(Error::ProfileExists(name.to_owned()));
        }
        paths.ensure().map_err(|source| Error::Io {
            action: "create",
            path: paths.root.display().to_string(),
            source,
        })?;
        let about = About {
            description: description.to_owned(),
            created: ferro_model::format_date(ferro_db::now()),
        };
        let file = paths.root.join("profile.toml");
        fs::write(&file, toml::to_string(&about).unwrap_or_default()).map_err(|source| {
            Error::Io {
                action: "write",
                path: file.display().to_string(),
                source,
            }
        })?;
        Ok(paths.root)
    }

    /// Makes `name` the profile in use for the next commands (`default`: the
    /// default environment).
    pub fn environment_switch(&self, name: &str) -> Result<PathBuf, Error> {
        // The name of a profile, not a path that leads elsewhere.
        PackageName::new(name)?;
        let target = if name == DEFAULT_PROFILE {
            Paths::at(self.paths.base.clone())
        } else {
            let paths = Paths::profile(&self.paths.base, name);
            if !paths.root.is_dir() {
                return Err(Error::UnknownEnvironment(name.to_owned()));
            }
            paths
        };
        self.paths
            .use_profile((name != DEFAULT_PROFILE).then_some(name))
            .map_err(|source| Error::Io {
                action: "switch to",
                path: target.root.display().to_string(),
                source,
            })?;
        Ok(target.root)
    }

    /// Deletes an isolated profile, its services stopped first: everything it
    /// installed goes with it. Neither the default environment nor the profile in
    /// use can be deleted.
    pub fn environment_delete(&self, name: &str) -> Result<PathBuf, Error> {
        // An empty one would be the directory of all of them, and `..` that of FERRO.
        PackageName::new(name)?;
        if name == DEFAULT_PROFILE {
            return Err(Error::ProfileInUse(name.to_owned()));
        }
        // The one of this command, and the one that `switch` chose for the next ones.
        if self.paths.profile.as_deref() == Some(name)
            || Paths::remembered(&self.paths.base).as_deref() == Some(name)
        {
            return Err(Error::ProfileInUse(name.to_owned()));
        }
        let paths = Paths::profile(&self.paths.base, name);
        if !paths.root.is_dir() {
            return Err(Error::UnknownEnvironment(name.to_owned()));
        }
        // Its services do not outlive it.
        {
            let mut other = Ferro::open(Paths {
                machine_policy: self.paths.machine_policy.clone(),
                ..paths.clone()
            })?;
            // Not under a command that is changing it.
            other.hold()?;
            for service in other.services().unwrap_or_default() {
                if service.state != "stopped" {
                    other.stop_service_of(&service.package)?;
                }
            }
            fs::remove_dir_all(&paths.root).map_err(|source| Error::Io {
                action: "remove",
                path: paths.root.display().to_string(),
                source,
            })?;
        }
        Ok(paths.root)
    }
}
