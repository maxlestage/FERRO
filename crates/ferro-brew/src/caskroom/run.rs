//! The programs casks need, almost all of macOS (`hdiutil`, `ditto`, `launchctl`…). They
//! are run through one door, so that what is asked of a Mac is tested without one.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::fs::start;

/// A program to run.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Call {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub input: Vec<u8>,
    pub env: Vec<(String, String)>,
    /// As the administrator, with `sudo`, which may ask for the password.
    pub root: bool,
    /// Without the user's environment, where secrets may be.
    pub clean: bool,
    /// How long it may take.
    pub limit: Option<Duration>,
    /// Where it is run; where FERRO is, otherwise.
    pub directory: Option<PathBuf>,
    /// The file it reads, when it is not `input`.
    pub reads: Option<PathBuf>,
}

impl Call {
    pub fn new(program: impl Into<PathBuf>) -> Call {
        Call {
            program: program.into(),
            ..Call::default()
        }
    }

    #[must_use]
    pub fn args(mut self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Call {
        let args = args.into_iter().map(|a| a.as_ref().to_os_string());
        self.args.extend(args);
        self
    }

    #[must_use]
    pub fn input(mut self, input: impl Into<Vec<u8>>) -> Call {
        self.input = input.into();
        self
    }

    #[must_use]
    pub fn root(mut self, root: bool) -> Call {
        self.root = root;
        self
    }

    #[must_use]
    pub fn within(mut self, limit: Duration) -> Call {
        self.limit = Some(limit);
        self
    }

    /// The command and all it is given, as the user can type it.
    pub fn typed(&self) -> String {
        let mut command = self.shown();
        if !self.env.is_empty() {
            let set = self.env.iter();
            let set: Vec<String> = set.map(|(n, v)| format!("{n}={}", word(v))).collect();
            let set = set.join(" ");
            command = match command.strip_prefix("sudo ").filter(|_| self.root) {
                Some(rest) => format!("sudo /usr/bin/env {set} {rest}"),
                None => format!("{set} {command}"),
            };
        }
        if let Some(file) = &self.reads {
            command = format!("{command} < {}", word(&file.to_string_lossy()));
        }
        if let Some(directory) = &self.directory {
            let directory = word(&directory.to_string_lossy());
            command = format!("cd {directory} && {command}");
        }
        if self.input.is_empty() {
            return command;
        }
        let text = |bytes: &[u8]| word(&String::from_utf8_lossy(bytes));
        // The paths it reads, or an answer.
        match self.input.strip_suffix(b"\0") {
            Some(paths) => {
                let paths: Vec<String> = paths.split(|byte| *byte == 0).map(text).collect();
                format!("printf '%s\\0' {} | {command}", paths.join(" "))
            }
            None => format!("printf %s {} | {command}", text(&self.input)),
        }
    }

    /// As the user would type it.
    pub fn shown(&self) -> String {
        let mut words = Vec::new();
        if self.root {
            words.push("sudo".to_owned());
        }
        words.push(word(&self.program.to_string_lossy()));
        words.extend(self.args.iter().map(|a| word(&a.to_string_lossy())));
        words.join(" ")
    }
}

/// Whether a terminal obeys a character, shows what follows in another order, or shows
/// nothing, or a space, for it: what is read would not be what is there.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || (c.is_whitespace() && c != ' ')
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

/// A text of a catalog or of a file, for a terminal: what [`is_hidden`] in it can be read.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match is_hidden(c) {
            true => out.extend(c.escape_unicode()),
            false => out.push(c),
        }
    }
    out
}

/// A word as it is shown to the user, who can type it: a shell reads it as `text`, and
/// everything in it can be read. All that is shown of a command goes through here.
pub(crate) fn word(text: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_./=:+@%,".contains(&b);
    if !text.is_empty() && text.bytes().all(plain) {
        return text.to_owned();
    }
    if !text.contains(is_hidden) {
        return format!("'{}'", text.replace('\'', "'\\''"));
    }
    let mut out = "$'".to_owned();
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\'' | '\\' => out.extend(['\\', c]),
            c if !is_hidden(c) => out.push(c),
            c if c.is_ascii() => out.push_str(&format!("\\x{:02x}", u32::from(c))),
            c if u32::from(c) < 0x1_0000 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push_str(&format!("\\U{:08x}", u32::from(c))),
        }
    }
    out.push('\'');
    out
}

