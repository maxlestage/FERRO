//! What an installation or an upgrade will do, decided before anything is downloaded.
//!
//! The registries, the formula files and the installed packages are presented to the
//! resolver (`ferro-resolver`), which chooses a version of each package so that every
//! requirement holds (`openssl >= 3`…), keeps what is installed when it is good
//! enough, and refuses conflicts and circles of dependencies with their reasons.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ferro_model::{
    Dependency, Formula, PackageName, PackageSpec, Platform, Version, parse_version,
};
use ferro_registry::RegistryError;
use ferro_resolver::{
    Action, Candidate, Failure, Installed, Mode, Provider, Request, Wanted, resolve,
};

use crate::ended::Ended;
use crate::{Error, Ferro, Target, Unfollowed, WithdrawnPackage};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct InstallOptions {
    /// Install again what is installed, and replace files FERRO does not know.
    pub force: bool,
    /// Install the packages asked for without their dependencies.
    pub no_dependencies: bool,
    /// Build the packages asked for from source, even when they have a binary.
    pub build_from_source: bool,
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
    /// Built from source (no binary for this platform, or asked for).
    pub build: bool,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Plan {
    /// In the order they are installed: dependencies first.
    pub steps: Vec<PlanStep>,
    /// Asked for but already there: `(name, version)`.
    pub already_installed: Vec<(String, String)>,
    /// Asked for, and there as a dependency until now: it will count as asked for.
    pub now_asked: Vec<String>,
    /// With `no_dependencies`, or for a version kept beside: what the installed packages
    /// will miss.
    pub missing_dependencies: Vec<String>,
    pub force: bool,
    /// An upgrade: installed versions are replaced.
    pub upgrade: bool,
    /// Upgrades: the packages named; without any, all are.
    pub asked: Vec<String>,
    /// Upgrades: pinned packages left alone, `(name, pinned version)`.
    pub held: Vec<(String, String)>,
    /// Upgrades: packages that are already at their newest version.
    pub up_to_date: Vec<String>,
    /// Upgrades: packages that get no newer version any more, but for those that were
    /// withdrawn: a package is in one of the two lists.
    pub unfollowed: Vec<Unfollowed>,
    /// Installed versions that were withdrawn, and that this leaves in place.
    pub withdrawn: Vec<WithdrawnPackage>,
    /// What withdrawals have to do with the rest: versions left out as they need one, names
    /// another registry withdrew.
    pub notes: Vec<String>,
    /// The packages asked for that are not at their newest version because of one, and why.
    pub(crate) left_out: BTreeMap<String, String>,
    /// What the steps need, and that was installed when they were decided.
    pub(crate) relies_on: Vec<String>,
}

/// How what an installation or an upgrade would do is asked.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Asking<'a> {
    /// For someone, who is told what else to run. Otherwise it is to know whether a command
    /// that is about to be told would work.
    pub told: bool,
    /// A package taken as if it was not pinned.
    pub unpinned: Option<&'a str>,
    /// For what others need, that nobody asks for: the policy can let it in all the same.
    pub needed: bool,
}

impl Asking<'_> {
    pub(crate) const REALLY: Asking<'static> = Asking {
        told: true,
        unpinned: None,
        needed: false,
    };
}

impl Plan {
    /// Adds what was withdrawn, once.
    fn tell(&mut self, withdrawn: impl IntoIterator<Item = WithdrawnPackage>) {
        for package in withdrawn {
            if !self.withdrawn.contains(&package) {
                self.withdrawn.push(package);
            }
        }
    }

    /// Whether an upgrade leaves `name` as it is, for a reason that is in its notes.
    pub fn leaves(&self, name: &str) -> bool {
        let same = |step: &PlanStep| step.formula.package.name == name;
        self.left_out.contains_key(name) && !self.steps.iter().any(same)
    }

    /// The steps that build from source: what must be accepted before installing.
    pub fn builds(&self) -> impl Iterator<Item = &PlanStep> {
        self.steps.iter().filter(|step| step.build)
    }
}

/// Whether a formula can be built from source.
pub(crate) fn buildable(formula: &Formula) -> bool {
    formula.build.is_some() && formula.source.is_some()
}

/// Why a formula cannot be installed on `platform`, whatever is installed there.
pub(crate) fn unusable(formula: &Formula, platform: Platform) -> Option<String> {
    if !formula.platform.supports(platform) {
        return Some(format!("it is not published for {platform}"));
    }
    (formula.binary_for(platform).is_none() && !buildable(formula))
        .then(|| format!("it has no binary for {platform}, and cannot be built from source"))
}

/// The registries, formula files and installed packages, as the resolver sees them.
/// What is known of the packages of a plan that is given whole.
#[derive(Default)]
pub(crate) struct Roles {
    /// Those that only others of them need.
    pub needed: HashSet<String>,
    /// Those that are to be built from source, as they were, whatever is published.
    pub built: HashSet<String>,
}

