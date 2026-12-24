//! What the registries withdrew, seen from what is installed. A withdrawn version is
//! installed no more, whoever insists; one that is installed keeps working: FERRO says so
//! where it is looked at, with the command that remedies, and never runs it by itself.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ferro_brew::index::Lookup;
use ferro_config::Paths;
use ferro_db::{Database, DbError};
use ferro_model::{InstalledPackage, PackageName, PackageSpec, Version, parse_version};
use ferro_project::{Want, WithdrawnVersion, note_withdrawn};
use ferro_registry::withdrawn::{Request, undo, withdraw};
use ferro_registry::{Found, OFFICIAL_REGISTRY, RegistryError, RegistrySet, Withdrawal, Withdrew};
use serde::Serialize;

use crate::followed::from_another;
use crate::graph::kept_id;
use crate::plan::{Asking, unusable};
use crate::{Error, Ferro, InstallOptions, Lost, Target};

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

    /// The same, with the name and the version.
    pub fn line(&self) -> String {
        format!("{} {}: {}", self.name, self.version, self.told())
    }
}

/// What signed registries were seen to have withdrawn, as it was recorded.
type Seen = BTreeMap<String, BTreeSet<String>>;

pub(crate) fn remembered(seen: &Seen) -> BTreeMap<String, Vec<Withdrawal>> {
    let read = |texts: &BTreeSet<String>| {
        let texts = texts.iter();
        texts
            .filter_map(|text| Withdrawal::read(text).ok())
            .collect()
    };
    let all = seen.iter();
    all.map(|(name, texts)| (name.clone(), read(texts)))
        .collect()
}

/// Records what the registries that verify now withdrew, when it is not what was `seen`.
/// One that is used without a signature has nothing remembered: whoever serves it could
/// make it say anything, and it is not the one there was before it under the same name.
pub(crate) fn remember(
    db: &Database,
    registries: &RegistrySet,
    seen: &Seen,
) -> Result<(), DbError> {
    let verified = |name: &str| registries.verified().iter().any(|(of, _)| of == name);
    for (name, _) in registries.registries() {
        let is_signed = match name == OFFICIAL_REGISTRY {
            true if registries.official_catalog().is_none() => continue,
            true => true,
            false => verified(name),
        };
        let withdrawals = registries.withdrawals();
        let own = withdrawals.filter(|(of, _)| is_signed && *of == name);
        let now: BTreeSet<String> = own.filter_map(|(_, w)| w.to_text().ok()).collect();
        if seen.get(name).unwrap_or(&BTreeSet::new()) != &now {
            db.saw_withdrawals(name, &now)?;
        }
    }
    Ok(())
}

/// Notes the installed versions that were withdrawn, for what opens neither the database nor
/// the registries (`ferro which`, the shell hook). Nothing depends on it: a place where
/// nothing can be written keeps what was noted before.
pub(crate) fn note_here(paths: &Paths, db: &Database, registries: &RegistrySet) {
    let here = match registries.all_withdrawals().next() {
        Some(_) => db.versions_here(),
        None => Ok(Vec::new()),
    };
    let noted = here.map(|here| {
        let withdrawn = here.into_iter().filter_map(|(name, version, registry)| {
            let withdrawal = registries.withdrawn(&registry, &name, &version)?;
            let told = withdrawal.told_of(&registry, "it");
            Some(WithdrawnVersion {
                name,
                version,
                told,
            })
        });
        note_withdrawn(paths, withdrawn.collect())
    });
    match noted {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::debug!("the withdrawn versions could not be noted: {error}"),
        Err(error) => tracing::debug!("the withdrawn versions could not be noted: {error}"),
    }
}

impl Ferro {
    /// Refuses that a directory asks for `want` when what answers it here was withdrawn, and
    /// its registry has nothing else that does: another machine would not be given it.
    pub fn refuse_to_ask_for(
        &self,
        package: &InstalledPackage,
        want: &Want,
        file: &Path,
    ) -> Result<(), Error> {
        if self.withdrawal_of(package).is_none() {
            return Ok(());
        }
        let spec = PackageSpec {
            registry: Some(package.registry.clone()),
            name: PackageName::new(&package.name)?,
            version: match want {
                Want::Latest => None,
                Want::Version(version) => Some(*version),
            },
        };
        let Some((registry, withdrawal)) = self.registries.withdrawn_for(&spec).into_iter().next()
        else {
            return Ok(());
        };
        Err(Error::NotWritten {
            name: package.name.clone(),
            want: want.to_string(),
            file: file.display().to_string(),
            reason: withdrawal.told(registry),
        })
    }

    /// An installed version, active or kept beside, when it was withdrawn.
    pub fn withdrawn_here(
        &self,
        package: &InstalledPackage,
    ) -> Result<Option<WithdrawnPackage>, Error> {
        let active = self.db.installed(&package.name)?;
        let kept = active.is_none_or(|active| active.version != package.version);
        self.withdrawn_package(package, kept)
    }

