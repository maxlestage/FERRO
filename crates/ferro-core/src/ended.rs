//! What became of the projects of FERRO's own packages: archived by those who made them, or
//! not found any more. Their registry knows it
//! ([`PROJECTS.health`](ferro_registry::projects)), and it is said once it is
//! [sure](ferro_registry::projects::Project::archived_since). Nothing is asked, and it is only
//! told: nothing is refused, removed or held back because of it.

use std::collections::BTreeMap;

use ferro_model::{Formula, RetiredState, Retirement, parse_date, parse_version};
use ferro_registry::projects::Projects;

use crate::doctor::{Check, Status};
use crate::graph::Kind;
use crate::health::Leaving;
use crate::{Error, Ferro};

/// What the registries say of the projects of their packages, each read once.
pub(crate) struct Ended<'a> {
    ferro: &'a Ferro,
    now: Option<i64>,
    known: BTreeMap<String, Option<Projects>>,
}

impl<'a> Ended<'a> {
    pub(crate) fn new(ferro: &'a Ferro) -> Ended<'a> {
        Ended {
            ferro,
            now: parse_date(&crate::brew::today()),
            known: BTreeMap::new(),
        }
    }

    /// Why nothing new comes from the project of `formula`, of `registry`, if so.
    pub(crate) fn of(&mut self, registry: &str, formula: &Formula) -> Option<Retirement> {
        let ferro = self.ferro;
        let projects = self.known.entry(registry.to_owned()).or_insert_with(|| {
            let projects = ferro.registries.projects(registry);
            projects.and_then(Result::ok)
        });
        let projects = projects.as_ref()?;
        let project = projects.of(formula)?;
        let place = project.repository.trim_start_matches("https://");
        let place = place.trim_end_matches('/').trim_end_matches(".git");
        let (state, since, because) = match project.archived_since() {
            Some(since) => (
                RetiredState::Archived,
                since,
                format!("comes from {place}, which its authors closed to any change"),
            ),
            None => (
                RetiredState::Missing,
                projects.missing_since(project, self.now?)?,
                format!("comes from {place}, which is not found any more"),
            ),
        };
        // A package the registry does not have is of no use to anyone.
        let there = |name: &&String| {
            let mut all = ferro.registries.formulas();
            name.starts_with("homebrew/")
                || all.any(|(of, f)| of == registry && f.package.name == **name)
        };
        Some(Retirement {
            state,
            since: Some(since.to_owned()),
            disabled_on: None,
            because,
            replacement: project.instead.as_ref().filter(there).cloned(),
            replacement_state: None,
        })
    }
}

impl Ferro {
    /// The installed packages of FERRO's registries whose project is archived or not found any
    /// more, by name. What was [withdrawn](Self::withdrawn) is told there.
    pub fn without_project(&self) -> Result<Vec<Leaving>, Error> {
        let installed = self.db.all_installed()?;
        let mut ended = Ended::new(self);
        let mut found = Vec::new();
        for package in &installed {
            // The newest one: an address that was corrected since is that of its project.
            let all = self.registries.formulas();
            let own =
                all.filter(|(of, f)| *of == package.registry && f.package.name == package.name);
            let newest = own.max_by_key(|(_, f)| parse_version(&f.package.version).ok());
            let retired = newest.and_then(|(of, formula)| ended.of(of, formula));
            let Some(retired) = retired.filter(|_| self.withdrawal_of(package).is_none()) else {
                continue;
            };
            let needs = |other: &&ferro_model::InstalledPackage| {
                let mut needs = other.dependencies.iter();
                needs.any(|name| *name == package.name)
            };
            found.push(Leaving {
                name: package.name.clone(),
                called: package.name.clone(),
                version: Some(package.version.clone()),
                kind: Kind::Package,
                pinned: self.db.pinned(&package.name)?.is_some(),
                retired,
                needed_by: installed
                    .iter()
                    .filter(needs)
                    .map(|p| p.name.clone())
                    .collect(),
            });
        }
        Ok(found)
    }

    /// Those, if any. They work all the same: there is nothing for `--fix`.
    pub(crate) fn check_projects(&self) -> Option<Check> {
        let ended = self.without_project().ok()?;
        let told = [
            (RetiredState::Archived, "archived"),
            (RetiredState::Missing, "not found any more"),
        ];
        let told = told.into_iter().filter_map(|(state, what)| {
            let those = ended.iter().filter(|p| p.retired.state == state);
            let names: Vec<&str> = those.map(|p| p.called.as_str()).collect();
            (!names.is_empty()).then(|| format!("{} ({what})", names.join(", ")))
        });
        let told: Vec<String> = told.collect();
        (!told.is_empty()).then(|| {
            let detail = format!(
                "nothing new comes from their projects: {}; `ferro outdated` says since when, and \
                 what replaces them",
                told.join(", ")
            );
            Check::new("projects", Status::Warning, detail)
        })
    }
}