struct Planner<'a> {
    ferro: &'a Ferro,
    /// Names whose formulas are fixed: a formula file, or a registry the user named.
    fixed: HashMap<String, Vec<(String, Formula)>>,
    /// The registries that fixed formulas are said to come from, when nothing here shows it:
    /// they are planned as formula files (see [`Ferro::unproved_refusal`]).
    claimed: HashMap<String, String>,
    requested: HashSet<String>,
    /// Those of them that only others need.
    needed: HashSet<String>,
    /// Those that were built from source, and are again.
    built: HashSet<String>,
    /// The version asked for, when there is one.
    wanted: HashMap<String, Wanted>,
    /// The formulas handed to the resolver; a candidate's key is its index here.
    handed: RefCell<Vec<(String, Formula)>>,
    /// Dependencies that were withdrawn: they have no candidate, so that another version of
    /// what needs them is looked for.
    withheld: RefCell<BTreeMap<String, RegistryError>>,
    asking: Asking<'a>,
}

impl Planner<'_> {
    /// The formulas of `name` the resolver may choose from, with their registry.
    fn pool(&self, name: &str) -> Result<Vec<(String, Formula)>, Error> {
        if let Some(fixed) = self.fixed.get(name) {
            return Ok(fixed.clone());
        }
        let all: Vec<(String, Formula)> = self
            .ferro
            .registries
            .formulas()
            .filter(|(_, formula)| formula.package.name == name)
            .map(|(registry, formula)| (registry.to_owned(), formula.clone()))
            .collect();
        // An installed package stays with its registry, also when it is no longer there or
        // offers it no more: the one another registry has under this name is not a newer
        // version of it. It takes its place only when it is asked for (`other/name`).
        if let Some(installed) = self.ferro.db.installed(name)?
            && installed.registry != "file"
        {
            return Ok(all
                .into_iter()
                .filter(|(registry, _)| *registry == installed.registry)
                .collect());
        }
        let mut registries: Vec<String> = all.iter().map(|(r, _)| r.clone()).collect();
        registries.sort();
        registries.dedup();
        if registries.len() > 1 {
            return Err(RegistryError::Ambiguous {
                name: name.to_owned(),
                registries,
            }
            .into());
        }
        let from_file = self.ferro.db.installed(name)?.is_some();
        if (from_file || !self.requested.contains(name)) && !registries.is_empty() {
            // Which of them is meant depends on what needs it. One installed from a file
            // follows the only registry that has it: not one that is alone as another one
            // withdrew its own.
            let registries = &self.ferro.registries;
            registries.find_from(&PackageSpec::parse(name)?, &self.origins(name)?)?;
        }
        Ok(all)
    }

    /// The registries of the packages that need `name`.
    fn origins(&self, name: &str) -> Result<BTreeSet<String>, Error> {
        let mut origins = self.ferro.origins(name)?;
        let handed = self.handed.borrow();
        let needing = handed.iter().filter(|(_, formula)| needs(formula, name));
        origins.extend(needing.map(|(registry, _)| registry.clone()));
        Ok(origins)
    }

    /// The package that needs `name`, among the formulas handed out.
    fn needed_by(&self, name: &str) -> String {
        self.handed
            .borrow()
            .iter()
            .find(|(_, formula)| needs(formula, name))
            .map_or_else(|| "a package".to_owned(), |(_, f)| f.package.name.clone())
    }

    /// `name`, which another package needs, was withdrawn.
    fn withhold(&self, name: &str, why: RegistryError) -> Vec<Candidate> {
        self.withheld.borrow_mut().insert(name.to_owned(), why);
        Vec::new()
    }
}

pub(crate) fn needs(formula: &Formula, name: &str) -> bool {
    let needed = formula.dependencies.packages.iter();
    needed
        .filter_map(|d| Dependency::parse(d).ok())
        .any(|d| d.name.as_str() == name)
}

