//! What an installation will do, decided before anything is downloaded: the packages
//! asked for and their dependencies, each once, dependencies first.
//!
//! This is the simple resolution of FERRO 0.1: a dependency is a package name, and the
//! newest formula of that name satisfies it. Version constraints and conflicts belong
//! to the resolver of a later phase.

use ferro_model::{Formula, PackageSpec};

use crate::{Error, Ferro, Target};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct InstallOptions {
    /// Install again what is installed, and replace files FERRO does not know.
    pub force: bool,
    /// Install the packages asked for without their dependencies.
    pub no_dependencies: bool,
}

/// One package to install.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PlanStep {
    pub formula: Formula,
    pub registry: String,
    /// Asked for by the user, as opposed to a dependency.
    pub explicit: bool,
    /// The installed version it replaces.
    pub replaces: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Plan {
    /// In the order they are installed.
    pub steps: Vec<PlanStep>,
    /// Asked for but already there: `(name, version)`.
    pub already_installed: Vec<(String, String)>,
    /// With `no_dependencies`: what the installed packages will miss.
    pub missing_dependencies: Vec<String>,
    pub force: bool,
    /// An upgrade: installed versions are replaced.
    pub upgrade: bool,
    /// Upgrades: pinned packages left alone, `(name, pinned version)`.
    pub held: Vec<(String, String)>,
    /// Upgrades: packages that are already at their newest version.
    pub up_to_date: Vec<String>,
}

impl Ferro {
    /// Decides what installing `targets` means. Fails before anything is downloaded
    /// when a package is unknown, does not support this machine, or has no binary.
    pub fn plan_install(&self, targets: &[Target], options: InstallOptions) -> Result<Plan, Error> {
        let mut plan = Plan {
            force: options.force,
            ..Plan::default()
        };
        for target in targets {
            let (formula, registry) = self.resolve(target)?;
            let mut chain = Vec::new();
            self.visit(formula, registry, true, options, &mut plan, &mut chain)?;
        }
        Ok(plan)
    }

    pub(crate) fn visit(
        &self,
        formula: Formula,
        registry: String,
        explicit: bool,
        options: InstallOptions,
        plan: &mut Plan,
        chain: &mut Vec<String>,
    ) -> Result<(), Error> {
        let name = formula.package.name.clone();
        if chain.contains(&name) {
            let mut cycle = chain.clone();
            cycle.push(name);
            return Err(Error::Cycle { chain: cycle });
        }
        if let Some(step) = plan
            .steps
            .iter_mut()
            .find(|s| s.formula.package.name == name)
        {
            // Asked for and needed by another: asked for.
            step.explicit |= explicit;
            return Ok(());
        }
        let installed = self.db.installed(&name)?;
        // Installing another version of a pinned package is refused.
        if installed.is_some()
            && explicit
            && options.force
            && let Some(pinned) = self.db.pinned(&name)?
            && pinned != formula.package.version
        {
            return Err(Error::Pinned {
                name,
                version: pinned,
            });
        }
        if let Some(installed) = &installed
            && !(explicit && options.force)
        {
            if explicit {
                plan.already_installed
                    .push((name, installed.version.clone()));
            }
            return Ok(());
        }
        if !formula.platform.supports(self.platform) {
            let supported = formula
                .platform
                .os
                .iter()
                .map(|os| os.to_string())
                .chain(formula.platform.arch.iter().map(|arch| arch.to_string()))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::Unsupported {
                name,
                version: formula.package.version.clone(),
                platform: self.platform,
                supported,
            });
        }
        if formula.binary_for(self.platform).is_none() {
            return Err(ferro_installer::InstallError::NoBinary {
                name,
                platform: self.platform,
            }
            .into());
        }

        chain.push(name.clone());
        for dependency in &formula.dependencies.packages {
            if options.no_dependencies {
                if self.db.installed(dependency)?.is_none()
                    && !plan.missing_dependencies.contains(dependency)
                {
                    plan.missing_dependencies.push(dependency.clone());
                }
                continue;
            }
            if self.db.installed(dependency)?.is_some() {
                continue;
            }
            let spec = PackageSpec::parse(dependency)?;
            let found = self.registries.find(&spec).map_err(|error| match error {
                ferro_registry::RegistryError::NotFound { .. } => Error::MissingDependency {
                    name: name.clone(),
                    dependency: dependency.clone(),
                },
                other => other.into(),
            })?;
            self.visit(found.formula, found.registry, false, options, plan, chain)?;
        }
        chain.pop();

        plan.steps.push(PlanStep {
            formula,
            registry,
            explicit,
            replaces: installed.map(|p| p.version),
        });
        Ok(())
    }
}
