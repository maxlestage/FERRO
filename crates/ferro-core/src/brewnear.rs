//! What someone may have meant by a name that Homebrew's catalog does not have.

use std::cmp::Reverse;

use ferro_brew::index::Index;
use ferro_brew::{BrewError, Lookup};
use ferro_installer::InstallError;
use ferro_registry::{RegistryError, distance};
use serde::Serialize;

use crate::brew::today;
use crate::{Error, Ferro};

/// As many names as a person reads at a glance.
const SHOWN: usize = 5;

/// What there is close to a name.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Near {
    /// The packages that have a command of this name (`cargo`: `rust`).
    pub providers: Vec<String>,
    /// The other versions (`node@18`: `node`, `node@24`), the latest first.
    pub versions: Vec<String>,
    /// The packages and the applications whose name is written almost the same.
    pub close: Vec<String>,
    /// How many have it in their name.
    pub holding: usize,
}

impl Near {
    /// The sentence that says it of `name`, if there is anything to say.
    pub fn sentence(&self, name: &str) -> Option<String> {
        if !self.versions.is_empty() {
            Some(format!("Homebrew has {}.", listed(&self.versions, "and")))
        } else if !self.providers.is_empty() {
            let of = listed(&self.providers, "and");
            Some(format!("`{name}` is a command of {of}, in Homebrew."))
        } else if !self.close.is_empty() {
            Some(format!("Did you mean {}?", listed(&self.close, "or")))
        } else {
            (self.holding > 0).then(|| {
                format!(
                    "`ferro brew search {name}` shows those that have it in their name: {}.",
                    self.holding
                )
            })
        }
    }
}

/// `a, b or c`.
fn listed(names: &[String], word: &str) -> String {
    match names {
        [first @ .., last] if !first.is_empty() => {
            format!("{} {word} {last}", first.join(", "))
        }
        _ => names.concat(),
    }
}

impl Ferro {
    /// What someone may have meant by the name that `error` says there is not, and that name.
    pub fn brew_unknown(&self, error: &Error) -> Option<(String, Near)> {
        let name = match error {
            Error::Homebrew(error) => match &**error {
                BrewError::Missing {
                    name,
                    needed_by: None,
                } => name,
                _ => return None,
            },
            Error::Registry(RegistryError::NotFound { name, suggestions })
                if self.brew_enabled() =>
            {
                let mut near = self.brew_near(name).ok()?;
                // The error says these already.
                near.close.retain(|other| !suggestions.contains(other));
                if near.close.is_empty() && !suggestions.is_empty() {
                    near.holding = 0;
                }
                return Some((name.clone(), near));
            }
            _ => return None,
        };
        Some((name.clone(), self.brew_near(name).ok()?))
    }

    /// The name that `error` says is not installed, and what someone may have meant by it
    /// among what is.
    pub fn installed_near(&self, error: &Error) -> Option<(String, Near)> {
        let name = match error {
            Error::Homebrew(error) => match &**error {
                BrewError::NotInstalled { name } => name,
                _ => return None,
            },
            Error::Install(InstallError::NotInstalled { name }) => name,
            _ => return None,
        };
        let own = self.list().ok()?.into_iter().map(|package| package.name);
        let mut all: Vec<String> = own.collect();
        let mut index = None;
        if self.brew_adopted().ok()? {
            all.extend(self.brew_list().ok()?.into_iter().map(|p| p.keg.name));
            all.extend(self.cask_list().ok()?.into_iter().map(|cask| cask.token));
            // The one there is: nothing is downloaded, nor warned of, for a hint.
            index = self.brew_known().ok().flatten();
        }
        all.sort();
        all.dedup();
        let written = name.to_lowercase();
        let providers = index.and_then(|index| index.providers(&written).ok());
        let mut providers = providers.unwrap_or_default();
        providers.retain(|package| all.contains(package));
        let versions = versions_of(&all, &written);
        let close = close_to(&all, &versions, &written);
        let near = Near {
            providers,
            versions,
            close,
            holding: 0,
        };
        Some((name.clone(), near))
    }

    /// Whether the catalog there is has something of this name that can be installed.
    pub fn brew_offers(&self, name: &str) -> bool {
        let Ok(Some(index)) = self.brew_known() else {
            return false;
        };
        let formula = index.resolve(name);
        let there = matches!(formula, Ok(Lookup::Formula(_) | Lookup::Renamed { .. }))
            || matches!(index.cask(name), Ok(Some(_)));
        there && matches!(index.refused(name, (true, true), &today()), Ok(None))
    }

    /// What to say after a search that found nothing: the names that are written almost so.
    pub fn brew_misspelt(&self, query: &str) -> Option<String> {
        let near = self.brew_near(query.trim()).ok()?;
        let close = Near {
            close: near.close,
            ..Near::default()
        };
        close.sentence(query)
    }

