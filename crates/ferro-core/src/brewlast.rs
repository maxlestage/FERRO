//! What Homebrew last compiled for Intel Macs, and compiles no more: installed only when it is
//! asked for, each time (`--last-intel`). See [`ferro_brew::lastintel`].

use ferro_brew::plan::{self, Mode, Plan};
use ferro_brew::{BrewError, BrewFormula, Index, Installed, Keg};
use serde::Serialize;

use crate::brew::today;
use crate::{BrewInfo, Error, Ferro};

/// An installed package that gets nothing newer: it is the last one compiled for Intel Macs.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct LastIntel {
    pub name: String,
    pub version: String,
    /// The day of the catalog it is of.
    pub day: String,
}

/// What is said of those that are installed: they are never up to date.
pub fn last_intel_told(lasts: &[LastIntel]) -> Option<String> {
    let day = &lasts.first()?.day;
    let names: Vec<&str> = lasts.iter().map(|last| last.name.as_str()).collect();
    let are = match names.len() {
        1 => "1 package is the last one".to_owned(),
        several => format!("{several} packages are the last ones"),
    };
    Some(format!(
        "{are} Homebrew compiled for Intel Macs ({day}), without any corrections since: {}. \
         `ferro audit --vulnerabilities` says what is known against them",
        names.join(", ")
    ))
}

/// Those of a plan that are the last ones compiled for Intel Macs.
pub fn lasts(plan: &Plan) -> Vec<&BrewFormula> {
    let formulas = plan.steps.iter().map(|step| &step.formula);
    formulas.filter(|formula| formula.last.is_some()).collect()
}

impl Ferro {
    /// The day of what Homebrew last compiled for Intel Macs; `None` on any other machine.
    pub fn brew_last_day(&self) -> Result<Option<String>, Error> {
        Ok(self.brew_index()?.last_day())
    }

    /// The same as [`Ferro::brew_plan`], for who asked for what Homebrew last compiled for
    /// Intel Macs, if it has nothing newer that can be installed.
    pub fn brew_plan_last(&self, names: &[String], mode: Mode) -> Result<Plan, Error> {
        self.policy_usable()?;
        let index = self.brew_index()?;
        if index.last().is_none() {
            return Err(BrewError::Refused(
                "`--last-intel` is about what Homebrew last compiled for Intel Macs (macOS 14 to \
                 26): this machine is not one of them, and Homebrew goes on compiling for it"
                    .to_owned(),
            )
            .into());
        }
        let index = index.taking_last(&today());
        let mut plan = match mode {
            Mode::Reinstall => self.brew_plan_again(Ok(index), names)?,
            _ => self.brew_plan_with(&index, names, mode)?,
        };
        let asked = lasts(&plan).into_iter().map(|formula| formula.name.clone());
        let asked: Vec<String> = asked.filter(|name| names.contains(name)).collect();
        plan.warnings.splice(0..0, self.ours_instead(&asked));
        Ok(plan)
    }

