//! Several versions of a package side by side: the active one (its commands under
//! their names) and versions kept beside it (`<command>@<version>`), switched with
//! `ferro switch`.

use ferro_cache::ArtifactCache;
use ferro_downloader::Options as DownloadOptions;
use ferro_installer::{Installer, Progress, Request};
use ferro_model::{InstalledPackage, PackageSpec};
use ferro_security::Sha256Hex;

use crate::policy::Asked;
use crate::{Error, Ferro, Plan, PlanStep};

impl Ferro {
    /// Plans the installation of the version `spec` names (`node@22.11.0`) beside
    /// the active one: one step, built from source when it has no binary for this
    /// machine (which must be accepted, like any build), after those of what it needs and
    /// that is not installed.
    pub fn plan_side_by_side(&self, spec: &str) -> Result<Plan, Error> {
        let parsed = PackageSpec::parse(spec)?;
        // The user said which one, or has it.
        let followed = |package: InstalledPackage| package.registry != "file";
        let installed = self.db.installed(parsed.name.as_str())?;
        let known = parsed.registry.is_some() || installed.is_some_and(followed);
        if parsed.version.is_none() {
            return Err(Error::NoVersion(spec.to_owned()));
        }
        let found = self.find_its(&parsed, "ferro install --side-by-side")?;
        let formula = found.formula.clone();
        let registry = found.registry.to_owned();
        let name = formula.package.name.clone();
        let build = formula.binary_for(self.platform).is_none();
        if build {
            if formula.build.is_none() || formula.source.is_none() {
                return Err(ferro_installer::InstallError::NoBinary {
                    name,
                    platform: self.platform,
                }
                .into());
            }
            if !self.config.build.enabled {
                return Err(Error::BuildsDisabled { name });
            }
        }
        if let Some(reason) = self.policy_refusal(&registry, &formula, build, false)? {
            return Err(Error::Policy { name, reason });
        }
        // After what it needs, and what is said of it.
        let mut plan = self.plan_needed(&registry, &formula)?;
        if !known {
            let elsewhere = self.withdrawn_elsewhere(&name, &registry);
            plan.notes.splice(..0, elsewhere);
        }
        plan.steps.push(PlanStep {
            formula,
            registry,
            explicit: true,
            replaces: None,
            build,
        });
        self.tell_dependencies(&mut plan)?;
        Ok(plan)
    }

    /// Installs the version planned by [`plan_side_by_side`](Self::plan_side_by_side)
    /// beside the active one. A build from source must have been accepted.
    pub fn install_side_by_side(
        &mut self,
        plan: &Plan,
        progress: &mut dyn Progress,
    ) -> Result<InstalledPackage, Error> {
        let of = plan.steps.len();
        self.go_on(0, of)?;
        self.lock()?;
        self.still_allowed(plan)?;
        let (step, needed) = plan.steps.split_last().ok_or(Error::NothingToRollBack)?;
        if !needed.is_empty() {
            let needed = Plan {
                steps: needed.to_vec(),
                ..Plan::default()
            };
            self.install(&needed, progress)
                .map_err(|error| match error {
                    Error::Stopped { done, .. } => Error::Stopped { done, of },
                    error => error,
                })?;
        }
        let isolation = if step.build {
            self.build_isolation()?
        } else {
            None
        };
        let downloader = self.downloader()?;
        let cache = self
            .config
            .cache
            .enabled
            .then(|| ArtifactCache::new(self.paths.cache()));
        let installer = Installer::new(&self.paths, &downloader, cache, self.platform)
            .with_jobs(self.config.build.jobs as usize)
            .with_readable(
                self.config
                    .build
                    .readable
                    .iter()
                    .map(std::path::PathBuf::from)
                    .collect(),
            )
            .with_isolation(isolation);
        let signed_by = self
            .registries
            .signer_of(&step.registry, &step.formula)
            .map(|signer| signer.to_string());
        let attestation = self
            .attest(&step.formula, step.build, &downloader)
            .map_err(|error| self.or_stopped(error, needed.len(), of))?;
        self.go_on(needed.len(), of)?;
        let request = Request {
            formula: &step.formula,
            registry: &step.registry,
            explicit: true,
            force: false,
            upgrade: false,
            reverts: None,
            build: step.build,
            signed_by: signed_by.as_deref(),
            attestation: attestation.as_deref(),
        };
        installer
            .install_side_by_side(&mut self.db, request, progress)
            .map_err(|error| self.or_stopped(error.into(), needed.len(), of))
    }

