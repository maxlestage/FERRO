//! Profiles: environments saved under a name (`ferro profile save work`), or the
//! `Ferrofile.toml` of a project, and made current again in one command
//! (`ferro profile use work`).
//!
//! A profile is a bundle: its packages at their exact versions, its registries and
//! its pins. Making it current is a bundle sync (see [`Ferro::bundle_sync`]), which
//! also removes what the profile does not have unless asked to keep it.

use std::fs;
use std::path::{Path, PathBuf};

use ferro_model::PackageName;
use serde::Serialize;

use crate::{BUNDLE_FILE, Bundle, Error, Ferro};

/// Which profile: a saved one, by name, or the `Ferrofile.toml` of a project.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum ProfileRef {
    Named(String),
    Project(PathBuf),
}

impl std::fmt::Display for ProfileRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProfileRef::Named(name) => f.write_str(name),
            ProfileRef::Project(path) => write!(f, "{} (project)", path.display()),
        }
    }
}

/// A saved profile, as `ferro profile list` shows it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct ProfileInfo {
    pub name: String,
    pub path: PathBuf,
    pub packages: usize,
    pub taps: usize,
    /// The one made current last.
    pub active: bool,
}

impl Ferro {
    fn profile_file(&self, name: &str) -> Result<PathBuf, Error> {
        let name = PackageName::new(name)?;
        Ok(self
            .paths
            .profiles()
            .join(format!("{}.toml", name.as_str())))
    }

    /// The file of a profile, checked to exist.
    pub fn profile_path(&self, profile: &ProfileRef) -> Result<PathBuf, Error> {
        match profile {
            ProfileRef::Named(name) => {
                let file = self.profile_file(name)?;
                if file.is_file() {
                    Ok(file)
                } else {
                    Err(Error::UnknownProfile(name.clone()))
                }
            }
            ProfileRef::Project(path) => Ok(path.clone()),
        }
    }

    /// Reads a profile.
    pub fn profile(&self, profile: &ProfileRef) -> Result<Bundle, Error> {
        Bundle::load(&self.profile_path(profile)?)
    }

    /// Saves the environment as it is under `name` (replacing a profile of that
    /// name). Returns its file and what it holds.
    pub fn profile_save(&self, name: &str) -> Result<(PathBuf, Bundle), Error> {
        let file = self.profile_file(name)?;
        let bundle = self.bundle_export()?;
        let directory = self.paths.profiles();
        fs::create_dir_all(&directory).map_err(|source| Error::Io {
            action: "create",
            path: directory.display().to_string(),
            source,
        })?;
        write_atomically(&file, &bundle.to_toml())?;
        Ok((file, bundle))
    }

    /// The saved profiles, by name.
    pub fn profiles(&self) -> Result<Vec<ProfileInfo>, Error> {
        let active = self.active_profile();
        let mut profiles = Vec::new();
        let entries = fs::read_dir(self.paths.profiles())
            .into_iter()
            .flatten()
            .flatten();
        for entry in entries {
            let path = entry.path();
            let Some(name) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".toml"))
            else {
                continue;
            };
            let bundle = Bundle::load(&path)?;
            profiles.push(ProfileInfo {
                active: active == Some(ProfileRef::Named(name.to_owned())),
                name: name.to_owned(),
                packages: bundle.packages.len(),
                taps: bundle.taps.len(),
                path,
            });
        }
        profiles.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(profiles)
    }

    /// Forgets a saved profile (the installed packages stay).
    pub fn profile_remove(&self, name: &str) -> Result<PathBuf, Error> {
        let file = self.profile_path(&ProfileRef::Named(name.to_owned()))?;
        fs::remove_file(&file).map_err(|source| Error::Io {
            action: "remove",
            path: file.display().to_string(),
            source,
        })?;
        if self.active_profile() == Some(ProfileRef::Named(name.to_owned())) {
            let _ = fs::remove_file(self.active_file());
        }
        Ok(file)
    }

    fn active_file(&self) -> PathBuf {
        self.paths.profiles().join("active")
    }

    /// The profile made current last (`ferro profile use`), if any.
    pub fn active_profile(&self) -> Option<ProfileRef> {
        let text = fs::read_to_string(self.active_file()).ok()?;
        let text = text.trim();
        match text.strip_prefix("project:") {
            Some(path) => Some(ProfileRef::Project(PathBuf::from(path))),
            None if !text.is_empty() => Some(ProfileRef::Named(text.to_owned())),
            None => None,
        }
    }

    /// Records the profile just made current.
    pub fn set_active_profile(&self, profile: &ProfileRef) -> Result<(), Error> {
        let text = match profile {
            ProfileRef::Named(name) => name.clone(),
            ProfileRef::Project(path) => format!("project:{}", path.display()),
        };
        let directory = self.paths.profiles();
        fs::create_dir_all(&directory).map_err(|source| Error::Io {
            action: "create",
            path: directory.display().to_string(),
            source,
        })?;
        write_atomically(&self.active_file(), &format!("{text}\n"))
    }
}

/// The `Ferrofile.toml` of the project `directory` is in: there, or in the nearest
/// directory above.
pub fn project_profile(directory: &Path) -> Result<PathBuf, Error> {
    let start = directory
        .canonicalize()
        .unwrap_or_else(|_| directory.to_path_buf());
    start
        .ancestors()
        .map(|dir| dir.join(BUNDLE_FILE))
        .find(|file| file.is_file())
        .ok_or_else(|| Error::NoProjectProfile(start.display().to_string()))
}

/// Writes a file in one step. One that was there keeps its mode, and its owner if this user
/// can give it.
pub(crate) fn write_atomically(path: &Path, text: &str) -> Result<(), Error> {
    use std::os::unix::fs::{MetadataExt, chown};
    // Beside it, under a name that no other file has: it can be a directory of the user.
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temporary = path.with_file_name(format!(".{name}.ferro.tmp"));
    let write = || {
        // On the disk before it takes the place of the other.
        ferro_platform::write_flushed(&temporary, text)?;
        if let Ok(meta) = fs::metadata(path) {
            let _ = chown(&temporary, Some(meta.uid()), Some(meta.gid()));
            fs::set_permissions(&temporary, meta.permissions())?;
        }
        fs::rename(&temporary, path)
    };
    write().map_err(|source| {
        let _ = fs::remove_file(&temporary);
        Error::Io {
            action: "write",
            path: path.display().to_string(),
            source,
        }
    })
}
