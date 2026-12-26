//! `ferro conflict`: what stands in the way, found and explained. Between the
//! installed packages: a command two packages claim, a command of a package hidden
//! by another program earlier on the `PATH`, a command that leads elsewhere, a
//! dependency missing or at a version its dependent does not accept, a pin that
//! holds a package below what another needs, a package whose name now exists in
//! several registries. For packages about to be installed: everything that would
//! stop or change the installation, before anything is downloaded.

use std::collections::BTreeMap;
use std::path::PathBuf;

use ferro_brew::BrewError;
use ferro_model::parse_version;
use serde::Serialize;

use crate::{Error, Ferro, InstallOptions, Target, full_name, graph};

/// One conflict.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Conflict {
    /// `command`, `shadowed`, `link`, `dependency`, `pin`, `registry`, `plan` or
    /// `policy`.
    pub kind: &'static str,
    /// The packages involved.
    pub packages: Vec<String>,
    /// What is wrong, in words.
    pub detail: String,
    /// What would settle it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

impl Ferro {
    /// The conflicts between the installed packages; with `candidates`, those that
    /// installing them would meet (nothing is installed). `path`: the `PATH` the
    /// commands are looked for in.
    pub fn conflicts(
        &self,
        candidates: &[String],
        path: &[PathBuf],
    ) -> Result<Vec<Conflict>, Error> {
        if let Some(theirs) = candidates.iter().find(|name| full_name(name).is_some()) {
            return Err(BrewError::Refused(format!(
                "{theirs} is a package of Homebrew: `ferro conflict` is only about FERRO's own"
            ))
            .into());
        }
        let mut conflicts = Vec::new();
        let installed = self.db.all_installed()?;
        let by_name: BTreeMap<&str, &ferro_model::InstalledPackage> =
            installed.iter().map(|p| (p.name.as_str(), p)).collect();

        // A command claimed by several packages.
        let mut owners: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for package in &installed {
            for command in &package.bins {
                owners.entry(command).or_default().push(&package.name);
            }
        }
        for (command, packages) in &owners {
            if packages.len() > 1 {
                let link = self.paths.bin().join(command);
                let runs = std::fs::read_link(&link)
                    .ok()
                    .and_then(|target| {
                        packages.iter().find(|name| {
                            let package = by_name[**name];
                            crate::is_inside(
                                &target,
                                &self.paths.package_dir(&package.name, &package.version),
                            )
                        })
                    })
                    .map(|name| format!("`{command}` runs the one of {name}"))
                    .unwrap_or_else(|| format!("`{command}` leads to neither"));
                conflicts.push(Conflict {
                    kind: "command",
                    packages: packages.iter().map(|s| (*s).to_owned()).collect(),
                    detail: format!(
                        "the command `{command}` is claimed by {}: {runs}",
                        packages.join(" and ")
                    ),
                    fix: Some(format!(
                        "keep one: `ferro uninstall {}`",
                        packages.last().copied().unwrap_or_default()
                    )),
                });
            }
        }

        let bin = self.paths.bin();
        let active = self.paths.active_bin();
        for package in &installed {
            let directory = self.paths.package_dir(&package.name, &package.version);
            let quarantined = self.db.quarantine(&package.name)?.is_some();
            for command in &package.bins {
                // Its link leads into it.
                let link = bin.join(command);
                if !quarantined {
                    let target = std::fs::read_link(&link).ok();
                    if !target
                        .as_ref()
                        .is_some_and(|t| crate::is_inside(t, &directory))
                        && owners.get(command.as_str()).is_some_and(|o| o.len() == 1)
                    {
                        conflicts.push(Conflict {
                            kind: "link",
                            packages: vec![package.name.clone()],
                            detail: match target {
                                Some(target) => format!(
                                    "`{command}` of {} leads to {}, outside the package",
                                    package.name,
                                    target.display()
                                ),
                                None => format!(
                                    "`{command}` of {} is not in {}",
                                    package.name,
                                    bin.display()
                                ),
                            },
                            fix: Some(match self.withdrawn_package(package, false)? {
                                Some(withdrawn) => withdrawn.remedy,
                                None => format!("`ferro install --force {}`", package.name),
                            }),
                        });
                    }
                }
                // Another program of that name earlier on the PATH.
                let ours = path.iter().position(|p| *p == bin || *p == active);
                let first = path
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| !self.paths.is_tools(p))
                    .find(|(_, p)| p.join(command).is_file());
                if let (Some(ours), Some((at, other))) = (ours, first)
                    && at < ours
                {
                    conflicts.push(Conflict {
                        kind: "shadowed",
                        packages: vec![package.name.clone()],
                        detail: format!(
                            "`{command}` runs {} (earlier on the PATH), not the one of {}",
                            other.join(command).display(),
                            package.name
                        ),
                        fix: Some(format!(
                            "put {} ahead of {} on the PATH, or remove the other program",
                            bin.display(),
                            other.display()
                        )),
                    });
                }
            }

            // Its dependencies, at versions it accepts.
            let Some(wanted) = graph::written(package) else {
                continue;
            };
            for (requirement, dependency) in wanted {
                let name = dependency.name.as_str();
                match by_name.get(name) {
                    None => conflicts.push(Conflict {
                        kind: "dependency",
                        packages: vec![package.name.clone(), name.to_owned()],
                        detail: format!(
                            "{} needs {requirement}, which is not installed",
                            package.name
                        ),
                        fix: Some(format!("`ferro install {name}`")),
                    }),
                    Some(installed) => {
                        let accepted =
                            parse_version(&installed.version).is_ok_and(|v| dependency.accepts(&v));
                        if !accepted {
                            let pinned = self.db.pinned(name)?;
                            conflicts.push(Conflict {
                                kind: if pinned.is_some() {
                                    "pin"
                                } else {
                                    "dependency"
                                },
                                packages: vec![package.name.clone(), name.to_owned()],
                                detail: format!(
                                    "{} needs {requirement}, and {name} {} is installed{}",
                                    package.name,
                                    installed.version,
                                    if pinned.is_some() { " (pinned)" } else { "" }
                                ),
                                fix: Some(if pinned.is_some() {
                                    format!("`ferro unpin {name}`, then `ferro upgrade {name}`")
                                } else {
                                    format!("`ferro upgrade {name}`")
                                }),
                            });
                        }
                    }
                }
            }
        }

