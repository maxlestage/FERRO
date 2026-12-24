//! What a directory's versions give: which installed version answers each package
//! asked for, and the commands that are therefore not the active ones there.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferro_config::Paths;
use ferro_model::parse_version;
use ferro_security::Hasher;

use crate::withdrawn::{WithdrawnVersion, withdrawn};
use crate::{Tool, Want};

/// One installed version of a package, as the links of `bin/` show it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct InstalledVersion {
    pub version: String,
    /// The active version: its commands are in `bin/` under their names.
    pub active: bool,
    /// Its commands, and the file each one runs.
    pub commands: Vec<(String, PathBuf)>,
}

/// The installed versions of every package, read from the links of `bin/`: a
/// command of the active version is linked under its name, one of a version kept
/// beside it as `<command>@<version>`. A package whose commands were taken off the
/// PATH (`ferro quarantine`) has none here, and so is never put back on it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Installed {
    packages: BTreeMap<String, Vec<InstalledVersion>>,
    root: PathBuf,
    /// Those that were withdrawn: chosen only when no other answers.
    withdrawn: Vec<WithdrawnVersion>,
}

impl Installed {
    pub fn scan(paths: &Paths) -> Installed {
        let root = paths.packages();
        let mut packages: BTreeMap<String, Vec<InstalledVersion>> = BTreeMap::new();
        for entry in fs::read_dir(paths.bin()).into_iter().flatten().flatten() {
            let Ok(target) = fs::read_link(entry.path()) else {
                continue;
            };
            let Ok(inside) = target.strip_prefix(&root) else {
                continue;
            };
            let mut parts = inside.components();
            let (Some(name), Some(version), Some(_)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let (Some(name), Some(version), Some(link)) = (
                name.as_os_str().to_str(),
                version.as_os_str().to_str(),
                entry.file_name().to_str().map(str::to_owned),
            ) else {
                continue;
            };
            let (command, active) = match link.strip_suffix(&format!("@{version}")) {
                Some(command) => (command.to_owned(), false),
                None => (link, true),
            };
            let versions = packages.entry(name.to_owned()).or_default();
            let index = match versions.iter().position(|v| v.version == version) {
                Some(index) => index,
                None => {
                    versions.push(InstalledVersion {
                        version: version.to_owned(),
                        active,
                        commands: Vec::new(),
                    });
                    versions.len() - 1
                }
            };
            versions[index].commands.push((command, target));
        }
        for versions in packages.values_mut() {
            versions.sort_by_key(|v| parse_version(&v.version).ok());
            for version in versions {
                version.commands.sort();
            }
        }
        Installed {
            packages,
            root,
            withdrawn: withdrawn(paths),
        }
    }

    /// The versions of a package, the oldest first.
    pub fn versions(&self, name: &str) -> &[InstalledVersion] {
        self.packages.get(name).map_or(&[], Vec::as_slice)
    }

    /// The newest version of `name` that answers `want`, those that were withdrawn last.
    pub fn best(&self, name: &str, want: &Want) -> Option<&InstalledVersion> {
        let versions = self.versions(name);
        let best = self.choose(name, want, versions.iter().map(|v| v.version.as_str()))?;
        versions.iter().find(|v| v.version == best)
    }

    fn choose<'a>(
        &self,
        name: &str,
        want: &Want,
        versions: impl IntoIterator<Item = &'a str>,
    ) -> Option<&'a str> {
        let (bad, good): (Vec<_>, Vec<_>) = versions
            .into_iter()
            .partition(|version| self.withdrawn(name, version).is_some());
        want.best(good).or_else(|| want.best(bad))
    }

    /// What its registry says of a version that it withdrew.
    fn withdrawn(&self, name: &str, version: &str) -> Option<&str> {
        let mut all = self.withdrawn.iter();
        all.find(|w| w.name == name && w.version == version)
            .map(|w| w.told.as_str())
    }

    /// A version that is installed without any command in `bin/` (a library, or a
    /// package in quarantine): nothing to put on the PATH, but it is there.
    fn without_commands(&self, name: &str, want: &Want) -> Option<String> {
        let versions: Vec<String> = fs::read_dir(self.root.join(name))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        self.choose(name, want, versions.iter().map(String::as_str))
            .map(str::to_owned)
    }
}

