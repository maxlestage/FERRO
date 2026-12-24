//! What an upgrade changes for the other packages: which use what is upgraded, and
//! whether they follow, go on as they are, or keep it back. Only what the formulas, the
//! receipts and Homebrew's catalog say.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use ferro_brew::plan::{self, Fit, Mode, is_outdated};
use ferro_brew::survey::Cask;
use ferro_brew::{BrewFormula, Index, Installed, Lookup, version};
use ferro_model::{Dependency, parse_version};
use serde::Serialize;

use crate::graph::{self, Graph, Names, reach};
use crate::plan::unusable;
use crate::{CaskOptions, CaskStep, Error, Ferro, Outdated, Plan};

/// What an upgrade changes for one that uses the package.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case", tag = "effect")]
pub enum Effect {
    /// It is upgraded too.
    Upgraded { to: String },
    /// It accepts the new version (`None`: any version).
    Accepts { requirement: Option<String> },
    /// Homebrew says that it goes on with the new version.
    Compatible,
    /// Homebrew publishes it as it is for the new version.
    Current,
    /// Homebrew no longer calls both versions compatible.
    Incompatible,
    /// It was built with a version Homebrew does not call compatible with the new one.
    Behind,
    /// Nothing says whether it goes on with the new version.
    Unsaid,
    /// It only uses it through others, and asks nothing of it.
    Through,
}

/// An installed package that uses the one upgraded.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct User {
    pub package: String,
    pub version: String,
    /// It names it itself, rather than through another package.
    pub direct: bool,
    #[serde(flatten)]
    pub effect: Effect,
}

/// A package the new version needs and the installed one did not.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Added {
    pub package: String,
    pub installed: bool,
}

/// An installed package that would be upgraded.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Change {
    /// Its id in the graph.
    pub package: String,
    pub from: String,
    pub to: String,
    /// The first number of its version changes.
    pub major: bool,
    /// The same version, built again.
    pub revision: bool,
    /// It was asked for: by its name, or with all that is outdated.
    pub asked: bool,
    /// Those upgraded or installed that need it, when it was not asked for itself.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub needed_by: Vec<String>,
    /// Those upgraded it was built with, when that is why it is upgraded too.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub follows: Vec<String>,
    pub users: Vec<User>,
    pub added: Vec<Added>,
    pub removed: Vec<String>,
}

/// A package that is not there, and is installed with the others.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Arrival {
    pub package: String,
    pub version: String,
    /// Those upgraded or installed that name it.
    pub needed_by: Vec<String>,
}

/// A package that does not accept a version, and those it accepts.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Refusal {
    pub package: String,
    pub requirement: String,
}

/// A newer version that is left aside.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Held {
    pub package: String,
    pub installed: String,
    pub available: String,
    /// The version it goes to instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taken: Option<String>,
    pub pinned: bool,
    /// Why it cannot be installed here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unusable: Option<String>,
    pub refused_by: Vec<Refusal>,
}

/// What an upgrade changes.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct UpgradeImpact {
    pub changes: Vec<Change>,
    pub installs: Vec<Arrival>,
    pub held: Vec<Held>,
    /// What else is known of this upgrade.
    pub notes: Vec<String>,
    /// Homebrew's catalog is not there: what is newer among its packages is not known.
    pub without_catalog: bool,
}

/// The name in an id: what follows is about packages of one origin.
fn short(id: &str) -> &str {
    let name = id.strip_prefix("homebrew/").unwrap_or(id);
    name.strip_prefix("cask/").unwrap_or(name)
}

/// `a, b, c and 4 more`.
fn few(names: impl ExactSizeIterator<Item = String>) -> String {
    const SHOWN: usize = 6;
    let count = names.len();
    // One left out would take as much room as its name.
    let shown = if count > SHOWN + 1 { SHOWN } else { count };
    let list = names.take(shown).collect::<Vec<_>>().join(", ");
    match count - shown {
        0 => list,
        more => format!("{list} and {more} more"),
    }
}

