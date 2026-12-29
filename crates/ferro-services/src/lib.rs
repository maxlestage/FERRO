//! Packages running as services: FERRO describes them to the service manager of the
//! system, which starts them, restarts them and keeps their logs.
//!
//! - Linux: **systemd**, for the user (`systemctl --user`), with a unit
//!   `~/.config/systemd/user/ferro-<package>.service`;
//! - macOS: **launchd**, for the user (`launchctl … gui/<uid>`), with an agent
//!   `~/Library/LaunchAgents/ferro.<package>.plist`.
//!
//! Nothing runs as root. A service is started at login once started, until it is
//! stopped; its output goes to `~/.ferro/logs/<package>.log`.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("no service manager for the user here: {0}")]
    NoManager(String),
    #[error("`{command}` failed: {message}")]
    Command { command: String, message: String },
    #[error(
        "the service of {0} is not started: this system gives services no namespace, which the full hardening needs"
    )]
    NotHardened(String),
    #[error("cannot {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
}

fn io(action: &'static str, path: &Path, source: std::io::Error) -> ServiceError {
    ServiceError::Io {
        action,
        path: path.display().to_string(),
        source,
    }
}

/// When a service is started again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Restart {
    OnFailure,
    Always,
    Never,
}

impl Restart {
    pub fn parse(text: &str) -> Restart {
        match text {
            "always" => Restart::Always,
            "never" => Restart::Never,
            _ => Restart::OnFailure,
        }
    }
}

/// A service, ready to be handed to a manager.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Spec {
    /// The package it belongs to.
    pub package: String,
    pub description: String,
    /// The program (an absolute path) and its arguments.
    pub program: PathBuf,
    pub args: Vec<String>,
    pub restart: Restart,
    pub environment: BTreeMap<String, String>,
    /// Where it runs: a directory of its own.
    pub directory: PathBuf,
    /// Where its output goes.
    pub log: PathBuf,
    /// How much the manager confines it.
    pub hardening: Hardening,
    /// The home directory: read-only for the service, but for its directory and
    /// its log.
    pub home: PathBuf,
    /// Files and directories it must not see at all (keys, credentials).
    pub secrets: Vec<PathBuf>,
}

/// How a service is confined by its manager.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Hardening {
    /// All the manager offers: the system and the home directory read-only but
    /// for its own directory and log, secrets hidden, a private `/tmp` and devices
    /// (systemd), a sandbox profile (launchd); no new privileges.
    #[default]
    Full,
    /// What needs no namespace (systemd): no new privileges, no SUID files, no
    /// real-time scheduling, native system calls only, files private to the user.
    Basic,
}

impl Hardening {
    pub fn as_str(self) -> &'static str {
        match self {
            Hardening::Full => "full",
            Hardening::Basic => "basic",
        }
    }
}

impl fmt::Display for Hardening {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a service is doing.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum State {
    Running,
    /// Started, not running now (between two restarts, or failed).
    Failed,
    /// Not started by FERRO.
    Stopped,
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            State::Running => "running",
            State::Failed => "failed",
            State::Stopped => "stopped",
        })
    }
}

/// The service manager of the user.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Manager {
    /// systemd, `systemctl --user`; units in `directory`.
    Systemd { directory: PathBuf },
    /// launchd, `launchctl`; agents in `directory`, for the user `uid`.
    Launchd { directory: PathBuf, uid: String },
}

impl fmt::Display for Manager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Manager::Systemd { .. } => f.write_str("systemd (user)"),
            Manager::Launchd { .. } => f.write_str("launchd (user agent)"),
        }
    }
}

fn run(program: &str, args: &[&str]) -> Result<String, ServiceError> {
    let shown = || format!("{program} {}", args.join(" "));
    let output = ferro_platform::output(Command::new(program).args(args).stdin(Stdio::null()))
        .map_err(|e| ServiceError::Command {
            command: shown(),
            message: e.to_string(),
        })?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(ServiceError::Command {
            command: shown(),
            message: if message.is_empty() {
                format!("exit {}", output.status)
            } else {
                message
            },
        })
    }
}