/// A package a directory asks for, and the installed version that answers.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Resolved {
    pub tool: Tool,
    /// `None`: no installed version answers (`ferro install` installs it).
    pub version: Option<String>,
    /// The version is the active one: its commands are those of `bin/` already.
    pub active: bool,
    /// The version was withdrawn, and no other answers: what its registry says of it.
    pub withdrawn: Option<String>,
}

impl Resolved {
    /// What is said where a version that was withdrawn is used.
    pub fn warning(&self) -> Option<String> {
        let (told, version) = (self.withdrawn.as_ref()?, self.version.as_ref()?);
        let Tool { name, want, .. } = &self.tool;
        Some(format!(
            "{name} {version}: {told}. No other installed version answers `{name} = \"{want}\"`: `ferro outdated` says what to do"
        ))
    }
}

/// What a directory's `ferro.toml` files give.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Env {
    pub tools: Vec<Resolved>,
    /// The commands that are not the active ones here, and the file each one runs.
    pub commands: BTreeMap<String, PathBuf>,
}

impl Env {
    /// Resolves `tools` against what is installed. Without tools, nothing is read.
    pub fn of(paths: &Paths, tools: Vec<Tool>) -> Env {
        if tools.is_empty() {
            return Env::default();
        }
        let installed = Installed::scan(paths);
        let mut env = Env::default();
        for tool in tools {
            let resolved = match installed.best(&tool.name, &tool.want) {
                Some(found) => {
                    if !found.active {
                        env.commands.extend(found.commands.iter().cloned());
                    }
                    Resolved {
                        version: Some(found.version.clone()),
                        active: found.active,
                        withdrawn: None,
                        tool,
                    }
                }
                None => Resolved {
                    version: installed.without_commands(&tool.name, &tool.want),
                    active: true,
                    withdrawn: None,
                    tool,
                },
            };
            let told = resolved
                .version
                .as_deref()
                .and_then(|version| installed.withdrawn(&resolved.tool.name, version))
                .map(str::to_owned);
            let resolved = Resolved {
                withdrawn: told,
                ..resolved
            };
            env.tools.push(resolved);
        }
        env
    }

    /// The packages asked for that no installed version answers.
    pub fn missing(&self) -> impl Iterator<Item = &Resolved> {
        self.tools.iter().filter(|tool| tool.version.is_none())
    }

    /// What to say of the versions used here that were withdrawn.
    pub fn warnings(&self) -> impl Iterator<Item = String> {
        self.tools.iter().filter_map(Resolved::warning)
    }

    /// The name of the directory that holds these commands: the same commands, the
    /// same directory. `None` when every command is the active one.
    fn key(&self) -> Option<String> {
        if self.commands.is_empty() {
            return None;
        }
        let mut hasher = Hasher::new();
        for (command, target) in &self.commands {
            hasher.update(command.as_bytes());
            hasher.update(b"\0");
            hasher.update(target.as_os_str().as_encoded_bytes());
            hasher.update(b"\0");
        }
        Some(hasher.finish().as_str()[..16].to_owned())
    }

    /// Changes whenever what the directory asks for, or what answers it, changes:
    /// the shell hook says something only then. Empty without any tool.
    pub fn state(&self) -> String {
        if self.tools.is_empty() {
            return String::new();
        }
        let mut hasher = Hasher::new();
        for resolved in &self.tools {
            let line = format!(
                "{}\0{}\0{}\0{}\0{}\n",
                resolved.tool.name,
                resolved.tool.want,
                resolved.tool.file.display(),
                resolved.version.as_deref().unwrap_or("-"),
                resolved.active
            );
            hasher.update(line.as_bytes());
        }
        hasher.update(self.key().unwrap_or_default().as_bytes());
        hasher.finish().as_str()[..16].to_owned()
    }

    /// The directory to put on the PATH ahead of `bin/`, made if it does not exist:
    /// one link per command. `None` when every command is the active one.
    pub fn directory(&self, paths: &Paths) -> io::Result<Option<PathBuf>> {
        let Some(key) = self.key() else {
            return Ok(None);
        };
        let envs = paths.tools();
        let directory = envs.join(&key);
        if directory.is_dir() {
            return Ok(Some(directory));
        }
        // Made aside, then moved: a shell never sees half of it.
        let aside = envs.join(format!(".{key}.{}", std::process::id()));
        let _ = fs::remove_dir_all(&aside);
        fs::create_dir_all(&aside)?;
        for (command, target) in &self.commands {
            ferro_platform::symlink(target, &aside.join(command))?;
        }
        if fs::rename(&aside, &directory).is_err() {
            // Another shell made it first.
            let _ = fs::remove_dir_all(&aside);
            if !directory.is_dir() {
                return Err(io::Error::other(format!(
                    "cannot create {}",
                    directory.display()
                )));
            }
        }
        sweep(&envs, &directory);
        Ok(Some(directory))
    }
}

