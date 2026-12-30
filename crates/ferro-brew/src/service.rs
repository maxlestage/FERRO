//! The services of Homebrew's packages: what a formula publishes about how it runs
//! ([`Service`]), written as the files Homebrew writes, word for word, so that either
//! program can go on with a service the other started; and the service manager of the
//! system that runs them ([`Manager`]).

mod manager;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde_json::Value;

pub use manager::{Answer, Manager, Registered, Runner, State};

use crate::api::{decode, text, texts};
use crate::fs::{failed, normalize};
use crate::{BrewError, BrewFormula, Keg, Prefix, valid_name};

/// The formulas whose service has a name of its own: on macOS, on Linux. The catalog
/// says it too, but not for a package it no longer has.
const SPECIAL: [(&str, Option<&str>, Option<&str>); 4] = [
    ("dbus", Some("org.freedesktop.dbus-session"), None),
    ("netatalk", Some("io.netatalk.daemon"), Some("netatalk")),
    ("nogon", Some("sh.brew.hister"), Some("sh.brew.hister")),
    ("xinit", Some("homebrew.mxcl.startx"), None),
];

fn special(formula: &str, linux: bool) -> Option<&'static str> {
    SPECIAL
        .iter()
        .find(|(name, ..)| *name == formula)
        .and_then(|(_, macos, systemd)| if linux { *systemd } else { *macos })
}

/// The formula with this special name.
fn named(label: &str, linux: bool) -> Option<&'static str> {
    SPECIAL
        .iter()
        .map(|(formula, ..)| *formula)
        .find(|formula| special(formula, linux) == Some(label))
}

/// When it runs.
#[derive(Clone, PartialEq, Eq, Debug)]
enum When {
    /// All the time.
    Always,
    /// Every so many seconds.
    Every(u64),
    At(Cron),
}

/// `None`: any.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
struct Cron {
    minute: Option<u32>,
    hour: Option<u32>,
    day: Option<u32>,
    month: Option<u32>,
    weekday: Option<u32>,
}

impl Cron {
    fn parse(text: &str) -> Option<Cron> {
        let fields = match text {
            "@hourly" => "0 * * * *",
            "@daily" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            other => other,
        };
        let fields: Vec<Option<u32>> = fields
            .split_whitespace()
            .map(|field| match field {
                "*" => Some(None),
                number => number.parse().ok().map(Some),
            })
            .collect::<Option<_>>()?;
        let [minute, hour, day, month, weekday] = fields.try_into().ok()?;
        Some(Cron {
            minute,
            hour,
            day,
            month,
            weekday,
        })
    }

    /// As systemd writes it: `Sun *-*-* 04:00:00`.
    fn calendar(&self) -> String {
        const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        let any = |field: Option<u32>| field.map_or("*".to_owned(), |n| n.to_string());
        let two = |field: Option<u32>| field.map_or("*".to_owned(), |n| format!("{n:02}"));
        let weekday = match self.weekday {
            Some(day @ 0..=7) => format!("{} ", DAYS[day as usize % 7]),
            _ => String::new(),
        };
        format!(
            "{weekday}*-{}-{} {}:{}:00",
            any(self.month),
            any(self.day),
            two(self.hour),
            two(self.minute)
        )
    }
}

/// In which cases it is started again.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
struct KeepAlive {
    always: Option<bool>,
    successful_exit: Option<bool>,
    crashed: Option<bool>,
    path: Option<String>,
}

/// `tcp://127.0.0.1:80`
#[derive(Clone, PartialEq, Eq, Debug)]
struct Socket {
    protocol: String,
    host: String,
    port: String,
}

impl Socket {
    fn parse(text: &str) -> Option<Socket> {
        let (protocol, address) = text.split_once("://")?;
        let (host, port) = address.rsplit_once(':')?;
        (!protocol.is_empty() && !host.is_empty() && port.parse::<u16>().is_ok()).then(|| Socket {
            protocol: protocol.to_uppercase(),
            host: host.to_owned(),
            port: port.to_owned(),
        })
    }
}

/// Whether `text` is an address that a service can wait on.
pub(crate) fn is_socket(text: &str) -> bool {
    Socket::parse(text).is_some()
}

/// How a package runs as a service, on this system.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Service {
    formula: String,
    /// The version of the package this was published for.
    version: String,
    linux: bool,
    /// Its name for launchd, and for systemd.
    plist_name: String,
    unit_name: String,
    /// The program and its arguments; empty when the package comes with the file of
    /// its service.
    run: Vec<String>,
    when: When,
    keep_alive: KeepAlive,
    environment: Vec<(String, String)>,
    working_dir: Option<PathBuf>,
    root_dir: Option<PathBuf>,
    input: Option<PathBuf>,
    log: Option<PathBuf>,
    error_log: Option<PathBuf>,
    require_root: bool,
    once: bool,
    legacy_timers: bool,
    restart_delay: Option<u64>,
    throttle: Option<u64>,
    stop_timeout: Option<u64>,
    nice: Option<i64>,
    process_type: Option<String>,
    sockets: Vec<(String, Socket)>,
}