    /// The active version of a package, and the versions kept beside it.
    pub fn versions(
        &self,
        name: &str,
    ) -> Result<(Option<InstalledPackage>, Vec<InstalledPackage>), Error> {
        Ok((self.db.installed(name)?, self.db.kept_versions(name)?))
    }

    /// Makes a kept version the active one (refused while the package is pinned).
    /// Returns the new active version and the one now kept.
    pub fn switch(
        &mut self,
        name: &str,
        version: &str,
    ) -> Result<(InstalledPackage, InstalledPackage), Error> {
        self.lock()?;
        self.once_only(name)?;
        if let Some(pinned) = self.db.pinned(name)? {
            return Err(Error::Pinned {
                name: name.to_owned(),
                version: pinned,
            });
        }
        if let Some(kept) = self.db.kept(name, version)?
            && let Some(reason) = self.switch_refusal(&kept)?
        {
            return Err(Error::NotActive {
                name: name.to_owned(),
                version: version.to_owned(),
                reason,
            });
        }
        let downloader = ferro_downloader::Downloader::new(DownloadOptions::default())?;
        let installer = Installer::new(&self.paths, &downloader, None, self.platform);
        let switched = installer.switch(&mut self.db, name, version, false)?;
        // A service of the package now runs the active version.
        self.refresh_service_of(&switched.0);
        Ok(switched)
    }

    /// Why a kept version is not to become the active one: what refuses an installation refuses
    /// it too.
    fn switch_refusal(&self, kept: &InstalledPackage) -> Result<Option<String>, Error> {
        let (registry, name, version) = (&kept.registry, &kept.name, &kept.version);
        if let Some(withdrawn) = self.withdrawal_refusal(registry, name, version) {
            return Ok(Some(withdrawn));
        }
        // It is asked for, or needed, as the one it takes the place of.
        let active = self.db.installed(name)?;
        let explicit = active.map_or(kept.explicit, |active| active.explicit);
        self.refused_by_policies(&InstalledPackage {
            explicit,
            ..kept.clone()
        })
    }

    /// Whether what `step` replaces stays beside it: a directory still asks for it.
    pub(crate) fn stays_beside(&self, step: &PlanStep, force: bool) -> bool {
        let package = &step.formula.package;
        let replaced = step.replaces.as_deref().filter(|_| !force);
        let holding = |old| self.projects_holding(&package.name, old, &package.version);
        replaced.is_some_and(|old| !holding(old).is_empty())
    }

    /// A step that leaves beside it the version it replaces switches to the new one, when that
    /// one is beside already. Why it cannot: that one is not what the step says, or what
    /// refuses an installation refuses it.
    pub(crate) fn beside_refusal(
        &self,
        step: &PlanStep,
        force: bool,
    ) -> Result<Option<String>, Error> {
        let package = &step.formula.package;
        let (name, version) = (&package.name, &package.version);
        if !self.stays_beside(step, force) {
            return Ok(None);
        }
        let Some(kept) = self.db.kept(name, version)? else {
            return Ok(None);
        };
        let digest = match step.build {
            true => (step.formula.source.as_ref()).and_then(|source| source.sha256.clone()),
            false => (step.formula.binary_for(self.platform)).map(|binary| binary.sha256.clone()),
        };
        let digest = digest.and_then(|digest| Sha256Hex::parse(&digest).ok());
        let another = if kept.registry != step.registry {
            Some(format!(
                "comes from registry `{}`, and not from `{}`",
                kept.registry, step.registry
            ))
        } else if kept.built != step.build {
            Some(match kept.built {
                true => "was built from source, and is not the binary published".to_owned(),
                false => "is the binary published, and was not built from source".to_owned(),
            })
        } else if digest.is_none_or(|digest| digest.as_str() != kept.sha256) {
            Some(format!(
                "was made from other files than those `{}` gives now",
                step.registry
            ))
        } else {
            None
        };
        let why = match another {
            Some(another) => another,
            None => match self.switch_refusal(&kept)? {
                Some(refused) => format!("cannot be used: {refused}"),
                None => return Ok(None),
            },
        };
        Ok(Some(format!(
            "the {version} that is kept beside the version in use {why}. `ferro uninstall {name}@{version}` removes it"
        )))
    }