impl Change {
    /// Whether it changes something for another package, or what is installed.
    pub fn matters(&self) -> bool {
        !(self.users.is_empty() && self.added.is_empty() && self.removed.is_empty())
    }

    /// Why it is upgraded, when it was not asked for.
    pub fn reason(&self) -> Option<String> {
        if !self.needed_by.is_empty() {
            let need = match self.needed_by.len() {
                1 => "needs",
                _ => "need",
            };
            let needed_by = few(self.needed_by.iter().map(|id| short(id).to_owned()));
            return Some(format!("upgraded because {needed_by} {need} it"));
        }
        (!self.follows.is_empty()).then(|| {
            let follows = few(self.follows.iter().map(|id| short(id).to_owned()));
            format!("upgraded because it was built with an earlier {follows}")
        })
    }

    /// What it means, a sentence for each thing.
    pub fn effects(&self) -> Vec<String> {
        let mut said = Vec::new();
        if self.major {
            said.push(format!(
                "its first number changes ({} → {}): read what its authors say of it",
                self.from, self.to
            ));
        }
        said.extend(self.reason());
        let through = self.users.iter().filter(|user| !user.direct).count();
        if !self.users.is_empty() {
            said.push(match (self.users.len(), through) {
                (1, 0) => "used by 1 package".to_owned(),
                (1, _) => "used by 1 package, through others".to_owned(),
                (all, 0) => format!("used by {all} packages"),
                (all, through) => {
                    format!("used by {all} packages, {through} of them through others")
                }
            });
        }
        let mut group = |what: &str, chosen: &dyn Fn(&User) -> Option<String>| {
            let names: Vec<String> = self.users.iter().filter_map(chosen).collect();
            if !names.is_empty() {
                said.push(format!("{what}: {}", few(names.into_iter())));
            }
        };
        group("upgraded with it", &|user| match &user.effect {
            Effect::Upgraded { to } => {
                Some(format!("{} {} → {to}", short(&user.package), user.version))
            }
            _ => None,
        });
        group("accept the new version", &|user| match &user.effect {
            Effect::Accepts { requirement } => Some(match requirement {
                Some(requirement) => format!("{} (needs {requirement})", short(&user.package)),
                None => format!("{} (any version)", short(&user.package)),
            }),
            _ => None,
        });
        for (effect, what) in [
            (
                Effect::Compatible,
                "go on with it, compatible according to Homebrew",
            ),
            (
                Effect::Current,
                "stay as they are, already those Homebrew publishes with it",
            ),
            (
                Effect::Incompatible,
                "to check, Homebrew no longer calls the two versions compatible",
            ),
            (
                Effect::Behind,
                "to check, built with a version Homebrew does not call compatible with the new one",
            ),
            (
                Effect::Unsaid,
                "to check, nothing says whether they go on with the new version",
            ),
            (Effect::Through, "only use it through others"),
        ] {
            group(what, &|user| {
                (user.effect == effect)
                    .then(|| format!("{} {}", short(&user.package), user.version))
            });
        }
        if !self.added.is_empty() {
            let added = self.added.iter().map(|added| match added.installed {
                true => format!("{} (already there)", short(&added.package)),
                false => format!("{} (to install)", short(&added.package)),
            });
            said.push(format!("needs from now on: {}", few(added)));
        }
        if !self.removed.is_empty() {
            let removed = few(self.removed.iter().map(|id| short(id).to_owned()));
            said.push(format!("no longer needs: {removed}"));
        }
        said
    }
}