impl Service {
    /// The service of `formula` on Linux or macOS; `None` when it has none there.
    pub fn read(
        formula: &BrewFormula,
        prefix: &Prefix,
        home: &Path,
        linux: bool,
    ) -> Option<Service> {
        let raw = formula.service.as_ref()?;
        let system = if linux { ":linux" } else { ":macos" };
        // In the order Homebrew does it: `/$HOME` keeps a path one everywhere.
        let place = |text: String| {
            text.replace("$HOMEBREW_PREFIX", &prefix.root().to_string_lossy())
                .replace("$HOMEBREW_CELLAR", &prefix.cellar().to_string_lossy())
                .replace("/$HOME", &home.to_string_lossy())
        };
        let run: Vec<String> = raw
            .get("service_run_args")
            .and_then(|args| args.get(0))
            .or_else(|| raw.get("service_run_kwargs")?.get(system))
            .map(|command| texts(Some(command)))
            .unwrap_or_default()
            .into_iter()
            .map(place)
            .map(|arg| match arg.starts_with('~') {
                true => expand(&arg, prefix, home).to_string_lossy().into_owned(),
                false => arg,
            })
            .collect();
        // It becomes the name of a file: never a path.
        let name = |system: &str| {
            let name = raw.get("service_name_args")?.get(system).and_then(text);
            name.filter(|name| valid_name(name))
        };
        if run.is_empty() && name(system).is_none() {
            return None;
        }
        let default = || format!("sh.brew.{}", formula.name);
        let mut service = Service {
            formula: formula.name.clone(),
            version: formula.version.clone(),
            linux,
            plist_name: name(":macos").unwrap_or_else(default),
            unit_name: name(":linux").unwrap_or_else(default),
            run,
            when: When::Always,
            keep_alive: KeepAlive::default(),
            environment: Vec::new(),
            working_dir: None,
            root_dir: None,
            input: None,
            log: None,
            error_log: None,
            require_root: false,
            once: false,
            legacy_timers: false,
            restart_delay: None,
            throttle: None,
            stop_timeout: None,
            nice: None,
            process_type: None,
            sockets: Vec::new(),
        };
        let (mut run_type, mut interval, mut cron) = (String::new(), None, None);
        let args = raw.get("service_args").and_then(Value::as_array);
        for arg in args.into_iter().flatten() {
            let (Some(key), Some(value)) = (arg.get(0).and_then(text), arg.get(1)) else {
                continue;
            };
            let path = || Some(expand(&place(text(value)?), prefix, home));
            let yes = value.as_bool() == Some(true);
            match key.as_str() {
                "run_type" => run_type = text(value).unwrap_or_default(),
                "interval" => interval = value.as_u64(),
                "cron" => cron = text(value).as_deref().and_then(Cron::parse),
                "working_dir" => service.working_dir = path(),
                "root_dir" => service.root_dir = path(),
                "input_path" => service.input = path(),
                "log_path" => service.log = path(),
                "error_log_path" => service.error_log = path(),
                "require_root" => service.require_root = yes,
                "launch_only_once" => service.once = yes,
                "macos_legacy_timers" => service.legacy_timers = yes,
                "restart_delay" => service.restart_delay = value.as_u64(),
                "throttle_interval" => service.throttle = value.as_u64(),
                "stop_timeout" => service.stop_timeout = value.as_u64(),
                "nice" => service.nice = value.as_i64(),
                "process_type" => service.process_type = text(value),
                "keep_alive" => {
                    let field = |name: &str| value.get(name);
                    service.keep_alive = KeepAlive {
                        always: value
                            .as_bool()
                            .or_else(|| field(":always").and_then(Value::as_bool)),
                        successful_exit: field(":successful_exit").and_then(Value::as_bool),
                        crashed: field(":crashed").and_then(Value::as_bool),
                        path: field(":path").and_then(text).map(place),
                    };
                }
                "environment_variables" => {
                    service.environment = pairs(value)
                        .map(|(name, value)| (name, place(value)))
                        .collect();
                }
                "sockets" => {
                    let one = text(value).map(|socket| ("listeners".to_owned(), socket));
                    service.sockets = one
                        .into_iter()
                        .chain(pairs(value))
                        .filter_map(|(name, socket)| Some((name, Socket::parse(&socket)?)))
                        .collect();
                }
                other => tracing::warn!(
                    "the service of {} says `{other}`, which FERRO does not know",
                    formula.name
                ),
            }
        }
        service.when = match (run_type.as_str(), interval, cron) {
            ("interval", Some(seconds), _) => When::Every(seconds),
            ("cron", _, Some(cron)) => When::At(cron),
            // Better none than one that runs at the wrong time.
            ("interval" | "cron", ..) => {
                tracing::warn!("the service of {} does not say when it runs", formula.name);
                return None;
            }
            _ => When::Always,
        };
        Some(service)
    }

