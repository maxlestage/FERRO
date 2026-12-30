//! Building software from source: Cargo, Make, CMake, Meson, or a custom command.
//!
//! The build tools are programs of the system, called by FERRO: the engine itself
//! stays Rust. A build is code from a formula running with the rights of the user:
//!
//! - what will run is known before it runs ([`steps`]), so that it can be shown and
//!   accepted;
//! - it runs in its own directory, with a reduced environment (no secrets of the
//!   shell: only what build tools need);
//! - everything it prints goes to a log, headed by the environment of the build
//!   (system, tool versions, jobs, isolation);
//! - it is **isolated** when the system offers a way ([`Isolation`]): bubblewrap on
//!   Linux, `sandbox-exec` on macOS. An isolated build has no network (but the step
//!   that fetches Cargo dependencies) and can write only in its build directory,
//!   its temporary directory and FERRO's Cargo cache. It reads only the programs
//!   and libraries of the system and its toolchains ([`View`]): neither the home
//!   directory of the user (SSH and signing keys, cloud credentials, browser
//!   profiles…) nor anything else of the machine. Without one, the build runs
//!   with the rights of the user, and FERRO says so: it does not claim an isolation
//!   it does not have;
//! - it runs in the same conditions everywhere (`stable`), what it was made with is
//!   written down ([`Record`]), and two builds can be compared ([`compare`]).

use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use ferro_model::Build;
use ferro_platform::remove_tree;

mod causes;
mod compare;
mod downloads;
mod fetch;
mod homes;
mod isolated;
mod settings;
mod stable;
mod toolchain;

pub use causes::{Cause, Explanation, Location};
pub use compare::{Difference, Side, compare, count, hidden, only_unstable};
use downloads::Downloads;
pub use downloads::shared_downloads;
use fetch::Fetch;
use homes::Homes;
pub use isolated::{Contained, Ended, run_isolated};
use settings::Settings;
pub use settings::cargo_homes;
use stable::Place;
pub use stable::{list_otherwise, source_date};
pub use toolchain::{Change, JOBS, Package, Record, Tool};

#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error("`{0}` is not a build system: use cargo, make, cmake, meson or custom")]
    UnknownSystem(String),
    #[error("a `custom` build needs a `command`")]
    MissingCommand,
    #[error("{tool} is needed to build this package, and it is not installed")]
    MissingTool { tool: String },
    #[error(
        "{tool} is installed in your home directory, which a build does not see, and does not run without it ({said}): `ferro config set build.readable {readable}` shows builds the files it needs (with what this setting holds already, if any)"
    )]
    HiddenTool {
        tool: String,
        said: String,
        readable: String,
    },
    #[error("the build failed at `{step}` (exit {code}): see {log}")]
    Failed {
        step: String,
        code: String,
        log: String,
    },
    #[error(
        "the build failed at `{step}`: {registry} wants a credential, and FERRO gives a build none of yours. The source archive of the package can hold its dependencies (`cargo vendor`), or a mirror that asks for none can be set in ~/.cargo/config.toml: see {log}"
    )]
    Credential {
        step: String,
        registry: String,
        log: String,
    },
    #[error(
        "the build failed at `{step}`, which has the network and runs nothing the source chooses. It did without what the source sets for Cargo there, which may be why: {left}. See {log}"
    )]
    Fetch {
        step: String,
        left: String,
        log: String,
    },
    #[error("the settings of Cargo cannot be read: {0}")]
    Settings(String),
    #[error("the build did not produce `{0}`, which the formula declares in install.artifacts")]
    MissingArtifact(String),
    #[error("`{0}` is not a path inside the build directory")]
    UnsafeArtifact(String),
    #[error("cannot {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
}

fn io(action: &'static str, path: &Path, source: std::io::Error) -> BuildError {
    BuildError::Io {
        action,
        path: path.display().to_string(),
        source,
    }
}

/// The build systems FERRO knows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum System {
    Cargo,
    Make,
    Cmake,
    Meson,
    Custom,
}

impl System {
    pub const ALL: [System; 5] = [
        System::Cargo,
        System::Make,
        System::Cmake,
        System::Meson,
        System::Custom,
    ];

    pub fn parse(text: &str) -> Result<System, BuildError> {
        match text {
            "cargo" => Ok(System::Cargo),
            "make" => Ok(System::Make),
            "cmake" => Ok(System::Cmake),
            "meson" => Ok(System::Meson),
            "custom" => Ok(System::Custom),
            other => Err(BuildError::UnknownSystem(other.to_owned())),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            System::Cargo => "cargo",
            System::Make => "make",
            System::Cmake => "cmake",
            System::Meson => "meson",
            System::Custom => "custom",
        }
    }

    /// The tool a build of this kind needs, and how to ask its version.
    fn tool(self) -> Option<(&'static str, &'static str)> {
        match self {
            System::Cargo => Some(("cargo", "--version")),
            System::Make => Some(("make", "--version")),
            System::Cmake => Some(("cmake", "--version")),
            System::Meson => Some(("meson", "--version")),
            System::Custom => None,
        }
    }
}

/// One command of a build.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Step {
    pub program: String,
    pub args: Vec<String>,
    /// Needs the network (fetching dependencies): an isolated build allows it for
    /// this step only, still writing only where the build may.
    pub network: bool,
}

impl Step {
    fn new(program: &str, args: &[&str]) -> Step {
        Step {
            program: program.to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            network: false,
        }
    }

    fn online(mut self) -> Step {
        self.network = true;
        self
    }

    /// A command of the formula, run by the shell.
    fn shell(command: &str) -> Step {
        Step::new("sh", &["-c", command])
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.program == "sh" && self.args.first().map(String::as_str) == Some("-c") {
            return f.write_str(self.args.get(1).map_or("", String::as_str));
        }
        write!(f, "{}", self.program)?;
        for arg in &self.args {
            write!(f, " {arg}")?;
        }
        Ok(())
    }
}

/// What a build will run, in order: the command of the formula when it has one, the
/// usual commands of its build system otherwise.
pub fn steps(build: &Build, jobs: usize) -> Result<Vec<Step>, BuildError> {
    let system = System::parse(&build.system)?;
    if let Some(command) = build.command.as_deref().filter(|c| !c.trim().is_empty()) {
        return Ok(vec![Step::shell(command)]);
    }
    let jobs = jobs.max(1).to_string();
    Ok(match system {
        // The dependencies are fetched first, so that the build itself runs without
        // network. No code of the package runs then, nor a program it chooses: this
        // step runs outside of its directory (`fetch`).
        System::Cargo => vec![
            Step::new("cargo", &["fetch"]).online(),
            Step::new(
                "cargo",
                &["build", "--release", "--offline", "--jobs", &jobs],
            ),
        ],
        System::Make => vec![Step::new("make", &["-j", &jobs])],
        System::Cmake => vec![
            Step::new(
                "cmake",
                &["-S", ".", "-B", "build", "-DCMAKE_BUILD_TYPE=Release"],
            ),
            Step::new("cmake", &["--build", "build", "--parallel", &jobs]),
        ],
        System::Meson => vec![
            Step::new("meson", &["setup", "build", "--buildtype=release"]),
            Step::new("meson", &["compile", "-C", "build", "-j", &jobs]),
        ],
        System::Custom => return Err(BuildError::MissingCommand),
    })
}

/// The environment variables a build keeps from the shell; everything else (tokens,
/// credentials…) is left out, or is the same for every user (`stable`).
const KEPT: [&str; 9] = [
    // The certificates of the machine, for the step that fetches dependencies.
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CARGO_HTTP_CAINFO",
    "PATH",
    "CC",
    "CXX",
    "PKG_CONFIG_PATH",
    "SDKROOT",
    "MACOSX_DEPLOYMENT_TARGET",
];

/// The proxies of the machine, which may hold a password: only for what may use the
/// network.
const PROXIES: [&str; 6] = [
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "NO_PROXY",
    "no_proxy",
];

/// How a build runs.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub jobs: usize,
    /// Where everything the build prints goes.
    pub log: PathBuf,
    /// Shown at the top of the log: the package being built.
    pub label: String,
    /// A directory of its own, removed at the end: its temporary directory
    /// (`TMPDIR`), its Cargo cache (`CARGO_HOME`) and its home (`HOME`).
    pub temp: PathBuf,
    /// The crates that builds share ([`shared_downloads`]); `None`: none.
    pub downloads: Option<PathBuf>,
    /// Where the user has settings of Cargo ([`cargo_homes`]).
    pub cargo_homes: Vec<PathBuf>,
    /// The FERRO packages the build uses, for its record.
    pub packages: Vec<Package>,
    /// How the build is isolated; `None`: it is not.
    pub isolation: Option<Isolation>,
    /// Directories an isolated build may read even inside the home directory
    /// (FERRO's packages and commands, which a build may use as tools).
    pub readable: Vec<PathBuf>,
    /// The date the build is told ([`source_date`]).
    pub source_date: u64,
}