impl fmt::Display for Held {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} is left aside", self.package, self.available)?;
        let refused: Vec<String> = self
            .refused_by
            .iter()
            .map(|by| format!("{} needs {} {}", by.package, self.package, by.requirement))
            .collect();
        match (&self.unusable, self.pinned) {
            (Some(why), _) => write!(f, ": {why}")?,
            (None, true) => write!(f, ": it is pinned at {}", self.installed)?,
            (None, false) if !refused.is_empty() => write!(f, ": {}", refused.join(", "))?,
            // The resolver chose so; what decided it is not known.
            (None, false) => {}
        }
        match &self.taken {
            Some(taken) => write!(f, "; it goes to {taken}"),
            None => Ok(()),
        }
    }
}

/// Whether the first number of a version changes. A year is a date.
fn is_major(from: &str, to: &str) -> bool {
    let first = |version: &str| {
        let version = version.trim_start_matches('v');
        let end = version.find(|c: char| !c.is_ascii_digit());
        version[..end.unwrap_or(version.len())].parse::<u32>().ok()
    };
    match (first(from), first(to)) {
        (Some(from), Some(to)) => from != to && !(1900..10_000).contains(&from) && to < 10_000,
        _ => false,
    }
}

impl Ferro {
    /// What upgrading `names` (all that is outdated, without any) changes for the
    /// others. Nothing is done, and nothing is asked of the network: Homebrew's
    /// catalog is the last one downloaded. `options`: those `ferro upgrade` would have.
    pub fn upgrade_impact(
        &self,
        names: &[String],
        options: &CaskOptions,
    ) -> Result<UpgradeImpact, Error> {
        let graph = self.graph(names)?;
        let (mut own, mut theirs) = (Vec::new(), Vec::new());
        for name in names {
            let id = self.graph_id(&graph, name)?;
            if graph.package(&id).is_none_or(|p| !p.installed) {
                return Err(Error::Install(
                    ferro_installer::InstallError::NotInstalled { name: name.clone() },
                ));
            }
            match id.strip_prefix("homebrew/") {
                Some(_) => theirs.push(id),
                None => own.push(id),
            }
        }
        let mut impact = UpgradeImpact::default();
        if names.is_empty() || !own.is_empty() {
            impact = self.own_impact(&self.plan_upgrade(&own)?)?;
        }
        let homebrew = graph.packages.iter().any(|p| p.id.starts_with("homebrew/"));
        if !theirs.is_empty() || (names.is_empty() && homebrew) {
            let more = self.homebrew_impact(&graph, &theirs, options)?;
            impact.changes.extend(more.changes);
            impact.installs.extend(more.installs);
            impact.notes.extend(more.notes);
            impact.without_catalog = more.without_catalog;
        }
        Ok(impact)
    }

    /// The same for the packages of Homebrew alone, by their names.
    pub fn brew_upgrade_impact(
        &self,
        names: &[String],
        options: &CaskOptions,
    ) -> Result<UpgradeImpact, Error> {
        let forced: Vec<String> = names
            .iter()
            .map(|name| format!("homebrew/{}", name.trim_start_matches("homebrew/")))
            .collect();
        let graph = self.graph(&forced)?;
        let ids = forced.iter().map(|name| self.graph_id(&graph, name));
        self.homebrew_impact(&graph, &ids.collect::<Result<Vec<_>, _>>()?, options)
    }

