//! The service manager of the user, systemd or launchd, seen as Homebrew uses it: the
//! same names, the same files at the same places. What runs is asked to the manager
//! and what is registered read on disk, each time: nothing is remembered here.
//!
//! No confinement is added to these services: their data is in the prefix and in the
//! home directory, where Homebrew put it.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::ops::Range;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::{Plist, Service, environment_lines, file_name, named, special, unxml, write_file, xml};
use crate::fs::{failed, remove_any};
use crate::{BrewError, Keg, Prefix, valid_name};

/// What a command answered.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Answer {
    /// `None` when a signal ended it.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Answer {
    fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// Runs a program with its arguments and waits for it.
pub type Runner = Box<dyn Fn(&str, &[&str]) -> io::Result<Answer> + Send + Sync>;

/// What a service is doing.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum State {
    /// Neither running nor started at login.
    NotRegistered,
    Stopped,
    Running {
        pid: u32,
    },
    /// It waits for its time.
    Scheduled,
    Failed {
        code: i32,
    },
    /// What the manager says, when it is none of the above.
    Unknown(String),
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            State::NotRegistered => f.write_str("not started"),
            State::Stopped => f.write_str("stopped"),
            State::Running { pid } => write!(f, "running (process {pid})"),
            State::Scheduled => f.write_str("scheduled"),
            State::Failed { code } => write!(f, "failed (code {code})"),
            State::Unknown(what) => write!(f, "unknown ({what})"),
        }
    }
}

/// A service started at login or at boot.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Registered {
    pub formula: String,
    /// The name its manager knows it by.
    pub label: String,
    pub file: PathBuf,
    /// Under a name Homebrew no longer gives: the next start gives it the current one.
    pub legacy: bool,
    /// For the whole system, by root: FERRO only reads it.
    pub root: bool,
}

/// What the manager knows of one name.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Probe {
    label: String,
    /// What there is to stop: units of systemd, or the domain of launchd it is in.
    loaded: Vec<String>,
    state: State,
}

/// The files that describe a service to its manager.
struct Definition {
    main: String,
    timer: Option<String>,
    mode: u32,
}

/// The service manager of the user.
pub struct Manager {
    linux: bool,
    prefix: Prefix,
    /// Where services are registered: the first is where Homebrew does.
    directories: Vec<PathBuf>,
    /// The same, for root.
    boot: PathBuf,
    /// The configuration of Homebrew for the user.
    config: PathBuf,
    /// Where launchd may have the services of the user; they are started in the first.
    domains: Vec<String>,
    /// Between two questions to launchd, which stops services in its own time.
    pause: Duration,
    run: Runner,
}

impl fmt::Debug for Manager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Manager")
            .field("linux", &self.linux)
            .field("directories", &self.directories)
            .field("domains", &self.domains)
            .finish_non_exhaustive()
    }
}

/// Longer than any service of the catalog asks for (120 s).
const PATIENCE: Duration = Duration::from_secs(180);
const PAUSE: Duration = Duration::from_millis(250);

impl Manager {
    /// The manager of this system: systemd on Linux, launchd on macOS.
    pub fn for_system(prefix: &Prefix, home: &Path) -> Manager {
        let linux = !cfg!(target_os = "macos");
        let uid = if linux {
            0
        } else {
            execute("id", &["-u"])
                .ok()
                .and_then(|answer| answer.stdout.trim().parse().ok())
                .unwrap_or(0)
        };
        let mut manager = Manager::new(prefix, home, linux, uid, Box::new(execute));
        let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        if let Some(config) = set("XDG_CONFIG_HOME") {
            let config = PathBuf::from(config);
            manager.config = config.join("homebrew");
            // Where systemd looks when it knows this variable too.
            let units = config.join("systemd/user");
            let same = units.canonicalize().ok() == manager.directories[0].canonicalize().ok();
            if linux && config.is_absolute() && !same {
                manager.directories.push(units);
            }
        }
        // Nobody on the screen of this Mac, or somebody else: there is no session with
        // windows to start services in.
        let remote = set("SSH_TTY").is_some()
            && fs::metadata("/dev/console").is_ok_and(|console| console.uid() != uid);
        if remote || set("SUDO_USER").is_some() {
            manager.domains.reverse();
        }
        manager
    }

    /// A manager reached through `run`; `uid` is for launchd only.
    pub fn new(prefix: &Prefix, home: &Path, linux: bool, uid: u32, run: Runner) -> Manager {
        let (user, boot) = if linux {
            (".config/systemd/user", "/usr/lib/systemd/system")
        } else {
            ("Library/LaunchAgents", "/Library/LaunchDaemons")
        };
        Manager {
            linux,
            prefix: prefix.clone(),
            directories: vec![home.join(user)],
            boot: PathBuf::from(boot),
            config: home.join(".homebrew"),
            domains: vec![format!("gui/{uid}"), format!("user/{uid}")],
            pause: PAUSE,
            run,
        }
    }

    /// The services of Homebrew's packages started at login, and those root started,
    /// under all the names they had.
    pub fn registered(&self) -> Vec<Registered> {
        let mut all: Vec<Registered> = self
            .directories
            .iter()
            .flat_map(|directory| self.scan(directory, false))
            .chain(self.scan(&self.boot, true))
            .collect();
        all.sort_by(|a, b| (&a.formula, a.root, &a.file).cmp(&(&b.formula, b.root, &b.file)));
        all
    }

