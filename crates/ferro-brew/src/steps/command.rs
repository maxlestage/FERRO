//! The programs that steps run: the package's own, or those of a package it needs. They
//! get an environment without the user's settings, and what they print is kept to say
//! why one failed.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use super::{Attempt, Location, Runner, because};
use crate::fs::{is_executable, remove_any, start};

/// What is kept of the user's environment, with `LANG` and `LC_*`.
const KEPT: [&str; 13] = [
    "SHELL",
    "TERM",
    "TZ",
    "http_proxy",
    "https_proxy",
    "ftp_proxy",
    "no_proxy",
    "all_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "FTP_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
];

/// How much of what a program printed is shown when it fails.
const LINES: usize = 12;

/// An empty home directory for the programs, removed at the end.
#[derive(Debug)]
pub(super) struct Home(PathBuf);

impl Home {
    fn new() -> Attempt<Home> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let temp = std::env::temp_dir();
        // Never one that is there: the directory may be shared with other users.
        for _ in 0..1000 {
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = temp.join(format!("ferro-steps-{}-{number}", std::process::id()));
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Ok(Home(path)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(because("create", &path)(e)),
            }
        }
        Err(format!("cannot create a directory in {}", temp.display()))
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = remove_any(&self.0);
    }
}

/// A program to run.
#[derive(Debug, Default)]
pub(super) struct Call {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(String, String)>,
    /// The file it reads as its standard input; nothing otherwise.
    pub stdin: Option<PathBuf>,
    pub directory: Option<PathBuf>,
    /// Without `TMPDIR`: databases keep their sockets there, and its path may be too
    /// long for one.
    pub no_temp: bool,
}

impl Runner<'_> {
    /// Runs a program with arguments; returns what it printed.
    pub(super) fn start<A: Into<OsString>>(
        &mut self,
        program: &Path,
        args: impl IntoIterator<Item = A>,
    ) -> Attempt<Vec<u8>> {
        self.call(&Call {
            program: program.to_path_buf(),
            args: args.into_iter().map(Into::into).collect(),
            ..Call::default()
        })
    }

    /// The first line a program prints.
    pub(super) fn ask(&mut self, program: &Path, args: &[&str]) -> Attempt<String> {
        let output = self.start(program, args.iter().copied())?;
        let text = String::from_utf8_lossy(&output);
        Ok(text.lines().next().unwrap_or_default().trim().to_owned())
    }

    pub(super) fn call(&mut self, call: &Call) -> Attempt<Vec<u8>> {
        match self.call_once(call)? {
            // The step is a part of what is being put in place.
            (status, _) if ferro_platform::is_interrupted(status) => self.call_once(call)?.1,
            (_, answer) => answer,
        }
    }

    /// How the program ended, and what it wrote or why it failed.
    fn call_once(&mut self, call: &Call) -> Attempt<(ExitStatus, Attempt<Vec<u8>>)> {
        let home = match &self.home {
            Some(home) => home.0.clone(),
            None => self.home.insert(Home::new()?).0.clone(),
        };
        // The error of a program that is not there would be the same.
        if let Some(directory) = call.directory.as_ref().filter(|path| !path.is_dir()) {
            return Err(format!("there is no directory {}", directory.display()));
        }
        let mut command = Command::new(&call.program);
        command
            .args(&call.args)
            .current_dir(call.directory.as_ref().unwrap_or(&home))
            .env_clear()
            .envs(std::env::vars_os().filter(|(name, _)| {
                name.to_str().is_some_and(|name| {
                    KEPT.contains(&name) || name == "LANG" || name.starts_with("LC_")
                })
            }))
            .env("PATH", self.search_path()?)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("PIP_CONFIG_FILE", "/dev/null")
            .env("NPM_CONFIG_USERCONFIG", "/dev/null");
        if let Some(user) = &self.context.user {
            command.env("USER", user).env("LOGNAME", user);
        }
        if !call.no_temp {
            let temp = std::env::temp_dir();
            let mut java = OsString::from("-Djava.io.tmpdir=");
            java.push(&temp);
            command.env("_JAVA_OPTIONS", java);
            for name in ["TMPDIR", "TEMP", "TMP"] {
                command.env(name, &temp);
            }
        }
        command.envs(call.env.iter().map(|(name, value)| (name, value)));
        command.stdin(match &call.stdin {
            Some(path) => fs::File::open(path).map_err(because("read", path))?.into(),
            None => Stdio::null(),
        });
        // Files, not pipes: a server that a script leaves behind would keep them open,
        // and there would be no end to wait for.
        let (out, err) = (home.join(".stdout"), home.join(".stderr"));
        for (path, set) in [
            (
                &out,
                Command::stdout as fn(&mut Command, fs::File) -> &mut Command,
            ),
            (&err, Command::stderr),
        ] {
            let _ = fs::remove_file(path);
            set(
                &mut command,
                fs::File::create(path).map_err(because("create", path))?,
            );
        }
        let program = call.program.display();
        let status = start(|| command.status()).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound && call.program.is_file() {
                format!("cannot run {program}: the program that runs it is missing")
            } else {
                format!("cannot run {program}: {error}")
            }
        })?;
        if status.success() {
            return Ok((status, fs::read(&out).map_err(because("read", &out))));
        }
        let mut problem = format!("{program} failed ({status})");
        let printed = [&err, &out]
            .into_iter()
            .map(|path| last_lines(path))
            .find(|text| !text.is_empty());
        if let Some(printed) = printed {
            problem.push_str(":\n");
            problem.push_str(&printed);
        }
        Ok((status, Err(problem)))
    }

    /// The programs of the prefix first: scripts look for those the package needs,
    /// whatever the user's shell has.
    fn search_path(&self) -> Attempt<OsString> {
        let root = self.root();
        let user = self.context.path.clone().filter(|path| !path.is_empty());
        let user = user.unwrap_or_else(|| "/usr/bin:/bin:/usr/sbin:/sbin".into());
        let own = [root.join("bin"), root.join("sbin")];
        std::env::join_paths(own.into_iter().chain(std::env::split_paths(&user)))
            .map_err(|_| format!("{} cannot be in the PATH", root.display()))
    }

    /// Runs a program of another package, on one of the shared directories.
    pub(super) fn tool(
        &mut self,
        formula: &str,
        program: &str,
        options: &[&str],
        path: Option<&Location>,
    ) -> Attempt {
        let tool = self.context.prefix.opt(formula).join("bin").join(program);
        if !is_executable(&tool) {
            return Err(format!("it needs `{program}`, of the package {formula}"));
        }
        let mut args: Vec<OsString> = options.iter().map(OsString::from).collect();
        if let Some(path) = path {
            args.push(self.resolve(path)?.into());
        }
        self.start(&tool, args).map(drop)
    }

    /// Stops the user's processes of this name that run a program of the prefix: those
    /// of another installation have nothing to do with this package.
    pub(super) fn terminate(&mut self, name: &str) -> Attempt {
        let mut roots = vec![
            self.root().to_path_buf(),
            self.context.prefix.cellar().to_path_buf(),
        ];
        roots.extend(roots.clone().iter().filter_map(|r| r.canonicalize().ok()));
        let running = if cfg!(target_os = "macos") {
            // Only the user's own, with the whole path of each program.
            // One option for each: what follows the first `=` is the title of a column.
            let list = self.start(Path::new("/bin/ps"), ["-x", "-o", "pid=", "-o", "comm="])?;
            listed(&String::from_utf8_lossy(&list))
        } else {
            processes()
        };
        let found: Vec<String> = running
            .into_iter()
            .filter(|(_, program)| program.file_name().is_some_and(|n| n == name))
            .filter(|(_, program)| roots.iter().any(|root| program.starts_with(root)))
            .map(|(pid, _)| pid.to_string())
            .collect();
        if found.is_empty() {
            return Ok(());
        }
        let script = ["-c", "kill -TERM \"$@\"", "sh"].map(str::to_owned);
        // One that ended in the meantime is not a problem.
        match self.start(Path::new("/bin/sh"), script.into_iter().chain(found)) {
            Ok(_) => self.messages.push(format!(
                "`{name}` was running and was stopped: the new version runs from its next start"
            )),
            Err(problem) => tracing::info!("{problem}"),
        }
        Ok(())
    }
}