/// A word that a shell reads as `text`, as Ruby's `shellescape` writes it: in the files that
/// Homebrew writes too.
pub(super) fn quoted(text: &str) -> String {
    if text.is_empty() {
        return "''".to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push_str("'\n'"),
            c if c.is_ascii_alphanumeric() || "_-.,:+/@~".contains(c) => out.push(c),
            c if c.is_ascii() => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

/// What a program answered.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Answer {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Answer {
    /// Why it failed, in a line.
    pub(super) fn problem(&self) -> String {
        let line = |text: &str| {
            text.lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(str::to_owned)
        };
        line(&self.stderr)
            .or_else(|| line(&self.stdout))
            .unwrap_or_else(|| "it failed without saying why".to_owned())
    }
}

/// What runs programs.
pub trait Runner: std::fmt::Debug {
    /// An error is a program that could not be started; one that fails is an answer.
    fn run(&self, call: &Call) -> io::Result<Answer>;

    /// What time it is.
    fn now(&self) -> Instant {
        Instant::now()
    }

    /// Lets time pass, for a program to end.
    fn wait(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// The programs of this machine.
#[derive(Clone, Copy, Debug, Default)]
pub struct System;

impl Runner for System {
    fn run(&self, call: &Call) -> io::Result<Answer> {
        let (status, answer) = run_once(call)?;
        // Not `sudo`: Ctrl+C may be the answer to its question.
        if !call.root && ferro_platform::is_interrupted(status) {
            return run_once(call).map(|(_, answer)| answer);
        }
        Ok(answer)
    }
}

/// What starts a program, but for what it reads and writes.
pub(super) fn command(call: &Call) -> Command {
    let mut command = if call.root {
        let mut command = Command::new("/usr/bin/sudo");
        command.arg("--");
        if !call.env.is_empty() {
            // `sudo` does not let the environment through, and has variables of its own,
            // which are not for a catalog to give.
            command.arg("/usr/bin/env");
            command.args(
                call.env
                    .iter()
                    .map(|(name, value)| format!("{name}={value}")),
            );
        }
        command.arg(&call.program);
        command
    } else {
        Command::new(&call.program)
    };
    if call.clean {
        command.env_clear();
    }
    command.args(&call.args);
    if let Some(directory) = &call.directory {
        command.current_dir(directory);
    }
    if !call.root {
        command.envs(call.env.iter().map(|(name, value)| (name, value)));
    }
    command
}

fn run_once(call: &Call) -> io::Result<(ExitStatus, Answer)> {
    let mut command = command(call);
    // Files, not pipes: a program left running in the background would hold a pipe
    // open, and be waited for.
    let (mut out, mut err) = (scratch()?, scratch()?);
    command.stdout(out.try_clone()?).stderr(err.try_clone()?);
    if let Some(file) = &call.reads {
        command.stdin(fs::File::open(file)?);
    } else if call.input.is_empty() {
        command.stdin(Stdio::null());
    } else {
        let mut input = scratch()?;
        input.write_all(&call.input)?;
        input.rewind()?;
        command.stdin(input);
    }
    let mut child = start(|| command.spawn())?;
    let begun = Instant::now();
    let status = loop {
        let Some(limit) = call.limit else {
            break child.wait()?;
        };
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if begun.elapsed() > limit {
            child.kill()?;
            child.wait()?;
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("it did not end within {} seconds", limit.as_secs()),
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let answer = Answer {
        success: status.success(),
        stdout: content(&mut out)?,
        stderr: content(&mut err)?,
    };
    Ok((status, answer))
}

/// A file without a name, which goes away with the last program that has it open.
fn scratch() -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("ferro-run-{}-{next}", std::process::id()));
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path);
        match file {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            file => {
                let file = file?;
                fs::remove_file(&path)?;
                return Ok(file);
            }
        }
    }
}

fn content(file: &mut fs::File) -> io::Result<String> {
    file.rewind()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Finds a program in some directories.
pub(super) fn find(name: &str, directories: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    directories
        .into_iter()
        .map(|dir| dir.join(name))
        .find(|path| crate::fs::is_executable(path))
}

/// The directories where the system has its programs.
pub(super) fn system_path() -> impl Iterator<Item = PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"]
        .iter()
        .map(|dir| Path::new(dir).to_path_buf())
}
