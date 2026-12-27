//! `ferro brew bundle`: what a `Brewfile` asks for, installed, checked or written.

use std::path::{Path, PathBuf};

use ferro_brew::brewfile::{self, Brewfile, FormulaEntry, Link, Restart};
use ferro_brew::plan::{self, Mode, Plan, Planner};
use ferro_brew::service::{Manager, State};
use ferro_brew::{BrewError, Lookup, survey};

use crate::brew::today;
use crate::brewaccess::NO_CATALOG;
use crate::{CaskOptions, CaskPlan, Error, Ferro, ServiceAction};

/// A line of a Brewfile that is not as it asks.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct BundleGap {
    pub line: usize,
    pub what: String,
    /// FERRO can do it.
    pub possible: bool,
}

/// What a Brewfile asks for that is not there, or not so.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct BundleNeeds {
    /// To install, or to upgrade.
    pub packages: Vec<String>,
    /// The same for the applications, each with its own places.
    pub casks: Vec<(String, Vec<(String, String)>)>,
    pub gaps: Vec<BundleGap>,
    /// Commands of the shell its author wants run: line, package, command.
    pub commands: Vec<(usize, String, String)>,
}

/// The name in Homebrew's catalog, or `None` when it comes from another source.
fn core_name(name: &str) -> Option<&str> {
    name.strip_prefix("homebrew/core/")
        .or_else(|| (!name.contains('/')).then_some(name))
}

fn is_on(state: &State) -> bool {
    matches!(state, State::Running { .. } | State::Scheduled)
}

impl Ferro {
    /// Where a Brewfile is: the one named, the one of the user, or that of the
    /// current directory.
    pub fn brewfile_path(file: Option<&Path>, global: bool) -> PathBuf {
        match file {
            // `--file=~/Brewfile`: the shell leaves it as it is.
            Some(file) => match file.strip_prefix("~") {
                Ok(rest) => crate::brew::home().join(rest),
                Err(_) => file.to_path_buf(),
            },
            None if global => {
                let named = std::env::var_os("HOMEBREW_BUNDLE_FILE_GLOBAL");
                named.map_or_else(|| crate::brew::home().join(".Brewfile"), PathBuf::from)
            }
            None => std::env::var_os("HOMEBREW_BUNDLE_FILE")
                .map_or_else(|| PathBuf::from("Brewfile"), PathBuf::from),
        }
    }

    pub fn brewfile(&self, path: &Path) -> Result<Brewfile, Error> {
        let text = std::fs::read_to_string(path).map_err(|source| Error::Io {
            action: "read",
            path: path.display().to_string(),
            source,
        })?;
        let place = self.brew_place()?;
        let arm = self.platform.arch == ferro_model::Arch::Aarch64;
        brewfile::parse(&text, place.tag.is_linux(), arm)
            .map_err(|e| BrewError::Refused(format!("{}: {e}", path.display())).into())
    }