    /// What a plan of upgrades changes for FERRO's own packages.
    pub(crate) fn own_impact(&self, plan: &Plan) -> Result<UpgradeImpact, Error> {
        let installed = self.db.all_installed()?;
        let graph = graph::own(&installed);
        let users = graph.ways(true);
        let there = |id: &str| graph.package(id).is_some_and(|p| p.installed);
        let step = |id: &str| plan.steps.iter().find(|s| s.formula.package.name == id);
        let wanted = |step: &crate::PlanStep| -> Vec<Dependency> {
            let all = step.formula.dependencies.packages.iter();
            all.filter_map(|text| Dependency::parse(text).ok())
                .collect()
        };
        // What each asks for, once the plan is carried out.
        let mut asks: BTreeMap<&str, Vec<Dependency>> = BTreeMap::new();
        for package in &installed {
            let now = graph::requirements(package);
            asks.insert(&package.name, now.into_iter().map(|(_, d)| d).collect());
        }
        let before = asks.clone();
        for step in &plan.steps {
            asks.insert(&step.formula.package.name, wanted(step));
        }
        let requirement = |user: &str, name: &str| {
            let all = asks.get(user).into_iter().flatten();
            all.clone().find(|d| d.name.as_str() == name)
        };

        let unwritten = installed.iter().filter(|p| p.formula.is_none());
        let unwritten: BTreeSet<&str> = unwritten.map(|p| p.name.as_str()).collect();

        let withdrawn = plan.withdrawn.iter().map(crate::WithdrawnPackage::line);
        let mut impact = UpgradeImpact {
            notes: withdrawn
                .chain(crate::Unfollowed::lines(&plan.unfollowed))
                .collect(),
            ..UpgradeImpact::default()
        };
        for upgrade in &plan.steps {
            let name = upgrade.formula.package.name.as_str();
            let to = upgrade.formula.package.version.clone();
            let naming = plan.steps.iter().filter(|other| {
                let other = other.formula.package.name.as_str();
                other != name && requirement(other, name).is_some()
            });
            let Some(from) = upgrade.replaces.clone() else {
                impact.installs.push(Arrival {
                    package: name.to_owned(),
                    version: to,
                    needed_by: naming.map(|s| s.formula.package.name.clone()).collect(),
                });
                continue;
            };
            let direct = users.get(name).cloned().unwrap_or_default();
            let mut all = reach(name, &users);
            all.remove(name);
            let users = all.into_iter().filter(|user| there(user)).map(|user| {
                let direct = direct.contains(&user);
                let version = graph.package(user).and_then(|p| p.version.clone());
                let effect = match step(user).filter(|s| s.replaces.is_some()) {
                    Some(step) => Effect::Upgraded {
                        to: step.formula.package.version.clone(),
                    },
                    None if !direct => Effect::Through,
                    // Installed by an old FERRO: what it accepts was not kept.
                    None if unwritten.contains(user) => Effect::Unsaid,
                    None => Effect::Accepts {
                        requirement: requirement(user, name)
                            .and_then(|wanted| wanted.req.as_ref())
                            .map(ToString::to_string),
                    },
                };
                User {
                    package: user.to_owned(),
                    version: version.unwrap_or_default(),
                    direct,
                    effect,
                }
            });
            let users = users.collect();
            let old = before.get(name).into_iter().flatten();
            let old: BTreeSet<&str> = old.map(|d| d.name.as_str()).collect();
            let new = asks.get(name).into_iter().flatten();
            let new: BTreeSet<&str> = new.map(|d| d.name.as_str()).collect();
            let asked = plan.asked.is_empty() || plan.asked.iter().any(|n| n == name);
            let old_one = parse_version(&from)?;
            let needs = |user: &&crate::PlanStep| {
                let user = user.formula.package.name.as_str();
                requirement(user, name).is_some_and(|wanted| !wanted.accepts(&old_one))
            };
            impact.changes.push(Change {
                package: name.to_owned(),
                major: is_major(&from, &to),
                revision: false,
                asked,
                needed_by: match asked {
                    true => Vec::new(),
                    false => {
                        let needing = naming.filter(needs);
                        needing.map(|s| s.formula.package.name.clone()).collect()
                    }
                },
                follows: Vec::new(),
                users,
                added: new
                    .difference(&old)
                    .map(|added| Added {
                        package: (*added).to_owned(),
                        installed: there(added),
                    })
                    .collect(),
                removed: old.difference(&new).map(|n| (*n).to_owned()).collect(),
                from,
                to,
            });
        }
        for outdated in self.outdated()? {
            let Outdated {
                name, available, ..
            } = outdated;
            let taken = step(&name).map(|s| s.formula.package.version.clone());
            let concerned = taken.is_some()
                || plan.up_to_date.contains(&name)
                || plan.left_out.contains_key(&name)
                || plan.held.iter().any(|(held, _)| *held == name);
            if !concerned || taken.as_ref() == Some(&available) {
                continue;
            }
            let newest = parse_version(&available)?;
            let refusing = asks.iter().filter_map(|(user, asks)| {
                let asked = asks.iter().find(|d| d.name.as_str() == name)?;
                (!asked.accepts(&newest)).then(|| Refusal {
                    package: (*user).to_owned(),
                    requirement: asked
                        .req
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_default(),
                })
            });
            let installed = installed.iter().find(|p| p.name == name);
            let found = installed.map(|p| self.newest(p)).transpose()?.flatten();
            let why = |(found, _): (ferro_registry::Found, _)| {
                let formula = &found.formula;
                Ok::<_, Error>(match unusable(formula, self.platform) {
                    None => self.out_of_reach(formula)?.map(|(why, _)| why),
                    why => why,
                })
            };
            impact.held.push(Held {
                unusable: match plan.left_out.get(&name) {
                    Some(why) => Some(why.clone()),
                    None => found.map(why).transpose()?.flatten(),
                },
                refused_by: refusing.collect(),
                package: name,
                installed: outdated.installed,
                available,
                taken,
                pinned: outdated.pinned.is_some(),
            });
        }
        Ok(impact)
    }