impl Manager {
    /// The manager of this system (systemd on Linux, launchd on macOS), whether it
    /// can be reached or not: see [`available`](Self::available).
    pub fn for_system(home: &Path) -> Manager {
        if cfg!(target_os = "macos") {
            let uid = run("id", &["-u"])
                .map(|out| out.trim().to_owned())
                .unwrap_or_default();
            return Manager::Launchd {
                directory: home.join("Library/LaunchAgents"),
                uid,
            };
        }
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        Manager::Systemd {
            directory: config.join("systemd/user"),
        }
    }

    /// Whether services can be started here, or why not (no systemd session for the
    /// user, in a container for example).
    pub fn available(&self) -> Result<(), ServiceError> {
        match self {
            Manager::Systemd { .. } => {
                // `is-system-running` answers (running, degraded…) only when there is
                // a manager for the user to talk to.
                let output = Command::new("systemctl")
                    .args(["--user", "is-system-running"])
                    .stdin(Stdio::null())
                    .output()
                    .map_err(|_| {
                        ServiceError::NoManager("systemctl is not installed".to_owned())
                    })?;
                let state = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                if state.is_empty() || state == "offline" {
                    let reason = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                    return Err(ServiceError::NoManager(format!(
                        "systemd has no session for this user ({})",
                        if reason.is_empty() { state } else { reason }
                    )));
                }
                Ok(())
            }
            Manager::Launchd { uid, .. } => {
                if uid.is_empty() {
                    return Err(ServiceError::NoManager("the user id is unknown".to_owned()));
                }
                run("launchctl", &["print", &format!("gui/{uid}")])
                    .map(|_| ())
                    .map_err(|e| {
                        ServiceError::NoManager(format!(
                            "launchd has no session for this user ({e})"
                        ))
                    })
            }
        }
    }

    /// The name the manager knows the service of `package` by.
    pub fn unit(&self, package: &str) -> String {
        match self {
            Manager::Systemd { .. } => format!("ferro-{package}.service"),
            Manager::Launchd { .. } => format!("ferro.{package}"),
        }
    }

    /// The file describing the service of `package`.
    pub fn file(&self, package: &str) -> PathBuf {
        match self {
            Manager::Systemd { directory } => directory.join(self.unit(package)),
            Manager::Launchd { directory, .. } => {
                directory.join(format!("{}.plist", self.unit(package)))
            }
        }
    }

    /// Whether the file of a service, `text`, starts a program that is under `directory`. Two
    /// FERRO can have a service of the same name: this says of which one it is.
    pub fn starts_from(&self, text: &str, directory: &Path) -> bool {
        let program = directory.join("x").display().to_string();
        let program = &program[..program.len() - 1];
        let quoted = match self {
            Manager::Systemd { .. } => systemd_quote(program),
            Manager::Launchd { .. } => format!("<string>{}\"", xml(program)),
        };
        // Without its last quote: the path goes on.
        let start = &quoted[..quoted.len() - 1];
        match self {
            Manager::Systemd { .. } => text.contains(&format!("ExecStart={start}")),
            Manager::Launchd { .. } => text.contains(start),
        }
    }

    /// The file a manager reads, for `spec`.
    pub fn render(&self, spec: &Spec) -> String {
        match self {
            Manager::Systemd { .. } => systemd_unit(spec),
            Manager::Launchd { .. } => launchd_plist(&self.unit(&spec.package), spec),
        }
    }