    /// Whether the registry of an installed package withdrew its version.
    pub fn withdrawal_of(&self, package: &InstalledPackage) -> Option<&Withdrawal> {
        self.registries
            .withdrawn(&package.registry, &package.name, &package.version)
    }

    /// The installed versions that were withdrawn, those kept beside another included.
    pub fn withdrawn(&self) -> Result<Vec<WithdrawnPackage>, Error> {
        let mut found = Vec::new();
        if self.registries.all_withdrawals().next().is_none() {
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
        let asking = Asking {
            told: false,
            unpinned: pinned.then_some(name.as_str()),
            needed: false,
        };
        let unpin = match pinned {
            true => format!("`ferro unpin {name}`, then "),
            false => String::new(),
        };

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
        let kept = self.db.kept_versions(name)?.into_iter();
        let kept = kept
            .filter(|kept| self.withdrawal_of(kept).is_none() && self.has_its_files(kept))
            .filter_map(|kept| Some((parse_version(&kept.version).ok()?, kept.version)))
            .filter(|(version, _)| refusing(version).is_none());
        let kept = kept.max().map(|(_, version)| {
            format!(
                "{unpin}`ferro switch {name} {version}` puts {version} in its place, which is kept beside it"
            )
        });
        let from_other = |others: Vec<String>| {
            let command = |other: &String| format!("{other}/{name}");
            let mut others = others.into_iter();
            let other = others.find(|o| self.would_install(&command(o), true, asking))?;
            let instead = from_another("--force ", &[command(&other)], &format!("`{other}`"));
            Some(format!("{unpin}{instead}"))
        };

        let known = self.registries.registries();
        if !known.iter().any(|(known, _)| known == registry) {
            // What it withdrew is remembered, and not what it offers.
            let mut ways = Vec::from_iter(kept);
            let why = if self.lost(package)? == Lost::Removed {
                ways.push(self.removal(name)?);
                ways.extend(from_other(self.others(package)?));
                "Its registry was removed".to_owned()
            } else {
                ways.push(format!(
                    "`ferro update {registry}` once this is put right, or {}",
                    self.removal(name)?
                ));
                format!(
                    "What else its registry has is not known, as it is not used at the moment (`ferro tap verify {registry}` says why)"
                )
            };
            return Ok((None, format!("{why}: {}", ways.join(", "))));
        }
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

        let mut ways = Vec::new();
        // One after it, below the newest, which an upgrade does not go to.
        let mut below = newer.iter().filter(|(v, _)| refusing(v).is_none()).take(5);
        let below = below.find(|(_, version)| {
            self.would_install(&format!("{registry}/{name}@{version}"), false, asking)
        });
        if let Some((_, version)) = below {
            ways.push(format!(
                "{unpin}`ferro install {registry}/{name}@{version}` puts {version} in its place"
            ));
        } else if let Some(kept) = kept {
            ways.push(kept);
        } else if let Some(version) = older.iter().take(5).map(|(_, v)| v).find(|version| {
            let command = format!("{registry}/{name}@{version}");
            self.would_install(&command, true, asking)
        }) {
            ways.push(format!(
                "{unpin}`ferro install --force {registry}/{name}@{version}` goes back to {version}"
            ));
        }
        ways.push(self.removal(name)?);
        let lost = match self.gets_more(package) {
            true => None,
            false => Some(self.lost(package)?),
        };
        if newer.is_empty() && older.is_empty() && !matches!(lost, Some(Lost::Unusable(_))) {
            ways.extend(from_other(self.others(package)?));
        }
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
            None if older.is_empty() => match lost {
                Some(Lost::Unusable(why)) => {
                    format!("What else there is of it is not known, as {why}")
                }
                _ => "Its registry has no other version for this machine".to_owned(),
            },
            None => "There is no version after it for this machine".to_owned(),
        };
        Ok((None, format!("{why}: {ways}")))
    }