    /// What to say to who did not ask for them: that there are last ones of `names`, and how
    /// to have them. Nothing when they could not be installed either.
    pub(crate) fn brew_last_instead(&self, names: &[String], mode: Mode) -> Option<String> {
        let index = self.brew_known().ok()??;
        let day = index.last_day()?;
        let index = index.taking_last(&today());
        let plan = self.brew_plan_with(&index, names, mode).ok()?;
        let lasts = lasts(&plan);
        let asked = |formula: &&&BrewFormula| {
            let steps = &mut plan.steps.iter();
            steps.any(|step| step.formula.name == formula.name && step.on_request)
        };
        let asked: Vec<_> = lasts.iter().filter(asked).collect();
        let versions = match asked.as_slice() {
            [] => return None,
            [one] => format!(
                "one it compiled for Intel Macs, {} of {day}, is",
                one.version
            ),
            several => {
                let several = several.iter().map(|f| format!("{} {}", f.name, f.version));
                let several: Vec<_> = several.collect();
                format!(
                    "ones it compiled for Intel Macs, {} of {day}, are",
                    several.join(", ")
                )
            }
        };
        let others = match (asked.len(), lasts.len() - asked.len()) {
            (1, 0) => "it gets no corrections any more".to_owned(),
            (_, 0) => "they get no corrections any more".to_owned(),
            (one, others) => format!(
                "neither {} nor the {} {} any more",
                if one == 1 { "it" } else { "they" },
                match others {
                    1 => "other package it needs".to_owned(),
                    others => format!("{others} other packages needed"),
                },
                if others == 1 {
                    "gets corrections"
                } else {
                    "get corrections"
                },
            ),
        };
        let command = match mode {
            Mode::Reinstall => "reinstall",
            _ => "install",
        };
        Some(format!(
            "The last {versions} still there: {others}. To have {} all the same: `ferro brew \
             {command} --last-intel {}`",
            if asked.len() == 1 { "it" } else { "them" },
            names.join(" ")
        ))
    }

    /// What is known of one that Homebrew does not have any more, and compiled for Intel Macs.
    pub(crate) fn brew_last_info(
        &self,
        index: &Index,
        name: &str,
    ) -> Result<Option<BrewInfo>, Error> {
        let Some(formula) = index.last_of(name, &today())? else {
            return Ok(None);
        };
        let names = std::slice::from_ref(&formula.name);
        let closure = index.source_of(&formula).closure(names)?;
        let closure = closure.into_iter().map(|f| f.name);
        let last = formula.last.clone();
        Ok(Some(BrewInfo {
            closure: closure.filter(|name| *name != formula.name).collect(),
            installed: self.brew_place()?.prefix.installed(&formula.name),
            refusal: Some("Homebrew no longer has it".to_owned()),
            retired: None,
            elsewhere: false,
            from: None,
            namesake: false,
            kept: last.clone(),
            last_intel: last.map(|day| (formula.version.clone(), day)),
            formula,
        }))
    }

    /// The installed packages that are the last ones compiled for Intel Macs, of which nothing
    /// newer can be installed.
    pub fn brew_lasts(&self) -> Result<Vec<LastIntel>, Error> {
        match self.brew_known()? {
            Some(index) => self.brew_lasts_of(&index),
            None => Ok(Vec::new()),
        }
    }

    /// Whether an installed version is one of them: as it was installed, or else as the last
    /// catalog has it.
    pub(crate) fn brew_is_last(&self, keg: &Keg) -> bool {
        let kept = self.brew_kept::<BrewFormula>(&keg.name, &keg.version);
        let known = kept.map(|kept| kept.entry).or_else(|| {
            let index = self.brew_known().ok()??;
            index.describes(&keg.name, &keg.version).ok()?
        });
        known.is_some_and(|formula| formula.last.is_some())
    }

    pub(crate) fn brew_lasts_of(&self, index: &Index) -> Result<Vec<LastIntel>, Error> {
        let (Some(day), today) = (index.last_day(), today()) else {
            return Ok(Vec::new());
        };
        let mut lasts = Vec::new();
        for package in self.brew_place()?.prefix.all() {
            if is_last(index, &package, &today)? {
                lasts.push(LastIntel {
                    name: package.keg.name,
                    version: package.keg.version,
                    day: day.clone(),
                });
            }
        }
        Ok(lasts)
    }
}

/// Whether an installed package is one of them. One that was compiled here has a newer one
/// when its formula has.
pub(crate) fn is_last(index: &Index, package: &Installed, today: &str) -> Result<bool, BrewError> {
    let compiled = package.receipt.says("poured_from_bottle") == Some(false);
    if index.last().is_none() || compiled || !plan::is_published(package) {
        return Ok(false);
    }
    let last = index.last_of(&package.keg.name, today)?;
    Ok(last.is_some_and(|last| last.version == package.keg.version))
}
