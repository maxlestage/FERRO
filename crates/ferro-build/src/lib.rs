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
//!   (system, tool versions, jobs);
//! - **it is not sandboxed**: FERRO does not claim an isolation it does not have.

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
}

impl Step {
    fn new(program: &str, args: &[&str]) -> Step {
        Step {
            program: program.to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        }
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
        System::Cargo => vec![Step::new("cargo", &["build", "--release", "--jobs", &jobs])],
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
const KEPT: [&str; 14] = [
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
    let _ = writeln!(
        log,
        "# not sandboxed: the build runs with the rights of the user"
    );
    for step in steps {
        let _ = writeln!(log, "\n$ {step}");
        let stdout = log.try_clone().map_err(|e| io("write", &options.log, e))?;
        let stderr = log.try_clone().map_err(|e| io("write", &options.log, e))?;
        let mut command = Command::new(&step.program);
        command
            .args(&step.args)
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
            ["cargo build --release --jobs 4"]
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
    fn a_missing_tool_is_named() {
        let dir = TempDir::new("build-missing");
        let options = Options {
            jobs: 1,
            log: dir.path().join("build.log"),
            label: "x 1.0.0".to_owned(),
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
