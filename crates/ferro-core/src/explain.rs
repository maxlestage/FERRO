//! `--explain`: an operation described before it runs, step by step, with the reason
//! of each step: why a package is there, which version and why, where it comes from,
//! how it is verified, what it changes. Nothing is done.

use std::collections::BTreeSet;

use serde::Serialize;

use crate::{Change, Error, Ferro, Plan, UpgradeImpact};

/// An operation, explained.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Explanation {
    /// `install`, `upgrade` or `uninstall`.
    pub action: &'static str,
    pub steps: Vec<ExplainedStep>,
    /// What holds for the whole operation.
    pub notes: Vec<String>,
}

/// One package of the operation, and why each thing happens to it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct ExplainedStep {
    pub package: String,
    pub version: String,
    /// Why it is part of the operation.
    pub why: String,
    /// What will be done, in order, each with its reason.
    pub actions: Vec<String>,
}

impl Ferro {
    /// The plan of an installation or an upgrade, explained.
    pub fn explain_plan(&self, plan: &Plan) -> Explanation {
        let installed = self.db.all_installed().unwrap_or_default();
        // What an upgrade changes for the packages that use what it replaces.
        let impact = match plan.upgrade {
            true => self.own_impact(plan).unwrap_or_default(),
            false => UpgradeImpact::default(),
        };
        let mut steps = Vec::new();
        for step in &plan.steps {
            let formula = &step.formula;
            let name = formula.package.name.as_str();
            let version = formula.package.version.as_str();

            // Why it is there: asked for, or needed by other packages.
            let mut needed_by: Vec<String> = plan
                .steps
                .iter()
                .filter(|other| {
                    other.formula.package.name != name
                        && other.formula.dependencies.packages.iter().any(|d| {
                            ferro_model::Dependency::parse(d).is_ok_and(|d| d.name.as_str() == name)
                        })
                })
                .map(|other| other.formula.package.name.clone())
                .chain(
                    installed
                        .iter()
                        .filter(|p| p.dependencies.iter().any(|d| d == name))
                        .map(|p| p.name.clone()),
                )
                .collect();
            let mut met = BTreeSet::new();
            needed_by.retain(|by| met.insert(by.clone()));
            let change = impact.changes.iter().find(|c| c.package == name);
            // Asked for once, but not now.
            let brought = change.filter(|c| !c.needed_by.is_empty());
            // An upgrade is asked for what is installed, dependencies too.
            let asked = match plan.upgrade {
                true => {
                    step.replaces.is_some()
                        && (plan.asked.is_empty() || plan.asked.iter().any(|n| n == name))
                }
                false => step.explicit,
            };
            let why = match (asked, needed_by.is_empty()) {
                _ if brought.is_some() => {
                    let by = brought.map(|c| c.needed_by.join(", ")).unwrap_or_default();
                    format!("needed by {by} (upgrade)")
                }
                (true, _) if plan.upgrade => "asked for (upgrade)".to_owned(),
                (true, _) => "asked for".to_owned(),
                (false, true) => "a dependency".to_owned(),
                (false, false) => format!("needed by {}", needed_by.join(", ")),
            };

            let mut actions = Vec::new();
            // The version, and why that one.
            let pinned = self.db.pinned(name).ok().flatten();
            let mut offered = self.registries.formulas();
            let from_kept = step.registry != "file"
                && !offered.any(|(r, f)| r == step.registry && f == formula);
            actions.push(match (&step.replaces, pinned) {
                (Some(previous), _) if from_kept && previous == version => {
                    format!("{version} installed again")
                }
                (Some(previous), _) => format!(
                    "{version} replaces the installed {previous}: the newest version of `{}` that every requirement allows",
                    step.registry
                ),
                (None, Some(pin)) => format!("{version}: the version it is pinned at ({pin})"),
                (None, None) => format!(
                    "{version}: the newest version of `{}` that every requirement allows",
                    step.registry
                ),
            });

            // What it changes for the others.
            actions.extend(change.into_iter().flat_map(Change::effects));

            // Who vouches for the formula.
            let signer = self.registries.signer_of(&step.registry, formula);
            actions.push(match (step.registry.as_str(), signer) {
                (registry, _) if from_kept => format!(
                    "its formula is the one kept when it was installed: `{registry}` does not have it now"
                ),
                ("official", _) => match self.registries.official_catalog() {
                    Some(catalog) => format!(
                        "its formula comes from the official registry, whose catalog {} is signed by FERRO's CI",
                        catalog.version
                    ),
                    None => {
                        "its formula comes from the official registry, built into ferro".to_owned()
                    }
                },
                ("file", _) => {
                    "its formula is a file you gave: nobody vouches for it but you".to_owned()
                }
                (registry, Some(signer)) => match signer.delegation {
                    Some(delegation) => format!(
                        "its formula is signed by the key delegated to `{}` ({}), under the registry `{registry}`, verified",
                        delegation.name, delegation.key
                    ),
                    None => format!(
                        "its formula comes from `{registry}`, whose signature ({}) is verified",
                        signer.registry
                    ),
                },
                (registry, None) => format!(
                    "its formula comes from `{registry}`, unsigned: trusted as you trust its author"
                ),
            });

            // Where the files come from, and how they are checked.
            if step.build {
                let reason = if formula.binary_for(self.platform).is_some() {
                    "asked for (--build-from-source)".to_owned()
                } else {
                    format!("there is no precompiled binary for {}", self.platform)
                };
                actions.push(format!("built from source: {reason}"));
                if let Some(source) = &formula.source
                    && let (Some(url), Some(sha256)) = (&source.url, &source.sha256)
                {
                    actions.push(format!(
                        "its sources downloaded from {url}, their SHA-256 ({}…) checked before anything else",
                        &sha256[..sha256.len().min(12)]
                    ));
                }
                actions.push(match self.build_isolation() {
                    Ok(Some(isolation)) => format!(
                        "the build commands shown and accepted first, then run isolated with {isolation}: no network but to fetch Cargo dependencies, writes only in the build directory"
                    ),
                    Ok(None) => "the build commands shown and accepted first, then run with your rights (build.sandbox)".to_owned(),
                    Err(error) => format!("it cannot be built here: {error}"),
                });
            } else if let Some(binary) = formula.binary_for(self.platform) {
                let origin =
                    ferro_model::origin(&binary.url, formula.package.repository.as_deref());
                actions.push(format!(
                    "its precompiled binary for {} downloaded from {} (from {origin}), its SHA-256 ({}…) checked before anything is put in place",
                    self.platform,
                    binary.url,
                    &binary.sha256[..binary.sha256.len().min(12)]
                ));
            }
            let texts = formula.added_texts();
            if !texts.is_empty() {
                actions.push(format!(
                    "added to it: {}, written by its formula and not by its vendor",
                    ferro_model::listed(&texts)
                ));
            }
            actions.push(self.explain_attestation(formula, step.build));
            if !formula.install.bin.is_empty() {
                actions.push(format!(
                    "its commands linked into {}: {}",
                    self.paths.bin().display(),
                    formula
                        .install
                        .bin
                        .iter()
                        .map(|bin| bin.rsplit('/').next().unwrap_or(bin))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if formula.service.is_some() {
                actions.push(format!(
                    "it has a service, which is not started: `ferro services start {name}` starts it"
                ));
            }
            steps.push(ExplainedStep {
                package: name.to_owned(),
                version: version.to_owned(),
                why,
                actions,
            });
        }

        let mut notes = Vec::new();
        for name in &plan.now_asked {
            notes.push(format!(
                "{name} is there as a dependency: it will count as asked for"
            ));
        }
        for (name, version) in &plan.already_installed {
            notes.push(format!(
                "{name} {version} is already installed: left as it is"
            ));
        }
        let aside = impact.held.iter().filter(|held| !held.pinned);
        notes.extend(aside.map(ToString::to_string));
        notes.extend(plan.withdrawn.iter().map(crate::WithdrawnPackage::line));
        notes.extend(crate::Unfollowed::lines(&plan.unfollowed));
        for (name, version) in &plan.held {
            notes.push(format!("{name} is pinned at {version}: left as it is"));
        }
        notes.extend(plan.notes.iter().cloned());
        for dependency in &plan.missing_dependencies {
            notes.push(format!(
                "{dependency} is needed but not installed (--no-dependencies)"
            ));
        }
        if !plan.steps.is_empty() {
            notes.push(
                "each package is a transaction: if one fails, it is undone and the previous version put back; `ferro rollback` undoes it later".to_owned(),
            );
            notes.push(format!(
                "nothing outside {} is changed, no root is needed, no service is started",
                self.paths.root.display()
            ));
        }
        Explanation {
            action: if plan.upgrade { "upgrade" } else { "install" },
            steps,
            notes,
        }
    }

    /// Whether the build attestation of an artifact will be looked for, and where.
    fn explain_attestation(&self, formula: &ferro_model::Formula, build: bool) -> String {
        use ferro_config::Attestations;
        let (mode, required_by) = self.attestations();
        if mode == Attestations::Off {
            return "its build attestation is not looked for (security.attestations off)"
                .to_owned();
        }
        let artifact = if build {
            formula
                .source
                .as_ref()
                .and_then(|s| Some((s.url.clone()?, s.sha256.clone()?, s.attestation.clone())))
        } else {
            formula
                .binary_for(self.platform)
                .map(|b| (b.url.clone(), b.sha256.clone(), b.attestation.clone()))
        };
        let Some((url, sha256, declared)) = artifact else {
            return "no artifact to attest".to_owned();
        };
        match declared.or_else(|| ferro_attest::published_at(&url, &sha256)) {
            Some(place) => format!(
                "its build attestation looked for at {place}: verified when published (a false one stops everything){}",
                if mode == Attestations::Required {
                    ", required"
                } else {
                    ""
                }
            ),
            None if mode == Attestations::Required => {
                format!("it has no build attestation FERRO can find: refused ({required_by})")
            }
            None => "its project publishes no build attestation where FERRO looks".to_owned(),
        }
    }

    /// The removal of packages, explained.
    pub fn explain_uninstall(&self, names: &[String], force: bool) -> Result<Explanation, Error> {
        let mut steps = Vec::new();
        let mut removed: Vec<String> = Vec::new();
        for name in names {
            let why = self.why(name)?;
            let mut actions = Vec::new();
            let others: Vec<&String> = why
                .needed_by
                .iter()
                .filter(|n| !names.contains(n))
                .collect();
            if !others.is_empty() {
                actions.push(if force {
                    format!(
                        "needed by {}: removed anyway (--force), they will miss it",
                        others
                            .iter()
                            .map(|s| s.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                } else {
                    format!(
                        "refused: needed by {} (--force removes it anyway)",
                        others
                            .iter()
                            .map(|s| s.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                });
            }
            if self
                .service_manager()
                .file(&self.service_name(name))
                .is_file()
            {
                actions.push("its service is stopped and forgotten first".to_owned());
            }
            let files = self.db.files(name).map(|f| f.len()).unwrap_or(0);
            actions.push(format!(
                "its {files} file(s) removed from {}",
                self.paths.package_dir(name, &why.version).display()
            ));
            if !why.commands.is_empty() {
                actions.push(format!(
                    "its commands removed from {}: {} (a file you put there yourself stays)",
                    self.paths.bin().display(),
                    why.commands.join(", ")
                ));
            }
            if why.pinned.is_some() {
                actions.push("its pin released".to_owned());
            }
            actions.push(
                "its artifact kept in the cache: `ferro rollback` installs it again".to_owned(),
            );
            removed.push(name.clone());
            steps.push(ExplainedStep {
                package: why.name,
                version: why.version,
                why: if why.explicit {
                    "asked for, when it was installed".to_owned()
                } else {
                    "installed as a dependency".to_owned()
                },
                actions,
            });
        }
        // The dependencies nothing would need any more.
        let mut orphans = Vec::new();
        for package in self.db.all_installed()? {
            if package.explicit || removed.contains(&package.name) {
                continue;
            }
            let dependents = self.db.dependents(&package.name)?;
            if !dependents.is_empty() && dependents.iter().all(|d| removed.contains(d)) {
                orphans.push(package.name);
            }
        }
        let mut notes = Vec::new();
        if !orphans.is_empty() {
            notes.push(format!(
                "nothing will need {} any more: `ferro autoremove` removes them afterwards",
                orphans.join(", ")
            ));
        }
        notes.push("each removal is a transaction, undone by `ferro rollback`".to_owned());
        Ok(Explanation {
            action: "uninstall",
            steps,
            notes,
        })
    }
}
