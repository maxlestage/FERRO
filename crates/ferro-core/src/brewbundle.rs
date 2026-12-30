//! `ferro brew bundle`: what a `Brewfile` asks for, installed, checked or written.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use ferro_brew::brewfile::{
    self, Brewfile, Dumped, FormulaEntry, Link, OtherEntry, Restart, Trusted,
};
use ferro_brew::cask::Greedy;
use ferro_brew::index::Index;
use ferro_brew::plan::{self, Mode, Plan, Planner};
use ferro_brew::service::{Manager, State};
use ferro_brew::{BrewError, CaskLookup, Installed, Lookup, caskroom, survey};

use crate::brew::{RUNTIME, home, needing, today};
use crate::brewaccess::NO_CATALOG;
use crate::brewnear;
use crate::brewneeds::Node;
use crate::brewothers::{self, Here, OtherStep};
use crate::othertap::full_name;
use crate::{CaskOptions, CaskPlan, Error, Ferro, Kind, Look, ServiceAction};

/// A line of a Brewfile that is not as it asks.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct BundleGap {
    pub line: usize,
    pub what: String,
    /// FERRO can do it.
    pub possible: bool,
}

/// An application of a Brewfile to install, or to upgrade, as its line asks.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct BundleCask {
    pub line: usize,
    pub name: String,
    /// Where it goes (`appdir`, `fontdir`…), and its languages.
    pub places: Vec<(String, String)>,
    /// `require_sha: true`: not without a digest to check it by.
    pub require_digest: bool,
    /// `no_binaries: true`: without the commands it has for the terminal.
    pub no_commands: bool,
    /// `force: true`: what has its place is put aside.
    pub replace: bool,
}

/// What a Brewfile asks for that is not there, or not so.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct BundleNeeds {
    /// To install, or to upgrade.
    pub packages: Vec<String>,
    /// The same for the applications.
    pub casks: Vec<BundleCask>,
    pub gaps: Vec<BundleGap>,
    /// What is only for another system.
    pub skipped: Vec<BundleGap>,
    /// Commands of the shell its author wants run: line, package, command.
    pub commands: Vec<(usize, String, String)>,
}

/// What a Brewfile that is written has.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BundleDump {
    pub taps: bool,
    pub formulas: bool,
    pub casks: bool,
    /// Says that a service which runs is to be started.
    pub services: bool,
    /// Says above each what it is.
    pub describe: bool,
}

/// The Brewfile of the user, `~/.Brewfile` unless Homebrew's directory for its settings is
/// there: `config` is `$XDG_CONFIG_HOME`.
fn own_brewfile(home: &Path, config: Option<PathBuf>) -> PathBuf {
    let settings = config.map_or_else(|| home.join(".homebrew"), |c| c.join("homebrew"));
    let (there, usual) = (settings.join("Brewfile"), home.join(".Brewfile"));
    match settings.is_dir() && (there.exists() || !usual.exists()) {
        true => there,
        false => usual,
    }
}

fn described(index: &Index, kind: Kind, name: &str) -> Option<(String, String)> {
    let found = match kind {
        Kind::Package => match index.resolve(core_name(name)?).ok()? {
            Lookup::Formula(formula) | Lookup::Renamed { formula, .. } => {
                (formula.name, formula.description)
            }
            _ => return None,
        },
        Kind::Cask => match index.resolve_cask(name).ok()? {
            CaskLookup::Cask(cask) | CaskLookup::Renamed { cask, .. } => {
                (cask.token, cask.description)
            }
            _ => return None,
        },
    };
    Some(found)
}

/// The name in Homebrew's catalog, or `None` when it comes from another source.
fn core_name(name: &str) -> Option<&str> {
    name.strip_prefix("homebrew/core/")
        .or_else(|| (!name.contains('/')).then_some(name))
}

/// Those of `file` whose commands stay out of the prefix (`link: false`), as a plan is told.
fn apart(index: &Index, file: &Brewfile) -> Result<Vec<(String, bool)>, Error> {
    let mut apart = Vec::new();
    for entry in file.formulas.iter().filter(|e| e.link == Some(Link::No)) {
        let Some(name) = core_name(&entry.name) else {
            continue;
        };
        if let Lookup::Formula(formula) | Lookup::Renamed { formula, .. } = index.resolve(name)? {
            apart.push((formula.name, false));
        }
    }
    Ok(apart)
}

fn is_on(state: &State) -> bool {
    matches!(state, State::Running { .. } | State::Scheduled)
}

/// The options of `brew install` with which a compiled package is the same as without them.
const SAME: [&str; 6] = [
    "force",
    "force-bottle",
    "ignore-dependencies",
    "overwrite",
    "quiet",
    "verbose",
];

