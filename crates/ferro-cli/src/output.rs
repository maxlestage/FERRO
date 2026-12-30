//! What the user sees: plain lines, with colors on a terminal, or JSON.

use std::cell::{Cell, RefCell};
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ferro_config::Color;
use ferro_core::{
    Attestation, Autoremove, BrewDone, CacheEntry, Check, Cleanup, Error, Info, LastRelease, Left,
    Official, Outdated, Plan, Progress, ReleasedList, RetiredState, Rollback, RollbackAction,
    SearchResult, SignatureStatus, Status, Step, Stop, TapInfo, TapProjects, TapUpdate, Unfollowed,
    Verified, WithdrawnPackage,
};
use ferro_model::{InstalledPackage, TransactionRecord, TransactionStatus, format_timestamp};
use ferro_security::printable_lines;
use serde_json::{Value, json};

use crate::brew::as_brew;
use crate::brewsay;
use crate::interrupt::{self, Interrupt};

const ORANGE: &str = "\x1b[1;38;5;208m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const RED: &str = "\x1b[1;31m";
const DIM: &str = "\x1b[2m";
const BOLD: &str = "\x1b[1m";
const RESET: &str = "\x1b[0m";

/// Whether the standard output is that of another program, which runs next.
static ASIDE: AtomicBool = AtomicBool::new(false);

/// What is said from now on goes to standard error.
pub fn aside() {
    ASIDE.store(true, Ordering::Relaxed);
}

/// Whether what is said is read by a person, as it goes.
fn on_a_terminal() -> bool {
    match ASIDE.load(Ordering::Relaxed) {
        true => std::io::stderr().is_terminal(),
        false => std::io::stdout().is_terminal(),
    }
}

/// Writes on the standard output, in the place of the line that is written again and again.
pub fn say(text: &str) {
    let mut line = line();
    line.erase();
    put(text);
}

/// Whoever reads the standard output may stop before the end (`| head`, `| grep -q`): the
/// work goes on, and that is not an error.
fn put(text: &str) {
    let written = match ASIDE.load(Ordering::Relaxed) {
        true => std::io::stderr().write_all(text.as_bytes()),
        false => {
            let mut out = std::io::stdout().lock();
            out.write_all(text.as_bytes()).and_then(|()| out.flush())
        }
    };
    if let Err(error) = written
        && error.kind() != std::io::ErrorKind::BrokenPipe
    {
        eprintln!("error: the result cannot be written: {error}");
    }
}

/// A line on the terminal that is written again and again.
#[derive(Default, Debug)]
struct Line {
    width: usize,
    since: Option<Instant>,
}

/// The one of the downloads. Warnings come from their threads: nothing is written on the
/// terminal without it.
static LINE: Mutex<Line> = Mutex::new(Line {
    width: 0,
    since: None,
});

fn line() -> MutexGuard<'static, Line> {
    LINE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Standard error, where a warning takes the place of the line of the downloads.
#[derive(Debug)]
pub struct Warnings;

impl Write for Warnings {
    fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
        let mut line = line();
        line.erase();
        std::io::stderr().write(text)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stderr().flush()
    }
}

impl Line {
    /// Writes it over the last one, at most ten times a second.
    fn write(&mut self, text: &str) {
        let lately = Duration::from_millis(100);
        if self.since.is_some_and(|since| since.elapsed() < lately) {
            return;
        }
        self.show(text);
        self.since = Some(Instant::now());
    }

    fn show(&mut self, text: &str) {
        let width = text.chars().count();
        // Without escape codes: with NO_COLOR, there are none.
        let rest = " ".repeat(self.width.saturating_sub(width));
        put(&format!("\r{text}{rest}"));
        self.width = width;
    }

    /// Leaves its place to another line.
    fn erase(&mut self) {
        if self.width > 0 {
            put(&format!("\r{}\r", " ".repeat(self.width)));
        }
        *self = Line::default();
    }
}

/// What several downloads have received, in at most `width` columns.
fn received(downloads: &[(String, u64, Option<u64>)], width: usize) -> String {
    let mut line = String::from(" ");
    for (at, (name, received, total)) in downloads.iter().enumerate() {
        let part = match total.filter(|total| *total > 0) {
            Some(total) => format!(" {name} {}%", received.min(&total) * 100 / total),
            None => format!(" {name} {:.1} MB", *received as f64 / 1_048_576.0),
        };
        let left = downloads.len() - at;
        let more = format!(" and {left} more");
        // Room is kept to say that there are others.
        let after = if left > 1 { more.len() } else { 0 };
        if line.chars().count() + part.chars().count() + 1 + after > width {
            if line.len() + more.len() <= width {
                line.push_str(&more);
            }
            return line;
        }
        line.push_str(&part);
        if left > 1 {
            line.push(',');
        }
    }
    line
}

/// What the environment is made to be.
#[derive(Clone, Copy)]
pub enum Whose {
    Bundle,
    /// `changed`: some packages of Homebrew did; `left`: not all of them are as it says.
    Snapshot {
        changed: bool,
        left: bool,
    },
}

#[derive(Debug)]
pub struct Output {
    pub quiet: bool,
    pub json: bool,
    color: bool,
    /// The package whose download is being reported, and the last tenth shown.
    downloading: Option<(String, u64)>,
    /// Packages whose artifact was downloaded ahead: their installation does not say
    /// again that it comes from the cache.
    prefetched: Vec<String>,
    /// What several downloads have received, and of how much.
    receiving: Vec<(String, u64, Option<u64>)>,
    stop: Stop,
    /// The JSON of a command made of several parts, kept to be printed as one.
    parts: Option<RefCell<Vec<Value>>>,
    interrupt: Interrupt,
    /// What was installed, what was not when it was asked to stop, and what comes after:
    /// said when it did.
    done: Vec<String>,
    not_done: Vec<String>,
    next: Vec<String>,
    last: Vec<String>,
    /// The applications being installed, under the name of `brew`.
    casks: Vec<Coming>,
    /// What Homebrew puts before what it installed.
    badge: String,
    /// What to do about the error that ends the command: said after it.
    advice: RefCell<Option<String>>,
    /// Something is there without all that comes after its files.
    unfinished: Cell<bool>,
}

/// An application that is being installed, as `brew` says it.
#[derive(Debug, Clone)]
pub struct Coming {
    pub token: String,
    pub version: String,
    /// It takes the place of an older one.
    pub newer: bool,
}

fn joined(own: Value, homebrew: Value) -> Value {
    match (own, homebrew) {
        (Value::Array(mut own), Value::Array(more)) => {
            own.extend(more);
            Value::Array(own)
        }
        (Value::Array(mut own), more) => {
            own.push(more);
            Value::Array(own)
        }
        (Value::Object(mut own), more) => {
            own.insert("homebrew".to_owned(), more);
            Value::Object(own)
        }
        (_, more) => more,
    }
}

/// Prints a line. Nobody may be there to read it (`| head`): what is being done, an
/// installation for instance, goes on all the same.
macro_rules! say {
    ($($text:tt)*) => {{
        say(&(format!($($text)*) + "\n"));
    }};
}

/// The same on standard error.
macro_rules! complain {
    ($($text:tt)*) => {{
        let _ = Warnings.write_all((format!($($text)*) + "\n").as_bytes());
    }};
}

impl Output {
    pub fn new(quiet: bool, json: bool) -> Self {
        let interrupt = Interrupt::default();
        Output {
            quiet,
            json,
            color: colors_wanted(Color::Auto, None),
            downloading: None,
            prefetched: Vec::new(),
            receiving: Vec::new(),
            stop: interrupt.stop(),
            parts: None,
            interrupt,
            done: Vec::new(),
            not_done: Vec::new(),
            next: Vec::new(),
            last: Vec::new(),
            advice: RefCell::default(),
            unfinished: Cell::default(),
            casks: Vec::new(),
            badge: String::new(),
        }
    }

    /// The applications that come now: `brew` says more of them than of packages.
    pub fn coming(&mut self, casks: Vec<Coming>) {
        self.casks = casks;
    }

    /// What `brew` says of an application that is installed, or upgraded.
    pub fn cask_done(&self, token: &str, newer: bool) {
        let what = if newer { "upgraded" } else { "installed" };
        self.note(&format!("{}{token} was successfully {what}!", self.badge));
    }

    /// What `brew` says of a step: programs that call it follow an installation by these lines.
    fn step_of_brew(&self, package: &str, step: Step) -> Option<String> {
        let cask = self.casks.iter().find(|cask| cask.token == package);
        Some(match (step, cask) {
            (Step::Download, _) => format!("==> Downloading {package}"),
            (Step::Cached, _) => format!("Already downloaded: {package}"),
            (Step::Install, Some(cask)) if cask.newer => format!("==> Upgrading {package}"),
            (Step::Install, Some(_)) => format!("==> Installing Cask {package}"),
            (Step::Install, None) => format!("==> Pouring {package}"),
            (Step::Verify | Step::Extract | Step::Build, _) => return None,
        })
    }