    /// What upgrading `ids` (all that is outdated, without any) changes for the
    /// packages and the applications of Homebrew: what the plans of `ferro upgrade` say.
    fn homebrew_impact(
        &self,
        graph: &Graph,
        ids: &[String],
        options: &CaskOptions,
    ) -> Result<UpgradeImpact, Error> {
        let mut impact = UpgradeImpact::default();
        let Some(index) = self.brew_known()? else {
            impact.without_catalog = true;
            impact.notes.push(
                "Homebrew's catalog is not there, or cannot be read, so what is newer is not \
                 known: `ferro update homebrew` downloads it"
                    .to_owned(),
            );
            return Ok(impact);
        };
        let (mut packages, mut tokens) = (Vec::new(), Vec::new());
        for id in ids {
            match id.strip_prefix("homebrew/cask/") {
                Some(token) => tokens.push(token.to_owned()),
                None => packages.push(id.trim_start_matches("homebrew/").to_owned()),
            }
        }
        let prefix = self.brew_place()?.prefix;
        let (installed, casks) = (prefix.all(), self.cask_list()?);
        let names = Names::new(&prefix, Some(&index), &installed, &casks)?;
        let mut plans = Vec::new();
        if ids.is_empty() || !packages.is_empty() {
            plans.push(self.brew_plan_with(&index, &packages, Mode::Upgrade)?);
        }
        let mut vendors = Vec::new();
        if !tokens.is_empty() || (ids.is_empty() && !casks.is_empty()) {
            let plan = self.cask_plan_with(&index, &tokens, Mode::Upgrade, options)?;
            impact.notes = plan.warnings;
            plans.push(plan.packages);
            vendors = plan.steps;
        }
        let mut notes = Vec::new();
        let mut coming = Coming {
            index: &index,
            names,
            graph,
            all: ids.is_empty(),
            asked: ids,
            installed: &installed,
            casks: &casks,
            packages: BTreeMap::new(),
            vendors: BTreeMap::new(),
            closures: Vec::new(),
        };
        for plan in plans {
            for step in plan.steps {
                let id = coming.names.package(&step.formula.name)?;
                coming.packages.entry(id).or_insert(step.formula);
            }
            notes.extend(plan.warnings);
        }
        for step in vendors {
            let id = coming.names.cask(&step.cask.token)?;
            coming.vendors.insert(id, step);
        }
        coming.close()?;
        coming.packages(&mut impact)?;
        coming.vendors(&mut impact)?;
        // What a plan says of a package to check is said of it above.
        let checked = |user: &&User| {
            matches!(
                user.effect,
                Effect::Unsaid | Effect::Incompatible | Effect::Behind
            )
        };
        let users = impact.changes.iter().flat_map(|c| &c.users);
        let checked: BTreeSet<String> = users.filter(checked).map(|u| u.package.clone()).collect();
        for note in notes {
            let of = note
                .split_once(" stays at ")
                .filter(|(_, why)| why.contains("which changes"));
            let said = match of {
                Some((name, _)) => checked.contains(&coming.names.package(name)?),
                None => impact.notes.contains(&note),
            };
            if !said {
                impact.notes.push(note);
            }
        }
        Ok(impact)
    }
}

