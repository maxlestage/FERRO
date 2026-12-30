//! `ferro env`: the environment variables FERRO gives a shell, each with its reason;
//! written out for a shell, a `.env` file or JSON; compared with the environment of
//! the shell that asks, or with the one of another directory.
//!
//! FERRO sets few of them: `PATH` (its commands, and the versions a directory asks
//! for ahead of them), `FERRO_HOME` and `FERRO_PROFILE` when they are in use; the
//! services of packages run with the variables of their formula, listed too.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::{Error, Ferro, project};

/// A directory FERRO puts on the `PATH`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct PathEntry {
    pub directory: PathBuf,
    /// Why it is there.
    pub why: String,
}

/// A variable FERRO sets.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub why: String,
}

/// A package a directory asks for, and the version that answers it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct DirectoryVersion {
    pub package: String,
    pub wanted: String,
    /// `None`: no installed version answers (`ferro install` installs it).
    pub version: Option<String>,
    pub file: PathBuf,
}

/// The variables a service runs with.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct ServiceVariables {
    pub package: String,
    pub variables: Vec<(String, String)>,
}

/// What FERRO gives a shell in a directory.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Environment {
    pub directory: PathBuf,
    /// The directories FERRO puts on the `PATH`, in order.
    pub path_entries: Vec<PathEntry>,
    /// The whole `PATH`: FERRO's directories, then those of the shell.
    pub path: Vec<PathBuf>,
    pub variables: Vec<Variable>,
    pub versions: Vec<DirectoryVersion>,
    pub services: Vec<ServiceVariables>,
}

/// A difference between two environments.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct EnvDifference {
    pub name: String,
    /// What FERRO gives (or the first directory).
    pub expected: Option<String>,
    /// What the shell has (or the second directory).
    pub actual: Option<String>,
    pub note: String,
}