impl Provider for Planner<'_> {
    type Error = Error;

    fn candidates(&self, name: &str) -> Result<Vec<Candidate>, Error> {
        let installed = self.ferro.db.installed(name)?.is_some();
        let pool = match self.pool(name) {
            Err(Error::Registry(why @ RegistryError::Withdrawn { .. }))
                if installed || !self.requested.contains(name) =>
            {
                return Ok(self.withhold(name, why));
            }
            pool => pool?,
        };
        if pool.is_empty() {
            if installed {
                // Installed from a formula file, or a registry that is gone.
                return Ok(Vec::new());
            }
            let spec = PackageSpec::parse(name)?;
            let found = self.ferro.registries.find_from(&spec, &self.origins(name)?);
            if self.requested.contains(name) {
                // The registry says why, with suggestions.
                found?;
            } else if let Err(why @ RegistryError::Withdrawn { .. }) = found {
                return Ok(self.withhold(name, why));
            }
            return Err(Error::MissingDependency {
                name: self.needed_by(name),
                dependency: name.to_owned(),
            });
        }
        let platform = self.ferro.platform;
        let usable: Vec<(String, Formula)> = pool
            .iter()
            .filter(|(_, f)| unusable(f, platform).is_none())
            .cloned()
            .collect();
        if usable.is_empty() && !installed {
            let newest = pool
                .iter()
                .max_by_key(|(_, f)| parse_version(&f.package.version).ok())
                .map(|(_, f)| f)
                .expect("a formula");
            if !newest.platform.supports(platform) {
                let supported = newest
                    .platform
                    .os
                    .iter()
                    .map(ToString::to_string)
                    .chain(newest.platform.arch.iter().map(ToString::to_string))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(Error::Unsupported {
                    name: name.to_owned(),
                    version: newest.package.version.clone(),
                    platform,
                    supported,
                });
            }
            return Err(ferro_installer::InstallError::NoBinary {
                name: name.to_owned(),
                platform,
            }
            .into());
        }
        let mut handed = self.handed.borrow_mut();
        Ok(usable
            .into_iter()
            .filter_map(|(registry, formula)| {
                let version = parse_version(&formula.package.version).ok()?;
                let dependencies = formula
                    .dependencies
                    .packages
                    .iter()
                    .filter_map(|d| Dependency::parse(d).ok())
                    .collect();
                handed.push((registry, formula));
                Some(Candidate {
                    version,
                    dependencies,
                    key: handed.len() - 1,
                })
            })
            .collect())
    }

    fn installed(&self, name: &str) -> Option<Installed> {
        let package = self.ferro.db.installed(name).ok()??;
        let version = parse_version(&package.version).ok()?;
        // The requirements of its formula, when FERRO kept it; its names otherwise.
        let dependencies = crate::graph::requirements(&package);
        let dependencies = dependencies.into_iter().map(|(_, wanted)| wanted).collect();
        Some(Installed {
            version,
            pinned: self.asking.unpinned != Some(name)
                && self.ferro.db.pinned(name).ok().flatten().is_some(),
            dependencies,
        })
    }

    fn installed_names(&self) -> Vec<String> {
        self.ferro
            .db
            .all_installed()
            .map(|packages| packages.into_iter().map(|p| p.name).collect())
            .unwrap_or_default()
    }
}

/// What is said of a package that is installed without something it needs.
fn installed_without(formula: &Formula, missing: &str, why: &str) -> String {
    let (name, version) = (&formula.package.name, &formula.package.version);
    format!("{name} {version} is installed without {missing}: {why}")
}

/// What the resolver could not do. A version that was withdrawn is not among those it
/// says are available: it is told apart.
fn failure(planner: &Planner<'_>, failure: Failure<Error>) -> Error {
    let ferro = planner.ferro;
    match failure {
        Failure::Conflict { ref package, .. }
            if planner.withheld.borrow().contains_key(package) =>
        {
            let why = planner.withheld.borrow_mut().remove(package);
            let needed_by = planner.needed_by(package);
            let why = ferro.withheld(package, why.expect("a reason"), planner.asking.told);
            Error::Policy {
                reason: format!("it needs {package}, and {why}"),
                name: needed_by,
            }
        }
        Failure::Provider(error) => error,
        Failure::Cycle(chain) => Error::Cycle { chain },
        Failure::TooLong => Error::Conflict {
            message: failure.to_string(),
        },
        Failure::Conflict {
            ref package,
            ref available,
            ..
        } => {
            let message = failure.to_string();
            if let (Ok(Some(_)), Some((said, "  available: none"))) =
                (ferro.db.pinned(package), message.rsplit_once('\n'))
            {
                return Error::Conflict {
                    message: format!("{said}\n  `ferro unpin {package}` lets it change"),
                };
            }
            let installed = ferro.db.installed(package).ok().flatten();
            let installed = installed.filter(|p| p.registry != "file");
            // An installed package that gets nothing newer: why, instead of its versions.
            if planner.asking.told
                && available.is_empty()
                && let Some((said, _none)) = message.rsplit_once('\n')
                && let Some(why) = installed.as_ref()
                && let Ok(Some(why)) = ferro.nothing_more(why)
            {
                return Error::Conflict {
                    message: format!("{said}\n  {why}"),
                };
            }
            let withdrawals = ferro.registries.withdrawals().filter(|(registry, w)| {
                let own = installed.as_ref();
                w.name == *package && own.is_none_or(|p| p.registry == *registry)
            });
            let told = withdrawals.map(|(registry, w)| format!("\n  {}", w.told(registry)));
            let line = match planner.wanted.get(package) {
                Some(Wanted::Asked(version)) => PackageName::new(package).ok().and_then(|name| {
                    let (registry, version) = (None, Some(*version));
                    ferro.registries.line_named(&PackageSpec {
                        registry,
                        name,
                        version,
                    })
                }),
                _ => None,
            };
            let line = line.map(|line| format!("\n  `{line}` is the package of that line"));
            Error::Conflict {
                message: format!(
                    "{message}{}{}",
                    told.collect::<String>(),
                    line.unwrap_or_default()
                ),
            }
        }
    }
}

impl Ferro {
    /// `name`, when it is installed, and its version as it was published: `1.0`, which is
    /// compared as `1.0.0`.
    fn there(&self, name: &str) -> Result<Option<(String, String)>, Error> {
        let installed = self.db.installed(name)?;
        Ok(installed.map(|package| (package.name, package.version)))
    }

    /// The installed version of `name`, when it was withdrawn.
    fn withdrawn_named(&self, name: &str) -> Result<Option<WithdrawnPackage>, Error> {
        match self.db.installed(name)? {
            Some(package) => self.withdrawn_package(&package, false),
            None => Ok(None),
        }
    }