    /// Whether `ferro switch` can put a version kept beside in use.
    fn has_its_files(&self, kept: &InstalledPackage) -> bool {
        let there = |command: &String| self.paths.bin().join(command).is_file();
        let directory = self.paths.package_dir(&kept.name, &kept.version);
        directory.is_dir() && kept.bins.iter().all(there)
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
        let mut targets: Vec<String> = Vec::new();
        let mut beside = false;
        for package in order {
            let kept = self.db.kept_versions(&package)?.into_iter();
            let kept: Vec<String> = kept.map(|p| kept_id(&p)).collect();
            beside |= !kept.is_empty();
            // One kept beside that needs it is in the order already.
            for target in kept.into_iter().chain([package]) {
                if !targets.contains(&target) {
                    targets.push(target);
                }
            }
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
    /// those of the installed packages that need it, the versions kept beside them included.
    pub(crate) fn origins(&self, name: &str) -> Result<BTreeSet<String>, Error> {
        if let Some(package) = self.db.installed(name)? {
            return Ok(BTreeSet::from([package.registry]));
        }
        let mut origins = BTreeSet::new();
        let kept = self.db.all_kept()?;
        for package in self.db.all_installed()?.into_iter().chain(kept) {
            if package.dependencies.iter().any(|needed| needed == name) {
                origins.insert(package.registry);
            }
        }
        Ok(origins)
    }

    /// What `spec` asks for. Without a registry named, only the one an installed package came
    /// from answers for it: another one that has a package of this name is not what the user
    /// has. For a package that is not installed, or came from a file, all of them do, but for
    /// what [`held_back`](ferro_registry::RegistrySet::held_back) says.
    pub(crate) fn find(&self, spec: &PackageSpec) -> Result<Found, Error> {
        let name = spec.name.as_str();
        let installed = self.db.installed(name)?;
        let Some(package) = installed.filter(|p| spec.registry.is_none() && p.registry != "file")
        else {
            return Ok(self.registries.find_from(spec, &self.origins(name)?)?);
        };
        let own = PackageSpec {
            registry: Some(package.registry.clone()),
            ..spec.clone()
        };
        let error = match self.registries.find(&own) {
            Ok(found) => return Ok(found),
            Err(error) => error,
        };
        let lost = match self.gets_more(&package) {
            true => None,
            false => Some(self.lost(&package)?),
        };
        let aside = matches!(lost, Some(Lost::Aside(_) | Lost::Unusable(_)));
        // What it withdrew is known also while it is not used. It says nothing of the package
        // when the version that is installed is another one.
        let there = self.withdrawal_of(&package);
        let mut withdrawn = self.registries.withdrawn_for(&own).into_iter();
        let withdrawn = withdrawn.next().map(|(_, withdrawal)| withdrawal);
        let withdrawn = withdrawn.filter(|_| spec.version.is_some() || there.is_some());
        // Nothing is left of what was withdrawn: this is why there is no other version.
        let withdrawn = withdrawn.or(there.filter(|_| lost == Some(Lost::NotOffered)));
        if let Some(withdrawal) = withdrawn {
            let mut others = self.registries.offering(spec);
            others.retain(|registry| !aside && *registry != package.registry);
            let told = withdrawal.told(&package.registry);
            let name = package.name;
            return Err(RegistryError::Withdrawn { name, told, others }.into());
        }
        Err(match lost {
            Some(lost) => Error::NoLongerOffered(Box::new(self.without(&package, lost)?)),
            None => error.into(),
        })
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
        // It is put back from its own formula.
        let from_file = |p: &InstalledPackage| spec.registry.is_none() && p.registry == "file";
        let force = force && !installed.as_ref().is_some_and(from_file);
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

    /// Why a package that is needed is not to be installed, with what can be: it was withdrawn.
    pub(crate) fn not_to_be_had(&self, name: &str) -> Option<String> {
        let spec = PackageSpec::parse(name).ok()?;
        match self.refuse_withdrawn(&spec, false, true) {
            Err(Error::Policy { reason, .. }) => Some(reason),
            Err(error) => Some(error.to_string()),
            Ok(()) => None,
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
            needed: false,
        };
        let other = others.iter().find(|other| {
            let what = format!("{other}/{name}{version}");
            match flag {
                BESIDE => self.plan_side_by_side(&what).is_ok(),
                _ => self.would_install(&what, flag == "--force ", asking),
            }
        });
        let from = |registry: &str, called: &str| {
            let what = format!("{registry}/{name}{version}");
            format!("{told}. {}", from_another(flag, &[what], called))
        };
        let reason = match other {
            Some(other) => from(other, &format!("`{other}`")),
            // Looked for in what is known of its packages: a refusal needs no network.
            None if flag.is_empty() && version.is_empty() && self.homebrew_knows(&name) => {
                from("homebrew", "Homebrew")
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
        let has_a_say = |by: &str| by == OFFICIAL_REGISTRY || origins.contains(by);
        Ok(!by.is_empty() && (!others.is_empty() || by.iter().any(|(by, _)| has_a_say(by))))
    }

    /// The registries that withdrew this version of their own, when it is installed from a
    /// formula file: they have no say about it, and it can be the same one.
    pub(crate) fn withdrawn_like(&self, name: &str, version: &str) -> Vec<String> {
        let Ok(spec) = PackageSpec::parse(&format!("{name}@{version}")) else {
            return Vec::new();
        };
        let all = self.registries.withdrawn_for(&spec).into_iter();
        all.map(|(by, withdrawal)| {
            let its_own = withdrawal.told_of(by, &format!("its own {name} {version}"));
            format!("{its_own}. This one comes from a formula file")
        })
        .collect()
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

pub(crate) fn failed(directory: &Path, problem: ferro_registry::TrustError) -> Error {
    Error::Withdraw {
        directory: directory.display().to_string(),
        problem,
    }
}
