//! What a catalog is asked for as a whole: the names or the descriptions that match some words
//! or a regular expression, and what each package and each application needs.

use regex::Regex;
use rusqlite::Row;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::cask::{CaskEntry, DependsOn};
use crate::index::{Hit, Index, failed, hit, marked};
use crate::{BrewError, BrewFormula, leaving};

/// What is looked for: words, or `/a regular expression/`.
#[derive(Clone, Debug)]
pub enum Pattern {
    Words(String),
    Expression(Regex),
}

impl Pattern {
    pub fn read(text: &str) -> Result<Pattern, BrewError> {
        let text = text.trim();
        match Pattern::expression(text) {
            None => Ok(Pattern::Words(text.to_lowercase())),
            Some(expression) => Regex::new(expression)
                .map(Pattern::Expression)
                .map_err(|error| {
                    BrewError::Refused(format!("{text} is not a regular expression: {error}"))
                }),
        }
    }

    /// What is between the slashes, when there are.
    pub fn expression(text: &str) -> Option<&str> {
        let text = text.trim().strip_prefix('/')?.strip_suffix('/')?;
        Some(text).filter(|text| !text.is_empty())
    }

    fn is_in(&self, text: &str) -> bool {
        match self {
            Pattern::Words(words) => text.to_lowercase().contains(words),
            Pattern::Expression(expression) => expression.is_match(text),
        }
    }
}

/// Where it is looked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Where {
    Names,
    /// With the names an application has for people.
    Descriptions,
    Both,
}

/// What a package or an application needs itself, by name.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct NeedsItself {
    pub name: String,
    pub packages: Vec<String>,
    pub casks: Vec<String>,
}

/// The part of an entry that says what it needs.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Entry {
    dependencies: Vec<String>,
    depends_on: DependsOn,
}

impl Index {
    /// The packages that match, by name. Those that no longer install are left out.
    pub fn look(&self, pattern: &Pattern, at: Where, today: &str) -> Result<Vec<Hit>, BrewError> {
        let sql = "SELECT name, version, description, data, '' FROM formula
                   WHERE (disabled_on IS NULL OR disabled_on > ?1) AND usable ORDER BY name";
        self.looked(sql, pattern, at, today, |mut formula: BrewFormula| {
            formula.clean();
            leaving::formula(self, &formula, today)
        })
    }

    /// The same of the applications.
    pub fn look_at_casks(
        &self,
        pattern: &Pattern,
        at: Where,
        today: &str,
    ) -> Result<Vec<Hit>, BrewError> {
        let sql = "SELECT token, version, description, data, names FROM cask
                   WHERE (disabled_on IS NULL OR disabled_on > ?1) AND usable ORDER BY token";
        self.looked(sql, pattern, at, today, |mut cask: CaskEntry| {
            cask.clean();
            leaving::cask(self, &cask, today)
        })
    }

    fn looked<T: DeserializeOwned>(
        &self,
        sql: &str,
        pattern: &Pattern,
        at: Where,
        today: &str,
        retired: impl Fn(T) -> Option<ferro_model::Retirement>,
    ) -> Result<Vec<Hit>, BrewError> {
        let found = |row: &Row<'_>| {
            let (found, data) = hit(row)?;
            let names: String = row.get(4)?;
            let called = at != Where::Descriptions && pattern.is_in(&found.name);
            let described =
                at != Where::Names && (pattern.is_in(&found.description) || pattern.is_in(&names));
            Ok((called || described).then_some((found, data)))
        };
        let all = self
            .db
            .prepare_cached(sql)
            .and_then(|mut statement| {
                let rows = statement.query_map([today], found)?;
                rows.filter_map(Result::transpose)
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|e| failed(&e))?;
        Ok(marked(all, retired))
    }

    /// What every package needs itself, by name.
    pub fn needs_of_packages(&self) -> Result<Vec<NeedsItself>, BrewError> {
        self.needs_in("SELECT name, data FROM formula ORDER BY name")
    }

    /// The same of the applications.
    pub fn needs_of_casks(&self) -> Result<Vec<NeedsItself>, BrewError> {
        self.needs_in("SELECT token, data FROM cask ORDER BY token")
    }

    fn needs_in(&self, sql: &str) -> Result<Vec<NeedsItself>, BrewError> {
        let read = |row: &Row<'_>| {
            let (name, data): (String, String) = (row.get(0)?, row.get(1)?);
            // One that cannot be read says so when it is asked about.
            let entry: Entry = serde_json::from_str(&data).unwrap_or_default();
            Ok(NeedsItself {
                name,
                packages: [entry.dependencies, entry.depends_on.formulas].concat(),
                casks: entry.depends_on.casks,
            })
        };
        self.db
            .prepare_cached(sql)
            .and_then(|mut statement| statement.query_map([], read)?.collect())
            .map_err(|e| failed(&e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_expressions_are_told_apart() {
        let words = Pattern::read(" Web Page ").unwrap();
        assert!(words.is_in("Reads a web page") && !words.is_in("Reads pages"));
        // Dots and stars are ordinary characters of words.
        assert!(!Pattern::read("j.").unwrap().is_in("jq"));
        let expression = Pattern::read("/^j.$/").unwrap();
        assert!(expression.is_in("jq") && !expression.is_in("jql"));
        assert!(matches!(Pattern::read("/").unwrap(), Pattern::Words(_)));
        let refused = Pattern::read("/(/").unwrap_err().to_string();
        assert!(
            refused.starts_with("/(/ is not a regular expression"),
            "{refused}"
        );
    }
}
