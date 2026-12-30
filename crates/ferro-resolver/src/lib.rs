//! Dependency resolution: which version of each package to install so that every
//! requirement holds, or why there is none.
//!
//! The resolver knows nothing of registries, files or platforms: a [`Provider`] tells
//! it which versions of a package exist (newest first is not required) and what is
//! installed. It explores choices depth first, newest versions first (an installed
//! version first when it is good enough), and backtracks when a choice leads to a
//! dead end: at once to the last choice that has a part in it. The result lists the decisions in an order that can be installed:
//! dependencies before the packages that need them.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

use ferro_model::{Dependency, Version, VersionReq, VersionSpec, written_version};

/// A version of a package that can be installed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Candidate {
    pub version: Version,
    pub dependencies: Vec<Dependency>,
    /// The provider's own reference to it (the formula it comes from).
    pub key: usize,
}

/// An installed version of a package.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Installed {
    pub version: Version,
    /// Pinned: it stays at this version.
    pub pinned: bool,
    /// What it needs (with the requirements of its formula, when known).
    pub dependencies: Vec<Dependency>,
}

/// Where versions and installed packages come from.
pub trait Provider {
    type Error;

    /// Every installable version of `name`. An error stops the resolution (an unknown
    /// package, for instance); an empty list is a package that exists only installed.
    fn candidates(&self, name: &str) -> Result<Vec<Candidate>, Self::Error>;

    fn installed(&self, name: &str) -> Option<Installed>;

    /// The names of every installed package.
    fn installed_names(&self) -> Vec<String>;
}

/// What is asked for a package.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Install it; an installed version that is good enough stays.
    Install,
    /// The newest version allowed (an upgrade); a pinned package stays.
    Upgrade,
    /// Install it again, even if a good enough version is installed (`--force`).
    Reinstall,
}

/// Which versions of a package answer.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Wanted {
    /// What a formula needs: it says nothing of builds, nor of a fourth number.
    Req(VersionReq),
    /// What somebody asked for: `3.15.3+20261215` is that build, `3.15.3` any of them.
    Asked(VersionSpec),
    /// What a bundle or a snapshot holds: this version and no other.
    Exactly(Version),
}

impl Wanted {
    pub fn matches(&self, version: &Version) -> bool {
        match self {
            Wanted::Req(req) => req.matches(version),
            // The requirement refuses what comes before a release, which `1.2` does not mean.
            Wanted::Asked(spec) => spec.to_req().matches(version) && spec.matches(version),
            Wanted::Exactly(exact) => exact == version,
        }
    }
}

impl fmt::Display for Wanted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Wanted::Req(req) => req.fmt(f),
            Wanted::Asked(spec) if spec.has_rest() => write!(f, "={spec}"),
            Wanted::Asked(spec) => spec.to_req().fmt(f),
            Wanted::Exactly(version) => write!(f, "={}", written_version(version)),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Request {
    pub name: String,
    pub req: Option<Wanted>,
    pub mode: Mode,
}

/// What happens to a package.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Action {
    /// The installed version stays.
    Keep,
    /// A package that is not installed is installed.
    Install,
    /// The installed version `from` is replaced (it may be the same version, with
    /// [`Mode::Reinstall`]).
    Replace { from: Version },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Decision {
    pub name: String,
    pub version: Version,
    pub action: Action,
    /// The candidate chosen; `None` when the installed version stays.
    pub key: Option<usize>,
    /// Asked for, as opposed to needed by another package.
    pub requested: bool,
}

/// The decisions, dependencies first.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Resolution {
    pub decisions: Vec<Decision>,
}

impl Resolution {
    /// The decisions that change something.
    pub fn changes(&self) -> impl Iterator<Item = &Decision> {
        self.decisions.iter().filter(|d| d.action != Action::Keep)
    }
}

/// A requirement, and who has it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Requirement {
    /// `your request`, or `app 2.0.0`, or `tool 1.0.0 (installed)`.
    pub from: String,
    /// `None`: any version.
    pub req: Option<Wanted>,
}

impl fmt::Display for Requirement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.req {
            Some(req) => write!(f, "{} needs {req}", self.from),
            None => write!(f, "{} needs any version", self.from),
        }
    }
}

