//! What is installed here and is not of Homebrew's own catalog: a package or an application
//! of another tap, one that was a file, one compiled from its development version. The
//! catalog can have another one under the same name, which says nothing of this one.

use ferro_brew::plan::{self, Mode};
use ferro_brew::survey::Cask;
use ferro_brew::{
    BrewError, BrewFormula, CaskEntry, Index, Installed, Lookup, brewfile, caskroom, valid_name,
};

use crate::brew::BrewInfo;
use crate::brewcask::{CaskInfo, CaskPlan};
use crate::graph::Kind;
use crate::health::{self, is_homebrews};
use crate::{Error, Ferro};

/// `user/repo/name`, as Homebrew and FERRO call what comes from another tap: the tap, in
/// lower case, and the name.
pub fn full_name(text: &str) -> Option<(String, &str)> {
    // The path of a formula of FERRO's looks the same.
    if text.ends_with(".toml") {
        return None;
    }
    let (tap, name) = text.rsplit_once('/')?;
    let tap = brewfile::tap_name(tap).filter(|_| valid_name(name))?;
    (!matches!(tap.as_str(), "homebrew/core" | "homebrew/cask")).then_some((tap, name))
}

/// The name in `homebrew/jq` and in `homebrew/core/jq`, a package of Homebrew's catalog.
pub(crate) fn of_homebrew(text: &str) -> Option<&str> {
    let name = text.strip_prefix("homebrew/")?;
    let name = name.strip_prefix("core/").unwrap_or(name);
    valid_name(name).then_some(name)
}

/// The same for an application: `homebrew/firefox`, `homebrew/cask/firefox`.
pub(crate) fn cask_of_homebrew(text: &str) -> Option<&str> {
    let token = text.strip_prefix("homebrew/")?;
    let token = token.strip_prefix("cask/").unwrap_or(token);
    valid_name(token).then_some(token)
}

/// Something installed that the lists of new versions say nothing of.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NotCompared {
    pub name: String,
    /// Its source, unless it was a file or is of the development version.
    pub tap: Option<String>,
    pub version: Option<String>,
    pub kind: Kind,
    pub pinned: bool,
    /// Whether Homebrew's catalog, under its name, has another one.
    pub another: bool,
    /// `it comes from acme/tools`.
    pub why: String,
    /// Whether FERRO would have looked at its tap: `why` then says what prevented it.
    pub looked_for: bool,
}

impl NotCompared {
    /// Its name, with its source: `acme/tools/app`.
    pub fn full_name(&self) -> String {
        match &self.tap {
            Some(tap) => format!("{tap}/{}", self.name),
            None => self.name.clone(),
        }
    }

    /// Those of `all` that FERRO did not look for, then the others, each with its reason:
    /// `acme/tools/app, acme/tools/more (acme/tools could not be reached)`.
    pub fn told(all: &[NotCompared]) -> (Option<String>, Option<String>) {
        let is_theirs = |one: &&NotCompared| one.tap.is_some() && !one.looked_for;
        let (theirs, others): (Vec<_>, Vec<_>) = all.iter().partition(is_theirs);
        let theirs: Vec<String> = theirs.into_iter().map(NotCompared::full_name).collect();
        let mut reasons: Vec<(&str, Vec<String>)> = Vec::new();
        for one in others {
            let known = reasons.iter_mut().find(|(why, _)| *why == one.why);
            match known {
                Some((_, names)) => names.push(one.full_name()),
                None => reasons.push((&one.why, vec![one.full_name()])),
            }
        }
        let others = reasons.into_iter();
        let others = others.map(|(why, names)| format!("{} ({why})", names.join(", ")));
        let others: Vec<String> = others.collect();
        let some = |text: String| (!text.is_empty()).then_some(text);
        (some(theirs.join(", ")), some(others.join("; ")))
    }

    pub(crate) fn package(package: Installed) -> NotCompared {
        NotCompared {
            tap: plan::other_tap(&package),
            another: plan::is_another(&package),
            why: plan::why_other(&package),
            pinned: package.pinned.is_some(),
            name: package.keg.name,
            version: Some(package.keg.version),
            kind: Kind::Package,
            looked_for: false,
        }
    }

    pub(crate) fn cask(cask: Cask) -> NotCompared {
        NotCompared {
            another: true,
            why: cask.why_other(),
            tap: cask.other_tap().map(str::to_owned),
            name: cask.token,
            version: cask.version,
            kind: Kind::Cask,
            pinned: cask.pinned.is_some(),
            looked_for: false,
        }
    }
}