    /// Whether a service is registered for a package of another place: its file names a
    /// program that is there, out of this prefix, and nothing in it.
    pub fn is_elsewhere(&self, name: &str) -> bool {
        let own = format!("{}/", self.prefix.root().display());
        self.registered_as(name).iter().any(|registered| {
            let text = fs::read(&registered.file).unwrap_or_default();
            let text = String::from_utf8_lossy(&text);
            let end = |c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '=');
            let mut words = text.split(end).filter(|word| word.contains("/opt/"));
            !text.contains(&own) && words.any(|word| Path::new(word).exists())
        })
    }

    /// What the service of the package `name` is doing, whatever its name and whoever
    /// started it.
    pub fn state(&self, name: &str) -> State {
        self.state_and_loaded(name).0
    }

    /// Also whether the manager has it now, be it at rest.
    pub fn state_and_loaded(&self, name: &str) -> (State, bool) {
        let registered = self.registered_as(name);
        let (mut states, mut loaded) = (Vec::new(), false);
        let mut add = |states: &mut Vec<State>, probe: Probe| {
            loaded |= !probe.loaded.is_empty();
            states.push(probe.state);
        };
        if registered.iter().any(|r| !r.root) {
            states.push(State::Stopped);
        }
        match self.probe_all(&self.labels(name, &registered)) {
            Ok(probes) => probes.into_iter().for_each(|p| add(&mut states, p)),
            // No manager to ask, and nothing it should have started.
            Err(error) if states.is_empty() => tracing::debug!("{error}"),
            Err(error) => states.push(State::Unknown(error.to_string())),
        }
        for service in registered.iter().filter(|r| r.root) {
            states.push(State::Stopped);
            if let Ok(probe) = self.probe(&service.label, true) {
                add(&mut states, probe);
            }
        }
        let state = states
            .into_iter()
            .min_by_key(|state| match state {
                State::Running { .. } => 0,
                State::Scheduled => 1,
                State::Failed { .. } => 2,
                State::Unknown(_) => 3,
                State::Stopped => 4,
                State::NotRegistered => 5,
            })
            .unwrap_or(State::NotRegistered);
        (state, loaded)
    }

    /// Starts a service, now and at every login. Whatever name it was running under,
    /// it is stopped first and gets the current one; one that already runs as it
    /// should is left alone. Returns what the user should know.
    pub fn start(&self, service: &Service, keg: &Keg) -> Result<Vec<String>, BrewError> {
        self.launch(service, keg, false)
    }

    /// The same, but one that runs is always started again: after an upgrade, it is
    /// still the program of the former version. On a Mac, one that only runs for now is still
    /// not started at login, as with Homebrew.
    pub fn restart(&self, service: &Service, keg: &Keg) -> Result<Vec<String>, BrewError> {
        let name = service.formula();
        let registered = self.registered_as(name);
        if !self.linux && registered.is_empty() && !service.require_root() {
            let probes = self.probe_all(&self.labels(name, &registered))?;
            if probes.iter().any(|probe| !probe.loaded.is_empty()) {
                self.unload(name, &probes)?;
                return self.run(service, keg);
            }
        }
        self.launch(service, keg, true)
    }

    /// Starts a service now, and does not have it started at the next login. One that is
    /// started at login goes on being so.
    pub fn run(&self, service: &Service, keg: &Keg) -> Result<Vec<String>, BrewError> {
        let name = service.formula();
        let registered = self.registered_as(name);
        if registered.iter().any(|r| r.root) || self.foreign(service.label()).is_some() {
            // Refused there, with the reason.
            return self.launch(service, keg, false);
        }
        let mut labels = self.labels(name, &registered);
        if !labels.iter().any(|label| label == service.label()) {
            labels.insert(0, service.label().to_owned());
        }
        let probes = self.probe_all(&labels)?;
        let is_well = |probe: &Probe| {
            matches!(probe.state, State::Running { .. } | State::Scheduled)
                && !probe.loaded.is_empty()
        };
        if probes.iter().any(is_well) {
            return Ok(Vec::new());
        }
        if service.require_root() && registered.is_empty() {
            return Err(self.needs_root(service, keg));
        }
        // What failed, or waits to be tried again.
        self.unload(name, &probes)?;
        if let Some(known) = registered.first() {
            let timed = known.file.with_extension("timer").is_file();
            self.begin(&known.label, &known.file, timed)?;
            return Ok(Vec::new());
        }
        let mut notes = Vec::new();
        let definition = self.definition(service, keg, &mut notes)?;
        for directory in service.directories() {
            fs::create_dir_all(directory).map_err(failed("create", directory))?;
        }
        if self.linux {
            // systemd starts at login only what it is told to.
            let directory = self.directories[0].as_path();
            fs::create_dir_all(directory).map_err(failed("create", directory))?;
            let file = directory.join(service.file_name());
            write_file(&file, &definition.main, definition.mode)?;
            if let Some(timer) = &definition.timer {
                write_file(&file.with_extension("timer"), timer, 0o644)?;
            }
            self.systemctl(&["daemon-reload"])?;
            self.begin(service.label(), &file, definition.timer.is_some())?;
        } else {
            // launchd starts at login all that is in its directory, and reads this one once.
            let label = plist_label(&definition.main);
            let label = label.unwrap_or_else(|| service.label().to_owned());
            let aside = self.prefix.root().join("var");
            fs::create_dir_all(&aside).map_err(failed("create", &aside))?;
            let file = aside.join(format!(".ferro-{}-{label}.plist", std::process::id()));
            write_file(&file, &definition.main, definition.mode)?;
            let begun = self.begin(&label, &file, false);
            let _ = fs::remove_file(&file);
            begun?;
        }
        Ok(notes)
    }

    /// Has the manager start what `file` describes, and nothing more.
    fn begin(&self, label: &str, file: &Path, timed: bool) -> Result<(), BrewError> {
        if self.linux {
            self.systemctl(&["start", &format!("{label}.service")])?;
            if timed {
                self.systemctl(&["start", &format!("{label}.timer")])?;
            }
            return Ok(());
        }
        let domain = &self.domains[0];
        self.check("launchctl", &["enable", &format!("{domain}/{label}")])?;
        self.check("launchctl", &["bootstrap", domain, &file.to_string_lossy()])?;
        Ok(())
    }

    /// Stops the service of the package `name` now: one that is started at login is started
    /// again at the next one. Returns whether there was something to stop.
    pub fn kill(&self, name: &str) -> Result<bool, BrewError> {
        let registered = self.registered_as(name);
        if let Some(root) = registered.iter().find(|r| r.root) {
            return Err(BrewError::NeedsRoot {
                reason: format!("root started the service of {name}, and only root can stop it"),
                commands: vec![match self.linux {
                    true => format!("sudo systemctl stop {}.service", root.label),
                    false => format!("sudo launchctl bootout system/{}", root.label),
                }],
            });
        }
        let probes = self.probe_all(&self.labels(name, &registered))?;
        let there = probes.iter().any(|probe| !probe.loaded.is_empty());
        if there {
            self.unload(name, &probes)?;
        }
        Ok(there)
    }

    /// Stops the service of the package `name`, under all its names, and no longer
    /// starts it at login. Returns whether there was something to stop.
    pub fn stop(&self, name: &str) -> Result<bool, BrewError> {
        let registered = self.registered_as(name);
        let (root, user): (Vec<_>, Vec<_>) = registered.iter().cloned().partition(|r| r.root);
        let probes = match self.probe_all(&self.labels(name, &registered)) {
            // No manager to ask, and nothing it should have started.
            Err(error) if user.is_empty() => {
                tracing::debug!("{error}");
                Vec::new()
            }
            probes => probes?,
        };
        let there = !user.is_empty() || probes.iter().any(|probe| !probe.loaded.is_empty());
        if there {
            self.unload(name, &probes)?;
            self.forget(&user, None)?;
            if self.linux {
                self.systemctl(&["daemon-reload"])?;
            }
        }
        if root.is_empty() {
            return Ok(there);
        }
        let mut commands = Vec::new();
        for service in &root {
            let (label, file) = (&service.label, shell(&service.file));
            if self.linux {
                let timer = service.file.with_extension("timer");
                let (units, files) = if timer.is_file() {
                    (
                        format!("{label}.timer {label}.service"),
                        format!("{file} {}", shell(&timer)),
                    )
                } else {
                    (format!("{label}.service"), file)
                };
                commands.push(format!("sudo systemctl disable --now {units}"));
                commands.push(format!("sudo rm {files}"));
                commands.push("sudo systemctl daemon-reload".to_owned());
            } else {
                commands.push(format!("sudo launchctl bootout system/{label}"));
                commands.push(format!("sudo rm {file}"));
            }
        }
        Err(BrewError::NeedsRoot {
            reason: format!("root started the service of {name}, and only root can stop it"),
            commands,
        })
    }

    fn launch(
        &self,
        service: &Service,
        keg: &Keg,
        restart: bool,
    ) -> Result<Vec<String>, BrewError> {
        let name = service.formula();
        let registered = self.registered_as(name);
        if let Some(root) = registered.iter().find(|r| r.root) {
            // Two of them on the same data would damage it.
            return Err(BrewError::NeedsRoot {
                reason: format!("root started the service of {name}, and only root can restart it"),
                commands: vec![if self.linux {
                    format!("sudo systemctl restart {}.service", root.label)
                } else {
                    format!("sudo launchctl kickstart -k system/{}", root.label)
                }],
            });
        }
        if let Some(other) = self.foreign(service.label()) {
            return Err(BrewError::Service(format!(
                "another program already has a service named `{}`, {}: FERRO does not replace it",
                service.label(),
                other.display()
            )));
        }
        let mut labels = self.labels(name, &registered);
        if !labels.iter().any(|label| label == service.label()) {
            labels.insert(0, service.label().to_owned());
        }
        let probes = self.probe_all(&labels)?;
        let running = probes.iter().any(|probe| !probe.loaded.is_empty());
        // One its user already runs without root goes on that way.
        if service.require_root() && registered.is_empty() && !running {
            return Err(self.needs_root(service, keg));
        }

        let mut notes = Vec::new();
        let definition = self.definition(service, keg, &mut notes)?;
        let file = self.directories[0].join(service.file_name());
        // The name launchd goes by is the one inside the file.
        let label = if self.linux {
            service.label().to_owned()
        } else {
            plist_label(&definition.main).unwrap_or_else(|| service.label().to_owned())
        };
        let as_it_should = || {
            // Homebrew writes the variables in the order of the formula.
            let lines = |text: &str| {
                let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
                lines.sort_unstable();
                lines
            };
            let same = |path: &Path, text: &str| {
                fs::read_to_string(path)
                    .is_ok_and(|now| now == text || (self.linux && lines(&now) == lines(text)))
            };
            registered.len() == 1
                && same(&file, &definition.main)
                && match (&definition.timer, file.with_extension("timer")) {
                    (Some(timer), path) => same(&path, timer),
                    (None, path) => !path.is_file(),
                }
                && probes.iter().all(|probe| {
                    let well = matches!(probe.state, State::Running { .. } | State::Scheduled);
                    well == (probe.label == label) && well != probe.loaded.is_empty()
                })
        };
        if !restart && as_it_should() {
            if self.linux {
                // Homebrew can run one without starting it at login.
                let kind = if definition.timer.is_some() {
                    "timer"
                } else {
                    "service"
                };
                self.systemctl(&["enable", &format!("{label}.{kind}")])?;
            }
            return Ok(notes);
        }

        for directory in service
            .directories()
            .into_iter()
            .chain([self.directories[0].as_path()])
        {
            fs::create_dir_all(directory).map_err(failed("create", directory))?;
        }
        self.unload(name, &probes)?;
        // Before the former ones go: if it cannot be written, they are still there.
        write_file(&file, &definition.main, definition.mode)?;
        if let Some(timer) = &definition.timer {
            write_file(&file.with_extension("timer"), timer, 0o644)?;
        }
        self.forget(&registered, Some((&file, definition.timer.is_some())))?;
        if self.linux {
            self.systemctl(&["daemon-reload"])?;
            let unit = format!("{label}.service");
            // Enabled first: if it does not start this time, it may at the next login.
            if definition.timer.is_some() {
                let timer = format!("{label}.timer");
                self.systemctl(&["enable", &timer])?;
                self.systemctl(&["start", &unit])?;
                self.systemctl(&["start", &timer])?;
            } else {
                self.systemctl(&["enable", &unit])?;
                self.systemctl(&["start", &unit])?;
            }
        } else {
            let domain = &self.domains[0];
            self.check("launchctl", &["enable", &format!("{domain}/{label}")])?;
            let file = file.to_string_lossy();
            self.check("launchctl", &["bootstrap", domain, &file])?;
        }
        Ok(notes)
    }

    /// Stops what is loaded under these names.
    fn unload(&self, name: &str, probes: &[Probe]) -> Result<(), BrewError> {
        for probe in probes {
            let label = &probe.label;
            if self.linux {
                if !probe.loaded.is_empty() {
                    let units = probe.loaded.iter().map(String::as_str);
                    let args: Vec<&str> = ["stop"].into_iter().chain(units).collect();
                    self.systemctl(&args)?;
                }
                if matches!(probe.state, State::Failed { .. } | State::Unknown(_)) {
                    // Or systemd goes on speaking of it once its file is deleted.
                    let _ = self.systemctl(&["reset-failed", &format!("{label}.service")]);
                }
            } else {
                self.boot_out(name, probe)?;
            }
        }
        Ok(())
    }

    /// No longer starts these at login, and deletes their files, but for the one just
    /// written, and its timer if it has one.
    fn forget(&self, files: &[Registered], new: Option<(&Path, bool)>) -> Result<(), BrewError> {
        // One already gone is fine: `brew` may work at the same time.
        let remove = |path: &Path| remove_any(path).map_err(failed("remove", path));
        // Two directories may be the same, through a link.
        let place = |path: &Path| {
            Some((
                path.parent()?.canonicalize().ok()?,
                path.file_name()?.to_owned(),
            ))
        };
        for service in files {
            let written = new.filter(|(file, _)| place(file) == place(&service.file));
            let timer = service.file.with_extension("timer");
            if self.linux {
                let unit = format!("{}.service", service.label);
                let _ = self.systemctl(&["disable", &unit]);
                if timer.is_file() {
                    let unit = format!("{}.timer", service.label);
                    let _ = self.systemctl(&["disable", &unit]);
                    if !written.is_some_and(|(_, timed)| timed) {
                        remove(&timer)?;
                    }
                }
            }
            if written.is_none() {
                remove(&service.file)?;
            }
        }
        Ok(())
    }

    /// launchd stops a service in its own time, and refuses a new one of the same name
    /// until it is done.
    fn boot_out(&self, name: &str, probe: &Probe) -> Result<(), BrewError> {
        let label = &probe.label;
        let mut loaded = probe.loaded.clone();
        let mut asked = Vec::new();
        for _ in 0..PATIENCE.as_millis() / PAUSE.as_millis() {
            let Some(domain) = loaded.pop() else {
                return Ok(());
            };
            let mut refused = None;
            if asked.contains(&domain) {
                std::thread::sleep(self.pause);
            } else {
                let target = format!("{domain}/{label}");
                let answer = self.ask("launchctl", &["bootout", &target])?;
                // Done, already gone, or being done.
                if !matches!(answer.code, Some(0 | 3 | 36 | 37)) {
                    refused = Some(answer.stderr.trim().to_owned());
                }
                asked.push(domain.clone());
            }
            loaded = self.probe(label, false)?.loaded;
            if let Some(reason) = refused.filter(|_| loaded.contains(&domain)) {
                return Err(BrewError::Service(format!(
                    "launchd does not stop the service of {name} (`{label}`): {reason}"
                )));
            }
        }
        Err(BrewError::Service(format!(
            "the service of {name} (`{label}`) does not stop"
        )))
    }

    /// What root has to do to run a service.
    fn needs_root(&self, service: &Service, keg: &Keg) -> BrewError {
        let file = self
            .own_file(service, keg)
            .unwrap_or_else(|| keg.path.join(service.file_name()));
        let label = self
            .plist_label_of(&file)
            .or_else(|| Some(file.file_stem()?.to_str()?.to_owned()))
            .unwrap_or_else(|| service.label().to_owned());
        // The path that is still right after an upgrade, if there is one.
        let stable = |file: &Path| {
            let opt = self.prefix.opt(service.formula());
            file.strip_prefix(&keg.path)
                .map(|name| opt.join(name))
                .ok()
                .filter(|path| path.is_file())
                .unwrap_or_else(|| file.to_path_buf())
        };
        let destination = |extension: &str| self.boot.join(format!("{label}.{extension}"));
        let mut commands = Vec::new();
        for directory in service.directories() {
            if !directory.is_dir() {
                let own = directory.starts_with(self.prefix.root());
                let sudo = if own { "" } else { "sudo " };
                commands.push(format!("{sudo}mkdir -p {}", shell(directory)));
            }
        }
        let install = |file: &Path, to: &Path| {
            // launchd refuses a file that is not root's.
            let owner = if self.linux { "" } else { "-o root -g wheel " };
            let from = stable(file);
            format!("sudo install {owner}-m 644 {} {}", shell(&from), shell(to))
        };
        if self.linux {
            commands.push(install(&file, &destination("service")));
            let timer = file.with_extension("timer");
            let unit = if service.is_timed() {
                commands.push(install(&timer, &destination("timer")));
                format!("{label}.timer")
            } else {
                format!("{label}.service")
            };
            commands.push("sudo systemctl daemon-reload".to_owned());
            commands.push(format!("sudo systemctl enable --now {unit}"));
            if service.is_timed() {
                // An interval is counted from the first time it ran.
                commands.push(format!("sudo systemctl start {label}.service"));
            }
        } else {
            let to = destination("plist");
            commands.push(install(&file, &to));
            commands.push(format!("sudo launchctl enable system/{label}"));
            commands.push(format!("sudo launchctl bootstrap system {}", shell(&to)));
        }
        BrewError::NeedsRoot {
            reason: format!(
                "the service of {} must be started by root",
                service.formula()
            ),
            commands,
        }
    }

    /// The file of its service a package has, under any of its names.
    fn own_file(&self, service: &Service, keg: &Keg) -> Option<PathBuf> {
        [service.label().to_owned()]
            .into_iter()
            .chain(self.labels(service.formula(), &[]))
            .map(|label| keg.path.join(file_name(&label, self.linux)))
            .find(|file| file.is_file())
    }

    /// The files to register for a service, with the variables its user set.
    fn definition(
        &self,
        service: &Service,
        keg: &Keg,
        notes: &mut Vec<String>,
    ) -> Result<Definition, BrewError> {
        let formula = service.formula();
        let own = self.own_file(service, keg);
        if service.command().is_empty() {
            // What the package comes with, as it is.
            let main = own.and_then(|file| self.read(&file)).ok_or_else(|| {
                BrewError::Service(format!(
                    "{formula} {} does not have the file of its service, {}",
                    keg.version,
                    service.file_name()
                ))
            })?;
            return Ok(Definition {
                main,
                timer: None,
                mode: 0o644,
            });
        }
        let (variables, mode) = self.variables(formula, notes);
        // What is published is for the version published: another one may not know its
        // options, and has a file of its own since it was installed.
        let former = own.filter(|_| keg.version != service.version);
        let Some((file, main)) = former.and_then(|file| Some((file.clone(), self.read(&file)?)))
        else {
            let service = service.with_environment(&variables);
            return Ok(Definition {
                main: if self.linux {
                    service.unit()
                } else {
                    service.plist()
                },
                timer: service.timer().filter(|_| self.linux),
                mode,
            });
        };
        if self.linux {
            // The unit it starts may have a former name.
            let renamed = |text: String| {
                let line = |line: &str| match line.starts_with("Unit=") {
                    true => format!("Unit={}.service\n", service.label()),
                    false => format!("{line}\n"),
                };
                text.lines().map(line).collect()
            };
            Ok(Definition {
                main: format!("{}\n{}", main.trim_end(), environment_lines(&variables)),
                timer: fs::read_to_string(file.with_extension("timer"))
                    .ok()
                    .map(renamed),
                mode,
            })
        } else {
            let mut main = main;
            if let Some(label) = string_after(&main, "Label") {
                main.replace_range(label, &xml(service.label()));
            }
            Ok(Definition {
                main: plist_with_environment(&main, &variables),
                timer: None,
                mode,
            })
        }
    }

    /// The variables the user set for a service, and the mode of a file that has them.
    fn variables(&self, formula: &str, notes: &mut Vec<String>) -> (Vec<(String, String)>, u32) {
        let file = self.config.join("services").join(format!("{formula}.env"));
        let none = (Vec::new(), 0o644);
        let Ok(meta) = fs::metadata(&file) else {
            return none;
        };
        let mode = meta.permissions().mode();
        if mode & 0o022 != 0 {
            notes.push(format!(
                "{} is ignored: others than you can write in it (chmod go-w)",
                file.display()
            ));
            return none;
        }
        let text = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(error) => {
                notes.push(format!("{} is ignored: {error}", file.display()));
                return none;
            }
        };
        let mut variables: Vec<(String, String)> = Vec::new();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match line.split_once('=') {
                Some((name, value)) if !name.trim().is_empty() => {
                    let (name, value) = (name.trim().to_owned(), value.trim().to_owned());
                    variables.retain(|(known, _)| *known != name);
                    variables.push((name, value));
                }
                _ => notes.push(format!(
                    "a line of {} is ignored, it is not `NAME=value`: {line}",
                    file.display()
                )),
            }
        }
        // Its secrets stay as private as they were.
        (variables, 0o600 | (mode & 0o044))
    }

    /// The names a service may have, the current one first.
    fn labels(&self, name: &str, registered: &[Registered]) -> Vec<String> {
        let legacy = if self.linux {
            "homebrew."
        } else {
            "homebrew.mxcl."
        };
        let mut labels: Vec<String> = Vec::new();
        let known = special(name, self.linux)
            .filter(|label| self.foreign(label).is_none())
            .map(str::to_owned);
        let usual = [format!("sh.brew.{name}"), format!("{legacy}{name}")];
        let on_disk = registered.iter().filter(|r| !r.root);
        for label in known
            .into_iter()
            .chain(self.own_label(name))
            .chain(usual)
            .chain(on_disk.map(|r| r.label.clone()))
        {
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
        labels
    }

    fn registered_as(&self, name: &str) -> Vec<Registered> {
        let mut all = self.registered();
        all.retain(|service| service.formula == name);
        all
    }

    /// The name that the installed package gives to its service, when it is one of its own:
    /// the formula of another source can choose any.
    fn own_label(&self, formula: &str) -> Option<String> {
        let extension = if self.linux { "service" } else { "plist" };
        let keg = self.prefix.opt(formula);
        // The usual one, whatever else it comes with.
        if keg.join(format!("sh.brew.{formula}.{extension}")).is_file() {
            return None;
        }
        let files = fs::read_dir(keg).ok()?;
        let mut labels: Vec<String> = files
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|e| e == extension) && path.is_file())
            .filter(|path| self.is_ours(path, formula))
            .filter_map(|path| Some(path.file_stem()?.to_str()?.to_owned()))
            .filter(|label| usual(label).is_none() && named(label, self.linux).is_none())
            .collect();
        labels.sort();
        labels.into_iter().next()
    }

    /// The name of the service of `formula` now.
    fn current(&self, formula: &str) -> String {
        special(formula, self.linux)
            .map(str::to_owned)
            .or_else(|| self.own_label(formula))
            .unwrap_or_else(|| format!("sh.brew.{formula}"))
    }

    /// The file that describes the service of `formula` in its package.
    pub fn file_in(&self, prefix: &Prefix, formula: &str) -> Option<PathBuf> {
        let extension = if self.linux { "service" } else { "plist" };
        let label = self.current(formula);
        let file = prefix.opt(formula).join(format!("{label}.{extension}"));
        file.is_file().then_some(file)
    }

    fn scan(&self, directory: &Path, root: bool) -> Vec<Registered> {
        let extension = if self.linux { "service" } else { "plist" };
        fs::read_dir(directory)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|e| e == extension) && path.is_file())
            .filter_map(|file| {
                let stem = file.file_stem()?.to_str()?.to_owned();
                // By the name of the file, as Homebrew: one its user wrote under another
                // name is not to be deleted, even with the same name inside.
                let formula = self.formula(&stem, &file)?;
                let label = self.plist_label_of(&file).unwrap_or(stem);
                Some(Registered {
                    legacy: label != self.current(&formula),
                    formula,
                    label,
                    file,
                    root,
                })
            })
            .collect()
    }

    /// The package a service is of, from its name.
    fn formula(&self, label: &str, file: &Path) -> Option<String> {
        if let Some(formula) = named(label, self.linux) {
            // These names are not Homebrew's: `netatalk` may be the distribution's.
            return self.is_ours(file, formula).then(|| formula.to_owned());
        }
        match usual(label) {
            Some(name) => valid_name(name).then(|| name.to_owned()),
            None => self.owner(label, file),
        }
    }

    /// Whether a version of `formula` that is here has this file: an upgrade can change the
    /// name of a service that runs.
    fn came_with(&self, formula: &str, name: &str) -> bool {
        let versions = fs::read_dir(self.prefix.rack(formula));
        let mut versions = versions.into_iter().flatten().flatten();
        versions.any(|version| version.path().join(name).is_file())
    }

    /// The installed package whose service has a name of its own, `label`: the one the file
    /// speaks of, if it came with a file of this name.
    fn owner(&self, label: &str, file: &Path) -> Option<String> {
        let content = fs::read(file).ok()?;
        let name = file_name(label, self.linux);
        let opt = format!("{}/", self.prefix.root().join("opt").display());
        let cellar = format!("{}/", self.prefix.cellar().display());
        [opt, cellar].iter().find_map(|root| {
            let after = |at: usize| {
                let rest = &content[at + root.len()..];
                let end = rest.iter().position(|b| *b == b'/')?;
                std::str::from_utf8(&rest[..end]).ok()
            };
            let mut found = content
                .windows(root.len())
                .enumerate()
                .filter(|(_, part)| *part == root.as_bytes())
                .filter_map(|(at, _)| after(at));
            found
                .find(|formula| valid_name(formula) && self.came_with(formula, &name))
                .map(str::to_owned)
        })
    }

    /// The file of another program that has a special name: MacPorts has the same one
    /// for dbus.
    fn foreign(&self, label: &str) -> Option<PathBuf> {
        let formula = named(label, self.linux)?;
        let loaded = self
            .domains
            .iter()
            .filter(|_| !self.linux)
            .filter_map(|domain| {
                let target = format!("{domain}/{label}");
                let answer = self.ask("launchctl", &["print", &target]).ok()?;
                printed(&answer.stdout, "path").map(PathBuf::from)
            });
        let name = file_name(label, self.linux);
        let registered = self.directories.iter().map(|d| d.join(&name));
        registered
            .chain(loaded)
            .find(|file| file.is_file() && !self.is_ours(file, formula))
    }

    /// Whether a file speaks of this package of the prefix. Of the prefix alone is not
    /// enough: `/usr/local` is everybody's.
    fn is_ours(&self, file: &Path, formula: &str) -> bool {
        // Bytes: a property list may be binary, with its text as it is.
        let content = fs::read(file).unwrap_or_default();
        [self.prefix.opt(formula), self.prefix.rack(formula)]
            .iter()
            .any(|path| {
                let path = format!("{}/", path.display());
                content.windows(path.len()).any(|p| p == path.as_bytes())
            })
    }

    /// The name inside a property list, the one launchd goes by.
    fn plist_label_of(&self, file: &Path) -> Option<String> {
        if self.linux {
            return None;
        }
        plist_label(&self.read(file)?)
    }

    /// The text of a file, that of a binary property list included.
    fn read(&self, file: &Path) -> Option<String> {
        let content = fs::read(file).ok()?;
        if content.starts_with(b"bplist00") {
            let path = file.to_string_lossy();
            let args = ["-convert", "xml1", "-o", "-", &path];
            let answer = (self.run)("plutil", &args).ok()?;
            return answer.success().then_some(answer.stdout);
        }
        String::from_utf8(content).ok()
    }

    fn probe_all(&self, labels: &[String]) -> Result<Vec<Probe>, BrewError> {
        labels
            .iter()
            .map(|label| self.probe(label, false))
            .collect()
    }

    /// What the manager knows of a name; an error when there is no manager to ask.
    fn probe(&self, label: &str, root: bool) -> Result<Probe, BrewError> {
        if self.linux {
            self.probe_systemd(label, root)
        } else {
            self.probe_launchd(label, root)
        }
    }

    fn probe_systemd(&self, label: &str, root: bool) -> Result<Probe, BrewError> {
        let units = [format!("{label}.service"), format!("{label}.timer")];
        let answer = self.ask(
            "systemctl",
            &[
                if root { "--system" } else { "--user" },
                "show",
                "--property=LoadState,ActiveState,MainPID,ExecMainCode,ExecMainStatus,Result",
                &units[0],
                &units[1],
            ],
        )?;
        if !answer.success() {
            return Err(BrewError::Service(format!(
                "systemd has no session for this user: {}",
                answer.stderr.trim()
            )));
        }
        // One block for each unit, in the order asked.
        let mut blocks = answer.stdout.split("\n\n");
        let (service, timer) = (
            blocks.next().unwrap_or_default(),
            blocks.next().unwrap_or_default(),
        );
        fn field<'a>(block: &'a str, name: &str) -> &'a str {
            block
                .lines()
                .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
                .unwrap_or_default()
        }
        let active = |block| !matches!(field(block, "ActiveState"), "inactive" | "failed" | "");
        // The timer first, or it could start the service again.
        let loaded = [(timer, &units[1]), (service, &units[0])]
            .into_iter()
            .filter(|(block, _)| active(block))
            .map(|(_, unit)| unit.clone())
            .collect();
        let number = |name| field(service, name).parse::<i32>().unwrap_or(0);
        let failed = || {
            // Ended by a signal: as shells count it.
            let signal = matches!(field(service, "ExecMainCode"), "2" | "3");
            match number("ExecMainStatus") {
                0 => State::Unknown(format!("failed: {}", field(service, "Result"))),
                code if signal => State::Failed { code: 128 + code },
                code => State::Failed { code },
            }
        };
        let state = match (field(service, "ActiveState"), number("MainPID")) {
            (_, pid) if pid > 0 => State::Running {
                pid: pid.unsigned_abs(),
            },
            // Between two attempts.
            ("activating", _) if number("ExecMainStatus") != 0 => failed(),
            ("failed", _) => failed(),
            _ if active(timer) => State::Scheduled,
            ("inactive" | "", _) => match field(service, "LoadState") {
                "loaded" => State::Stopped,
                "not-found" | "" => State::NotRegistered,
                other => State::Unknown(other.to_owned()),
            },
            (other, _) => State::Unknown(format!("{other}, without a process")),
        };
        Ok(Probe {
            label: label.to_owned(),
            loaded,
            state,
        })
    }

    fn probe_launchd(&self, label: &str, root: bool) -> Result<Probe, BrewError> {
        let system = ["system".to_owned()];
        let domains: &[String] = if root { &system } else { &self.domains };
        for domain in domains {
            let answer = self.ask("launchctl", &["print", &format!("{domain}/{label}")])?;
            if !answer.success() || answer.stdout.trim().is_empty() {
                continue;
            }
            // `last exit code = 78: EX_CONFIG`, `(never exited)`.
            let number = |name| -> Option<i32> {
                let value = printed(&answer.stdout, name)?;
                value.split(':').next()?.trim().parse().ok()
            };
            let state = match (number("pid"), number("last exit code")) {
                (Some(pid), _) if pid > 0 => State::Running {
                    pid: pid.unsigned_abs(),
                },
                (_, Some(code)) if code != 0 => State::Failed { code },
                _ if self.is_timed(&answer.stdout) => State::Scheduled,
                _ => State::Stopped,
            };
            return Ok(Probe {
                label: label.to_owned(),
                loaded: vec![domain.clone()],
                state,
            });
        }
        Ok(Probe {
            label: label.to_owned(),
            loaded: Vec::new(),
            state: State::NotRegistered,
        })
    }

    /// Whether a service launchd has loaded runs at certain times: its file says it.
    fn is_timed(&self, answer: &str) -> bool {
        printed(answer, "path")
            .and_then(|path| self.read(Path::new(path)))
            .is_some_and(|text| {
                text.contains("<key>StartInterval</key>")
                    || text.contains("<key>StartCalendarInterval</key>")
            })
    }

    fn systemctl(&self, args: &[&str]) -> Result<String, BrewError> {
        let args: Vec<&str> = [&["--user"], args].concat();
        self.check("systemctl", &args)
    }

    /// Runs a command that must succeed.
    fn check(&self, program: &str, args: &[&str]) -> Result<String, BrewError> {
        let answer = self.ask(program, args)?;
        if answer.success() {
            return Ok(answer.stdout);
        }
        let message = answer.stderr.trim();
        Err(BrewError::Service(format!(
            "`{program} {}` failed{}{message}",
            args.join(" "),
            if message.is_empty() { "" } else { ": " }
        )))
    }

    fn ask(&self, program: &str, args: &[&str]) -> Result<Answer, BrewError> {
        (self.run)(program, args).map_err(|error| {
            BrewError::Service(if error.kind() == io::ErrorKind::NotFound {
                format!("services need `{program}`, which this system does not have")
            } else {
                format!("cannot run `{program}`: {error}")
            })
        })
    }
}