/// Why no set of versions works.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Failure<E> {
    /// The provider could not tell (an unknown package…).
    Provider(E),
    /// No version of `package` satisfies every requirement on it.
    Conflict {
        package: String,
        requirements: Vec<Requirement>,
        /// The versions that exist, newest first.
        available: Vec<Version>,
        /// It is installed and pinned at this version.
        pinned: Option<Version>,
    },
    /// The packages depend on each other in a circle (the first one repeated last).
    Cycle(Vec<String>),
    /// Nothing was found among the first [`MOST_STEPS`] choices, nor that there is nothing.
    TooLong,
}

/// How many choices are looked at: a thousand packages take a thousand when all goes well.
pub const MOST_STEPS: u32 = 50_000;

impl<E: fmt::Display> fmt::Display for Failure<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Provider(error) => error.fmt(f),
            Failure::Conflict {
                package,
                requirements,
                available,
                pinned,
            } => {
                write!(f, "no version of {package} satisfies every requirement:")?;
                for requirement in requirements {
                    write!(f, "\n  - {requirement}")?;
                }
                if let Some(pinned) = pinned {
                    write!(f, "\n  - it is pinned at {}", written_version(pinned))?;
                }
                let available: Vec<String> = available.iter().map(written_version).collect();
                if available.is_empty() {
                    write!(f, "\n  available: none")
                } else {
                    write!(f, "\n  available: {}", available.join(", "))
                }
            }
            Failure::Cycle(chain) => write!(
                f,
                "these packages depend on each other in a circle: {}",
                chain.join(" → ")
            ),
            Failure::TooLong => write!(
                f,
                "no set of versions was found in {MOST_STEPS} attempts: what these packages need of each other leaves too many to look at. Ask for one of them at a time, or at a version (`name@version`)"
            ),
        }
    }
}

/// A requirement on a package, and the package that has it (to drop it when that
/// package is replaced).
#[derive(Clone, Debug)]
struct Constraint {
    package: String,
    requirement: Requirement,
    owner: Option<String>,
    /// Comes from an installed package as it is now.
    installed: bool,
}

#[derive(Clone, Debug)]
struct Choice {
    version: Version,
    action: Action,
    key: Option<usize>,
    dependencies: Vec<Dependency>,
}

#[derive(Clone, Debug, Default)]
struct State {
    chosen: BTreeMap<String, Choice>,
    constraints: Vec<Constraint>,
    /// The packages that no version of would do as things are, each with the installed ones that
    /// keep it so: it is decided once another version of one of them is.
    waiting: BTreeMap<String, BTreeSet<String>>,
}

impl State {
    fn accepts(&self, package: &str, version: &Version) -> bool {
        self.constraints
            .iter()
            .filter(|c| c.package == package)
            .all(|c| {
                c.requirement
                    .req
                    .as_ref()
                    .is_none_or(|req| req.matches(version))
            })
    }

    fn requirements(&self, package: &str) -> Vec<Requirement> {
        self.constraints
            .iter()
            .filter(|c| c.package == package)
            .map(|c| c.requirement.clone())
            .collect()
    }
}

struct Resolver<'a, P: Provider> {
    provider: &'a P,
    requests: &'a [Request],
    follow_dependencies: bool,
    /// Whether a package may wait for those that hold it to be decided. Only when nothing was
    /// found otherwise: what is found first, and what is said when nothing is, stay the same.
    waits: bool,
    /// How many choices are left to look at.
    left: Cell<u32>,
}

/// Why nothing works from here, and the packages whose choice has a part in it: another
/// choice for any of the others would not help.
struct DeadEnd<E> {
    failure: Box<Failure<E>>,
    because: BTreeSet<String>,
}

impl<E> From<Failure<E>> for DeadEnd<E> {
    fn from(failure: Failure<E>) -> Self {
        DeadEnd {
            failure: Box::new(failure),
            because: BTreeSet::new(),
        }
    }
}