impl Environment {
    /// The value of each variable to set, `PATH` first.
    pub fn assignments(&self) -> Vec<(String, String)> {
        let path = std::env::join_paths(&self.path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut all = vec![("PATH".to_owned(), path)];
        all.extend(
            self.variables
                .iter()
                .map(|v| (v.name.clone(), v.value.clone())),
        );
        all
    }

    /// Written for a shell (`sh`, `bash`, `zsh`, `fish`), a `.env` file (`dotenv`)
    /// or as JSON (`json`).
    pub fn export(&self, format: &str) -> String {
        let quote = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
        let assignments = self.assignments();
        match format {
            "fish" => assignments
                .iter()
                .map(|(name, value)| {
                    if name == "PATH" {
                        let entries: Vec<String> = self
                            .path
                            .iter()
                            .map(|p| quote(&p.display().to_string()))
                            .collect();
                        format!("set -gx PATH {};\n", entries.join(" "))
                    } else {
                        format!("set -gx {name} {};\n", quote(value))
                    }
                })
                .collect(),
            "dotenv" => assignments
                .iter()
                .map(|(name, value)| format!("{name}=\"{}\"\n", value.replace('"', "\\\"")))
                .collect(),
            "json" => {
                let map: serde_json::Map<String, serde_json::Value> = assignments
                    .into_iter()
                    .map(|(name, value)| (name, serde_json::Value::String(value)))
                    .collect();
                format!(
                    "{}\n",
                    serde_json::to_string_pretty(&map).unwrap_or_default()
                )
            }
            _ => assignments
                .iter()
                .map(|(name, value)| format!("export {name}={};\n", quote(value)))
                .collect(),
        }
    }

    /// How a shell's environment (`current`: its `PATH` and a way to read a
    /// variable) differs from this one.
    pub fn compare_with_shell(
        &self,
        current_path: &[PathBuf],
        read: &dyn Fn(&str) -> Option<String>,
    ) -> Vec<EnvDifference> {
        let mut differences = Vec::new();
        for entry in &self.path_entries {
            match current_path.iter().position(|p| *p == entry.directory) {
                None => differences.push(EnvDifference {
                    name: "PATH".to_owned(),
                    expected: Some(entry.directory.display().to_string()),
                    actual: None,
                    note: format!("missing from the PATH of this shell ({})", entry.why),
                }),
                Some(at) => {
                    // A directory ahead of it with a command of the same name wins.
                    let ahead: Vec<String> = current_path[..at]
                        .iter()
                        .filter(|p| !self.path_entries.iter().any(|e| e.directory == **p))
                        .filter(|p| {
                            std::fs::read_dir(&entry.directory)
                                .into_iter()
                                .flatten()
                                .flatten()
                                .any(|command| p.join(command.file_name()).exists())
                        })
                        .map(|p| p.display().to_string())
                        .collect();
                    if !ahead.is_empty() {
                        differences.push(EnvDifference {
                            name: "PATH".to_owned(),
                            expected: Some(entry.directory.display().to_string()),
                            actual: Some(ahead.join(", ")),
                            note: format!(
                                "{} comes after directories with commands of the same name: those run instead",
                                entry.directory.display()
                            ),
                        });
                    }
                }
            }
        }
        for variable in &self.variables {
            let actual = read(&variable.name);
            if actual.as_deref() != Some(variable.value.as_str()) {
                differences.push(EnvDifference {
                    name: variable.name.clone(),
                    expected: Some(variable.value.clone()),
                    actual,
                    note: variable.why.clone(),
                });
            }
        }
        differences
    }

    /// How another directory's environment (`other`) differs from this one.
    pub fn compare_with(&self, other: &Environment) -> Vec<EnvDifference> {
        let mut differences = Vec::new();
        let mut names: Vec<&str> = self
            .versions
            .iter()
            .chain(&other.versions)
            .map(|v| v.package.as_str())
            .collect();
        names.sort();
        names.dedup();
        let describe = |env: &Environment, name: &str| {
            env.versions.iter().find(|v| v.package == name).map(|v| {
                format!(
                    "{} ({})",
                    v.version.as_deref().unwrap_or("not installed"),
                    v.wanted
                )
            })
        };
        for name in names {
            let (a, b) = (describe(self, name), describe(other, name));
            if a != b {
                differences.push(EnvDifference {
                    name: name.to_owned(),
                    expected: a,
                    actual: b,
                    note: "the version of the package each directory asks for".to_owned(),
                });
            }
        }
        if self.path_entries != other.path_entries {
            let show = |env: &Environment| {
                env.path_entries
                    .iter()
                    .map(|e| e.directory.display().to_string())
                    .collect::<Vec<_>>()
                    .join(":")
            };
            differences.push(EnvDifference {
                name: "PATH".to_owned(),
                expected: Some(show(self)),
                actual: Some(show(other)),
                note: "the directories FERRO puts on the PATH".to_owned(),
            });
        }
        for variable in &self.variables {
            let theirs = other.variables.iter().find(|v| v.name == variable.name);
            if theirs.map(|v| &v.value) != Some(&variable.value) {
                differences.push(EnvDifference {
                    name: variable.name.clone(),
                    expected: Some(variable.value.clone()),
                    actual: theirs.map(|v| v.value.clone()),
                    note: variable.why.clone(),
                });
            }
        }
        differences
    }
}

impl Ferro {
    /// What FERRO gives a shell in `directory` whose `PATH` is `shell_path`.
    pub fn environment_in(
        &self,
        directory: &Path,
        shell_path: &[PathBuf],
    ) -> Result<Environment, Error> {
        let tools = project::tools(directory)?;
        let env = project::Env::of(&self.paths, tools);
        let commands = env.directory(&self.paths).map_err(|source| Error::Io {
            action: "prepare",
            path: self.paths.tools().display().to_string(),
            source,
        })?;
        let path = project::path_with(shell_path.to_vec(), &self.paths, commands.as_deref());

        let mut path_entries = Vec::new();
        if let Some(commands) = &commands {
            let asked: Vec<String> = env
                .tools
                .iter()
                .filter(|t| !t.active && t.version.is_some())
                .map(|t| format!("{} {}", t.tool.name, t.version.as_deref().unwrap_or("")))
                .collect();
            path_entries.push(PathEntry {
                directory: commands.clone(),
                why: format!("the versions this directory asks for: {}", asked.join(", ")),
            });
        }
        let (bin, active) = (self.paths.bin(), self.paths.active_bin());
        if let Some(own) = path.iter().find(|p| **p == bin || **p == active) {
            path_entries.push(PathEntry {
                directory: own.clone(),
                why: if *own == active {
                    "the commands of the profile in use (they follow `ferro profile switch`)"
                        .to_owned()
                } else {
                    "the commands of the installed packages".to_owned()
                },
            });
        }

        let mut variables = Vec::new();
        let default_home = ferro_platform::home_dir()
            .map(|home| home.join(".ferro"))
            .ok();
        if default_home.as_deref() != Some(self.paths.base.as_path()) {
            variables.push(Variable {
                name: "FERRO_HOME".to_owned(),
                value: self.paths.base.display().to_string(),
                why: "where FERRO lives, instead of ~/.ferro".to_owned(),
            });
        }
        if let Some(profile) = &self.paths.profile {
            variables.push(Variable {
                name: "FERRO_PROFILE".to_owned(),
                value: profile.clone(),
                why: "the isolated profile this shell uses".to_owned(),
            });
        }

        let versions = env
            .tools
            .iter()
            .map(|t| DirectoryVersion {
                package: t.tool.name.clone(),
                wanted: t.tool.want.to_string(),
                version: t.version.clone(),
                file: t.tool.file.clone(),
            })
            .collect();

        let mut services = Vec::new();
        for package in self.db.all_installed()? {
            let Some(formula) = package
                .formula
                .as_deref()
                .and_then(|text| ferro_formula::parse_kept(text, &package.name).ok())
            else {
                continue;
            };
            if let Some(service) = formula.service
                && !service.environment.is_empty()
            {
                services.push(ServiceVariables {
                    package: package.name,
                    variables: service.environment.into_iter().collect(),
                });
            }
        }
        Ok(Environment {
            directory: directory.to_owned(),
            path_entries,
            path,
            variables,
            versions,
            services,
        })
    }
}
