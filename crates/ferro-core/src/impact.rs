//! What an upgrade changes for the other packages: which use what is upgraded, and
//! whether they follow, go on as they are, or keep it back. Only what the formulas, the
//! receipts and Homebrew's catalog say.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use ferro_brew::plan::{self, Fit, Mode, is_outdated};
use ferro_brew::{BrewFormula, CaskLookup, Index, Installed, Lookup, version};
use ferro_model::{Dependency, parse_version};
use serde::Serialize;

use crate::graph::{self, Graph, reach};
use crate::{Error, Ferro, Outdated, Plan};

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
    /// Nothing says whether it goes on with the new version.
    Unsaid,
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
    /// Those asked for that need it, when it was not asked for itself.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub needed_by: Vec<String>,
    /// Those upgraded it was built with, when that is why it is upgraded too.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub follows: Vec<String>,
    pub users: Vec<User>,
    pub added: Vec<Added>,
    pub removed: Vec<String>,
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
    pub refused_by: Vec<Refusal>,
}

/// What an upgrade changes.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct UpgradeImpact {
    pub changes: Vec<Change>,
    pub held: Vec<Held>,
    /// What else is known of this upgrade.
    pub notes: Vec<String>,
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

    /// What it means, a sentence for each thing.
    pub fn effects(&self) -> Vec<String> {
        let mut said = Vec::new();
        if self.major {
            said.push(format!(
                "its first number changes ({} → {}): read what its authors say of it",
                self.from, self.to
            ));
        }
        if !self.needed_by.is_empty() {
            let needed_by = few(self.needed_by.iter().map(|id| short(id).to_owned()));
            let need = match self.needed_by.len() {
                1 => "needs",
                _ => "need",
            };
            said.push(format!("upgraded because {needed_by} {need} it"));
        }
        if !self.follows.is_empty() {
            let follows = few(self.follows.iter().map(|id| short(id).to_owned()));
            said.push(format!(
                "upgraded because it was built with an earlier {follows}"
            ));
        }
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
                Effect::Unsaid,
                "to check, nothing says whether they go on with the new version",
            ),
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
        write!(f, "{} {} is left aside: ", self.package, self.available)?;
        let refused: Vec<String> = self
            .refused_by
            .iter()
            .map(|by| format!("{} needs {} {}", by.package, self.package, by.requirement))
            .collect();
        match (self.pinned, refused.is_empty()) {
            (true, _) => write!(f, "it is pinned at {}", self.installed)?,
            (_, false) => f.write_str(&refused.join(", "))?,
            _ => f.write_str("the requirements of all the packages do not allow it")?,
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
    /// catalog is the last one downloaded.
    pub fn upgrade_impact(&self, names: &[String]) -> Result<UpgradeImpact, Error> {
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
            impact = self.own_impact(&self.plan_upgrade(&own)?, &own)?;
        }
        let homebrew = graph.packages.iter().any(|p| p.id.starts_with("homebrew/"));
        if !theirs.is_empty() || (names.is_empty() && homebrew) {
            let more = self.homebrew_impact(&graph, &theirs)?;
            impact.changes.extend(more.changes);
            impact.notes.extend(more.notes);
        }
        Ok(impact)
    }

    /// The same for the packages of Homebrew alone, by their names.
    pub fn brew_upgrade_impact(&self, names: &[String]) -> Result<UpgradeImpact, Error> {
        let forced: Vec<String> = names
            .iter()
            .map(|name| format!("homebrew/{}", name.trim_start_matches("homebrew/")))
            .collect();
        let graph = self.graph(&forced)?;
        let ids = forced.iter().map(|name| self.graph_id(&graph, name));
        self.homebrew_impact(&graph, &ids.collect::<Result<Vec<_>, _>>()?)
    }

    /// What a plan of upgrades changes for FERRO's own packages. `asked`: those named;
    /// for the others, why they are part of it is said.
    pub(crate) fn own_impact(&self, plan: &Plan, asked: &[String]) -> Result<UpgradeImpact, Error> {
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

        let mut impact = UpgradeImpact::default();
        for upgrade in &plan.steps {
            let name = upgrade.formula.package.name.as_str();
            let to = upgrade.formula.package.version.clone();
            let Some(from) = upgrade.replaces.clone() else {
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
            // Those that stay and only use it through others see nothing of it.
            let users = users.filter(|u| u.direct || matches!(u.effect, Effect::Upgraded { .. }));
            let users = users.collect();
            let old = before.get(name).into_iter().flatten();
            let old: BTreeSet<&str> = old.map(|d| d.name.as_str()).collect();
            let new = asks.get(name).into_iter().flatten();
            let new: BTreeSet<&str> = new.map(|d| d.name.as_str()).collect();
            let named = asked.is_empty() || asked.iter().any(|n| n == name);
            let old_one = parse_version(&from)?;
            let needs = |user: &&crate::PlanStep| {
                let user = user.formula.package.name.as_str();
                requirement(user, name).is_some_and(|wanted| !wanted.accepts(&old_one))
            };
            impact.changes.push(Change {
                package: name.to_owned(),
                major: is_major(&from, &to),
                revision: false,
                needed_by: match named {
                    true => Vec::new(),
                    false => {
                        let needing = plan.steps.iter().filter(needs);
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
            impact.held.push(Held {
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
    /// packages and the applications of Homebrew.
    fn homebrew_impact(&self, graph: &Graph, ids: &[String]) -> Result<UpgradeImpact, Error> {
        let mut impact = UpgradeImpact::default();
        let Some(index) = self.brew_known()? else {
            impact.notes.push(
                "Homebrew's catalog is not there yet, so what is newer is not known: \
                 `ferro update homebrew` downloads it"
                    .to_owned(),
            );
            return Ok(impact);
        };
        let (mut packages, mut casks) = (Vec::new(), Vec::new());
        for id in ids {
            match id.strip_prefix("homebrew/cask/") {
                Some(token) => casks.push(token.to_owned()),
                None => packages.push(id.trim_start_matches("homebrew/").to_owned()),
            }
        }
        if ids.is_empty() || !packages.is_empty() {
            self.formulas_impact(graph, &index, &packages, &mut impact)?;
        }
        if ids.is_empty() || !casks.is_empty() {
            self.casks_impact(graph, &index, &casks, &mut impact)?;
        }
        Ok(impact)
    }

    fn formulas_impact(
        &self,
        graph: &Graph,
        index: &Index,
        names: &[String],
        impact: &mut UpgradeImpact,
    ) -> Result<(), Error> {
        let plan = self.brew_plan_with(index, names, Mode::Upgrade)?;
        let prefix = self.brew_place()?.prefix;
        let installed: BTreeMap<String, Installed> = prefix
            .all()
            .into_iter()
            .map(|p| (p.keg.name.clone(), p))
            .collect();
        // The names packages have here, by those of the catalog.
        let former: BTreeMap<&str, &str> = plan
            .renames
            .iter()
            .map(|(here, now)| (now.as_str(), here.as_str()))
            .collect();
        let here = |name: &str| former.get(name).copied().unwrap_or(name).to_owned();
        let steps: BTreeMap<String, &plan::Step> = plan
            .steps
            .iter()
            .map(|step| (here(&step.formula.name), step))
            .collect();
        // Those named, by their names in the catalog, and all they need.
        let mut closures = Vec::new();
        for name in names {
            if let Lookup::Formula(f) | Lookup::Renamed { formula: f, .. } = index.resolve(name)? {
                let all = index.closure(std::slice::from_ref(&f.name))?;
                let all: BTreeSet<String> = all.into_iter().map(|f| f.name).collect();
                closures.push((name, f.name, all));
            }
        }
        let (needs, used_by) = (graph.ways(false), graph.ways(true));
        let mut unsure: BTreeSet<String> = BTreeSet::new();
        for (name, step) in &steps {
            // Without it, the step is a package more.
            let Some(package) = installed.get(name) else {
                continue;
            };
            // The same version, when it is only counted otherwise.
            let from = step.replaces.as_ref().unwrap_or(&package.keg.version);
            let formula = &step.formula;
            let id = format!("homebrew/{name}");
            let direct = used_by.get(id.as_str()).cloned().unwrap_or_default();
            let mut users = Vec::new();
            for user in reach(&id, &used_by) {
                let Some(node) = graph.package(user).filter(|p| p.installed && p.id != id) else {
                    continue;
                };
                let follows = steps.get(&node.name).filter(|_| !user.contains("/cask/"));
                let effect = match (follows, installed.get(&node.name)) {
                    (Some(step), _) => Effect::Upgraded {
                        to: step.formula.version.clone(),
                    },
                    // An application names a package, never a version of it.
                    _ if user.contains("/cask/") => Effect::Accepts { requirement: None },
                    (None, Some(program)) => effect(index, program, package, formula)?,
                    (None, None) => continue,
                };
                if matches!(effect, Effect::Unsaid | Effect::Incompatible) {
                    unsure.insert(node.name.clone());
                }
                users.push(User {
                    package: user.to_owned(),
                    version: node.version.clone().unwrap_or_default(),
                    direct: direct.contains(&user),
                    effect,
                });
            }
            let asked = names.is_empty() || closures.iter().any(|(_, now, _)| *now == formula.name);
            let needed_by: Vec<String> = closures
                .iter()
                .filter(|(_, _, all)| !asked && all.contains(&formula.name))
                .map(|(named, ..)| format!("homebrew/{named}"))
                .collect();
            let follows: Vec<String> = match asked || !needed_by.is_empty() {
                true => Vec::new(),
                false => {
                    let mut built_with = reach(&id, &needs);
                    built_with.remove(id.as_str());
                    let changed = |need: &&str| {
                        let need = need.trim_start_matches("homebrew/");
                        steps.contains_key(need) && installed.contains_key(need)
                    };
                    let changed = built_with.into_iter().filter(changed);
                    changed.map(str::to_owned).collect()
                }
            };
            let (added, removed) = needs_changed(index, package, formula)?;
            let (old, new) = (version::split(from), version::split(&formula.version));
            impact.changes.push(Change {
                package: id,
                from: from.clone(),
                to: formula.version.clone(),
                major: is_major(from, &formula.version),
                revision: old.0 == new.0,
                needed_by,
                follows,
                users,
                added: added
                    .into_iter()
                    .map(|name| Added {
                        installed: installed.contains_key(&here(&name)),
                        package: format!("homebrew/{name}"),
                    })
                    .collect(),
                removed: removed
                    .into_iter()
                    .map(|name| format!("homebrew/{name}"))
                    .collect(),
            });
        }
        // What the plan says of those to check is said of each of them above.
        impact.notes.extend(plan.warnings.into_iter().filter(|w| {
            let mut said = unsure.iter().map(|name| format!("{name} stays at "));
            !said.any(|start| w.starts_with(&start))
        }));
        Ok(())
    }

    fn casks_impact(
        &self,
        graph: &Graph,
        index: &Index,
        tokens: &[String],
        impact: &mut UpgradeImpact,
    ) -> Result<(), Error> {
        let used_by = graph.ways(true);
        let there = self.cask_list()?;
        // Named, those that update themselves count too, as for `ferro upgrade`.
        for outdated in self.cask_outdated_in(index, !tokens.is_empty())? {
            let named = tokens.is_empty() || tokens.contains(&outdated.name);
            let entry = match index.resolve_cask(&outdated.name)? {
                CaskLookup::Cask(cask) | CaskLookup::Renamed { cask, .. } => cask,
                _ => continue,
            };
            let Some(cask) = there.iter().find(|c| c.token == outdated.name) else {
                continue;
            };
            if !named {
                continue;
            }
            if outdated.pinned {
                impact.notes.push(format!(
                    "{} is pinned at {}: left alone",
                    outdated.name, outdated.installed
                ));
                continue;
            }
            let id = format!("homebrew/cask/{}", outdated.name);
            let users = used_by.get(id.as_str()).into_iter().flatten();
            let users = users
                .filter_map(|user| graph.package(user))
                .map(|user| User {
                    package: user.id.clone(),
                    version: user.version.clone().unwrap_or_default(),
                    direct: true,
                    effect: Effect::Accepts { requirement: None },
                });
            // Its receipt says what it needs through others too: a package it named
            // may still be there for another reason, so none is said to be gone.
            let needed = |name: &&String| !cask.dependencies.contains(name);
            let added = entry.depends_on.formulas.iter().filter(needed);
            let added = added
                .map(|name| format!("homebrew/{name}"))
                .map(|id| Added {
                    installed: graph.package(&id).is_some_and(|p| p.installed),
                    package: id,
                });
            impact.changes.push(Change {
                major: is_major(&outdated.installed, &outdated.available),
                users: users.collect(),
                added: added.collect(),
                package: id,
                from: outdated.installed,
                to: outdated.available,
                ..Change::default()
            });
        }
        Ok(())
    }
}

/// What becomes of `program`, which stays, when `library` becomes that of `formula`.
fn effect(
    index: &Index,
    program: &Installed,
    library: &Installed,
    formula: &BrewFormula,
) -> Result<Effect, Error> {
    if let Some(published) = index.get(&program.keg.name)?
        && !plan::is_elsewhere(program)
        && !is_outdated(program, &published)
    {
        return Ok(Effect::Current);
    }
    Ok(match plan::fit(program, Some(library), formula) {
        Fit::Same => Effect::Compatible,
        Fit::Changed => Effect::Incompatible,
        Fit::Unsaid => Effect::Unsaid,
    })
}

/// What the new version needs and the installed one did not, then the reverse; nothing
/// when its receipt does not say what it needs itself.
fn needs_changed(
    index: &Index,
    package: &Installed,
    formula: &BrewFormula,
) -> Result<(Vec<String>, Vec<String>), Error> {
    if !package.receipt.tells_direct() {
        return Ok((Vec::new(), Vec::new()));
    }
    // By the names of today.
    let mut old = BTreeSet::new();
    for name in package.receipt.direct_dependencies() {
        old.insert(match index.resolve(&name)? {
            Lookup::Formula(f) | Lookup::Renamed { formula: f, .. } => f.name,
            _ => name,
        });
    }
    let new: BTreeSet<String> = formula.dependencies.iter().cloned().collect();
    Ok((
        new.difference(&old).cloned().collect(),
        old.difference(&new).cloned().collect(),
    ))
}

#[cfg(test)]
mod tests;