    /// Why what a package needs cannot be had, with the command that installs another
    /// registry's.
    fn withheld(&self, name: &str, why: RegistryError, told: bool) -> String {
        let mut why = Error::from(why);
        if told && let Ok(spec) = PackageSpec::parse(name) {
            // One that is there came from a file.
            let there = self
                .db
                .installed(name)
                .is_ok_and(|package| package.is_some());
            why = self.with_the_others(&spec, why, if there { "--force " } else { "" });
        }
        match why {
            Error::Policy { reason, .. } => reason,
            Error::Registry(RegistryError::Withdrawn { told, .. }) => told,
            other => other.to_string(),
        }
    }

    fn planner<'a>(&'a self, asking: Asking<'a>) -> Planner<'a> {
        Planner {
            withheld: RefCell::default(),
            asking,
            ferro: self,
            fixed: HashMap::new(),
            claimed: HashMap::new(),
            requested: HashSet::new(),
            needed: HashSet::new(),
            built: HashSet::new(),
            wanted: HashMap::new(),
            handed: RefCell::new(Vec::new()),
        }
    }

    /// Turns the resolver's decisions into a plan. `from_source`: the packages asked
    /// for are built from source.
    fn plan_from(
        &self,
        planner: &Planner<'_>,
        resolution: &ferro_resolver::Resolution,
        plan: &mut Plan,
        from_source: bool,
    ) -> Result<(), Error> {
        let handed = planner.handed.borrow();
        for decision in &resolution.decisions {
            let Some(key) = decision.key else {
                continue;
            };
            let (registry, formula) = handed[key].clone();
            let installed = self.db.installed(&decision.name)?;
            let build = formula.binary_for(self.platform).is_none()
                || (from_source && decision.requested && buildable(&formula))
                || (planner.built.contains(&decision.name) && buildable(&formula));
            if from_source && decision.requested && !buildable(&formula) {
                return Err(Error::NotBuildable {
                    name: decision.name.clone(),
                });
            }
            let name = &decision.name;
            let asked = (planner.requested.contains(name) && !plan.upgrade)
                || installed.as_ref().is_some_and(|p| p.explicit);
            let needed = planner.needed.contains(name) || !asked;
            let refusal = match planner.claimed.get(name) {
                Some(claimed) => self.unproved_refusal(claimed, &formula, build, needed)?,
                None => self.policy_refusal(&registry, &formula, build, needed)?,
            };
            let step = PlanStep {
                build,
                formula,
                registry,
                // All that is upgraded was not asked for: it stays what it is.
                explicit: asked,
                replaces: installed
                    .filter(|_| matches!(decision.action, Action::Replace { .. }))
                    .map(|package| package.version),
            };
            let refusal = match refusal {
                Some(refusal) => Some(refusal),
                None => self.beside_refusal(&step, plan.force)?,
            };
            if let Some(reason) = refusal {
                let chosen = resolution.decisions.iter().filter_map(|d| d.key);
                let chosen = chosen.map(|key| &handed[key].1);
                let chosen: Vec<&Formula> = chosen.collect();
                // Of a dependency, the user knows the package that brings it.
                let mut brings = name;
                for _ in chosen.iter().filter(|_| needed) {
                    if let Some(needing) = chosen.iter().find(|f| needs(f, brings)) {
                        brings = &needing.package.name;
                    }
                }
                return Err(Error::Policy {
                    name: brings.clone(),
                    reason: match brings == name {
                        true => reason,
                        false => format!("it needs {name}, and {reason}"),
                    },
                });
            }
            plan.steps.push(step);
        }
        for step in &plan.steps {
            for needed in &step.formula.dependencies.packages {
                let Ok(needed) = Dependency::parse(needed) else {
                    continue;
                };
                let name = needed.name.as_str();
                let known = plan.relies_on.iter().any(|n| n == name);
                if !known && self.db.installed(name)?.is_some() {
                    plan.relies_on.push(name.to_owned());
                }
            }
        }
        if planner.asking.told {
            self.tell_dependencies(plan)?;
            self.notes(planner, resolution, plan)?;
        }
        Ok(())
    }

    /// Whether what is installed is still what `plan` was decided from: another command may
    /// have ended while someone was asked.
    pub(crate) fn still_so(&self, plan: &Plan) -> Result<(), Error> {
        for step in &plan.steps {
            let package = &step.formula.package;
            let here = self.db.installed(&package.name)?.map(|here| here.version);
            let expected = match (&here, &step.replaces) {
                // Done by the other one: once more changes nothing.
                (Some(here), _) if *here == package.version => true,
                (here, Some(replaced)) => here.as_ref() == Some(replaced),
                // The installer refuses it by itself, unless it is told to replace it.
                (Some(_), None) => !plan.upgrade,
                (None, None) => true,
            };
            if !expected {
                return Err(Error::Outdated(package.name.clone()));
            }
        }
        for name in &plan.relies_on {
            if self.db.installed(name)?.is_none() {
                return Err(Error::Outdated(name.clone()));
            }
        }
        Ok(())
    }