/// Decides what to install for `requests`. With `follow_dependencies` false, only the
/// packages asked for are decided (their dependencies are the caller's business).
pub fn resolve<P: Provider>(
    provider: &P,
    requests: &[Request],
    follow_dependencies: bool,
) -> Result<Resolution, Failure<P::Error>> {
    let mut state = State::default();
    // What the installed packages need holds, unless they are replaced.
    for name in provider.installed_names() {
        if let Some(installed) = provider.installed(&name) {
            for dependency in &installed.dependencies {
                state.constraints.push(Constraint {
                    package: dependency.name.as_str().to_owned(),
                    requirement: Requirement {
                        from: format!("{name} {} (installed)", written_version(&installed.version)),
                        req: dependency.req.clone().map(Wanted::Req),
                    },
                    owner: Some(name.clone()),
                    installed: true,
                });
            }
        }
    }
    let mut pending = VecDeque::new();
    for request in requests {
        state.constraints.push(Constraint {
            package: request.name.clone(),
            requirement: Requirement {
                from: "your request".to_owned(),
                req: request.req.clone(),
            },
            owner: None,
            installed: false,
        });
        if !pending.contains(&request.name) {
            pending.push_back(request.name.clone());
        }
    }
    let mut resolver = Resolver {
        provider,
        requests,
        follow_dependencies,
        waits: false,
        left: Cell::new(MOST_STEPS),
    };
    let solved = resolver.solve(state.clone(), pending.clone());
    let state = match solved.map_err(|dead_end| *dead_end.failure) {
        Err(failure @ Failure::Conflict { .. }) => {
            resolver.waits = true;
            resolver.left.set(MOST_STEPS);
            resolver.solve(state, pending).map_err(|_| failure)?
        }
        solved => solved?,
    };
    resolver.order(&state)
}