    /// Starts a service, and at every login from now on. Starting a started service
    /// replaces its description and restarts it.
    /// Returns the hardening it runs with: the one asked for, or `Basic` where the
    /// system cannot give more and `least` lets it. It is not left running otherwise.
    pub fn start(&self, spec: &Spec, least: Hardening) -> Result<Hardening, ServiceError> {
        let file = self.file(&spec.package);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).map_err(|e| io("create", parent, e))?;
        }
        fs::create_dir_all(&spec.directory).map_err(|e| io("create", &spec.directory, e))?;
        if let Some(parent) = spec.log.parent() {
            fs::create_dir_all(parent).map_err(|e| io("create", parent, e))?;
        }
        let unit = self.unit(&spec.package);
        match self {
            Manager::Systemd { .. } => {
                fs::write(&file, self.render(spec)).map_err(|e| io("write", &file, e))?;
                run("systemctl", &["--user", "daemon-reload"])?;
                run("systemctl", &["--user", "enable", &unit])?;
                if let Err(error) = run("systemctl", &["--user", "restart", &unit]) {
                    // 226/NAMESPACE: this system gives the user manager no namespace
                    // (no unprivileged user namespaces). The rest of the hardening
                    // still applies.
                    let status = run(
                        "systemctl",
                        &[
                            "--user",
                            "show",
                            "--property=ExecMainStatus",
                            "--value",
                            &unit,
                        ],
                    )
                    .unwrap_or_default();
                    if spec.hardening != Hardening::Full || status.trim() != "226" {
                        return Err(error);
                    }
                    if least == Hardening::Full {
                        self.stop(&spec.package)?;
                        return Err(ServiceError::NotHardened(spec.package.clone()));
                    }
                    let basic = Spec {
                        hardening: Hardening::Basic,
                        ..spec.clone()
                    };
                    fs::write(&file, self.render(&basic)).map_err(|e| io("write", &file, e))?;
                    run("systemctl", &["--user", "daemon-reload"])?;
                    run("systemctl", &["--user", "restart", &unit])?;
                    return Ok(Hardening::Basic);
                }
            }
            Manager::Launchd { uid, .. } => {
                // A loaded agent is unloaded first: launchd reads its file at load.
                let _ = run("launchctl", &["bootout", &format!("gui/{uid}/{unit}")]);
                fs::write(&file, self.render(spec)).map_err(|e| io("write", &file, e))?;
                let path = file.display().to_string();
                run("launchctl", &["bootstrap", &format!("gui/{uid}"), &path])?;
            }
        }
        Ok(spec.hardening)
    }

    /// The hardening of the service FERRO started for `package`, as its file says:
    /// `None` when it was not started, or by a FERRO older than 0.31.
    pub fn hardening(&self, package: &str) -> Option<Hardening> {
        let text = fs::read_to_string(self.file(package)).ok()?;
        if text.contains("ProtectSystem=strict") || text.contains("/usr/bin/sandbox-exec") {
            Some(Hardening::Full)
        } else if text.contains("NoNewPrivileges=yes") || text.contains("<key>Umask</key>") {
            Some(Hardening::Basic)
        } else {
            None
        }
    }

    /// Stops a service and forgets it: it no longer starts at login.
    pub fn stop(&self, package: &str) -> Result<(), ServiceError> {
        let unit = self.unit(package);
        let file = self.file(package);
        match self {
            Manager::Systemd { .. } => {
                let _ = run("systemctl", &["--user", "disable", "--now", &unit]);
                let _ = fs::remove_file(&file);
                run("systemctl", &["--user", "daemon-reload"])?;
            }
            Manager::Launchd { uid, .. } => {
                let _ = run("launchctl", &["bootout", &format!("gui/{uid}/{unit}")]);
                let _ = fs::remove_file(&file);
            }
        }
        Ok(())
    }

    /// Whether the service of `package` was started by FERRO, and how it is doing.
    pub fn state(&self, package: &str) -> State {
        if !self.file(package).is_file() {
            return State::Stopped;
        }
        let unit = self.unit(package);
        let running = match self {
            Manager::Systemd { .. } => run("systemctl", &["--user", "is-active", &unit])
                .is_ok_and(|out| out.trim() == "active"),
            Manager::Launchd { uid, .. } => {
                run("launchctl", &["print", &format!("gui/{uid}/{unit}")])
                    .is_ok_and(|out| out.lines().any(|l| l.trim() == "state = running"))
            }
        };
        if running {
            State::Running
        } else {
            State::Failed
        }
    }
}

/// `"…"` for systemd: backslashes, quotes and `%` escaped.
fn systemd_quote(text: &str) -> String {
    let escaped = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    format!("\"{escaped}\"")
}

/// A path or text for a setting that is not a command line: no quotes, only `%`
/// (systemd's specifiers) escaped.
fn systemd_plain(text: &str) -> String {
    text.replace(['\n', '\r'], " ").replace('%', "%%")
}

