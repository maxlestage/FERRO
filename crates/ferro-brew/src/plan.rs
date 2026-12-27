//! What installing or upgrading packages of Homebrew comes to: which bottles, in
//! which order, and why one cannot be. Nothing is changed nor downloaded here.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::pour::Linking;
use crate::relocate::Recipe;
use crate::runtime::{self, Needs};
use crate::{
    BrewError, BrewFormula, Index, Installed, Lookup, Need, Prefix, Tag, leaving, link, version,
};

/// Where packages are to be installed.
#[derive(Clone, Debug)]
pub struct System<'a> {
    pub prefix: &'a Prefix,
    pub tag: &'a Tag,
    /// What its own libraries lack.
    pub needs: Needs,
    /// `2026-12-23`.
    pub today: &'a str,
    /// Apple's Command Line Tools are here (macOS).
    pub command_line_tools: bool,
    /// Installed packages that must stay as they are, and why: a database the new
    /// version could not read, a program compiled with options.
    pub held: HashMap<String, String>,
}

/// What is asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Installed, or brought to the current version.
    Install,
    /// Installed again, even at the same version.
    Reinstall,
    /// Brought to the current version: only what is installed.
    Upgrade,
}

/// A package to put in place.
#[derive(Clone, PartialEq, Debug)]
pub struct Step {
    pub formula: BrewFormula,
    /// Asked for by the user, now or before.
    pub on_request: bool,
    /// The version it takes over from.
    pub replaces: Option<String>,
    pub linking: Linking,
    /// Other versions of it, linked, which give it their place.
    pub unlink: Vec<String>,
    /// The formula is not the one of the catalog there is now, but one kept for the version
    /// that is installed.
    pub kept: Option<Kept>,
}

/// What a formula kept from an older catalog comes with.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Kept {
    /// When that catalog was made, in seconds since 1970.
    pub made: i64,
    /// The version of Homebrew that made it.
    pub homebrew_version: String,
    /// What the installed package needs, as its receipt says: the catalog there is now
    /// describes another version.
    pub needs: Vec<Need>,
}

impl Kept {
    /// The day of that catalog.
    pub fn day(&self) -> String {
        ferro_model::format_date(self.made)
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Plan {
    /// Dependencies first.
    pub steps: Vec<Step>,
    /// Asked for, and there already: name and version.
    pub already: Vec<(String, String)>,
    /// Those of them that will get nothing newer: a warning says why.
    pub over: Vec<String>,
    /// Already there as dependencies, now asked for by the user.
    pub to_keep: Vec<String>,
    /// Installed packages that Homebrew calls otherwise now: the name they have here,
    /// and theirs in the catalog, under which they go on.
    pub renames: Vec<(String, String)>,
    pub warnings: Vec<String>,
}

impl Plan {
    /// Whether there is nothing to do.
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty() && self.to_keep.is_empty() && self.renames.is_empty()
    }
}

/// Whether Homebrew has a newer version than the one installed. What comes from
/// another place than its catalog (a tap, a file, a development version) is not
/// compared with it.
pub fn is_outdated(installed: &Installed, formula: &BrewFormula) -> bool {
    is_published(installed) && is_behind(installed, &formula.version, formula.version_scheme)
}

/// Whether `version`, of the source it comes from, is newer than the one installed.
pub fn is_behind(installed: &Installed, version: &str, scheme: u32) -> bool {
    match installed.receipt.version_scheme().cmp(&scheme) {
        std::cmp::Ordering::Equal => version::compare(&installed.keg.version, version).is_lt(),
        order => order.is_lt(),
    }
}

/// Whether a program goes on with another version of what it was built with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fit {
    /// Homebrew says that it does: the same [`BrewFormula::compatibility`].
    Same,
    /// The library installed and the new one are not compatible.
    Changed,
    /// The new one is not compatible with the one the program was built with; whether
    /// the one installed is, is not said, or it is not either.
    Behind,
    /// Homebrew says nothing.
    Unsaid,
}

/// Whether `program`, which stays, goes on with `library` once it is that of `formula`.
/// `is`: whether a name its receipt gives is that of the library.
pub fn fit(
    program: &Installed,
    library: Option<&Installed>,
    formula: &BrewFormula,
    is: impl Fn(&str) -> bool,
) -> Fit {
    let noted = program.receipt.compatibility_of(is);
    let here = library.map_or(0, |l| l.receipt.compatibility());
    match (noted.unwrap_or(here), formula.compatibility) {
        (0, _) | (_, 0) => Fit::Unsaid,
        (before, now) if before == now => Fit::Same,
        (_, now) if here == 0 || here == now => Fit::Behind,
        _ => Fit::Changed,
    }
}

/// Whether it is one of Homebrew's own packages, as published: what comes from another tap,
/// or a file, is another one, even under the same name.
pub fn is_published(installed: &Installed) -> bool {
    let head = installed.receipt.is_head() || installed.keg.version.starts_with("HEAD");
    !head && !is_another(installed)
}

/// Whether what the catalog says under its name is about another package. One compiled from
/// its development version is the same package.
pub fn is_another(installed: &Installed) -> bool {
    other_tap(installed).is_some() || installed.receipt.from_file()
}

/// The source of an installed package, when it is another one than Homebrew's own.
pub fn other_tap(installed: &Installed) -> Option<String> {
    let tap = installed.receipt.tap();
    tap.filter(|tap| tap != "homebrew/core")
}

/// Why nothing of Homebrew's catalog takes the place of `installed`, which is not of it.
pub fn why_other(installed: &Installed) -> String {
    match other_tap(installed) {
        Some(tap) => format!("it comes from {tap}, which only Homebrew can install from"),
        None if installed.receipt.from_file() => "it was installed from a file".to_owned(),
        None => "it was compiled from its development version".to_owned(),
    }
}

