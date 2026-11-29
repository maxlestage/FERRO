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
//!   its temporary directory and FERRO's Cargo cache. It does not see the home
//!   directory of the user either (SSH and signing keys, cloud credentials,
//!   browser profiles…): only the toolchains it may need there ([`HomeView`]).
//!   Without one, the build runs
//!   with the rights of the user, and FERRO says so: it does not claim an isolation
//!   it does not have.

use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use ferro_model::Build;

#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error("`{0}` is not a build system: use cargo, make, cmake, meson or custom")]
    UnknownSystem(String),
    #[error("a `custom` build needs a `command`")]
    MissingCommand,
    #[error("{tool} is needed to build this package, and it is not installed")]
    MissingTool { tool: String },
    #[error("the build failed at `{step}` (exit {code}): see {log}")]
    Failed {
        step: String,
        code: String,
        log: String,
    },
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
        // The dependencies are fetched first (no code of the package runs then), so
        // that the build itself runs without network.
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
/// credentials…) is left out.
const KEPT: [&str; 23] = [
    // The proxy and the certificates of the machine, for the step that fetches
    // dependencies.
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "NO_PROXY",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CARGO_HTTP_CAINFO",
    "PATH",
    "HOME",
    "USER",
    "LANG",
    "LC_ALL",
    "TERM",
    "TMPDIR",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "CC",
    "CXX",
    "PKG_CONFIG_PATH",
    "SDKROOT",
    "MACOSX_DEPLOYMENT_TARGET",
];

/// How a build runs.
#[derive(Clone, Debug)]
pub struct Options {
    pub jobs: usize,
    /// Where everything the build prints goes.
    pub log: PathBuf,
    /// Shown at the top of the log: the package being built.
    pub label: String,
    /// Its temporary directory (`TMPDIR`), created and emptied by the build.
    pub temp: PathBuf,
    /// The `CARGO_HOME` of Cargo builds: FERRO's own, writable when isolated.
    pub cargo_home: Option<PathBuf>,
    /// How the build is isolated; `None`: it is not.
    pub isolation: Option<Isolation>,
    /// Directories an isolated build may read even inside the home directory
    /// (FERRO's packages and commands, which a build may use as tools).
    pub readable: Vec<PathBuf>,
}

/// What an isolated build sees of the home directory: nothing but `readable` (and
/// the directories it may write), and not even `masked` there.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct HomeView {
    pub home: PathBuf,
    /// The toolchains and settings a build may need: `~/.cargo`, `~/.rustup`, the
    /// directories of the `PATH`, the certificates of the machine, FERRO's tools.
    pub readable: Vec<PathBuf>,
    /// Credentials inside readable directories (`~/.cargo/credentials.toml`).
    pub masked: Vec<PathBuf>,
    /// Files whose metadata only can be read: the log the build writes to through
    /// its output, which tools inspect (`fstat`).
    pub metadata: Vec<PathBuf>,
}

impl HomeView {
    /// The view of the home directory (`HOME`) for a build that may also read
    /// `extra`; `None` when there is no home directory to hide.
    pub fn of_home(extra: &[PathBuf]) -> Option<HomeView> {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let mut candidates = vec![home.join(".cargo"), home.join(".rustup")];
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
        HomeView::new(&home, &candidates)
    }

    /// The view of `home` that shows the `candidates` inside it which exist.
    fn new(home: &Path, candidates: &[PathBuf]) -> Option<HomeView> {
        let home = home.canonicalize().ok()?;
        // The root as home directory: nothing to hide it from.
        home.parent()?;
        let mut readable: Vec<PathBuf> = Vec::new();
        for candidate in candidates {
            let Ok(path) = candidate.canonicalize() else {
                continue;
            };
            // The home directory itself in the `PATH` would show all of it.
            if path.starts_with(&home) && path != home && !readable.contains(&path) {
                readable.push(path);
            }
        }
        let masked = readable
            .iter()
            .flat_map(|dir| [dir.join("credentials"), dir.join("credentials.toml")])
            .filter(|file| file.is_file())
            .collect();
        Some(HomeView {
            home,
            readable,
            masked,
            metadata: Vec::new(),
        })
    }
}

