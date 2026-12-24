//! `ferro list --released`: the day of the installed versions, the oldest first. It is what
//! the registry of a package knows of its project
//! ([`PROJECTS.health`](ferro_registry::projects)), without any network.
//!
//! It is only a day: nothing is called old, and nothing is sorted out because of it.

use serde::Serialize;

use crate::bumphealth::same_version;
use crate::{Error, Ferro};

/// An installed package, and the day of its version.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Released {
    pub name: String,
    pub version: String,
    /// The registry it comes from, or `homebrew`.
    pub source: String,
    /// `None` when it is not known.
    pub released: Option<String>,
    /// Whose day it is: `release`, or `file` when it is that of its file.
    pub by: Option<&'static str>,
}

/// The installed packages, the oldest day first, and those without a day last.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ReleasedList {
    pub packages: Vec<Released>,
    /// How many are left out, that only others need.
    pub dependencies: usize,
    /// How many applications of Homebrew there are: no day is published for them.
    pub applications: usize,
}

impl Ferro {
    /// The day of each package asked for by name; with `dependencies`, of the others too.
    pub fn released(&self, dependencies: bool) -> Result<ReleasedList, Error> {
        let mut list = ReleasedList::default();
        for package in self.db.all_installed()? {
            if !package.explicit && !dependencies {
                list.dependencies += 1;
                continue;
            }
            let day = self.release_day(&package.registry, &package.name, &package.version);
            let (released, by) = day.unzip();
            list.packages.push(Released {
                name: package.name,
                version: package.version,
                source: package.registry,
                released,
                by,
            });
        }
        if self.brew_adopted()? {
            let prefix = self.brew_place()?.prefix;
            list.applications = Self::casks_in(&prefix).len();
            for package in prefix.all() {
                if !package.receipt.on_request() && !dependencies {
                    list.dependencies += 1;
                    continue;
                }
                // Homebrew publishes no day of release.
                list.packages.push(Released {
                    name: package.keg.name,
                    version: package.keg.version,
                    source: "homebrew".to_owned(),
                    released: None,
                    by: None,
                });
            }
        }
        list.packages.sort_by(|a, b| {
            let of = |p: &Released| (p.released.is_none(), p.released.clone());
            (of(a), &a.name, &a.source).cmp(&(of(b), &b.name, &b.source))
        });
        Ok(list)
    }

    /// The day `version` was published, as `registry` knows it, and whose day it is. It knows
    /// only that of the latest release of a project: the others have none.
    fn release_day(
        &self,
        registry: &str,
        name: &str,
        version: &str,
    ) -> Option<(String, &'static str)> {
        let mut all = self.registries.formulas();
        let (_, formula) = all.find(|(of, formula)| {
            let package = &formula.package;
            *of == registry && package.name == name && package.version == version
        })?;
        let latest = self.last_release(registry, formula)?;
        same_version(&latest.version, version).then_some((latest.on, latest.by))
    }
}
