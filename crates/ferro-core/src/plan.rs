//! What an installation or an upgrade will do, decided before anything is downloaded.
//!
//! The registries, the formula files and the installed packages are presented to the
//! resolver (`ferro-resolver`), which chooses a version of each package so that every
//! requirement holds (`openssl >= 3`…), keeps what is installed when it is good
//! enough, and refuses conflicts and circles of dependencies with their reasons.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use ferro_model::{Dependency, Formula, PackageName, PackageSpec, Platform, parse_version};
use ferro_registry::RegistryError;
use ferro_resolver::{Action, Candidate, Failure, Installed, Mode, Provider, Request, resolve};

use crate::{Error, Ferro, Target, Unfollowed};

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
    /// Upgrades: packages that get no newer version any more.
    pub unfollowed: Vec<Unfollowed>,
}

impl Plan {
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
struct Planner<'a> {
    ferro: &'a Ferro,
    /// Names whose formulas are fixed: a formula file, or a registry the user named.
    fixed: HashMap<String, Vec<(String, Formula)>>,
    requested: HashSet<String>,
    /// The formulas handed to the resolver; a candidate's key is its index here.
    handed: RefCell<Vec<(String, Formula)>>,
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
        Ok(all)
    }

    /// The package that needs `name`, among the formulas handed out.
    fn needed_by(&self, name: &str) -> String {
        self.handed
            .borrow()
            .iter()
            .find(|(_, formula)| {
                formula
                    .dependencies
                    .packages
                    .iter()
                    .filter_map(|d| Dependency::parse(d).ok())
                    .any(|d| d.name.as_str() == name)
            })
            .map_or_else(|| "a package".to_owned(), |(_, f)| f.package.name.clone())
    }
}