    /// What asks the engine to stop: the first Ctrl+C of [`stoppable`](Self::stoppable).
    pub fn stop(&self) -> Stop {
        self.stop.clone()
    }

    /// Runs an installation that Ctrl+C asks to stop, of the packages `names`, in their
    /// order.
    pub fn stoppable<T>(
        &mut self,
        mut names: Vec<String>,
        work: impl FnOnce(&mut Output) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut interrupt = std::mem::take(&mut self.interrupt);
        let json = self.json;
        let tell = || {
            // Standard error only has the error, as JSON.
            if !json {
                interrupt::tell();
            }
        };
        let result = interrupt.during(tell, || work(self));
        self.interrupt = interrupt;
        match &result {
            Ok(_) => self.done.append(&mut names),
            Err(Error::Stopped { done, .. }) => {
                self.not_done = names.split_off((*done).min(names.len()));
                self.done.append(&mut names);
            }
            Err(_) => {}
        }
        result
    }

    /// Says where the downloads are, on a terminal only.
    fn show_receiving(&mut self) {
        let silent = self.quiet || self.json || self.receiving.is_empty();
        // Once asked to stop, the line is the one that says so.
        if silent || self.stop.asked() || !on_a_terminal() {
            return;
        }
        // One column less: some terminals go to the next line when the last is written.
        let width = ferro_platform::columns().unwrap_or(80).min(80) - 1;
        line().write(&received(&self.receiving, width));
    }

    /// What the command does after what it is about to do.
    pub fn then(&mut self, next: Vec<String>) {
        self.next = next;
    }

    /// What the command does once everything is installed.
    pub fn last(&mut self, last: Vec<String>) {
        self.last = last;
    }

    /// Goes on with what comes after, unless it was asked to stop.
    pub fn go_on(&mut self) -> Result<(), Error> {
        let of = self.next.len() + self.last.len();
        if self.interrupt.is_asked() && of > 0 {
            return Err(Error::Stopped { done: 0, of });
        }
        self.next.clear();
        Ok(())
    }

    /// Says what was done, and what was not, by a command that was asked to stop.
    pub fn stopped(&self) {
        let left: Vec<&str> = self
            .not_done
            .iter()
            .chain(&self.next)
            .chain(&self.last)
            .map(|name| &**name)
            .collect();
        if self.json {
            let error = "stopped, as asked";
            let said = json!({ "error": error, "causes": [], "done": self.done, "not_done": left });
            complain!("{said}");
            return;
        }
        let done = match self.done.as_slice() {
            [] => "nothing".to_owned(),
            done => done.join(", "),
        };
        complain!("{}", self.paint(BOLD, "Stopped, as asked."));
        complain!("  done:     {done}");
        complain!("  not done: {}", left.join(", "));
    }

    /// Keeps the JSON printed from now on, until [`Output::join`].
    pub fn split(&mut self) {
        self.parts = Some(RefCell::default());
    }

    /// Prints as one answer what FERRO's own packages gave and what Homebrew's did:
    /// one list, or the second under `homebrew` in the first.
    pub fn join(&mut self) {
        let parts = self.parts.take().map(RefCell::into_inner);
        let Some(whole) = parts.unwrap_or_default().into_iter().reduce(joined) else {
            return;
        };
        self.json(&whole);
    }

    pub fn configure(&mut self, ferro: &ferro_core::Ferro) {
        let told = ferro.brew_settings();
        let homebrew = match () {
            () if told.is_set("NO_COLOR") => Some(false),
            // In a pipe too: only for those who call `brew`.
            () if as_brew() && told.is_set("COLOR") => Some(true),
            () => None,
        };
        self.color = colors_wanted(ferro.config().ui.color, homebrew);
        self.badge = match told.is_set("NO_EMOJI") {
            true => String::new(),
            false => format!("{}  ", told.get("INSTALL_BADGE").unwrap_or("🍺")),
        };
    }

    /// Whether the user wants colors, and the terminal has them.
    pub fn colors(&self) -> bool {
        self.color
    }

    fn paint(&self, style: &str, text: &str) -> String {
        if self.color {
            format!("{style}{text}{RESET}")
        } else {
            text.to_owned()
        }
    }

    /// A line of the result: shown unless JSON was asked for.
    pub fn line(&self, text: &str) {
        if !self.json {
            say!("{text}");
        }
    }

    /// The same, only with `--json`.
    pub fn json_only(&self, value: &impl serde::Serialize) {
        if self.json {
            self.json(value);
        }
    }

    /// A line about what is going on: left out with `--quiet` and `--json`.
    pub fn note(&self, text: &str) {
        if !self.quiet && !self.json {
            say!("{text}");
        }
    }

    /// Something to know, on standard error.
    pub fn warning(&self, text: &str) {
        if !self.json {
            let word = if as_brew() { "Warning:" } else { "warning:" };
            complain!("{} {text}", self.paint(YELLOW, word));
        }
    }