    /// The package it belongs to.
    pub fn formula(&self) -> &str {
        &self.formula
    }

    /// The name launchd or systemd knows it by: `sh.brew.<formula>`, but for a few.
    pub fn label(&self) -> &str {
        if self.linux {
            &self.unit_name
        } else {
            &self.plist_name
        }
    }

    /// Whether it does its work only as root (a port under 1024, the network…).
    pub fn require_root(&self) -> bool {
        self.require_root
    }

    /// Whether it runs at certain times only.
    pub fn is_timed(&self) -> bool {
        self.when != When::Always
    }

    /// The program and its arguments; empty when the package comes with the file of
    /// its service.
    pub fn command(&self) -> &[String] {
        &self.run
    }

    /// The files it writes its output to.
    pub fn logs(&self) -> Vec<&Path> {
        let mut logs: Vec<&Path> = [&self.log, &self.error_log]
            .into_iter()
            .flatten()
            .map(PathBuf::as_path)
            .filter(|path| *path != Path::new("/dev/null"))
            .collect();
        logs.dedup();
        logs
    }

    /// The directories that must be there before it starts.
    pub fn directories(&self) -> Vec<&Path> {
        let files = [&self.input, &self.log, &self.error_log]
            .into_iter()
            .flatten()
            .filter_map(|path| path.parent());
        let mut all: Vec<&Path> = [&self.working_dir, &self.root_dir]
            .into_iter()
            .flatten()
            .map(PathBuf::as_path)
            .chain(files)
            .collect();
        all.sort();
        all.dedup();
        all
    }

    /// The name of its file for the system it runs on.
    fn file_name(&self) -> String {
        file_name(self.label(), self.linux)
    }

    /// The same, with these variables over its own.
    fn with_environment(&self, variables: &[(String, String)]) -> Service {
        let mut service = self.clone();
        for (name, value) in variables {
            match service.environment.iter_mut().find(|(n, _)| n == name) {
                Some(known) => known.1.clone_from(value),
                None => service.environment.push((name.clone(), value.clone())),
            }
        }
        service
    }