/// Why a package is part of an upgrade.
#[derive(Default)]
enum Reason {
    #[default]
    Asked,
    Needed(Vec<String>),
    Follows(Vec<String>),
}

/// What the plans of an upgrade put in place, by the ids it has in the graph.
struct Coming<'a> {
    index: &'a Index,
    names: Names<'a>,
    graph: &'a Graph,
    all: bool,
    asked: &'a [String],
    installed: &'a [Installed],
    casks: &'a [Cask],
    packages: BTreeMap<String, BrewFormula>,
    vendors: BTreeMap<String, CaskStep>,
    /// What those asked for need, all the way down.
    closures: Vec<(String, BTreeSet<String>)>,
}

impl Coming<'_> {
    fn installed(&self, id: &str) -> Option<&Installed> {
        let name = id.strip_prefix("homebrew/")?;
        self.installed.iter().find(|p| p.keg.name == name)
    }

    fn cask(&self, id: &str) -> Option<&Cask> {
        let token = id.strip_prefix("homebrew/cask/")?;
        self.casks.iter().find(|c| c.token == token)
    }

    fn is_asked(&self, id: &str) -> bool {
        self.all || self.asked.iter().any(|asked| asked == id)
    }

    /// All that the packages `names` of the catalog need, themselves included.
    fn closure(&self, names: &[String]) -> Result<BTreeSet<String>, Error> {
        let mut known = Vec::new();
        for name in names {
            if let Lookup::Formula(f) | Lookup::Renamed { formula: f, .. } =
                self.index.resolve(name)?
            {
                known.push(f.name);
            }
        }
        let all = self.index.closure(&known)?.into_iter();
        all.map(|f| self.names.package(&f.name)).collect()
    }

    fn close(&mut self) -> Result<(), Error> {
        for (id, formula) in &self.packages {
            if !self.all && self.is_asked(id) {
                let closure = self.closure(std::slice::from_ref(&formula.name))?;
                self.closures.push((id.clone(), closure));
            }
        }
        // One that is up to date can need another that is not.
        for id in self.asked {
            let Some(package) = self.installed(id) else {
                continue;
            };
            if !self.packages.contains_key(id) {
                let closure = self.closure(std::slice::from_ref(&package.keg.name))?;
                self.closures.push((id.clone(), closure));
            }
        }
        for (id, step) in &self.vendors {
            let closure = self.closure(&step.cask.depends_on.formulas)?;
            self.closures.push((id.clone(), closure));
        }
        Ok(())
    }

    /// Why each package that was not asked for is upgraded: those that need it, or else
    /// those it was built with. Only what comes from those asked for is a reason.
    fn reasons(&self) -> Result<BTreeMap<&str, Reason>, Error> {
        let mut reasons: BTreeMap<&str, Reason> = BTreeMap::new();
        let mut left: Vec<(&str, &Installed)> = Vec::new();
        for id in self.packages.keys() {
            let Some(package) = self.installed(id) else {
                continue;
            };
            let asking = self.closures.iter();
            let asking = asking.filter(|(by, all)| by != id && all.contains(id));
            let needed_by: Vec<String> = asking.map(|(by, _)| by.clone()).collect();
            if self.is_asked(id) {
                reasons.insert(id, Reason::default());
            } else if needed_by.is_empty() {
                left.push((id, package));
            } else {
                reasons.insert(id, Reason::Needed(needed_by));
            }
        }
        // One that follows leads to others in turn.
        while !left.is_empty() {
            let known = reasons.len();
            let mut following = Vec::new();
            for &(id, package) in &left {
                let mut follows = Vec::new();
                for (need, _) in self.names.needed(package)?.unwrap_or_default() {
                    let changes = self.packages.get(&need).zip(self.installed(&need));
                    if changes.is_some_and(|(new, old)| new.version != old.keg.version)
                        && reasons.contains_key(need.as_str())
                    {
                        follows.push(need);
                    }
                }
                if !follows.is_empty() {
                    follows.sort();
                    follows.dedup();
                    following.push((id, follows));
                }
            }
            for (id, follows) in &following {
                reasons.insert(id, Reason::Follows(follows.clone()));
            }
            for (by, _) in &following {
                let Some(formula) = self.packages.get(*by) else {
                    continue;
                };
                let closure = self.closure(std::slice::from_ref(&formula.name))?;
                for &(id, _) in left.iter().filter(|(id, _)| closure.contains(*id)) {
                    match reasons.get_mut(id) {
                        None => {
                            reasons.insert(id, Reason::Needed(vec![(*by).to_owned()]));
                        }
                        Some(Reason::Needed(needed_by)) => needed_by.push((*by).to_owned()),
                        Some(_) => {}
                    }
                }
            }
            left.retain(|(id, _)| !reasons.contains_key(id));
            if reasons.len() == known {
                break;
            }
        }
        Ok(reasons)
    }

    /// What becomes of all that uses `id`, once it is upgraded.
    fn users(
        &self,
        id: &str,
        stays: impl Fn(&Installed) -> Result<Effect, Error>,
    ) -> Result<Vec<User>, Error> {
        let used_by = self.graph.ways(true);
        let direct = used_by.get(id).cloned().unwrap_or_default();
        let mut users = Vec::new();
        for user in reach(id, &used_by) {
            let node = self.graph.package(user);
            let Some(node) = node.filter(|p| p.installed && p.id != id) else {
                continue;
            };
            let formula = self.packages.get(user).map(|f| &f.version);
            let version = formula.or_else(|| self.vendors.get(user).map(|s| &s.cask.version));
            let effect = match (version, self.installed(user)) {
                (Some(to), _) => Effect::Upgraded { to: to.clone() },
                (None, Some(program)) => stays(program)?,
                (None, None) if !direct.contains(&user) => Effect::Through,
                // An application names a package, never a version of it.
                (None, None) => Effect::Accepts { requirement: None },
            };
            users.push(User {
                package: user.to_owned(),
                version: node.version.clone().unwrap_or_default(),
                direct: direct.contains(&user),
                effect,
            });
        }
        Ok(users)
    }

    /// What names `id` among what is put in place.
    fn naming(&self, id: &str) -> Result<Vec<String>, Error> {
        let mut naming = Vec::new();
        for (other, formula) in &self.packages {
            for need in &formula.dependencies {
                if self.names.package(need)? == id {
                    naming.push(other.clone());
                }
            }
        }
        for (other, step) in &self.vendors {
            if self
                .names
                .cask_entry(&step.cask)?
                .iter()
                .any(|need| need == id)
            {
                naming.push(other.clone());
            }
        }
        Ok(naming)
    }

    fn added(&self, new: Vec<String>, old: &[(String, bool)]) -> Vec<Added> {
        let mut new: Vec<String> = new
            .into_iter()
            .filter(|id| !old.iter().any(|(had, _)| had == id))
            .collect();
        new.sort();
        new.dedup();
        new.into_iter()
            .map(|id| Added {
                installed: self.names.is_installed(&id),
                package: id,
            })
            .collect()
    }

    fn packages(&self, impact: &mut UpgradeImpact) -> Result<(), Error> {
        let mut reasons = self.reasons()?;
        for (id, formula) in &self.packages {
            let Some(package) = self.installed(id) else {
                impact.installs.push(Arrival {
                    package: id.clone(),
                    version: formula.version.clone(),
                    needed_by: self.naming(id)?,
                });
                continue;
            };
            let from = &package.keg.version;
            let users = self.users(id, |program| self.effect(program, package, formula))?;
            let (needed_by, follows) = match reasons.remove(id.as_str()) {
                Some(Reason::Needed(by)) => (by, Vec::new()),
                Some(Reason::Follows(built_with)) => (Vec::new(), built_with),
                _ => (Vec::new(), Vec::new()),
            };
            // Without its receipt, what it needed is not known.
            let old = self.names.needed(package)?;
            let mut new = Vec::new();
            for need in &formula.dependencies {
                new.push(self.names.package(need)?);
            }
            let mut removed = Vec::new();
            if let Some(old) = old.as_ref().filter(|_| package.receipt.tells_direct()) {
                // Still needed by what it needs, it is no less needed.
                let still = self.closure(std::slice::from_ref(&formula.name))?;
                let gone = old
                    .iter()
                    .filter(|(id, direct)| *direct && !still.contains(id));
                removed.extend(gone.map(|(id, _)| id.clone()));
                removed.sort();
            }
            impact.changes.push(Change {
                package: id.clone(),
                from: from.clone(),
                to: formula.version.clone(),
                major: is_major(from, &formula.version),
                revision: version::split(from).0 == version::split(&formula.version).0,
                asked: self.is_asked(id),
                needed_by,
                follows,
                users,
                added: old.map_or_else(Vec::new, |old| self.added(new, &old)),
                removed,
            });
        }
        Ok(())
    }

    fn vendors(&self, impact: &mut UpgradeImpact) -> Result<(), Error> {
        for (id, step) in &self.vendors {
            let to = step.cask.version.clone();
            let Some(cask) = self.cask(id) else {
                impact.installs.push(Arrival {
                    package: id.clone(),
                    version: to,
                    needed_by: self.naming(id)?,
                });
                continue;
            };
            let from = cask.version.clone().unwrap_or_else(|| "?".to_owned());
            let new = self.names.cask_entry(&step.cask)?;
            let old = self.names.cask_needed(cask)?;
            impact.changes.push(Change {
                package: id.clone(),
                major: is_major(&from, &to),
                asked: self.is_asked(id),
                users: self.users(id, |_| Ok(Effect::Accepts { requirement: None }))?,
                // Its receipt has all it needed, not what it named: nothing is said to
                // be needed no longer.
                added: old.map_or_else(Vec::new, |old| self.added(new, &old)),
                from,
                to,
                ..Change::default()
            });
        }
        Ok(())
    }

    /// What becomes of `program`, which stays, when `library` becomes that of `formula`.
    fn effect(
        &self,
        program: &Installed,
        library: &Installed,
        formula: &BrewFormula,
    ) -> Result<Effect, Error> {
        let name = &program.keg.name;
        if plan::is_published(program) {
            let published = match self.index.resolve(name)? {
                Lookup::Formula(f) if f.name == *name => Some(f),
                Lookup::Renamed { formula, .. } => Some(formula),
                _ => None,
            };
            if published.is_some_and(|published| !is_outdated(program, &published)) {
                return Ok(Effect::Current);
            }
        }
        let id = format!("homebrew/{}", library.keg.name);
        let is = |name: &str| self.names.package(name).is_ok_and(|called| called == id);
        Ok(match plan::fit(program, Some(library), formula, is) {
            Fit::Same => Effect::Compatible,
            Fit::Changed => Effect::Incompatible,
            Fit::Behind => Effect::Behind,
            Fit::Unsaid => Effect::Unsaid,
        })
    }
}

#[cfg(test)]
mod tests;