/// That the catalog has one of the same name says nothing of the one that is installed, which
/// comes from `tap`, or from a file.
pub fn namesake(name: &str, tap: Option<&str>, mode: Mode) -> String {
    let said = format!("The {name} of Homebrew's own catalog is another package");
    let theirs = tap.map_or_else(|| name.to_owned(), |tap| format!("{tap}/{name}"));
    match mode {
        Mode::Install => format!("{said}: to have it, `ferro uninstall {theirs}` first"),
        Mode::Upgrade | Mode::Reinstall => said,
    }
}

/// Why this package cannot be installed here, if it cannot.
pub fn refusal(formula: &BrewFormula, system: &System<'_>) -> Option<BrewError> {
    if formula.is_disabled(system.today)
        && let Some(disabled) = &formula.disabled
    {
        return Some(BrewError::Unavailable {
            name: formula.name.clone(),
            reason: leaving::refused(disabled),
        });
    }
    unfit(formula, system)
}

/// The same, whether Homebrew disabled it or not: for who had it already.
pub fn unfit(formula: &BrewFormula, system: &System<'_>) -> Option<BrewError> {
    let refused = |reason: String| {
        Some(BrewError::Unavailable {
            name: formula.name.clone(),
            reason,
        })
    };
    if formula.incompatible {
        return refused("it is for another system or processor".to_owned());
    }
    if formula.bottle.is_none() {
        return refused(match system.tag.is_intel_mac() {
            // It stopped compiling for them: said, or it would look like one missing package.
            true => "Homebrew publishes no compiled package of it for Intel Macs, for which \
                     it no longer compiles new versions"
                .to_owned(),
            false => "Homebrew publishes no compiled package of it for this system".to_owned(),
        });
    }
    match formula.pour_only_if.as_deref() {
        Some("default_prefix") if !system.prefix.is_default(system.tag) => {
            return refused(format!(
                "its compiled package works only in {}, and the packages of this system are in {}",
                system.tag.default_prefix(),
                system.prefix.root().display()
            ));
        }
        Some("clt_installed") if !system.command_line_tools => {
            return refused(
                "it needs Apple's Command Line Tools: run `xcode-select --install`".to_owned(),
            );
        }
        _ => {}
    }
    if formula.ruby_post_install {
        // Put in place without them, it would look installed and not work.
        return refused(
            "Homebrew finishes it with instructions in Ruby, which FERRO does not run".to_owned(),
        );
    }
    Recipe::new(formula, system.prefix, system.tag).err()
}

/// Puts `here`, which is installed, in place again at the version it has, as it is now:
/// linked or not, asked for or not. That Homebrew has disabled it since does not take it
/// away from who has it.
pub fn again(
    here: &Installed,
    formula: BrewFormula,
    kept: Option<Kept>,
    system: &System<'_>,
) -> Result<Step, BrewError> {
    if let Some(refusal) = unfit(&formula, system) {
        return Err(refusal);
    }
    Ok(Step {
        formula,
        on_request: here.receipt.on_request(),
        replaces: None,
        linking: match here.linked {
            true => Linking::Full,
            false => Linking::OptOnly,
        },
        unlink: Vec::new(),
        kept,
    })
}

/// What to do for `names` to be installed.
pub fn plan(
    index: &Index,
    system: &System<'_>,
    names: &[String],
    mode: Mode,
) -> Result<Plan, BrewError> {
    Planner::new(index, system)?.plan(names, mode)
}

/// What several plans for the same system have in common, read once.
#[derive(Debug)]
pub struct Planner<'a> {
    index: &'a Index,
    system: &'a System<'a>,
    /// By the names of the catalog.
    installed: HashMap<String, Installed>,
    /// The names of the catalog, by those installed packages still have here.
    renamed: HashMap<String, String>,
    /// Every name of the catalog.
    names: Vec<String>,
    /// Those known to have nothing in their way.
    free: RefCell<HashSet<String>>,
}