fn systemd_unit(spec: &Spec) -> String {
    let mut exec = systemd_quote(&spec.program.display().to_string());
    for arg in &spec.args {
        exec.push(' ');
        exec.push_str(&systemd_quote(arg));
    }
    let restart = match spec.restart {
        Restart::OnFailure => "on-failure",
        Restart::Always => "always",
        Restart::Never => "no",
    };
    let mut unit = format!(
        "# Written by FERRO for {package}: `ferro services stop {package}` removes it.\n\
         [Unit]\n\
         Description={description} (FERRO)\n\n\
         [Service]\n\
         ExecStart={exec}\n\
         Restart={restart}\n\
         WorkingDirectory={directory}\n\
         StandardOutput=append:{log}\n\
         StandardError=append:{log}\n",
        package = spec.package,
        description = systemd_plain(&spec.description),
        directory = systemd_plain(&spec.directory.display().to_string()),
        log = systemd_plain(&spec.log.display().to_string()),
    );
    for (name, value) in &spec.environment {
        unit.push_str(&format!(
            "Environment={}\n",
            systemd_quote(&format!("{name}={value}"))
        ));
    }
    unit.push_str(
        "# Hardening: no new privileges, no SUID files, native system calls only.\n\
         NoNewPrivileges=yes\n\
         RestrictSUIDSGID=yes\n\
         RestrictRealtime=yes\n\
         LockPersonality=yes\n\
         SystemCallArchitectures=native\n\
         UMask=0077\n",
    );
    if spec.hardening == Hardening::Full {
        let log_directory = spec.log.parent().unwrap_or(&spec.log);
        unit.push_str(&format!(
            "# The system and the home directory read-only, but for its directory and\n\
             # its log; secrets hidden; its own /tmp and devices.\n\
             ProtectSystem=strict\n\
             ProtectHome=read-only\n\
             ReadWritePaths={} {}\n\
             PrivateTmp=yes\n\
             PrivateDevices=yes\n\
             ProtectKernelTunables=yes\n\
             ProtectKernelModules=yes\n\
             ProtectControlGroups=yes\n",
            systemd_quote(&spec.directory.display().to_string()),
            systemd_quote(&log_directory.display().to_string()),
        ));
        if !spec.secrets.is_empty() {
            // `-`: a path that does not exist is not an error.
            let hidden: Vec<String> = spec
                .secrets
                .iter()
                .map(|path| format!("-{}", systemd_quote(&path.display().to_string())))
                .collect();
            unit.push_str(&format!("InaccessiblePaths={}\n", hidden.join(" ")));
        }
    }
    unit.push_str("\n[Install]\nWantedBy=default.target\n");
    unit
}

