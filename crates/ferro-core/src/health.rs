//! What is on its way out: what Homebrew deprecates, disables or no longer publishes, among
//! what is installed. It is read in the catalog that is there, without any network, and only
//! told: nothing is removed, replaced or held back because of it.

use std::collections::BTreeSet;

use ferro_brew::cask::CaskEntry;
use ferro_brew::halfway;
use ferro_brew::plan::{is_another, is_halfway};
use ferro_brew::survey::Cask;
use ferro_brew::{
    BrewFormula, CaskLookup, Index, Installed, Lookup, Prefix, caskroom, leaving, link,
};
use ferro_model::{ReplacementState, RetiredState, Retirement};

use crate::brew::{made_on, today};
use crate::brewaccess::without_catalog;
use crate::brewlast::{is_last, last_intel_told};
use crate::doctor::{Check, Status};
use crate::graph::{self, Kind, Names};
use crate::{Error, Ferro};

/// An installed package on its way out.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Leaving {
    pub name: String,
    /// Its name in a list: its id (`homebrew/cask/zed`) when another one has the same.
    pub called: String,
    pub version: Option<String>,
    pub kind: Kind,
    pub pinned: bool,
    pub retired: Retirement,
    /// Those that need it directly, as they are called.
    pub needed_by: Vec<String>,
}

/// What its registry, or Homebrew, does not have any more.
pub(crate) fn gone(because: String, replacement: Option<String>) -> Retirement {
    Retirement {
        state: RetiredState::Gone,
        since: None,
        disabled_on: None,
        because,
        replacement,
        replacement_state: None,
    }
}

/// Where a package of Homebrew comes from: its source, or `file`.
pub(crate) fn source(package: &Installed) -> Option<String> {
    match package.receipt.from_file() {
        true => Some("file".to_owned()),
        false => package.receipt.tap(),
    }
}

/// The same for an application.
pub(crate) fn cask_source(cask: &Cask) -> Option<String> {
    match cask.from_file {
        true => Some("file".to_owned()),
        false => cask.tap.clone(),
    }
}

/// The former names that lead to what is installed under another one: Homebrew leaves a link
/// from each to the new one.
fn former(prefix: &Prefix, kind: Kind) -> Vec<(String, String)> {
    let place = match kind {
        Kind::Package => prefix.cellar().to_owned(),
        Kind::Cask => prefix.root().join("Caskroom"),
    };
    let names = std::fs::read_dir(place).into_iter().flatten().flatten();
    let names = names.filter_map(|entry| entry.file_name().into_string().ok());
    let pairs = names.map(|name| match kind {
        Kind::Package => (name.clone(), prefix.current_name(name)),
        Kind::Cask => (name.clone(), caskroom::current_name(prefix, &name)),
    });
    let mut pairs: Vec<_> = pairs.filter(|(name, now)| name != now).collect();
    pairs.sort();
    pairs
}

/// Whether Homebrew's catalog can say something of what comes from `source`. What comes
/// from another source, or a file, is another package. When nothing says where it comes
/// from, it is taken for Homebrew's, as for an upgrade.
pub(crate) fn is_homebrews(source: Option<&str>, kind: Kind) -> bool {
    let ours = match kind {
        Kind::Package => "homebrew/core",
        Kind::Cask => "homebrew/cask",
    };
    source.is_none_or(|source| source == ours)
}