    /// Adds the installed versions that were withdrawn and that what is installed now rests
    /// on: nobody asked for them, and they stay.
    pub(crate) fn tell_dependencies(&self, plan: &mut Plan) -> Result<(), Error> {
        let of = |formula: &Formula| {
            let needed = formula.dependencies.packages.iter();
            let needed = needed.filter_map(|d| Dependency::parse(d).ok());
            needed
                .map(|d| d.name.as_str().to_owned())
                .collect::<Vec<_>>()
        };
        let changed = |name: &str| {
            let mut steps = plan.steps.iter();
            steps.any(|step| step.formula.package.name == name)
        };
        let mut pending: Vec<String> = plan.steps.iter().flat_map(|s| of(&s.formula)).collect();
        let mut seen = BTreeSet::new();
        let mut found = Vec::new();
        while let Some(name) = pending.pop() {
            if changed(&name) || !seen.insert(name.clone()) {
                continue;
            }
            if let Some(package) = self.db.installed(&name)? {
                found.extend(self.withdrawn_package(&package, false)?);
                pending.extend(package.dependencies);
            }
        }
        plan.tell(found);
        Ok(())
    }

    /// The newest version of a package that is not chosen, when it is one that was withdrawn
    /// of what it needs that is missing: its version, and why.
    fn left_out(
        &self,
        planner: &Planner<'_>,
        name: &str,
        chosen: &Version,
    ) -> Result<Option<(String, String)>, Error> {
        let handed = planner.handed.borrow();
        let wanted = planner.wanted.get(name);
        let newer = handed.iter().filter_map(|(_, formula)| {
            let version = parse_version(&formula.package.version).ok()?;
            let asked = wanted.is_none_or(|wanted| wanted.matches(&version));
            let newer = formula.package.name == name && version > *chosen && asked;
            newer.then_some((version, formula))
        });
        let Some((_, newest)) = newer.max_by(|(a, _), (b, _)| a.cmp(b)) else {
            return Ok(None);
        };
        for text in &newest.dependencies.packages {
            let Ok(needed) = Dependency::parse(text) else {
                continue;
            };
            if let Some(why) = self.withdrawn_from_it(&needed)? {
                let why = format!("it needs {text}, and {why}");
                return Ok(Some((newest.package.version.clone(), why)));
            }
        }
        Ok(None)
    }

    /// The withdrawal of the version `needed` asks for, when neither what is installed nor
    /// what is offered answers it.
    fn withdrawn_from_it(&self, needed: &Dependency) -> Result<Option<String>, Error> {
        let what = needed.name.as_str();
        let answers = |version: &str| parse_version(version).is_ok_and(|v| needed.accepts(&v));
        let installed = self.db.installed(what)?;
        if installed.as_ref().is_some_and(|p| answers(&p.version)) {
            return Ok(None);
        }
        // An installed package stays with its registry.
        let own = installed
            .filter(|p| p.registry != "file")
            .map(|p| p.registry);
        let from = |registry: &str| own.as_deref().is_none_or(|own| own == registry);
        let mut offered = self.registries.formulas();
        if offered.any(|(r, f)| from(r) && f.package.name == what && answers(&f.package.version)) {
            return Ok(None);
        }
        let withdrawals = self.registries.withdrawals();
        let withdrawn = withdrawals
            .filter(|(r, w)| from(r) && w.name == what && answers(&w.version))
            .max_by_key(|(_, w)| parse_version(&w.version).ok());
        Ok(withdrawn.map(|(registry, withdrawal)| withdrawal.told(registry)))
    }

    /// What was left out, or passed over, because of a withdrawal.
    fn notes(
        &self,
        planner: &Planner<'_>,
        resolution: &ferro_resolver::Resolution,
        plan: &mut Plan,
    ) -> Result<(), Error> {
        for (name, why) in planner.withheld.take() {
            if let Some(package) = self.db.installed(&name)? {
                if planner.requested.contains(&name) {
                    let why = self.withheld(&name, why, true);
                    let version = package.version;
                    plan.notes.push(format!(
                        "{name} {version}, installed from a formula file, stays as it is: {why}"
                    ));
                    plan.left_out.insert(name, why);
                }
                continue;
            }
            let handed = planner.handed.borrow();
            let chosen = |formula: &Formula| plan.steps.iter().any(|s| s.formula == *formula);
            let mut left = handed.iter().map(|(_, formula)| formula);
            let left = left.find(|f| needs(f, &name) && !chosen(f));
            if let Some(formula) = left {
                let (package, why) = (&formula.package, self.withheld(&name, why, true));
                let (left, version) = (&package.name, &package.version);
                let note = format!("{left} {version} is left out: it needs {name}, and {why}");
                plan.notes.push(note);
            }
        }
        for decision in &resolution.decisions {
            let there = decision.action == Action::Keep && !plan.upgrade;
            if !decision.requested || there || planner.fixed.contains_key(&decision.name) {
                continue;
            }
            let (name, chosen) = (&decision.name, &decision.version);
            // The pin is what holds it, and is told.
            if plan.upgrade && self.db.pinned(name)?.is_some() {
                continue;
            }
            if let Some((version, why)) = self.left_out(planner, name, chosen)? {
                plan.notes
                    .push(format!("{name} {version} is left out: {why}"));
                plan.left_out.insert(name.clone(), why);
            }
        }
        let mut ended = Ended::new(self);
        for step in &plan.steps {
            let name = &step.formula.package.name;
            // Not at each upgrade: `ferro outdated` goes on saying it.
            if step.replaces.is_none()
                && let Some(retired) = ended.of(&step.registry, &step.formula)
            {
                plan.notes.push(format!("{name} is {retired}"));
            }
            if step.registry == "file" {
                let version = &step.formula.package.version;
                plan.notes.extend(self.withdrawn_like(name, version));
                continue;
            }
            // Not where the user said which one, or has it.
            let installed = self.db.installed(name)?;
            if installed.is_none_or(|p| p.registry == "file") && !planner.fixed.contains_key(name) {
                plan.notes
                    .extend(self.withdrawn_elsewhere(name, &step.registry));
            }
        }
        Ok(())
    }