impl Ferro {
    /// Where a Brewfile is: the one named, the one of the user, or that of the
    /// current directory.
    pub fn brewfile_path(&self, file: Option<&Path>, global: bool) -> PathBuf {
        match file {
            // `--file=~/Brewfile`: the shell leaves it as it is.
            Some(file) => match file.strip_prefix("~") {
                Ok(rest) => crate::brew::home().join(rest),
                Err(_) => file.to_path_buf(),
            },
            None if global => match self.brew_settings().get("BUNDLE_FILE_GLOBAL") {
                Some(named) => PathBuf::from(named),
                _ => {
                    let config = std::env::var_os("XDG_CONFIG_HOME").filter(|c| !c.is_empty());
                    own_brewfile(&crate::brew::home(), config.map(PathBuf::from))
                }
            },
            None => (self.brew_settings().get("BUNDLE_FILE"))
                .map_or_else(|| PathBuf::from("Brewfile"), PathBuf::from),
        }
    }

    /// What a Brewfile has, that of the standard input for `-`.
    pub fn brewfile_text(path: &Path) -> Result<String, Error> {
        let text = match path == Path::new("-") {
            true => std::io::read_to_string(std::io::stdin()),
            false => std::fs::read_to_string(path),
        };
        text.map_err(|source| Error::Io {
            action: "read",
            path: path.display().to_string(),
            source,
        })
    }

    pub fn brewfile(&self, path: &Path) -> Result<Brewfile, Error> {
        let text = Ferro::brewfile_text(path)?;
        let place = self.brew_place()?;
        let arm = self.platform.arch == ferro_model::Arch::Aarch64;
        brewfile::parse(&text, place.tag.is_linux(), arm)
            .map_err(|e| BrewError::Refused(format!("{}: {e}", path.display())).into())
    }

    /// Adds the sources that `file` names, for what comes from them to be found. Those that
    /// cannot be are returned, with the reason.
    pub fn brew_bundle_taps(&mut self, file: &Brewfile) -> Result<Vec<String>, Error> {
        let mut refused = Vec::new();
        let known = match file.taps.is_empty() {
            true => Vec::new(),
            false => self.brew_status()?.survey.taps,
        };
        for tap in &file.taps {
            let name = &tap.name;
            let is_here = known.iter().any(|t| t.path.is_some() && t.name == *name);
            if name.starts_with("homebrew/") || is_here || self.brew_tap_is_added(name) {
                continue;
            }
            if let Err(error) = self.brew_tap_add(name, tap.url.as_deref()) {
                refused.push(error.to_string());
            }
        }
        Ok(refused)
    }

    /// `file` with the full names of what only a source that was added has.
    pub fn brew_bundle_in_full(&self, file: &Brewfile) -> Result<Brewfile, Error> {
        let mut file = file.clone();
        let names: Vec<String> = file.formulas.iter().map(|f| f.name.clone()).collect();
        for (entry, name) in file.formulas.iter_mut().zip(self.brew_in_full(&names)?) {
            entry.name = name;
        }
        let tokens: Vec<String> = file.casks.iter().map(|c| c.token.clone()).collect();
        for (cask, name) in file.casks.iter_mut().zip(self.brew_in_full(&tokens)?) {
            if let (None, Some((tap, _))) = (&cask.tap, full_name(&name)) {
                cask.tap = Some(tap);
            }
        }
        Ok(file)
    }

