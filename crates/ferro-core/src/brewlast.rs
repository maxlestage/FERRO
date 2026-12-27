//! What Homebrew last compiled for Intel Macs, and compiles no more: installed only when it is
//! asked for, each time (`--last-intel`). See [`ferro_brew::lastintel`].

use ferro_brew::plan::{self, Mode, Plan};
use ferro_brew::{BrewError, BrewFormula, Index, Installed, Keg, Lookup, Receipt, Tag, lastintel};
use serde::Serialize;

use crate::brew::today;
use crate::brewaccess::NO_CATALOG;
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
            let why = no_last(&self.brew_tag()?, index.generated_at());
            return Err(BrewError::Refused(why).into());
        }
        let void = index.is_void()?;
        let index = index.taking_last(&today());
        let mut plan = match mode {
            Mode::Reinstall => self.brew_plan_again(Ok(index), names)?,
            _ => self.brew_plan_with(&index, names, mode)?,
        };
        let asked = lasts(&plan).into_iter().map(|formula| formula.name.clone());
        let asked: Vec<String> = asked.filter(|name| names.contains(name)).collect();
        plan.warnings.splice(0..0, self.ours_instead(&asked));
        if void && !asked.is_empty() {
            plan.warnings.push(format!(
                "{NO_CATALOG}: what it may still compile is as of that day too"
            ));
        }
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
        // One that is here because another needs it can be named all the same.
        let named = names.iter().filter_map(|name| match index.resolve(name) {
            Ok(Lookup::Formula(formula) | Lookup::Renamed { formula, .. }) => Some(formula.name),
            _ => None,
        });
        let named: Vec<String> = named.collect();
        let asked = |formula: &&&BrewFormula| named.contains(&formula.name);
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
            refusal: Some(match index.is_void()? {
                true => NO_CATALOG.to_owned(),
                false => "Homebrew no longer has it".to_owned(),
            }),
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
        if keg.receipt().is_some_and(|receipt| is_compiled(&receipt)) {
            return false;
        }
        let index = self.brew_known().ok().flatten();
        let kept = self.brew_kept_formula(index.as_ref(), &keg.name, &keg.version);
        let last = || {
            let last = index.as_ref()?.last_of(&keg.name, &today()).ok()??;
            Some(last.version == keg.version)
        };
        kept.is_some_and(|kept| kept.entry.last.is_some()) || last().unwrap_or_default()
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

/// Why there is nothing of the kind on this machine, whose catalog was made at `made`.
fn no_last(tag: &Tag, made: i64) -> String {
    let day = |made| ferro_model::format_date(made);
    let why = if !tag.is_intel_mac() {
        "this machine is not one of them, and Homebrew goes on compiling for it".to_owned()
    } else if tag.macos() < Some(lastintel::OLDEST) {
        let macos = tag.macos().unwrap_or_default();
        format!("this Mac has macOS {macos}, for which it stopped before")
    } else if made < lastintel::MADE {
        format!(
            "the catalog here is of {}, when it still did. `ferro update homebrew` brings the one \
             of today",
            day(made)
        )
    } else {
        "FERRO could not read here what it had".to_owned()
    };
    format!(
        "`--last-intel` is about what Homebrew last compiled for Intel Macs, on {} (macOS 14 to \
         26): {why}",
        day(lastintel::MADE)
    )
}

/// Whether it was compiled on this machine, as anything can still be.
fn is_compiled(receipt: &Receipt) -> bool {
    receipt.says("poured_from_bottle") == Some(false)
}

/// Whether an installed package is one of them. One that was compiled here has a newer one
/// when its formula has.
pub(crate) fn is_last(index: &Index, package: &Installed, today: &str) -> Result<bool, BrewError> {
    if index.last().is_none() || is_compiled(&package.receipt) || !plan::is_published(package) {
        return Ok(false);
    }
    let last = index.last_of(&package.keg.name, today)?;
    Ok(last.is_some_and(|last| last.version == package.keg.version))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn why_there_is_nothing_of_the_kind_is_said_as_it_is() {
        let why = |tag: &str, made| no_last(&Tag::parse(tag).unwrap(), made);
        let later = lastintel::MADE + 86_400;
        assert!(why("arm64_tahoe", later).contains("this machine is not one of them"));
        assert!(why("x86_64_linux", 0).contains("this machine is not one of them"));
        let told = why("ventura", later);
        assert!(told.ends_with("this Mac has macOS 13, for which it stopped before"));
        let told = why("sonoma", lastintel::MADE - 86_400);
        assert!(
            told.contains("on 2026-08-27 (macOS 14 to 26): the catalog here is of 2026-08-26")
                && told.contains("`ferro update homebrew`"),
            "{told}"
        );
        assert!(why("sonoma", later).contains("could not read"));
    }
}