    /// What `file` asks for that is not there; `upgrade`: or is not the newest.
    pub fn brew_bundle_needs(&self, file: &Brewfile, upgrade: bool) -> Result<BundleNeeds, Error> {
        let index = self.brew_index()?;
        let place = self.brew_place()?;
        let today = today();
        let system = self.brew_system(&place, Some(&index), &today)?;
        let planner = Planner::new(&index, &system)?;
        let outdated = if upgrade {
            self.brew_outdated()?
        } else {
            Vec::new()
        };
        let mut needs = BundleNeeds::default();
        let mut gap = |line, what: String, possible| {
            needs.gaps.push(BundleGap {
                line,
                what,
                possible,
            });
        };
        for tap in &file.taps {
            if !tap.name.starts_with("homebrew/") {
                gap(
                    tap.line,
                    format!(
                        "tap {}: only Homebrew's own packages are installed",
                        tap.name
                    ),
                    false,
                );
            }
        }
        for entry in &file.formulas {
            let Some(name) = core_name(&entry.name) else {
                gap(
                    entry.line,
                    format!("{}: from another source", entry.name),
                    false,
                );
                continue;
            };
            if !entry.args.is_empty() {
                let what = format!(
                    "{name}: compiled with {}, and FERRO installs compiled packages",
                    entry.args.join(", ")
                );
                gap(entry.line, what, false);
                continue;
            }
            let installed = self.brew_installed(name)?;
            let old = installed
                .as_ref()
                .and_then(|i| outdated.iter().find(|o| o.name == i.keg.name));
            match (&installed, old) {
                (None, _) => {
                    // One that cannot be installed here, or that needs one that cannot,
                    // is said, and does not keep the others back.
                    let refusal = match index.resolve(name)? {
                        Lookup::Unknown if index.is_void()? => Some(NO_CATALOG.to_owned()),
                        Lookup::Unknown => Some("no package of Homebrew has this name".to_owned()),
                        Lookup::Cask(_) => Some("it is an application now".to_owned()),
                        // The packages in its way are unlinked first.
                        Lookup::Formula(formula) | Lookup::Renamed { formula, .. }
                            if !entry.conflicts_with.is_empty() =>
                        {
                            plan::refusal(&formula, &system).map(|e| e.to_string())
                        }
                        Lookup::Formula(_) | Lookup::Renamed { .. } => self
                            .brew_possible(&planner, name)
                            .err()
                            .map(|e| e.to_string()),
                    };
                    if let Some(refusal) = refusal {
                        let name = &[name.to_owned()];
                        let last = self.brew_last_instead(name, Mode::Install);
                        let last = last.map(|last| format!(". {last}")).unwrap_or_default();
                        gap(entry.line, format!("{}: {refusal}{last}", name[0]), false);
                        continue;
                    }
                    gap(entry.line, format!("{name} is not installed"), true);
                    needs.packages.push(name.to_owned());
                }
                // One that stays as it is still is what the file asks for.
                (Some(_), Some(old))
                    if !old.pinned && self.brew_possible(&planner, name).is_ok() =>
                {
                    let what = format!("{name} {} can be {}", old.installed, old.available);
                    gap(entry.line, what, true);
                    needs.packages.push(name.to_owned());
                }
                _ => {}
            }
            if let Some(installed) = &installed {
                if entry.pin && installed.pinned.is_none() {
                    gap(entry.line, format!("{name} is not pinned"), true);
                }
                let wanted = entry.start_service == Some(true)
                    || entry.restart_service.is_some_and(|r| r != Restart::No);
                if wanted && !self.brew_is_on(&installed.keg.name)? {
                    let what = format!("the service of {name} is stopped");
                    gap(entry.line, what, true);
                }
            }
            if let Some(command) = &entry.postinstall
                && (installed.is_none() || old.is_some())
            {
                needs
                    .commands
                    .push((entry.line, name.to_owned(), command.clone()));
            }
        }
        for cask in &file.casks {
            let token = &cask.token;
            if cask
                .tap
                .as_deref()
                .is_some_and(|tap| tap != "homebrew/cask")
            {
                gap(cask.line, format!("{token}: from another source"), false);
                continue;
            }
            let installed = self.cask_installed(token)?;
            let places = cask.args.iter().filter_map(|(key, value)| {
                let place = key.ends_with("dir").then(|| value.as_str()).flatten()?;
                Some((key.clone(), place.to_owned()))
            });
            let places: Vec<(String, String)> = places.collect();
            match &installed {
                None => {
                    let refusal = match self.cask_has(token)? {
                        false => Some("no application of Homebrew has this name".to_owned()),
                        true => self.cask_info(token)?.refusal,
                    };
                    if let Some(refusal) = refusal {
                        gap(cask.line, format!("{token}: {refusal}"), false);
                        continue;
                    }
                    gap(cask.line, format!("{token} is not installed"), true);
                    needs.casks.push((token.clone(), places));
                }
                Some(installed) if upgrade && installed.pinned.is_none() => {
                    let outdated = self.cask_outdated(cask.greedy)?;
                    let Some(old) = outdated.iter().find(|o| o.name == installed.token) else {
                        continue;
                    };
                    let what = format!("{token} {} can be {}", old.installed, old.available);
                    gap(cask.line, what, true);
                    needs.casks.push((token.clone(), places));
                }
                Some(_) => {}
            }
            if let Some(command) = &cask.postinstall
                && needs.casks.iter().any(|(name, _)| name == token)
            {
                let command = (cask.line, token.clone(), command.clone());
                needs.commands.push(command);
            }
        }
        for other in &file.others {
            let what = format!("{} {}: not a package of Homebrew", other.kind, other.name);
            gap(other.line, what, false);
        }
        Ok(needs)
    }

    /// Before a bundle is installed: what would be, and the packages to unlink because
    /// an entry says that they conflict.
    pub fn brew_bundle_plan(
        &mut self,
        file: &Brewfile,
        needs: &BundleNeeds,
    ) -> Result<Plan, Error> {
        if needs.packages.is_empty() {
            return Ok(Plan::default());
        }
        let mut unlinked = Vec::new();
        for entry in &file.formulas {
            let wanted =
                core_name(&entry.name).is_some_and(|n| needs.packages.iter().any(|p| p == n));
            for name in entry.conflicts_with.iter().filter(|_| wanted) {
                if self.brew_installed(name)?.is_some_and(|i| i.linked) {
                    self.brew_link(name, false, false)?;
                    unlinked.push(name);
                }
            }
        }
        let plan = self.brew_plan(&needs.packages, Mode::Install);
        if plan.is_err() {
            // Nothing takes their place.
            for name in unlinked {
                self.brew_link(name, true, false)?;
            }
        }
        plan
    }