    /// What someone may have meant by `name`, that Homebrew's catalog does not have.
    fn brew_near(&self, name: &str) -> Result<Near, Error> {
        Ok(match self.brew_known()? {
            Some(index) => near(&index, name)?,
            None => Near::default(),
        })
    }
}

pub(crate) fn near(index: &Index, name: &str) -> Result<Near, BrewError> {
    let name = name.to_lowercase();
    // The one of another source: its name is not looked for in this one.
    if name.is_empty() || name.contains('/') {
        return Ok(Near::default());
    }
    let mut providers = index.providers(&name)?;
    providers.sort_by_key(|other| {
        let base = base(other);
        (base.len(), base.to_owned(), Reverse(number(other)))
    });
    providers.truncate(SHOWN);
    let formulas = index.names()?;
    let versions = versions_of(&formulas, &name);
    let mut all = formulas;
    all.extend(index.tokens()?);
    all.sort();
    all.dedup();
    let holding = all.iter().filter(|other| other.contains(&*name)).count();
    let mut close = close_to(&all, &versions, &name);
    // One that cannot be installed any more is not proposed.
    let today = today();
    close.retain(|other| matches!(index.refused(other, (true, true), &today), Ok(None)));
    Ok(Near {
        providers,
        versions,
        close,
        holding,
    })
}

/// The other versions of `name` in `all`, the latest first.
fn versions_of(all: &[String], name: &str) -> Vec<String> {
    let same = all.iter().filter(|other| base(other) == base(name));
    let mut versions: Vec<String> = same.cloned().collect();
    versions.sort_by_key(|other| Reverse(number(other)));
    versions.truncate(SHOWN);
    versions
}

/// Those of `all` that are written almost as `name`, but for the `versions` of it.
fn close_to(all: &[String], versions: &[String], name: &str) -> Vec<String> {
    // What is more than a slip of the finger is another word.
    let slip = match name.chars().count() {
        0..=2 => 0,
        3..=4 => 1,
        _ => 2,
    };
    let mut close: Vec<(usize, &String)> = all
        .iter()
        .filter(|other| !versions.contains(other))
        .map(|other| (distance(other, name), other))
        .filter(|(edits, _)| *edits <= slip)
        .collect();
    close.sort();
    let least = close.first().map_or(0, |(edits, _)| *edits);
    close.retain(|(edits, _)| *edits == least);
    close.truncate(SHOWN);
    close.into_iter().map(|(_, other)| other.clone()).collect()
}

/// A name without its version.
fn base(name: &str) -> &str {
    name.split_once('@').map_or(name, |(base, _)| base)
}

/// The number of a version, that of the package without one being above all.
fn number(name: &str) -> Vec<u64> {
    match name.split_once('@') {
        None => vec![u64::MAX],
        Some((_, version)) => version
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|part| part.parse().ok())
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use ferro_brew::{BrewFormula, Catalog, Tag};
    use ferro_model::{Arch, Os, Platform};
    use ferro_testkit::TempDir;

    use super::*;

    #[test]
    fn a_name_there_is_not_is_understood() {
        let formula = |name: &str, commands: &[&str]| BrewFormula {
            name: name.into(),
            version: "1".into(),
            executables: commands.iter().map(|c| (*c).to_owned()).collect(),
            ..BrewFormula::default()
        };
        let catalog = Catalog {
            formulas: vec![
                formula("node", &["node", "npm"]),
                formula("node@8", &["npm"]),
                formula("node@22", &["npm"]),
                formula("rust", &["cargo"]),
                formula("ripgrep", &["rg"]),
                formula("igrep", &[]),
                formula("tool-docs", &[]),
            ],
            ..Catalog::default()
        };
        let dir = TempDir::new("brew-near");
        let tag = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
        let path = dir.path().join("index.db");
        Index::write(&path, &catalog, &tag).unwrap();
        let index = Index::open(&path, &tag).unwrap().unwrap();
        let near = |name: &str| near(&index, name).unwrap();
        assert_eq!(near("node@18").versions, ["node", "node@22", "node@8"]);
        assert_eq!(near("npm").providers, ["node", "node@22", "node@8"]);
        assert_eq!(near("Cargo").providers, ["rust"]);
        // The closest ones only: `igrep` is two letters away.
        assert_eq!(near("riprep").close, ["ripgrep"]);
        let holding = |name: &str| (near(name).close.len(), near(name).holding);
        assert_eq!(holding("tool"), (0, 1));
        for name in ["nothing", "a/tap/riprep", ""] {
            assert_eq!(near(name), Near::default(), "{name}");
        }
    }
}