impl Provider for Planner<'_> {
    type Error = Error;

    fn candidates(&self, name: &str) -> Result<Vec<Candidate>, Error> {
        let pool = self.pool(name)?;
        let installed = self.ferro.db.installed(name)?.is_some();
        if pool.is_empty() {
            if installed {
                // Installed from a formula file, or a registry that is gone.
                return Ok(Vec::new());
            }
            if self.requested.contains(name) {
                // The registry says why, with suggestions.
                let spec = PackageSpec::parse(name)?;
                self.ferro.registries.find(&spec)?;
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
            pinned: self.ferro.db.pinned(name).ok().flatten().is_some(),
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

/// What the resolver could not do. An installed package that gets nothing newer has no
/// version available: why is said instead.
fn failure(ferro: &Ferro, failure: Failure<Error>) -> Error {
    match failure {
        Failure::Provider(error) => error,
        Failure::Cycle(chain) => Error::Cycle { chain },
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
            let unfollowed = installed.filter(|_| available.is_empty());
            let unfollowed = unfollowed.and_then(|p| ferro.unfollowed_one(&p).ok()?);
            Error::Conflict {
                message: match (unfollowed, message.rsplit_once('\n')) {
                    (Some(unfollowed), Some((said, _none))) => format!("{said}\n  {unfollowed}"),
                    _ => message,
                },
            }
        }
    }
}

impl Ferro {
    fn planner(&self) -> Planner<'_> {
        Planner {
            ferro: self,
            fixed: HashMap::new(),
            requested: HashSet::new(),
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
                || (from_source && decision.requested && buildable(&formula));
            if from_source && decision.requested && !buildable(&formula) {
                return Err(Error::NotBuildable {
                    name: decision.name.clone(),
                });
            }
            if let Some(reason) = self.policy_refusal(&registry, &formula, build)? {
                return Err(Error::Policy {
                    name: decision.name.clone(),
                    reason,
                });
            }
            plan.steps.push(PlanStep {
                build,
                formula,
                registry,
                // All that is upgraded was not asked for: it stays what it is.
                explicit: (decision.requested && !plan.upgrade)
                    || installed.as_ref().is_some_and(|p| p.explicit),
                replaces: match &decision.action {
                    Action::Replace { from } => Some(from.to_string()),
                    _ => None,
                },
            });
        }
        Ok(())
    }

    /// Decides what installing `targets` means. Fails before anything is downloaded
    /// when a package is unknown, does not support this machine, has no binary, or
    /// when the requirements cannot all hold.
    pub fn plan_install(&self, targets: &[Target], options: InstallOptions) -> Result<Plan, Error> {
        let mut plan = Plan {
            force: options.force,
            ..Plan::default()
        };
        let mut planner = self.planner();
        let mut requests = Vec::new();
        let mode = if options.force {
            Mode::Reinstall
        } else {
            Mode::Install
        };
        for target in targets {
            let (name, req) = match target {
                Target::Package(spec) => {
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
                        spec.version.map(|v| v.to_req()),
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
            requests.push(Request { name, req, mode });
        }
        let resolution = resolve(&planner, &requests, !options.no_dependencies)
            .map_err(|failed| failure(self, failed))?;
        for decision in resolution.decisions.iter().filter(|d| d.requested) {
            if decision.action == Action::Keep {
                plan.already_installed
                    .push((decision.name.clone(), decision.version.to_string()));
            }
            if self
                .db
                .installed(&decision.name)?
                .is_some_and(|p| !p.explicit)
            {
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
                    if !planned
                        && self.db.installed(&name)?.is_none()
                        && !plan.missing_dependencies.contains(&name)
                    {
                        plan.missing_dependencies.push(name);
                    }
                }
            }
        }
        Ok(plan)
    }

    /// Plans what `formula` needs that is not installed, for a version put beside the active
    /// one. `Err`: the names of what is left out, as installing it cannot be planned, or
    /// would change what is installed.
    pub(crate) fn plan_needed(&self, formula: &Formula) -> Result<Vec<PlanStep>, Vec<String>> {
        let mut planner = self.planner();
        let mut requests = Vec::new();
        for text in &formula.dependencies.packages {
            if let Ok(wanted) = Dependency::parse(text)
                && let Ok(None) = self.db.installed(wanted.name.as_str())
            {
                let name = wanted.name.as_str().to_owned();
                planner.requested.insert(name.clone());
                requests.push(Request {
                    name,
                    req: wanted.req,
                    mode: Mode::Install,
                });
            }
        }
        let mut plan = Plan::default();
        let planned = resolve(&planner, &requests, true)
            .map_err(|failed| failure(self, failed))
            .and_then(|resolution| self.plan_from(&planner, &resolution, &mut plan, false));
        if planned.is_err() || plan.steps.iter().any(|step| step.replaces.is_some()) {
            return Err(requests.into_iter().map(|r| r.name).collect());
        }
        for step in &mut plan.steps {
            step.explicit = false;
        }
        Ok(plan.steps)
    }

    /// A plan where each package of `fixed` can only be the formula given (a bundle:
    /// exact versions, from exact registries), for the packages `requested`.
    pub(crate) fn plan_fixed(
        &self,
        fixed: HashMap<String, Vec<(String, Formula)>>,
        requested: &[String],
    ) -> Result<Plan, Error> {
        let mut plan = Plan::default();
        let mut planner = self.planner();
        planner.fixed = fixed;
        let mut requests = Vec::new();
        for name in requested {
            let req = planner.fixed.get(name).and_then(|formulas| {
                let version = parse_version(&formulas.first()?.1.package.version).ok()?;
                ferro_model::VersionReq::parse(&format!("={version}")).ok()
            });
            planner.requested.insert(name.clone());
            requests.push(Request {
                name: name.clone(),
                req,
                mode: Mode::Install,
            });
        }
        let resolution =
            resolve(&planner, &requests, true).map_err(|failed| failure(self, failed))?;
        for decision in &resolution.decisions {
            if decision.requested && decision.action == Action::Keep {
                plan.already_installed
                    .push((decision.name.clone(), decision.version.to_string()));
            }
        }
        self.plan_from(&planner, &resolution, &mut plan, false)?;
        Ok(plan)
    }

    /// What upgrading `names` means (every installed package when empty): the newest
    /// versions every requirement allows, and what they need. Pinned packages are held.
    pub fn plan_upgrade(&self, names: &[String]) -> Result<Plan, Error> {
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
        for package in &packages {
            plan.unfollowed.extend(self.unfollowed_one(package)?);
        }
        let mut planner = self.planner();
        let requests: Vec<Request> = packages
            .iter()
            .map(|package| {
                planner.requested.insert(package.name.clone());
                Request {
                    name: package.name.clone(),
                    req: None,
                    mode: Mode::Upgrade,
                }
            })
            .collect();
        let resolution =
            resolve(&planner, &requests, true).map_err(|failed| failure(self, failed))?;
        let outdated: Vec<String> = self.outdated()?.into_iter().map(|o| o.name).collect();
        for decision in &resolution.decisions {
            if decision.requested && decision.action == Action::Keep {
                match self.db.pinned(&decision.name)? {
                    Some(pinned) if outdated.contains(&decision.name) => {
                        plan.held.push((decision.name.clone(), pinned));
                    }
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
                && !plan.unfollowed.contains(&needed)
            {
                plan.unfollowed.push(needed);
            }
        }
        self.plan_from(&planner, &resolution, &mut plan, false)?;
        Ok(plan)
    }
}