impl<P: Provider> Resolver<'_, P> {
    fn mode(&self, name: &str) -> Option<Mode> {
        self.requests
            .iter()
            .find(|r| r.name == name)
            .map(|r| r.mode)
    }

    /// The options for `name`, in the order they are tried.
    fn options(&self, name: &str) -> Result<Vec<Choice>, Failure<P::Error>> {
        let installed = self.provider.installed(name);
        let mut candidates = self.provider.candidates(name).map_err(Failure::Provider)?;
        candidates.sort_by(|a, b| b.version.cmp(&a.version));
        let keep = installed.as_ref().map(|i| Choice {
            version: i.version.clone(),
            action: Action::Keep,
            key: None,
            dependencies: i.dependencies.clone(),
        });
        let fresh = |candidate: Candidate| {
            let action = match &installed {
                Some(i) => Action::Replace {
                    from: i.version.clone(),
                },
                None => Action::Install,
            };
            Choice {
                version: candidate.version,
                action,
                key: Some(candidate.key),
                dependencies: candidate.dependencies,
            }
        };
        if installed.as_ref().is_some_and(|i| i.pinned) {
            // A pinned package stays where it is; reinstalling the same version is
            // allowed.
            let pinned = installed.as_ref().map(|i| i.version.clone());
            let mut options: Vec<Choice> = Vec::new();
            if self.mode(name) == Some(Mode::Reinstall) {
                options.extend(
                    candidates
                        .into_iter()
                        .filter(|c| Some(&c.version) == pinned.as_ref())
                        .map(fresh),
                );
            } else {
                options.extend(keep);
            }
            return Ok(options);
        }
        Ok(match (self.mode(name).unwrap_or(Mode::Install), keep) {
            (Mode::Install, Some(keep)) => {
                let mut options = vec![keep];
                options.extend(candidates.into_iter().map(fresh));
                options
            }
            (Mode::Upgrade, Some(keep)) => {
                let mut options: Vec<Choice> = candidates
                    .into_iter()
                    .filter(|c| c.version > keep.version)
                    .map(fresh)
                    .collect();
                options.push(keep);
                options
            }
            (Mode::Reinstall, Some(_)) | (_, None) => candidates.into_iter().map(fresh).collect(),
        })
    }

    /// The next package to decide: the first one, but after those that are installed, need it
    /// as they are and are to be decided too. What they need goes with the version that they
    /// leave.
    fn next(&self, state: &State, pending: &mut VecDeque<String>) -> Option<String> {
        pending.retain(|name| !state.chosen.contains_key(name));
        let waits = |name: &String| {
            let holders = state.waiting.get(name);
            holders.is_some_and(|all| !all.iter().any(|holder| state.chosen.contains_key(holder)))
        };
        let mut at = pending.iter().position(|name| !waits(name))?;
        let mut seen = BTreeSet::new();
        while seen.insert(at) {
            let name = pending.get(at)?;
            let holds = |other: &String| {
                let mut constraints = state.constraints.iter();
                other != name
                    && constraints.any(|c| {
                        c.installed && c.package == *name && c.owner.as_ref() == Some(other)
                    })
            };
            let first = pending.iter().enumerate();
            let mut first = first
                .filter(|(index, other)| !seen.contains(index) && holds(other) && !waits(other));
            let Some((before, _)) = first.next() else {
                break;
            };
            at = before;
        }
        pending.remove(at)
    }

    /// The installed packages without which a version of `name` would do, as far as what they
    /// need goes: not decided yet, and free to be replaced.
    fn holders(&self, state: &State, name: &str) -> Result<BTreeSet<String>, Failure<P::Error>> {
        let mut holders = BTreeSet::new();
        for option in self.options(name)? {
            let refused = |c: &&Constraint| {
                let req = c.requirement.req.as_ref();
                c.package == name && req.is_some_and(|req| !req.matches(&option.version))
            };
            let mut found = Vec::new();
            for constraint in state.constraints.iter().filter(refused) {
                let owner = constraint.owner.as_ref().filter(|owner| {
                    constraint.installed
                        && *owner != name
                        && !state.chosen.contains_key(*owner)
                        && !(self.provider.installed(owner)).is_some_and(|i| i.pinned)
                });
                found.push(owner.cloned());
            }
            if let Some(all) = found.into_iter().collect::<Option<Vec<String>>>() {
                holders.extend(all);
            }
        }
        Ok(holders)
    }

    fn solve(
        &self,
        state: State,
        mut pending: VecDeque<String>,
    ) -> Result<State, DeadEnd<P::Error>> {
        let Some(name) = self.next(&state, &mut pending) else {
            // Nothing needs those that the first one waits for: they stay as they are.
            let Some(name) = pending.pop_front() else {
                return Ok(state);
            };
            return Err(DeadEnd {
                failure: Box::new(Failure::Conflict {
                    requirements: state.requirements(&name),
                    package: name,
                    available: Vec::new(),
                    pinned: None,
                }),
                because: state.chosen.keys().cloned().collect(),
            });
        };
        // Those that need it, as they were chosen.
        let mut because = BTreeSet::new();
        for constraint in state.constraints.iter().filter(|c| c.package == name) {
            match &constraint.owner {
                Some(owner) if state.chosen.contains_key(owner) => {
                    because.insert(owner.clone());
                }
                // Another choice could have led to replace it.
                Some(owner) if *owner != name => because.extend(state.chosen.keys().cloned()),
                _ => {}
            }
        }
        let options = self.options(&name)?;
        let available: Vec<Version> = options
            .iter()
            .filter(|o| o.key.is_some())
            .map(|o| o.version.clone())
            .collect();
        let pinned = self
            .provider
            .installed(&name)
            .filter(|i| i.pinned)
            .map(|i| i.version);
        let mut first_failure = None;
        for option in options {
            if !state.accepts(&name, &option.version) {
                continue;
            }
            match self.left.get().checked_sub(1) {
                Some(left) => self.left.set(left),
                None => return Err(Failure::TooLong.into()),
            }
            let mut next = state.clone();
            let label = format!("{name} {}", written_version(&option.version));
            if option.action != Action::Keep {
                // Replaced: what the installed version needed no longer matters.
                next.constraints
                    .retain(|c| !(c.installed && c.owner.as_deref() == Some(name.as_str())));
            }
            let mut broken = false;
            let mut queue = pending.clone();
            if self.follow_dependencies || option.action == Action::Keep {
                for dependency in &option.dependencies {
                    let package = dependency.name.as_str().to_owned();
                    if option.action != Action::Keep {
                        next.constraints.push(Constraint {
                            package: package.clone(),
                            requirement: Requirement {
                                from: label.clone(),
                                req: dependency.req.clone().map(Wanted::Req),
                            },
                            owner: Some(name.clone()),
                            installed: false,
                        });
                    }
                    // A version already chosen must accept the new requirement.
                    if let Some(chosen) = next.chosen.get(&package)
                        && !dependency.accepts(&chosen.version)
                    {
                        broken = true;
                        because.insert(package.clone());
                    }
                    if self.follow_dependencies && !queue.contains(&package) {
                        queue.push_back(package);
                    }
                }
            }
            // Dropping the installed version's requirements may not break a choice,
            // but the choices made so far must still hold.
            let refused = next
                .chosen
                .iter()
                .find(|(package, choice)| !next.accepts(package, &choice.version));
            if let Some((package, _)) = refused {
                because.insert(package.clone());
                continue;
            }
            if broken {
                continue;
            }
            next.chosen.insert(name.clone(), option);
            match self.solve(next, queue) {
                Ok(solved) => return Ok(solved),
                Err(dead_end) => {
                    let ends = matches!(*dead_end.failure, Failure::Provider(_) | Failure::TooLong);
                    if ends || !dead_end.because.contains(&name) {
                        return Err(dead_end);
                    }
                    because.extend(dead_end.because);
                    first_failure.get_or_insert(dead_end.failure);
                }
            }
        }
        if self.waits {
            let holders = self.holders(&state, &name)?;
            if !holders.is_empty() {
                let mut next = state.clone();
                next.waiting.insert(name.clone(), holders);
                pending.push_back(name.clone());
                match self.solve(next, pending) {
                    Ok(solved) => return Ok(solved),
                    Err(dead_end) => {
                        if matches!(*dead_end.failure, Failure::Provider(_) | Failure::TooLong) {
                            return Err(dead_end);
                        }
                        because.extend(dead_end.because);
                    }
                }
            }
        }
        because.remove(&name);
        let failure = first_failure.unwrap_or_else(|| {
            Box::new(Failure::Conflict {
                requirements: state.requirements(&name),
                package: name,
                available,
                pinned,
            })
        });
        Err(DeadEnd { failure, because })
    }

    /// The decisions in an order that can be installed, and the cycles refused.
    fn order(&self, state: &State) -> Result<Resolution, Failure<P::Error>> {
        #[derive(Clone, Copy, PartialEq)]
        enum Mark {
            Visiting,
            Done,
        }
        fn visit<E>(
            name: &str,
            state: &State,
            marks: &mut BTreeMap<String, Mark>,
            path: &mut Vec<String>,
            out: &mut Vec<String>,
        ) -> Result<(), Failure<E>> {
            match marks.get(name) {
                Some(Mark::Done) => return Ok(()),
                Some(Mark::Visiting) => {
                    let start = path.iter().position(|p| p == name).unwrap_or(0);
                    let mut chain = path[start..].to_vec();
                    chain.push(name.to_owned());
                    return Err(Failure::Cycle(chain));
                }
                None => {}
            }
            let Some(choice) = state.chosen.get(name) else {
                return Ok(());
            };
            marks.insert(name.to_owned(), Mark::Visiting);
            path.push(name.to_owned());
            // Only what changes needs an order: a kept package is already installed.
            if choice.action != Action::Keep {
                for dependency in &choice.dependencies {
                    visit(dependency.name.as_str(), state, marks, path, out)?;
                }
            }
            path.pop();
            marks.insert(name.to_owned(), Mark::Done);
            out.push(name.to_owned());
            Ok(())
        }

        let mut marks = BTreeMap::new();
        let mut out = Vec::new();
        let mut path = Vec::new();
        let roots: Vec<String> = self
            .requests
            .iter()
            .map(|r| r.name.clone())
            .chain(state.chosen.keys().cloned())
            .collect();
        for root in roots {
            visit(&root, state, &mut marks, &mut path, &mut out)?;
        }
        let decisions = out
            .into_iter()
            .filter_map(|name| {
                let choice = state.chosen.get(&name)?;
                Some(Decision {
                    requested: self.mode(&name).is_some(),
                    version: choice.version.clone(),
                    action: choice.action.clone(),
                    key: choice.key,
                    name,
                })
            })
            .collect();
        Ok(Resolution { decisions })
    }
}

#[cfg(test)]
mod exhaustive;
#[cfg(test)]
mod order;
#[cfg(test)]
mod tests;