    /// Why the policies refuse a package as it is here, in use or kept beside.
    pub(crate) fn refused_by_policies(
        &self,
        package: &InstalledPackage,
    ) -> Result<Option<String>, Error> {
        let formula = package.formula.as_deref();
        let formula = formula.and_then(|text| ferro_formula::parse_kept(text, &package.name).ok());
        let refused = match formula {
            Some(formula) => {
                let needed = !package.explicit;
                self.policies_refusal(&package.registry, &formula, package.built, needed)?
            }
            // Installed by FERRO 0.3 or older: its name and its version are known all the same.
            None => self.policy_file_refusal(Asked::installed(package), package.built),
        };
        Ok(refused.or_else(|| self.unattested(package)))
    }

    /// Refuses that an installed package becomes one asked for, when the policy lets it in
    /// only as others need it.
    pub fn check_ask_for(&self, name: &str) -> Result<(), Error> {
        let there = self.db.installed(name)?.filter(|p| !p.explicit);
        match there.and_then(|p| self.policy_asking_refusal(Asked::installed(&p))) {
            Some(reason) => Err(Error::Policy {
                name: name.to_owned(),
                reason,
            }),
            None => Ok(()),
        }
    }

    /// Records that the user asked for an installed package. Returns whether it was there as
    /// a dependency until then.
    pub fn ask_for(&mut self, name: &str) -> Result<bool, Error> {
        self.lock()?;
        self.check_ask_for(name)?;
        Ok(self.db.ask_for(name)?)
    }

    /// An older FERRO could leave a version both in use and kept beside: it is only in use.
    pub(crate) fn once_only(&mut self, name: &str) -> Result<(), Error> {
        if let Some(active) = self.db.installed(name)?
            && self.db.kept(name, &active.version)?.is_some()
        {
            self.remove_kept(name, &active.version)?;
        }
        Ok(())
    }

    /// Whether `name` is installed, in `version` if it is given: the active one or one kept.
    pub fn is_here(&self, name: &str, version: Option<&str>) -> Result<bool, Error> {
        let mut here = self.db.kept_versions(name)?;
        here.extend(self.db.installed(name)?);
        Ok(here
            .iter()
            .any(|package| version.is_none_or(|version| package.version == version)))
    }

    /// What removing these one after the other takes away, each with the version it was asked
    /// for with, if any; or why one of them would be refused. Changes nothing.
    pub fn would_uninstall(
        &self,
        targets: &[(&str, Option<&str>)],
        force: bool,
    ) -> Result<Vec<InstalledPackage>, Error> {
        let mut gone: Vec<InstalledPackage> = Vec::new();
        for (name, version) in targets {
            let is_gone = |version: &str| {
                let mut gone = gone.iter();
                gone.any(|p| p.name == *name && p.version == version)
            };
            let active = self.db.installed(name)?;
            let active = active.filter(|p| !is_gone(&p.version));
            let version = version.filter(|v| active.as_ref().is_none_or(|a| a.version != **v));
            let mut kept = self.db.kept_versions(name)?;
            // One that is both in use and kept is only in use.
            kept.retain(|p| {
                !is_gone(&p.version) && active.as_ref().is_none_or(|a| a.version != p.version)
            });
            if let Some(version) = version {
                let kept = kept.into_iter().find(|p| p.version == *version);
                gone.push(kept.ok_or_else(|| ferro_installer::InstallError::NotKept {
                    name: (*name).to_owned(),
                    version: (*version).to_owned(),
                })?);
                continue;
            }
            if !kept.is_empty() {
                let versions = kept.into_iter().map(|p| p.version).collect();
                return Err(crate::maintain::kept_versions(name, versions));
            }
            let package = active.ok_or_else(|| ferro_installer::InstallError::NotInstalled {
                name: (*name).to_owned(),
            })?;
            let mut by = self.db.dependents(name)?;
            by.retain(|by| !gone.iter().any(|gone| gone.name == *by));
            if !by.is_empty() && !force {
                return Err(ferro_installer::InstallError::Needed {
                    name: (*name).to_owned(),
                    by,
                }
                .into());
            }
            gone.push(package);
        }
        Ok(gone)
    }

    /// Removes a version kept side by side.
    pub fn remove_kept(&mut self, name: &str, version: &str) -> Result<InstalledPackage, Error> {
        self.lock()?;
        let downloader = ferro_downloader::Downloader::new(DownloadOptions::default())?;
        let installer = Installer::new(&self.paths, &downloader, None, self.platform);
        Ok(installer.remove_kept(&mut self.db, name, version)?)
    }
}