impl Ferro {
    /// What the other commands call `text` when it is `user/repo/name`: `name`, or itself for
    /// an application. `None` when it is not of that form; an
    /// error when this one is not installed, for FERRO cannot install it.
    pub fn brew_called(&self, text: &str) -> Result<Option<String>, Error> {
        let Some((tap, _)) = full_name(text) else {
            return Ok(None);
        };
        if let Some(package) = self.brew_installed(text)? {
            return Ok(Some(package.keg.name));
        }
        if let Some(cask) = self.cask_installed(text)? {
            return Ok(Some(format!("{tap}/{}", cask.token)));
        }
        Err(BrewError::NotInstalled {
            name: text.to_owned(),
        }
        .into())
    }

    /// The same for what installs: it keeps its full name, by which it is looked for in its
    /// tap.
    pub fn brew_named(&self, text: &str) -> Result<Option<String>, Error> {
        match full_name(text) {
            Some((tap, name)) => Ok(Some(format!("{tap}/{name}"))),
            None => self.brew_called(text),
        }
    }

    /// Refuses `homebrew/app` and `homebrew/cask/viewer` where only what is installed is meant,
    /// when what has this name here comes from another tap: they are not the names of that one.
    pub fn brew_not_theirs(&self, text: &str) -> Result<(), Error> {
        let Some(name) = text.strip_prefix("homebrew/") else {
            return Ok(());
        };
        let prefix = self.brew_place()?.prefix;
        let cask = |token: &str| {
            let token = caskroom::current_name(&prefix, token);
            caskroom::installed(&prefix, &token)
                .and_then(|here| Some((here.other_tap()?.to_owned(), token)))
        };
        let theirs = match name.split_once('/') {
            Some(("cask", token)) => cask(token),
            _ => {
                let name = name.strip_prefix("core/").unwrap_or(name);
                match prefix.installed(name) {
                    Some(here) => plan::other_tap(&here).map(|tap| (tap, name.to_owned())),
                    None if text.starts_with("homebrew/core/") => None,
                    None => cask(name),
                }
            }
        };
        let Some((tap, name)) = theirs else {
            return Ok(());
        };
        Err(BrewError::Refused(format!(
            "{text} is not installed: the one that is here comes from {tap}, and its name is \
             {tap}/{name}"
        ))
        .into())
    }

    /// The name of a package among those of Homebrew, for what is only about packages.
    pub(crate) fn brew_short(&self, name: &str) -> Result<String, Error> {
        match self.brew_called(name)? {
            Some(called) if called.contains('/') => Err(BrewError::Refused(format!(
                "{name} is an application of Homebrew (a cask), not a package"
            ))
            .into()),
            called => Ok(called.unwrap_or_else(|| name.to_owned())),
        }
    }

    /// What `ferro info` is asked about: `homebrew/jq` is the one of Homebrew's catalog, even
    /// when another `jq` is installed. `name`: what the other commands take it for.
    pub fn brew_meant(&self, text: &str, name: String) -> Result<String, Error> {
        if full_name(text).is_some() {
            return Ok(text.to_owned());
        }
        let theirs = text.starts_with("homebrew/") && valid_name(&name);
        if !theirs || (self.brew_other(&name)?.is_none() && self.cask_other(&name)?.is_none()) {
            return Ok(name);
        }
        // The one of Homebrew can be an application, whatever the one that is here is.
        Ok(match self.brew_index()?.resolve(&name)? {
            Lookup::Cask(token) => format!("homebrew/cask/{token}"),
            Lookup::Unknown if self.cask_has(&name)? => format!("homebrew/cask/{name}"),
            _ => format!("homebrew/core/{name}"),
        })
    }

    /// The package installed under `name`, when Homebrew's catalog is not about it.
    fn brew_other(&self, name: &str) -> Result<Option<Installed>, Error> {
        if name.starts_with("homebrew/") {
            return Ok(None);
        }
        let here = self.brew_installed(name)?;
        Ok(here.filter(|here| !is_homebrews(health::source(here).as_deref(), Kind::Package)))
    }