/// The programs and libraries of the system an isolated build may read, where they
/// exist: nothing else of the machine is shown to it (no home directory, no other
/// user, no `/var`, `/run`, `/mnt`, no other disk).
#[cfg(not(target_os = "macos"))]
const SYSTEM: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/libx32",
    "/opt",
    "/nix",
    "/gnu",
    "/run/current-system",
    "/sys/devices/system/cpu",
    // Of /etc, what tools and the name resolution need: no other setting.
    "/etc/alternatives",
    "/etc/ssl",
    "/etc/ca-certificates",
    "/etc/ca-certificates.conf",
    "/etc/pki",
    "/etc/crypto-policies",
    "/etc/static",
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/host.conf",
    "/etc/gai.conf",
    "/etc/nsswitch.conf",
    "/etc/services",
    "/etc/protocols",
    "/etc/passwd",
    "/etc/group",
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/ld.so.conf.d",
    "/etc/localtime",
    "/etc/os-release",
    "/etc/pkgconfig",
];
#[cfg(target_os = "macos")]
const SYSTEM: &[&str] = &[
    "/System",
    "/usr",
    "/bin",
    "/sbin",
    "/opt",
    "/nix",
    "/dev",
    "/Library/Developer",
    "/Library/Frameworks",
    "/Library/Apple",
    "/Library/Java",
    "/Library/Perl",
    "/Library/Ruby",
    "/Library/Python",
    "/Library/Preferences/com.apple.dt.Xcode.plist",
    "/Library/Keychains/System.keychain",
    "/private/etc/ssl",
    "/private/etc/hosts",
    "/private/etc/resolv.conf",
    "/private/etc/passwd",
    "/private/etc/group",
    "/private/etc/paths",
    "/private/etc/paths.d",
    "/private/etc/shells",
    "/private/etc/services",
    "/private/etc/protocols",
    "/private/etc/localtime",
    "/private/var/db/xcode_select_link",
    "/private/var/db/timezone",
    "/private/var/db/mds",
    "/private/var/select",
    "/private/var/run/resolv.conf",
];

/// What an isolated build can read: the programs and libraries of the system, its
/// toolchains, the directories it may write, and nothing else of the machine. The
/// home directory is shown empty but for the `readable` paths inside it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct View {
    /// The home directory (`HOME`), when there is one.
    pub home: Option<PathBuf>,
    /// The system directories and files, of [`SYSTEM`], that exist here.
    pub system: Vec<PathBuf>,
    /// The toolchains and settings a build may need: `~/.cargo`, `~/.rustup`, the
    /// directories of the `PATH`, the certificates of the machine, FERRO's tools,
    /// and what `build.readable` adds.
    pub readable: Vec<PathBuf>,
    /// Credentials inside readable directories (`~/.cargo/credentials.toml`), and the
    /// settings of Cargo, which may hold some.
    pub masked: Vec<PathBuf>,
    /// Directories shown empty though they are in one of the system: a home directory in
    /// `/opt` or `/usr/local`. What is `readable` in them is shown.
    pub hidden: Vec<PathBuf>,
    /// What the build may read, and not write, in a directory it may write.
    fixed: Vec<Place>,
    /// Where a step that has the network runs, instead of the directory of the build.
    outside: Option<Place>,
    /// Files whose metadata only can be read: the log the build writes to through
    /// its output, which tools inspect (`fstat`).
    pub metadata: Vec<PathBuf>,
}

impl View {
    /// The view of this machine for a build that may also read `extra`.
    pub fn of_machine(extra: &[PathBuf]) -> View {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let mut candidates = Vec::new();
        if let Some(home) = &home {
            candidates.extend([home.join(".cargo"), home.join(".rustup")]);
        }
        candidates.extend(
            [
                "CARGO_HOME",
                "RUSTUP_HOME",
                "SSL_CERT_FILE",
                "SSL_CERT_DIR",
                "CARGO_HTTP_CAINFO",
            ]
            .into_iter()
            .filter_map(var),
        );
        if let Some(path) = std::env::var_os("PATH") {
            candidates.extend(std::env::split_paths(&path));
        }
        candidates.extend(extra.iter().cloned());
        let system: Vec<PathBuf> = SYSTEM.iter().map(PathBuf::from).collect();
        View::new(home.as_deref(), &system, &candidates)
    }

    /// The view that shows the `system` paths and the `candidates` which exist.
    fn new(home: Option<&Path>, system: &[PathBuf], candidates: &[PathBuf]) -> View {
        let home = home.and_then(|h| h.canonicalize().ok());
        let system: Vec<PathBuf> = system.iter().filter(|p| p.exists()).cloned().collect();
        let (hidden, private) = hidden_home(home.as_deref(), &system);
        let mut readable: Vec<PathBuf> = Vec::new();
        for candidate in candidates {
            let Ok(path) = candidate.canonicalize() else {
                continue;
            };
            // The home directory or a directory above it (a `PATH` with `/` or
            // `/home` in it) would show all of it.
            let shows_home = home.as_ref().is_some_and(|home| home.starts_with(&path));
            let shown = !hidden.iter().any(|h| path.starts_with(h))
                && system.iter().any(|s| path.starts_with(s));
            let known = readable.contains(&path) || shown;
            if path.parent().is_some() && !shows_home && !known {
                readable.push(path);
            }
        }
        let mut view = View {
            home,
            system,
            readable,
            masked: Vec::new(),
            hidden,
            fixed: Vec::new(),
            outside: None,
            metadata: Vec::new(),
        };
        let credentials: Vec<PathBuf> = view
            .readable
            .iter()
            .flat_map(|dir| [dir.join("credentials"), dir.join("credentials.toml")])
            .collect();
        view.mask(&credentials);
        view.mask(&private);
        view
    }

    /// Whether a build sees what is in `path`.
    fn shows(&self, path: &Path) -> bool {
        let Ok(path) = path.canonicalize() else {
            return false;
        };
        let within = |all: &[PathBuf]| all.iter().any(|d| path.starts_with(d));
        within(&self.readable) || within(&self.system) && !within(&self.hidden)
    }

    /// Hides `files`, those the build would see: a link is followed, and leads nowhere
    /// when its file is not shown.
    fn mask(&mut self, files: &[PathBuf]) {
        for file in files {
            let Ok(path) = file.canonicalize() else {
                continue;
            };
            if path.is_file() && self.shows(&path) && !self.masked.contains(&path) {
                self.masked.push(path);
            }
        }
    }
}

/// What to hide of a home directory that is in a directory of the system, which a build
/// is shown whole: the directories, and the files. All of it; or, when it holds the
/// programs of the system too (`/usr/local`, `/opt`), what a home directory hides
/// itself: `.ssh`, `.netrc`…
fn hidden_home(home: Option<&Path>, system: &[PathBuf]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let Some(home) = home.filter(|home| system.iter().any(|s| home.starts_with(s))) else {
        return (Vec::new(), Vec::new());
    };
    let shared = ["/usr/local", "/usr/bin", "/usr/sbin", "/usr/lib"].map(Path::new);
    if !shared.contains(&home) && !system.iter().any(|s| s == home) {
        return (vec![home.to_path_buf()], Vec::new());
    }
    let entries = fs::read_dir(home).into_iter().flatten().flatten();
    entries
        .filter(|entry| entry.file_name().as_encoded_bytes().starts_with(b"."))
        .map(|entry| entry.path())
        .partition(|path| path.symlink_metadata().is_ok_and(|meta| meta.is_dir()))
}

/// A way of isolating builds that this system offers.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Isolation {
    /// Linux: [bubblewrap](https://github.com/containers/bubblewrap), with
    /// namespaces: the whole system read-only, a private `/tmp`, no network, no
    /// other processes.
    Bubblewrap {
        version: String,
        /// The `bwrap` that was tried, found once in the `PATH`: the one every
        /// build runs.
        program: PathBuf,
    },
    /// macOS: `sandbox-exec`, with a Seatbelt profile denying the network and
    /// writes outside the build.
    SandboxExec,
}

impl fmt::Display for Isolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Isolation::Bubblewrap { version, .. } => write!(f, "bubblewrap {version}"),
            Isolation::SandboxExec => f.write_str("sandbox-exec (macOS Seatbelt)"),
        }
    }
}

impl Isolation {
    /// The isolation this system offers, or why there is none: the tool is missing,
    /// or it is there and cannot isolate here (user namespaces turned off…).
    pub fn detect() -> Result<Isolation, String> {
        let works = |program: &str, args: &[&str]| {
            Command::new(program)
                .args(args)
                .env_clear()
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        };
        if cfg!(target_os = "macos") {
            if !Path::new("/usr/bin/sandbox-exec").is_file() {
                return Err("sandbox-exec is missing from /usr/bin".to_owned());
            }
            if !works(
                "/usr/bin/sandbox-exec",
                &["-p", "(version 1)(allow default)", "/usr/bin/true"],
            ) {
                return Err("sandbox-exec cannot apply a profile here".to_owned());
            }
            return Ok(Isolation::SandboxExec);
        }
        let Some(program) = in_path("bwrap") else {
            return Err("bubblewrap (bwrap) is not installed".to_owned());
        };
        let program_text = program.display().to_string();
        let Some(version) = tool_version(&program_text, "--version") else {
            return Err("bubblewrap (bwrap) is not installed".to_owned());
        };
        let version = version.trim_start_matches("bubblewrap").trim().to_owned();
        let trial = [
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--unshare-all",
            "--die-with-parent",
            "true",
        ];
        if !works(&program_text, &trial) {
            return Err(format!(
                "bubblewrap {version} is installed but cannot create a sandbox here (unprivileged user namespaces may be turned off)"
            ));
        }
        Ok(Isolation::Bubblewrap { version, program })
    }

