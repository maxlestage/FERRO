//! What a catalog of Homebrew has that the one before it had not.

use std::collections::HashSet;

use ferro_brew::BrewError;
use ferro_brew::index::Index;
use serde::Serialize;

use crate::Ferro;

/// A package, or an application, that is new.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Newcomer {
    pub name: String,
    pub description: String,
}

/// By name.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct News {
    pub formulae: Vec<Newcomer>,
    pub casks: Vec<Newcomer>,
}

impl News {
    /// Nothing is new after an empty catalog. What only has another name is not either.
    pub(crate) fn between(before: &Index, now: &Index) -> Result<News, BrewError> {
        if before.is_empty()? {
            return Ok(News::default());
        }
        let formulae = added(before.names()?, now.names()?, now, false)?;
        let casks = added(before.tokens()?, now.tokens()?, now, true)?;
        Ok(News {
            formulae: described(formulae, |name| {
                Ok(now.get(name)?.map(|formula| formula.description))
            })?,
            casks: described(casks, |token| {
                Ok(now.cask(token)?.map(|cask| cask.description))
            })?,
        })
    }
}

fn added(
    before: Vec<String>,
    names: Vec<String>,
    now: &Index,
    casks: bool,
) -> Result<Vec<String>, BrewError> {
    // A catalog that has none is one that does not say it.
    if before.is_empty() {
        return Ok(Vec::new());
    }
    let before: HashSet<String> = before.into_iter().collect();
    let renamed = now.renamed(casks)?;
    let had_another: HashSet<&String> = renamed
        .iter()
        .filter(|(former, _)| before.contains(*former))
        .map(|(_, name)| name)
        .collect();
    let is_new = |name: &String| !before.contains(name) && !had_another.contains(name);
    Ok(names.into_iter().filter(is_new).collect())
}

fn described(
    names: Vec<String>,
    of: impl Fn(&str) -> Result<Option<String>, BrewError>,
) -> Result<Vec<Newcomer>, BrewError> {
    let one = |name: String| {
        Ok(Newcomer {
            description: of(&name)?.unwrap_or_default(),
            name,
        })
    };
    names.into_iter().map(one).collect()
}

impl Ferro {
    /// Whether those who ask want to be told what is new (`HOMEBREW_NO_UPDATE_REPORT_NEW`).
    pub fn brew_tells_news(&self) -> bool {
        !self.brew_settings().is_true("NO_UPDATE_REPORT_NEW")
    }
}

#[cfg(test)]
mod tests {
    use ferro_brew::api::{BrewFormula, Catalog};
    use ferro_brew::cask::CaskEntry;
    use ferro_brew::tag::Tag;
    use ferro_testkit::TempDir;

    use super::*;

    fn catalog(
        dir: &TempDir,
        formulas: &[&str],
        casks: &[&str],
        renamed: &[(&str, &str)],
    ) -> Index {
        let tag = Tag::parse("arm64_tahoe").unwrap();
        let catalog = Catalog {
            formulas: formulas
                .iter()
                .map(|&name| BrewFormula {
                    name: name.into(),
                    description: format!("The {name}"),
                    ..BrewFormula::default()
                })
                .collect(),
            casks: casks
                .iter()
                .map(|&token| CaskEntry {
                    token: token.into(),
                    ..CaskEntry::default()
                })
                .collect(),
            renames: renamed
                .iter()
                .map(|&(old, new)| (old.to_owned(), new.to_owned()))
                .collect(),
            ..Catalog::default()
        };
        let file = dir.path().join("catalog.db");
        Index::write(&file, &catalog, &tag).unwrap();
        Index::open(&file, &tag).unwrap().unwrap()
    }

    #[test]
    fn what_is_new_is_told_and_not_what_has_another_name() {
        let dir = TempDir::new("brewnews");
        // Opened before the next one takes its place, as in an update.
        let before = catalog(&dir, &["app", "gone", "old"], &["viewer"], &[]);
        let now = catalog(
            &dir,
            &["app", "fresh", "renamed"],
            &["editor", "viewer"],
            &[("old", "renamed")],
        );
        let news = News::between(&before, &now).unwrap();
        let fresh = Newcomer {
            name: "fresh".into(),
            description: "The fresh".into(),
        };
        assert_eq!(news.formulae, [fresh]);
        assert_eq!(news.casks[0].name, "editor");
        assert_eq!(news.casks.len(), 1);
        assert_eq!(News::between(&now, &now).unwrap(), News::default());
        let none = catalog(&dir, &[], &[], &[]);
        assert_eq!(News::between(&none, &now).unwrap(), News::default());
    }
}