/// What Homebrew's catalog says of the future of a package that comes from `source`.
pub(crate) fn retirement(
    index: &Index,
    source: Option<&str>,
    kind: Kind,
    name: &str,
    today: &str,
) -> Result<Option<Retirement>, Error> {
    if !is_homebrews(source, kind) {
        return Ok(None);
    }
    let unknown = || {
        // When nothing says where it comes from, not to be in the catalog proves nothing. Nor
        // does it when FERRO could not read what the catalog says of it.
        if source.is_none() || index.unread(name, kind == Kind::Cask)? {
            return Ok(None);
        }
        let because = "is not in Homebrew's catalog any more";
        Ok(Some(gone(because.to_owned(), None)))
    };
    let moved = |because: &str, to: &str| {
        let (to, state) = leaving::replacement(index, to, kind == Kind::Cask, today);
        // Homebrew goes on saying where it went after it took that away too.
        if source.is_none() || state == Some(ReplacementState::Missing) {
            return unknown();
        }
        let mut gone = gone(because.to_owned(), Some(to));
        gone.replacement_state = state;
        Ok(Some(gone))
    };
    let of_formula = |f: &BrewFormula| Ok(leaving::formula(index, f, today));
    let of_cask = |c: &CaskEntry| Ok(leaving::cask(index, c, today));
    match kind {
        Kind::Package => match index.resolve(name)? {
            // An alias leads to another package.
            Lookup::Formula(f) if f.name != name => Ok(None),
            Lookup::Formula(f) | Lookup::Renamed { formula: f, .. } => of_formula(&f),
            Lookup::Cask(token) => moved(
                "is an application for Homebrew now",
                &format!("homebrew/cask/{token}"),
            ),
            Lookup::Unknown => unknown(),
        },
        Kind::Cask => match index.resolve_cask(name)? {
            CaskLookup::Cask(cask) | CaskLookup::Renamed { cask, .. } => of_cask(&cask),
            CaskLookup::Formula(name) => moved(
                "is a package for Homebrew now",
                &format!("homebrew/core/{name}"),
            ),
            CaskLookup::Unknown => unknown(),
        },
    }
}

/// Whether `name` only leads to a package that has another one.
fn is_alias(index: &Index, name: &str) -> bool {
    matches!(index.resolve(name), Ok(Lookup::Formula(f)) if f.name != name)
}

fn broken_links(prefix: &Prefix) -> Option<Check> {
    let links = link::broken_links(prefix);
    let mut told: Vec<String> = links
        .iter()
        .take(5)
        .map(|l| l.display().to_string())
        .collect();
    if links.len() > told.len() {
        told.push(format!("and {} more", links.len() - told.len()));
    }
    let detail = format!("links that lead nowhere: {}", told.join(", "));
    let mut check = Check::new("links", Status::Warning, detail);
    check.fix = Some("`ferro brew cleanup` removes them".to_owned());
    (!links.is_empty()).then_some(check)
}

/// Those that an installation that was stopped left halfway.
fn halves(names: &[&str]) -> Option<Check> {
    if names.is_empty() {
        return None;
    }
    let detail = format!(
        "an installation that was stopped left them halfway: {}",
        names.join(", ")
    );
    let mut check = Check::new("halfway", Status::Warning, detail);
    check.fix = Some(format!("`ferro brew reinstall {}`", names.join(" ")));
    Some(check)
}

/// Those that are linked when they are installed, and are not; except where another one, which
/// has the same commands, is linked.
fn not_linked(
    prefix: &Prefix,
    index: Option<&Index>,
    (packages, casks): (&[Installed], &[Cask]),
) -> Result<Vec<Check>, Error> {
    let casks = casks.iter().filter(|cask| cask.halfway);
    let mut half: Vec<&str> = casks.map(|cask| cask.token.as_str()).collect();
    let Some(index) = index else {
        return Ok(halves(&half).into_iter().collect());
    };
    let is_linked = |name: &str| packages.iter().any(|p| p.linked && p.keg.name == name);
    let mut names = Vec::new();
    for package in packages.iter().filter(|p| !p.linked && !is_another(p)) {
        let name = &package.keg.name;
        let Some(formula) = index.get(name)? else {
            continue;
        };
        if is_halfway(prefix, package, &formula) {
            half.push(name.as_str());
        } else if formula.keg_only.is_none()
            && !formula.conflicts.iter().any(|(other, _)| is_linked(other))
        {
            names.push(name.as_str());
        }
    }
    let mut checks: Vec<Check> = halves(&half).into_iter().collect();
    if names.is_empty() {
        return Ok(checks);
    }
    let detail = format!("their commands are not in the prefix: {}", names.join(", "));
    let mut check = Check::new("unlinked", Status::Warning, detail);
    check.fix = Some(format!("`ferro brew link {}`", names.join(" ")));
    checks.push(check);
    Ok(checks)
}