/// A way of isolating builds that this system offers.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Isolation {
    /// Linux: [bubblewrap](https://github.com/containers/bubblewrap), with
    /// namespaces: the whole system read-only, a private `/tmp`, no network, no
    /// other processes.
    Bubblewrap { version: String },
    /// macOS: `sandbox-exec`, with a Seatbelt profile denying the network and
    /// writes outside the build.
    SandboxExec,
}

impl fmt::Display for Isolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Isolation::Bubblewrap { version } => write!(f, "bubblewrap {version}"),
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
        let Some(version) = tool_version("bwrap", "--version") else {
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
        if !works("bwrap", &trial) {
            return Err(format!(
                "bubblewrap {version} is installed but cannot create a sandbox here (unprivileged user namespaces may be turned off)"
            ));
        }
        Ok(Isolation::Bubblewrap { version })
    }

    /// The command that runs `step` in `directory`, isolated, where only `writable`
    /// directories can be written and, of the home directory, only what `home`
    /// shows can be read.
    fn command(
        &self,
        step: &Step,
        directory: &Path,
        writable: &[PathBuf],
        home: Option<&HomeView>,
    ) -> Command {
        match self {
            Isolation::Bubblewrap { .. } => {
                let mut command = Command::new("bwrap");
                command.args(["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"]);
                command.args(["--tmpfs", "/tmp"]);
                if let Some(home) = home {
                    // An empty home directory, then what the build may read of it.
                    command.arg("--tmpfs").arg(&home.home);
                    for path in &home.readable {
                        command.arg("--ro-bind").arg(path).arg(path);
                    }
                }
                for path in writable {
                    command.arg("--bind").arg(path).arg(path);
                }
                if let Some(home) = home {
                    for file in &home.masked {
                        command.arg("--ro-bind").arg("/dev/null").arg(file);
                    }
                    // Its mount points in place, the empty home becomes read-only.
                    command.arg("--remount-ro").arg(&home.home);
                }
                command.args(["--unshare-all", "--die-with-parent", "--new-session"]);
                if step.network {
                    command.arg("--share-net");
                }
                command.arg("--chdir").arg(directory);
                command.arg("--").arg(&step.program).args(&step.args);
                command
            }
            Isolation::SandboxExec => {
                let mut command = Command::new("/usr/bin/sandbox-exec");
                command
                    .arg("-p")
                    .arg(seatbelt_profile(writable, home, step.network))
                    .arg(&step.program)
                    .args(&step.args);
                command
            }
        }
    }
}

/// The Seatbelt profile of an isolated build on macOS (the last matching rule
/// decides).
fn seatbelt_profile(writable: &[PathBuf], home: Option<&HomeView>, network: bool) -> String {
    let quote = |path: &Path| {
        let text = path.display().to_string();
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
    };
    let mut profile = String::from("(version 1)\n(allow default)\n");
    if !network {
        profile.push_str("(deny network*)\n");
    }
    if let Some(home) = home {
        let root = quote(&home.home);
        profile.push_str(&format!("(deny file-read* (subpath {root}))\n"));
        // Resolving a path inside (`realpath`) looks at each directory on the way:
        // their metadata only, not what they hold.
        let mut ancestors: Vec<&Path> = vec![&home.home];
        ancestors.extend(home.metadata.iter().map(PathBuf::as_path));
        for path in home.readable.iter().chain(writable).chain(&home.metadata) {
            for ancestor in path.ancestors().skip(1) {
                if ancestor.starts_with(&home.home) && !ancestors.contains(&ancestor) {
                    ancestors.push(ancestor);
                }
            }
        }
        profile.push_str("(allow file-read-metadata");
        for ancestor in ancestors {
            profile.push_str(&format!(" (literal {})", quote(ancestor)));
        }
        profile.push_str(")\n");
        profile.push_str("(allow file-read*");
        for path in home.readable.iter().chain(writable) {
            profile.push_str(&format!(" (subpath {})", quote(path)));
        }
        profile.push_str(")\n");
        // The text encoding of the user, which Apple's tools read at start.
        profile.push_str(&format!(
            "(allow file-read* (literal {}))\n",
            quote(&home.home.join(".CFUserTextEncoding"))
        ));
        for file in &home.masked {
            profile.push_str(&format!("(deny file-read* (literal {}))\n", quote(file)));
        }
    }
    profile.push_str("(deny file-write*)\n(allow file-write*");
    for path in writable {
        profile.push_str(&format!(" (subpath {})", quote(path)));
    }
    profile.push_str(
        " (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/dtracehelper\") (regex #\"^/dev/tty\") (regex #\"^/dev/fd/\"))\n",
    );
    profile
}

