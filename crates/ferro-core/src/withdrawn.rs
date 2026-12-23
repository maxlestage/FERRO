//! What the registries withdrew, seen from what is installed. A withdrawn version is
//! installed no more, whoever insists; one that is installed keeps working: FERRO says so
//! where it is looked at, with the command that remedies, and never runs it by itself.

use std::collections::BTreeSet;
use std::path::Path;

use ferro_brew::index::Lookup;
use ferro_model::{InstalledPackage, PackageName, PackageSpec, Version, parse_version};
use ferro_registry::withdrawn::{Request, undo, withdraw};
use ferro_registry::{Found, OFFICIAL_REGISTRY, RegistryError, Withdrawal, Withdrew};
use serde::Serialize;

use crate::plan::{Asking, unusable};
use crate::{Error, Ferro, InstallOptions, Target};

const BESIDE: &str = "--side-by-side ";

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
    /// The version `ferro upgrade` goes to; `None` when there is none after it, or when
    /// something installed keeps it out.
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
        let (newer, remedy) = match kept {
            true => (
                None,
                format!("`ferro uninstall {name}@{version}` removes it"),
            ),
            false => self.remedy(package, withdrawal, pinned.is_some())?,
        };
        Ok(Some(WithdrawnPackage {
            name: name.clone(),
            version: version.clone(),
            registry: registry.clone(),
            kept,
            pinned,
            newer,
            withdrawal: withdrawal.clone(),
            remedy,
        }))
    }

    /// The version an upgrade puts in place of the active one, and what to run. Each command
    /// was tried first, as far as deciding what it would do.
    fn remedy(
        &self,
        package: &InstalledPackage,
        withdrawal: &Withdrawal,
        pinned: bool,
    ) -> Result<(Option<String>, String), Error> {
        let (name, registry) = (&package.name, &package.registry);
        let known = self.registries.registries();
        if !known.iter().any(|(known, _)| known == registry) {
            // Its signature expired: what it withdrew is known, and not what it offers.
            return Ok((
                None,
                format!(
                    "What else its registry has is not known, as it is not used at the moment (`ferro tap verify {registry}` says why): `ferro update {registry}` once this is put right, or {}",
                    self.removal(name)?
                ),
            ));
        }
        let asking = Asking {
            told: false,
            unpinned: pinned.then_some(name.as_str()),
        };
        let unpin = match pinned {
            true => format!("`ferro unpin {name}` then "),
            false => String::new(),
        };
        for (names, command) in [
            (vec![name.clone()], format!("ferro upgrade {name}")),
            (Vec::new(), "ferro upgrade".to_owned()),
        ] {
            let plan = self.upgrade_plan(&names, asking);
            let steps = plan.map(|plan| plan.steps).unwrap_or_default();
            if let Some(step) = steps.iter().find(|s| s.formula.package.name == *name) {
                let newer = step.formula.package.version.clone();
                let with = match names.is_empty() {
                    true => ", with what goes with it",
                    false => "",
                };
                let remedy = format!("{unpin}`{command}` puts {newer} in its place{with}");
                return Ok((Some(newer), remedy));
            }
        }

        // What its registry has for this machine, the newest first.
        let mut offered: Vec<(Version, String)> = self
            .registries
            .formulas()
            .filter(|(from, formula)| from == registry && formula.package.name == *name)
            .filter(|(_, formula)| unusable(formula, self.platform).is_none())
            .filter_map(|(_, formula)| {
                let text = &formula.package.version;
                Some((parse_version(text).ok()?, text.clone()))
            })
            .collect();
        offered.sort_by(|a, b| b.cmp(a));
        let installed = parse_version(&package.version).ok();
        let (newer, mut older): (Vec<_>, Vec<_>) = offered
            .into_iter()
            .partition(|(version, _)| Some(version) > installed.as_ref());
        // The advice of the registry first, where it can be followed here.
        let advice = withdrawal.instead.as_deref();
        let advice = advice.and_then(|v| parse_version(v).ok());
        older.sort_by_key(|(version, _)| Some(version) != advice.as_ref());

        // Who does not accept a version of it.
        let mut needs = Vec::new();
        for other in self.db.all_installed()? {
            for (_, wanted) in crate::graph::requirements(&other) {
                if wanted.name.as_str() == name && other.name != *name {
                    needs.push((format!("{} {}", other.name, other.version), wanted));
                }
            }
        }
        let refusing = |version: &Version| {
            let mut needs = needs.iter();
            needs.find(|(_, wanted)| !wanted.accepts(version))
        };

        let mut ways = Vec::new();
        let mut kept: Vec<_> = self
            .db
            .kept_versions(name)?
            .into_iter()
            .filter(|kept| self.withdrawal_of(kept).is_none())
            .filter_map(|kept| Some((parse_version(&kept.version).ok()?, kept.version)))
            .filter(|(version, _)| refusing(version).is_none())
            .collect();
        kept.sort();
        if let Some((_, version)) = kept.pop() {
            ways.push(format!(
                "{unpin}`ferro switch {name} {version}` puts {version} in its place, which is kept beside it"
            ));
        } else if let Some(version) = older.iter().take(5).map(|(_, v)| v).find(|version| {
            let command = format!("{registry}/{name}@{version}");
            self.would_install(&command, true, asking)
        }) {
            ways.push(format!(
                "{unpin}`ferro install --force {registry}/{name}@{version}` goes back to {version}"
            ));
        }
        ways.push(self.removal(name)?);
        let ways = ways.join(", ");
        let why = match newer.first() {
            Some((version, text)) => match refusing(version) {
                Some((who, wanted)) => {
                    format!("{who} needs {wanted}, which keeps {text} out")
                }
                None => {
                    format!("{text} cannot take its place (`ferro upgrade {name}` says why)")
                }
            },
            None if older.is_empty() => {
                "Its registry has no other version for this machine".to_owned()
            }
            None => "There is no version after it for this machine".to_owned(),
        };
        Ok((None, format!("{why}: {ways}")))
    }

    /// Whether `ferro install [--force] <what>` finds what to do.
    pub(crate) fn would_install(&self, what: &str, force: bool, asking: Asking<'_>) -> bool {
        let options = InstallOptions {
            force,
            ..InstallOptions::default()
        };
        let plan = Target::parse(what).and_then(|t| self.install_plan(&[t], options, asking));
        plan.is_ok_and(|plan| !plan.steps.is_empty())
    }

    /// The command that removes `name`: what needs it and the versions kept beside go
    /// first, as they keep it from going.
    fn removal(&self, name: &str) -> Result<String, Error> {
        let mut order: Vec<String> = Vec::new();
        self.before_removing(name, &mut order, &mut BTreeSet::new())?;
        let others: Vec<String> = order.iter().filter(|n| *n != name).cloned().collect();
        let mut targets = Vec::new();
        let mut beside = false;
        for package in &order {
            for kept in self.db.kept_versions(package)? {
                targets.push(format!("{package}@{}", kept.version));
                beside = true;
            }
            targets.push(package.clone());
        }
        let with = match (others.as_slice(), beside) {
            ([], false) => String::new(),
            ([], true) => " and what is kept beside it".to_owned(),
            (others, _) => format!(", with what needs it ({})", others.join(", ")),
        };
        Ok(format!(
            "`ferro uninstall {}` removes it{with}",
            targets.join(" ")
        ))
    }

    fn before_removing(
        &self,
        name: &str,
        order: &mut Vec<String>,
        seen: &mut BTreeSet<String>,
    ) -> Result<(), Error> {
        if !seen.insert(name.to_owned()) {
            return Ok(());
        }
        for dependent in self.db.dependents(name)? {
            self.before_removing(&dependent, order, seen)?;
        }
        order.push(name.to_owned());
        Ok(())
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

    /// The registries a package called `name` is expected from: that of the one installed, or
    /// those of the installed packages that need it.
    pub(crate) fn origins(&self, name: &str) -> Result<BTreeSet<String>, Error> {
        if let Some(package) = self.db.installed(name)? {
            return Ok(BTreeSet::from([package.registry]));
        }
        let mut origins = BTreeSet::new();
        for package in self.db.all_installed()? {
            if package.dependencies.iter().any(|needed| needed == name) {
                origins.insert(package.registry);
            }
        }
        Ok(origins)
    }

    /// What `spec` asks for. Without a registry, that of the package that is installed
    /// answers first: another one that has a package of this name is not what the user has.
    pub(crate) fn find(&self, spec: &PackageSpec) -> Result<Found, Error> {
        let origins = self.origins(spec.name.as_str())?;
        if let (None, Some(package)) = (&spec.registry, self.db.installed(spec.name.as_str())?) {
            let own = PackageSpec {
                registry: Some(package.registry.clone()),
                ..spec.clone()
            };
            match self.registries.find(&own) {
                Ok(found) => return Ok(found),
                Err(RegistryError::Withdrawn { name, told, .. }) => {
                    let mut others = self.registries.offering(spec);
                    others.retain(|registry| *registry != package.registry);
                    return Err(RegistryError::Withdrawn { name, told, others }.into());
                }
                Err(_) => {}
            }
        }
        Ok(self.registries.find_from(spec, &origins)?)
    }

    /// Refuses a package asked for that was withdrawn, unless it is there and nothing is to
    /// be put in its place.
    pub(crate) fn refuse_withdrawn(
        &self,
        spec: &PackageSpec,
        force: bool,
        told: bool,
    ) -> Result<(), Error> {
        let Err(error @ Error::Registry(RegistryError::Withdrawn { .. })) = self.find(spec) else {
            return Ok(());
        };
        let installed = self.db.installed(spec.name.as_str())?;
        let flag = match installed {
            Some(_) => "--force ",
            None => "",
        };
        let there = installed.is_some_and(|package| {
            spec.version.is_none_or(|wanted| {
                parse_version(&package.version).is_ok_and(|version| wanted.matches(&version))
            })
        });
        match there && !force {
            true => Ok(()),
            false if told => Err(self.with_the_others(spec, error, flag)),
            false => Err(error),
        }
    }

    /// The same, for a version to be put beside the one that is installed, if there is one.
    pub(crate) fn withdrawn_beside(&self, spec: &PackageSpec, error: Error) -> Error {
        let installed = self.db.installed(spec.name.as_str());
        let flag = match installed {
            Ok(Some(_)) => BESIDE,
            _ => "",
        };
        self.with_the_others(spec, error, flag)
    }

    /// The refusal of what was withdrawn, with the command that installs the package of the
    /// same name of another registry, if there is one and it can be installed here.
    pub(crate) fn with_the_others(&self, spec: &PackageSpec, error: Error, flag: &str) -> Error {
        let Error::Registry(RegistryError::Withdrawn { name, told, others }) = error else {
            return error;
        };
        let version = spec.version.map(|version| format!("@{version}"));
        let version = version.unwrap_or_default();
        let asking = Asking {
            told: false,
            unpinned: None,
        };
        let other = others.iter().find(|other| {
            let what = format!("{other}/{name}{version}");
            match flag {
                BESIDE => self.plan_side_by_side(&what).is_ok(),
                _ => self.would_install(&what, flag == "--force ", asking),
            }
        });
        let reason = match other {
            Some(other) => format!(
                "{told}. `ferro install {flag}{other}/{name}{version}` installs the one of `{other}`, which is another package"
            ),
            // Looked for in what is known of its packages: a refusal needs no network.
            None if flag.is_empty() && version.is_empty() && self.homebrew_knows(&name) => {
                format!(
                    "{told}. `ferro install homebrew/{name}` installs the one of Homebrew, which is another package"
                )
            }
            None => told,
        };
        Error::Policy { name, reason }
    }

    fn homebrew_knows(&self, name: &str) -> bool {
        let known = match self.brew_enabled() {
            true => self.brew_known().ok().flatten(),
            false => None,
        };
        let found = known.and_then(|index| index.resolve(name).ok());
        matches!(found, Some(Lookup::Formula(_) | Lookup::Renamed { .. }))
    }

    /// Whether what `spec` asks for was withdrawn, so that it is not looked for at Homebrew.
    /// As between registries, one that was added has no say about what Homebrew has: only
    /// FERRO's own does, and the one that what is installed came from.
    pub(crate) fn is_withdrawn(&self, spec: &PackageSpec) -> Result<bool, Error> {
        let Err(Error::Registry(RegistryError::Withdrawn { others, .. })) = self.find(spec) else {
            return Ok(false);
        };
        let origins = self.origins(spec.name.as_str())?;
        let by = self.registries.withdrawn_for(spec);
        Ok(!others.is_empty()
            || by
                .iter()
                .any(|(by, _)| *by == OFFICIAL_REGISTRY || origins.contains(*by)))
    }

    /// The registries that withdrew their own package of this name, when the one of `from`
    /// is used all the same: it is told, not hidden.
    pub fn withdrawn_elsewhere(&self, name: &str, from: &str) -> Vec<String> {
        let Ok(name) = PackageName::new(name) else {
            return Vec::new();
        };
        let spec = PackageSpec {
            registry: None,
            name,
            version: None,
        };
        let all = self.registries.withdrawn_for(&spec).into_iter();
        all.filter(|(by, _)| *by != from)
            .map(|(by, withdrawal)| {
                let its_own = format!("its own {}", spec.name);
                format!(
                    "{}. The one of `{from}` is another package",
                    withdrawal.told_of(by, &its_own)
                )
            })
            .collect()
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
