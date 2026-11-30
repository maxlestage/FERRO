//! The directories of an installation of FERRO.

use std::io;
use std::path::{Path, PathBuf};

use ferro_platform::PlatformError;

/// The layout under the root directory.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Paths {
    pub root: PathBuf,
}

impl Paths {
    /// `FERRO_HOME` when it is set, `~/.ferro` otherwise.
    pub fn resolve() -> Result<Paths, PlatformError> {
        match std::env::var_os("FERRO_HOME").filter(|v| !v.is_empty()) {
            Some(root) => Ok(Paths::at(PathBuf::from(root))),
            None => Ok(Paths::at(ferro_platform::home_dir()?.join(".ferro"))),
        }
    }

    pub fn at(root: impl Into<PathBuf>) -> Paths {
        Paths { root: root.into() }
    }

    /// The commands of the installed packages: the directory to put on the PATH.
    pub fn bin(&self) -> PathBuf {
        self.root.join("bin")
    }

    /// Verified artifacts, kept to avoid downloading them again.
    pub fn cache(&self) -> PathBuf {
        self.root.join("cache")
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
    /// are not the active ones: `envs/<key>/<command>`, put on the PATH ahead of
    /// `bin/` by the shell hook. Made when needed; removing them loses nothing.
    pub fn envs(&self) -> PathBuf {
        self.root.join("envs")
    }

    /// The `ferro.toml` files FERRO has seen in use, one per line: an upgrade keeps
    /// the versions they ask for.
    pub fn projects_file(&self) -> PathBuf {
        self.state().join("projects")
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
fn create_private(dir: &Path) -> io::Result<()> {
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