    /// Decides what installing `targets` means. Fails before anything is downloaded
    /// when a package is unknown, does not support this machine, has no binary, or
    /// when the requirements cannot all hold.
    pub fn plan_install(&self, targets: &[Target], options: InstallOptions) -> Result<Plan, Error> {
        self.policy_usable()?;
        // The name of the line, in the plan, says which package it is.
        let line = |target: &Target| match target {
            Target::Package(spec) => self.registries.line_of(spec).map(Target::Package),
            Target::File(_) => None,
        };
        let targets = targets.iter().map(|t| line(t).unwrap_or_else(|| t.clone()));
        let targets: Vec<Target> = targets.collect();
        self.install_plan(&targets, options, Asking::REALLY)
    }

    pub(crate) fn install_plan(
        &self,
        targets: &[Target],
        options: InstallOptions,
        asking: Asking<'_>,
    ) -> Result<Plan, Error> {
        let mut plan = Plan {
            force: options.force,
            ..Plan::default()
        };
        let mut planner = self.planner(asking);
        let mut requests = Vec::new();
        let mode = if options.force {
            Mode::Reinstall
        } else {
            Mode::Install
        };
        for target in targets {
            let (name, req) = match target {
                Target::Package(spec) => {
                    self.refuse_withdrawn(spec, options.force, asking.told)?;
                    if spec.registry.is_some() {
                        // The registry the user named, and only it.
                        let found = self.registries.find(spec)?;
                        let formulas = self
                            .registries
                            .formulas()
                            .filter(|(registry, formula)| {
                                *registry == found.registry
                                    && formula.package.name == spec.name.as_str()
                            })
                            .map(|(registry, formula)| (registry.to_owned(), formula.clone()))
                            .collect();
                        planner
                            .fixed
                            .insert(spec.name.as_str().to_owned(), formulas);
                    } else if options.force
                        && let Some(kept) =
                            self.kept_formula(spec, || planner.pool(spec.name.as_str()))?
                    {
                        let name = spec.name.as_str().to_owned();
                        planner.fixed.insert(name, vec![kept]);
                    }
                    (
                        spec.name.as_str().to_owned(),
                        spec.version.map(Wanted::Asked),
                    )
                }
                Target::File(path) => {
                    let formula = ferro_formula::load(path)?;
                    let name = formula.package.name.clone();
                    planner
                        .fixed
                        .insert(name.clone(), vec![("file".to_owned(), formula)]);
                    (name, None)
                }
            };
            planner.requested.insert(name.clone());
            if asking.needed {
                planner.needed.insert(name.clone());
            }
            planner
                .wanted
                .extend(req.clone().map(|req| (name.clone(), req)));
            requests.push(Request { name, req, mode });
        }
        let resolution = resolve(&planner, &requests, !options.no_dependencies)
            .map_err(|failed| failure(&planner, failed))?;
        for decision in resolution.decisions.iter().filter(|d| d.requested) {
            if decision.action == Action::Keep && asking.told {
                plan.tell(self.withdrawn_named(&decision.name)?);
                plan.already_installed.extend(self.there(&decision.name)?);
            }
            if self
                .db
                .installed(&decision.name)?
                .is_some_and(|p| !p.explicit)
                && !asking.needed
            {
                self.check_ask_for(&decision.name)?;
                plan.now_asked.push(decision.name.clone());
            }
        }
        self.plan_from(&planner, &resolution, &mut plan, options.build_from_source)?;
        if options.no_dependencies {
            // Never silent: what will be missing is said.
            for step in &plan.steps {
                for dependency in &step.formula.dependencies.packages {
                    let Ok(dependency) = Dependency::parse(dependency) else {
                        continue;
                    };
                    let name = dependency.name.as_str().to_owned();
                    let planned = plan.steps.iter().any(|s| s.formula.package.name == name);
                    if planned
                        || self.db.installed(&name)?.is_some()
                        || plan.missing_dependencies.contains(&name)
                    {
                        continue;
                    }
                    let why = match asking.told {
                        true => self.not_to_be_given(&step.registry, &dependency)?,
                        false => None,
                    };
                    match why {
                        Some(why) => plan
                            .notes
                            .push(installed_without(&step.formula, &name, &why)),
                        None => plan.missing_dependencies.push(name),
                    }
                }
            }
        }
        Ok(plan)
    }