fn execute(program: &str, args: &[&str]) -> io::Result<Answer> {
    let output = ferro_platform::output(Command::new(program).args(args).stdin(Stdio::null()))?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    Ok(Answer {
        code: output.status.code(),
        stdout: text(&output.stdout),
        stderr: text(&output.stderr),
    })
}

/// A path as an argument to type in a shell.
fn shell(path: &Path) -> String {
    let path = path.to_string_lossy();
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+@".contains(c);
    if path.chars().all(plain) {
        path.into_owned()
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

/// A value of what `launchctl print` writes, `name = value`. The first one is the
/// service's own.
fn printed<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines()
        .find_map(|line| line.trim().strip_prefix(name)?.strip_prefix(" = "))
        .map(str::trim)
}

/// Where the text of the `<string>` after `<key>name</key>` is, in a property list.
fn string_after(text: &str, name: &str) -> Option<Range<usize>> {
    let key = format!("<key>{name}</key>");
    let after = text.find(&key)? + key.len();
    let start = after + text[after..].find(|c: char| !c.is_whitespace())?;
    let start = text[start..].starts_with("<string>").then_some(start + 8)?;
    Some(start..start + text[start..].find("</string>")?)
}

fn plist_label(text: &str) -> Option<String> {
    Some(unxml(&text[string_after(text, "Label")?])).filter(|label| !label.is_empty())
}

/// A property list with these variables over those it has.
fn plist_with_environment(text: &str, variables: &[(String, String)]) -> String {
    if variables.is_empty() {
        return text.to_owned();
    }
    const KEY: &str = "<key>EnvironmentVariables</key>";
    let mut all = BTreeMap::new();
    // What it has, then where they go.
    let place = text.find(KEY).and_then(|key| {
        let start = key + KEY.len();
        let rest = &text[start..];
        let close = match rest.trim_start().starts_with("<dict/>") {
            true => "<dict/>",
            false => "</dict>",
        };
        let end = start + rest.find(close)? + close.len();
        for part in text[start..end].split("<key>").skip(1) {
            let (name, rest) = part.split_once("</key>")?;
            let value = rest
                .split_once("<string>")
                .and_then(|(_, value)| Some(value.split_once("</string>")?.0))
                .unwrap_or_default();
            all.insert(unxml(name), Plist::Text(unxml(value)));
        }
        Some(key..end)
    });
    let place = place.or_else(|| {
        let start = text.find("<dict>")? + "<dict>".len();
        Some(start..start)
    });
    let Some(place) = place else {
        return text.to_owned();
    };
    for (name, value) in variables {
        all.insert(name.clone(), value.as_str().into());
    }
    let mut new = String::new();
    if place.is_empty() {
        new.push_str("\n\t");
    }
    new.push_str(KEY);
    new.push('\n');
    Plist::Dict(all).write(&mut new, 1);
    format!(
        "{}{}{}",
        &text[..place.start],
        new.trim_end(),
        &text[place.end..]
    )
}

/// The package of a service that has one of the usual names of Homebrew.
fn usual(label: &str) -> Option<&str> {
    ["homebrew.mxcl.", "sh.brew.", "homebrew."]
        .iter()
        .find_map(|prefix| label.strip_prefix(prefix))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use ferro_testkit::TempDir;
    use serde_json::json;

    use super::*;
    use crate::BrewFormula;
    use crate::service::write_into_keg;

    /// A service manager that remembers what it was asked.
    #[derive(Clone, Default)]
    struct Fake {
        asked: Arc<Mutex<Vec<String>>>,
        /// Units, or domains and labels, and what is said of them.
        loaded: Arc<Mutex<BTreeMap<String, String>>>,
    }

    const RUNNING: &str = "LoadState=loaded\nActiveState=active\nMainPID=42\nResult=success\n";
    const WAITING: &str = "LoadState=loaded\nActiveState=active\n";
    const NOTHING: &str = "LoadState=not-found\nActiveState=inactive\nMainPID=0\n";
    const PRINTED: &str = "gui/501/x = {\n\tactive count = 1\n\tpid = 42\n\tsockets = {\n\t\tpid = 7\n\t}\n\
                           \tlast exit code = (never exited)\n}\n";

    impl Fake {
        fn load(&self, name: &str, said: &str) {
            self.loaded
                .lock()
                .unwrap()
                .insert(name.to_owned(), said.to_owned());
        }

        fn runner(&self) -> Runner {
            let fake = self.clone();
            Box::new(move |program, args| Ok(fake.answer(program, args)))
        }

        fn answer(&self, program: &str, args: &[&str]) -> Answer {
            let mut loaded = self.loaded.lock().unwrap();
            let ok = |stdout: String| Answer {
                code: Some(0),
                stdout,
                stderr: String::new(),
            };
            let fail = |code, stderr: &str| Answer {
                code: Some(code),
                stdout: String::new(),
                stderr: stderr.to_owned(),
            };
            let question = matches!(args, [_, "show", ..] | ["print", ..]);
            if !question {
                let line = format!("{program} {}", args.join(" "));
                self.asked.lock().unwrap().push(line);
            }
            match args {
                ["--system", "show", _, service, _] => {
                    let said = loaded.get(&format!("system/{service}"));
                    ok(said.cloned().unwrap_or_default())
                }
                [_, "show", _, units @ ..] => {
                    let blocks: Vec<&str> = units
                        .iter()
                        .map(|unit| loaded.get(*unit).map_or(NOTHING, String::as_str))
                        .collect();
                    ok(blocks.join("\n"))
                }
                [_, "stop", units @ ..] => {
                    for unit in units {
                        if loaded.remove(*unit).is_none() {
                            return fail(5, "not loaded");
                        }
                    }
                    ok(String::new())
                }
                [_, "start", unit] => {
                    let said = if unit.ends_with(".timer") {
                        WAITING
                    } else {
                        RUNNING
                    };
                    loaded.insert((*unit).to_owned(), said.to_owned());
                    ok(String::new())
                }
                ["print", target] => match loaded.get_mut(*target) {
                    // It takes its time to stop.
                    Some(said) if said.starts_with("stopping") => {
                        let answer = ok(said.clone());
                        if said.len() > 10 {
                            loaded.remove(*target);
                        } else {
                            said.push_str("...");
                        }
                        answer
                    }
                    Some(said) => ok(said.clone()),
                    None => fail(113, "Could not find service"),
                },
                ["bootout", target] => match loaded.get_mut(*target) {
                    Some(said) if said.starts_with("stuck") => fail(150, "Operation not permitted"),
                    Some(said) => {
                        *said = "stopping".to_owned();
                        fail(36, "Operation now in progress")
                    }
                    None => fail(3, "No such process"),
                },
                ["bootstrap", domain, file] => {
                    let text = fs::read_to_string(file).unwrap();
                    let label = plist_label(&text).unwrap();
                    loaded.insert(format!("{domain}/{label}"), PRINTED.to_owned());
                    ok(String::new())
                }
                _ => ok(String::new()),
            }
        }

        fn asked(&self) -> Vec<String> {
            std::mem::take(&mut *self.asked.lock().unwrap())
        }
    }

    /// A home, a prefix in it and a manager for them.
    struct Machine {
        dir: TempDir,
        prefix: Prefix,
        manager: Manager,
        fake: Fake,
    }

    impl Machine {
        fn new(linux: bool) -> Machine {
            let dir = TempDir::new("brew-manager");
            let prefix = Prefix::new(&dir.path().join("brew"));
            let fake = Fake::default();
            let mut manager = Manager::new(&prefix, dir.path(), linux, 501, fake.runner());
            manager.pause = Duration::ZERO;
            manager.boot = dir.path().join("boot");
            fs::create_dir_all(&manager.boot).unwrap();
            fs::create_dir_all(&manager.directories[0]).unwrap();
            Machine {
                dir,
                prefix,
                manager,
                fake,
            }
        }

        fn package(&self, name: &str, service: serde_json::Value) -> (Service, Keg) {
            let formula = BrewFormula {
                name: name.to_owned(),
                version: "2.0".to_owned(),
                service: Some(service),
                ..BrewFormula::default()
            };
            let linux = self.manager.linux;
            let keg = self.prefix.keg(name, "2.0");
            fs::create_dir_all(&keg.path).unwrap();
            let service = Service::read(&formula, &self.prefix, self.dir.path(), linux).unwrap();
            write_into_keg(&service, &keg, linux).unwrap();
            (service, keg)
        }

        fn redis(&self) -> (Service, Keg) {
            self.package(
                "redis",
                json!({
                    "service_run_args": [["$HOMEBREW_PREFIX/opt/redis/bin/redis-server"]],
                    "service_args": [
                        [":run_type", ":immediate"],
                        [":working_dir", "$HOMEBREW_PREFIX/var/db"],
                        [":log_path", "$HOMEBREW_PREFIX/var/log/redis.log"],
                        [":environment_variables", {":LC_ALL": "C", ":MODE": "a"}],
                    ],
                }),
            )
        }

        fn registered(&self, name: &str) -> PathBuf {
            self.manager.directories[0].join(name)
        }

        fn register(&self, name: &str, content: &str) -> PathBuf {
            let path = self.registered(name);
            fs::write(&path, content).unwrap();
            path
        }
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn systemd_starts_and_stops_a_service() {
        let machine = Machine::new(true);
        let (service, keg) = machine.redis();
        assert_eq!(machine.manager.state("redis"), State::NotRegistered);
        assert!(!machine.manager.stop("redis").unwrap());
        assert!(machine.fake.asked().is_empty());

        assert!(machine.manager.start(&service, &keg).unwrap().is_empty());
        assert_eq!(
            machine.fake.asked(),
            [
                "systemctl --user daemon-reload",
                "systemctl --user enable sh.brew.redis.service",
                "systemctl --user start sh.brew.redis.service",
            ]
        );
        let file = machine.registered("sh.brew.redis.service");
        assert_eq!(fs::read_to_string(&file).unwrap(), service.unit());
        // A copy: what happens to the package does not change what is registered.
        assert!(!crate::fs::is_link(&file));
        assert_eq!(mode(&file), 0o644);
        assert!(machine.prefix.root().join("var/db").is_dir());
        assert!(machine.prefix.root().join("var/log").is_dir());
        assert_eq!(machine.manager.state("redis"), State::Running { pid: 42 });
        assert_eq!(
            machine.manager.registered(),
            [Registered {
                formula: "redis".to_owned(),
                label: "sh.brew.redis".to_owned(),
                file: file.clone(),
                legacy: false,
                root: false,
            }]
        );

        // It runs already: nothing is stopped, even written in another order.
        let (one, two) = ("Environment=\"LC_ALL=C\"\n", "Environment=\"MODE=a\"\n");
        let unit = service.unit();
        assert!(unit.contains(&format!("{one}{two}")));
        fs::write(
            &file,
            unit.replace(one, "").replace(two, &format!("{two}{one}")),
        )
        .unwrap();
        machine.manager.start(&service, &keg).unwrap();
        assert_eq!(
            machine.fake.asked(),
            ["systemctl --user enable sh.brew.redis.service"]
        );
        machine.manager.restart(&service, &keg).unwrap();
        assert_eq!(
            machine.fake.asked()[0],
            "systemctl --user stop sh.brew.redis.service"
        );

        assert!(machine.manager.stop("redis").unwrap());
        assert_eq!(
            machine.fake.asked(),
            [
                "systemctl --user stop sh.brew.redis.service",
                "systemctl --user disable sh.brew.redis.service",
                "systemctl --user daemon-reload",
            ]
        );
        assert!(!file.exists());
        assert_eq!(machine.manager.state("redis"), State::NotRegistered);
    }

    #[test]
    fn a_service_under_a_former_name_gets_the_current_one() {
        let machine = Machine::new(true);
        let (service, keg) = machine.redis();
        let old = machine.register("homebrew.redis.service", "[Service]\nExecStart=x\n");
        machine.fake.load("homebrew.redis.service", RUNNING);
        assert_eq!(machine.manager.state("redis"), State::Running { pid: 42 });
        assert!(machine.manager.registered()[0].legacy);
        machine.manager.start(&service, &keg).unwrap();
        assert_eq!(
            machine.fake.asked(),
            [
                "systemctl --user stop homebrew.redis.service",
                "systemctl --user disable homebrew.redis.service",
                "systemctl --user daemon-reload",
                "systemctl --user enable sh.brew.redis.service",
                "systemctl --user start sh.brew.redis.service",
            ]
        );
        assert!(!old.exists());
        assert!(!machine.manager.registered()[0].legacy);
    }

    #[test]
    fn one_that_runs_for_now_is_not_started_at_login() {
        for linux in [true, false] {
            let machine = Machine::new(linux);
            let (service, keg) = machine.redis();
            let manager = &machine.manager;
            let files = || manager.registered().len();
            let running = || matches!(manager.state("redis"), State::Running { .. });
            manager.run(&service, &keg).unwrap();
            let asked = machine.fake.asked().join("\n");
            assert!(!asked.contains("systemctl --user enable"), "{asked}");
            // systemd reads its file each time; launchd has read it, and it is gone.
            assert_eq!((running(), files()), (true, usize::from(linux)));
            let var = fs::read_dir(machine.prefix.root().join("var")).unwrap();
            let hidden = |name: std::ffi::OsString| name.to_string_lossy().starts_with('.');
            assert!(!var.flatten().any(|entry| hidden(entry.file_name())));
            // It runs: nothing more is asked.
            manager.run(&service, &keg).unwrap();
            assert!(machine.fake.asked().is_empty());
            // Started again, after an upgrade: it is another process, and still for now.
            manager.restart(&service, &keg).unwrap();
            assert!(!machine.fake.asked().is_empty());
            assert_eq!((running(), files()), (true, usize::from(linux)));
            assert!(manager.stop("redis").unwrap());
            assert_eq!((manager.state("redis"), files()), (State::NotRegistered, 0));

            // Stopped for now, it is started at the next login, or before.
            manager.start(&service, &keg).unwrap();
            assert!(manager.kill("redis").unwrap());
            assert_eq!((manager.state("redis"), files()), (State::Stopped, 1));
            assert!(!manager.kill("redis").unwrap());
            manager.run(&service, &keg).unwrap();
            assert_eq!((running(), files()), (true, 1));
        }
    }

    #[test]
    fn a_timed_service_has_a_timer() {
        let machine = Machine::new(true);
        let (service, keg) = machine.package(
            "backup",
            json!({
                "service_run_args": ["$HOMEBREW_PREFIX/opt/backup/bin/backup"],
                "service_args": [[":run_type", ":cron"], [":cron", "0 4 * * *"]],
            }),
        );
        machine.manager.start(&service, &keg).unwrap();
        assert_eq!(
            machine.fake.asked(),
            [
                "systemctl --user daemon-reload",
                "systemctl --user enable sh.brew.backup.timer",
                "systemctl --user start sh.brew.backup.service",
                "systemctl --user start sh.brew.backup.timer",
            ]
        );
        let timer = machine.registered("sh.brew.backup.timer");
        assert!(timer.is_file());
        // A new version that runs all the time has none.
        let always = json!({"service_run_args": ["$HOMEBREW_PREFIX/opt/backup/bin/backup"]});
        let (always, keg) = machine.package("backup", always);
        machine.manager.start(&always, &keg).unwrap();
        assert!(!timer.exists());
        machine.manager.start(&service, &keg).unwrap();
        // Its work done, it waits for the next time.
        let done = "LoadState=loaded\nActiveState=inactive\nMainPID=0\n";
        machine.fake.load("sh.brew.backup.service", done);
        assert_eq!(machine.manager.state("backup"), State::Scheduled);
        machine.fake.asked();
        machine.manager.stop("backup").unwrap();
        assert_eq!(
            machine.fake.asked()[0],
            "systemctl --user stop sh.brew.backup.timer"
        );
        assert!(!timer.exists() && machine.manager.registered().is_empty());
    }

    #[test]
    fn systemd_says_what_a_service_does() {
        let machine = Machine::new(true);
        let state = |said: &str| {
            machine.fake.load("sh.brew.x.service", said);
            machine.manager.state("x")
        };
        let failed = "LoadState=loaded\nActiveState=failed\nMainPID=0\n";
        assert_eq!(
            state(&format!("{failed}ExecMainCode=1\nExecMainStatus=203\n")),
            State::Failed { code: 203 }
        );
        assert_eq!(
            state(&format!("{failed}ExecMainCode=2\nExecMainStatus=9\n")),
            State::Failed { code: 137 }
        );
        assert_eq!(
            state(&format!("{failed}ExecMainStatus=0\nResult=timeout\n")),
            State::Unknown("failed: timeout".to_owned())
        );
        assert_eq!(
            state("LoadState=loaded\nActiveState=activating\nMainPID=0\nExecMainStatus=1\n"),
            State::Failed { code: 1 }
        );
        assert_eq!(
            state("LoadState=loaded\nActiveState=inactive\nMainPID=0\n"),
            State::Stopped
        );
    }

    #[test]
    fn without_a_session_only_the_files_speak() {
        let mut machine = Machine::new(true);
        let (service, keg) = machine.redis();
        machine.manager.run = Box::new(|_, _| {
            Ok(Answer {
                code: Some(1),
                stdout: String::new(),
                stderr: "Failed to connect to bus: No medium found\n".to_owned(),
            })
        });
        assert_eq!(machine.manager.state("redis"), State::NotRegistered);
        let error = machine.manager.start(&service, &keg).unwrap_err();
        assert!(error.to_string().contains("No medium found"), "{error}");
        // Nothing was changed.
        assert!(machine.manager.registered().is_empty());
        assert!(!machine.prefix.root().join("var/db").exists());
        machine.register("sh.brew.redis.service", "");
        assert!(matches!(machine.manager.state("redis"), State::Unknown(_)));
    }

    #[test]
    fn launchd_starts_and_stops_a_service() {
        let machine = Machine::new(false);
        let (service, keg) = machine.redis();
        // Under its former name, started from a remote shell.
        let old = machine.register(
            "homebrew.mxcl.redis.plist",
            "<plist><dict><key>Label</key>\n<string>homebrew.mxcl.redis</string></dict></plist>",
        );
        machine.fake.load("user/501/homebrew.mxcl.redis", PRINTED);
        assert_eq!(machine.manager.state("redis"), State::Running { pid: 42 });
        machine.manager.start(&service, &keg).unwrap();
        let file = machine.registered("sh.brew.redis.plist");
        assert_eq!(
            machine.fake.asked(),
            [
                "launchctl bootout user/501/homebrew.mxcl.redis".to_owned(),
                "launchctl enable gui/501/sh.brew.redis".to_owned(),
                format!("launchctl bootstrap gui/501 {}", file.display()),
            ]
        );
        assert!(!old.exists());
        assert_eq!(fs::read_to_string(&file).unwrap(), service.plist());
        machine.manager.start(&service, &keg).unwrap();
        assert!(machine.fake.asked().is_empty());
        assert!(machine.manager.stop("redis").unwrap());
        assert_eq!(
            machine.fake.asked(),
            ["launchctl bootout gui/501/sh.brew.redis"]
        );
        assert!(!file.exists());
    }

    #[test]
    fn launchd_says_what_a_service_does() {
        let machine = Machine::new(false);
        let state = |said: &str| {
            machine.fake.load("gui/501/sh.brew.x", said);
            machine.manager.state("x")
        };
        assert_eq!(
            state("x = {\n\tlast exit code = 78: EX_CONFIG\n}"),
            State::Failed { code: 78 }
        );
        assert_eq!(state("x = {\n\tlast exit code = 0\n}"), State::Stopped);
        // At rest, but there; and one that is only to be started at login is not.
        assert_eq!(
            machine.manager.state_and_loaded("x"),
            (State::Stopped, true)
        );
        machine.register("sh.brew.y.plist", "");
        assert_eq!(
            machine.manager.state_and_loaded("y"),
            (State::Stopped, false)
        );
        let file = machine.register("sh.brew.x.plist", "<key>StartInterval</key>");
        assert_eq!(
            state(&format!(
                "x = {{\n\tpath = {}\n\tlast exit code = 0\n}}",
                file.display()
            )),
            State::Scheduled
        );
        // One that launchd keeps is not taken for stopped.
        machine.fake.load("gui/501/sh.brew.x", "stuck");
        let error = machine.manager.stop("x").unwrap_err().to_string();
        assert!(error.contains("not permitted"), "{error}");
        assert!(file.exists());
    }

    #[test]
    fn the_variables_of_the_user_are_over_those_of_the_formula() {
        for linux in [true, false] {
            let machine = Machine::new(linux);
            let (service, keg) = machine.redis();
            let variables = machine.dir.path().join(".homebrew/services");
            fs::create_dir_all(&variables).unwrap();
            let file = variables.join("redis.env");
            fs::write(&file, "# mine\n\n MODE = b=c \nnonsense\nKEY=\"<1>\"\n").unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            let notes = machine.manager.start(&service, &keg).unwrap();
            assert_eq!(notes.len(), 1);
            assert!(notes[0].ends_with("nonsense"), "{notes:?}");
            let registered = machine.manager.registered()[0].file.clone();
            // What it says stays private.
            assert_eq!(mode(&registered), 0o600);
            let text = fs::read_to_string(&registered).unwrap();
            let expected: &[&str] = if linux {
                &[
                    "Environment=\"LC_ALL=C\"\nEnvironment=\"MODE=b=c\"\n",
                    "Environment=\"KEY=\\\"<1>\\\"\"\n",
                ]
            } else {
                &[
                    "<key>KEY</key>\n\t\t<string>&quot;&lt;1&gt;&quot;</string>",
                    "<key>MODE</key>\n\t\t<string>b=c</string>",
                ]
            };
            for part in expected {
                assert!(text.contains(part), "{text}");
            }

            // Others could have written it.
            fs::set_permissions(&file, fs::Permissions::from_mode(0o620)).unwrap();
            let notes = machine.manager.restart(&service, &keg).unwrap();
            assert!(notes[0].contains("chmod go-w"), "{notes:?}");
            assert!(
                !fs::read_to_string(&registered).unwrap().contains("b=c")
                    && mode(&registered) == 0o644
            );
        }
    }

    /// Homebrew's package, older than the catalog: its service is the one it was
    /// installed with, under the name it has now.
    #[test]
    fn a_former_version_keeps_its_own_definition() {
        let machine = Machine::new(true);
        let (service, _) = machine.redis();
        let variables = machine.dir.path().join(".homebrew/services");
        fs::create_dir_all(&variables).unwrap();
        fs::write(variables.join("redis.env"), "MODE=b").unwrap();
        let keg = machine.prefix.keg("redis", "1.0");
        fs::create_dir_all(&keg.path).unwrap();
        fs::write(
            keg.path.join("homebrew.redis.service"),
            "[Service]\nExecStart=\"old\"\nEnvironment=\"MODE=a\"\n",
        )
        .unwrap();
        fs::write(
            keg.path.join("homebrew.redis.timer"),
            "[Timer]\nUnit=homebrew.redis.service\nOnUnitActiveSec=5\n",
        )
        .unwrap();
        machine.manager.start(&service, &keg).unwrap();
        let read = |name: &str| fs::read_to_string(machine.registered(name)).unwrap();
        assert_eq!(
            read("sh.brew.redis.service"),
            "[Service]\nExecStart=\"old\"\nEnvironment=\"MODE=a\"\nEnvironment=\"MODE=b\"\n"
        );
        assert_eq!(
            read("sh.brew.redis.timer"),
            "[Timer]\nUnit=sh.brew.redis.service\nOnUnitActiveSec=5\n"
        );

        let machine = Machine::new(false);
        let (service, _) = machine.redis();
        let keg = machine.prefix.keg("redis", "1.0");
        fs::create_dir_all(&keg.path).unwrap();
        let old = service
            .plist()
            .replace("redis-server", "old")
            .replace("sh.brew.redis", "homebrew.mxcl.redis");
        fs::write(keg.path.join("homebrew.mxcl.redis.plist"), &old).unwrap();
        machine.manager.start(&service, &keg).unwrap();
        assert_eq!(
            fs::read_to_string(machine.registered("sh.brew.redis.plist")).unwrap(),
            service.plist().replace("redis-server", "old")
        );
    }

    #[test]
    fn variables_go_in_a_property_list() {
        let variables = [("B".to_owned(), "&".to_owned())];
        let none = "<plist>\n<dict>\n\t<key>Label</key>\n\t<string>x</string>\n</dict>\n</plist>\n";
        let with = plist_with_environment(none, &variables);
        assert_eq!(
            with,
            "<plist>\n<dict>\n\t<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>B</key>\n\
             \t\t<string>&amp;</string>\n\t</dict>\n\t<key>Label</key>\n\t<string>x</string>\n\
             </dict>\n</plist>\n"
        );
        let more = [
            ("A".to_owned(), String::new()),
            ("B".to_owned(), "2".to_owned()),
        ];
        let both = plist_with_environment(&with, &more);
        assert_eq!(
            both,
            with.replace("\t\t<key>B", "\t\t<key>A</key>\n\t\t<string/>\n\t\t<key>B")
                .replace("&amp;", "2")
        );
        assert_eq!(plist_with_environment(&both, &[]), both);
        // The end of another one is not its end.
        let empty = "<dict>\n\t<key>EnvironmentVariables</key>\n\t<dict/>\n\t<key>KeepAlive</key>\n\t<dict>\n\t</dict>\n</dict>";
        let filled = plist_with_environment(empty, &variables);
        let rest = "<key>KeepAlive</key>\n\t<dict>\n\t</dict>\n</dict>";
        assert!(filled.ends_with(rest), "{filled}");
    }

    #[test]
    fn what_only_root_can_do_is_said_not_done() {
        for linux in [true, false] {
            let machine = Machine::new(linux);
            let (service, keg) = machine.package(
                "dnsmasq",
                json!({
                    "service_run_args": [["$HOMEBREW_PREFIX/opt/dnsmasq/sbin/dnsmasq"]],
                    "service_args": [
                        [":require_root", true],
                        [":working_dir", "$HOMEBREW_PREFIX/var/lib"],
                    ],
                }),
            );
            let root = machine.dir.path().display().to_string();
            let commands = |result: Result<(), BrewError>| match result.unwrap_err() {
                BrewError::NeedsRoot { commands, .. } => commands
                    .iter()
                    .map(|c| c.replace(&root, "~"))
                    .collect::<Vec<_>>(),
                other => panic!("{other}"),
            };
            let start = commands(machine.manager.start(&service, &keg).map(|_| ()));
            assert!(machine.fake.asked().is_empty());
            let extension = if linux { "service" } else { "plist" };
            let file = format!("sh.brew.dnsmasq.{extension}");
            let label = "sh.brew.dnsmasq";
            let from = format!("~/brew/Cellar/dnsmasq/2.0/{file}");
            if linux {
                assert_eq!(
                    start,
                    [
                        "mkdir -p ~/brew/var/lib".to_owned(),
                        format!("sudo install -m 644 {from} ~/boot/{file}"),
                        "sudo systemctl daemon-reload".to_owned(),
                        format!("sudo systemctl enable --now {label}.service"),
                    ]
                );
            } else {
                assert_eq!(
                    start,
                    [
                        "mkdir -p ~/brew/var/lib".to_owned(),
                        format!("sudo install -o root -g wheel -m 644 {from} ~/boot/{file}"),
                        format!("sudo launchctl enable system/{label}"),
                        format!("sudo launchctl bootstrap system ~/boot/{file}"),
                    ]
                );
            }

            // Root did it.
            let installed = machine.manager.boot.join(&file);
            fs::copy(keg.path.join(&file), &installed).unwrap();
            assert!(machine.manager.registered()[0].root);
            assert_eq!(machine.manager.state("dnsmasq"), State::Stopped);
            if linux {
                machine
                    .fake
                    .load(&format!("system/{label}.service"), RUNNING);
            } else {
                machine.fake.load(&format!("system/{label}"), PRINTED);
            }
            assert_eq!(machine.manager.state("dnsmasq"), State::Running { pid: 42 });
            let stop = commands(machine.manager.stop("dnsmasq").map(|_| ()));
            let stop: Vec<&str> = stop.iter().map(String::as_str).collect();
            if linux {
                assert_eq!(
                    stop,
                    [
                        "sudo systemctl disable --now sh.brew.dnsmasq.service",
                        "sudo rm ~/boot/sh.brew.dnsmasq.service",
                        "sudo systemctl daemon-reload",
                    ]
                );
            } else {
                assert_eq!(
                    stop,
                    [
                        "sudo launchctl bootout system/sh.brew.dnsmasq",
                        "sudo rm ~/boot/sh.brew.dnsmasq.plist",
                    ]
                );
            }
            assert_eq!(
                commands(machine.manager.restart(&service, &keg).map(|_| ())).len(),
                1
            );
            assert!(installed.exists() && machine.fake.asked().is_empty());
            fs::remove_file(&installed).unwrap();

            // One its user runs without root goes on.
            machine.register(&file, "");
            machine.manager.restart(&service, &keg).unwrap();
            assert_eq!(machine.manager.state("dnsmasq"), State::Running { pid: 42 });
        }
    }

    #[test]
    fn a_package_can_come_with_its_own_file() {
        let machine = Machine::new(false);
        let (service, keg) = machine.package(
            "dbus",
            json!({"service_name_args": {":macos": "org.freedesktop.dbus-session"}}),
        );
        let error = machine.manager.start(&service, &keg).unwrap_err();
        assert!(error.to_string().contains("org.freedesktop"), "{error}");
        let own = format!(
            "<plist><dict><key>Label</key><string>org.freedesktop.dbus-session</string>\
             <string>{}/bin/dbus-daemon</string></dict></plist>",
            keg.path.display()
        );
        let name = "org.freedesktop.dbus-session.plist";
        fs::write(keg.path.join(name), &own).unwrap();
        let file = machine.registered(name);
        machine.manager.start(&service, &keg).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), own);
        assert_eq!(machine.manager.state("dbus"), State::Running { pid: 42 });
        let registered = machine.manager.registered();
        assert_eq!((registered.len(), registered[0].legacy), (1, false));
        assert_eq!(registered[0].formula, "dbus");
        assert!(machine.manager.stop("dbus").unwrap());
        assert!(!file.exists());
    }

    /// `brew` or the user removed it at the same time, or two directories are the same.
    #[test]
    fn a_file_already_gone_is_not_an_error() {
        let mut machine = Machine::new(true);
        machine.register("sh.brew.redis.service", "[Service]\n");
        let same = machine.dir.path().join("same");
        std::os::unix::fs::symlink(&machine.manager.directories[0], &same).unwrap();
        machine.manager.directories.push(same);
        assert!(machine.manager.stop("redis").unwrap());
        assert!(machine.manager.registered().is_empty());
        // Nor is the new one taken for a former one.
        let (service, keg) = machine.redis();
        machine.manager.start(&service, &keg).unwrap();
        machine.manager.restart(&service, &keg).unwrap();
        assert!(machine.registered("sh.brew.redis.service").is_file());
    }

    #[test]
    fn a_file_of_the_user_is_never_removed() {
        let machine = Machine::new(false);
        let (service, keg) = machine.redis();
        // Written by hand, with the name inside of the one it was copied from.
        let text =
            "<plist><dict><key>Label</key><string>homebrew.mxcl.redis</string></dict></plist>";
        let mine = machine.register("com.me.redis.plist", text);
        assert!(machine.manager.registered().is_empty());
        machine.manager.start(&service, &keg).unwrap();
        machine.manager.stop("redis").unwrap();
        assert_eq!(fs::read_to_string(&mine).unwrap(), text);
    }

    #[test]
    fn a_service_of_another_program_is_left_alone() {
        let machine = Machine::new(false);
        let name = "org.freedesktop.dbus-session";
        let (service, keg) =
            machine.package("dbus", json!({"service_name_args": {":macos": name}}));
        let own = format!(
            "<string>{}/bin/x</string>",
            machine.prefix.opt("dbus").display()
        );
        fs::write(keg.path.join(format!("{name}.plist")), own).unwrap();
        let theirs = "<plist><string>/opt/local/bin/dbus-daemon</string></plist>";
        let elsewhere = machine.dir.path().join("elsewhere.plist");
        fs::write(&elsewhere, theirs).unwrap();
        let loaded = format!("x = {{\n\tpath = {}\n\tpid = 42\n}}", elsewhere.display());
        machine.fake.load(&format!("gui/501/{name}"), &loaded);
        // Loaded from a place that is not the user's, then registered in it.
        for file in [None, Some(machine.registered(&format!("{name}.plist")))] {
            if let Some(file) = &file {
                fs::write(file, theirs).unwrap();
                machine.fake.loaded.lock().unwrap().clear();
            }
            assert_eq!(machine.manager.state("dbus"), State::NotRegistered);
            assert!(!machine.manager.stop("dbus").unwrap());
            let error = machine.manager.start(&service, &keg).unwrap_err();
            assert!(error.to_string().contains("another program"), "{error}");
            assert!(machine.fake.asked().is_empty());
            if let Some(file) = file {
                assert_eq!(fs::read_to_string(file).unwrap(), theirs);
            }
        }
    }

    #[test]
    fn a_service_that_cannot_be_written_stays_registered() {
        let machine = Machine::new(true);
        let (service, keg) = machine.redis();
        let old = machine.register("homebrew.redis.service", "[Service]\n");
        fs::create_dir_all(machine.registered("sh.brew.redis.service/x")).unwrap();
        assert!(machine.manager.start(&service, &keg).is_err());
        assert!(old.is_file());
    }

    #[test]
    fn nothing_to_stop_where_nothing_starts_services() {
        let mut machine = Machine::new(true);
        machine.manager.run = Box::new(|_, _| Err(io::ErrorKind::NotFound.into()));
        assert!(!machine.manager.stop("redis").unwrap());
        machine.register("sh.brew.redis.service", "[Service]\n");
        assert!(machine.manager.stop("redis").is_err());
    }

    #[test]
    fn names_are_read_in_all_their_forms() {
        let machine = Machine::new(true);
        for name in [
            "sh.brew.postgresql@17.service",
            "homebrew.gtk+3.service",
            "homebrew.mxcl.nginx.service",
            "sh.brew.hister.service",
            "ferro-jq.service",
            "netatalk.service",
            "sh.brew..service",
            "sh.brew.redis.timer",
        ] {
            let text = match name {
                "sh.brew.hister.service" => {
                    format!("{}/bin/nogon", machine.prefix.opt("nogon").display())
                }
                // Built by hand in the same prefix.
                "netatalk.service" => format!("{}/bin/x", machine.prefix.root().display()),
                _ => "[Service]".to_owned(),
            };
            machine.register(name, &text);
        }
        let found: Vec<(String, bool)> = machine
            .manager
            .registered()
            .into_iter()
            .map(|r| (r.formula, r.legacy))
            .collect();
        let expected = [
            ("gtk+3", true),
            ("nginx", true),
            ("nogon", false),
            ("postgresql@17", false),
        ];
        assert_eq!(found, expected.map(|(name, old)| (name.to_owned(), old)));
    }

    #[test]
    fn paths_are_quoted_for_a_shell() {
        assert_eq!(shell(Path::new("/a/b@1+2_c.d-e")), "/a/b@1+2_c.d-e");
        assert_eq!(shell(Path::new("/a b/it's")), "'/a b/it'\\''s'");
    }

    mod names;
}
