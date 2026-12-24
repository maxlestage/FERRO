//! Ctrl+C during an installation: the first one asks it to stop at the next moment where
//! nothing is left half done, the second one ends FERRO, as any Ctrl+C does elsewhere.
//!
//! The terminal sends it to the programs FERRO runs too. A build ends then, and its
//! package is not installed. What a package that is being put in place needs is run again
//! (`ferro_platform::is_interrupted`).

use std::io::{IsTerminal, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::thread::{Builder, Thread, park_timeout, scope};
use std::time::Duration;

use ferro_core::Stop;
use signal_hook::consts::SIGINT;
use signal_hook::flag;

#[derive(Debug)]
pub struct Interrupt {
    /// Whether the signal is answered here.
    listening: bool,
    asked: Arc<AtomicBool>,
    /// The next Ctrl+C ends FERRO.
    ends: Arc<AtomicBool>,
}

impl Default for Interrupt {
    fn default() -> Self {
        Interrupt {
            listening: false,
            asked: Arc::default(),
            ends: Arc::new(AtomicBool::new(true)),
        }
    }
}

/// Tells the thread that waits for Ctrl+C that the work is over, or that it panicked.
struct Over<'a>(&'a AtomicBool, Option<Thread>);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        self.0.store(true, SeqCst);
        if let Some(waiting) = &self.1 {
            waiting.unpark();
        }
    }
}

impl Interrupt {
    /// What asks the engine to stop.
    pub fn stop(&self) -> Stop {
        Stop::from(self.asked.clone())
    }

    pub fn is_asked(&self) -> bool {
        self.asked.load(SeqCst)
    }

    /// Answers the signal from now on. Before the first installation, and without it,
    /// nothing is changed to what the system does.
    fn listen(&mut self) -> bool {
        if self.listening || is_ignored() {
            return self.listening;
        }
        // In the order in which they run: a second one does not get past the first line.
        let ends = self.ends.clone();
        let registered = match is_first() {
            true => flag::register_conditional_shutdown(SIGINT, BY_CTRL_C.into(), ends),
            false => flag::register_conditional_default(SIGINT, ends),
        };
        let registered = registered
            .and_then(|_| flag::register(SIGINT, self.asked.clone()))
            .and_then(|_| flag::register(SIGINT, self.ends.clone()));
        self.listening = registered.is_ok();
        self.listening
    }

    /// Does `work`, which looks at [`stop`](Self::stop): a Ctrl+C is told by `tell`, and
    /// another one ends FERRO.
    pub fn during<T>(&mut self, tell: impl FnOnce() + Send, work: impl FnOnce() -> T) -> T {
        // Asked already, it does nothing.
        if !self.listen() || self.is_asked() {
            return work();
        }
        self.ends.store(false, SeqCst);
        let over = AtomicBool::new(false);
        let done = scope(|scope| {
            let wait = || {
                loop {
                    // Read first: one of the last moment is told too.
                    let last = over.load(SeqCst);
                    if self.is_asked() {
                        return tell();
                    }
                    if last {
                        return;
                    }
                    park_timeout(Duration::from_millis(50));
                }
            };
            // Without this thread, it only is not told.
            let waiting = Builder::new().spawn_scoped(scope, wait);
            let waiting = waiting.ok().map(|handle| handle.thread().clone());
            let _over = Over(&over, waiting);
            work()
        });
        self.ends.store(true, SeqCst);
        done
    }
}

/// Ends FERRO as Ctrl+C does by itself. With an exit code, a shell that runs a script takes
/// Ctrl+C as answered, and goes on with the next command.
pub fn end() {
    if !is_first() {
        let _ = signal_hook::low_level::emulate_default_handler(SIGINT);
    }
}

/// The exit code that shells give to what Ctrl+C ended.
pub const BY_CTRL_C: u8 = 130;

/// Whether FERRO is the first program of a container: the system does not let a signal end
/// that one, which ends by its exit code alone.
fn is_first() -> bool {
    std::process::id() == 1
}

/// Said at the first Ctrl+C.
pub fn tell() {
    let mut err = std::io::stderr();
    // The terminal has just written `^C` on the line of the progress.
    let line = if err.is_terminal() { "\n" } else { "" };
    let _ = writeln!(
        err,
        "{line}Stopping after this package. Press Ctrl+C again to stop at once."
    );
}

/// Whether FERRO was started without Ctrl+C, as the shell does for what a script leaves in
/// the background: it stays without it. Only Linux tells.
fn is_ignored() -> bool {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let ignored = status.lines().find_map(|line| line.strip_prefix("SigIgn:"));
    let ignored = ignored.and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok());
    ignored.is_some_and(|mask| mask & (1 << (SIGINT - 1)) != 0)
}