/// Text for XML: `& < > " '` escaped.
fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// `"…"` for a sandbox profile: backslashes and quotes escaped.
fn sandbox_quote(path: &Path) -> String {
    let text = path.display().to_string();
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The sandbox profile of a service (macOS): everything allowed but writing in
/// the home directory (except its directory and its log) and touching secrets.
pub fn seatbelt_profile(spec: &Spec) -> String {
    let log_directory = spec.log.parent().unwrap_or(&spec.log);
    let mut profile = format!(
        "(version 1)\n(allow default)\n(deny file-write* (subpath {}))\n(allow file-write* (subpath {}) (subpath {}))\n",
        sandbox_quote(&spec.home),
        sandbox_quote(&spec.directory),
        sandbox_quote(log_directory),
    );
    for secret in &spec.secrets {
        profile.push_str(&format!(
            "(deny file-read* file-write* (subpath {}))\n",
            sandbox_quote(secret)
        ));
    }
    profile
}

fn launchd_plist(label: &str, spec: &Spec) -> String {
    let mut arguments = String::new();
    if spec.hardening == Hardening::Full {
        for argument in ["/usr/bin/sandbox-exec", "-p", &seatbelt_profile(spec)] {
            arguments.push_str(&format!("    <string>{}</string>\n", xml(argument)));
        }
    }
    arguments.push_str(&format!(
        "    <string>{}</string>\n",
        xml(&spec.program.display().to_string())
    ));
    for arg in &spec.args {
        arguments.push_str(&format!("    <string>{}</string>\n", xml(arg)));
    }
    let keep_alive = match spec.restart {
        Restart::Always => "<true/>".to_owned(),
        Restart::Never => "<false/>".to_owned(),
        Restart::OnFailure => {
            "<dict>\n    <key>SuccessfulExit</key>\n    <false/>\n  </dict>".to_owned()
        }
    };
    let mut environment = String::new();
    for (name, value) in &spec.environment {
        environment.push_str(&format!(
            "    <key>{}</key>\n    <string>{}</string>\n",
            xml(name),
            xml(value)
        ));
    }
    let log = xml(&spec.log.display().to_string());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- Written by FERRO for {package}: `ferro services stop {package}` removes it. -->
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{label}</string>
  <key>ProgramArguments</key>
  <array>
{arguments}  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  {keep_alive}
  <key>WorkingDirectory</key>
  <string>{directory}</string>
  <key>EnvironmentVariables</key>
  <dict>
{environment}  </dict>
  <key>Umask</key>
  <integer>63</integer>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#,
        package = xml(&spec.package),
        label = xml(label),
        directory = xml(&spec.directory.display().to_string()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Spec {
        Spec {
            package: "web".to_owned(),
            description: "A web server".to_owned(),
            program: PathBuf::from("/home/me/.ferro/bin/web"),
            args: vec![
                "--port".to_owned(),
                "8080".to_owned(),
                "say \"hi\" 100%".to_owned(),
            ],
            restart: Restart::OnFailure,
            environment: BTreeMap::from([("WEB_MODE".to_owned(), "a<b".to_owned())]),
            directory: PathBuf::from("/home/me/.ferro/var/web"),
            log: PathBuf::from("/home/me/.ferro/logs/web.log"),
            hardening: Hardening::Full,
            home: PathBuf::from("/home/me"),
            secrets: vec![PathBuf::from("/home/me/.ssh")],
        }
    }

    #[test]
    fn a_systemd_unit_quotes_what_it_runs() {
        let manager = Manager::Systemd {
            directory: PathBuf::from("/home/me/.config/systemd/user"),
        };
        assert_eq!(manager.unit("web"), "ferro-web.service");
        assert_eq!(
            manager.file("web"),
            PathBuf::from("/home/me/.config/systemd/user/ferro-web.service")
        );
        let unit = manager.render(&spec());
        assert!(manager.starts_from(&unit, Path::new("/home/me/.ferro")));
        for other in ["/home/me/.fer", "/home/me/other", "/home/me/.ferro/envs"] {
            assert!(!manager.starts_from(&unit, Path::new(other)), "{other}");
        }
        assert!(
            unit.contains(
                r#"ExecStart="/home/me/.ferro/bin/web" "--port" "8080" "say \"hi\" 100%%""#
            ),
            "{unit}"
        );
        assert!(unit.contains("Restart=on-failure") && unit.contains("WantedBy=default.target"));
        assert!(unit.contains(r#"Environment="WEB_MODE=a<b""#));
        assert!(unit.contains("StandardOutput=append:/home/me/.ferro/logs/web.log"));
        // Not a command line: no quotes.
        assert!(
            unit.contains("WorkingDirectory=/home/me/.ferro/var/web\n"),
            "{unit}"
        );
        let mut always = spec();
        always.restart = Restart::Never;
        assert!(manager.render(&always).contains("Restart=no"));
    }

    #[test]
    fn a_launchd_agent_escapes_what_it_runs() {
        let manager = Manager::Launchd {
            directory: PathBuf::from("/Users/me/Library/LaunchAgents"),
            uid: "501".to_owned(),
        };
        assert_eq!(
            manager.file("web"),
            PathBuf::from("/Users/me/Library/LaunchAgents/ferro.web.plist")
        );
        let plist = manager.render(&spec());
        assert!(manager.starts_from(&plist, Path::new("/home/me/.ferro")));
        assert!(!manager.starts_from(&plist, Path::new("/home/me/other")));
        assert!(plist.contains("<string>ferro.web</string>"));
        assert!(
            plist.contains("<string>say &quot;hi&quot; 100%</string>"),
            "{plist}"
        );
        assert!(plist.contains("<key>WEB_MODE</key>\n    <string>a&lt;b</string>"));
        assert!(plist.contains("<key>SuccessfulExit</key>"));
        let mut always = spec();
        always.restart = Restart::Always;
        assert!(
            manager
                .render(&always)
                .contains("<key>KeepAlive</key>\n  <true/>")
        );
    }

    /// Where systemd is installed, it accepts the unit as written.
    #[test]
    fn systemd_accepts_the_unit() {
        if Command::new("systemd-analyze")
            .arg("--version")
            .output()
            .is_err()
        {
            eprintln!("systemd-analyze is not installed: test skipped");
            return;
        }
        let dir = ferro_testkit::TempDir::new("unit");
        let mut spec = spec();
        spec.program = PathBuf::from("/bin/sh");
        spec.directory = dir.path().join("var with space");
        spec.log = dir.path().join("logs/web.log");
        fs::create_dir_all(&spec.directory).unwrap();
        let manager = Manager::Systemd {
            directory: dir.path().to_path_buf(),
        };
        let file = manager.file("web");
        fs::write(&file, manager.render(&spec)).unwrap();
        let output = Command::new("systemd-analyze")
            .args(["verify", "--man=no"])
            .arg(&file)
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && !errors.contains("ferro-web.service:"),
            "{errors}\n{}",
            manager.render(&spec)
        );
    }

    /// On macOS, the agent is a valid property list.
    #[test]
    fn launchd_accepts_the_agent() {
        if !cfg!(target_os = "macos") {
            return;
        }
        let dir = ferro_testkit::TempDir::new("agent");
        let manager = Manager::Launchd {
            directory: dir.path().to_path_buf(),
            uid: "501".to_owned(),
        };
        let file = manager.file("web");
        fs::write(&file, manager.render(&spec())).unwrap();
        let output = Command::new("plutil")
            .arg("-lint")
            .arg(&file)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    #[test]
    fn services_are_hardened_by_their_manager() {
        let systemd = Manager::Systemd {
            directory: PathBuf::from("/tmp/units"),
        };
        let unit = systemd.render(&spec());
        for line in [
            "NoNewPrivileges=yes",
            "ProtectSystem=strict",
            "ProtectHome=read-only",
            r#"ReadWritePaths="/home/me/.ferro/var/web" "/home/me/.ferro/logs""#,
            "PrivateTmp=yes",
            r#"InaccessiblePaths=-"/home/me/.ssh""#,
        ] {
            assert!(unit.contains(line), "{line}\n{unit}");
        }
        let basic = systemd.render(&Spec {
            hardening: Hardening::Basic,
            ..spec()
        });
        assert!(basic.contains("NoNewPrivileges=yes") && !basic.contains("ProtectSystem"));

        let launchd = Manager::Launchd {
            directory: PathBuf::from("/tmp/agents"),
            uid: "501".to_owned(),
        };
        let agent = launchd.render(&spec());
        assert!(agent.contains("<string>/usr/bin/sandbox-exec</string>"));
        let profile = seatbelt_profile(&spec());
        assert!(profile.contains(r#"(deny file-write* (subpath "/home/me"))"#));
        assert!(profile.contains(r#"(deny file-read* file-write* (subpath "/home/me/.ssh"))"#));
    }

    /// On macOS, the profile really confines: writing in the home directory is
    /// refused, in its own directory allowed, secrets unreadable.
    #[test]
    fn the_sandbox_of_a_service_confines_it() {
        if !cfg!(target_os = "macos") {
            return;
        }
        let dir = ferro_testkit::TempDir::new("sandboxed-service");
        let home = dir.path().canonicalize().unwrap();
        let own = home.join(".ferro/var/web");
        let secret = home.join(".ssh");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir_all(&secret).unwrap();
        fs::write(secret.join("id"), "key").unwrap();
        let spec = Spec {
            home: home.clone(),
            directory: own.clone(),
            log: home.join(".ferro/logs/web.log"),
            secrets: vec![secret.clone()],
            ..spec()
        };
        let sh = |script: String| {
            Command::new("/usr/bin/sandbox-exec")
                .args(["-p", &seatbelt_profile(&spec), "/bin/sh", "-c", &script])
                .status()
                .unwrap()
                .success()
        };
        assert!(sh(format!("echo ok > '{}/out'", own.display())));
        assert!(!sh(format!("echo no > '{}/planted'", home.display())));
        assert!(!sh(format!("cat '{}/id'", secret.display())));
        assert!(!home.join("planted").exists());
    }

    #[test]
    fn a_service_that_was_never_started_is_stopped() {
        let dir = ferro_testkit::TempDir::new("services");
        let manager = Manager::Systemd {
            directory: dir.path().to_path_buf(),
        };
        assert_eq!(manager.state("web"), State::Stopped);
        assert_eq!(Restart::parse("always"), Restart::Always);
        assert_eq!(Restart::parse("on-failure"), Restart::OnFailure);
    }
}