    /// The command that runs `step` in the first of the `writable` directories,
    /// isolated: only these can be written, and only what `view` shows can be read.
    fn command(&self, step: &Step, writable: &[Place], view: &View) -> Command {
        match self {
            Isolation::Bubblewrap { program, .. } => {
                // An empty root, then what the build may see of the machine.
                let mut command = Command::new(program);
                for path in &view.system {
                    command.arg("--ro-bind").arg(path).arg(path);
                }
                command.args(["--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"]);
                for path in &view.hidden {
                    command.arg("--tmpfs").arg(path);
                }
                if let Some(home) = &view.home {
                    command.arg("--dir").arg(home);
                }
                for path in &view.readable {
                    command.arg("--ro-bind").arg(path).arg(path);
                }
                for place in writable {
                    command.arg("--bind").arg(&place.real).arg(&place.seen);
                }
                for place in &view.fixed {
                    command.arg("--ro-bind").arg(&place.real).arg(&place.seen);
                }
                if let Some(place) = view.outside.as_ref().filter(|_| step.network) {
                    command.arg("--ro-bind").arg(&place.real).arg(&place.seen);
                }
                for file in &view.masked {
                    command.arg("--ro-bind").arg("/dev/null").arg(file);
                }
                // Everything in place, the root itself becomes read-only.
                for path in &view.hidden {
                    command.arg("--remount-ro").arg(path);
                }
                command.args(["--remount-ro", "/"]);
                command.args(["--unshare-all", "--die-with-parent", "--new-session"]);
                // The name of the machine is not the business of a build.
                command.args(["--hostname", "ferro"]);
                if step.network {
                    command.arg("--share-net");
                }
                let outside = view.outside.as_ref().filter(|_| step.network);
                if let Some(directory) = outside.or(writable.first()) {
                    command.arg("--chdir").arg(&directory.seen);
                }
                command.arg("--").arg(&step.program).args(&step.args);
                command
            }
            Isolation::SandboxExec => {
                let real: Vec<PathBuf> = writable.iter().map(|p| p.real.clone()).collect();
                let mut command = Command::new("/usr/bin/sandbox-exec");
                command
                    .arg("-p")
                    .arg(seatbelt_profile(&real, view, step.network))
                    .arg(&step.program)
                    .args(&step.args);
                command
            }
        }
    }
}

/// The Seatbelt profile of an isolated build on macOS (the last matching rule
/// decides): nothing is read but what `view` shows and what the build may write.
fn seatbelt_profile(writable: &[PathBuf], view: &View, network: bool) -> String {
    let quote = |path: &Path| {
        let text = path.display().to_string();
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
    };
    let mut profile = String::from("(version 1)\n(allow default)\n");
    if !network {
        profile.push_str("(deny network*)\n");
    }
    profile.push_str("(deny file-read* (subpath \"/\"))\n");
    // A directory is read with what it holds; a file is read alone.
    let mut allowed: Vec<PathBuf> = view
        .system
        .iter()
        .chain(&view.readable)
        .chain(writable)
        .cloned()
        .collect();
    if let Some(place) = view.outside.as_ref().filter(|_| network) {
        allowed.push(place.real.clone());
    }
    if let Some(home) = &view.home {
        // The text encoding of the user, which Apple's tools read at start.
        allowed.push(home.join(".CFUserTextEncoding"));
    }
    // Resolving a path (`realpath`) looks at each directory on the way: their
    // metadata only, not what they hold. The same for the log the tools write to.
    // `/var`, `/etc` and `/tmp` are links into `/private`: followed, never listed.
    let links = ["/var", "/etc", "/tmp"].map(Path::new);
    let mut ancestors: Vec<&Path> = vec![Path::new("/")];
    ancestors.extend(links);
    // On the way to Xcode, wherever its application is (allowed below).
    ancestors.push(Path::new("/Applications"));
    ancestors.extend(view.metadata.iter().map(PathBuf::as_path));
    for path in allowed.iter().chain(&view.metadata) {
        for ancestor in path.ancestors().skip(1) {
            if !ancestors.contains(&ancestor) {
                ancestors.push(ancestor);
            }
        }
    }
    profile.push_str("(allow file-read-metadata");
    for ancestor in ancestors {
        profile.push_str(&format!(" (literal {})", quote(ancestor)));
    }
    profile.push_str(")\n");
    // The root lists its entries (`/usr`, `/bin`…), nothing more.
    profile.push_str("(allow file-read* (literal \"/\")");
    for link in links {
        profile.push_str(&format!(" (literal {})", quote(link)));
    }
    for path in &allowed {
        let rule = if path.is_dir() { "subpath" } else { "literal" };
        profile.push_str(&format!(" ({rule} {})", quote(path)));
    }
    // Xcode, wherever its application is.
    profile.push_str(" (regex #\"^/Applications/Xcode[^/]*\\.app(/|$)\"))\n");
    for path in &view.hidden {
        profile.push_str(&format!("(deny file-read* (subpath {}))\n", quote(path)));
        // Then what is shown in it, and the way there.
        for shown in allowed[view.system.len()..]
            .iter()
            .filter(|p| p.starts_with(path))
        {
            let rule = if shown.is_dir() { "subpath" } else { "literal" };
            profile.push_str(&format!("(allow file-read* ({rule} {}))\n", quote(shown)));
            for on_the_way in shown.ancestors().skip(1).filter(|a| a.starts_with(path)) {
                let rule = format!("(literal {})", quote(on_the_way));
                profile.push_str(&format!("(allow file-read-metadata {rule})\n"));
            }
        }
    }
    // Nothing is mounted here under another name, as bubblewrap does: the links that lead
    // to what is shown are followed, each of them, and nothing beside them is.
    for place in &view.fixed {
        for link in links_on_the_way(&place.seen) {
            for above in link.ancestors().skip(1) {
                let above = quote(above);
                profile.push_str(&format!("(allow file-read-metadata (literal {above}))\n"));
            }
            let link = quote(&link);
            profile.push_str(&format!("(allow file-read* (literal {link}))\n"));
        }
    }
    for file in &view.masked {
        profile.push_str(&format!("(deny file-read* (literal {}))\n", quote(file)));
    }
    profile.push_str("(deny file-write*)\n(allow file-write*");
    for path in writable {
        profile.push_str(&format!(" (subpath {})", quote(path)));
    }
    profile.push_str(
        " (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/dtracehelper\") (regex #\"^/dev/tty\") (regex #\"^/dev/fd/\"))\n",
    );
    for place in &view.fixed {
        let rule = format!("(deny file-write* (literal {}))\n", quote(&place.real));
        profile.push_str(&rule);
    }
    profile
}

/// The symbolic links that opening `path` goes through, where each really is.
fn links_on_the_way(path: &Path) -> Vec<PathBuf> {
    // As many as the system follows, at most.
    const MOST: usize = 40;
    let mut links = Vec::new();
    let mut here = PathBuf::new();
    let mut left: Vec<PathBuf> = path
        .components()
        .rev()
        .map(|c| c.as_os_str().into())
        .collect();
    while let Some(part) = left.pop() {
        if part == Path::new(".") {
            continue;
        }
        if part == Path::new("..") {
            here.pop();
            continue;
        }
        let next = here.join(&part);
        let Ok(target) = std::fs::read_link(&next) else {
            here = next;
            continue;
        };
        if links.len() == MOST {
            break;
        }
        left.extend(
            target
                .components()
                .rev()
                .map(|c| PathBuf::from(c.as_os_str())),
        );
        links.push(next);
    }
    links
}

