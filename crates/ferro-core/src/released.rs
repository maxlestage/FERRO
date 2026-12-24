//! `ferro list --released`: the day of the installed versions, the oldest first. It is what
//! the registry of a package knows of its project
//! ([`PROJECTS.health`](ferro_registry::projects)), without any network.
//!
//! It is only a day: nothing is called old, and nothing is sorted out because of it.

use std::collections::BTreeMap;

use ferro_model::InstalledPackage;
use ferro_registry::projects::Projects;
use ferro_registry::withdrawn::artifacts;
use serde::Serialize;

use crate::bumphealth::{by, same_version};
use crate::{Error, Ferro};

/// A package that FERRO installed from a registry, and the day of its version.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Released {
    pub name: String,
    pub version: String,
    /// The registry it comes from.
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
    /// How many packages and applications are of Homebrew, which publishes no day of release.
    pub homebrew: usize,
}

impl Ferro {
    /// The day of each package asked for by name; with `dependencies`, of the others too.
    pub fn released(&self, dependencies: bool) -> Result<ReleasedList, Error> {
        let mut list = ReleasedList::default();
        // What each registry says, read once.
        let mut known: BTreeMap<String, Option<Projects>> = BTreeMap::new();
        for package in self.db.all_installed()? {
            if !package.explicit && !dependencies {
                list.dependencies += 1;
                continue;
            }
            let projects = known.entry(package.registry.clone()).or_insert_with(|| {
                let projects = self.registries.projects(&package.registry);
                projects.and_then(Result::ok)
            });
            let projects = projects.as_ref();
            let day = projects.and_then(|projects| self.release_day(projects, &package));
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
            list.homebrew = prefix.all().len() + Self::casks_in(&prefix).len();
        }
        list.packages.sort_by(|a, b| {
            let of = |p: &Released| (p.released.is_none(), p.released.clone());
            (of(a), &a.name, &a.source).cmp(&(of(b), &b.name, &b.source))
        });
        Ok(list)
    }

    /// The day the version of `package` was published, as its registry knows it from
    /// `projects`, and whose day it is. It knows only that of the latest release of a project:
    /// the others have none.
    fn release_day(
        &self,
        projects: &Projects,
        package: &InstalledPackage,
    ) -> Option<(String, &'static str)> {
        let mut all = self.registries.formulas();
        let (_, formula) = all.find(|(of, formula)| {
            let same = &formula.package;
            *of == package.registry && same.name == package.name && same.version == package.version
        })?;
        // The registry may give another file by now, even of another project.
        if !artifacts(formula).contains(&package.sha256.to_ascii_lowercase()) {
            return None;
        }
        let release = projects.of(formula)?.release.as_ref()?;
        same_version(&release.version, &package.version).then(|| (release.on.clone(), by(release)))
    }
}