impl Ferro {
    /// The installed packages and applications of Homebrew that are on their way out,
    /// according to the catalog that is there, by name. Nothing of a Homebrew FERRO does not
    /// take care of.
    pub fn on_their_way_out(&self) -> Result<Vec<Leaving>, Error> {
        match self.brew_adopted()? {
            true => match self.brew_known()? {
                Some(index) => self.leaving(&index),
                None => Ok(Vec::new()),
            },
            false => Ok(Vec::new()),
        }
    }

    fn leaving(&self, index: &Index) -> Result<Vec<Leaving>, Error> {
        let prefix = self.brew_place()?.prefix;
        let (installed, casks) = (prefix.all(), Self::casks_in(&prefix));
        let today = today();
        // It says nothing of anything.
        if index.is_void()? {
            return Ok(Vec::new());
        }
        let former = [former(&prefix, Kind::Package), former(&prefix, Kind::Cask)];
        // What cannot be read of one of them does not cost the others.
        let retired = |source: Option<&str>, kind: Kind, name: &str, time: Option<i64>| {
            let told = |name: &str| retirement(index, source, kind, name, &today).ok();
            let retired = told(name)??;
            if retired.state != RetiredState::Gone {
                return Some(retired);
            }
            // Installed after the catalog was made, by Homebrew itself: it may only be too new
            // for this one.
            if time.is_some_and(|t| t > index.generated_at()) {
                return None;
            }
            // Homebrew gave it another name since, and left a link from the former one: the
            // catalog has only that one.
            let mut names = former[usize::from(kind == Kind::Cask)].iter();
            let known = names.find_map(|(former, now)| match now == name {
                // Now an alias of another package, it says nothing of this one.
                true if kind == Kind::Package && is_alias(index, former) => None,
                true => told(former)
                    .filter(|r| r.as_ref().is_none_or(|r| r.state != RetiredState::Gone)),
                false => None,
            });
            known.unwrap_or(Some(retired))
        };
        let mut found = Vec::new();
        for package in &installed {
            let (name, source) = (&package.keg.name, source(package));
            let time = package.receipt.time();
            // The last one compiled for Intel Macs, which is said of it.
            let last = || is_last(index, package, &today).unwrap_or(false);
            if let Some(retired) = retired(source.as_deref(), Kind::Package, name, time)
                && (retired.state != RetiredState::Gone || !last())
            {
                found.push(Leaving {
                    name: name.clone(),
                    called: format!("homebrew/{name}"),
                    version: Some(package.keg.version.clone()),
                    kind: Kind::Package,
                    pinned: package.pinned.is_some(),
                    retired,
                    needed_by: Vec::new(),
                });
            }
        }
        for cask in &casks {
            let (name, source) = (&cask.token, cask_source(cask));
            if let Some(retired) = retired(source.as_deref(), Kind::Cask, name, cask.time) {
                found.push(Leaving {
                    name: name.clone(),
                    called: format!("homebrew/cask/{name}"),
                    version: cask.version.clone(),
                    kind: Kind::Cask,
                    pinned: cask.pinned.is_some(),
                    retired,
                    needed_by: Vec::new(),
                });
            }
        }
        found.sort_by(|a, b| (&a.name, a.kind).cmp(&(&b.name, b.kind)));
        if found.is_empty() {
            return Ok(found);
        }
        // What needs them, as `ferro graph` tells it. That can take more of the catalog than
        // can be read of a damaged one: they are told without it.
        let graph = Names::new(&prefix, Some(index), &installed, &casks)
            .and_then(|names| graph::homebrew(&names, &installed, &[], &casks));
        let Ok(graph) = graph else {
            return Ok(found);
        };
        let own = self.db.all_installed()?;
        let own: BTreeSet<&str> = own.iter().map(|p| p.name.as_str()).collect();
        let called = |id: &str| {
            let Some(package) = graph.package(id) else {
                return id.to_owned();
            };
            let mut same = graph.packages.iter().filter(|p| p.name == package.name);
            match same.nth(1).is_some() || own.contains(package.name.as_str()) {
                true => id.to_owned(),
                false => package.name.clone(),
            }
        };
        let needed_by = graph.ways(true);
        for package in &mut found {
            let users = needed_by.get(package.called.as_str());
            let users = users.into_iter().flatten().map(|id| called(id));
            package.needed_by = users.collect();
            package.called = called(&package.called);
        }
        Ok(found)
    }