    /// What installing the applications of a bundle that go to the same places comes to.
    pub fn brew_bundle_casks(
        &self,
        casks: &[(String, Vec<(String, String)>)],
        options: &CaskOptions,
    ) -> Result<Vec<(CaskPlan, CaskOptions)>, Error> {
        let mut plans = Vec::new();
        for (token, places) in casks {
            let mut options = options.clone();
            options.places.clone_from(places);
            let mode = match self.cask_installed(token)? {
                Some(_) => Mode::Upgrade,
                None => Mode::Install,
            };
            let plan = self.cask_plan(std::slice::from_ref(token), mode, &options)?;
            plans.push((plan, options));
        }
        Ok(plans)
    }

    /// Once the packages of a bundle are there: links, pins, services, version files.
    /// `changed`: the packages just installed. Returns what was done or could not be.
    pub fn brew_bundle_settle(
        &mut self,
        path: &Path,
        file: &Brewfile,
        changed: &[String],
    ) -> Result<Vec<String>, Error> {
        let mut said = Vec::new();
        for entry in &file.formulas {
            let Some(name) = core_name(&entry.name) else {
                continue;
            };
            let Some(installed) = self.brew_installed(name)? else {
                continue;
            };
            let name = installed.keg.name.clone();
            let link = match entry.link {
                Some(Link::No) if installed.linked => Some((false, false)),
                Some(Link::Yes) if !installed.linked => Some((true, false)),
                Some(Link::Overwrite) if !installed.linked => Some((true, true)),
                _ => None,
            };
            if let Some((link, force)) = link {
                self.brew_link(&name, link, force)?;
                said.push(format!(
                    "{name} {}",
                    if link { "linked" } else { "unlinked" }
                ));
            }
            if entry.pin && installed.pinned.is_none() {
                self.brew_pin(&name, true)?;
                said.push(format!("{name} pinned"));
            }
            if let Some(action) = self.brew_bundle_service(entry, &name, changed)? {
                match self.brew_service(&name, action) {
                    Ok(messages) => {
                        said.push(format!("the service of {name} is started"));
                        said.extend(messages);
                    }
                    Err(error) => said.push(format!("the service of {name}: {error}")),
                }
            }
            if let Some(version_file) = &entry.version_file {
                let beside = path.parent().unwrap_or(Path::new(""));
                let target = beside.join(version_file);
                let version = installed.keg.version.split('_').next().unwrap_or_default();
                std::fs::write(&target, format!("{version}\n")).map_err(|source| Error::Io {
                    action: "write",
                    path: target.display().to_string(),
                    source,
                })?;
            }
        }
        Ok(said)
    }

    fn brew_bundle_service(
        &self,
        entry: &FormulaEntry,
        name: &str,
        changed: &[String],
    ) -> Result<Option<ServiceAction>, Error> {
        let changed = changed.iter().any(|c| c == name);
        let restart = match entry.restart_service {
            Some(Restart::Always) => true,
            Some(Restart::Changed) => changed,
            Some(Restart::No) | None => false,
        };
        if restart {
            return Ok(Some(ServiceAction::Restart));
        }
        let wanted = entry.start_service == Some(true)
            || entry.restart_service.is_some_and(|r| r != Restart::No);
        if !wanted {
            return Ok(None);
        }
        Ok((!self.brew_is_on(name)?).then_some(ServiceAction::Start))
    }

    /// Whether the service of a package runs, or waits for its time.
    fn brew_is_on(&self, name: &str) -> Result<bool, Error> {
        let manager = Manager::for_system(&self.brew_place()?.prefix, &crate::brew::home());
        Ok(is_on(&manager.state(name)))
    }

    /// A Brewfile of what is installed here.
    pub fn brew_bundle_dump(&self) -> Result<String, Error> {
        let place = self.brew_place()?;
        let index = self.brew_known()?;
        let survey = survey::survey(&place.as_homebrew(), index.as_ref(), &today())?;
        let running: Vec<String> = self
            .brew_services()?
            .into_iter()
            .filter(|s| is_on(&s.state))
            .map(|s| s.name)
            .collect();
        Ok(brewfile::dump(&survey, &running))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_packages_of_homebrew_are_named_shortly() {
        assert_eq!(core_name("jq"), Some("jq"));
        assert_eq!(core_name("homebrew/core/jq"), Some("jq"));
        assert_eq!(core_name("someone/tools/jq"), None);
    }
}
