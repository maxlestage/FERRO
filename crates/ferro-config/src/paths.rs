//! The directories of an installation of FERRO.

use std::io;
use std::path::{Path, PathBuf};

use ferro_platform::PlatformError;

/// The layout under the root directory.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Paths {
    /// The environment in use: the base itself, or an isolated profile of it.
    pub root: PathBuf,
    /// Where FERRO lives (`~/.ferro`): its profiles, and the cache they share.
    pub base: PathBuf,
    /// The isolated profile in use; `None`: the default environment.
    pub profile: Option<String>,
    /// The policy of the machine, which holds for every account and every root: always
    /// [`MACHINE_POLICY`] for `ferro`. Neither the environment nor a setting changes it, which
    /// would be a way round it: only the code that calls FERRO does, such as its tests. `None`:
    /// no such policy is looked for, nor the one [followed](Self::followed_policy).
    pub machine_policy: Option<PathBuf>,
}

/// The policy of the machine: who writes there has every right on it.
pub const MACHINE_POLICY: &str = "/etc/ferro/policy.toml";

/// The name of the default environment, when profiles are listed.
pub const DEFAULT_PROFILE: &str = "default";

impl Paths {
    /// `FERRO_HOME` when it is set, `~/.ferro` otherwise; inside it, the isolated
    /// profile `FERRO_PROFILE` names, or the one in use (`ferro profile switch`).
    pub fn resolve() -> Result<Paths, PlatformError> {
        Paths::resolve_in(None)
    }

    /// Like [`resolve`](Self::resolve), in the profile `explicit` when it is given
    /// (`ferro --profile <name>`): that one, whether it exists or not (the caller
    /// checks).
    pub fn resolve_in(explicit: Option<&str>) -> Result<Paths, PlatformError> {
        let base = match std::env::var_os("FERRO_HOME").filter(|v| !v.is_empty()) {
            Some(root) => PathBuf::from(root),
            None => ferro_platform::home_dir()?.join(".ferro"),
        };
        if let Some(name) = explicit {
            return Ok(if name == DEFAULT_PROFILE {
                Paths::at(base)
            } else {
                Paths::profile(&base, name)
            });
        }
        // The same: a name that is misspelt must not be the default environment.
        if let Some(name) = std::env::var_os("FERRO_PROFILE").filter(|name| !name.is_empty()) {
            let name = name.into_string().map_err(|_| PlatformError::ProfileName)?;
            return Paths::resolve_in(Some(&name));
        }
        Ok(match Paths::remembered(&base) {
            Some(name)
                if name != DEFAULT_PROFILE
                    && !name.starts_with('.')
                    && !name.contains('/')
                    && base.join("envs").join(&name).is_dir() =>
            {
                Paths::profile(&base, &name)
            }
            _ => Paths::at(base),
        })
    }

    /// The profile that `ferro profile switch` chose, if it did.
    pub fn remembered(base: &Path) -> Option<String> {
        let text = std::fs::read_to_string(base.join("state").join("profile")).ok()?;
        Some(text.trim().to_owned()).filter(|name| !name.is_empty())
    }

    pub fn at(root: impl Into<PathBuf>) -> Paths {
        let root = root.into();
        Paths {
            base: root.clone(),
            root,
            profile: None,
            machine_policy: Some(PathBuf::from(MACHINE_POLICY)),
        }
    }

    /// The isolated profile `name` of the base `base`.
    pub fn profile(base: &Path, name: &str) -> Paths {
        Paths {
            root: base.join("envs").join(name),
            base: base.to_path_buf(),
            profile: Some(name.to_owned()),
            machine_policy: Some(PathBuf::from(MACHINE_POLICY)),
        }
    }

    /// The same, with another file for the policy of the machine.
    pub fn with_machine_policy(self, file: impl Into<PathBuf>) -> Paths {
        Paths {
            machine_policy: Some(file.into()),
            ..self
        }
    }

    /// The isolated profiles: `envs/<name>/`, each a whole environment.
    pub fn envs(&self) -> PathBuf {
        self.base.join("envs")
    }