    /// Its description for launchd.
    pub fn plist(&self) -> String {
        let number = |n: u64| Plist::Number(i64::try_from(n).unwrap_or(i64::MAX));
        let path = |p: &PathBuf| Plist::Text(p.to_string_lossy().into_owned());
        let list =
            |items: &[String]| Plist::List(items.iter().map(|i| i.as_str().into()).collect());
        // Every kind of session: started from a remote shell, it goes on when its user
        // logs in on the screen.
        let sessions = ["Aqua", "Background", "LoginWindow", "StandardIO", "System"];
        let calendar = |cron: &Cron| {
            Plist::Dict(
                [
                    ("Minute", cron.minute),
                    ("Hour", cron.hour),
                    ("Day", cron.day),
                    ("Month", cron.month),
                    ("Weekday", cron.weekday),
                ]
                .into_iter()
                .filter_map(|(name, value)| Some((name.to_owned(), number(value?.into()))))
                .collect(),
            )
        };
        let one = |name: &str, value: Plist| {
            Some(Plist::Dict(BTreeMap::from([(name.to_owned(), value)])))
        };
        let keep = &self.keep_alive;
        let keep_alive = match (keep.always, keep.successful_exit, keep.crashed, &keep.path) {
            (Some(always), ..) => always.then_some(Plist::Bool(true)),
            (_, Some(exit), ..) => one("SuccessfulExit", Plist::Bool(exit)),
            (_, _, Some(crashed), _) => one("Crashed", Plist::Bool(crashed)),
            (_, _, _, Some(path)) => one("PathState", path.as_str().into()),
            _ => None,
        };
        let environment = Plist::Dict(
            self.environment
                .iter()
                .map(|(name, value)| (name.clone(), value.as_str().into()))
                .collect(),
        );
        let sockets = Plist::Dict(
            self.sockets
                .iter()
                .map(|(name, socket)| {
                    let fields = [
                        ("SockNodeName", &socket.host),
                        ("SockServiceName", &socket.port),
                        ("SockProtocol", &socket.protocol),
                    ];
                    let fields = fields
                        .into_iter()
                        .map(|(key, value)| (key.to_owned(), value.as_str().into()));
                    (name.clone(), Plist::Dict(fields.collect()))
                })
                .collect(),
        );
        let entries = [
            ("Label", Some(self.plist_name.as_str().into())),
            ("ProgramArguments", Some(list(&self.run))),
            ("RunAtLoad", Some(Plist::Bool(true))),
            ("LaunchOnlyOnce", self.once.then_some(Plist::Bool(true))),
            (
                "LegacyTimers",
                self.legacy_timers.then_some(Plist::Bool(true)),
            ),
            ("ExitTimeOut", self.stop_timeout.map(number)),
            ("TimeOut", self.restart_delay.map(number)),
            ("ThrottleInterval", self.throttle.map(number)),
            (
                "ProcessType",
                self.process_type
                    .as_deref()
                    .map(|kind| capitalized(kind).as_str().into()),
            ),
            ("Nice", self.nice.map(Plist::Number)),
            (
                "StartInterval",
                match self.when {
                    When::Every(seconds) => Some(number(seconds)),
                    _ => None,
                },
            ),
            (
                "StartCalendarInterval",
                match &self.when {
                    When::At(cron) => Some(calendar(cron)),
                    _ => None,
                },
            ),
            ("WorkingDirectory", self.working_dir.as_ref().map(path)),
            ("RootDirectory", self.root_dir.as_ref().map(path)),
            ("StandardInPath", self.input.as_ref().map(path)),
            ("StandardOutPath", self.log.as_ref().map(path)),
            ("StandardErrorPath", self.error_log.as_ref().map(path)),
            (
                "EnvironmentVariables",
                (!self.environment.is_empty()).then_some(environment),
            ),
            ("KeepAlive", keep_alive),
            ("Sockets", (!self.sockets.is_empty()).then_some(sockets)),
            (
                "LimitLoadToSessionType",
                Some(Plist::List(sessions.into_iter().map(Plist::from).collect())),
            ),
        ];
        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
             \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n",
        );
        Plist::Dict(
            entries
                .into_iter()
                .filter_map(|(name, value)| Some((name.to_owned(), value?)))
                .collect(),
        )
        .write(&mut out, 0);
        out.push_str("</plist>\n");
        out
    }

    /// Its description for systemd.
    pub fn unit(&self) -> String {
        let mut unit = format!(
            "[Unit]\n\
             Description=Homebrew generated unit for {}\n\n\
             [Install]\n\
             WantedBy=default.target\n\n\
             [Service]\n",
            self.formula
        );
        let mut option = |name: &str, value: Option<String>| {
            if let Some(value) = value {
                let _ = writeln!(unit, "{name}={value}");
            }
        };
        // Specifiers (`%h`) are systemd's, not the formula's.
        let path = |prefix: &str, path: &Option<PathBuf>| {
            let path = path.as_ref()?.to_string_lossy().replace('%', "%%");
            Some(format!("{prefix}{path}"))
        };
        let kind = if self.once { "oneshot" } else { "simple" };
        option("Type", Some(kind.to_owned()));
        // Variables are for the arguments: systemd takes the program as it is.
        let command: Vec<String> = (0..)
            .zip(&self.run)
            .map(|(at, arg)| match at {
                0 => systemd_quote(arg),
                _ => systemd_quote(arg).replace('$', "$$"),
            })
            .collect();
        option("ExecStart", Some(command.join(" ")));
        let keep = &self.keep_alive;
        // `on-failure`, not `always`: it can be stopped by hand.
        let restart = if keep.always == Some(true) || keep.crashed == Some(true) {
            Some("on-failure")
        } else {
            keep.successful_exit
                .map(|exit| if exit { "on-success" } else { "on-failure" })
        };
        option("Restart", restart.map(str::to_owned));
        option("RestartSec", self.restart_delay.map(|n| n.to_string()));
        option("TimeoutStopSec", self.stop_timeout.map(|n| n.to_string()));
        option("Nice", self.nice.map(|n| n.to_string()));
        option("WorkingDirectory", path("", &self.working_dir));
        option("RootDirectory", path("", &self.root_dir));
        option("StandardInput", path("file:", &self.input));
        option("StandardOutput", path("append:", &self.log));
        option("StandardError", path("append:", &self.error_log));
        unit.push_str(&environment_lines(&self.environment));
        unit
    }

    /// What starts it at its times, for systemd.
    pub fn timer(&self) -> Option<String> {
        let (also, times) = match &self.when {
            When::Always => return None,
            // Counted from the last time it ran: something has to run it once after a restart
            // of the machine.
            When::Every(seconds) => (
                format!("Also={}.service\n", self.unit_name),
                format!("OnUnitActiveSec={seconds}"),
            ),
            When::At(cron) => (
                String::new(),
                format!("Persistent=true\nOnCalendar={}", cron.calendar()),
            ),
        };
        Some(format!(
            "[Unit]\n\
             Description=Homebrew generated timer for {}\n\n\
             [Install]\n\
             WantedBy=timers.target\n\
             {also}\n\
             [Timer]\n\
             Unit={}.service\n\
             {times}\n",
            self.formula, self.unit_name
        ))
    }
}