/// The number of jobs when none is configured: the processors of the machine.
pub fn default_jobs() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Runs `steps` in `directory`, one after the other, stopping at the first failure.
pub fn run(
    build: &Build,
    directory: &Path,
    steps: &[Step],
    options: &Options,
) -> Result<(), BuildError> {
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
    if let Some((tool, flag)) = system.tool() {
        let version = tool_version(tool, flag).ok_or_else(|| BuildError::MissingTool {
            tool: tool.to_owned(),
        })?;
        let _ = writeln!(log, "# {tool}: {version}");
    }
    let _ = fs::remove_dir_all(&options.temp);
    fs::create_dir_all(&options.temp).map_err(|e| io("create", &options.temp, e))?;
    // What the build may write: its directory, its temporary directory, the Cargo
    // cache. Real paths: a sandbox compares them as they are on disk.
    let mut writable = vec![
        directory
            .canonicalize()
            .map_err(|e| io("open", directory, e))?,
        options
            .temp
            .canonicalize()
            .map_err(|e| io("open", &options.temp, e))?,
    ];
    if let Some(home) = &options.cargo_home {
        fs::create_dir_all(home).map_err(|e| io("create", home, e))?;
        writable.push(home.canonicalize().map_err(|e| io("open", home, e))?);
    }
    if options.isolation == Some(Isolation::SandboxExec) {
        // The private temporary and cache directories of the user (/var/folders/…),
        // where the developer tools of macOS keep their caches.
        if let Some(user) = std::env::temp_dir()
            .canonicalize()
            .ok()
            .and_then(|t| t.parent().map(Path::to_path_buf))
        {
            writable.push(user);
        }
    }
    let home = options
        .isolation
        .as_ref()
        .and_then(|_| HomeView::of_home(&options.readable))
        .map(|mut home| {
            home.metadata.extend(options.log.canonicalize().ok());
            home
        });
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
                shown(&writable)
            );
            if let Some(home) = &home {
                let _ = writeln!(
                    log,
                    "# {} hidden, but for: {}",
                    home.home.display(),
                    shown(&home.readable)
                );
            }
        }
        None => {
            let _ = writeln!(
                log,
                "# not sandboxed: the build runs with the rights of the user"
            );
        }
    }
    let result = run_steps(
        directory,
        steps,
        options,
        &writable,
        home.as_ref(),
        &mut log,
    );
    let _ = fs::remove_dir_all(&options.temp);
    result
}