        // A name several registries now have.
        let mut registries_of: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (registry, formula) in self.registries.formulas() {
            let list = registries_of
                .entry(formula.package.name.as_str())
                .or_default();
            if !list.contains(&registry) {
                list.push(registry);
            }
        }
        for package in &installed {
            if let Some(registries) = registries_of.get(package.name.as_str())
                && registries.len() > 1
            {
                let others = self.others(package)?.into_iter().map(|other| {
                    let named = [format!("{other}/{}", package.name)];
                    crate::followed::from_another("--force ", &named, &format!("`{other}`"))
                });
                let others: Vec<String> = others.collect();
                conflicts.push(Conflict {
                    kind: "registry",
                    packages: vec![package.name.clone()],
                    detail: format!(
                        "{} (installed from `{}`) exists in several registries: {}",
                        package.name,
                        package.registry,
                        registries.join(", ")
                    ),
                    fix: match (package.registry.as_str(), others.join(", or ")) {
                        ("file", others) if others.is_empty() => None,
                        ("file", others) => Some(format!("choose one: {others}")),
                        (its, others) if others.is_empty() => {
                            Some(format!("it is upgraded from `{its}` only"))
                        }
                        (its, others) => {
                            Some(format!("it is upgraded from `{its}` only. {others}"))
                        }
                    },
                });
            }
        }

        // What installing the candidates would meet.
        if !candidates.is_empty() {
            let targets = candidates
                .iter()
                .map(|c| Target::parse(c))
                .collect::<Result<Vec<_>, _>>()?;
            match self.plan_install(&targets, InstallOptions::default()) {
                Err(error) => conflicts.push(Conflict {
                    kind: if matches!(error, Error::Policy { .. }) {
                        "policy"
                    } else {
                        "plan"
                    },
                    packages: candidates.to_vec(),
                    detail: error.to_string(),
                    fix: None,
                }),
                Ok(plan) => {
                    for step in &plan.steps {
                        let name = step.formula.package.name.as_str();
                        for bin in &step.formula.install.bin {
                            let Some(command) = ferro_formula::command_name(bin) else {
                                continue;
                            };
                            for owner in owners.get(command).into_iter().flatten() {
                                if *owner != name {
                                    conflicts.push(Conflict {
                                        kind: "command",
                                        packages: vec![name.to_owned(), (*owner).to_owned()],
                                        detail: format!(
                                            "{name} would install the command `{command}`, which belongs to {owner}: the installation would be refused"
                                        ),
                                        fix: Some(format!(
                                            "`ferro uninstall {owner}` first, or keep {owner}"
                                        )),
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(conflicts)
    }
}