impl<'a> Planner<'a> {
    pub fn new(index: &'a Index, system: &'a System<'a>) -> Result<Planner<'a>, BrewError> {
        let names = index.names()?;
        let known = |name: &str| names.binary_search_by(|n| n.as_str().cmp(name)).is_ok();
        let mut installed = HashMap::new();
        let mut others = Vec::new();
        for package in system.prefix.all() {
            if known(&package.keg.name) || !is_published(&package) {
                installed.insert(package.keg.name.clone(), package);
            } else {
                others.push(package);
            }
        }
        let mut renamed = HashMap::new();
        for package in others {
            let name = package.keg.name.clone();
            let current = match index.resolve(&name)? {
                // Unless both are here: they are two packages then.
                Lookup::Renamed { formula, .. } if !installed.contains_key(&formula.name) => {
                    renamed.insert(name, formula.name.clone());
                    formula.name
                }
                _ => name,
            };
            installed.insert(current, package);
        }
        Ok(Planner {
            index,
            system,
            installed,
            renamed,
            names,
            free: RefCell::default(),
        })
    }

    /// The name in the catalog of what a receipt calls `name`.
    fn called(&self, name: String) -> String {
        let name = self.system.prefix.current_name(name);
        self.renamed.get(&name).cloned().unwrap_or(name)
    }

    /// What an installed package needs, by the names of the catalog.
    fn needs(&self, package: &Installed) -> Vec<String> {
        let needs = package.receipt.dependencies().into_iter();
        needs.map(|name| self.called(name)).collect()
    }

    /// Why an installed package must stay as it is.
    fn held(&self, package: &Installed) -> Option<&String> {
        self.system.held.get(&package.keg.name)
    }

    /// Whether an error of a plan is that Homebrew has nothing of a package that can be
    /// installed here, rather than a pin or a file in the way.
    pub fn is_impossible(&self, error: &BrewError) -> bool {
        let (BrewError::Unavailable { name, .. } | BrewError::Dependency { name, .. }) = error
        else {
            return false;
        };
        let formula = self.index.get(name).ok().flatten();
        formula.is_some_and(|formula| refusal(&formula, self.system).is_some())
    }

    /// Whether `name` cannot be brought to its current version, because of itself or of
    /// what it needs.
    pub fn is_stuck(&self, name: &str) -> Result<bool, BrewError> {
        let mut free = self.free.borrow_mut();
        let mut seen = HashSet::new();
        let mut waiting = vec![name.to_owned()];
        while let Some(name) = waiting.pop() {
            if free.contains(&name) || !seen.insert(name.clone()) {
                continue;
            }
            let Some(formula) = self.index.get(&name)? else {
                return Ok(true);
            };
            if let Some(here) = self.installed.get(&name)
                && !is_published(here)
            {
                continue;
            }
            let stuck = match self.installed.get(&name) {
                Some(here) if !is_outdated(here, &formula) => false,
                Some(here) if here.pinned.is_some() || self.held(here).is_some() => true,
                _ => refusal(&formula, self.system).is_some(),
            };
            if stuck {
                return Ok(true);
            }
            waiting.extend(formula.dependencies);
        }
        free.extend(seen);
        Ok(false)
    }

    /// The installed package `name`, which can be `homebrew/core/jq`.
    fn there(&self, name: &str) -> Option<&Installed> {
        let name = name.strip_prefix("homebrew/").unwrap_or(name);
        let name = name.strip_prefix("core/").unwrap_or(name);
        self.installed.get(name)
    }

    /// The same, when it is not one of Homebrew's catalog.
    fn other(&self, name: &str) -> Option<&Installed> {
        self.there(name).filter(|here| !is_published(here))
    }

    /// Says of `here`, which was asked for and is not one of Homebrew's catalog, that it
    /// stays as it is.
    fn stays(&self, here: &Installed, mode: Mode, plan: &mut Plan) -> Result<(), BrewError> {
        let name = &here.keg.name;
        let mut why = why_other(here);
        if is_another(here) && self.index.get(name)?.is_some() {
            let tap = other_tap(here);
            why = format!("{why}. {}", namesake(name, tap.as_deref(), mode));
        }
        if mode == Mode::Reinstall {
            return Err(BrewError::Unavailable {
                name: name.clone(),
                reason: why,
            });
        }
        if plan.already.iter().any(|(there, _)| there == name) {
            return Ok(());
        }
        plan.already.push((name.clone(), here.keg.version.clone()));
        plan.warnings.push(format!("{name} stays as it is: {why}"));
        match mode {
            Mode::Upgrade => plan.over.push(name.clone()),
            _ if !here.receipt.on_request() => plan.to_keep.push(name.clone()),
            _ => {}
        }
        Ok(())
    }

    /// What to do for `names` to be installed.
    pub fn plan(&self, names: &[String], mode: Mode) -> Result<Plan, BrewError> {
        let Planner {
            index,
            system,
            installed,
            ..
        } = self;
        if system.needs.glibc && !system.prefix.is_default(system.tag) {
            // The C library Homebrew publishes finds its own files only there.
            return Err(BrewError::Runtime(format!(
                "its C library is older than theirs, which works only in {}: `ferro brew setup` prepares it",
                system.tag.default_prefix()
            )));
        }
        let mut plan = Plan::default();
        let mut asked: Vec<String> = Vec::new();
        let mut others: Vec<&Installed> = Vec::new();
        for name in names {
            if let Some(here) = self.other(name) {
                others.push(here);
                continue;
            }
            let formula = match index.resolve(name)? {
                Lookup::Formula(formula) => formula,
                Lookup::Renamed { formula, former } => {
                    plan.warnings
                        .push(format!("{former} is now called {}", formula.name));
                    formula
                }
                Lookup::Cask(cask) => return Err(BrewError::Cask { name: cask }),
                Lookup::Unknown => {
                    return Err(match self.there(name) {
                        Some(here) => BrewError::Gone {
                            name: here.keg.name.clone(),
                            version: here.keg.version.clone(),
                        },
                        None => BrewError::Missing {
                            name: name.clone(),
                            needed_by: None,
                        },
                    });
                }
            };
            // Asked for by another name of it.
            if let Some(here) = self.other(&formula.name) {
                others.push(here);
                continue;
            }
            if mode == Mode::Upgrade && !installed.contains_key(&formula.name) {
                return Err(BrewError::NotInstalled { name: formula.name });
            }
            if !asked.contains(&formula.name) {
                asked.push(formula.name);
            }
        }

        // To have one that is there already is no failure when it cannot be brought up to
        // date, unless something else needs it to be.
        let mut staying = Vec::new();
        if mode == Mode::Install {
            for name in &asked {
                if let Some(here) = installed.get(name).filter(|here| here.pinned.is_none())
                    && let Some(why) = self.held(here)
                    && let Some(formula) = index.get(name)?
                    && is_outdated(here, &formula)
                {
                    staying.push((name.clone(), here, why));
                }
            }
        }

        // Replacing a library may take away what programs built with the previous one
        // need: those are brought up to date with it.
        let mut wanted = asked.clone();
        wanted.retain(|name| !staying.iter().any(|(stays, ..)| stays == name));
        loop {
            let order = index.closure_but(&wanted, |formula| {
                let here = installed.get(&formula.name);
                here.is_some_and(|here| !is_published(here))
            })?;
            let own: HashSet<String> = order.iter().map(|f| f.name.clone()).collect();
            let order = runtime::implicit(index, &system.needs, order)?;
            let mut chosen = Vec::new();
            for formula in order {
                let here = installed.get(&formula.name);
                let named = asked.contains(&formula.name);
                let again = named && mode == Mode::Reinstall;
                match here {
                    Some(here) if !again && !is_outdated(here, &formula) => {
                        if named {
                            let version = here.keg.version.clone();
                            plan.already.push((formula.name.clone(), version));
                            if mode != Mode::Upgrade && !here.receipt.on_request() {
                                plan.to_keep.push(formula.name.clone());
                            }
                        }
                    }
                    Some(here) if here.pinned.is_some() && here.keg.version != formula.version => {
                        return Err(BrewError::Unavailable {
                            name: formula.name.clone(),
                            reason: format!(
                                "it is pinned at {}, and {} is needed: `ferro unpin {}` releases it",
                                here.keg.version, formula.version, formula.name
                            ),
                        });
                    }
                    Some(here) if self.held(here).is_some() => {
                        let why = self.held(here).map_or("", String::as_str);
                        let reason = if named {
                            format!("it stays as it is: {why}")
                        } else {
                            format!(
                                "{} or a later one is needed, and it stays as it is: {why}",
                                formula.version
                            )
                        };
                        return Err(BrewError::Unavailable {
                            name: formula.name.clone(),
                            reason,
                        });
                    }
                    _ => chosen.push(formula),
                }
            }
            let replaced: HashSet<&str> = chosen
                .iter()
                .filter(|f| {
                    let here = installed.get(&f.name);
                    here.is_some_and(|h| h.keg.version != f.version)
                })
                .map(|f| f.name.as_str())
                .collect();
            let mut more = Vec::new();
            let mut left = Vec::new();
            for (name, package) in installed {
                if wanted.contains(name) || chosen.iter().any(|f| f.name == *name) {
                    continue;
                }
                let needs = self.needs(package);
                let changed: Vec<&BrewFormula> = chosen
                    .iter()
                    .filter(|f| replaced.contains(f.name.as_str()) && needs.contains(&f.name))
                    .collect();
                if changed.is_empty() {
                    continue;
                }
                let follows = match index.get(name)? {
                    Some(formula) if formula.name == *name => {
                        if !is_outdated(package, &formula) && is_published(package) {
                            // The current one, made for what the catalog has now.
                            continue;
                        }
                        is_outdated(package, &formula)
                            && package.pinned.is_none()
                            && !self.is_stuck(name)?
                    }
                    _ => false,
                };
                if follows {
                    more.push(name.clone());
                    continue;
                }
                // It stays, with another version of what it was built with.
                let unsure: Vec<&str> = changed
                    .iter()
                    .filter(|f| {
                        let is = |name: &str| self.called(name.to_owned()) == f.name;
                        fit(package, installed.get(&f.name), f, is) != Fit::Same
                    })
                    .map(|f| f.name.as_str())
                    .collect();
                if !unsure.is_empty() {
                    left.push(format!(
                        "{name} stays at {} and uses {}, which changes: check that it still works",
                        package.keg.version,
                        unsure.join(", ")
                    ));
                }
            }
            if more.is_empty() {
                for here in others {
                    self.stays(here, mode, &mut plan)?;
                }
                for formula in &chosen {
                    for need in &formula.dependencies {
                        if let Some(tap) = installed.get(need).and_then(other_tap) {
                            plan.warnings.push(format!(
                                "{} needs Homebrew's own {need}, and the one that is here comes \
                                 from {tap}: check that it works",
                                formula.name
                            ));
                        }
                    }
                }
                for (name, here, why) in staying {
                    let version = &here.keg.version;
                    plan.already.push((name.clone(), version.clone()));
                    plan.warnings
                        .push(format!("{name} stays at {version}: {why}"));
                    if !here.receipt.on_request() {
                        plan.to_keep.push(name);
                    }
                }
                left.sort();
                plan.warnings.extend(left);
                let implicit = chosen.iter().map(|f| f.name.as_str());
                let implicit: Vec<&str> = implicit.filter(|name| !own.contains(*name)).collect();
                plan.warnings
                    .extend(runtime::announcement(&system.needs, &implicit));
                for formula in chosen {
                    let step = self.step(&asked, mode, formula, &mut plan)?;
                    plan.steps.push(step);
                }
                let mut renames: Vec<_> = self.renamed.iter().collect();
                renames.retain(|(_, now)| {
                    asked.contains(now) || plan.steps.iter().any(|s| s.formula.name == **now)
                });
                renames.sort();
                for (former, now) in renames {
                    let warning = format!("{former} is now called {now}");
                    if !plan.warnings.contains(&warning) {
                        plan.warnings.push(warning);
                    }
                    plan.renames.push((former.clone(), now.clone()));
                }
                return Ok(plan);
            }
            more.sort();
            wanted.extend(more);
            plan.already.clear();
            plan.to_keep.clear();
        }
    }

    fn step(
        &self,
        asked: &[String],
        mode: Mode,
        formula: BrewFormula,
        plan: &mut Plan,
    ) -> Result<Step, BrewError> {
        let Planner {
            index,
            system,
            installed,
            names,
            ..
        } = self;
        if let Some(refusal) = refusal(&formula, system) {
            return Err(if asked.contains(&formula.name) {
                refusal
            } else {
                BrewError::Dependency {
                    name: formula.name.clone(),
                    of: asked.join(", "),
                    reason: refusal.to_string(),
                }
            });
        }
        if let Some(retired) = leaving::formula(index, &formula, system.today) {
            plan.warnings.push(format!(
                "{} is on its way out of Homebrew: {}",
                formula.name,
                retired.tail()
            ));
        }
        let here = installed.get(&formula.name);
        // Upgraded or installed again, a dependency is still one: as with Homebrew.
        let on_request = match here {
            Some(here) if mode != Mode::Install => here.receipt.on_request(),
            Some(here) if here.receipt.on_request() => true,
            _ => asked.contains(&formula.name) && mode != Mode::Upgrade,
        };
        let mut family = Vec::new();
        let mut linking = match here {
            // As it is: someone may have unlinked it.
            Some(here) if here.linked => Linking::Full,
            Some(_) => Linking::OptOnly,
            None if formula.keg_only.is_none() => Linking::Full,
            None => Linking::OptOnly,
        };
        if linking == Linking::Full || (here.is_none() && on_request) {
            let alias = |name: &str| match index.resolve(name) {
                Ok(Lookup::Formula(formula)) => Some(formula.name),
                _ => None,
            };
            family = link::family(&formula.name, names, &alias);
        }
        if here.is_none()
            && link::auto_link(
                &formula.name,
                on_request,
                &family,
                &|name| index.get(name).ok()??.keg_only,
                &|name| installed.contains_key(name),
            )
        {
            linking = Linking::Full;
        }
        let is_linked = |name: &str| installed.get(name).is_some_and(|p| p.linked);
        let mut unlink = Vec::new();
        if linking == Linking::Full {
            for other in family {
                let gives_way = formula.keg_only.is_some()
                    || index.get(&other)?.is_some_and(|f| f.keg_only.is_some());
                if gives_way && is_linked(&other) {
                    unlink.push(other);
                }
            }
            for (other, why) in &formula.conflicts {
                if !is_linked(other) || unlink.contains(other) {
                    continue;
                }
                if asked.contains(&formula.name) && here.is_none() {
                    return Err(BrewError::Unavailable {
                        name: formula.name.clone(),
                        reason: format!(
                            "it conflicts with {other}, which is installed ({why}): remove one of them, or `ferro brew unlink {other}`"
                        ),
                    });
                }
                plan.warnings.push(format!(
                    "{} conflicts with {other} ({why}): its commands are not linked",
                    formula.name
                ));
                linking = Linking::OptOnly;
            }
        }
        Ok(Step {
            on_request,
            replaces: here
                .map(|h| h.keg.version.clone())
                .filter(|v| *v != formula.version),
            linking,
            unlink,
            formula,
            kept: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use ferro_model::{Arch, Os, Platform};
    use ferro_testkit::TempDir;
    use serde_json::json;

    use super::*;
    use crate::{Bottle, Catalog, Keg, Origin, Receipt, Retired};

    struct Machine {
        _dir: TempDir,
        prefix: Prefix,
        tag: Tag,
        index: Index,
        held: HashMap<String, String>,
    }

    fn formula(name: &str, version: &str, needs: &[&str]) -> BrewFormula {
        BrewFormula {
            name: name.into(),
            version: version.into(),
            dependencies: needs.iter().map(|n| (*n).to_owned()).collect(),
            bottle: Some(Bottle {
                sha256: "0".repeat(64),
                cellar: ":any".into(),
                tag: None,
            }),
            ..BrewFormula::default()
        }
    }

    impl Machine {
        fn new(formulas: Vec<BrewFormula>) -> Machine {
            let dir = TempDir::new("brew-plan");
            let tag = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
            let path = dir.path().join("index.db");
            let catalog = Catalog {
                aliases: [("lib".to_owned(), "library".to_owned())].into(),
                renames: [("former".to_owned(), "library".to_owned())].into(),
                formulas,
                ..Catalog::default()
            };
            Index::write(&path, &catalog, &tag).unwrap();
            Machine {
                prefix: Prefix::new(&dir.path().join("prefix")),
                index: Index::open(&path, &tag).unwrap().unwrap(),
                tag,
                held: HashMap::new(),
                _dir: dir,
            }
        }

        fn has(&self, formula: &BrewFormula, on_request: bool) -> Keg {
            let keg = self.prefix.keg(&formula.name, &formula.version);
            std::fs::create_dir_all(&keg.path).unwrap();
            let needs = formula.dependencies.iter();
            let origin = Origin {
                on_request,
                dependencies: needs
                    .map(|name| Need {
                        name: name.clone(),
                        version: "1".to_owned(),
                        direct: true,
                        ..Need::default()
                    })
                    .collect(),
                ..Origin::default()
            };
            Receipt::poured(formula, &origin).write(&keg.path).unwrap();
            let target = Path::new("../Cellar")
                .join(&formula.name)
                .join(&formula.version);
            std::fs::create_dir_all(self.prefix.root().join("opt")).unwrap();
            std::os::unix::fs::symlink(target, self.prefix.opt(&formula.name)).unwrap();
            keg
        }

        fn pin(&self, keg: &Keg) {
            crate::pour::pin(&self.prefix, keg, true).unwrap();
        }

        fn plan(&self, names: &[&str], mode: Mode) -> Result<Plan, BrewError> {
            let system = System {
                prefix: &self.prefix,
                tag: &self.tag,
                needs: Needs::default(),
                today: "2026-12-23",
                command_line_tools: true,
                held: self.held.clone(),
            };
            let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
            plan(&self.index, &system, &names, mode)
        }
    }

    #[test]
    fn what_an_old_system_adds_is_announced() {
        let machine = Machine::new(vec![
            formula("tool", "1", &["library"]),
            formula("library", "1", &[]),
            formula("gcc", "16", &["gmp"]),
            formula("gmp", "6", &[]),
            formula("glibc", "2.39", &[]),
        ]);
        let plan = |name: &str| {
            let system = System {
                prefix: &machine.prefix,
                tag: &machine.tag,
                needs: Needs {
                    glibc: false,
                    gcc: true,
                },
                today: "2026-12-23",
                command_line_tools: true,
                held: HashMap::new(),
            };
            plan(&machine.index, &system, &[name.to_owned()], Mode::Install).unwrap()
        };
        let tool = plan("tool");
        assert_eq!(steps(&tool), ["gmp", "gcc", "library", "tool"]);
        assert_eq!(tool.warnings.len(), 1);
        assert!(tool.warnings[0].contains("gcc will be installed too, with one other package"));
        // Asked for, or there already: nothing to announce.
        assert_eq!(plan("gcc").warnings, [""; 0]);
        machine.has(&formula("gmp", "6", &[]), false);
        machine.has(&formula("gcc", "16", &["gmp"]), false);
        assert_eq!(plan("tool").warnings, [""; 0]);
    }

    use std::path::Path;

    fn steps(plan: &Plan) -> Vec<String> {
        let name = |s: &Step| match &s.replaces {
            Some(old) => format!("{} {old}>{}", s.formula.name, s.formula.version),
            None => s.formula.name.clone(),
        };
        plan.steps.iter().map(name).collect()
    }

    #[test]
    fn what_is_needed_comes_first_and_once() {
        let machine = Machine::new(vec![
            formula("tool", "2", &["library", "data"]),
            formula("library", "2", &["data"]),
            formula("data", "1", &[]),
        ]);
        let plan = machine.plan(&["tool", "lib"], Mode::Install).unwrap();
        assert_eq!(steps(&plan), ["data", "library", "tool"]);
        let asked: Vec<bool> = plan.steps.iter().map(|s| s.on_request).collect();
        assert_eq!(asked, [false, true, true]);

        machine.has(&formula("data", "1", &[]), false);
        machine.has(&formula("library", "1", &["data"]), false);
        let plan = machine.plan(&["tool", "data"], Mode::Install).unwrap();
        assert_eq!(steps(&plan), ["library 1>2", "tool"]);
        assert!(!plan.steps[0].on_request);
        assert_eq!(plan.already, [("data".to_owned(), "1".to_owned())]);
        assert_eq!(plan.to_keep, ["data"]);
        let again = machine.plan(&["data"], Mode::Reinstall).unwrap();
        assert_eq!(steps(&again), ["data"]);
        assert!(!again.steps[0].on_request);

        assert!(matches!(
            machine.plan(&["tool"], Mode::Upgrade),
            Err(BrewError::NotInstalled { .. })
        ));
        assert!(matches!(
            machine.plan(&["nothing"], Mode::Install),
            Err(BrewError::Missing { .. })
        ));
    }

    #[test]
    fn what_only_ruby_can_finish_is_refused_before_anything() {
        let ruby = |name, needs| BrewFormula {
            ruby_post_install: true,
            ..formula(name, "2", needs)
        };
        let machine = Machine::new(vec![
            ruby("data", &[]),
            formula("tool", "2", &["data"]),
            formula("library", "2", &["data"]),
        ]);
        let error = machine.plan(&["data"], Mode::Install).unwrap_err();
        let error = error.to_string();
        assert!(
            error.contains("data cannot be installed") && error.contains("in Ruby"),
            "{error}"
        );
        let error = machine.plan(&["tool"], Mode::Install).unwrap_err();
        assert!(matches!(error, BrewError::Dependency { .. }), "{error}");
        // The one that is here stays, with what needs its new version.
        machine.has(&formula("data", "1", &[]), true);
        machine.has(&formula("library", "1", &["data"]), true);
        for name in ["data", "library"] {
            assert!(machine.plan(&[name], Mode::Upgrade).is_err(), "{name}");
        }
    }

    #[test]
    fn programs_follow_the_library_they_use() {
        let library = |version, compatibility| BrewFormula {
            compatibility,
            ..formula("library", version, &[])
        };
        let machine = Machine::new(vec![
            library("2", 2),
            formula("tool", "2", &["library"]),
            formula("other", "2", &["library"]),
            formula("current", "1", &["library"]),
        ]);
        machine.has(&library("1", 1), true);
        machine.has(&formula("tool", "1", &["library"]), true);
        let other = machine.has(&formula("other", "1", &["library"]), true);
        machine.has(&formula("current", "1", &["library"]), true);
        let plan = machine.plan(&["library"], Mode::Upgrade).unwrap();
        assert_eq!(steps(&plan), ["library 1>2", "other 1>2", "tool 1>2"]);
        assert!(plan.warnings.is_empty());

        // Pinned: it stays, and that is said, since the library changed for real.
        machine.pin(&other);
        let plan = machine.plan(&["library"], Mode::Upgrade).unwrap();
        assert_eq!(steps(&plan), ["library 1>2", "tool 1>2"]);
        assert_eq!(plan.warnings.len(), 1, "{:?}", plan.warnings);
        assert!(plan.warnings[0].starts_with("other stays at 1"));
        let error = machine.plan(&["other"], Mode::Upgrade).unwrap_err();
        assert!(error.to_string().contains("ferro unpin other"), "{error}");
    }

    #[test]
    fn what_a_dependent_needs_does_not_keep_a_library_back() {
        let machine = Machine::new(vec![
            formula("library", "2", &[]),
            formula("engine", "2", &[]),
            formula("tool", "2", &["library", "engine"]),
            BrewFormula {
                bottle: None,
                ..formula("source", "1", &[])
            },
            formula("other", "2", &["library", "source"]),
        ]);
        machine.has(&formula("library", "1", &[]), true);
        let engine = machine.has(&formula("engine", "1", &[]), true);
        machine.has(&formula("tool", "1", &["library", "engine"]), true);
        machine.has(&formula("other", "1", &["library"]), true);
        machine.pin(&engine);
        let plan = machine.plan(&["library"], Mode::Upgrade).unwrap();
        assert_eq!(steps(&plan), ["library 1>2"]);
        assert_eq!(plan.warnings.len(), 2, "{:?}", plan.warnings);
        assert!(plan.warnings[0].starts_with("other stays at 1"));
        assert!(plan.warnings[1].starts_with("tool stays at 1"));
        assert!(machine.plan(&["tool"], Mode::Upgrade).is_err());
    }

    #[test]
    fn a_package_that_changed_its_name_goes_on_under_the_new_one() {
        let machine = Machine::new(vec![
            formula("library", "2", &[]),
            formula("tool", "2", &["library"]),
        ]);
        let former = machine.has(&formula("former", "1", &[]), true);
        machine.has(&formula("tool", "1", &["former"]), true);
        for name in ["former", "library"] {
            let plan = machine.plan(&[name], Mode::Upgrade).unwrap();
            assert_eq!(steps(&plan), ["library 1>2", "tool 1>2"]);
            assert_eq!(plan.renames, [("former".into(), "library".into())]);
            assert_eq!(plan.warnings, ["former is now called library"]);
        }
        machine.pin(&former);
        assert!(machine.plan(&["tool"], Mode::Upgrade).is_err());
        machine.has(&formula("gone", "1", &[]), true);
        let error = machine.plan(&["gone"], Mode::Upgrade).unwrap_err();
        assert!(matches!(error, BrewError::Gone { .. }));
        // Both are here: each has its own name.
        machine.has(&formula("library", "1", &[]), true);
        let plan = machine.plan(&["tool"], Mode::Upgrade).unwrap();
        assert_eq!(steps(&plan), ["library 1>2", "tool 1>2"]);
        assert!(plan.renames.is_empty() && plan.warnings.is_empty());
    }

    #[test]
    fn a_compatible_library_alarms_nobody() {
        let library = |version| BrewFormula {
            compatibility: 3,
            ..formula("library", version, &[])
        };
        let machine = Machine::new(vec![library("2"), formula("tool", "2", &["library"])]);
        machine.has(&library("1"), false);
        let tool = machine.has(&formula("tool", "1", &["library"]), true);
        machine.pin(&tool);
        let plan = machine.plan(&["library"], Mode::Upgrade).unwrap();
        assert_eq!((steps(&plan).len(), plan.warnings.len()), (1, 0));

        // Homebrew says it only in the receipt of what uses the library.
        let origin = |compatibility| Origin {
            on_request: true,
            dependencies: vec![Need {
                name: "library".to_owned(),
                version: "1".to_owned(),
                compatibility,
                ..Need::default()
            }],
            ..Origin::default()
        };
        let old = machine.prefix.keg("library", "1").path;
        let silent = Receipt::poured(&formula("library", "1", &[]), &Origin::default());
        silent.write(&old).unwrap();
        for (built_with, warnings) in [(3, 0), (2, 1)] {
            let receipt = Receipt::poured(&formula("tool", "1", &["library"]), &origin(built_with));
            receipt.write(&tool.path).unwrap();
            let plan = machine.plan(&["library"], Mode::Upgrade).unwrap();
            assert_eq!((steps(&plan).len(), plan.warnings.len()), (1, warnings));
        }
    }

    /// A package of another tap, that has the name of one of Homebrew's.
    fn of_tap(machine: &Machine, name: &str, version: &str) -> Keg {
        let keg = machine.has(&formula(name, version, &[]), true);
        comes_from(&keg, json!({ "tap": "acme/tools", "spec": "stable" }));
        keg
    }

    fn comes_from(keg: &Keg, source: serde_json::Value) {
        let mut receipt = keg.receipt().unwrap_or_default().as_value();
        receipt["source"] = source;
        let file = keg.path.join(crate::receipt::FILE);
        std::fs::write(file, receipt.to_string()).unwrap();
    }

    #[test]
    fn a_package_of_another_tap_does_not_bring_what_its_namesake_needs() {
        let machine = Machine::new(vec![
            formula("library", "2", &["deep"]),
            formula("deep", "1", &[]),
            formula("tool", "2", &["library"]),
        ]);
        let keg = of_tap(&machine, "library", "1");
        let said = "library stays as it is: it comes from acme/tools, which only Homebrew \
                    can install from. The library of Homebrew's own catalog is another package";
        // `lib` is another name Homebrew has for its own.
        for name in [
            "library",
            "homebrew/library",
            "homebrew/core/library",
            "lib",
        ] {
            for mode in [Mode::Install, Mode::Upgrade] {
                let plan = machine.plan(&[name], mode).unwrap();
                assert_eq!(steps(&plan), [""; 0], "{name} {mode:?}");
                assert_eq!(plan.already, [("library".into(), "1".into())]);
                let first = ": to have it, `ferro uninstall acme/tools/library` first";
                let first = if mode == Mode::Install { first } else { "" };
                assert_eq!(plan.warnings, [format!("{said}{first}")]);
            }
            let error = machine.plan(&[name], Mode::Reinstall).unwrap_err();
            assert!(
                error.to_string().contains("comes from acme/tools"),
                "{error}"
            );
        }
        // Asked for twice, it is told once.
        let plan = machine.plan(&["library", "lib"], Mode::Upgrade).unwrap();
        assert_eq!((plan.already.len(), plan.warnings.len()), (1, 1));

        // What needs the one of Homebrew comes without what that one needs.
        let plan = machine.plan(&["tool"], Mode::Install).unwrap();
        assert_eq!(steps(&plan), ["tool"]);
        assert_eq!(
            plan.warnings,
            [
                "tool needs Homebrew's own library, and the one that is here comes from \
              acme/tools: check that it works"
            ]
        );
        // The same for one compiled from its development version, which is the same package.
        comes_from(&keg, json!({ "tap": "homebrew/core", "spec": "head" }));
        let plan = machine.plan(&["library", "tool"], Mode::Install).unwrap();
        assert_eq!(steps(&plan), ["tool"]);
        assert_eq!(
            plan.warnings,
            ["library stays as it is: it was compiled from its development version"]
        );
        // And for a file.
        comes_from(&keg, json!({ "tap": null, "path": "/tmp/library.rb" }));
        let plan = machine.plan(&["library"], Mode::Install).unwrap();
        assert!(
            plan.steps.is_empty() && plan.warnings[0].contains("from a file"),
            "{plan:?}"
        );
    }

    #[test]
    fn a_package_only_another_tap_has_is_no_error() {
        let mut machine = Machine::new(vec![formula("deep", "2", &[])]);
        of_tap(&machine, "vault", "1");
        machine
            .held
            .insert("vault".into(), "from acme/tools".into());
        machine.has(&formula("deep", "1", &[]), true);
        let plan = machine.plan(&["vault", "deep"], Mode::Upgrade).unwrap();
        assert_eq!(steps(&plan), ["deep 1>2"]);
        assert_eq!(
            (plan.over.as_slice(), plan.already.len()),
            (&["vault".to_owned()][..], 1)
        );
        assert_eq!(
            plan.warnings,
            [
                "vault stays as it is: it comes from acme/tools, which only Homebrew can install from"
            ]
        );
    }

    #[test]
    fn a_held_package_is_never_replaced() {
        let mut machine = Machine::new(vec![
            formula("library", "2", &[]),
            formula("database", "2", &["library"]),
            formula("client", "1", &["database"]),
        ]);
        machine.has(&formula("library", "1", &[]), true);
        machine.has(&formula("database", "1", &["library"]), true);
        let why = "its data was made by version 1".to_owned();
        machine.held.insert("database".to_owned(), why);
        for (names, mode) in [
            (&["client"][..], Mode::Install),
            (&["database", "client"], Mode::Install),
            (&["database"], Mode::Upgrade),
            (&["database"], Mode::Reinstall),
        ] {
            let error = machine.plan(names, mode).unwrap_err().to_string();
            assert!(error.contains("its data was made by version 1"), "{error}");
        }
        // It is there: having it is what was asked. What it needs is left alone too.
        let plan = machine.plan(&["database"], Mode::Install).unwrap();
        assert!(plan.is_empty());
        assert_eq!(plan.already, [("database".to_owned(), "1".to_owned())]);
        assert_eq!(
            plan.warnings,
            ["database stays at 1: its data was made by version 1"]
        );
        // Nor because of what it uses.
        let plan = machine.plan(&["library"], Mode::Upgrade).unwrap();
        assert_eq!(steps(&plan), ["library 1>2"]);
        assert!(plan.warnings[0].starts_with("database stays at 1"));
    }

    #[test]
    fn what_cannot_work_here_is_refused() {
        let gone = Retired {
            date: "2026-01-01".into(),
            because: "is not maintained".into(),
            replacement: Some("other".into()),
        };
        let machine = Machine::new(vec![
            BrewFormula {
                disabled: Some(gone.clone()),
                ..formula("old", "1", &[])
            },
            BrewFormula {
                deprecated: Some(gone.clone()),
                disabled: Some(Retired {
                    date: "2999-01-01".into(),
                    ..gone
                }),
                ..formula("aging", "1", &[])
            },
            formula("other", "1", &[]),
            BrewFormula {
                bottle: None,
                ..formula("source", "1", &[])
            },
            BrewFormula {
                pour_only_if: Some("default_prefix".into()),
                ..formula("fixed", "1", &[])
            },
            formula("above", "1", &["fixed"]),
        ]);
        let refused = |name: &str| {
            let error = machine.plan(&[name], Mode::Install).unwrap_err();
            error.to_string()
        };
        assert!(refused("old").contains("use other instead"));
        assert!(refused("source").contains("no compiled package"));
        assert!(refused("fixed").contains("/home/linuxbrew/.linuxbrew"));
        let error = refused("above");
        assert!(
            error.contains("fixed") && error.contains("above"),
            "{error}"
        );
        let plan = machine.plan(&["aging"], Mode::Install).unwrap();
        assert_eq!(
            plan.warnings,
            [
                "aging is on its way out of Homebrew: it is not maintained; it will no longer \
              install from 2999-01-01; other replaces it"
            ]
        );
    }

    #[test]
    fn packages_that_conflict_are_not_linked_together() {
        let machine = Machine::new(vec![
            formula("one", "1", &[]),
            BrewFormula {
                conflicts: vec![("one".into(), "both install `x`".into())],
                ..formula("two", "1", &[])
            },
            formula("three", "1", &["two"]),
        ]);
        let one = machine.has(&formula("one", "1", &[]), true);
        let place = machine.prefix.root().join("var/homebrew/linked");
        std::fs::create_dir_all(&place).unwrap();
        std::os::unix::fs::symlink(&one.path, place.join("one")).unwrap();
        let error = machine.plan(&["two"], Mode::Install).unwrap_err();
        assert!(
            error.to_string().contains("ferro brew unlink one"),
            "{error}"
        );
        let plan = machine.plan(&["three"], Mode::Install).unwrap();
        assert_eq!(plan.steps[0].linking, Linking::OptOnly);
        assert_eq!(plan.steps[1].linking, Linking::Full);
        assert_eq!(plan.warnings.len(), 1);
    }
}