    /// What `file` asks for that is not there; `upgrade`: or is not the newest.
    pub fn brew_bundle_needs(
        &self,
        file: &Brewfile,
        upgrade: impl Fn(&str) -> bool,
    ) -> Result<BundleNeeds, Error> {
        let index = self.brew_index()?;
        let place = self.brew_place()?;
        let today = today();
        let mut system = self.brew_system(&place, Some(&index), &today)?;
        system.moving.extend(apart(&index, file)?);
        let planner = Planner::new(&index, &system)?;
        let mut outdated = match file.formulas.iter().any(|entry| upgrade(&entry.name)) {
            true => self.brew_outdated()?,
            false => Vec::new(),
        };
        outdated.retain(|old| {
            let entries = file.formulas.iter().filter(|entry| upgrade(&entry.name));
            let mut names = entries.filter_map(|entry| core_name(&entry.name));
            names.any(|name| self.brew_name(name).is_ok_and(|name| name == old.name))
        });
        let mut needs = BundleNeeds::default();
        let mut gap = |line, what: String, possible| {
            needs.gaps.push(BundleGap {
                line,
                what,
                possible,
            });
        };
        // What another one installed from there is there all the same.
        let here = match file.taps.is_empty() {
            true => Vec::new(),
            false => survey::survey(&place.as_homebrew(), Some(&index), &today)?.taps,
        };
        let has = |tap: &str| here.iter().any(|t| t.path.is_some() && t.name == tap);
        for tap in &file.taps {
            if !tap.name.starts_with("homebrew/")
                && !has(&tap.name)
                && !self.brew_tap_is_added(&tap.name)
            {
                gap(tap.line, format!("tap {} is not added", tap.name), true);
            }
        }
        let file = &self.brew_bundle_in_full(file)?;
        // What another tap has that is newer.
        let is_there = |kind: Kind, name: &str| {
            let of = |named: &str| named.rsplit('/').next() == Some(name) && upgrade(named);
            match kind {
                Kind::Cask => file.casks.iter().any(|cask| of(&cask.token)),
                _ => file.formulas.iter().any(|entry| of(&entry.name)),
            }
        };
        let look = Look {
            wanted: &is_there,
            greedy: Greedy::default(),
            ask: true,
        };
        let newer = self.brew_elsewhere(&look)?.newer;
        let newer_of = |kind: Kind, name: &str| {
            let mut newer = newer.iter();
            newer.find(|one| one.kind == kind && one.name == name && !one.pinned)
        };
        for entry in &file.formulas {
            let before = needs.packages.len();
            let core = core_name(&entry.name);
            let name = core.unwrap_or(&entry.name);
            // One left halfway is installed again, as if it was not there.
            let installed = self.brew_installed(name)?.filter(|here| !here.halfway);
            // How it was compiled is not looked at once it is there, by Homebrew either.
            let args = entry.args.iter().map(String::as_str);
            let compiled: Vec<&str> = args.filter(|arg| !SAME.contains(arg)).collect();
            if installed.is_none() && !compiled.is_empty() {
                let what = format!(
                    "{name}: compiled with {}, and FERRO installs compiled packages",
                    compiled.join(", ")
                );
                gap(entry.line, what, false);
                continue;
            }
            let old = installed
                .as_ref()
                .and_then(|i| outdated.iter().find(|o| o.name == i.keg.name));
            let theirs = installed.as_ref().filter(|here| !plan::is_published(here));
            // One to pin is held at the version that is there.
            let theirs = theirs.filter(|_| !entry.pin);
            let theirs = theirs.and_then(|here| newer_of(Kind::Package, &here.keg.name));
            if let Some(newer) = theirs {
                let what = format!("{name} {} can be {}", newer.installed, newer.available);
                gap(entry.line, what, true);
                needs.packages.push(newer.full_name());
            }
            match (&installed, old) {
                (None, _) if core.is_none() => {
                    let names = [name.to_owned()];
                    if let Err(error) = self.brew_plan(&names, Mode::Install) {
                        let why = crate::brewtaps::reason(&error);
                        gap(entry.line, refused(name, &why), false);
                        continue;
                    }
                    gap(entry.line, format!("{name} is not installed"), true);
                    needs.packages.push(name.to_owned());
                }
                (None, _) => {
                    // One that cannot be installed here, or that needs one that cannot,
                    // is said, and does not keep the others back.
                    let refusal = match index.resolve(name)? {
                        Lookup::Unknown if index.is_void()? => Some(NO_CATALOG.to_owned()),
                        Lookup::Unknown => Some(unknown(&index, name, "package")),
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
                        gap(entry.line, refused(&name[0], &refusal) + &last, false);
                        continue;
                    }
                    gap(entry.line, format!("{name} is not installed"), true);
                    needs.packages.push(name.to_owned());
                }
                // One that stays as it is still is what the file asks for.
                (Some(_), Some(old))
                    if !old.pinned && !entry.pin && self.brew_possible(&planner, name).is_ok() =>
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
                if let Some(link) = self.brew_bundle_link(Some(&index), entry, installed)? {
                    let is = if link { "is not linked" } else { "is linked" };
                    gap(entry.line, format!("{name} {is}"), true);
                }
                let wanted = entry.start_service == Some(true)
                    || entry.restart_service.is_some_and(|r| r != Restart::No);
                if wanted && !self.brew_is_on(&installed.keg.name)? {
                    let what = format!("the service of {name} is stopped");
                    gap(entry.line, what, true);
                }
            }
            if let Some(command) = &entry.postinstall
                && needs.packages.len() > before
            {
                needs
                    .commands
                    .push((entry.line, name.to_owned(), command.clone()));
            }
        }
        for cask in &file.casks {
            let tap = cask.tap.as_deref().filter(|tap| *tap != "homebrew/cask");
            let token = &match tap {
                Some(_) => cask.full_name(),
                None => cask.token.clone(),
            };
            let installed = self.cask_installed(token)?.filter(|here| !here.halfway);
            let places = cask.args.iter().filter_map(|(key, value)| {
                if key == "language" {
                    return Some(("languages".to_owned(), value.as_str()?.to_owned()));
                }
                let place = key.ends_with("dir").then(|| value.as_str()).flatten()?;
                Some((key.clone(), place.to_owned()))
            });
            let is = |key: &str, value: bool| cask.args.get(key) == Some(&value.into());
            let wanted = |name: String| BundleCask {
                line: cask.line,
                name,
                places: places.clone().collect(),
                require_digest: is("require_sha", true),
                no_commands: is("no_binaries", true) || is("binaries", false),
                replace: is("force", true),
            };
            match &installed {
                None => {
                    let refusal = match self.cask_has(token)? {
                        _ if tap.is_some() => match self.cask_info(token) {
                            Ok(info) => info.refusal,
                            Err(error) => Some(crate::brewtaps::reason(&error)),
                        },
                        false => Some(match index.resolve(token)? {
                            Lookup::Formula(_) => {
                                format!("it is a package, not an application: `brew \"{token}\"`")
                            }
                            _ => unknown(&index, token, "application"),
                        }),
                        true => self.cask_info(token)?.refusal,
                    };
                    if let Some(refusal) = refusal {
                        let info = self.cask_info(token).ok().filter(|_| place.tag.is_linux());
                        if info.is_some_and(|info| ferro_brew::cask::is_only_for_macos(&info.cask))
                        {
                            needs.skipped.push(BundleGap {
                                line: cask.line,
                                what: format!("{token} is only for macOS"),
                                possible: false,
                            });
                            continue;
                        }
                        gap(cask.line, refused(token, &refusal), false);
                        continue;
                    }
                    gap(cask.line, format!("{token} is not installed"), true);
                    needs.casks.push(wanted(token.clone()));
                }
                Some(installed) if installed.other_tap().is_some() => {
                    let newer = newer_of(Kind::Cask, &installed.token);
                    if let Some(newer) = newer.filter(|_| !cask.pin) {
                        let what =
                            format!("{token} {} can be {}", newer.installed, newer.available);
                        gap(cask.line, what, true);
                        needs.casks.push(wanted(newer.full_name()));
                    }
                }
                Some(installed) if upgrade(token) && installed.pinned.is_none() && !cask.pin => {
                    let outdated = self.cask_outdated(cask.greedy)?;
                    if let Some(old) = outdated.iter().find(|o| o.name == installed.token) {
                        let what = format!("{token} {} can be {}", old.installed, old.available);
                        gap(cask.line, what, true);
                        needs.casks.push(wanted(token.clone()));
                    }
                }
                Some(_) => {}
            }
            if cask.pin && installed.is_some_and(|here| here.pinned.is_none()) {
                gap(cask.line, format!("{token} is not pinned"), true);
            }
            if let Some(command) = &cask.postinstall
                && needs.casks.iter().any(|wanted| wanted.line == cask.line)
            {
                let command = (cask.line, token.clone(), command.clone());
                needs.commands.push(command);
            }
        }
        // Those of other programs, and the packages that have these programs.
        for (entry, step) in self.brew_others(file, false)? {
            let what = format!("{} {}", entry.kind, entry.name);
            let left = match step {
                Ok(_) => None,
                Err(Lacks::Why(why)) => Some(why),
                Err(Lacks::Program) => self.brew_other_program(entry, file, &planner, &mut needs),
            };
            needs.gaps.push(match left {
                None => BundleGap {
                    line: entry.line,
                    what: format!("{what} is not installed"),
                    possible: true,
                },
                Some(why) => BundleGap {
                    line: entry.line,
                    what: format!("{what}: {why}"),
                    possible: false,
                },
            });
        }
        // As the file is read.
        needs.gaps.sort_by_key(|gap| gap.line);
        Ok(needs)
    }