    /// Packages whose files are there without all that comes after: the command says so again at
    /// its end, by its code.
    pub fn unfinished<'a>(&self, packages: impl Iterator<Item = &'a BrewDone>) {
        for package in packages {
            self.unfinished.set(true);
            self.warning(&format!(
                "{} is installed, but what comes after its installation failed",
                package.name
            ));
        }
    }

    pub fn is_unfinished(&self) -> bool {
        self.unfinished.get()
    }

    /// A hint for a person, on standard error: the output stays usable by a script.
    pub fn hint(&self, text: &str) {
        if !self.quiet && !self.json {
            complain!("{text}");
        }
    }

    pub fn json(&self, value: &impl serde::Serialize) {
        if let Some(parts) = &self.parts {
            parts.borrow_mut().extend(serde_json::to_value(value));
            return;
        }
        match serde_json::to_string_pretty(value) {
            Ok(text) => say!("{text}"),
            Err(error) => complain!("error: {error}"),
        }
    }

    /// An error with its causes, on standard error.
    pub fn error(&self, error: &dyn std::error::Error) {
        // Programs that call `brew` show it to a person.
        if self.json && !crate::brew::as_brew() {
            let mut causes = Vec::new();
            let mut source = error.source();
            while let Some(cause) = source {
                causes.push(cause.to_string());
                source = cause.source();
            }
            complain!(
                "{}",
                json!({ "error": error.to_string(), "causes": causes })
            );
            return;
        }
        let word = if as_brew() { "Error:" } else { "error:" };
        // It may quote what others wrote: nothing of it is for the terminal to obey.
        let shown = |error: &dyn std::error::Error| printable_lines(&error.to_string());
        complain!("{} {}", self.paint(RED, word), shown(error));
        let mut source = error.source();
        while let Some(cause) = source {
            complain!("  {} {}", self.paint(DIM, "caused by:"), shown(cause));
            source = cause.source();
        }
        if let Some(advice) = self.advice.take() {
            self.hint(&advice);
        }
    }

    /// What to do about the error that is coming: said once it is.
    pub fn advise(&self, text: &str) {
        self.advice.replace(Some(text.to_owned()));
    }

    pub fn banner(&self) {
        self.note(&self.paint(ORANGE, "FERRO"));
    }

    pub fn step(&self, text: &str) {
        self.note(&self.paint(DIM, text));
    }

    /// `✓ name   detail`.
    pub fn done(&self, name: &str, detail: &str) {
        self.note(&format!("{} {name:<12} {detail}", self.paint(GREEN, "✓")));
    }

    /// `! what is to be looked at`, in a report.
    pub fn attention(&self, text: &str) {
        self.line(&format!("{} {text}", self.paint(YELLOW, "!")));
    }

    /// `· what is not known`, in a report.
    pub fn unknown(&self, text: &str) {
        self.line(&format!("{} {text}", self.paint(DIM, "·")));
    }

    /// `✓ what holds`, in a report.
    pub fn passed(&self, text: &str) {
        self.line(&format!("{} {text}", self.paint(GREEN, "✓")));
    }

    /// `✗ what went wrong`, on the standard output (a report, not an error of FERRO).
    pub fn failed(&self, text: &str) {
        self.line(&format!("{} {text}", self.paint(RED, "✗")));
    }

    pub fn summary(&self, count: usize, verb: &str) {
        let noun = if count == 1 { "package" } else { "packages" };
        self.note(&self.paint(BOLD, &format!("{count} {noun} {verb}.")));
    }

    /// A dependency the user asks for: it stays, whatever needs it.
    pub fn now_asked(&self, name: &str) {
        self.note(&format!(
            "  {name} was there as a dependency: it now counts as asked for"
        ));
    }

    /// What an installation will do.
    pub fn plan(&self, plan: &Plan, dry_run: bool) {
        for (name, version) in &plan.already_installed {
            self.note(&format!("  {name} {version} is already installed"));
        }
        for name in &plan.now_asked {
            self.note(&format!(
                "  {name} is there as a dependency: it will count as asked for"
            ));
        }
        for (name, version) in &plan.held {
            self.note(&format!("  {name} is pinned at {version}: left alone"));
        }
        crate::withdrawn::warn(self, &plan.withdrawn);
        for note in &plan.notes {
            self.warning(note);
        }
        for step in &plan.steps {
            let package = &step.formula.package;
            let mut line = format!("  {} {} ({})", package.name, package.version, step.registry);
            if !step.explicit {
                line.push_str(", dependency");
            }
            if let Some(old) = &step.replaces {
                line.push_str(&format!(", replaces {old}"));
            }
            if step.build {
                line.push_str(", built from source");
            }
            self.note(&line);
            for text in step.formula.added_texts() {
                self.note(&format!("    adds {text}, written by the formula"));
            }
        }
        if !plan.missing_dependencies.is_empty() && !self.json {
            // Never silent: the packages will be installed without what they need.
            complain!(
                "{} installed without these dependencies, which are missing: {} (`ferro install {}`)",
                self.paint(YELLOW, "warning:"),
                plan.missing_dependencies.join(", "),
                plan.missing_dependencies.join(" ")
            );
        }
        if dry_run {
            let count = plan.steps.len();
            self.note(&self.paint(
                BOLD,
                &format!(
                    "Dry run: {count} package{} would be {}, nothing was changed.",
                    if count == 1 { "" } else { "s" },
                    if plan.upgrade {
                        "upgraded or installed"
                    } else {
                        "installed"
                    }
                ),
            ));
        }
    }

    /// What builds from source will run: shown before anything runs.
    pub fn build_notice(&self, builds: &[(String, String, Vec<String>)], isolation: Option<&str>) {
        if self.json {
            return;
        }
        match isolation {
            Some(isolation) => complain!(
                "{} these packages are built from source. Their build runs these commands, isolated with {isolation}: no network (but to fetch Cargo dependencies), writes only in its build directory, reads only the system and its toolchains (nothing of your home directory):",
                self.paint(YELLOW, "note:")
            ),
            None => complain!(
                "{} these packages are built from source. Their build runs these commands with your rights, without a sandbox:",
                self.paint(YELLOW, "warning:")
            ),
        }
        for (name, version, steps) in builds {
            complain!("  {name} {version}:");
            for step in steps {
                let step = ferro_security::printable_lines(step);
                complain!("    $ {}", step.replace('\n', "\n      "));
            }
        }
    }

    /// Whether there is a terminal to ask questions on.
    pub fn can_ask(&self) -> bool {
        !self.json && std::io::stdin().is_terminal()
    }

    /// A yes/no question on the terminal; `false` when there is no terminal to ask.
    pub fn ask(&self, question: &str) -> bool {
        use std::io::BufRead;
        if !self.can_ask() {
            return false;
        }
        eprint!("{question} [y/N] ");
        let _ = std::io::stderr().flush();
        let mut answer = String::new();
        if std::io::stdin().lock().read_line(&mut answer).is_err() {
            return false;
        }
        matches!(
            answer.trim().to_lowercase().as_str(),
            "y" | "yes" | "o" | "oui" | "s" | "si" | "sí"
        )
    }

    /// Whether a change is accepted: by `yes`, or by the answer to `question`. When it is not,
    /// it is said on standard error, where a script that has nobody to ask finds why.
    pub fn agreed(&self, yes: bool, question: &str) -> bool {
        let agreed = yes || self.ask(question);
        if !agreed {
            complain!("Nothing was changed (`--yes` accepts).");
        }
        agreed
    }

    /// `over`: some of Homebrew's get nothing newer any more, which is told after.
    pub fn upgraded(&self, upgraded: &[InstalledPackage], plan: &Plan, over: bool) {
        for package in upgraded {
            let step = plan
                .steps
                .iter()
                .find(|s| s.formula.package.name == package.name);
            let detail = match step.and_then(|s| s.replaces.as_deref()) {
                Some(old) => format!("{old} → {}", package.version),
                None => format!("{} installed", package.version),
            };
            self.done(&package.name, &detail);
        }
        if upgraded.is_empty() {
            // What is left out was told just before.
            self.note(match plan.notes.is_empty() && !over {
                true => up_to_date(&plan.withdrawn, &plan.unfollowed),
                false => NOTHING_NEWER,
            });
        } else {
            self.summary(upgraded.len(), "upgraded");
        }
    }

    pub fn search(&self, results: &[SearchResult]) {
        for result in results {
            let package = &result.found.formula.package;
            let mut line = format!(
                "{:<14} {:<10} {}",
                package.name, package.version, package.description
            );
            if result.found.registry != "official" {
                line.push_str(&format!("  [{}]", result.found.registry));
            }
            if let Some(retired) = &result.retired {
                line.push_str(match retired.state {
                    RetiredState::Archived => "  (its project is archived)",
                    _ => "  (its project is not found any more)",
                });
            }
            if let Some(version) = &result.installed {
                line.push_str(&format!(
                    "  {}",
                    self.paint(GREEN, &format!("(installed {version})"))
                ));
            }
            self.line(&line);
        }
        if results.is_empty() {
            self.hint("No package matches.");
        }
    }

    /// The packages that get no newer version any more.
    pub fn unfollowed(&self, unfollowed: &[Unfollowed]) {
        for line in Unfollowed::lines(unfollowed) {
            self.warning(&line);
        }
    }

    pub fn outdated(&self, outdated: &[Outdated]) {
        for package in outdated {
            let mut line = format!(
                "{:<14} {} → {}",
                package.name, package.installed, package.available
            );
            if package.major {
                line.push_str(&format!("  {}", self.paint(YELLOW, "(major)")));
            }
            if let Some(pinned) = &package.pinned {
                line.push_str(&format!("  (pinned at {pinned})"));
            }
            if package.withdrawn.is_some() {
                line.push_str(&format!("  {}", self.paint(YELLOW, "(withdrawn)")));
            }
            self.line(&line);
        }
    }

    pub fn pins(&self, pins: &[(String, String, i64)]) {
        for (name, version, at) in pins {
            self.line(&format!(
                "{name:<14} {version:<10} since {}",
                format_timestamp(*at)
            ));
        }
        if pins.is_empty() {
            self.hint("No package is pinned.");
        }
    }

    pub fn autoremoved(&self, done: &Autoremove, dry_run: bool) {
        let removed = &done.removed;
        for package in removed {
            if dry_run {
                self.line(&format!("  {} {}", package.name, package.version));
            } else {
                self.done(&package.name, &format!("{} removed", package.version));
            }
        }
        self.left(&done.left);
        match (removed.len(), dry_run) {
            (0, _) if !done.left.is_empty() => self.note("No package can be removed."),
            (0, _) => self.note("No unused dependency."),
            (n, true) => self.note(&format!(
                "Dry run: {n} package(s) would be removed, nothing was changed."
            )),
            (n, false) => self.summary(n, "removed"),
        }
    }

    /// The dependencies nothing needs any more that stay.
    pub fn left(&self, left: &[Left]) {
        for package in left {
            let Left { name, version, .. } = package;
            self.line(&format!("  {name} {version} stays: {}", package.reason));
        }
    }

    pub fn cleanup(&self, report: &Cleanup, dry_run: bool) {
        let verb = if dry_run {
            "would be removed"
        } else {
            "removed"
        };
        let rows = [
            (report.leftovers, "leftover(s) of interrupted operations"),
            (report.partial_downloads, "unfinished download(s)"),
            (report.cache_files, "cached artifact(s)"),
        ];
        for (count, what) in rows {
            if count > 0 {
                self.line(&format!("  {count} {what} {verb}"));
            }
        }
        if report.interrupted > 0 {
            self.line(&format!(
                "  {} interrupted operation(s) {} in the history",
                report.interrupted,
                if dry_run { "would be closed" } else { "closed" }
            ));
        }
        if report.waiting > 0 {
            self.line(&format!(
                "  {} interrupted operation(s) not put right yet: the next command tries again",
                report.waiting
            ));
        }
        if report == &Cleanup::default() {
            self.note("Nothing to clean up.");
        } else {
            self.note(&self.paint(
                BOLD,
                &format!(
                    "{} {}.",
                    size(report.bytes),
                    if dry_run { "would be freed" } else { "freed" }
                ),
            ));
        }
    }

    pub fn cache_info(&self, files: u64, bytes: u64, path: &std::path::Path, enabled: bool) {
        self.line(&format!("{files} artifact(s), {}", size(bytes)));
        self.line(&format!("in {}", path.display()));
        if !enabled {
            self.line("The cache is disabled (`ferro config set cache.enabled true`).");
        }
    }

    pub fn cloned(&self, files: u64, bytes: u64) {
        if files > 0 {
            self.line(&format!(
                "{files} file(s) of the installed packages, {}, were cloned when they were \
                 installed: already on the disk, they took no more room.",
                size(bytes)
            ));
        }
    }

    pub fn cache_list(&self, entries: &[CacheEntry]) {
        for entry in entries {
            let owner = entry.package.as_deref().unwrap_or("unused");
            self.line(&format!(
                "{}  {:>9}  {owner}",
                &entry.sha256[..16],
                size(entry.bytes)
            ));
        }
        if entries.is_empty() {
            self.hint("The cache is empty.");
        }
    }

    pub fn taps(&self, taps: &[TapInfo]) {
        for info in taps {
            self.line(&format!(
                "{:<14} {:<9} {:>3} formula(s)  {}{}",
                info.tap.name,
                info.tap.kind.as_str(),
                info.formulas,
                info.tap.source,
                match &info.signature {
                    Some(SignatureStatus::Valid(_)) => "  (signed)".to_owned(),
                    Some(SignatureStatus::Invalid { .. }) => {
                        format!("  {}", self.paint(RED, "(signature invalid)"))
                    }
                    None => String::new(),
                }
            ));
        }
    }

    pub fn tap_added(&self, info: &TapInfo) {
        let signed = match &info.signature {
            Some(SignatureStatus::Valid(verified)) => {
                format!(
                    ", signed (version {}, valid until {})",
                    verified.version, verified.expires
                )
            }
            _ => String::new(),
        };
        self.done(
            &info.tap.name,
            &format!("added, {} formula(s){signed}", info.formulas),
        );
        for warning in &info.warnings {
            complain!(
                "{} {}",
                self.paint(YELLOW, "warning:"),
                warning.replace('\n', " ")
            );
        }
        for adds in &info.adds {
            complain!("{} {}", self.paint(YELLOW, "note:"), added(adds));
        }
        if !info.adds.is_empty() {
            self.hint(&format!(
                "These files are not their vendors': `ferro tap policy {} --provenance declared` refuses these packages.",
                info.tap.name
            ));
        }
        if carries(info) {
            self.hint(&format!(
                "It carries a policy, which does nothing here unless it is followed: `ferro policy follow {}`.",
                info.tap.name
            ));
        }
    }

    pub fn tap_info(&self, info: &TapInfo) {
        let tap = &info.tap;
        self.line(&self.paint(BOLD, &tap.name));
        let row = |label: &str, value: String| self.line(&format!("{label:<14} {value}"));
        row("Kind:", tap.kind.as_str().to_owned());
        row("Source:", tap.source.clone());
        row("Formulas:", info.formulas.to_string());
        if let Some(official) = &info.official {
            if let (Some(created), Some(expires)) = (&official.created, &official.expires) {
                row(
                    "Published:",
                    format!("{created} (for new downloads until {expires})"),
                );
            }
            let refreshed = match official.refreshed {
                true => "by `ferro update`",
                false => {
                    "with ferro itself (`ferro config set registry.official published`: by `ferro update`)"
                }
            };
            row("Refreshed:", refreshed.to_owned());
            for formula in &official.unreadable {
                let used = match &formula.used {
                    Some(version) => format!("{version} is used"),
                    None => "not available".to_owned(),
                };
                row("Needs newer:", format!("{} ({used})", formula.package));
            }
        }
        for adds in &info.adds {
            row("Adds:", added(adds));
        }
        if carries(info) {
            row(
                "Carries:",
                format!(
                    "a policy, for those who follow it (`ferro policy follow {}`)",
                    tap.name
                ),
            );
        }
        if tap.kind != ferro_model::TapKind::Embedded {
            row(
                "Policy:",
                format!(
                    "builds {}, artifacts from {}{}",
                    if tap.allow_builds {
                        "allowed"
                    } else {
                        "denied"
                    },
                    tap.hosts
                        .as_ref()
                        .map_or("any HTTPS host".to_owned(), |h| h.join(", ")),
                    if tap.declared_origin {
                        ", their declared repository only"
                    } else {
                        ""
                    }
                ),
            );
        }
        match &info.signature {
            Some(SignatureStatus::Valid(verified)) => {
                row(
                    "Signature:",
                    format!(
                        "valid, {} (version {}, signed {}, valid until {})",
                        verified.key, verified.version, verified.signed_at, verified.expires
                    ),
                );
                for delegation in &verified.delegations {
                    row(
                        "Delegation:",
                        format!(
                            "{}: {} to {} (version {})",
                            delegation.name,
                            delegation.packages.join(", "),
                            delegation.key,
                            delegation.version
                        ),
                    );
                }
            }
            Some(SignatureStatus::Invalid { key, problem }) => row(
                "Signature:",
                format!(
                    "{} {problem} (key {key}): none of its formulas are used",
                    self.paint(RED, "INVALID:")
                ),
            ),
            None if tap.kind != ferro_model::TapKind::Embedded => {
                row("Signature:", "none (added without --key)".to_owned())
            }
            None => {
                let published = info.official.as_ref().is_some_and(|o| o.published);
                row(
                    "Signature:",
                    match published {
                        true => "by FERRO's CI, checked when it was downloaded (`ferro tap verify official`: now)",
                        false => "part of the ferro binary",
                    }
                    .to_owned(),
                );
            }
        }
        if tap.added_at > 0 {
            row("Added:", format_timestamp(tap.added_at));
            row("Refreshed:", format_timestamp(tap.updated_at));
        }
        row(
            "Installed:",
            if info.installed.is_empty() {
                "none".to_owned()
            } else {
                info.installed.join(", ")
            },
        );
        for withdrawal in &info.withdrawn {
            row(
                "Withdrawn:",
                format!("{} {}", withdrawal.name, crate::withdrawn::row(withdrawal)),
            );
        }
        match &info.projects {
            Some(TapProjects::Known { checked, packages }) => row(
                "Projects:",
                match packages {
                    1 => format!("looked at on {checked} (1 package)"),
                    _ => format!("looked at on {checked} ({packages} packages)"),
                },
            ),
            Some(TapProjects::Unreadable { problem }) => {
                row("Projects:", format!("cannot be read: {problem}"));
            }
            None => {}
        }
        for warning in &info.warnings {
            row("Unusable:", warning.replace('\n', " "));
        }
    }

    /// `ferro services list`.
    pub fn services(&self, services: &[ferro_core::ServiceInfo], manager: &str) {
        if services.is_empty() {
            self.line("No installed package has a service.");
            return;
        }
        for service in services {
            let state = match service.state.as_str() {
                "running" => self.paint(GREEN, "running"),
                "failed" => self.paint(RED, "failed"),
                other => self.paint(DIM, other),
            };
            let hardening = match &service.hardening {
                Some(hardening) => self.paint(DIM, &format!("  hardening: {hardening}")),
                None => String::new(),
            };
            self.line(&format!(
                "{:<14} {:<10} {state}{hardening}",
                service.package, service.version
            ));
        }
        self.line(&self.paint(DIM, &format!("Managed by {manager}.")));
    }

    /// `ferro services info`.
    pub fn service_info(&self, info: &ferro_core::ServiceInfo, file: &str) {
        let row = |label: &str, value: String| self.line(&format!("{label:<14} {value}"));
        self.line(&self.paint(BOLD, &format!("{} {}", info.package, info.version)));
        row("State:", info.state.clone());
        row("Command:", info.command.join(" "));
        row("Restart:", info.restart.clone());
        if let Some(hardening) = &info.hardening {
            row("Hardening:", hardening.clone());
        }
        row("Log:", info.log.display().to_string());
        row("File:", info.file.display().to_string());
        self.line("");
        self.line(file.trim_end());
    }

    /// How the installed packages differ from a bundle.
    pub fn bundle_diff(&self, diff: &ferro_core::BundleDiff) {
        if diff.is_empty() {
            self.line("The installed packages are those of the bundle.");
            return;
        }
        for (name, version) in &diff.missing {
            self.line(&format!(
                "{} {name:<14} {version:<10} missing",
                self.paint(GREEN, "+")
            ));
        }
        for (name, installed, wanted) in &diff.different {
            self.line(&format!(
                "{} {name:<14} {installed} → {wanted}",
                self.paint(YELLOW, "~")
            ));
        }
        for (name, version) in &diff.extra {
            self.line(&format!(
                "{} {name:<14} {version:<10} not in the bundle",
                self.paint(RED, "-")
            ));
        }
        for (name, pinned) in &diff.pins {
            self.line(&format!(
                "{} {name:<14} {}",
                self.paint(YELLOW, "~"),
                if *pinned {
                    "pinned in the bundle"
                } else {
                    "not pinned in the bundle"
                }
            ));
        }
    }

    /// What `ferro bundle import` or `sync` did, or `ferro snapshot restore`.
    pub fn synced(&self, synced: &ferro_core::Synced, whose: Whose) {
        let what = match whose {
            Whose::Bundle => "bundle",
            Whose::Snapshot { .. } => "snapshot",
        };
        for package in &synced.installed {
            self.done(package, "installed");
        }
        for name in &synced.removed {
            self.done(name, &format!("removed (not in the {what})"));
        }
        for name in &synced.pinned {
            self.done(name, "pinned");
        }
        for name in &synced.unpinned {
            self.done(name, "unpinned");
        }
        let (changed, left) = match whose {
            Whose::Bundle => (false, false),
            Whose::Snapshot { changed, left } => (changed, left),
        };
        let nothing = synced.installed.is_empty() && synced.removed.is_empty();
        let did = match nothing {
            true if changed => String::new(),
            true => "Nothing to install: ".to_owned(),
            false => format!(
                "{} package(s) installed, {} removed: ",
                synced.installed.len(),
                synced.removed.len()
            ),
        };
        let already = match nothing && !changed && !left {
            true => "already ",
            false => "",
        };
        let mut line = match left {
            true => format!("{did}but for what stays or does not come back, "),
            false => did,
        };
        line.push_str(&format!("the environment {already}matches the {what}."));
        if let Some(first) = line.get(..1).map(str::to_uppercase) {
            line.replace_range(..1, &first);
        }
        self.line(&self.paint(BOLD, &line));
    }

    /// The trust policy of a registry.
    pub fn policy(&self, tap: &ferro_model::Tap) {
        let row = |label: &str, value: String| self.line(&format!("{label:<14} {value}"));
        self.line(&self.paint(BOLD, &tap.name));
        row(
            "Builds:",
            if tap.allow_builds {
                "allowed (each one shown and accepted)".to_owned()
            } else {
                "denied: precompiled packages only".to_owned()
            },
        );
        row(
            "Hosts:",
            match &tap.hosts {
                Some(hosts) => format!("{} (and their subdomains)", hosts.join(", ")),
                None => "any HTTPS host".to_owned(),
            },
        );
        row(
            "Provenance:",
            if tap.declared_origin {
                "artifacts from the repository their formula declares (or its package registry)"
                    .to_owned()
            } else {
                "any (within the hosts above)".to_owned()
            },
        );
        row(
            "Signature:",
            match &tap.key {
                Some(key) => format!("required, {key}"),
                None => "none".to_owned(),
            },
        );
    }

    /// A registry that was signed, or whose signature holds.
    pub fn signed(&self, name: &str, verified: &Verified) {
        self.done(
            name,
            &format!(
                "signed by {}: version {}, {} file(s), signed {}, valid until {}",
                verified.key,
                verified.version,
                verified.files,
                verified.signed_at,
                verified.expires
            ),
        );
        for delegation in &verified.delegations {
            let version = if delegation.version == 0 {
                "not signed yet".to_owned()
            } else {
                format!("version {}", delegation.version)
            };
            self.line(&format!(
                "    delegation {:<10} {} to {}: {version}",
                delegation.name,
                delegation.packages.join(", "),
                delegation.key
            ));
        }
    }

    pub fn official_verified(&self, official: &Official, attestation: Option<&Attestation>) {
        match (attestation, official.version, &official.created) {
            (Some(attestation), Some(version), Some(created)) => self.done(
                "official",
                &format!("catalog {version} of {created}, built and signed by {attestation}"),
            ),
            _ => self.done(
                "official",
                "the catalog embedded in ferro is used: it is part of the binary, and signed with it",
            ),
        }
    }

    pub fn updated(&self, report: &[TapUpdate]) {
        for tap in report {
            match (&tap.formulas, &tap.error) {
                (Some(count), _) => {
                    let of = tap
                        .created
                        .as_ref()
                        .map(|day| format!(", published on {day}"));
                    let of = of.unwrap_or_default();
                    let signed = crate::withdrawn::signed(tap.signed_at.as_deref());
                    self.done(&tap.name, &format!("{count} formula(s){of}{signed}"));
                    if let Some(changes) = &tap.changes {
                        crate::withdrawn::changes(self, &tap.name, changes);
                    }
                }
                (None, Some(error)) => self.failed(&format!("{:<12} {error}", tap.name)),
                (None, None) => {}
            }
            for note in &tap.notes {
                self.note(&format!("  {note}"));
            }
            if let Some(policy) = &tap.policy {
                crate::policy::looked_at(self, policy);
            }
        }
        if report.is_empty() {
            self.note("Only the official registry is used: it is up to date with ferro itself.");
        }
    }

    pub fn installed(&self, installed: &[InstalledPackage], plan: &Plan) {
        if installed.is_empty() && !plan.already_installed.is_empty() {
            self.note("Nothing to install.");
            return;
        }
        for package in installed {
            self.done(&package.name, &format!("{} installed", package.version));
        }
        self.summary(installed.len(), "installed successfully");
    }

    pub fn list(&self, packages: &[InstalledPackage], versions: bool, dependencies: bool) {
        for package in packages {
            let mut line = package.name.clone();
            if versions || dependencies {
                line = format!("{:<16} {}", package.name, package.version);
            }
            if dependencies {
                if !package.explicit {
                    line.push_str("  (dependency)");
                }
                if !package.dependencies.is_empty() {
                    line.push_str(&format!("  needs: {}", package.dependencies.join(", ")));
                }
            }
            self.line(line.trim_end());
        }
        if packages.is_empty() {
            self.hint(NONE_YET);
        }
    }

    /// The day of each package: a line for each, then what a day says and does not say.
    pub fn released(&self, list: &ReleasedList) {
        for package in &list.packages {
            let day = package.released.as_deref().unwrap_or("not known");
            let mut line = format!("{day:<10}    {} {}", package.name, package.version);
            if package.by == Some("file") {
                line.push_str(FILE_DAY);
            }
            self.line(&line);
        }
        if list.packages.is_empty() && list.dependencies > 0 {
            self.hint("No package was asked for by name: `--dependencies` shows the others.");
        } else if list.packages.is_empty() && list.homebrew == 0 {
            self.hint(NONE_YET);
        }
        if list.packages.iter().any(|p| p.released.is_some()) {
            self.hint(
                "A day says when, not whether a project is looked after: a finished tool has no reason to change.",
            );
        } else if !list.packages.is_empty() {
            self.hint(
                "No day is known: a registry has only that of the latest release of a project, once it asked for it.",
            );
        }
        if list.homebrew > 0 {
            self.hint(&format!(
                "{} package(s) of Homebrew left out: it publishes no day of release.",
                list.homebrew
            ));
        }
    }

    pub fn info(&self, info: &Info) {
        let package = &info.formula.package;
        self.line(&self.paint(BOLD, &format!("{} {}", package.name, package.version)));
        self.line(&package.description);
        let row = |label: &str, value: String| self.line(&format!("{label:<14} {value}"));
        if let Some(homepage) = &package.homepage {
            row("Homepage:", homepage.clone());
        }
        if let Some(license) = &package.license {
            row("License:", license.clone());
        }
        row("Registry:", info.registry.clone());
        if !package.categories.is_empty() {
            row("Categories:", package.categories.join(", "));
        }
        let os: Vec<String> = info
            .formula
            .platform
            .os
            .iter()
            .map(ToString::to_string)
            .collect();
        let arch: Vec<String> = info
            .formula
            .platform
            .arch
            .iter()
            .map(ToString::to_string)
            .collect();
        row(
            "Platforms:",
            format!("{} · {}", os.join(", "), arch.join(", ")),
        );
        let needs = &info.formula.dependencies.packages;
        row(
            "Dependencies:",
            if needs.is_empty() {
                "none".to_owned()
            } else {
                needs.join(", ")
            },
        );
        row("Commands:", info.formula.install.bin.join(", "));
        match &info.binary {
            Some(binary) => {
                row("Artifact:", binary.url.clone());
                row("SHA-256:", binary.sha256.clone());
            }
            None => row(
                "Artifact:",
                format!("no precompiled binary for {}", info.platform),
            ),
        }
        for text in info.formula.added_texts() {
            row("Adds:", format!("{text}, written by the formula"));
        }
        row(
            "Status:",
            match &info.installed {
                Some(installed) => format!(
                    "installed ({}, {})",
                    installed.version,
                    format_timestamp(installed.installed_at)
                ),
                None => "not installed".to_owned(),
            },
        );
        if let Some(release) = &info.release {
            row("Last release:", last_release(release));
        }
        if let Some(retired) = &info.retired {
            row("Project:", retired.to_string());
        }
        for withdrawal in &info.withdrawn {
            let installed = info.installed.as_ref();
            let here = installed.is_some_and(|package| {
                package.registry == info.registry
                    && withdrawal.covers(&package.name, &package.version)
            });
            let here = if here { " (installed here)" } else { "" };
            row(
                "Withdrawn:",
                format!("{}{here}", crate::withdrawn::row(withdrawal)),
            );
        }
        for line in Unfollowed::lines(info.unfollowed.as_slice()) {
            row("Followed:", line);
        }
        if let Some(installed) = &info.installed {
            row(
                "Provenance:",
                provenance(&ferro_core::Provenance::of(installed)),
            );
        }
    }

    /// `ferro audit`: one line per package, then what is wrong.
    pub fn audit(&self, audits: &[ferro_core::Audit]) {
        if audits.is_empty() {
            self.line("No package is installed.");
            return;
        }
        for audit in audits {
            let mark = match audit.status {
                Status::Ok => self.paint(GREEN, "✓"),
                Status::Warning => self.paint(YELLOW, "!"),
                Status::Failure => self.paint(RED, "✗"),
            };
            self.line(&format!(
                "{mark} {:<14} {:<10} {}",
                audit.name,
                audit.version,
                provenance(&audit.provenance)
            ));
            for (label, paths) in [
                ("changed", &audit.changed),
                ("missing", &audit.missing),
                ("not installed by FERRO", &audit.added),
            ] {
                if !paths.is_empty() {
                    self.line(&format!("    {label}: {}", paths.join(", ")));
                }
            }
            for note in &audit.notes {
                self.line(&format!("    {note}"));
            }
        }
        let changed = audits.iter().filter(|a| a.is_changed()).count();
        let dangerous = audits.iter().filter(|a| a.dangerous).count();
        let warnings = audits
            .iter()
            .filter(|a| a.status == Status::Warning)
            .count();
        self.line(&self.paint(
            BOLD,
            &match (changed, dangerous, warnings) {
                (0, 0, 0) => format!("{} package(s) audited: all as installed.", audits.len()),
                (0, 0, w) => format!("{} package(s) audited, {w} with a warning.", audits.len()),
                (c, 0, _) => format!("{c} package(s) changed since they were installed."),
                (0, d, _) => format!("{d} package(s) withdrawn as dangerous."),
                (c, d, _) => format!(
                    "{c} package(s) changed since they were installed, {d} withdrawn as dangerous."
                ),
            },
        ));
    }

    /// The packages of Homebrew that break the policy, after the audit of FERRO's own.
    pub fn audit_homebrew(&self, check: &ferro_core::PolicyCheck) {
        if !check.violations.is_empty() {
            self.line("Of Homebrew's packages, not audited here, these break the policy:");
            self.violations(check);
        }
    }

    /// What breaks policies that can be read, and what nobody can tell of.
    pub fn policy_check(&self, check: &ferro_core::PolicyCheck, policies: usize) {
        let (are, them) = match policies {
            0 | 1 => ("The policy is", "it"),
            _ => ("The policies are", "them"),
        };
        match (check.names().len(), check.not_judged.is_empty()) {
            (0, true) => self.done(
                "policy",
                &format!("valid; every installed package follows {them}"),
            ),
            (0, false) => self.done(
                "policy",
                &format!("valid; nothing that can be judged breaks {them}"),
            ),
            (n, _) => {
                self.line(&format!(
                    "{are} valid; {n} installed package(s) break {them}:"
                ));
                self.violations(check);
            }
        }
        if !check.not_judged.is_empty() {
            let n = check.not_judged.len();
            self.line(&format!("{n} could not be judged:"));
            for unknown in &check.not_judged {
                self.line(&format!("  {}: {}", unknown.package, unknown.reason));
            }
        }
    }

    pub fn violations(&self, check: &ferro_core::PolicyCheck) {
        for v in &check.violations {
            self.line(&format!("  {} {}: {}", v.package, v.version, v.reason));
        }
    }

    pub fn history(&self, history: &[TransactionRecord]) {
        for record in history {
            let status = match record.status {
                TransactionStatus::Committed => self.paint(GREEN, "done"),
                TransactionStatus::Failed => self.paint(RED, "failed"),
                TransactionStatus::Started => self.paint(YELLOW, "interrupted"),
            };
            let mut line = format!(
                "#{:<4} {}  {:<9} {} {}",
                record.id,
                format_timestamp(record.started_at),
                record.action,
                record.package,
                record.version
            );
            if let Some(previous) = &record.previous_version {
                line.push_str(&format!(" (was {previous})"));
            }
            line.push_str(&format!("  {status}"));
            if let Some(reverted) = record.reverts {
                line.push_str(&format!("  rollback of #{reverted}"));
            }
            if let Some(by) = record.reverted_by {
                line.push_str(&format!(
                    "  {}",
                    self.paint(DIM, &format!("rolled back by #{by}"))
                ));
            }
            self.line(&line);
            if let Some(detail) = &record.detail {
                self.line(&format!("      {}", self.paint(DIM, detail)));
            }
        }
        if history.is_empty() {
            self.hint("No operation yet.");
        }
    }

    /// What a rollback will do.
    pub fn rollback_plan(&self, rollback: &Rollback, dry_run: bool) {
        let target = &rollback.target;
        self.banner();
        self.note(&format!(
            "Undoing #{}: {} {} {}",
            target.id, target.action, target.package, target.version
        ));
        let what = match &rollback.action {
            RollbackAction::Remove { name, version } => format!("  uninstall {name} {version}"),
            RollbackAction::Restore {
                formula, replaces, ..
            } => {
                let package = &formula.package;
                match replaces {
                    Some(now) => format!(
                        "  install {} {} again, replacing {now}",
                        package.name, package.version
                    ),
                    None => format!("  install {} {} again", package.name, package.version),
                }
            }
        };
        self.note(&what);
        if dry_run {
            self.note(&self.paint(BOLD, "Dry run: nothing was changed."));
        }
    }

    pub fn rolled_back(&self, rollback: &Rollback, restored: Option<&InstalledPackage>) {
        match restored {
            Some(package) => self.done(&package.name, &format!("{} restored", package.version)),
            None => self.done(
                &rollback.target.package,
                &format!("{} uninstalled", rollback.target.version),
            ),
        }
        self.note(&self.paint(BOLD, &format!("Operation #{} undone.", rollback.target.id)));
    }

    pub fn doctor(&self, checks: &[Check]) {
        if as_brew() {
            return self.doctor_of_brew(checks);
        }
        for check in checks {
            let mark = match check.status {
                Status::Ok => self.paint(GREEN, "✓"),
                Status::Warning => self.paint(YELLOW, "!"),
                Status::Failure => self.paint(RED, "✗"),
            };
            self.line(&format!("{mark} {:<14} {}", check.name, check.detail));
            if let Some(fix) = &check.fix
                && check.status != Status::Ok
            {
                let label = if check.action.is_some() {
                    "fix:"
                } else {
                    "advice:"
                };
                self.line(&format!("  {:<14} {}", self.paint(DIM, label), fix));
            }
        }
        let failures = checks
            .iter()
            .filter(|c| c.status == Status::Failure)
            .count();
        let warnings = checks
            .iter()
            .filter(|c| c.status == Status::Warning)
            .count();
        self.line(&self.paint(
            BOLD,
            &match (failures, warnings) {
                (0, 0) => "Your system is ready to forge.".to_owned(),
                (0, w) => format!("Your system is ready to forge, with {w} warning(s)."),
                (f, _) => format!("{f} problem(s) to fix."),
            },
        ));
        if checks.iter().any(|c| c.action.is_some()) {
            self.line(&self.paint(
                DIM,
                "`ferro doctor --fix` applies the fixes above, after asking.",
            ));
        }
    }

    /// What `brew doctor` prints: what is to be looked at on the standard error, or that there
    /// is nothing.
    fn doctor_of_brew(&self, checks: &[Check]) {
        let mut ready = true;
        for check in checks.iter().filter(|c| c.status != Status::Ok) {
            ready = false;
            self.warning(&format!("{}: {}", check.name, check.detail));
            if let Some(fix) = &check.fix {
                complain!("  {fix}");
            }
        }
        if ready {
            self.line("Your system is ready to brew.");
        }
    }

    /// The report of `ferro verify`.
    pub fn verify(&self, report: &ferro_core::VerifyReport) {
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        self.line(&self.paint(
            BOLD,
            if report.deep {
                "FERRO VERIFY (deep)"
            } else {
                "FERRO VERIFY"
            },
        ));
        self.line(&plural(
            report.checked,
            "package checked",
            "packages checked",
        ));
        self.line(&self.paint(GREEN, &format!("{} verified", report.verified)));
        if report.modified > 0 {
            self.line(&self.paint(RED, &format!("{} modified", report.modified)));
        }
        if report.missing > 0 {
            self.line(&plural(report.missing, "missing file", "missing files"));
        }
        if report.unexpected > 0 {
            self.line(&plural(
                report.unexpected,
                "unexpected file",
                "unexpected files",
            ));
        }
        // The same note about many packages is said once.
        let mut same: std::collections::BTreeMap<&[String], Vec<&str>> = Default::default();
        for package in report.packages.iter().filter(|p| p.issues.is_empty()) {
            let names = same.entry(&package.notes).or_default();
            names.push(&package.name);
        }
        same.retain(|notes, names| !notes.is_empty() && names.len() > 3);
        for (notes, names) in &same {
            self.line(&format!("\n{} packages: {}", names.len(), names.join(", ")));
            for note in *notes {
                self.line(&format!("  {} {note}", self.paint(DIM, "note:")));
            }
        }
        for package in &report.packages {
            let said = same.contains_key(package.notes.as_slice());
            if package.issues.is_empty() && (package.notes.is_empty() || said) {
                continue;
            }
            self.line("");
            let mark = match package.verdict {
                "modified" => self.paint(RED, "✗"),
                "attention" => self.paint(YELLOW, "!"),
                _ => self.paint(GREEN, "✓"),
            };
            self.line(&format!(
                "{mark} {} {} ({} files)",
                package.name, package.version, package.files
            ));
            for issue in &package.issues {
                self.line(&format!("  {}: {}", issue.kind, issue.path));
                if let Some(expected) = &issue.expected {
                    self.line(&format!("    expected: {expected}"));
                }
                if let Some(actual) = &issue.actual {
                    self.line(&format!("    actual:   {actual}"));
                }
            }
            for note in &package.notes {
                self.line(&format!("  {} {note}", self.paint(DIM, "note:")));
            }
        }
        if report.modified > 0 {
            self.line("");
            let mut modified = report.packages.iter().filter(|p| p.verdict == "modified");
            // One that was withdrawn is told what to do with in its notes.
            let again = match modified.any(|package| !package.withdrawn) {
                true => ", `ferro install --force <package>` installs it again",
                false => "",
            };
            self.line(&self.paint(
                BOLD,
                &format!("Action: review recommended (`ferro quarantine <package>` keeps it from running{again})."),
            ));
        }
    }

    pub fn paint_bold(&self, text: &str) -> String {
        self.paint(BOLD, text)
    }

    /// How severe a vulnerability is, in a column.
    pub fn severity(&self, severity: Option<ferro_core::Severity>) -> String {
        use ferro_core::Severity;
        let word = severity.map_or("not rated", Severity::as_str);
        let style = match severity {
            Some(Severity::Critical | Severity::High) => RED,
            Some(Severity::Medium) => YELLOW,
            _ => DIM,
        };
        self.paint(style, &format!("{word:<9}"))
    }

    /// What `ferro clean` would remove.
    pub fn clean_plan(&self, plan: &ferro_core::CleanPlan) {
        if plan.is_empty() {
            self.line(match plan.left.is_empty() {
                true => "Nothing to clean: FERRO holds nothing it does not need.",
                false => "Nothing can be cleaned.",
            });
            self.left(&plan.left);
            return;
        }
        self.line(&self.paint(BOLD, "FERRO clean"));
        for item in &plan.items {
            self.line(&format!(
                "  {:>10}  {} ({})",
                size(item.bytes),
                item.label,
                item.count
            ));
        }
        self.line(&self.paint(BOLD, &format!("  {:>10}  can be freed", size(plan.total()))));
        self.left(&plan.left);
    }

    /// `ferro why`.
    pub fn why(&self, why: &ferro_core::Why) {
        let row = |label: &str, value: String| self.line(&format!("  {label:<13} {value}"));
        self.line(&self.paint(BOLD, &format!("{} {}", why.name, why.version)));
        row(
            "Installed:",
            format!(
                "{}, {}{}",
                if why.explicit {
                    "asked for"
                } else {
                    "as a dependency"
                },
                format_timestamp(why.installed_at),
                why.transaction
                    .map(|id| format!(" (operation #{id})"))
                    .unwrap_or_default()
            ),
        );
        if let Some(pin) = &why.pinned {
            row("Pinned:", pin.clone());
        }
        row(
            "Needed by:",
            if why.needed_by.is_empty() {
                "nothing".to_owned()
            } else {
                why.needed_by.join(", ")
            },
        );
        for chain in &why.chains {
            row("Through:", chain.join(" → "));
        }
        if !why.roots.is_empty() {
            row("Asked for:", why.roots.join(", "));
        } else if !why.explicit {
            let mut text = "nothing that needs it".to_owned();
            if why.unneeded {
                text.push_str(" any more: `ferro autoremove` removes it");
            } else if let Some(reason) = &why.stays {
                text.push_str(&format!(" any more; it stays: {reason}"));
            }
            row("Asked for:", text);
        }
        row(
            "Needs:",
            if why.dependencies.is_empty() {
                "nothing".to_owned()
            } else {
                why.dependencies.join(", ")
            },
        );
        row(
            "Removing it:",
            if why.impacted.is_empty() {
                "breaks nothing".to_owned()
            } else {
                format!("breaks {}", why.impacted.join(", "))
            },
        );
        row("From:", provenance(&why.provenance));
        if !why.commands.is_empty() {
            row("Commands:", why.commands.join(", "));
        }
    }

    /// `ferro why --tree` and `--reverse`.
    pub fn tree(&self, tree: &ferro_core::Tree) {
        for line in self.lines(tree, "", "") {
            self.line(&line);
        }
        if tree.children.is_empty() {
            self.line(&self.paint(DIM, "(nothing)"));
        }
    }

    /// The lines of a tree; `note`: what is said beside its root.
    pub fn drawn(&self, tree: &ferro_core::Tree, note: &str) -> Vec<String> {
        self.lines(tree, note, " (not installed)")
    }

    fn lines(&self, tree: &ferro_core::Tree, note: &str, missing: &str) -> Vec<String> {
        fn walk(
            lines: &mut Vec<String>,
            tree: &ferro_core::Tree,
            missing: &str,
            prefix: &str,
            last: bool,
            root: Option<&dyn Fn(&str) -> String>,
        ) {
            let label = format!(
                "{}{}{}",
                tree.name,
                tree.version
                    .as_deref()
                    .map_or_else(|| missing.to_owned(), |v| format!(" {v}")),
                if tree.repeated { " (shown above)" } else { "" }
            );
            if let Some(root) = root {
                lines.push(root(&label));
            } else {
                lines.push(format!(
                    "{prefix}{}{label}",
                    if last { "└── " } else { "├── " }
                ));
            }
            let child_prefix = if root.is_some() {
                String::new()
            } else {
                format!("{prefix}{}", if last { "    " } else { "│   " })
            };
            for (i, child) in tree.children.iter().enumerate() {
                walk(
                    lines,
                    child,
                    missing,
                    &child_prefix,
                    i + 1 == tree.children.len(),
                    None,
                );
            }
        }
        let root = |label: &str| format!("{}{note}", self.paint(BOLD, label));
        let mut lines = Vec::new();
        walk(&mut lines, tree, missing, "", true, Some(&root));
        lines
    }

    /// `--explain`.
    pub fn explanation(&self, explanation: &ferro_core::Explanation) {
        self.line(&self.paint(
            BOLD,
            &format!(
                "Plan: {} ({} package{})",
                explanation.action,
                explanation.steps.len(),
                if explanation.steps.len() == 1 {
                    ""
                } else {
                    "s"
                }
            ),
        ));
        for (n, step) in explanation.steps.iter().enumerate() {
            self.line("");
            self.line(&format!(
                "{} {} {} — {}",
                self.paint(YELLOW, &format!("{}.", n + 1)),
                self.paint(BOLD, &step.package),
                step.version,
                step.why
            ));
            for action in &step.actions {
                self.line(&format!("   · {action}"));
            }
        }
        if !explanation.notes.is_empty() {
            self.line("");
            for note in &explanation.notes {
                self.line(&format!("{} {note}", self.paint(DIM, "note:")));
            }
        }
        self.line(&self.paint(DIM, "Nothing was changed (--explain)."));
    }

    pub fn settings(&self, settings: &[(&'static str, String)]) {
        for (key, value) in settings {
            self.line(&format!("{key} = {value}"));
        }
    }
}

/// Whether a registry carries a policy that can be followed: its keys signed it.
fn carries(info: &TapInfo) -> bool {
    matches!(&info.signature, Some(SignatureStatus::Valid(verified)) if verified.policy.is_some())
}

/// Colors when they are forced, or when the output is a terminal that wants them. `homebrew`:
/// what Homebrew was told, which the settings of FERRO come before.
fn colors_wanted(setting: Color, homebrew: Option<bool>) -> bool {
    match setting {
        Color::Always => true,
        Color::Never => false,
        Color::Auto if homebrew == Some(false) => false,
        Color::Auto if homebrew == Some(true) => std::env::var_os("NO_COLOR").is_none(),
        Color::Auto => std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
    }
}

impl Progress for Output {
    fn step(&mut self, package: &str, step: Step) {
        self.downloading = None;
        self.receiving.clear();
        line().erase();
        if as_brew() {
            let already = step == Step::Cached && self.prefetched.iter().any(|p| p == package);
            if let Some(text) = self.step_of_brew(package, step).filter(|_| !already) {
                self.note(&text);
            }
            return;
        }
        let text = match step {
            Step::Download => format!("Downloading {package}..."),
            Step::Cached if self.prefetched.iter().any(|p| p == package) => return,
            Step::Cached => format!("Using the cached artifact of {package}"),
            Step::Verify => format!("Verifying integrity of {package}..."),
            Step::Extract => return,
            Step::Build => format!("Building {package} from source..."),
            Step::Install => format!("Installing {package}..."),
        };
        Output::step(self, &text);
    }

    fn prefetching(&mut self, count: usize, parallel: usize) {
        self.downloading = None;
        if as_brew() {
            return;
        }
        Output::step(
            self,
            &format!("Downloading {count} artifacts, {parallel} at a time..."),
        );
    }

    fn receiving(&mut self, package: &str, received: u64, total: Option<u64>) {
        let known = self.receiving.iter_mut().find(|(name, ..)| name == package);
        match known {
            Some(known) => (known.1, known.2) = (received, total),
            None => {
                let new = (package.to_owned(), received, total);
                self.receiving.push(new);
            }
        }
        self.show_receiving();
    }

    fn prefetched(&mut self, package: &str, verified: bool) {
        line().erase();
        self.receiving.retain(|(name, ..)| name != package);
        if verified {
            self.prefetched.push(package.to_owned());
            match as_brew() {
                true => self.note(&format!("✔︎ Bottle {package}")),
                false => Output::step(self, &format!("Downloaded and verified {package}")),
            }
        }
        self.show_receiving();
    }

    fn downloading(&mut self, package: &str, received: u64, total: Option<u64>) {
        // A progress line on a terminal only, updated every tenth of the file.
        if self.quiet || self.json || !on_a_terminal() {
            return;
        }
        let Some(total) = total.filter(|t| *t > 0) else {
            return;
        };
        let tenth = received * 10 / total;
        let known = self.downloading.as_ref();
        if known.is_some_and(|(name, shown)| name == package && *shown == tenth) {
            return;
        }
        self.downloading = Some((package.to_owned(), tenth));
        let text = if as_brew() {
            let what = match self.casks.iter().find(|cask| cask.token == package) {
                Some(cask) => format!("Cask {package} ({})", cask.version),
                None => format!("Bottle {package}"),
            };
            let [received, total] = [received, total].map(brewsay::size);
            format!("{what} Downloading {received}/{total}")
        } else {
            format!(
                "  {:>5.1} / {:.1} MB",
                received as f64 / 1_048_576.0,
                total as f64 / 1_048_576.0
            )
        };
        let mut line = line();
        line.show(&text);
        if received >= total {
            // It stays.
            put("\n");
            *line = Line::default();
        }
    }
}

/// A size in bytes, for people.
pub fn size(bytes: u64) -> String {
    match bytes {
        0..1_024 => format!("{bytes} B"),
        1_024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1_024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

/// The packages of a plan, as they are said to be done or not.
pub fn names(plan: &Plan) -> Vec<String> {
    let packages = plan.steps.iter().map(|step| &step.formula.package);
    packages
        .map(|p| format!("{} {}", p.name, p.version))
        .collect()
}

/// The result of `ferro rollback`, for `--json`.
pub fn rollback_json(
    rollback: &Rollback,
    restored: Option<&InstalledPackage>,
    dry_run: bool,
) -> serde_json::Value {
    let action = match &rollback.action {
        RollbackAction::Remove { name, version } => json!({
            "uninstall": { "name": name, "version": version },
        }),
        RollbackAction::Restore {
            formula,
            registry,
            replaces,
            ..
        } => json!({
            "install": {
                "name": formula.package.name,
                "version": formula.package.version,
                "registry": registry,
                "replaces": replaces,
            },
        }),
    };
    json!({
        "undoes": rollback.target,
        "action": action,
        "restored": restored,
        "dry_run": dry_run,
    })
}

/// The result of `ferro search`, for `--json`.
pub fn search_json(results: &[SearchResult]) -> serde_json::Value {
    json!(
        results
            .iter()
            .map(|result| {
                let package = &result.found.formula.package;
                let mut row = json!({
                    "name": package.name,
                    "version": package.version,
                    "description": package.description,
                    "categories": package.categories,
                    "registry": result.found.registry,
                    "installed": result.installed,
                });
                if let Some(retired) = &result.retired {
                    row["retired"] = json!(retired);
                }
                row
            })
            .collect::<Vec<_>>()
    )
}

/// The result of `ferro install`, for `--json`.
pub fn plan_json(plan: &Plan, installed: &[InstalledPackage]) -> serde_json::Value {
    json!({
        "planned": plan.steps.iter().map(|step| json!({
            "name": step.formula.package.name,
            "version": step.formula.package.version,
            "registry": step.registry,
            "explicit": step.explicit,
            "replaces": step.replaces,
            "build": step.build,
        })).collect::<Vec<_>>(),
        "already_installed": plan.already_installed.iter().map(|(name, version)| json!({
            "name": name,
            "version": version,
        })).collect::<Vec<_>>(),
        "now_asked": plan.now_asked,
        "missing_dependencies": plan.missing_dependencies,
        "held": plan.held.iter().map(|(name, version)| json!({
            "name": name,
            "version": version,
        })).collect::<Vec<_>>(),
        "up_to_date": plan.up_to_date,
        "withdrawn": plan.withdrawn,
        "unfollowed": plan.unfollowed,
        "notes": plan.notes,
        "installed": installed,
    })
}

/// The result of `ferro info`, for `--json`.
pub fn info_json(info: &Info) -> serde_json::Value {
    let mut value = json!({
        "formula": info.formula,
        "registry": info.registry,
        "platform": info.platform,
        "binary": info.binary,
        "installed": info.installed,
        "withdrawn": info.withdrawn,
        "unfollowed": info.unfollowed,
    });
    if let Some(release) = &info.release {
        value["release"] = json!(release);
    }
    if let Some(retired) = &info.retired {
        value["retired"] = json!(retired);
    }
    value
}

/// The latest release of a project: who says so, and when, as it may have another since.
fn last_release(release: &LastRelease) -> String {
    let mut text = format!("{} on {}", release.version, release.on);
    if release.by == "file" {
        text.push_str(FILE_DAY);
    }
    let which = release.which.map(|which| format!("{which} "));
    let which = which.unwrap_or_default();
    text.push_str(&format!(
        ", the latest {which}of {} on {}",
        release.from, release.checked
    ));
    if let Some(version) = &release.registry_has {
        text.push_str(&format!("; the registry has {version}"));
    }
    text
}

/// After a day that is not that of a release.
const FILE_DAY: &str = " (the day of its file)";

const NONE_YET: &str = "No package is installed yet: try `ferro install ripgrep`.";

/// When there is no newer version, and there will be none for some.
pub const NOTHING_NEWER: &str = "Nothing to upgrade.";

/// When there is no newer version.
pub fn up_to_date(withdrawn: &[WithdrawnPackage], unfollowed: &[Unfollowed]) -> &'static str {
    match withdrawn.is_empty() && unfollowed.is_empty() {
        true => "Everything is up to date.",
        false => NOTHING_NEWER,
    }
}

/// The rows of `ferro outdated --json` for the packages that get nothing newer any more.
pub fn unfollowed_json(unfollowed: &[Unfollowed], pins: &[(String, String, i64)]) -> Vec<Value> {
    let rows = unfollowed.iter().map(|package| {
        let pinned = pins.iter().find(|(name, ..)| *name == package.name);
        json!({
            "name": package.name,
            "installed": package.version,
            "available": null,
            "registry": package.registry,
            "pinned": pinned.map(|(_, version, _)| version),
            "major": false,
            "unfollowed": package,
        })
    });
    rows.collect()
}

/// What a formula of a registry writes itself in its package.
fn added(adds: &ferro_core::TapAdds) -> String {
    let (package, version) = (&adds.package, &adds.version);
    let texts = ferro_model::listed(&adds.texts);
    format!("{package} {version} adds {texts}, written by its formula")
}

/// Where a package comes from, on one line.
fn provenance(provenance: &ferro_core::Provenance) -> String {
    let signed = match &provenance.signed_by {
        Some(key) => format!(" (signed by {}…)", &key[..key.len().min(24)]),
        // Built into ferro, or in a catalog that ferro verified.
        None if provenance.registry == "official" => String::new(),
        None => " (unsigned)".to_owned(),
    };
    let how = if provenance.built {
        "built from source"
    } else {
        "precompiled"
    };
    let attested = match &provenance.attestation {
        Some(attestation) => format!(", attested: built by {attestation}"),
        None => String::new(),
    };
    let added = match provenance.added.is_empty() {
        true => String::new(),
        false => format!(
            "; written by its formula: {}",
            ferro_model::listed(&provenance.added)
        ),
    };
    format!(
        "{}{signed}, {how}, from {}{attested}{added}",
        provenance.registry, provenance.origin
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asked_during_the_last_package_what_comes_last_is_not_done() {
        let mut out = Output::new(true, false);
        out.last(vec!["the command for bc: a".to_owned()]);
        out.go_on().unwrap();
        out.stop().ask();
        let stopped = out.go_on().unwrap_err();
        assert!(matches!(stopped, Error::Stopped { done: 0, of: 1 }));
        // With nothing after it, all was done.
        out.last(Vec::new());
        out.go_on().unwrap();
    }

    #[test]
    fn a_line_says_what_several_downloads_received() {
        let of = |name: &str, received, total| (name.to_owned(), received, total);
        let mut all = vec![
            of("openssl@3", 27, Some(100)),
            of("sqlite", 1_258_291, None),
            of("zlib", 9, Some(9)),
        ];
        assert_eq!(
            received(&all, 79),
            "  openssl@3 27%, sqlite 1.2 MB, zlib 100%"
        );
        // Those there is no room for are counted, whatever the width.
        assert_eq!(received(&all, 36), "  openssl@3 27%, and 2 more");
        assert_eq!(
            received(&all, 42),
            "  openssl@3 27%, sqlite 1.2 MB, zlib 100%"
        );
        all.extend((0..20).map(|n| of(&format!("a-long-name-{n}"), n, Some(20))));
        for width in 0..120 {
            let line = received(&all, width);
            assert!(line.chars().count() <= width.max(1), "{width}: {line:?}");
        }
        assert_eq!(received(&[], 79), " ");
    }
}