/// Removes the directories of links that lead nowhere any more (their version was
/// uninstalled): a shell that still has one on its PATH gets the active commands.
fn sweep(envs: &Path, keep: &Path) {
    for entry in fs::read_dir(envs).into_iter().flatten().flatten() {
        let path = entry.path();
        if path == keep || entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let broken = fs::read_dir(&path)
            .into_iter()
            .flatten()
            .flatten()
            .any(|link| fs::metadata(link.path()).is_err());
        if broken {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

/// `path` as a directory's versions want it: `directory` (its commands that are not
/// the active ones) just ahead of the commands of the environment in use, and no
/// directory of another set of versions. The commands of the environment are its
/// `bin/`, or `active/bin`, which follows the profile in use; when neither is on the
/// `PATH`, one is added in front: `active/bin` once profiles are in use, `bin/`
/// otherwise.
pub fn path_with(path: Vec<PathBuf>, paths: &Paths, directory: Option<&Path>) -> Vec<PathBuf> {
    let (bin, active) = (paths.bin(), paths.active_bin());
    let mut path: Vec<PathBuf> = path.into_iter().filter(|p| !paths.is_tools(p)).collect();
    let at = match path.iter().position(|p| *p == bin || *p == active) {
        Some(at) => at,
        None => {
            // `active` exists once a profile was switched to; it is a link.
            let followed = active.parent().is_some_and(|link| link.is_symlink());
            path.insert(0, if followed { active } else { bin });
            0
        }
    };
    if let Some(directory) = directory {
        path.insert(at, directory.to_path_buf());
    }
    path
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use ferro_testkit::TempDir;

    use super::*;

    /// An installation with `tool` 2.0.0 active and 1.0.0 and 1.5.0 kept beside it,
    /// and `lib` 3.0.0 without any command.
    fn world() -> (TempDir, Paths) {
        let dir = TempDir::new("env");
        let paths = Paths::at(dir.path().join("ferro"));
        paths.ensure().unwrap();
        for version in ["1.0.0", "1.5.0", "2.0.0"] {
            let package = paths.package_dir("tool", version);
            fs::create_dir_all(package.join("bin")).unwrap();
            fs::write(package.join("bin/tool"), version).unwrap();
            let link = if version == "2.0.0" {
                "tool".to_owned()
            } else {
                format!("tool@{version}")
            };
            ferro_platform::symlink(&package.join("bin/tool"), &paths.bin().join(link)).unwrap();
        }
        fs::create_dir_all(paths.package_dir("lib", "3.0.0")).unwrap();
        // Not FERRO's: ignored.
        fs::write(paths.bin().join("ferro"), "").unwrap();
        ferro_platform::symlink(Path::new("/bin/sh"), &paths.bin().join("sh")).unwrap();
        (dir, paths)
    }

    fn tool(name: &str, want: &str) -> Tool {
        Tool {
            name: name.to_owned(),
            want: Want::parse(want).unwrap(),
            file: PathBuf::from("/project/ferro.toml"),
        }
    }

    #[test]
    fn the_links_say_what_is_installed() {
        let (_dir, paths) = world();
        let installed = Installed::scan(&paths);
        let versions = installed.versions("tool");
        assert_eq!(
            versions
                .iter()
                .map(|v| (v.version.as_str(), v.active))
                .collect::<Vec<_>>(),
            [("1.0.0", false), ("1.5.0", false), ("2.0.0", true)]
        );
        assert_eq!(versions[0].commands[0].0, "tool");
        assert!(installed.versions("sh").is_empty() && installed.versions("lib").is_empty());
        let best = |want: &str| {
            installed
                .best("tool", &Want::parse(want).unwrap())
                .map(|v| v.version.clone())
        };
        assert_eq!(best("1").as_deref(), Some("1.5.0"));
        assert_eq!(best("latest").as_deref(), Some("2.0.0"));
        assert_eq!(best("3"), None);
    }

    #[test]
    fn only_the_commands_that_are_not_active_are_linked() {
        let (_dir, paths) = world();
        // The active version: nothing to put on the PATH.
        let env = Env::of(&paths, vec![tool("tool", "2"), tool("lib", "latest")]);
        assert!(env.commands.is_empty() && env.missing().next().is_none());
        assert_eq!(env.tools[1].version.as_deref(), Some("3.0.0"));
        assert_eq!(env.directory(&paths).unwrap(), None);
        assert!(!paths.tools().exists());

        let env = Env::of(&paths, vec![tool("tool", "1"), tool("absent", "1")]);
        assert_eq!(env.tools[0].version.as_deref(), Some("1.5.0"));
        assert!(!env.tools[0].active);
        assert_eq!(
            env.missing().map(|t| &*t.tool.name).collect::<Vec<_>>(),
            ["absent"]
        );
        let directory = env.directory(&paths).unwrap().unwrap();
        assert_eq!(fs::read_to_string(directory.join("tool")).unwrap(), "1.5.0");
        // The same versions, the same directory; other versions, another one.
        assert_eq!(env.directory(&paths).unwrap().unwrap(), directory);
        let other = Env::of(&paths, vec![tool("tool", "1.0")]);
        assert_ne!(other.key(), env.key());
        assert_ne!(other.state(), env.state());
        assert_eq!(Env::of(&paths, Vec::new()).state(), "");

        // Uninstalled: the next directory made sweeps the one that leads nowhere.
        fs::remove_dir_all(paths.package_dir("tool", "1.5.0")).unwrap();
        fs::remove_file(paths.bin().join("tool@1.5.0")).unwrap();
        let env = Env::of(&paths, vec![tool("tool", "1")]);
        assert_eq!(env.tools[0].version.as_deref(), Some("1.0.0"));
        let now = env.directory(&paths).unwrap().unwrap();
        assert!(now.join("tool").exists() && !directory.exists());
    }

    #[test]
    fn the_path_gets_the_directory_ahead_of_bin() {
        let paths = Paths::at("/home/u/.ferro");
        let list = |entries: &[&str]| entries.iter().map(PathBuf::from).collect::<Vec<_>>();
        let env = PathBuf::from("/home/u/.ferro/tools/abc");
        // bin/ stays where the user put it.
        assert_eq!(
            path_with(
                list(&["/venv/bin", "/home/u/.ferro/bin", "/usr/bin"]),
                &paths,
                Some(&env)
            ),
            list(&[
                "/venv/bin",
                "/home/u/.ferro/tools/abc",
                "/home/u/.ferro/bin",
                "/usr/bin"
            ])
        );
        // Another directory's versions go; without bin/, it is added in front.
        assert_eq!(
            path_with(
                list(&["/home/u/.ferro/tools/old", "/usr/bin"]),
                &paths,
                None
            ),
            list(&["/home/u/.ferro/bin", "/usr/bin"])
        );
        let same = list(&["/home/u/.ferro/bin", "/usr/bin"]);
        assert_eq!(path_with(same.clone(), &paths, None), same);
    }

    #[test]
    fn the_path_follows_the_profile_in_use() {
        let dir = TempDir::new("env-profile");
        let base = dir.path().join("ferro");
        let default = Paths::at(&base);
        default.ensure().unwrap();
        let profile = Paths::profile(&base, "work");
        profile.ensure().unwrap();
        let usr = PathBuf::from("/usr/bin");
        let directory = profile.tools().join("abc");

        // `active/bin` on the PATH gives the commands of the profile in use: the
        // versions of the directory go ahead of it, and those of the other profile go.
        let had = vec![
            default.tools().join("old"),
            default.active_bin(),
            usr.clone(),
        ];
        assert_eq!(
            path_with(had, &profile, Some(&directory)),
            [directory.clone(), profile.active_bin(), usr.clone()]
        );
        // Only the default `bin/` on the PATH, and a profile in use: once `active`
        // exists, it is what is added.
        let had = vec![default.bin(), usr.clone()];
        assert_eq!(
            path_with(had.clone(), &profile, None),
            [profile.bin(), default.bin(), usr.clone()]
        );
        default.use_profile(Some("work")).unwrap();
        assert_eq!(
            path_with(had, &profile, Some(&directory)),
            [directory, profile.active_bin(), default.bin(), usr]
        );
    }
}