    /// Plans what `formula`, of `registry`, needs that is not installed, for a version put
    /// beside the active one. What was withdrawn, or cannot be had without it, is left out
    /// with the reason; the others are only named, when installing them cannot be planned or
    /// would change what is installed.
    pub(crate) fn plan_needed(&self, registry: &str, formula: &Formula) -> Result<Plan, Error> {
        let mut left_out = Plan::default();
        let mut wanted = Vec::new();
        for text in &formula.dependencies.packages {
            let Ok(needed) = Dependency::parse(text) else {
                continue;
            };
            if self.db.installed(needed.name.as_str())?.is_some() {
                continue;
            }
            let why = match self.not_to_be_given(registry, &needed)? {
                Some(why) => Some(why),
                None => match self.plan_these(registry, formula, std::slice::from_ref(&needed)) {
                    Err(error @ Error::Policy { .. }) => Some(error.to_string()),
                    _ => None,
                },
            };
            match why {
                Some(why) => {
                    left_out
                        .notes
                        .push(installed_without(formula, needed.name.as_str(), &why))
                }
                None => wanted.push(needed),
            }
        }
        let mut plan = match self.plan_these(registry, formula, &wanted) {
            Ok(plan) if plan.steps.iter().all(|step| step.replaces.is_none()) => plan,
            _ => Plan {
                missing_dependencies: wanted.iter().map(|d| d.name.as_str().to_owned()).collect(),
                ..Plan::default()
            },
        };
        for step in &mut plan.steps {
            step.explicit = false;
        }
        plan.notes.splice(..0, left_out.notes);
        Ok(plan)
    }

    /// The installation of these dependencies of `formula`, of `registry`.
    fn plan_these(
        &self,
        registry: &str,
        formula: &Formula,
        needed: &[Dependency],
    ) -> Result<Plan, Error> {
        let mut plan = Plan::default();
        let planner = self.planner(Asking::REALLY);
        // What needs them says from which registry they are expected.
        let mut theirs = formula.clone();
        let named = |name: &str| needed.iter().any(|d| d.name.as_str() == name);
        let all = &mut theirs.dependencies.packages;
        all.retain(|text| Dependency::parse(text).is_ok_and(|d| named(d.name.as_str())));
        let theirs = (registry.to_owned(), theirs);
        planner.handed.borrow_mut().push(theirs);
        let requests = needed.iter().map(|needed| Request {
            name: needed.name.as_str().to_owned(),
            req: needed.req.clone().map(Wanted::Req),
            mode: Mode::Install,
        });
        let requests: Vec<Request> = requests.collect();
        let resolution =
            resolve(&planner, &requests, true).map_err(|failed| failure(&planner, failed))?;
        self.plan_from(&planner, &resolution, &mut plan, false)?;
        Ok(plan)
    }

    /// Why what a package of `registry` needs, and that is not installed, is not to be had:
    /// it was withdrawn, or the versions that answer were. `None`: it is not this.
    fn not_to_be_given(
        &self,
        registry: &str,
        needed: &Dependency,
    ) -> Result<Option<String>, Error> {
        let name = needed.name.as_str();
        let mut origins = self.origins(name)?;
        origins.insert(registry.to_owned());
        let spec = PackageSpec::parse(name)?;
        if let Err(why @ RegistryError::Withdrawn { .. }) =
            self.registries.find_from(&spec, &origins)
        {
            return Ok(Some(self.withheld(name, why, true)));
        }
        self.withdrawn_from_it(needed)
    }

    /// A plan where each package of `fixed` can only be the formula given (a bundle:
    /// exact versions, from exact registries), for the packages `requested`. `claimed`: the
    /// registries some are said to come from, without anything here that shows it.
    pub(crate) fn plan_fixed(
        &self,
        fixed: HashMap<String, Vec<(String, Formula)>>,
        claimed: HashMap<String, String>,
        requested: &[String],
        roles: Roles,
    ) -> Result<Plan, Error> {
        let mut plan = Plan::default();
        let mut planner = self.planner(Asking::REALLY);
        planner.fixed = fixed;
        planner.claimed = claimed;
        (planner.needed, planner.built) = (roles.needed, roles.built);
        let mut requests = Vec::new();
        for name in requested {
            let req = planner.fixed.get(name).and_then(|formulas| {
                let version = parse_version(&formulas.first()?.1.package.version).ok()?;
                Some(Wanted::Exactly(version))
            });
            planner.requested.insert(name.clone());
            requests.push(Request {
                name: name.clone(),
                req,
                mode: Mode::Install,
            });
        }
        let resolution =
            resolve(&planner, &requests, true).map_err(|failed| failure(&planner, failed))?;
        for decision in &resolution.decisions {
            if decision.requested && decision.action == Action::Keep {
                plan.tell(self.withdrawn_named(&decision.name)?);
                plan.already_installed.extend(self.there(&decision.name)?);
            }
        }
        self.plan_from(&planner, &resolution, &mut plan, false)?;
        Ok(plan)
    }