fn run_steps(
    directory: &Path,
    steps: &[Step],
    options: &Options,
    writable: &[PathBuf],
    home: Option<&HomeView>,
    log: &mut File,
) -> Result<(), BuildError> {
    for step in steps {
        let _ = writeln!(log, "\n$ {step}");
        let stdout = log.try_clone().map_err(|e| io("write", &options.log, e))?;
        let stderr = log.try_clone().map_err(|e| io("write", &options.log, e))?;
        let mut command = match &options.isolation {
            Some(isolation) => isolation.command(step, &writable[0], writable, home),
            None => {
                let mut command = Command::new(&step.program);
                command.args(&step.args);
                command
            }
        };
        command
            .current_dir(directory)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr);
        for name in KEPT {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        // Make and friends read these for parallel jobs.
        command.env("MAKEFLAGS", format!("-j{}", options.jobs.max(1)));
        command.env("FERRO_BUILD", "1");
        command.env("TMPDIR", &writable[1]);
        if let Some(home) = writable.get(2).filter(|_| options.cargo_home.is_some()) {
            command.env("CARGO_HOME", home);
        }
        let status = command.status().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                BuildError::MissingTool {
                    tool: step.program.clone(),
                }
            } else {
                io("run", Path::new(&step.program), e)
            }
        })?;
        if !status.success() {
            return Err(BuildError::Failed {
                step: step.to_string(),
                code: status
                    .code()
                    .map_or_else(|| "signal".to_owned(), |c| c.to_string()),
                log: options.log.display().to_string(),
            });
        }
    }
    Ok(())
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
/// into `destination`, each under its file name; executables stay executable.
pub fn collect(
    directory: &Path,
    artifacts: &[String],
    destination: &Path,
) -> Result<(), BuildError> {
    fs::create_dir_all(destination).map_err(|e| io("create", destination, e))?;
    let root = directory
        .canonicalize()
        .map_err(|e| io("open", directory, e))?;
    for artifact in artifacts {
        if !is_inside(artifact) {
            return Err(BuildError::UnsafeArtifact(artifact.clone()));
        }
        let missing = || BuildError::MissingArtifact(artifact.clone());
        let path = directory
            .join(artifact)
            .canonicalize()
            .map_err(|_| missing())?;
        if !path.starts_with(&root) || !path.is_file() {
            return Err(missing());
        }
        let name = path.file_name().ok_or_else(missing)?;
        let target = destination.join(name);
        fs::copy(&path, &target).map_err(|e| io("copy", &target, e))?;
    }
    Ok(())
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
mod tests {
    use std::os::unix::fs::PermissionsExt;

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
            cargo_home: None,
            isolation: None,
            readable: Vec::new(),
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
            let error = collect(&source, &[artifact.to_owned()], &destination).unwrap_err();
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
            cargo_home: None,
            isolation: None,
            readable: Vec::new(),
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
            cargo_home: None,
            isolation: None,
            readable: Vec::new(),
        };
        run(&make, dir.path(), &steps(&make, 2).unwrap(), &options).unwrap();
        assert!(
            fs::read_to_string(&options.log)
                .unwrap()
                .contains("# make: ")
        );
        let output = Command::new(dir.path().join("hello")).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "made");
    }

    #[test]
    fn the_home_directory_shows_only_toolchains_and_hides_credentials() {
        let dir = TempDir::new("build-home");
        let home = dir.path().join("home");
        for sub in [".cargo/bin", ".rustup", ".ssh", ".local/bin"] {
            fs::create_dir_all(home.join(sub)).unwrap();
        }
        fs::write(home.join(".cargo/credentials.toml"), "token").unwrap();
        let outside = dir.path().join("elsewhere");
        fs::create_dir(&outside).unwrap();
        let view = HomeView::new(
            &home,
            &[
                home.join(".cargo"),
                home.join(".rustup"),
                home.join(".local/bin"),
                home.join(".local/bin"),
                home.clone(),
                home.join("missing"),
                outside.clone(),
            ],
        )
        .unwrap();
        let home = home.canonicalize().unwrap();
        assert_eq!(view.home, home);
        assert_eq!(
            view.readable,
            [
                home.join(".cargo"),
                home.join(".rustup"),
                home.join(".local/bin")
            ],
            "neither the home itself, nor what is missing or outside, each once"
        );
        assert_eq!(view.masked, [home.join(".cargo/credentials.toml")]);
        assert!(HomeView::new(Path::new("/"), &[]).is_none());

        let profile = seatbelt_profile(&[outside], Some(&view), false);
        let quoted = |p: &Path| format!("\"{}\"", p.display());
        let deny = profile.find(&format!("(deny file-read* (subpath {}))", quoted(&home)));
        let allow = profile.find(&format!("(subpath {})", quoted(&home.join(".rustup"))));
        let mask = profile.find(&format!(
            "(deny file-read* (literal {}))",
            quoted(&home.join(".cargo/credentials.toml"))
        ));
        // The last matching rule decides: hidden, then shown, then masked again.
        assert!(deny < allow && allow < mask && deny.is_some(), "{profile}");
        assert!(!profile.contains(".ssh"), "{profile}");
        // The directories on the way to what is readable: their metadata only.
        let work = home.join("work/_temp/ferro");
        fs::create_dir_all(&work).unwrap();
        let profile = seatbelt_profile(std::slice::from_ref(&work), Some(&view), false);
        let metadata = profile
            .lines()
            .find(|l| l.starts_with("(allow file-read-metadata"))
            .unwrap();
        for ancestor in [home.clone(), home.join("work"), home.join("work/_temp")] {
            assert!(metadata.contains(&quoted(&ancestor)), "{metadata}");
        }
        assert!(!metadata.contains(&quoted(&work)), "{metadata}");
        // The log of the build: its metadata, and the directories on the way to it.
        let log = home.join("logs/build.log");
        let mut with_log = view.clone();
        with_log.metadata.push(log.clone());
        let profile = seatbelt_profile(&[], Some(&with_log), false);
        let metadata = profile
            .lines()
            .find(|l| l.starts_with("(allow file-read-metadata"))
            .unwrap();
        assert!(
            metadata.contains(&quoted(&log)) && metadata.contains(&quoted(&home.join("logs"))),
            "{metadata}"
        );
        assert!(
            !profile.contains(&format!("(subpath {})", quoted(&log))),
            "{profile}"
        );
    }

    #[test]
    fn the_seatbelt_profile_allows_writes_only_where_the_build_may() {
        let profile = seatbelt_profile(&[PathBuf::from("/private/tmp/b \"x\"")], None, false);
        assert!(profile.contains("(deny network*)"));
        assert!(profile.contains("(deny file-write*)"));
        assert!(
            profile.contains(r#"(subpath "/private/tmp/b \"x\"")"#),
            "{profile}"
        );
        assert!(!seatbelt_profile(&[], None, true).contains("network"));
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
        // A secret of the user, in the home directory.
        let secret = home.join(format!(".ferro-secret-test-{}", std::process::id()));
        fs::write(&secret, "secret").unwrap();
        let script = format!(
            "echo inside > inside; echo temp > \"$TMPDIR/t\" && echo tmp-ok > tmp; \
             (echo escaped > '{0}') 2>/dev/null && echo escaped > escaped; \
             cat '{1}' > leaked 2>/dev/null || rm -f leaked; \
             if [ -r /proc/net/dev ]; then grep -c : /proc/net/dev > interfaces; fi; true",
            outside.display(),
            secret.display()
        );
        let custom = build("custom", Some(&script));
        let options = Options {
            jobs: 1,
            log: dir.path().join("build.log"),
            label: "jail 1.0.0".to_owned(),
            temp: dir.path().join("tmp"),
            cargo_home: None,
            isolation: Some(isolation.clone()),
            readable: Vec::new(),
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
        assert!(
            !source.join("leaked").exists(),
            "the build read a file of the home directory"
        );
        assert!(log.contains("hidden, but for:"), "{log}");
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
        fs::write(
            source.join("src/main.rs"),
            "fn main() { println!(\"hello from cargo\"); }\n",
        )
        .unwrap();
        let options = Options {
            jobs: 2,
            log: dir.path().join("build.log"),
            label: "hello 1.0.0".to_owned(),
            temp: dir.path().join("tmp"),
            cargo_home: Some(dir.path().join("cargo-home")),
            isolation: Isolation::detect().ok(),
            readable: Vec::new(),
        };
        run(&cargo, &source, &steps(&cargo, 2).unwrap(), &options).unwrap_or_else(|e| {
            panic!(
                "{e}\n{}",
                fs::read_to_string(&options.log).unwrap_or_default()
            )
        });
        let built = dir.path().join("package");
        collect(&source, &["target/release/hello".to_owned()], &built).unwrap();
        let output = Command::new(built.join("hello")).output().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            "hello from cargo"
        );
    }

    #[test]
    fn a_missing_tool_is_named() {
        let dir = TempDir::new("build-missing");
        let options = Options {
            jobs: 1,
            log: dir.path().join("build.log"),
            label: "x 1.0.0".to_owned(),
            temp: dir.path().join("tmp"),
            cargo_home: None,
            isolation: None,
            readable: Vec::new(),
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