/// Writes the files of a service at the root of its package, as Homebrew does: those
/// of launchd and of systemd both, whatever the system. A package that comes with its
/// own keeps it. Returns the one for this system, if there is one.
pub fn write_into_keg(
    service: &Service,
    keg: &Keg,
    linux: bool,
) -> Result<Option<PathBuf>, BrewError> {
    let name = if linux {
        &service.unit_name
    } else {
        &service.plist_name
    };
    let file = keg.path.join(file_name(name, linux));
    if !service.run.is_empty() {
        let mut files = vec![
            (file_name(&service.unit_name, true), service.unit()),
            (file_name(&service.plist_name, false), service.plist()),
        ];
        if let Some(timer) = service.timer() {
            files.push((format!("{}.timer", service.unit_name), timer));
        }
        for (name, content) in files {
            write_file(&keg.path.join(name), &content, 0o644)?;
        }
    }
    Ok(file.is_file().then_some(file))
}

/// Writes a file in one step with this mode: one with secrets is never readable by
/// others, not even for a moment.
fn write_file(path: &Path, content: &str, mode: u32) -> Result<(), BrewError> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let aside = path.with_file_name(format!("{name}.ferro-{}", std::process::id()));
    let write = || -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&aside)?;
        file.write_all(content.as_bytes())?;
        file.set_permissions(Permissions::from_mode(mode))?;
        ferro_platform::flush_alone([&*aside])?;
        fs::rename(&aside, path)
    };
    write().map_err(|source| {
        let _ = fs::remove_file(&aside);
        failed("write", path)(source)
    })
}

fn file_name(label: &str, linux: bool) -> String {
    format!("{label}.{}", if linux { "service" } else { "plist" })
}

/// A path as a shell of the user would read it. One that is relative is in the prefix.
fn expand(path: &str, prefix: &Prefix, home: &Path) -> PathBuf {
    let path = match path.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
        _ => prefix.root().join(path),
    };
    normalize(&path)
}

/// The names and values of an object of the catalog.
fn pairs(value: &Value) -> impl Iterator<Item = (String, String)> + '_ {
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| Some((decode(name).1.to_owned(), text(value)?)))
}

