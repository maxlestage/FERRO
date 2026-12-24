//! What is on its way out: what Homebrew deprecates, disables or no longer publishes, among
//! what is installed. It is read in the catalog that is there, without any network, and only
//! told: nothing is removed, replaced or held back because of it.

use std::collections::BTreeSet;

use ferro_brew::cask::CaskEntry;
use ferro_brew::survey::Cask;
use ferro_brew::{BrewFormula, CaskLookup, Index, Installed, Lookup, leaving};
use ferro_model::{RetiredState, Retirement};

use crate::brew::{made_on, today};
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

/// Whether Homebrew's catalog can say something of what comes from `source`. What comes
/// from another source, or a file, is another package. When nothing says where it comes
/// from, it is taken for Homebrew's, as for an upgrade.
fn is_homebrews(source: Option<&str>, kind: Kind) -> bool {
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
    // When nothing says where it comes from, not to be in the catalog proves nothing.
    let gone = |because: &str, to: Option<String>| -> Result<Option<Retirement>, Error> {
        if source.is_none() {
            return Ok(None);
        }
        let mut gone = gone(because.to_owned(), None);
        if let Some(to) = to {
            let (to, state) = leaving::replacement(index, &to, kind == Kind::Cask, today)?;
            gone.replacement = Some(to);
            gone.replacement_state = state;
        }
        Ok(Some(gone))
    };
    let unknown = "is not in Homebrew's catalog any more";
    let of_formula = |f: &BrewFormula| Ok(leaving::formula(index, f, today)?);
    let of_cask = |c: &CaskEntry| Ok(leaving::cask(index, c, today)?);
    match kind {
        Kind::Package => match index.resolve(name)? {
            // An alias leads to another package.
            Lookup::Formula(f) if f.name != name => Ok(None),
            Lookup::Formula(f) | Lookup::Renamed { formula: f, .. } => of_formula(&f),
            Lookup::Cask(token) => gone(
                "is an application for Homebrew now",
                Some(format!("homebrew/cask/{token}")),
            ),
            Lookup::Unknown => gone(unknown, None),
        },
        Kind::Cask => match index.resolve_cask(name)? {
            CaskLookup::Cask(cask) | CaskLookup::Renamed { cask, .. } => of_cask(&cask),
            CaskLookup::Formula(name) => gone(
                "is a package for Homebrew now",
                Some(format!("homebrew/core/{name}")),
            ),
            CaskLookup::Unknown => gone(unknown, None),
        },
    }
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
        // Installed after the catalog was made, by Homebrew itself: it may only be too new
        // for this one.
        let sure = |retired: &Retirement, time: Option<i64>| {
            retired.state != RetiredState::Gone || time.is_none_or(|t| t <= index.generated_at())
        };
        let mut found = Vec::new();
        for package in &installed {
            let (name, source) = (&package.keg.name, source(package));
            let retired = retirement(index, source.as_deref(), Kind::Package, name, &today)?;
            if let Some(retired) = retired.filter(|r| sure(r, package.receipt.time())) {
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
            let retired = retirement(index, source.as_deref(), Kind::Cask, name, &today)?;
            if let Some(retired) = retired.filter(|r| sure(r, cask.time)) {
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
        if found.is_empty() {
            return Ok(found);
        }
        // What needs them, as `ferro graph` tells it.
        let names = Names::new(&prefix, Some(index), &installed, &casks)?;
        let graph = graph::homebrew(&names, &installed, &[], &casks)?;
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
        found.sort_by(|a, b| (&a.name, a.kind).cmp(&(&b.name, b.kind)));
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