    /// Where the programs that install the other entries are looked for: those of the user, then
    /// those that FERRO installed.
    fn brew_other_path(&self) -> Result<Vec<PathBuf>, Error> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut path: Vec<PathBuf> = std::env::split_paths(&path).collect();
        path.push(self.brew_place()?.prefix.root().join("bin"));
        path.push(self.paths.bin());
        Ok(path)
    }

    /// The entries of `file` that other programs install, and that are not here: each with what
    /// installs it. `newer`: those that are here too, to be brought up to date.
    fn brew_others<'a>(&self, file: &'a Brewfile, newer: bool) -> Result<Vec<Other<'a>>, Error> {
        let path = self.brew_other_path()?;
        let modules = self.brew_place()?.prefix.root().join("lib/node_modules");
        let mut known: HashMap<&str, Known> = HashMap::new();
        let mut sources = None;
        let mut all = Vec::new();
        for entry in &file.others {
            let kind = entry.kind.as_str();
            let (program, here) = known.entry(kind).or_insert_with(|| {
                let program = brewothers::program(kind, &path);
                let here = program.as_deref().map(|p| brewothers::installed(kind, p));
                let mut here = here.unwrap_or_else(|| Ok(Vec::new()));
                if let ("npm", Ok(here)) = (kind, &mut here) {
                    // Where the Node.js of Homebrew puts them.
                    here.extend(brewothers::modules(&modules));
                }
                (program, here)
            });
            let here = match here {
                Ok(here) => here,
                Err(why) => {
                    let why = format!("what {kind} has here is not known: {why}");
                    all.push((entry, Err(Lacks::Why(why))));
                    continue;
                }
            };
            let there = brewothers::is_there(entry, here);
            if there && !newer {
                continue;
            }
            let program = program.as_deref();
            let ways = brewothers::ways(entry, there).and_then(|ways| {
                let first = match program {
                    // Where it comes from is known already, or has to be.
                    Some(program) if kind == "flatpak" && !there => {
                        let sources = sources.get_or_insert_with(|| brewothers::sources(program));
                        brewothers::remote(entry, sources)?
                    }
                    _ => None,
                };
                let first = first.map(|way| vec![way]);
                Ok(first.into_iter().chain([ways]))
            });
            let steps = match (ways, program) {
                (Err(why), _) => Err(Lacks::Why(why)),
                (_, None) => Err(Lacks::Program),
                (Ok(all), Some(program)) => Ok(all
                    .map(|ways| OtherStep {
                        line: entry.line,
                        kind: kind.to_owned(),
                        name: entry.name.clone(),
                        program: program.to_owned(),
                        ways,
                    })
                    .collect()),
            };
            all.push((entry, steps));
        }
        Ok(all)
    }

    /// Has the program that installs `entry` installed with the packages of `file`; `Some`: why
    /// it cannot be.
    fn brew_other_program(
        &self,
        entry: &OtherEntry,
        file: &Brewfile,
        planner: &Planner<'_>,
        needs: &mut BundleNeeds,
    ) -> Option<String> {
        let Some(package) = brewothers::package(&entry.kind) else {
            // An application of the file may have it.
            let has = |cask: &brewfile::CaskEntry| {
                let editors = ["visual-studio-code", "vscodium", "cursor"];
                let token = cask.token.split('@').next().unwrap_or_default();
                entry.kind == "vscode" && editors.contains(&token)
            };
            return (!file.casks.iter().any(has)).then(|| brewothers::no_program(&entry.kind));
        };
        let listed = file.formulas.iter().map(|entry| entry.name.as_str());
        let mut coming = listed.chain(needs.packages.iter().map(String::as_str));
        if coming.any(|name| name == package) {
            return None;
        }
        match self.brew_possible(planner, package) {
            Ok(()) => needs.packages.push(package.to_owned()),
            Err(error) => return Some(format!("{package}, which installs it, cannot be: {error}")),
        }
        None
    }

    /// What other programs have to install, once the packages and the applications of `file` are
    /// here. `newer`: or to bring up to date. Then what is left to the user.
    pub fn brew_bundle_others(
        &self,
        file: &Brewfile,
        newer: bool,
    ) -> Result<(Vec<OtherStep>, Vec<BundleGap>), Error> {
        let (mut steps, mut gaps): (Vec<OtherStep>, _) = (Vec::new(), Vec::new());
        for (entry, step) in self.brew_others(file, newer)? {
            let why = match step {
                Ok(all) => {
                    steps.extend(all);
                    continue;
                }
                Err(Lacks::Why(why)) => why,
                Err(Lacks::Program) => brewothers::no_program(&entry.kind),
            };
            gaps.push(BundleGap {
                line: entry.line,
                what: format!("{} {}: {why}", entry.kind, entry.name),
                possible: false,
            });
        }
        Ok((steps, gaps))
    }

    /// The lines of a Brewfile for what other programs installed here, of these kinds. Refused
    /// when one does not say it: a list without them would look whole.
    pub fn brew_bundle_dump_others(&self, kinds: impl Fn(&str) -> bool) -> Result<String, Error> {
        let path = self.brew_other_path()?;
        let mut text = String::new();
        for kind in brewothers::KINDS.into_iter().filter(|kind| kinds(kind)) {
            let Some(program) = brewothers::program(kind, &path) else {
                continue;
            };
            match brewothers::installed(kind, &program) {
                Ok(here) => {
                    // It comes with some Node.js.
                    let own = |here: &Here| kind != "npm" || here.name != "corepack";
                    for here in here.into_iter().filter(own) {
                        text.push_str(&brewothers::line(kind, &here, brewfile::quoted));
                        text.push('\n');
                    }
                }
                Err(why) => {
                    return Err(BrewError::Refused(format!(
                        "what {kind} has here is not known, and nothing is written ({why}): \
                         `--no-{kind}` leaves it out"
                    ))
                    .into());
                }
            }
        }
        Ok(text)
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
            let name = core_name(&entry.name).unwrap_or(&entry.name);
            let wanted = needs.packages.iter().any(|package| package == name);
            for name in entry.conflicts_with.iter().filter(|_| wanted) {
                if self.brew_installed(name)?.is_some_and(|i| i.linked) {
                    self.brew_link(name, false, false)?;
                    unlinked.push(name);
                }
            }
        }
        // Those whose commands stay out of the prefix are in nobody's way.
        let apart = apart(&self.brew_index()?, file)?;
        let before = self.brew_moving.clone();
        self.brew_moving.extend(apart);
        let plan = self.brew_plan(&needs.packages, Mode::Install);
        self.brew_moving = before;
        if plan.is_err() {
            // Nothing takes their place.
            for name in unlinked {
                self.brew_link(name, true, false)?;
            }
        }
        plan
    }

    /// What installing an application of a bundle comes to, and with what. One that is there
    /// already, and the same, is taken over, as Homebrew does.
    pub fn brew_bundle_cask(
        &self,
        cask: &BundleCask,
        options: &CaskOptions,
    ) -> Result<(CaskPlan, CaskOptions), Error> {
        let mode = match self.cask_installed(&cask.name)? {
            Some(_) => Mode::Upgrade,
            None => Mode::Install,
        };
        let options = CaskOptions {
            places: cask.places.clone(),
            require_digest: options.require_digest || cask.require_digest,
            no_commands: options.no_commands || cask.no_commands,
            adopt: mode == Mode::Install && !cask.replace,
            replace: cask.replace,
            ..options.clone()
        };
        let plan = self.cask_plan(std::slice::from_ref(&cask.name), mode, &options)?;
        Ok((plan, options))
    }

    /// Once the packages of a bundle are there: links, pins, services, version files.
    /// `changed`: the packages just installed. Returns what was done, and what could not be,
    /// which does not keep the rest back.
    pub fn brew_bundle_settle(
        &mut self,
        file: &Brewfile,
        changed: &[String],
    ) -> Result<(Vec<String>, Vec<BundleGap>), Error> {
        let index = self.brew_known().ok().flatten();
        let mut said = Vec::new();
        let mut left = Vec::new();
        self.brew_bundle_ask_for(file)?;
        for entry in &file.formulas {
            let name = core_name(&entry.name).unwrap_or(&entry.name);
            let Some(installed) = self.brew_installed(name)? else {
                continue;
            };
            let name = installed.keg.name.clone();
            let mut could_not = |what: &str, error: &dyn std::fmt::Display| {
                left.push(BundleGap {
                    line: entry.line,
                    what: format!("{name} is not {what}: {error}"),
                    possible: false,
                });
            };
            if let Some(link) = self.brew_bundle_link(index.as_ref(), entry, &installed)? {
                let what = if link { "linked" } else { "unlinked" };
                match self.brew_link(&name, link, entry.link == Some(Link::Overwrite)) {
                    Ok(_) => said.push(format!("{name} {what}")),
                    Err(error) => could_not(what, &error),
                }
            }
            if entry.pin && installed.pinned.is_none() {
                match self.brew_pin(&name, true) {
                    Ok(_) => said.push(format!("{name} pinned")),
                    Err(error) => could_not("pinned", &error),
                }
            }
            if let Some(action) = self.brew_bundle_service(entry, &name, changed)? {
                match self.brew_service(&name, action) {
                    Ok(messages) => {
                        said.push(format!("the service of {name} is started"));
                        said.extend(messages.unwrap_or_default());
                    }
                    Err(error) => left.push(BundleGap {
                        line: entry.line,
                        what: format!("the service of {name}: {error}"),
                        possible: false,
                    }),
                }
            }
            if let Some(version_file) = &entry.version_file {
                // Where the command runs, wherever the Brewfile is.
                let (version, _) = ferro_brew::version::split(&installed.keg.version);
                if let Err(error) = std::fs::write(version_file, format!("{version}\n")) {
                    left.push(BundleGap {
                        line: entry.line,
                        what: format!("{version_file} cannot be written: {error}"),
                        possible: false,
                    });
                }
            }
        }
        for cask in file.casks.iter().filter(|cask| cask.pin) {
            let name = cask.full_name();
            let here = self.cask_installed(&name)?.filter(|here| !here.halfway);
            if here.is_none_or(|here| here.pinned.is_some()) {
                continue;
            }
            match self.cask_pin(&name, true) {
                Ok(here) => said.push(format!("{} pinned", here.token)),
                Err(error) => left.push(BundleGap {
                    line: cask.line,
                    what: format!("{name} is not pinned: {error}"),
                    possible: false,
                }),
            }
        }
        Ok((said, left))
    }

    /// Whether what `entry` lists is to be linked, or unlinked; nothing when it is as it should
    /// be. One that says nothing of it is linked, unless it is not by default: that one stays
    /// as its user left it.
    fn brew_bundle_link(
        &self,
        index: Option<&Index>,
        entry: &FormulaEntry,
        here: &Installed,
    ) -> Result<Option<bool>, Error> {
        let name = &here.keg.name;
        let link = match (entry.link, index) {
            (Some(link), _) => link != Link::No,
            (None, Some(index)) if plan::is_published(here) => {
                let formula = index.get(name)?;
                if formula.is_none_or(|formula| formula.keg_only.is_some()) {
                    return Ok(None);
                }
                true
            }
            (None, _) => return Ok(None),
        };
        // What macOS has is never hidden: nothing is left to do.
        let as_it_is = link == here.linked || link && self.brew_not_linked(name, true)?.is_some();
        Ok((!as_it_is).then_some(link))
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

    /// What a Brewfile lists was asked for, even when it was there already for another one:
    /// it does not go with it.
    pub fn brew_bundle_ask_for(&mut self, file: &Brewfile) -> Result<(), Error> {
        self.lock()?;
        let prefix = self.brew_place()?.prefix;
        for name in file.formulas.iter() {
            let name = core_name(&name.name).unwrap_or(&name.name);
            let Some(mut here) = self.brew_installed(name)? else {
                continue;
            };
            if !here.receipt.on_request() {
                here.receipt.set_on_request(true);
                here.receipt.write(&here.keg.path)?;
            }
        }
        for cask in &file.casks {
            if let Some(here) = self.cask_installed(&cask.token)?
                && !here.on_request
            {
                caskroom::ask_for(&prefix, &here.token, true)?;
            }
        }
        Ok(())
    }

    /// The packages, then the applications, that a Brewfile does not list, and that nothing it
    /// lists needs.
    pub fn brew_bundle_extra(&self, file: &Brewfile) -> Result<[Vec<String>; 2], Error> {
        let index = self.brew_known().ok().flatten();
        let needs: HashMap<Node, Vec<Node>> =
            self.needs_here(index.as_ref())?.into_iter().collect();
        let mut waiting = Vec::new();
        for entry in &file.formulas {
            // Under the name it has here, whatever its source.
            let name = entry.name.rsplit('/').next().unwrap_or_default();
            let here = self.brew_installed(name)?;
            waiting.extend(here.map(|here| (Kind::Package, here.keg.name)));
        }
        for cask in &file.casks {
            let here = self.cask_installed(&cask.token)?;
            waiting.extend(here.map(|here| (Kind::Cask, here.token)));
        }
        // What something says it needs, as Homebrew writes it beside the package.
        let prefix = self.brew_place()?.prefix;
        for name in prefix.names() {
            if prefix
                .kegs(&name)
                .iter()
                .any(|keg| !needing(keg).is_empty())
            {
                waiting.push((Kind::Package, name));
            }
        }
        // What installs the others of its lines.
        for other in &file.others {
            let manager = match other.kind.as_str() {
                "cargo" => "rust",
                "npm" => "node",
                kind => kind,
            };
            waiting.push((Kind::Package, manager.to_owned()));
        }
        // What this Linux is too old to give, that no receipt names.
        if self.brew_place()?.tag.is_linux() && self.brew_lacks().any() {
            waiting.extend(RUNTIME.map(|name| (Kind::Package, name.to_owned())));
        }
        let mut kept: HashSet<Node> = HashSet::new();
        while let Some(node) = waiting.pop() {
            if let Some(needs) = needs.get(&node).filter(|_| !kept.contains(&node)) {
                waiting.extend(needs.iter().cloned());
            }
            kept.insert(node);
        }
        let mut extra = [Vec::new(), Vec::new()];
        for (kind, name) in needs.into_keys().filter(|node| !kept.contains(node)) {
            extra[usize::from(kind == Kind::Cask)].push(name);
        }
        extra.iter_mut().for_each(|names| names.sort());
        Ok(extra)
    }

    /// The variables that have a command find what a Brewfile lists before anything else:
    /// the commands, and for those that compile, the headers and the libraries of what is not
    /// linked in the prefix.
    pub fn brew_bundle_environment(
        &self,
        file: &Brewfile,
    ) -> Result<Vec<(&'static str, String)>, Error> {
        let prefix = self.brew_place()?.prefix;
        let mut listed: Vec<Installed> = Vec::new();
        for entry in &file.formulas {
            let name = entry.name.rsplit('/').next().unwrap_or_default();
            listed.extend(self.brew_installed(name)?);
        }
        let mut path = Vec::new();
        let [mut packages, mut roots] = [Vec::new(), Vec::new()];
        let [mut headers, mut libraries] = [Vec::new(), Vec::new()];
        for package in &listed {
            let opt = prefix.opt(&package.keg.name);
            path.extend(["bin", "sbin"].map(|directory| opt.join(directory)));
            packages.extend(["lib/pkgconfig", "share/pkgconfig"].map(|d| opt.join(d)));
            if package.linked {
                continue;
            }
            if opt.join("include").is_dir() {
                headers.push(format!("-I{}", opt.join("include").display()));
            }
            if opt.join("lib").is_dir() {
                libraries.push(format!("-L{}", opt.join("lib").display()));
            }
            roots.push(opt);
        }
        path.extend(["bin", "sbin"].map(|directory| prefix.root().join(directory)));
        roots.push(prefix.root().to_path_buf());
        // Before what the variable has already.
        let before = |name: &'static str, mut directories: Vec<PathBuf>, separator: &str| {
            directories.retain(|directory| directory.is_dir());
            let mut words: Vec<String> = Vec::new();
            let there = std::env::var(name).unwrap_or_default();
            let there = there.split(separator).map(str::to_owned);
            let own = directories.iter().map(|d| d.display().to_string());
            for word in own.chain(there).filter(|word| !word.is_empty()) {
                if !words.contains(&word) {
                    words.push(word);
                }
            }
            (name, words.join(separator))
        };
        let flags = |name: &'static str, mut flags: Vec<String>| {
            flags.extend(std::env::var(name).ok().filter(|there| !there.is_empty()));
            (name, flags.join(" "))
        };
        let mut all = vec![
            before("PATH", path, ":"),
            before("PKG_CONFIG_PATH", packages, ":"),
            before("CMAKE_PREFIX_PATH", roots, ":"),
            flags("CPPFLAGS", headers),
            flags("LDFLAGS", libraries),
            ("HOMEBREW_PREFIX", prefix.root().display().to_string()),
            ("HOMEBREW_INSIDE_BUNDLE", "1".to_owned()),
        ];
        all.retain(|(_, value)| !value.is_empty());
        Ok(all)
    }

    /// The name a package or an application of a Brewfile has now, and what it is.
    pub fn brew_bundle_described(&self, kind: Kind, name: &str) -> Option<(String, String)> {
        let index = self.brew_known().ok()??;
        described(&index, kind, name)
    }

    /// What a package of another source says of itself, in the file that installed it.
    fn brew_says_itself(&self, kind: Kind, name: &str) -> Option<String> {
        let name = name.rsplit('/').next()?;
        let file = match kind {
            Kind::Package => {
                let keg = self.brew_installed(name).ok()??.keg;
                keg.path.join(format!(".brew/{name}.rb"))
            }
            Kind::Cask => {
                let root = self.brew_place().ok()?.prefix.root().to_path_buf();
                let kept = root.join(format!("Caskroom/{name}/.metadata"));
                let version = self.cask_installed(name).ok()??.version?;
                let times = std::fs::read_dir(kept.join(version)).ok()?.flatten();
                let last = times.map(|time| time.path()).max()?;
                last.join(format!("Casks/{name}.rb"))
            }
        };
        let text = std::fs::read_to_string(file).ok()?;
        let said = text.lines().find_map(|line| {
            let said = line.trim().strip_prefix("desc \"")?;
            said.strip_suffix('"')
        })?;
        Some(said.replace("\\\"", "\""))
    }

    /// A Brewfile of what is installed here; `about` says what it has.
    pub fn brew_bundle_dump(&self, about: &BundleDump) -> Result<String, Error> {
        let place = self.brew_place()?;
        let index = self.brew_known()?;
        let survey = survey::survey(&place.as_homebrew(), index.as_ref(), &today())?;
        let running: Vec<String> = self
            .brew_services()?
            .into_iter()
            .filter(|s| is_on(&s.state))
            .map(|s| s.name)
            .collect();
        let describe = |kind: &str, name: &str| {
            let kind = if kind == "cask" {
                Kind::Cask
            } else {
                Kind::Package
            };
            let index = index.as_ref().filter(|_| about.describe)?;
            match described(index, kind, name) {
                Some((_, text)) => Some(text),
                None => self.brew_says_itself(kind, name),
            }
        };
        let config = std::env::var_os("XDG_CONFIG_HOME").filter(|config| !config.is_empty());
        let config = match config {
            Some(config) => PathBuf::from(config).join("homebrew"),
            None => home().join(".homebrew"),
        };
        let trusted = Trusted::read(&config.join("trust.json"));
        let dumped = Dumped {
            taps: about.taps,
            formulas: about.formulas,
            casks: about.casks,
            services: if about.services { &running } else { &[] },
            describe: &describe,
            trusted: &trusted,
            home: &home(),
        };
        Ok(brewfile::dump(&survey, &dumped))
    }
}