    /// Every environment there is: this one, the default one, and the isolated profiles.
    pub fn environments(&self) -> Vec<Paths> {
        let mut all = vec![self.clone(), Paths::at(&self.base)];
        let envs = std::fs::read_dir(self.envs());
        all.extend(
            envs.into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| Some(Paths::profile(&self.base, entry.file_name().to_str()?))),
        );
        for paths in &mut all {
            paths.machine_policy.clone_from(&self.machine_policy);
        }
        all.sort_by(|a, b| a.root.cmp(&b.root));
        all.dedup_by(|a, b| a.root == b.root);
        all
    }

    /// Records the profile in use, for the next commands, and points `active` at it
    /// (`~/.ferro/active/bin` on the PATH follows the profile in use).
    pub fn use_profile(&self, name: Option<&str>) -> io::Result<()> {
        let state = self.base.join("state");
        create_private(&state)?;
        let file = state.join("profile");
        match name {
            // Half of it would be another name, or none: the default environment.
            Some(name) => ferro_platform::replace_flushed(&file, format!("{name}\n"))?,
            None => match std::fs::remove_file(&file) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            },
        }
        let link = self.base.join("active");
        // In one step: the commands on the `PATH` go through it.
        let new = self.base.join(".active.new");
        let _ = std::fs::remove_file(&new);
        let target = match name {
            Some(name) => PathBuf::from("envs").join(name),
            None => PathBuf::from("."),
        };
        std::os::unix::fs::symlink(target, &new)?;
        std::fs::rename(&new, &link)
    }

    /// `~/.ferro/active/bin`: the commands of the profile in use, whichever it is.
    pub fn active_bin(&self) -> PathBuf {
        self.base.join("active").join("bin")
    }

    /// The commands of the installed packages: the directory to put on the PATH.
    pub fn bin(&self) -> PathBuf {
        self.root.join("bin")
    }

    /// Verified artifacts, kept to avoid downloading them again: shared by the
    /// profiles (an artifact is known by its SHA-256).
    pub fn cache(&self) -> PathBuf {
        self.base.join("cache")
    }

    /// Downloads in progress.
    pub fn downloads(&self) -> PathBuf {
        self.root.join("downloads")
    }

    pub fn db_dir(&self) -> PathBuf {
        self.root.join("db")
    }

    pub fn db_file(&self) -> PathBuf {
        self.db_dir().join("ferro.sqlite")
    }

    /// Local registries: `registries/<name>/formulas/<package>/<file>.toml`.
    pub fn registries(&self) -> PathBuf {
        self.root.join("registries")
    }

    /// The official catalog as last downloaded (`ferro update`). Made when it is needed;
    /// removing it brings back the one embedded in FERRO.
    pub fn catalog(&self) -> PathBuf {
        self.root.join("catalog")
    }

    /// The installed packages: `packages/<name>/<version>/`.
    pub fn packages(&self) -> PathBuf {
        self.root.join("packages")
    }

    pub fn package_dir(&self, name: &str, version: &str) -> PathBuf {
        self.packages().join(name).join(version)
    }

    /// Saved environments: `profiles/<name>.toml` (bundles), and `profiles/active`.
    pub fn profiles(&self) -> PathBuf {
        self.root.join("profiles")
    }

    /// The commands of the versions a directory asks for (`ferro.toml`), when they
    /// are not the active ones: `tools/<key>/<command>`, put on the PATH ahead of
    /// `bin/` by the shell hook. Made when needed; removing them loses nothing.
    pub fn tools(&self) -> PathBuf {
        self.root.join("tools")
    }

    /// Whether `directory` is one of those, of this environment or of another
    /// profile.
    pub fn is_tools(&self, directory: &Path) -> bool {
        directory.starts_with(&self.base)
            && directory
                .parent()
                .is_some_and(|parent| parent.file_name().is_some_and(|name| name == "tools"))
    }

    /// The `ferro.toml` files FERRO has seen in use, one per line: an upgrade keeps
    /// the versions they ask for.
    pub fn projects_file(&self) -> PathBuf {
        self.state().join("projects")
    }

    /// The installed versions that their registry withdrew, for the commands that open
    /// neither the registries nor the database. Absent when there is none.
    pub fn withdrawn_file(&self) -> PathBuf {
        self.state().join("withdrawn")
    }

    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn log_file(&self) -> PathBuf {
        self.logs().join("ferro.log")
    }

    /// Staging directories of the transactions in progress.
    pub fn tmp(&self) -> PathBuf {
        self.root.join("tmp")
    }

    /// What was found after an interruption and could not be put back: kept for the user,
    /// never removed by FERRO. Made when it is needed.
    pub fn recovered(&self) -> PathBuf {
        self.root.join("recovered")
    }

    pub fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    /// Held by the one FERRO that is changing the installation.
    pub fn lock_file(&self) -> PathBuf {
        self.state().join("lock")
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    /// The rules of this environment.
    pub fn policy_file(&self) -> PathBuf {
        self.root.join("policy.toml")
    }

    /// The last policy of the machine that could be read, for all the profiles. Made when
    /// there is one, and removed with it.
    pub fn machine_policy_copy(&self) -> PathBuf {
        self.base.join("policy").join("machine.toml")
    }

    /// The policy of a signed registry that is followed (`ferro policy follow`), for all the
    /// profiles, with what says which registry it is. `None` where no policy but that of the
    /// environment is looked for.
    pub fn followed_policy(&self) -> Option<PathBuf> {
        let looked_for = self.machine_policy.is_some();
        looked_for.then(|| self.base.join("policy").join("followed.json"))
    }

    /// Every directory, with what it is for.
    pub fn directories(&self) -> Vec<(&'static str, PathBuf)> {
        vec![
            ("root", self.root.clone()),
            ("bin", self.bin()),
            ("cache", self.cache()),
            ("downloads", self.downloads()),
            ("db", self.db_dir()),
            ("registries", self.registries()),
            ("packages", self.packages()),
            ("logs", self.logs()),
            ("tmp", self.tmp()),
            ("state", self.state()),
        ]
    }

    /// Creates the directories that do not exist yet.
    pub fn ensure(&self) -> io::Result<()> {
        for (_, dir) in self.directories() {
            create_private(&dir)?;
        }
        Ok(())
    }
}

/// Creates a directory only its owner can write to.
pub fn create_private(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    if dir.is_dir() {
        return Ok(());
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_is_under_one_root() {
        let root = std::env::temp_dir().join(format!("ferro-paths-{}", std::process::id()));
        let paths = Paths::at(&root);
        paths.ensure().unwrap();
        paths.ensure().unwrap();
        for (name, dir) in paths.directories() {
            assert!(dir.is_dir() && dir.starts_with(&root), "{name}");
        }
        assert_eq!(
            paths.package_dir("ripgrep", "16.0.0"),
            root.join("packages/ripgrep/16.0.0")
        );
        assert_eq!(paths.config_file(), root.join("config.toml"));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