    /// The installed packages Homebrew has nothing newer for any more, by name. Those that
    /// have a newer version all the same are left out: upgrading everything says why each of
    /// them stays.
    pub fn over(&self) -> Result<Vec<String>, Error> {
        let mut leaving = self.on_their_way_out()?;
        leaving.retain(|package| package.retired.is_over());
        if leaving.is_empty() {
            return Ok(Vec::new());
        }
        let behind = match self.brew_known()? {
            Some(index) => self.brew_behind(&index, true)?,
            None => Vec::new(),
        };
        leaving.retain(|package| {
            package.kind == Kind::Cask || !behind.iter().any(|b| b.name == package.name)
        });
        Ok(leaving.into_iter().map(|package| package.called).collect())
    }

    /// That Homebrew gives no catalog for this system, an Intel Mac, if so.
    pub(crate) fn check_brew_gone(&self) -> Option<Check> {
        let store = self.brew_store(&self.brew_tag().ok()?);
        if !store.is_gone() || !self.brew_adopted().ok()? {
            return None;
        }
        let told = without_catalog(&store.open().ok()??).ok()?;
        Some(Check::new("homebrew-catalog", Status::Warning, told))
    }

    /// The programs of Homebrew that would not start: a library they load is not here.
    pub(crate) fn check_libraries(&self) -> Option<Check> {
        if !self.brew_adopted().ok()? {
            return None;
        }
        let all = self.brew_linkage(&[]).ok()?;
        let lacking = all.iter().filter_map(|(package, linkage)| {
            let library = linkage.absent().first().map(|l| (*l).to_owned())?;
            Some((package.keg.name.as_str(), library))
        });
        let lacking: Vec<(&str, String)> = lacking.collect();
        if lacking.is_empty() {
            return None;
        }
        let told = lacking
            .iter()
            .map(|(name, library)| format!("{name} ({library})"));
        let told = told.collect::<Vec<_>>().join(", ");
        let names: Vec<&str> = lacking.iter().map(|(name, _)| *name).collect();
        let detail = format!("programs without a library they load may not start: {told}");
        let mut check = Check::new("libraries", Status::Warning, detail);
        // Homebrew put its copy inside the one that was there: that one finds its libraries.
        let prefix = self.brew_place().ok()?.prefix;
        let twice = halfway::halfway(&prefix).into_iter();
        let twice: Vec<String> = twice.filter_map(|one| one.package).collect();
        let is_twice = |name: &&str| twice.iter().any(|twice| twice == name);
        check.fix = Some(match names.iter().all(is_twice) {
            true => "`ferro brew cleanup` removes the copy that Homebrew left halfway".to_owned(),
            false => format!(
                "`ferro brew upgrade`, then `ferro brew reinstall {}` if it is still so",
                names.join(" ")
            ),
        });
        Some(check)
    }