    /// What upgrading `names` means (every installed package when empty): the newest
    /// versions every requirement allows, and what they need. Pinned packages are held.
    pub fn plan_upgrade(&self, names: &[String]) -> Result<Plan, Error> {
        self.policy_usable()?;
        self.upgrade_plan(names, Asking::REALLY)
    }

    /// Decides what upgrading these packages together comes to, and adds it to `plan`.
    fn upgraded(
        &self,
        names: &[String],
        asking: Asking<'_>,
        plan: &mut Plan,
    ) -> Result<ferro_resolver::Resolution, Error> {
        let mut planner = self.planner(asking);
        planner.requested.extend(names.iter().cloned());
        let requests = names.iter().map(|name| Request {
            name: name.clone(),
            req: None,
            mode: Mode::Upgrade,
        });
        let requests: Vec<Request> = requests.collect();
        let resolution =
            resolve(&planner, &requests, true).map_err(|failed| failure(&planner, failed))?;
        let mut whole = plan.clone();
        self.plan_from(&planner, &resolution, &mut whole, false)?;
        *plan = whole;
        Ok(resolution)
    }

    /// Those of the packages here that can be upgraded together, and why each of the others
    /// cannot. What stays is counted with what it needs: none is left without it.
    fn upgradable(
        &self,
        names: &[String],
        asking: Asking<'_>,
    ) -> (Vec<String>, Vec<(String, Error)>) {
        let attempt = |names: &[String]| {
            let mut plan = Plan {
                upgrade: true,
                ..Plan::default()
            };
            self.upgraded(names, asking, &mut plan).map(drop)
        };
        let (good, mut refused) = crate::brew::possible(names, &attempt);
        if attempt(&good).is_ok() {
            return (good, refused);
        }
        // Each half can be, and not the whole: one more at a time.
        let mut together = Vec::new();
        for name in good {
            together.push(name);
            if let Err(error) = attempt(&together) {
                refused.extend(together.pop().map(|name| (name, error)));
            }
        }
        (together, refused)
    }

    pub(crate) fn upgrade_plan(&self, names: &[String], asking: Asking<'_>) -> Result<Plan, Error> {
        let mut plan = Plan {
            upgrade: true,
            asked: names.to_vec(),
            ..Plan::default()
        };
        let packages = if names.is_empty() {
            self.db.all_installed()?
        } else {
            names
                .iter()
                .map(|name| {
                    let name = PackageName::new(name)?;
                    self.db.installed(name.as_str())?.ok_or_else(|| {
                        ferro_installer::InstallError::NotInstalled {
                            name: name.as_str().to_owned(),
                        }
                        .into()
                    })
                })
                .collect::<Result<Vec<_>, Error>>()?
        };
        let mut refused = Vec::new();
        let names: Vec<String> = packages.iter().map(|p| p.name.clone()).collect();
        let resolution = match self.upgraded(&names, asking, &mut plan) {
            // Of all that is here, what the policy refuses keeps nothing else back.
            Err(Error::Policy { .. }) if plan.asked.is_empty() => {
                let good;
                (good, refused) = self.upgradable(&names, asking);
                self.upgraded(&good, asking, &mut plan)?
            }
            planned => planned?,
        };
        if !asking.told {
            return Ok(plan);
        }
        for package in &packages {
            plan.unfollowed.extend(self.unfollowed_one(package)?);
        }
        for (name, error) in refused {
            let why = match error {
                Error::Policy { name: of, reason } if of == name => reason,
                error => error.to_string(),
            };
            plan.tell(self.withdrawn_named(&name)?);
            plan.notes.push(format!("{name} stays as it is: {why}"));
            plan.left_out.insert(name, why);
        }
        let outdated: Vec<String> = self.outdated()?.into_iter().map(|o| o.name).collect();
        for decision in &resolution.decisions {
            if decision.requested && decision.action == Action::Keep {
                let withdrawn = self.withdrawn_named(&decision.name)?;
                let stuck = withdrawn.is_some() || plan.left_out.contains_key(&decision.name);
                plan.tell(withdrawn);
                match self.db.pinned(&decision.name)? {
                    Some(pinned) if outdated.contains(&decision.name) => {
                        plan.held.push((decision.name.clone(), pinned));
                    }
                    // What was withdrawn is not up to date, nor what is not followed.
                    _ if stuck => {}
                    _ if plan.unfollowed.iter().any(|u| u.name == decision.name) => {}
                    _ => plan.up_to_date.push(decision.name.clone()),
                }
            }
        }
        // One left aside because of what it needs is not the only one concerned.
        for package in &packages {
            if outdated.contains(&package.name)
                && plan.up_to_date.contains(&package.name)
                && let Some((found, _)) = self.newest(package)?
                && let Some((_, needed)) = self.out_of_reach(&found.formula)?
            {
                plan.tell(self.withdrawn_package(&needed, false)?);
                let unfollowed = self.unfollowed_one(&needed)?;
                if let Some(needed) = unfollowed.filter(|u| !plan.unfollowed.contains(u)) {
                    plan.unfollowed.push(needed);
                }
            }
        }
        Ok(plan)
    }
}