/// The processes of this user on Linux, and their programs.
fn processes() -> Vec<(u32, PathBuf)> {
    let Ok(me) = fs::metadata("/proc/self").map(|m| m.uid()) else {
        return Vec::new();
    };
    fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.metadata().is_ok_and(|m| m.uid() == me))
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            let program = fs::read_link(entry.path().join("exe")).ok()?;
            // What the system adds when the former version is gone.
            let program = match program.to_str().and_then(|p| p.strip_suffix(" (deleted)")) {
                Some(path) => PathBuf::from(path),
                None => program,
            };
            Some((pid, program))
        })
        .collect()
}

/// What `ps` prints: a number and a path on each line.
fn listed(text: &str) -> Vec<(u32, PathBuf)> {
    text.lines()
        .filter_map(|line| {
            let (pid, program) = line.trim().split_once(' ')?;
            Some((pid.parse().ok()?, PathBuf::from(program.trim())))
        })
        .collect()
}

fn last_lines(path: &Path) -> String {
    let read = || -> io::Result<Vec<u8>> {
        let mut file = fs::File::open(path)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(4096)))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let text = String::from_utf8_lossy(&read().unwrap_or_default()).into_owned();
    let lines: Vec<&str> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(LINES)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processes_are_read_as_ps_prints_them() {
        assert_eq!(
            listed("  812 /opt/homebrew/bin/gpg-agent\n 9 /Applications/A B.app/x\n\nPID\n"),
            [
                (812, PathBuf::from("/opt/homebrew/bin/gpg-agent")),
                (9, PathBuf::from("/Applications/A B.app/x"))
            ]
        );
        if cfg!(target_os = "linux") {
            let me = std::process::id();
            let own = std::env::current_exe().unwrap();
            assert!(processes().contains(&(me, own)));
        }
    }
}