/// The number of jobs when none is configured: the processors of the machine.
pub fn default_jobs() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Runs `steps` in `directory`, one after the other, stopping at the first failure.
/// Returns what the build was made with.
pub fn run(
    build: &Build,
    directory: &Path,
    steps: &[Step],
    options: &Options,
) -> Result<Record, BuildError> {
    if let Some(parent) = options.log.parent() {
        fs::create_dir_all(parent).map_err(|e| io("create", parent, e))?;
    }
    let mut log = File::create(&options.log).map_err(|e| io("write", &options.log, e))?;
    let system = System::parse(&build.system)?;
    let _ = writeln!(log, "# FERRO build of {}", options.label);
    let _ = writeln!(
        log,
        "# system: {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let _ = writeln!(
        log,
        "# build system: {}, jobs: {}",
        system.as_str(),
        options.jobs
    );
    tool_available(build)?;
    remove_tree(&options.temp).map_err(|e| io("empty", &options.temp, e))?;
    // What the build may write: its directory, its temporary directory, its Cargo
    // cache and its home, all of its own: nothing goes from a build to another. Real
    // paths: a sandbox compares them as they are on disk.
    let real = |path: &Path| path.canonicalize().map_err(|e| io("open", path, e));
    let mut writable = vec![Place::at(real(directory)?)];
    for name in ["tmp", "cargo", "home"] {
        let path = options.temp.join(name);
        fs::create_dir_all(&path).map_err(|e| io("create", &path, e))?;
        writable.push(Place::at(real(&path)?));
    }
    if let Some(Isolation::Bubblewrap { .. }) = &options.isolation {
        for (place, seen) in writable.iter_mut().zip(stable::SEEN) {
            place.seen = PathBuf::from(seen);
        }
    }
    let owned = writable.len();
    if options.isolation == Some(Isolation::SandboxExec) {
        // The private temporary and cache directories of the user (/var/folders/…),
        // where the developer tools of macOS keep their caches.
        if let Some(user) = std::env::temp_dir()
            .canonicalize()
            .ok()
            .and_then(|t| t.parent().map(Path::to_path_buf))
        {
            writable.push(Place::at(user));
        }
    }
    let mut view = View::of_machine(&options.readable);
    view.metadata.extend(options.log.canonicalize().ok());
    let uses_cargo = matches!(system, System::Cargo | System::Custom);
    let settings = Settings::read(&options.cargo_homes);
    view.mask(&settings.files);
    if let Some(problem) = &settings.problem {
        if system == System::Cargo {
            return Err(BuildError::Settings(problem.clone()));
        }
        let _ = writeln!(
            log,
            "# the settings of Cargo cannot be read ({problem}): none is given"
        );
    }
    let config = give_settings(&writable[0], &writable[2], &settings, options)?;
    view.fixed.extend(config);
    let downloads = options.downloads.as_deref().map(|directory| Downloads {
        directory,
        cargo_home: &writable[2].real,
        sources: &writable[0].real,
    });
    if let Some(downloads) = downloads.filter(|_| uses_cargo) {
        downloads.give();
    }
    let fetch = match steps.iter().any(|step| step.network) {
        true => Fetch::of(&writable[0], toolchains().as_deref()),
        false => Fetch::default(),
    };
    view.outside = Some(outside(&fetch, options)?);
    let sees = |path: &Path| options.isolation.is_none() || view.shows(path);
    let homes = Homes::of_user(&sees);
    homes.prepare(&writable[3].real);
    let runner = Runner {
        fetch: &fetch,
        homes: &homes,
        options,
        writable: &writable,
        owned: &writable[..owned],
        view: &view,
        settings: &settings,
        downloads,
    };
    runner.check_tool(system, steps.iter().any(|step| step.network))?;
    for (what, names) in [
        (
            "settings of Cargo given",
            settings.names.keys().cloned().collect(),
        ),
        ("credentials not given", settings.withheld.clone()),
        ("settings of Cargo left out", settings.ignored.clone()),
        (
            "settings of Cargo of the source, used to fetch",
            fetch.used.clone(),
        ),
        (
            "of the source too, and not used to fetch: nothing it chooses runs with the network",
            fetch.left.clone(),
        ),
    ] {
        let names: Vec<String> = names;
        if !names.is_empty() {
            let _ = writeln!(log, "# {what}: {}", names.join(", "));
        }
    }
    let shown = |paths: &[PathBuf]| {
        paths
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match &options.isolation {
        Some(isolation) => {
            let _ = writeln!(
                log,
                "# isolated with {isolation}: no network (but steps fetching dependencies), writes only in {}",
                writable
                    .iter()
                    .map(|p| if p.seen == p.real {
                        p.real.display().to_string()
                    } else {
                        format!("{} (seen as {})", p.real.display(), p.seen.display())
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            let _ = writeln!(
                log,
                "# reads only the system ({}), and: {}",
                shown(&view.system),
                shown(&view.readable)
            );
            let hidden = [&view.hidden[..], &view.masked].concat();
            if !hidden.is_empty() {
                let _ = writeln!(log, "# hidden there: {}", shown(&hidden));
            }
        }
        None => {
            let _ = writeln!(
                log,
                "# not sandboxed: the build runs with the rights of the user"
            );
        }
    }
    // What the source chooses answers for the tools (`rust-toolchain.toml`), and can leave
    // something behind for the next one: nothing that has the network comes after it.
    let online = steps.iter().take_while(|step| step.network).count();
    let (online, offline) = steps.split_at(online);
    let fetched = runner.run(online, &mut log);
    let finished = |result: Result<(), BuildError>| {
        let _ = remove_tree(&options.temp);
        result
    };
    if fetched.is_err() {
        finished(fetched)?;
    }
    let mut record = runner.record(system);
    if uses_cargo || build.command.is_some() {
        record.settings.clone_from(&settings.names);
    }
    for tool in &record.tools {
        let _ = writeln!(log, "# {}: {}", tool.name, tool.version);
    }
    finished(runner.run(offline, &mut log))?;
    record.finished_at = now();
    Ok(record)
}

/// Writes the settings of Cargo of the user in the Cargo cache of a build: the file, or
/// `None` when there are none to give.
fn give_settings(
    directory: &Place,
    cargo_home: &Place,
    settings: &Settings,
    options: &Options,
) -> Result<Option<Place>, BuildError> {
    // Not isolated, Cargo finds by itself those of the directories above it: given
    // again, their lists would be there twice.
    let above = |home: &PathBuf| {
        options.isolation.is_none()
            && home.canonicalize().is_ok_and(|home| {
                let mut directories = directory.real.ancestors();
                directories.any(|directory| directory.join(".cargo") == home)
            })
    };
    let table = if options.cargo_homes.iter().any(above) {
        let homes: Vec<PathBuf> = options
            .cargo_homes
            .iter()
            .filter(|h| !above(h))
            .cloned()
            .collect();
        Settings::read(&homes).table
    } else {
        settings.table.clone()
    };
    if table.is_empty() {
        return Ok(None);
    }
    let path = cargo_home.real.join("config.toml");
    let text = toml::to_string(&table).map_err(|e| BuildError::Settings(e.to_string()))?;
    fs::write(&path, text).map_err(|e| io("write", &path, e))?;
    Ok(Some(Place {
        seen: cargo_home.seen.join("config.toml"),
        real: path,
    }))
}

/// The directory a step that has the network runs in, outside of the source, with the
/// settings of the source that say where its dependencies are.
fn outside(fetch: &Fetch, options: &Options) -> Result<Place, BuildError> {
    let directory = options.temp.join("fetch");
    let settings = directory.join(".cargo");
    fs::create_dir_all(&settings).map_err(|e| io("create", &settings, e))?;
    if !fetch.table.is_empty() {
        let text =
            toml::to_string(&fetch.table).map_err(|e| BuildError::Settings(e.to_string()))?;
        let file = settings.join("config.toml");
        fs::write(&file, text).map_err(|e| io("write", &file, e))?;
    }
    let real = directory.canonicalize();
    let mut place = Place::at(real.map_err(|e| io("open", &directory, e))?);
    if let Some(Isolation::Bubblewrap { .. }) = &options.isolation {
        place.seen = PathBuf::from(stable::OUTSIDE);
    }
    Ok(place)
}

/// Seconds since the Unix epoch.
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Runs the commands of a build, all in the same conditions.
struct Runner<'a> {
    fetch: &'a Fetch,
    homes: &'a Homes,
    options: &'a Options,
    /// What the build may write; its directory, then its temporary one, come first.
    writable: &'a [Place],
    /// Those of them that are its own, and not the system's.
    owned: &'a [Place],
    view: &'a View,
    settings: &'a Settings,
    downloads: Option<Downloads<'a>>,
}

impl Runner<'_> {
    fn command(&self, step: &Step) -> Command {
        let online = step.network || self.options.isolation.is_none();
        let outside = self.view.outside.as_ref().filter(|_| step.network);
        let mut step = step.clone();
        if outside.is_some() {
            let manifest = self.owned[0].seen.join("Cargo.toml");
            step.args.push("--manifest-path".to_owned());
            step.args.push(manifest.display().to_string());
        }
        let step = stable::with_umask(&step);
        let mut command = match &self.options.isolation {
            Some(isolation) => isolation.command(&step, self.writable, self.view),
            None => {
                let mut command = Command::new(&step.program);
                command.args(&step.args);
                command
            }
        };
        command
            .current_dir(&outside.unwrap_or(&self.owned[0]).real)
            .env_clear()
            .stdin(Stdio::null());
        let proxies = PROXIES.iter().filter(|_| online);
        for name in KEPT.iter().chain(proxies) {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command.envs(stable::variables(self.options.source_date));
        if let Some(flags) = stable::rust_flags(self.owned) {
            command.env("CARGO_BUILD_RUSTFLAGS", flags);
        }
        // Make and friends read these for parallel jobs.
        command.env("MAKEFLAGS", format!("-j{}", self.options.jobs.max(1)));
        command.env("FERRO_BUILD", "1");
        for (name, place) in ["TMPDIR", "CARGO_HOME", "HOME"]
            .into_iter()
            .zip(&self.owned[1..])
        {
            command.env(name, &place.seen);
        }
        // Found from the home of the user, which the build does not have.
        if let Some(rustup) = rustup_home() {
            command.env("RUSTUP_HOME", rustup);
        }
        command.envs(self.homes.variables.iter().map(|(name, path)| (name, path)));
        if online {
            command.envs(self.settings.proxies.iter().cloned());
        }
        if outside.is_some() {
            // By its name, one that is there: `rustup` downloads nothing.
            command.env("RUSTUP_AUTO_INSTALL", "0");
            if let Some(toolchain) = &self.fetch.toolchain {
                command.env("RUSTUP_TOOLCHAIN", toolchain);
            }
        }
        command
    }

    /// Whether the tool of the build system runs here, when it is in the home of the user
    /// with files the build does not see. Another one says itself what it lacks.
    ///
    /// Asked where it runs next: `online`, outside of the source, which must not choose it.
    fn check_tool(&self, system: System, online: bool) -> Result<(), BuildError> {
        let Some((tool, flag)) = system.tool() else {
            return Ok(());
        };
        let sees = |path: &Path| self.options.isolation.is_none() || self.view.shows(path);
        let missing = in_path(tool).map_or_else(Vec::new, |path| homes::missing(&path, &sees));
        if missing.is_empty() {
            return Ok(());
        }
        let step = Step {
            network: online,
            ..Step::new(tool, &[flag])
        };
        let output = self.command(&step).output();
        let output = output.map_err(|e| io("run", Path::new(tool), e))?;
        if output.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&output.stderr);
        let said = said.lines().map(str::trim).rfind(|line| !line.is_empty());
        let readable: Vec<String> = missing.iter().map(|p| p.display().to_string()).collect();
        Err(BuildError::HiddenTool {
            tool: tool.to_owned(),
            said: said.unwrap_or("it says nothing").to_owned(),
            readable: readable.join(":"),
        })
    }

    /// What this build is made with; a tool that does not answer is left out.
    fn record(&self, system: System) -> Record {
        let answers = self
            .command(&toolchain::question(system))
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .unwrap_or_default();
        let started_at = now();
        Record {
            ferro: env!("CARGO_PKG_VERSION").to_owned(),
            system: toolchain::system(),
            builder: system.as_str().to_owned(),
            tools: toolchain::answers(&answers),
            variables: toolchain::counted(),
            settings: std::collections::BTreeMap::new(),
            packages: self.options.packages.clone(),
            executables: None,
            isolation: self.options.isolation.as_ref().map(ToString::to_string),
            jobs: self.options.jobs,
            source_date: self.options.source_date,
            paths: self
                .owned
                .iter()
                .map(|p| p.seen.display().to_string())
                .collect(),
            started_at,
            finished_at: started_at,
        }
    }

    fn run(&self, steps: &[Step], log: &mut File) -> Result<(), BuildError> {
        for step in steps {
            let _ = writeln!(log, "\n$ {step}");
            // The shell that runs it could only say so in the log.
            if !step.program.contains('/')
                && std::env::var_os("PATH").is_some()
                && in_path(&step.program).is_none()
            {
                return Err(BuildError::MissingTool {
                    tool: step.program.clone(),
                });
            }
            let output = || {
                log.try_clone()
                    .map_err(|e| io("write", &self.options.log, e))
            };
            let before = fs::metadata(&self.options.log).map_or(0, |meta| meta.len());
            let status = self
                .command(step)
                .stdout(output()?)
                .stderr(output()?)
                .status()
                .map_err(|e| io("run", Path::new(&step.program), e))?;
            if !status.success() {
                let said = if step.network {
                    self.said(before)
                } else {
                    String::new()
                };
                let mirrors = self.settings.mirrors();
                let nowhere = settings::finds_no_source(&said) && !mirrors.is_empty();
                if nowhere || settings::wants_credential(&said) {
                    return Err(BuildError::Credential {
                        step: step.to_string(),
                        registry: match &self.settings.registries()[..] {
                            _ if nowhere => {
                                format!(
                                    "the mirror {}, whose address holds one,",
                                    mirrors.join(" or ")
                                )
                            }
                            [] => "a registry of the package".to_owned(),
                            names => format!("the registry {}", names.join(" or ")),
                        },
                        log: self.options.log.display().to_string(),
                    });
                }
                if step.network && !self.fetch.left.is_empty() {
                    return Err(BuildError::Fetch {
                        step: step.to_string(),
                        left: self.fetch.left.join(", "),
                        log: self.options.log.display().to_string(),
                    });
                }
                return Err(BuildError::Failed {
                    step: step.to_string(),
                    code: status
                        .code()
                        .map_or_else(|| "signal".to_owned(), |c| c.to_string()),
                    log: self.options.log.display().to_string(),
                });
            }
            // Before any code of the package runs.
            if step.network
                && let Some(downloads) = self.downloads
            {
                downloads.keep();
            }
        }
        Ok(())
    }

    /// What was written in the log from `start` on.
    fn said(&self, start: u64) -> String {
        let log = fs::read(&self.options.log).unwrap_or_default();
        let start = usize::try_from(start).unwrap_or(0).min(log.len());
        String::from_utf8_lossy(&log[start..]).into_owned()
    }
}

/// Where the toolchains of `rustup` are: said by the user, or in their home directory.
fn rustup_home() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let home = || Some(PathBuf::from(var("HOME")?).join(".rustup"));
    var("RUSTUP_HOME")
        .map(PathBuf::from)
        .or_else(home)
        .filter(|directory| directory.is_dir())
}

/// Where `rustup` has the toolchains of the user.
fn toolchains() -> Option<PathBuf> {
    rustup_home().map(|home| home.join("toolchains"))
}

/// The first executable file named `name` in the `PATH`.
fn in_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(name))
        .find(|path| {
            fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

/// `<tool> --version`, first line; `None` when the tool is not installed.
pub fn tool_version(tool: &str, flag: &str) -> Option<String> {
    let output = Command::new(tool)
        .arg(flag)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    Some(text.lines().next().unwrap_or("").trim().to_owned())
}

/// Whether the tool a build system needs is installed.
pub fn tool_available(build: &Build) -> Result<(), BuildError> {
    let system = System::parse(&build.system)?;
    match system.tool() {
        Some((tool, flag)) if tool_version(tool, flag).is_none() => Err(BuildError::MissingTool {
            tool: tool.to_owned(),
        }),
        _ => Ok(()),
    }
}

/// Copies what a build produced (`install.artifacts`, paths in the build directory)
/// into `destination`, each under its file name; executables stay executable, and
/// nothing else of their permissions is kept, like those of an archive. `seen` is where
/// the build saw its directory. Returns the names of the executables.
pub fn collect(
    directory: &Path,
    seen: &Path,
    artifacts: &[String],
    destination: &Path,
) -> Result<Vec<String>, BuildError> {
    fs::create_dir_all(destination).map_err(|e| io("create", destination, e))?;
    let root = directory
        .canonicalize()
        .map_err(|e| io("open", directory, e))?;
    let mut executables = Vec::new();
    for artifact in artifacts {
        if !is_inside(artifact) {
            return Err(BuildError::UnsafeArtifact(artifact.clone()));
        }
        let missing = || BuildError::MissingArtifact(artifact.clone());
        let path = followed(&root, seen, Path::new(artifact))
            .and_then(|path| path.canonicalize().ok())
            .ok_or_else(missing)?;
        if !path.starts_with(&root) || !path.is_file() {
            return Err(missing());
        }
        // The one it is asked by: a link leads to a file that may have another.
        let name = Path::new(artifact).file_name().ok_or_else(missing)?;
        let target = destination.join(name);
        fs::copy(&path, &target).map_err(|e| io("copy", &target, e))?;
        let executable = path
            .metadata()
            .is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0);
        if executable {
            executables.push(name.to_string_lossy().into_owned());
        }
        let mode = if executable { 0o755 } else { 0o644 };
        fs::set_permissions(&target, fs::Permissions::from_mode(mode))
            .map_err(|e| io("write", &target, e))?;
    }
    Ok(executables)
}

/// Where `artifact` is under `root`, its links followed as the build saw them: one to
/// `/ferro/build/out` leads to `out`. `None` when it leaves the directory.
fn followed(root: &Path, seen: &Path, artifact: &Path) -> Option<PathBuf> {
    let mut left: Vec<PathBuf> = vec![artifact.to_path_buf()];
    let mut path = root.to_path_buf();
    let mut links = 0;
    while let Some(next) = left.pop() {
        let mut parts = next.components();
        let Some(first) = parts.next() else {
            continue;
        };
        left.push(parts.as_path().to_path_buf());
        match first {
            Component::CurDir => {}
            Component::ParentDir if path != root => {
                path.pop();
            }
            Component::Normal(name) => {
                path.push(name);
                if !fs::symlink_metadata(&path).ok()?.is_symlink() {
                    continue;
                }
                links += 1;
                let target = fs::read_link(&path).ok().filter(|_| links <= 40)?;
                path.pop();
                if target.is_absolute() {
                    let inside = target.strip_prefix(seen).or(target.strip_prefix(root));
                    path = root.to_path_buf();
                    left.push(inside.ok()?.to_path_buf());
                } else {
                    left.push(target);
                }
            }
            _ => return None,
        }
    }
    Some(path)
}

/// A relative path that stays inside its directory.
pub fn is_inside(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\\')
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

#[cfg(test)]
mod chosen;

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;

    fn build(system: &str, command: Option<&str>) -> Build {
        Build {
            system: system.to_owned(),
            command: command.map(str::to_owned),
        }
    }

    fn shown(build: &Build) -> Vec<String> {
        steps(build, 4)
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn each_system_has_its_usual_commands() {
        assert_eq!(
            shown(&build("cargo", None)),
            ["cargo fetch", "cargo build --release --offline --jobs 4"]
        );
        assert_eq!(shown(&build("make", None)), ["make -j 4"]);
        assert_eq!(
            shown(&build("cmake", None)),
            [
                "cmake -S . -B build -DCMAKE_BUILD_TYPE=Release",
                "cmake --build build --parallel 4"
            ]
        );
        assert_eq!(
            shown(&build("meson", None)),
            [
                "meson setup build --buildtype=release",
                "meson compile -C build -j 4"
            ]
        );
        // The command of the formula replaces them, and is shown as written.
        assert_eq!(
            shown(&build("make", Some("make tool PREFIX=/x"))),
            ["make tool PREFIX=/x"]
        );
        assert!(matches!(
            steps(&build("custom", None), 1),
            Err(BuildError::MissingCommand)
        ));
        assert!(matches!(
            steps(&build("ninja", None), 1),
            Err(BuildError::UnknownSystem(_))
        ));
    }

    #[test]
    fn a_build_runs_in_its_directory_with_a_reduced_environment_and_a_log() {
        let dir = TempDir::new("build");
        let source = dir.path().join("src");
        fs::create_dir(&source).unwrap();
        // A variable of this process (Cargo sets it for tests) stands for a secret of
        // the shell: it must not reach the build.
        assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
        let custom = build(
            "custom",
            Some(
                "echo building; echo \"secret=${CARGO_MANIFEST_DIR:-none} path=${PATH:+kept}\" > out; printf '#!/bin/sh\\necho built\\n' > tool; chmod +x tool",
            ),
        );
        let options = Options {
            jobs: 2,
            log: dir.path().join("logs/build.log"),
            label: "tool 1.0.0".to_owned(),
            temp: dir.path().join("tmp"),
            source_date: source_date(None),
            ..Options::default()
        };
        run(&custom, &source, &steps(&custom, 2).unwrap(), &options).unwrap();
        assert_eq!(
            fs::read_to_string(source.join("out")).unwrap().trim(),
            "secret=none path=kept"
        );
        let log = fs::read_to_string(&options.log).unwrap();
        assert!(
            log.contains("# FERRO build of tool 1.0.0") && log.contains("building"),
            "{log}"
        );
        assert!(log.contains("not sandboxed"), "{log}");
        // Its temporary directory is emptied.
        assert!(!options.temp.exists());

        let destination = dir.path().join("package");
        collect(
            &source,
            &source,
            &["tool".to_owned(), "./out".to_owned()],
            &destination,
        )
        .unwrap();
        let mode = fs::metadata(destination.join("tool"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "an executable stays executable");
        assert!(destination.join("out").is_file());

        for (artifact, unsafe_path) in [
            ("missing", false),
            ("../src/out", true),
            ("/etc/passwd", true),
        ] {
            let error =
                collect(&source, &source, &[artifact.to_owned()], &destination).unwrap_err();
            assert_eq!(
                matches!(error, BuildError::UnsafeArtifact(_)),
                unsafe_path,
                "{artifact}: {error}"
            );
        }
    }

    #[test]
    fn a_failing_step_stops_the_build_and_says_where() {
        let dir = TempDir::new("build-fail");
        let failing = build("custom", Some("echo half; exit 3"));
        let options = Options {
            jobs: 1,
            log: dir.path().join("build.log"),
            label: "broken 1.0.0".to_owned(),
            temp: dir.path().join("tmp"),
            source_date: source_date(None),
            ..Options::default()
        };
        let error = run(&failing, dir.path(), &steps(&failing, 1).unwrap(), &options).unwrap_err();
        assert!(
            matches!(&error, BuildError::Failed { code, .. } if code == "3"),
            "{error}"
        );
        assert!(error.to_string().contains("build.log"));
        assert!(fs::read_to_string(&options.log).unwrap().contains("half"));
    }

    #[test]
    fn make_builds_a_real_program() {
        let dir = TempDir::new("build-make");
        fs::write(
            dir.path().join("Makefile"),
            "hello:\n\tprintf '#!/bin/sh\\necho made\\n' > hello\n\tchmod +x hello\n",
        )
        .unwrap();
        let make = build("make", None);
        tool_available(&make).unwrap();
        let options = Options {
            jobs: 2,
            log: dir.path().join("build.log"),
            label: "hello 1.0.0".to_owned(),
            temp: dir.path().join("tmp"),
            source_date: source_date(None),
            ..Options::default()
        };
        run(&make, dir.path(), &steps(&make, 2).unwrap(), &options).unwrap();
        assert!(
            fs::read_to_string(&options.log)
                .unwrap()
                .contains("# make: ")
        );
        let output = ferro_testkit::output(&dir.path().join("hello"));
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "made");
    }

    /// A home directory in one of the system, which is shown whole: a CI machine, a
    /// service, an image with `CARGO_HOME=/usr/local/cargo`.
    #[test]
    fn a_home_inside_the_system_is_hidden_and_its_toolchains_are_not() {
        let dir = TempDir::new("build-home");
        let opt = dir.path().canonicalize().unwrap().join("opt");
        let home = opt.join("ci");
        for (path, text) in [
            ("ci/.ssh/id", "s3cret"),
            ("ci/.cargo/bin/tool", ""),
            ("ci/.cargo/credentials.toml", "s3cret"),
            ("cargo/credentials.toml", "s3cret"),
            (".netrc", "s3cret"),
            ("lib/x", ""),
        ] {
            let path = opt.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let system = std::slice::from_ref(&opt);
        let mut view = View::new(Some(&home), system, &[home.join(".cargo")]);
        assert_eq!(view.hidden, std::slice::from_ref(&home));
        assert_eq!(view.readable, [home.join(".cargo")]);
        assert_eq!(view.masked, [home.join(".cargo/credentials.toml")]);
        // A Cargo home there, which no candidate shows: it is seen with the rest.
        view.mask(&Settings::read(&[opt.join("cargo")]).files);
        assert!(view.masked.contains(&opt.join("cargo/credentials.toml")));

        // Hidden once the system is shown, and before what is shown in it.
        let isolation = Isolation::Bubblewrap {
            version: String::new(),
            program: PathBuf::from("bwrap"),
        };
        let command = isolation.command(&Step::new("true", &[]), &[], &view);
        let args: Vec<_> = command.get_args().map(|a| a.to_string_lossy()).collect();
        let at = |one: &str, path: &Path| {
            let path = path.display().to_string();
            args.windows(2)
                .position(|w| w[0] == one && w[1] == path)
                .unwrap()
        };
        assert!(at("--ro-bind", &opt) < at("--tmpfs", &home));
        assert!(at("--tmpfs", &home) < at("--ro-bind", &home.join(".cargo")));
        let profile = seatbelt_profile(&[], &view, false);
        let deny = format!("(deny file-read* (subpath \"{}\"))", home.display());
        let shown = format!("(allow file-read* (subpath \"{}/.cargo\"))", home.display());
        assert!(profile.find(&deny).unwrap() < profile.find(&shown).unwrap());

        // The directory of the programs is the home: what it hides itself.
        let view = View::new(Some(&opt), system, &[]);
        assert_eq!((view.hidden.len(), view.masked.len()), (0, 1), "{view:?}");
        // Elsewhere, nothing of it is shown to begin with.
        assert!(View::new(Some(&home), &[], &[]).hidden.is_empty());
    }

    #[test]
    fn the_view_shows_the_system_and_toolchains_and_hides_credentials() {
        let dir = TempDir::new("build-view");
        let home = dir.path().join("home");
        for sub in [".cargo/bin", ".rustup", ".ssh", ".local/bin"] {
            fs::create_dir_all(home.join(sub)).unwrap();
        }
        fs::write(home.join(".cargo/credentials.toml"), "token").unwrap();
        let (system, sdk, tool) = (
            dir.path().join("usr"),
            dir.path().join("sdk"),
            dir.path().join("usr/local/bin"),
        );
        fs::create_dir_all(&tool).unwrap();
        fs::create_dir(&sdk).unwrap();
        let view = View::new(
            Some(&home),
            &[system.clone(), dir.path().join("not-on-this-machine")],
            &[
                home.join(".cargo"),
                home.join(".rustup"),
                home.join(".local/bin"),
                home.join(".local/bin"),
                // Would show the whole home directory, or everything.
                home.clone(),
                dir.path().to_path_buf(),
                PathBuf::from("/"),
                home.join("missing"),
                // Already shown with the system.
                tool,
                sdk.clone(),
            ],
        );
        let canonical = |p: &Path| p.canonicalize().unwrap();
        let home = canonical(&home);
        assert_eq!(view.home.as_deref(), Some(home.as_path()));
        assert_eq!(
            view.system,
            std::slice::from_ref(&system),
            "only what exists"
        );
        assert_eq!(
            view.readable,
            [
                home.join(".cargo"),
                home.join(".rustup"),
                home.join(".local/bin"),
                canonical(&sdk),
            ],
            "each once: neither the home, nor above it, nor what is missing or known"
        );
        assert_eq!(view.masked, [home.join(".cargo/credentials.toml")]);

        let work = home.join("work/_temp/ferro");
        fs::create_dir_all(&work).unwrap();
        let log = home.join("logs/build.log");
        let mut view = view;
        view.metadata.push(log.clone());
        let profile = seatbelt_profile(std::slice::from_ref(&work), &view, false);
        let quoted = |p: &Path| format!("\"{}\"", p.display());
        // The last matching rule decides: everything hidden, then what is shown,
        // then the credentials masked again.
        let deny = profile.find("(deny file-read* (subpath \"/\"))");
        let allow = profile.find(&format!("(subpath {})", quoted(&home.join(".rustup"))));
        let mask = profile.find(&format!(
            "(deny file-read* (literal {}))",
            quoted(&home.join(".cargo/credentials.toml"))
        ));
        assert!(deny < allow && allow < mask && deny.is_some(), "{profile}");
        for shown in [&system, &canonical(&sdk), &work] {
            assert!(
                profile.contains(&format!("(subpath {})", quoted(shown))),
                "{profile}"
            );
        }
        assert!(!profile.contains(".ssh"), "{profile}");
        assert!(
            !profile.contains(&format!("(subpath {})", quoted(&home))),
            "the home directory itself is never shown: {profile}"
        );
        // The directories on the way to what is readable, and the log the tools
        // write to: their metadata only.
        let metadata = profile
            .lines()
            .find(|l| l.starts_with("(allow file-read-metadata"))
            .unwrap();
        for ancestor in [
            Path::new("/"),
            Path::new("/Applications"),
            &home,
            &home.join("work"),
            &home.join("work/_temp"),
            &home.join("logs"),
            &log,
        ] {
            assert!(
                metadata.contains(&format!("(literal {})", quoted(ancestor))),
                "{metadata}"
            );
        }
        assert!(!metadata.contains(&quoted(&work)), "{metadata}");
        assert!(
            !profile.contains(&format!("(subpath {})", quoted(&log))),
            "{profile}"
        );
    }

    #[test]
    fn the_seatbelt_profile_allows_writes_only_where_the_build_may() {
        let view = View::new(None, &[], &[]);
        let profile = seatbelt_profile(&[PathBuf::from("/private/tmp/b \"x\"")], &view, false);
        assert!(profile.contains("(deny network*)"));
        assert!(profile.contains("(deny file-write*)"));
        assert!(
            profile.contains(r#"(literal "/private/tmp/b \"x\"")"#),
            "{profile}"
        );
        assert!(!seatbelt_profile(&[], &view, true).contains("network"));
    }

    /// macOS shows nothing under another name: a link that leads to what is shown is
    /// followed, whatever number of them, and nothing else beside it is.
    #[test]
    fn the_links_that_lead_to_what_is_shown_are_followed() {
        let dir = TempDir::new("build-links");
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("disk/real/ferro/bin")).unwrap();
        fs::write(root.join("disk/secret"), "").unwrap();
        let link = |to: &str, name: &str| std::os::unix::fs::symlink(to, root.join(name)).unwrap();
        link("./disk/../second", "first");
        link(&root.join("disk/real").display().to_string(), "second");
        link("./first", "first-of-all");
        let seen = root.join("first-of-all/ferro/bin");
        assert_eq!(
            links_on_the_way(&seen),
            ["first-of-all", "first", "second"].map(|name| root.join(name))
        );
        assert!(links_on_the_way(&root.join("disk/real")).is_empty());
        link("round", "round");
        assert_eq!(links_on_the_way(&root.join("round/x")).len(), 40);

        let view = isolated::view(std::slice::from_ref(&seen));
        let profile = seatbelt_profile(&[], &view, false);
        for name in ["first-of-all", "first", "second"] {
            let link = root.join(name);
            let rule = format!("(allow file-read* (literal \"{}\"))", link.display());
            assert!(profile.contains(&rule), "{profile}");
        }
        assert!(!profile.contains("secret"), "{profile}");
        for path in ["disk", "disk/real", "disk/real/ferro"].map(|name| root.join(name)) {
            for rule in ["literal", "subpath"] {
                let all = format!("(allow file-read* ({rule} \"{}\"))", path.display());
                assert!(!profile.contains(&all), "{profile}");
            }
        }
    }

    /// Where the system offers it, an isolated build cannot write outside its
    /// directories, nor reach the network.
    #[test]
    fn an_isolated_build_stays_in_its_directory() {
        let isolation = match Isolation::detect() {
            Ok(isolation) => isolation,
            Err(reason) => {
                eprintln!("no isolation on this system ({reason}): test skipped");
                return;
            }
        };
        let dir = TempDir::new("build-isolated");
        let source = dir.path().join("src");
        fs::create_dir(&source).unwrap();
        // Outside: the home directory (a private /tmp would take writes there).
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let outside = home.join(format!(".ferro-escape-test-{}", std::process::id()));
        // A secret of the user, in the home directory, and a file elsewhere on the
        // machine, outside the system directories.
        let secret = home.join(format!(".ferro-secret-test-{}", std::process::id()));
        fs::write(&secret, "secret").unwrap();
        let elsewhere = PathBuf::from(if cfg!(target_os = "macos") {
            "/private/tmp"
        } else {
            "/var/tmp"
        })
        .join(format!("ferro-elsewhere-test-{}", std::process::id()));
        fs::write(&elsewhere, "elsewhere").unwrap();
        let script = format!(
            "echo inside > inside; echo temp > \"$TMPDIR/t\" && echo tmp-ok > tmp; \
             (echo escaped > '{0}') 2>/dev/null && echo escaped > escaped; \
             cat '{1}' > leaked 2>/dev/null || rm -f leaked; \
             cat '{2}' > leaked-elsewhere 2>/dev/null || rm -f leaked-elsewhere; \
             command -v sh > tools; \
             if [ -r /proc/net/dev ]; then grep -c : /proc/net/dev > interfaces; fi; true",
            outside.display(),
            secret.display(),
            elsewhere.display()
        );
        let custom = build("custom", Some(&script));
        let options = Options {
            jobs: 1,
            log: dir.path().join("build.log"),
            label: "jail 1.0.0".to_owned(),
            temp: dir.path().join("tmp"),
            isolation: Some(isolation.clone()),
            source_date: source_date(None),
            ..Options::default()
        };
        run(&custom, &source, &steps(&custom, 1).unwrap(), &options).unwrap();
        let log = fs::read_to_string(&options.log).unwrap();
        assert!(
            log.contains(&format!("# isolated with {isolation}")),
            "{log}"
        );
        assert!(
            source.join("inside").is_file() && source.join("tmp").is_file(),
            "{log}"
        );
        let escaped = outside.exists();
        let _ = fs::remove_file(&outside);
        let _ = fs::remove_file(&secret);
        let _ = fs::remove_file(&elsewhere);
        assert!(
            !source.join("leaked").exists(),
            "the build read a file of the home directory"
        );
        assert!(
            !source.join("leaked-elsewhere").exists(),
            "the build read a file outside the system directories"
        );
        // The tools of the system are there.
        assert!(source.join("tools").is_file(), "{log}");
        assert!(log.contains("# reads only the system ("), "{log}");
        assert!(
            !escaped && !source.join("escaped").exists(),
            "a write escaped"
        );
        if let Isolation::Bubblewrap { .. } = isolation {
            // Only the loopback interface.
            let interfaces = fs::read_to_string(source.join("interfaces")).unwrap();
            assert_eq!(interfaces.trim(), "1", "network interfaces: {interfaces}");
        }
    }

    fn options(directory: &Path, isolation: Option<Isolation>) -> Options {
        Options {
            jobs: 1,
            log: directory.join("build.log"),
            label: "tool 1.0.0".to_owned(),
            temp: directory.join("tmp"),
            isolation,
            source_date: 1_600_000_000,
            ..Options::default()
        }
    }

    /// What the user, the machine and the moment would give a build is the same for
    /// all; isolated by bubblewrap, so are its paths and the name of the machine.
    #[test]
    fn every_build_runs_in_the_same_conditions() {
        let script = "umask > out; touch file; echo $SOURCE_DATE_EPOCH $TZ $USER >> out; \
                      pwd > where; echo $TMPDIR $CARGO_HOME $HOME >> where; uname -n >> where";
        let custom = build("custom", Some(script));
        let isolation = Isolation::detect().ok();
        let dir = TempDir::new("build-same");
        for (name, isolation) in [("plain", None), ("isolated", isolation)] {
            let place = dir.path().join(name);
            let source = place.join("src");
            fs::create_dir_all(&source).unwrap();
            let options = options(&place, isolation.clone());
            let record = run(&custom, &source, &steps(&custom, 1).unwrap(), &options).unwrap();
            assert_eq!(
                fs::read_to_string(source.join("out")).unwrap(),
                "0022\n1600000000 UTC ferro\n"
            );
            let where_ = fs::read_to_string(source.join("where")).unwrap();
            if let Some(Isolation::Bubblewrap { .. }) = isolation {
                assert_eq!(
                    where_,
                    "/ferro/build\n/ferro/tmp /ferro/cargo /ferro/home\nferro\n"
                );
                assert_eq!(record.paths, stable::SEEN);
            } else {
                let real = source.canonicalize().unwrap();
                assert!(where_.starts_with(&format!("{}\n", real.display())));
                assert_eq!(record.paths[0], real.display().to_string());
                // Its home is its own, not that of the user.
                let home = std::env::var("HOME").unwrap_or_default();
                assert!(where_.contains(&record.paths[3]) && record.paths[3] != home);
            }
            // What it was made with, in the record and in the log.
            assert_eq!(record.isolation, isolation.map(|i| i.to_string()));
            assert!(record.started_at <= record.finished_at && record.started_at > 0);
            let log = fs::read_to_string(&options.log).unwrap();
            for tool in &record.tools {
                assert!(!tool.version.is_empty(), "{tool:?}");
                assert!(log.contains(&format!("# {}: {}", tool.name, tool.version)));
            }
        }
    }

    /// Two directories, no isolation: what Cargo builds holds neither path.
    #[test]
    fn cargo_builds_the_same_program_in_two_directories() {
        let cargo = build("cargo", None);
        if tool_available(&cargo).is_err() {
            eprintln!("cargo is not installed: test skipped");
            return;
        }
        let dir = TempDir::new("build-twice");
        let mut built = Vec::new();
        for name in ["one", "another-one"] {
            let place = dir.path().join(name);
            let source = place.join("src");
            // A dependency from a mirror of the user: `rustc` is given its whole path.
            for (path, text) in [
                (
                    "Cargo.toml",
                    "[package]\nname = \"tool\"\nversion = \"1.0.0\"\nedition = \"2024\"\n\n[dependencies]\nplace = \"1\"\n\n[workspace]\n",
                ),
                (
                    "src/main.rs",
                    "fn main() { println!(\"{}\", place::file()); }\n",
                ),
                ("vendor/place/.cargo-checksum.json", "{\"files\":{}}"),
                (
                    "vendor/place/Cargo.toml",
                    "[package]\nname = \"place\"\nversion = \"1.0.0\"\nedition = \"2024\"\n",
                ),
                (
                    "vendor/place/src/lib.rs",
                    "pub fn file() -> &'static str { file!() }\n",
                ),
            ] {
                let path = source.join(path);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            }
            let mut options = options(&place, None);
            let user = place.join("user/.cargo");
            fs::create_dir_all(&user).unwrap();
            let vendor = source.canonicalize().unwrap().join("vendor");
            let config = format!(
                "[source.crates-io]\nreplace-with = \"here\"\n[source.here]\ndirectory = \"{}\"\n",
                vendor.display()
            );
            fs::write(user.join("config.toml"), config).unwrap();
            options.cargo_homes.push(user);
            run(&cargo, &source, &steps(&cargo, 1).unwrap(), &options).unwrap_or_else(|e| {
                panic!(
                    "{e}\n{}",
                    fs::read_to_string(&options.log).unwrap_or_default()
                )
            });
            let package = place.join("package");
            collect(
                &source,
                &source,
                &["target/release/tool".to_owned()],
                &package,
            )
            .unwrap();
            let output = ferro_testkit::output(&package.join("tool"));
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).trim(),
                "/source/vendor/place/src/lib.rs"
            );
            built.push(package);
        }
        let side = |directory| Side {
            directory,
            record: None,
        };
        assert_eq!(compare(side(&built[0]), side(&built[1])).unwrap(), []);
    }

    /// Whatever a build keeps in its Cargo cache or its home, the next one does not
    /// find: it would give it what another one made.
    #[test]
    fn a_build_finds_nothing_another_one_left() {
        let script = "for d in $CARGO_HOME $HOME $TMPDIR; do ls -A $d; echo x > $d/kept; done > out; mkdir -p $CARGO_HOME/registry/src/a; echo x > $CARGO_HOME/registry/src/a/b";
        let custom = build("custom", Some(script));
        let dir = TempDir::new("build-apart");
        for isolation in [None, Isolation::detect().ok()] {
            for _ in 0..2 {
                let source = dir.path().join("src");
                fs::create_dir_all(&source).unwrap();
                let mut options = options(dir.path(), isolation.clone());
                options.downloads = Some(dir.path().join("crates"));
                run(&custom, &source, &steps(&custom, 1).unwrap(), &options).unwrap();
                assert_eq!(fs::read_to_string(source.join("out")).unwrap(), "");
                assert!(!options.temp.exists() && !dir.path().join("crates").exists());
            }
        }
    }

    /// The settings of Cargo of the user are given, to read; their credentials are not,
    /// and the files that hold them are hidden.
    #[test]
    fn a_build_has_the_settings_of_cargo_and_none_of_the_credentials() {
        let dir = TempDir::new("build-settings");
        let user = dir.path().join("user/.cargo");
        fs::create_dir_all(&user).unwrap();
        fs::write(
            user.join("config.toml"),
            "[registries.corp]\nindex = \"sparse+https://corp.example.com/\"\ntoken = \"s3cret\"\n[http]\nproxy = \"http://me:s3cret@proxy.example.com\"\n",
        )
        .unwrap();
        fs::write(
            user.join("credentials.toml"),
            "[registry]\ntoken = \"s3cret\"\n",
        )
        .unwrap();
        let script = format!(
            "cat $CARGO_HOME/config.toml > config; echo x 2>/dev/null >> $CARGO_HOME/config.toml || echo kept > fixed; \
             cat {0}/config.toml {0}/credentials.toml > user 2>/dev/null; env > env; true",
            user.display()
        );
        let custom = build("custom", Some(&script));
        for isolation in [None, Isolation::detect().ok()] {
            let source = dir.path().join("src");
            let _ = fs::remove_dir_all(&source);
            fs::create_dir_all(&source).unwrap();
            let mut options = options(dir.path(), isolation.clone());
            options.cargo_homes.push(user.clone());
            options.readable.push(user.clone());
            let record = run(&custom, &source, &steps(&custom, 1).unwrap(), &options).unwrap();
            let read = |name: &str| fs::read_to_string(source.join(name)).unwrap_or_default();
            assert!(
                read("config").contains("corp.example.com"),
                "{}",
                read("config")
            );
            assert!(!read("config").contains("s3cret"));
            let names: Vec<&String> = record.settings.keys().collect();
            assert_eq!(names, ["http.proxy", "registries.corp.index"]);
            let log = fs::read_to_string(&options.log).unwrap();
            assert!(log.contains("# credentials not given: registries.corp.token, registry.token"));
            assert!(!log.contains("s3cret"), "{log}");
            if isolation.is_some() {
                assert_eq!(
                    (read("user"), read("fixed")),
                    (String::new(), "kept\n".to_owned())
                );
                assert!(
                    !read("env").contains("s3cret"),
                    "no step here needs the proxy"
                );
            }
        }
    }

    /// Settings that cannot be read: nothing is given, and their files are hidden.
    #[test]
    fn a_build_does_not_read_the_settings_ferro_could_not_read() {
        let Ok(isolation) = Isolation::detect() else {
            return;
        };
        let dir = TempDir::new("build-broken");
        let user = dir.path().join("user/.cargo");
        fs::create_dir_all(&user).unwrap();
        let text = "include = \"none.toml\"\n[registries.corp]\ntoken = \"s3cret\"\n";
        fs::write(user.join("config.toml"), text).unwrap();
        fs::write(user.join("work.toml"), text).unwrap();
        let source = dir.path().join("src");
        fs::create_dir_all(&source).unwrap();
        let script = format!("cat {}/*.toml > out 2>/dev/null; true", user.display());
        let custom = build("custom", Some(&script));
        let mut options = options(dir.path(), Some(isolation));
        options.cargo_homes.push(user.clone());
        options.readable.push(user.clone());
        run(&custom, &source, &steps(&custom, 1).unwrap(), &options).unwrap();
        assert_eq!(fs::read_to_string(source.join("out")).unwrap(), "");
        let log = fs::read_to_string(&options.log).unwrap();
        assert!(
            log.contains("# the settings of Cargo cannot be read"),
            "{log}"
        );
        let hidden = log
            .lines()
            .find(|l| l.starts_with("# hidden there: "))
            .unwrap();
        assert!(hidden.contains("work.toml"), "{hidden}");
        // A build of Cargo stops there: it would not have what its user expects.
        let cargo = build("cargo", None);
        if tool_available(&cargo).is_ok() {
            let error = run(&cargo, &source, &[], &options).unwrap_err();
            assert!(matches!(error, BuildError::Settings(_)), "{error}");
        }
    }

    /// Not isolated, Cargo reads by itself the settings above the directory: they are not
    /// given a second time.
    #[test]
    fn settings_cargo_finds_by_itself_are_not_given_twice() {
        let dir = TempDir::new("build-above");
        let (user, source) = (dir.path().join(".cargo"), dir.path().join("src"));
        fs::create_dir_all(&user).unwrap();
        fs::create_dir_all(&source).unwrap();
        fs::write(user.join("config.toml"), "[build]\nrustflags = [\"-a\"]\n").unwrap();
        let custom = build("custom", Some("ls -A $CARGO_HOME > out"));
        for (isolation, given) in [(None, ""), (Isolation::detect().ok(), "config.toml\n")] {
            if given.is_empty() != isolation.is_none() {
                continue;
            }
            let mut options = options(dir.path(), isolation);
            options.cargo_homes.push(user.clone());
            let record = run(&custom, &source, &steps(&custom, 1).unwrap(), &options).unwrap();
            assert_eq!(fs::read_to_string(source.join("out")).unwrap(), given);
            assert_eq!(record.settings.len(), 1);
        }
    }

    /// A build that says where its files are by their whole path, as it sees them.
    #[test]
    fn an_artifact_behind_an_absolute_link_is_found() {
        let script = "mkdir -p out/linux && echo tool > out/linux/tool && ln -s \"$(pwd)/out/linux\" dist && ln -s /etc away && ln -s ../../.. up && ln -s loop loop";
        let custom = build("custom", Some(script));
        let dir = TempDir::new("build-links");
        for (name, isolation) in [("plain", None), ("isolated", Isolation::detect().ok())] {
            let place = dir.path().join(name);
            let source = place.join("src");
            fs::create_dir_all(&source).unwrap();
            let options = options(&place, isolation);
            let record = run(&custom, &source, &steps(&custom, 1).unwrap(), &options).unwrap();
            let seen = Path::new(&record.paths[0]);
            let package = place.join("package");
            let get = |artifact: &str| collect(&source, seen, &[artifact.to_owned()], &package);
            assert_eq!(get("dist/tool").unwrap(), [""; 0]);
            assert_eq!(fs::read_to_string(package.join("tool")).unwrap(), "tool\n");
            for bad in ["away/passwd", "up/package/tool", "loop", "loop/x"] {
                assert!(
                    matches!(get(bad), Err(BuildError::MissingArtifact(_))),
                    "{bad}"
                );
            }
        }
    }

    #[test]
    fn files_are_put_back_in_another_order_and_none_is_lost() {
        let dir = TempDir::new("build-order");
        let root = dir.path().join("src");
        for name in ["b", "a", "sub.dir/z", "sub.dir/y", "c"] {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, name).unwrap();
        }
        // Whether the disk lists them otherwise depends on it.
        list_otherwise(&root).unwrap();
        assert_eq!(count(&root).unwrap(), 5);
        assert_eq!(
            fs::read_to_string(root.join("sub.dir/z")).unwrap(),
            "sub.dir/z"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// A real Cargo build: dependencies fetched first, then built offline (and
    /// isolated where the system offers it).
    #[test]
    fn cargo_builds_a_real_crate() {
        let cargo = build("cargo", None);
        if tool_available(&cargo).is_err() {
            eprintln!("cargo is not installed: test skipped");
            return;
        }
        let dir = TempDir::new("build-cargo");
        let source = dir.path().join("hello");
        fs::create_dir_all(source.join("src")).unwrap();
        fs::write(
            source.join("Cargo.toml"),
            "[package]\nname = \"hello\"\nversion = \"1.0.0\"\nedition = \"2024\"\n\n[workspace]\n",
        )
        .unwrap();
        let options = Options {
            jobs: 2,
            log: dir.path().join("build.log"),
            label: "hello 1.0.0".to_owned(),
            temp: dir.path().join("tmp"),
            isolation: Isolation::detect().ok(),
            source_date: source_date(None),
            ..Options::default()
        };
        // `rustc` writes other names in the place of its directories, but not in what
        // `env!` gives: that one is another path elsewhere, and it is noted.
        for (program, noted) in [
            ("fn main() { println!(\"hello from {}\", file!()); }", false),
            (
                "fn main() { println!(\"hello from {}\", env!(\"CARGO_MANIFEST_DIR\")); }",
                true,
            ),
        ] {
            fs::write(source.join("src/main.rs"), program).unwrap();
            let steps = steps(&cargo, 2).unwrap();
            let record = run(&cargo, &source, &steps, &options).unwrap_or_else(|e| {
                panic!(
                    "{e}\n{}",
                    fs::read_to_string(&options.log).unwrap_or_default()
                )
            });
            let built = dir.path().join("package");
            let artifact = "target/release/hello".to_owned();
            collect(&source, &source, &[artifact], &built).unwrap();
            let output = ferro_testkit::output(&built.join("hello"));
            let said = String::from_utf8_lossy(&output.stdout).into_owned();
            assert!(said.starts_with("hello from "), "{said}");
            let notes = hidden(Side {
                directory: &built,
                record: Some(&record),
            })
            .unwrap();
            let path = notes.iter().any(|note| note.contains(&record.paths[0]));
            assert_eq!(path, noted, "{said}: {notes:?}");
        }
    }

    #[test]
    fn a_missing_tool_is_named() {
        let dir = TempDir::new("build-missing");
        let options = Options {
            jobs: 1,
            log: dir.path().join("build.log"),
            label: "x 1.0.0".to_owned(),
            temp: dir.path().join("tmp"),
            source_date: source_date(None),
            ..Options::default()
        };
        let step = Step::new("ferro-no-such-tool", &[]);
        let error = run(&build("custom", Some("x")), dir.path(), &[step], &options).unwrap_err();
        assert!(
            matches!(&error, BuildError::MissingTool { tool } if tool == "ferro-no-such-tool"),
            "{error}"
        );
    }

    #[test]
    fn artifact_paths_stay_inside() {
        assert!(is_inside("target/release/rg") && is_inside("./out"));
        for bad in ["", "../x", "/x", "a/../../x", "a\\b"] {
            assert!(!is_inside(bad), "{bad}");
        }
        assert_eq!(System::ALL.len(), 5);
    }
}
