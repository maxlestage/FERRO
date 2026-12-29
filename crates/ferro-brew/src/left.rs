//! What is left behind when Homebrew goes: what only its own code can update, and what it no
//! longer updates itself.

use std::fmt;

use serde::Serialize;

use crate::discover::Homebrew;
use crate::index::CaskLookup;
use crate::survey::{self, Cask, Fate, Reason};
use crate::{BrewError, Index};

/// A package, or an application, that nobody updates once Homebrew is aside.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Left {
    pub name: String,
    pub version: Option<String>,
    /// `package` or `cask`.
    pub kind: &'static str,
    pub because: String,
}

impl fmt::Display for Left {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)?;
        if let Some(version) = &self.version {
            write!(f, " {version}")?;
        }
        write!(f, ": {}", self.because)
    }
}

/// Each of them. Without `index`, only what the receipts tell. `today` is `2026-12-23`.
/// `follows`: whether FERRO upgrades what comes from this tap.
pub fn left(
    brew: &Homebrew,
    index: Option<&Index>,
    today: &str,
    follows: &dyn Fn(&str) -> bool,
) -> Result<Vec<Left>, BrewError> {
    let survey = survey::survey(brew, index, today)?;
    let mut all = Vec::new();
    for formula in survey.formulas {
        let because = match formula.fate {
            // FERRO upgrades it, with `sudo`: said apart.
            Fate::Held {
                reason: Reason::Root { .. },
            } => continue,
            Fate::Held {
                reason: Reason::Tap { tap },
            } if follows(&tap) => continue,
            Fate::Held { reason } => reason.to_string(),
            Fate::MovedToCask { to } => format!("Homebrew has it as the application {to} now"),
            _ => continue,
        };
        all.push(Left {
            name: formula.name,
            version: Some(formula.version),
            kind: "package",
            because,
        });
    }
    for cask in survey.casks {
        if cask.other_tap().is_some_and(follows) {
            continue;
        }
        if let Some(because) = cask_left(&cask, index, today)? {
            all.push(Left {
                name: cask.token,
                version: cask.version,
                kind: "cask",
                because,
            });
        }
    }
    Ok(all)
}

fn cask_left(cask: &Cask, index: Option<&Index>, today: &str) -> Result<Option<String>, BrewError> {
    if !cask.is_published() {
        return Ok(Some(match cask.other_tap() {
            Some(tap) => format!("from {tap}, which FERRO does not read"),
            None => Reason::File.to_string(),
        }));
    }
    let Some(index) = index else {
        return Ok(None);
    };
    Ok(match index.resolve_cask(&cask.token)? {
        CaskLookup::Cask(entry) | CaskLookup::Renamed { cask: entry, .. } => {
            let disabled = entry.disabled.clone();
            let disabled = disabled.filter(|_| entry.is_disabled(today));
            disabled.map(|disabled| {
                let reason = Reason::Disabled {
                    because: disabled.because,
                    replacement: disabled.replacement,
                };
                reason.to_string()
            })
        }
        CaskLookup::Formula(name) => Some(format!("Homebrew has it as the package {name} now")),
        CaskLookup::Unknown => Some(Reason::Gone.to_string()),
    })
}