/// Why nothing installs an entry of another program.
enum Lacks {
    /// The program is not here.
    Program,
    Why(String),
}

/// Another program, if it is here, and what it has here or why it does not say it.
type Known = (Option<PathBuf>, Result<Vec<Here>, String>);

/// An entry of another program, and what installs it.
type Other<'a> = (&'a OtherEntry, Result<Vec<OtherStep>, Lacks>);

/// Why an entry is left out, its name being said once.
fn refused(name: &str, refusal: &str) -> String {
    match refusal.strip_prefix(name) {
        Some(rest) if rest.starts_with(' ') => refusal.to_owned(),
        _ => format!("{name}: {refusal}"),
    }
}

/// That there is no `what` of this name, and what may have been meant.
fn unknown(index: &Index, name: &str, what: &str) -> String {
    let near = brewnear::near(index, name).ok();
    let meant = near.and_then(|near| near.sentence(name));
    let meant = meant.map(|meant| format!(". {meant}")).unwrap_or_default();
    format!("no {what} of Homebrew has this name{meant}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brewfile_of_the_user_is_where_homebrew_has_it() {
        let home = ferro_testkit::TempDir::new("own-brewfile");
        let home = home.path();
        let of = |config: Option<&str>| own_brewfile(home, config.map(|c| home.join(c)));
        assert_eq!(of(None), home.join(".Brewfile"));
        std::fs::create_dir_all(home.join(".homebrew")).unwrap();
        assert_eq!(of(None), home.join(".homebrew/Brewfile"));
        std::fs::write(home.join(".Brewfile"), "").unwrap();
        assert_eq!(of(None), home.join(".Brewfile"));
        std::fs::create_dir_all(home.join("config/homebrew")).unwrap();
        std::fs::write(home.join("config/homebrew/Brewfile"), "").unwrap();
        assert_eq!(of(Some("config")), home.join("config/homebrew/Brewfile"));
    }

    #[test]
    fn only_the_packages_of_homebrew_are_named_shortly() {
        assert_eq!(core_name("jq"), Some("jq"));
        assert_eq!(core_name("homebrew/core/jq"), Some("jq"));
        assert_eq!(core_name("someone/tools/jq"), None);
    }
}