fn capitalized(word: &str) -> String {
    let mut letters = word.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

/// `"…"` for systemd, with its specifiers (`%h`) left as text.
fn systemd_quote(text: &str) -> String {
    let mut out = String::from("\"");
    for letter in text.chars() {
        match letter {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '%' => out.push_str("%%"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn environment_lines(variables: &[(String, String)]) -> String {
    let mut out = String::new();
    for (name, value) in variables {
        let _ = writeln!(
            out,
            "Environment={}",
            systemd_quote(&format!("{name}={value}"))
        );
    }
    out
}

/// Text for XML, escaped as Homebrew does.
fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// The text that [`xml`] escaped, or another program.
fn unxml(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// A property list.
enum Plist {
    Bool(bool),
    Number(i64),
    Text(String),
    List(Vec<Plist>),
    /// By name: the order Homebrew writes them in.
    Dict(BTreeMap<String, Plist>),
}

impl From<&str> for Plist {
    fn from(text: &str) -> Plist {
        Plist::Text(text.to_owned())
    }
}

impl Plist {
    fn write(&self, out: &mut String, level: usize) {
        let tabs = "\t".repeat(level);
        let _ = match self {
            Plist::Bool(value) => writeln!(out, "{tabs}<{value}/>"),
            Plist::Number(value) => writeln!(out, "{tabs}<integer>{value}</integer>"),
            Plist::Text(text) if text.is_empty() => writeln!(out, "{tabs}<string/>"),
            Plist::Text(text) => writeln!(out, "{tabs}<string>{}</string>", xml(text)),
            Plist::List(items) => {
                let _ = writeln!(out, "{tabs}<array>");
                for item in items {
                    item.write(out, level + 1);
                }
                writeln!(out, "{tabs}</array>")
            }
            Plist::Dict(entries) if entries.is_empty() => writeln!(out, "{tabs}<dict/>"),
            Plist::Dict(entries) => {
                let _ = writeln!(out, "{tabs}<dict>");
                for (name, value) in entries {
                    let _ = writeln!(out, "{tabs}\t<key>{}</key>", xml(name));
                    value.write(out, level + 1);
                }
                writeln!(out, "{tabs}</dict>")
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;
    use serde_json::json;

    use super::*;

    const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
        <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
        \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
        <plist version=\"1.0\">\n<dict>\n";
    const SESSIONS: &str = "\t<key>LimitLoadToSessionType</key>\n\t<array>\n\
        \t\t<string>Aqua</string>\n\t\t<string>Background</string>\n\
        \t\t<string>LoginWindow</string>\n\t\t<string>StandardIO</string>\n\
        \t\t<string>System</string>\n\t</array>\n";

    fn read(service: Value, linux: bool) -> Option<Service> {
        let formula = BrewFormula {
            name: "beanstalkd".to_owned(),
            version: "1.0".to_owned(),
            service: Some(service),
            ..BrewFormula::default()
        };
        Service::read(
            &formula,
            &Prefix::new(Path::new("/p")),
            Path::new("/home/me"),
            linux,
        )
    }

    /// A service with these settings.
    fn with(args: Value) -> Service {
        let raw = json!({
            "service_run_args": [["$HOMEBREW_PREFIX/opt/beanstalkd/bin/beanstalkd", "test"]],
            "service_args": args,
        });
        read(raw, true).unwrap()
    }

    #[test]
    fn a_complete_service_is_written_as_homebrew_does() {
        let service = with(json!([
            [":run_type", ":immediate"],
            [":error_log_path", "$HOMEBREW_PREFIX/var/log/beanstalkd.error.log"],
            [":log_path", "$HOMEBREW_PREFIX/var/log/beanstalkd.log"],
            [":input_path", "$HOMEBREW_PREFIX/var/in/beanstalkd"],
            [":require_root", true],
            [":root_dir", "$HOMEBREW_PREFIX/var"],
            [":working_dir", "$HOMEBREW_PREFIX/var"],
            [":keep_alive", {":always": true}],
            [":process_type", ":interactive"],
            [":restart_delay", 30],
            [":throttle_interval", 5],
            [":stop_timeout", 60],
            [":nice", -15],
            [":macos_legacy_timers", true],
            [":environment_variables", {":FOO": "BAR", ":PATH": "$HOMEBREW_PREFIX/bin:/bin"}],
        ]));
        assert!(service.require_root() && !service.is_timed());
        assert_eq!(service.timer(), None);
        assert_eq!(
            service.directories(),
            [
                Path::new("/p/var"),
                Path::new("/p/var/in"),
                Path::new("/p/var/log")
            ]
        );
        assert_eq!(
            service.unit(),
            "[Unit]\nDescription=Homebrew generated unit for beanstalkd\n\n\
             [Install]\nWantedBy=default.target\n\n\
             [Service]\nType=simple\n\
             ExecStart=\"/p/opt/beanstalkd/bin/beanstalkd\" \"test\"\n\
             Restart=on-failure\nRestartSec=30\nTimeoutStopSec=60\nNice=-15\n\
             WorkingDirectory=/p/var\nRootDirectory=/p/var\n\
             StandardInput=file:/p/var/in/beanstalkd\n\
             StandardOutput=append:/p/var/log/beanstalkd.log\n\
             StandardError=append:/p/var/log/beanstalkd.error.log\n\
             Environment=\"FOO=BAR\"\nEnvironment=\"PATH=/p/bin:/bin\"\n"
        );
        assert_eq!(
            service.plist(),
            format!(
                "{HEAD}\t<key>EnvironmentVariables</key>\n\t<dict>\n\
                 \t\t<key>FOO</key>\n\t\t<string>BAR</string>\n\
                 \t\t<key>PATH</key>\n\t\t<string>/p/bin:/bin</string>\n\t</dict>\n\
                 \t<key>ExitTimeOut</key>\n\t<integer>60</integer>\n\
                 \t<key>KeepAlive</key>\n\t<true/>\n\
                 \t<key>Label</key>\n\t<string>sh.brew.beanstalkd</string>\n\
                 \t<key>LegacyTimers</key>\n\t<true/>\n\
                 {SESSIONS}\
                 \t<key>Nice</key>\n\t<integer>-15</integer>\n\
                 \t<key>ProcessType</key>\n\t<string>Interactive</string>\n\
                 \t<key>ProgramArguments</key>\n\t<array>\n\
                 \t\t<string>/p/opt/beanstalkd/bin/beanstalkd</string>\n\
                 \t\t<string>test</string>\n\t</array>\n\
                 \t<key>RootDirectory</key>\n\t<string>/p/var</string>\n\
                 \t<key>RunAtLoad</key>\n\t<true/>\n\
                 \t<key>StandardErrorPath</key>\n\
                 \t<string>/p/var/log/beanstalkd.error.log</string>\n\
                 \t<key>StandardInPath</key>\n\t<string>/p/var/in/beanstalkd</string>\n\
                 \t<key>StandardOutPath</key>\n\t<string>/p/var/log/beanstalkd.log</string>\n\
                 \t<key>ThrottleInterval</key>\n\t<integer>5</integer>\n\
                 \t<key>TimeOut</key>\n\t<integer>30</integer>\n\
                 \t<key>WorkingDirectory</key>\n\t<string>/p/var</string>\n\
                 </dict>\n</plist>\n"
            )
        );
    }

    #[test]
    fn it_is_started_again_when_the_formula_says_so() {
        // The setting, then launchd's and systemd's.
        for (keep, plist, unit) in [
            (json!({":always": true}), "\n\t<true/>", "on-failure"),
            (json!({":always": false}), "", ""),
            (
                json!({":successful_exit": true}),
                "\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<true/>\n\t</dict>",
                "on-success",
            ),
            (
                json!({":successful_exit": false, ":crashed": true}),
                "\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>",
                "on-failure",
            ),
            (
                json!({":crashed": true}),
                "\n\t<dict>\n\t\t<key>Crashed</key>\n\t\t<true/>\n\t</dict>",
                "on-failure",
            ),
            (
                json!({":path": "$HOMEBREW_PREFIX/x"}),
                "\n\t<dict>\n\t\t<key>PathState</key>\n\t\t<string>/p/x</string>\n\t</dict>",
                "",
            ),
        ] {
            let service = with(json!([[":keep_alive", keep]]));
            let part = format!("<key>KeepAlive</key>{plist}");
            assert_eq!(service.plist().contains(&part), !plist.is_empty(), "{part}");
            assert_eq!(service.plist().contains("KeepAlive"), !plist.is_empty());
            let line = format!("Restart={unit}\n");
            assert_eq!(service.unit().contains(&line), !unit.is_empty(), "{line}");
            assert_eq!(service.unit().contains("Restart="), !unit.is_empty());
        }
    }

    #[test]
    fn a_service_runs_at_its_times() {
        let every = with(json!([[":run_type", ":interval"], [":interval", 5]]));
        assert_eq!(
            every.timer().unwrap(),
            "[Unit]\nDescription=Homebrew generated timer for beanstalkd\n\n\
             [Install]\nWantedBy=timers.target\nAlso=sh.brew.beanstalkd.service\n\n\
             [Timer]\nUnit=sh.brew.beanstalkd.service\nOnUnitActiveSec=5\n"
        );
        let plist = every.plist();
        assert!(plist.contains("<key>StartInterval</key>\n\t<integer>5</integer>"));

        for (cron, calendar) in [
            ("@hourly", "*-*-* *:00:00"),
            ("@daily", "*-*-* 00:00:00"),
            ("@weekly", "Sun *-*-* 00:00:00"),
            ("@monthly", "*-*-1 00:00:00"),
            ("@yearly", "*-1-1 00:00:00"),
            ("5 5 5 5 5", "Fri *-5-5 05:05:00"),
            ("0 4 * * 7", "Sun *-*-* 04:00:00"),
        ] {
            let at = with(json!([[":run_type", ":cron"], [":cron", cron]]));
            let end = format!("Persistent=true\nOnCalendar={calendar}\n");
            assert!(at.timer().unwrap().ends_with(&end), "{cron}");
        }
        let at = with(json!([[":run_type", ":cron"], [":cron", "25 6 * * *"]]));
        assert!(at.plist().contains(
            "<key>StartCalendarInterval</key>\n\t<dict>\n\t\t<key>Hour</key>\n\
             \t\t<integer>6</integer>\n\t\t<key>Minute</key>\n\t\t<integer>25</integer>\n\
             \t</dict>"
        ));
        // An interval is nothing without its type, and a wrong time is no time.
        assert!(!with(json!([[":interval", 5]])).is_timed());
        let wrong = json!({
            "service_run_args": ["x"],
            "service_args": [[":run_type", ":cron"], [":cron", "1 2 3 4"]],
        });
        assert_eq!(read(wrong, true), None);
    }

    #[test]
    fn sockets_are_for_launchd() {
        for (sockets, name) in [
            (json!("tcp://127.0.0.1:80"), "listeners"),
            (json!({":Socket": "tcp://127.0.0.1:80"}), "Socket"),
        ] {
            let service = with(json!([[":sockets", sockets]]));
            let part = format!(
                "\t<key>Sockets</key>\n\t<dict>\n\t\t<key>{name}</key>\n\t\t<dict>\n\
                 \t\t\t<key>SockNodeName</key>\n\t\t\t<string>127.0.0.1</string>\n\
                 \t\t\t<key>SockProtocol</key>\n\t\t\t<string>TCP</string>\n\
                 \t\t\t<key>SockServiceName</key>\n\t\t\t<string>80</string>\n\
                 \t\t</dict>\n\t</dict>\n"
            );
            assert!(service.plist().contains(&part), "{}", service.plist());
            assert!(!service.unit().contains("ocket"));
        }
    }

    #[test]
    fn a_service_can_be_for_one_system_only() {
        let podman = json!({"service_run_kwargs": {":linux": ["$HOMEBREW_PREFIX/opt/x", "0"]}});
        assert_eq!(
            read(podman.clone(), true).unwrap().command(),
            ["/p/opt/x", "0"]
        );
        assert_eq!(read(podman, false), None);
        let dbus = json!({"service_name_args": {":macos": "org.freedesktop.dbus-session"}});
        assert_eq!(read(dbus.clone(), true), None);
        let dbus = read(dbus, false).unwrap();
        assert_eq!(dbus.label(), "org.freedesktop.dbus-session");
        assert!(dbus.command().is_empty());
    }

    #[test]
    fn paths_and_text_are_made_safe() {
        let raw = json!({
            "service_run_args": [[
                "$HOMEBREW_CELLAR/x", "/$HOME/.sleep", "~/a", "\\:80", "a \"b\" & <c> 'd'", "$1 %h"
            ]],
            "service_args": [
                [":working_dir", "/$HOME"],
                [":log_path", "/dev/null"],
                [":error_log_path", "~/x/../log"],
                [":environment_variables", {":A": "%\"\\"}],
            ],
        });
        let service = read(raw, true).unwrap();
        assert_eq!(
            service.command()[..4],
            ["/p/Cellar/x", "/home/me/.sleep", "/home/me/a", ":80"]
        );
        assert_eq!(service.logs(), [Path::new("/home/me/log")]);
        let unit = service.unit();
        assert!(unit.contains(r#""a \"b\" & <c> 'd'" "$$1 %%h""#), "{unit}");
        assert!(unit.contains("WorkingDirectory=/home/me\n"), "{unit}");
        assert!(unit.contains(r#"Environment="A=%%\"\\""#), "{unit}");
        assert!(
            service
                .plist()
                .contains("<string>a &quot;b&quot; &amp; &lt;c&gt; &#39;d&#39;</string>")
        );
        assert_eq!(unxml(&xml("&lt; 'a' \"")), "&lt; 'a' \"");
    }

    #[test]
    fn the_program_is_not_an_argument_for_systemd() {
        let service = read(json!({"service_run_args": [["/a$b/x%y", "$c"]]}), true).unwrap();
        let unit = service.unit();
        assert!(unit.contains("ExecStart=\"/a$b/x%%y\" \"$$c\"\n"), "{unit}");
    }

    #[test]
    fn a_name_is_never_a_path() {
        let raw = json!({
            "service_run_args": ["x"],
            "service_name_args": {":linux": "../../x", ":macos": "/x"},
        });
        assert_eq!(
            read(raw.clone(), true).unwrap().label(),
            "sh.brew.beanstalkd"
        );
        assert_eq!(read(raw, false).unwrap().label(), "sh.brew.beanstalkd");
    }

    #[test]
    fn the_files_are_at_the_root_of_the_package() {
        let dir = TempDir::new("brew-service");
        let keg = Keg {
            name: "beanstalkd".to_owned(),
            version: "1.0".to_owned(),
            path: dir.path().to_path_buf(),
        };
        let service = with(json!([[":run_type", ":interval"], [":interval", 5]]));
        // What an interrupted installation left.
        fs::write(dir.path().join("sh.brew.beanstalkd.plist"), "").unwrap();
        let file = write_into_keg(&service, &keg, true).unwrap().unwrap();
        assert_eq!(file, dir.path().join("sh.brew.beanstalkd.service"));
        let mut names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["plist", "service", "timer"].map(|e| format!("sh.brew.beanstalkd.{e}"))
        );
        let plist = fs::read_to_string(dir.path().join(&names[0])).unwrap();
        assert_eq!(plist, service.plist());

        // Its own file is kept; without one, there is none.
        let own = json!({"service_name_args": {":linux": "netatalk"}});
        let own = read(own, true).unwrap();
        assert_eq!(write_into_keg(&own, &keg, true).unwrap(), None);
        let file = dir.path().join("netatalk.service");
        fs::write(&file, "its own").unwrap();
        assert_eq!(
            write_into_keg(&own, &keg, true).unwrap(),
            Some(file.clone())
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "its own");
    }
}
