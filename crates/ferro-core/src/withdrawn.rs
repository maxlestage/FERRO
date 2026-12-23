//! What the registries withdrew, seen from what is installed. A withdrawn version is
//! installed no more, whoever insists; one that is installed keeps working: FERRO says so
//! where it is looked at, with the command that remedies, and never runs it by itself.

use std::path::Path;

use ferro_model::{InstalledPackage, PackageSpec, parse_version};
use ferro_registry::withdrawn::{Request, undo, withdraw};
use ferro_registry::{RegistryError, Withdrawal, Withdrew};
use serde::Serialize;

use crate::plan::unusable;
use crate::{Error, Ferro};

/// An installed version that its registry withdrew.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct WithdrawnPackage {
    pub name: String,
    pub version: String,
    pub registry: String,
    /// Kept beside the active version.
    pub kept: bool,
    /// The version it is pinned at.
    pub pinned: Option<String>,
    /// The newest version `ferro upgrade` can go to; `None` when there is none after it.
    pub newer: Option<String>,
    pub withdrawal: Withdrawal,
    /// What to run, or what to do.
    pub remedy: String,
}

impl WithdrawnPackage {
    /// What happened and what to do, to follow the name and the version.
    pub fn told(&self) -> String {
        let told = self.withdrawal.told_of(&self.registry, "it");
        format!("{told}. {}", self.remedy)
    }
}

impl Ferro {
    /// Whether the registry of an installed package withdrew its version.
    pub fn withdrawal_of(&self, package: &InstalledPackage) -> Option<&Withdrawal> {
        self.registries
            .withdrawn(&package.registry, &package.name, &package.version)
    }

    /// The installed versions that were withdrawn, those kept beside another included.
    pub fn withdrawn(&self) -> Result<Vec<WithdrawnPackage>, Error> {
        let mut found = Vec::new();
        if self.registries.withdrawals().next().is_none() {
            return Ok(found);
        }
        for package in self.db.all_installed()? {
            found.extend(self.withdrawn_package(&package, false)?);
        }
        for package in self.db.all_kept()? {
            found.extend(self.withdrawn_package(&package, true)?);
        }
        Ok(found)
    }

    /// The same, for one version.
    pub(crate) fn withdrawn_package(
        &self,
        package: &InstalledPackage,
        kept: bool,
    ) -> Result<Option<WithdrawnPackage>, Error> {
        let Some(withdrawal) = self.withdrawal_of(package) else {
            return Ok(None);
        };
        let (name, version, registry) = (&package.name, &package.version, &package.registry);
        let pinned = match kept {
            true => None,
            false => self.db.pinned(name)?,
        };
        // What its registry still has for this machine, the newest last.
        let mut offered: Vec<_> = self
            .registries
            .formulas()
            .filter(|(from, formula)| from == registry && formula.package.name == *name)
            .filter(|(_, formula)| unusable(formula, self.platform).is_none())
            .filter_map(|(_, formula)| {
                let text = &formula.package.version;
                Some((parse_version(text).ok()?, text.clone()))
            })
            .collect();
        offered.sort();
        let last = offered.pop();
        let installed = parse_version(version).ok();
        let newer = last.clone().filter(|(v, _)| Some(v) > installed.as_ref());
        let unpin = match pinned {
            Some(_) => format!("`ferro unpin {name}` then "),
            None => String::new(),
        };
        let remedy = match (&newer, last) {
            _ if kept => format!("`ferro uninstall {name}@{version}` removes it"),
            (Some((_, newer)), _) => {
                format!("{unpin}`ferro upgrade {name}` puts {newer} in its place")
            }
            (None, Some((_, older))) => {
                // The advice was checked when the registry was read: the registry has it.
                let older = withdrawal.instead.clone().unwrap_or(older);
                format!(
                    "There is no version after it: {unpin}`ferro install --force {registry}/{name}@{older}` goes back to {older}, `ferro uninstall {name}` removes it"
                )
            }
            (None, None) => {
                format!("Its registry has no other version: `ferro uninstall {name}` removes it")
            }
        };
        Ok(Some(WithdrawnPackage {
            name: name.clone(),
            version: version.clone(),
            registry: registry.clone(),
            kept,
            pinned,
            newer: newer.map(|(_, version)| version),
            withdrawal: withdrawal.clone(),
            remedy,
        }))
    }

    /// Why `version` of `name` cannot be taken from `registry`: it withdrew it.
    pub(crate) fn withdrawal_refusal(
        &self,
        registry: &str,
        name: &str,
        version: &str,
    ) -> Option<String> {
        let withdrawal = self.registries.withdrawn(registry, name, version)?;
        Some(withdrawal.told(registry))
    }

    /// Refuses a package asked for that was withdrawn, unless it is there and nothing is to
    /// be put in its place. One that is installed is looked for in the registry it came
    /// from: another one that has a package of this name is not what the user has.
    pub(crate) fn refuse_withdrawn(&self, spec: &PackageSpec, force: bool) -> Result<(), Error> {
        let name = spec.name.as_str();
        let installed = self.db.installed(name)?;
        let mut spec = spec.clone();
        if let (None, Some(package)) = (&spec.registry, &installed)
            && self.withdrawal_of(package).is_some()
        {
            spec.registry = Some(package.registry.clone());
        }
        let Err(error @ RegistryError::Withdrawn { .. }) = self.registries.find(&spec) else {
            return Ok(());
        };
        let there = installed.is_some_and(|package| {
            spec.version.is_none_or(|wanted| {
                parse_version(&package.version).is_ok_and(|version| wanted.matches(&version))
            })
        });
        match there && !force {
            true => Ok(()),
            false => Err(error.into()),
        }
    }

    /// Whether nothing can be had for `text` because it was withdrawn.
    pub(crate) fn is_withdrawn(&self, spec: &PackageSpec) -> bool {
        matches!(
            self.registries.find(spec),
            Err(RegistryError::Withdrawn { .. })
        )
    }
}

/// Withdraws a version, or a package, of the registry in `directory`: it counts once the
/// registry is signed again.
pub fn withdraw_version(directory: &Path, what: &Request<'_>) -> Result<Withdrew, Error> {
    withdraw(directory, what, ferro_db::now()).map_err(|problem| failed(directory, problem))
}

/// Takes a withdrawal back.
pub fn undo_withdrawal(
    directory: &Path,
    name: &str,
    version: Option<&str>,
) -> Result<Withdrew, Error> {
    undo(directory, name, version).map_err(|problem| failed(directory, problem))
}

fn failed(directory: &Path, problem: ferro_registry::TrustError) -> Error {
    Error::Withdraw {
        directory: directory.display().to_string(),
        problem,
    }
}