    /// What is known of a package that is not of Homebrew's catalog: what its receipt says.
    pub(crate) fn brew_other_info(&self, name: &str) -> Result<Option<BrewInfo>, Error> {
        let Some(here) = self.brew_other(name)? else {
            return self.brew_tap_info(name);
        };
        let needed = here.receipt.needed().unwrap_or_default().into_iter();
        let direct = here.receipt.tells_direct();
        let named = needed.filter(|(_, named)| *named || !direct);
        let last = |name: String| name.rsplit('/').next().map(str::to_owned);
        let named = named.filter_map(|(name, _)| last(name)).collect();
        // Only told: without the catalog, the rest is.
        let index = self.brew_known().ok().flatten();
        let found = index.and_then(|index| index.resolve(&here.keg.name).ok());
        // What its formula, kept beside it, says of itself.
        let told = self.brew_tap_told(&here.keg).unwrap_or_default();
        Ok(Some(BrewInfo {
            last_intel: None,
            formula: BrewFormula {
                name: here.keg.name.clone(),
                version: here.keg.version.clone(),
                dependencies: named,
                ..told
            },
            refusal: None,
            closure: self.brew_needs(&here)?,
            retired: None,
            kept: None,
            elsewhere: false,
            from: health::source(&here),
            namesake: matches!(found, Some(Lookup::Formula(f)) if f.name == here.keg.name),
            installed: Some(here),
        }))
    }

    fn cask_other(&self, name: &str) -> Result<Option<Cask>, Error> {
        if name.starts_with("homebrew/cask/") {
            return Ok(None);
        }
        Ok(self
            .cask_installed(name)?
            .filter(|here| !here.is_published()))
    }

    /// The same as [`Ferro::brew_other_info`] for an application.
    pub(crate) fn cask_other_info(&self, name: &str) -> Result<Option<CaskInfo>, Error> {
        let Some(here) = self.cask_other(name)? else {
            return self.brew_tap_cask_info(name);
        };
        let index = self.brew_known().ok().flatten();
        let found = index.and_then(|index| index.cask(&here.token).ok()?);
        let mut cask = CaskEntry {
            token: here.token.clone(),
            version: here.version.clone().unwrap_or_else(|| "?".to_owned()),
            artifacts: here.artifacts.clone(),
            ..CaskEntry::default()
        };
        cask.depends_on.formulas = here.dependencies.clone();
        Ok(Some(CaskInfo {
            cask,
            refusal: None,
            retired: None,
            kept: None,
            elsewhere: false,
            from: health::cask_source(&here),
            namesake: found.is_some(),
            moved_to: self.cask_moved_to(Some(&here)),
            installed: Some(here),
        }))
    }

    /// Says of an application that is asked for, and is not of Homebrew's catalog, that it
    /// stays as it is: another one of this name does not take its place.
    pub(crate) fn cask_stays(
        &self,
        index: Option<&Index>,
        name: &str,
        mode: Mode,
    ) -> Result<Option<CaskPlan>, Error> {
        let here = self.cask_installed(name)?;
        let Some(here) = here.filter(|here| !here.is_published()) else {
            // One of another tap that is not there is not looked for in the catalog.
            return match self.brew_called(name)? {
                Some(_) => Err(BrewError::Refused(format!(
                    "{name} is a package of Homebrew, not an application"
                ))
                .into()),
                None => Ok(None),
            };
        };
        let token = here.token.clone();
        let mut why = here.why_other();
        let namesake = index.map(|index| index.cask(&token)).transpose()?;
        if namesake.flatten().is_some() {
            why = format!("{why}. {}", plan::namesake(&token, here.other_tap(), mode));
        }
        if mode == Mode::Reinstall {
            let (name, reason) = (token, why);
            return Err(BrewError::Unavailable { name, reason }.into());
        }
        Ok(Some(CaskPlan {
            warnings: vec![format!("{token} stays as it is: {why}")],
            over: match mode {
                Mode::Upgrade => vec![token.clone()],
                _ => Vec::new(),
            },
            already: vec![(token, here.version.unwrap_or_default())],
            ..CaskPlan::default()
        }))
    }

    /// What is installed from Homebrew, or by it, and is not compared with a newer version:
    /// the packages, then the applications.
    pub fn brew_not_compared(&self) -> Result<Vec<NotCompared>, Error> {
        let packages = self.brew_place()?.prefix.all().into_iter();
        let packages = packages.filter(|package| !plan::is_published(package));
        let casks = self.cask_list()?.into_iter();
        let casks = casks.filter(|cask| !cask.is_published());
        Ok(packages
            .map(NotCompared::package)
            .chain(casks.map(NotCompared::cask))
            .collect())
    }
}
