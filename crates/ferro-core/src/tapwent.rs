//! Where a tap says that what it no longer has went: its `formula_renames.json`,
//! `cask_renames.json` and `tap_migrations.json`, which Homebrew follows too.

use std::collections::BTreeMap;
use std::time::Duration;

use ferro_brew::tapversion::{LARGEST, Sort};
use ferro_brew::{brewfile, valid_name};
use ferro_downloader::Small;
use serde::{Deserialize, Serialize};

use crate::tapversions::{PARALLEL, TIME};
use crate::{Error, Ferro};

/// How many names one can have had in turn.
const TIMES: usize = 8;

/// What became of something that a tap had.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Went {
    /// It has another name there.
    Renamed(String),
    /// The same tap has it as an application, of this name.
    Application(String),
    /// Homebrew's own catalog has it, under this name: as an application or not.
    Homebrew(String, bool),
    /// Another tap has it: its full name.
    Elsewhere(String),
}

/// Something that is not where it was.
pub(crate) struct Gone<'a> {
    pub repository: &'a str,
    pub name: &'a str,
    pub sort: Sort,
}

type Names = BTreeMap<String, String>;

impl Went {
    fn of(name: &str, sort: Sort, renames: &Names, migrations: &Names) -> Option<Went> {
        let mut last = name;
        for _ in 0..TIMES {
            match renames.get(last) {
                Some(next) if valid_name(next) => last = next,
                _ => break,
            }
        }
        // One that goes round in circles leads nowhere.
        if last != name {
            return (!renames.contains_key(last)).then(|| Went::Renamed(last.to_owned()));
        }
        let to = migrations.get(name)?;
        let parts: Vec<&str> = to.split('/').collect();
        let (tap, name) = match parts[..] {
            [new] => {
                let is = sort == Sort::Formula && valid_name(new);
                return is.then(|| Went::Application(new.to_owned()));
            }
            [user, repository] => (format!("{user}/{repository}"), name),
            [user, repository, new] => (format!("{user}/{repository}"), new),
            _ => return None,
        };
        let tap = brewfile::tap_name(&tap).filter(|_| valid_name(name))?;
        Some(match tap.as_str() {
            "homebrew/core" => Went::Homebrew(name.to_owned(), false),
            "homebrew/cask" => Went::Homebrew(name.to_owned(), true),
            _ => Went::Elsewhere(format!("{tap}/{name}")),
        })
    }

    /// What to give to `ferro install` to have it.
    fn asked(&self, tap: &str) -> String {
        match self {
            Went::Renamed(name) => format!("{tap}/{name}"),
            Went::Application(name) => format!("--cask {tap}/{name}"),
            Went::Homebrew(name, false) => format!("homebrew/{name}"),
            Went::Homebrew(name, true) => format!("--cask homebrew/{name}"),
            Went::Elsewhere(name) => name.clone(),
        }
    }

    /// `acme/tools left it to Homebrew: …`, for what is installed, or not.
    pub(crate) fn told(&self, tap: &str, name: &str, here: bool) -> String {
        let what = match self {
            Went::Renamed(name) => format!("calls it {name} now"),
            Went::Application(_) => "has it as an application now".to_owned(),
            Went::Homebrew(..) => "left it to Homebrew".to_owned(),
            Went::Elsewhere(name) => match name.rsplit_once('/') {
                Some((other, _)) => format!("left it to {other}"),
                None => "no longer has it".to_owned(),
            },
        };
        let first = match here {
            true => format!("`ferro uninstall {tap}/{name}`, then "),
            false => String::new(),
        };
        format!("{tap} {what}: {first}`ferro install {}`", self.asked(tap))
    }
}

impl Ferro {
    /// Where each of these went, for those whose tap says it.
    pub(crate) fn brew_tap_went(&self, gone: &[Gone<'_>]) -> Result<Vec<Option<Went>>, Error> {
        if gone.is_empty() {
            return Ok(Vec::new());
        }
        let base = &self.config.homebrew.taps;
        let files = |one: &Gone<'_>| {
            let renames = match one.sort {
                Sort::Formula => "formula_renames.json",
                Sort::Cask => "cask_renames.json",
            };
            [renames, "tap_migrations.json"]
                .map(|file| format!("{base}/{}/HEAD/{file}", one.repository))
        };
        // Each one once, whatever the number of those that are gone.
        let mut said: BTreeMap<String, Names> = gone
            .iter()
            .flat_map(files)
            .map(|address| (address, Names::new()))
            .collect();
        let time = TIME.min(Duration::from_secs(self.config.download.timeout_secs));
        let addresses = said.keys().map(|address| vec![address.clone()]).collect();
        let answers = self
            .downloader()?
            .first_of(addresses, PARALLEL, LARGEST, time);
        for (names, answer) in said.values_mut().zip(answers) {
            if let Small::Found { content, .. } = answer {
                *names = serde_json::from_slice(&content).unwrap_or_default();
            }
        }
        let went = gone.iter().map(|one| {
            let [renames, migrations] = files(one);
            Went::of(
                one.name,
                one.sort,
                said.get(&renames)?,
                said.get(&migrations)?,
            )
        });
        Ok(went.collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_tap_no_longer_has_is_followed() {
        let names = |pairs: &[(&str, &str)]| -> Names {
            let pairs = pairs.iter();
            pairs
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect()
        };
        let renames = names(&[
            ("a", "b"),
            ("b", "c"),
            ("round", "circle"),
            ("circle", "round"),
            ("bad", "../x"),
        ]);
        let migrations = names(&[
            ("a", "homebrew/core"),
            ("core", "homebrew/core"),
            ("other", "homebrew/cask/another"),
            ("app", "app"),
            ("far", "Else/Homebrew-Where"),
            ("wrong", "a/b/c/d"),
            ("hostile", "acme/tools/\u{1b}[2J"),
        ]);
        let of = |name: &str, sort| {
            let went = Went::of(name, sort, &renames, &migrations)?;
            Some(went.told("acme/tools", name, true))
        };
        let formula = |name: &str| of(name, Sort::Formula);
        let then = |what: &str, name: &str, new: &str| {
            Some(format!(
                "acme/tools {what}: `ferro uninstall acme/tools/{name}`, then `ferro install {new}`"
            ))
        };
        assert_eq!(formula("a"), then("calls it c now", "a", "acme/tools/c"));
        assert_eq!(
            formula("core"),
            then("left it to Homebrew", "core", "homebrew/core")
        );
        assert_eq!(
            formula("other"),
            then("left it to Homebrew", "other", "--cask homebrew/another")
        );
        assert_eq!(
            formula("app"),
            then(
                "has it as an application now",
                "app",
                "--cask acme/tools/app"
            )
        );
        assert_eq!(
            formula("far"),
            then("left it to else/where", "far", "else/where/far")
        );
        // An application that would be one already.
        assert_eq!(of("app", Sort::Cask), None);
        for name in ["round", "bad", "wrong", "hostile", "nothing"] {
            assert_eq!(formula(name), None, "{name}");
        }
    }
}