    /// What Homebrew's own doctor looks at among its packages: what they need and is not
    /// here, the links that lead nowhere, and those whose commands are not in the prefix.
    pub(crate) fn check_brew_kegs(&self) -> Vec<Check> {
        let look = || -> Result<Vec<Check>, Error> {
            if !self.brew_adopted()? {
                return Ok(Vec::new());
            }
            let prefix = self.brew_place()?.prefix;
            let index = self.brew_known().ok().flatten();
            let packages = self.brew_list()?;
            let mut checks = Vec::new();
            checks.extend(self.lacking_needs(index.as_ref(), &packages)?);
            checks.extend(broken_links(&prefix));
            checks.extend(self.check_brew_path(&prefix));
            checks.extend(not_linked(
                &prefix,
                index.as_ref(),
                (&packages, &Self::casks_in(&prefix)),
            )?);
            Ok(checks)
        };
        look().unwrap_or_else(|error| {
            let told = format!("the packages of Homebrew cannot be read: {error}");
            vec![Check::new("missing", Status::Warning, told)]
        })
    }

    fn lacking_needs(
        &self,
        index: Option<&Index>,
        packages: &[Installed],
    ) -> Result<Option<Check>, Error> {
        let casks = self.cask_list()?;
        let here: BTreeSet<&str> = (packages.iter().map(|p| p.keg.name.as_str()))
            .chain(casks.iter().map(|cask| cask.token.as_str()))
            .collect();
        let mut needs = Vec::new();
        for package in packages {
            needs.push((&package.keg.name, self.brew_needs_now(index, package)?));
        }
        needs.extend(casks.iter().map(|c| (&c.token, c.dependencies.clone())));
        let (mut told, mut absent) = (Vec::new(), BTreeSet::new());
        for (name, mut needed) in needs {
            needed.retain(|need| !here.contains(need.as_str()));
            if !needed.is_empty() {
                told.push(format!("{name} ({})", needed.join(", ")));
                absent.extend(needed);
            }
        }
        if told.is_empty() {
            return Ok(None);
        }
        let absent: Vec<String> = absent.into_iter().collect();
        let detail = format!("what these need is not installed: {}", told.join(", "));
        let mut check = Check::new("missing", Status::Warning, detail);
        check.fix = Some(format!("`ferro brew install {}`", absent.join(" ")));
        Ok(Some(check))
    }

    /// What gets nothing newer any more, being what was last compiled for Intel Macs.
    pub(crate) fn check_last_intel(&self) -> Option<Check> {
        if !self.brew_adopted().ok()? {
            return None;
        }
        let told = last_intel_told(&self.brew_lasts().ok()?)?;
        Some(Check::new("last-intel", Status::Warning, told))
    }

    /// What is on its way out, if anything. It works all the same: there is nothing for
    /// `--fix`.
    pub(crate) fn check_leaving(&self) -> Option<Check> {
        if !self.brew_adopted().ok()? {
            return None;
        }
        let warning = |detail: String| Some(Check::new("leaving", Status::Warning, detail));
        let Some(index) = self.brew_known().ok()? else {
            let prefix = self.brew_place().ok()?.prefix;
            let packages = prefix.all();
            let packages = packages.iter().map(|p| (source(p), Kind::Package));
            let casks = Self::casks_in(&prefix);
            let mut all = packages.chain(casks.iter().map(|c| (cask_source(c), Kind::Cask)));
            // What comes from elsewhere is not in it.
            return match all.any(|(source, kind)| is_homebrews(source.as_deref(), kind)) {
                true => warning(
                    "what Homebrew retires is not known, its catalog is not here: \
                     `ferro update homebrew` downloads it"
                        .to_owned(),
                ),
                false => None,
            };
        };
        let leaving = self.leaving(&index).ok()?;
        let mut told = Vec::new();
        for (state, what) in [
            (RetiredState::Disabled, "disabled"),
            (RetiredState::Gone, "no longer published"),
            (RetiredState::Deprecated, "deprecated"),
        ] {
            let those = leaving.iter().filter(|p| p.retired.state == state);
            let names: Vec<&str> = those.map(|p| p.called.as_str()).collect();
            if !names.is_empty() {
                told.push(format!("{} ({what})", names.join(", ")));
            }
        }
        if told.is_empty() {
            return None;
        }
        warning(format!(
            "on their way out: {}, says Homebrew's catalog of {}: `ferro outdated` says why and \
             until when",
            told.join(", "),
            made_on(&index)
        ))
    }
}
