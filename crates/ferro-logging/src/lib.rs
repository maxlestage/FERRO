//! Logs and diagnostics: what FERRO does is written to a log file, and to the
//! terminal when asked (`--verbose`). An interface that has the whole terminal is told the
//! warnings instead ([`listen`]).

use std::fmt::{self, Write as _};
use std::fs::OpenOptions;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::{FilterExt, LevelFilter, filter_fn};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;

/// How much is written to the terminal.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Verbosity {
    /// Errors only.
    Quiet,
    /// Warnings and errors.
    #[default]
    Normal,
    /// What FERRO does, step by step.
    Verbose,
}

impl Verbosity {
    fn level(self) -> Level {
        match self {
            Verbosity::Quiet => Level::ERROR,
            Verbosity::Normal => Level::WARN,
            Verbosity::Verbose => Level::DEBUG,
        }
    }
}

type Listener = Box<dyn Fn(&str, String) + Send>;

/// Those who are told the warnings.
static LISTENERS: Mutex<Vec<(u64, Listener)>> = Mutex::new(Vec::new());

fn listeners() -> MutexGuard<'static, Vec<(u64, Listener)>> {
    LISTENERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Someone is told the warnings, until this is dropped.
#[derive(Debug)]
#[must_use = "the warnings are told while it is there"]
pub struct Listening(u64);

impl Drop for Listening {
    fn drop(&mut self) {
        listeners().retain(|(number, _)| *number != self.0);
    }
}

/// Tells the warnings and the errors to `listener`: the target of each (the part of FERRO it
/// is from, unless it names another one), and its text. While someone listens,
/// nothing is written to the terminal: it is theirs. The log file has all of it as before.
/// `listener` must not log anything.
pub fn listen(listener: impl Fn(&str, String) + Send + 'static) -> Listening {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    listeners().push((number, Box::new(listener)));
    Listening(number)
}

/// Whether it is for people: what checks certificates says in its own words what FERRO says too.
fn is_told(event: &Metadata<'_>) -> bool {
    !event.target().starts_with("rustls_platform_verifier")
}

/// The layer that tells the listeners.
struct Told;

impl<S: Subscriber> Layer<S> for Told {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let listeners = listeners();
        if listeners.is_empty() {
            return;
        }
        let mut text = Text::default();
        event.record(&mut text);
        let text = text.message + &text.fields;
        for (_, listener) in listeners.iter() {
            listener(event.metadata().target(), text.clone());
        }
    }
}

/// An event as a text: its message, then its fields.
#[derive(Default)]
struct Text {
    message: String,
    fields: String,
}

impl Visit for Text {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let _ = match field.name() {
            "message" => write!(self.message, "{value:?}"),
            name => write!(self.fields, " ({name}: {value:?})"),
        };
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.record_debug(field, &format_args!("{value}"));
    }
}

/// The terminal, or nothing while someone listens.
struct Unless<W>(Option<W>);

impl<W: Write> Write for Unless<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match &mut self.0 {
            Some(terminal) => terminal.write(bytes),
            None => Ok(bytes.len()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.as_mut().map_or(Ok(()), Write::flush)
    }
}

/// Starts the logs: the terminal, as `terminal` writes to it, at `verbosity`, and `log_file`
/// with every detail when it can be opened. Does nothing the second time.
pub fn init<W: Write + 'static>(
    log_file: Option<&Path>,
    verbosity: Verbosity,
    terminal: fn() -> W,
) {
    let terminal = tracing_subscriber::fmt::layer()
        .with_writer(move || Unless(listeners().is_empty().then(terminal)))
        .with_ansi(std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none())
        .with_target(false)
        .without_time()
        .with_filter(LevelFilter::from_level(verbosity.level()).and(filter_fn(is_told)));
    let file = log_file
        .and_then(|path| OpenOptions::new().create(true).append(true).open(path).ok())
        .map(|file| {
            tracing_subscriber::fmt::layer()
                .with_writer(Mutex::new(file))
                .with_ansi(false)
                .with_filter(LevelFilter::DEBUG)
        });
    let _ = tracing_subscriber::registry()
        .with(terminal)
        .with(file)
        .with(Told.with_filter(LevelFilter::WARN.and(filter_fn(is_told))))
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    static SHOWN: Mutex<Vec<u8>> = Mutex::new(Vec::new());

    /// The terminal of the test.
    struct Shown;

    impl Write for Shown {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            SHOWN.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn logs_reach_the_file_and_warnings_whoever_listens() {
        let path = std::env::temp_dir().join(format!("ferro-logging-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        init(Some(&path), Verbosity::Normal, || Shown);
        tracing::info!(package = "ripgrep", "installed");
        // A second call keeps the first configuration.
        init(None, Verbosity::Verbose, std::io::stderr);
        let log = std::fs::read_to_string(&path).unwrap();
        assert!(
            log.contains("installed") && log.contains("ripgrep"),
            "{log}"
        );

        let shown = || String::from_utf8(SHOWN.lock().unwrap().clone()).unwrap();
        tracing::warn!("before");
        let (to, told) = std::sync::mpsc::channel();
        let listening = listen(move |target, text| to.send((target.to_owned(), text)).unwrap());
        tracing::warn!(package = "jq", retries = 3, "slow {}", "server");
        tracing::info!("nothing to worry about");
        tracing::warn!(target: "again", "slow");
        let told_so_far: Vec<_> = told.try_iter().collect();
        let texts = [
            (
                "ferro_logging::tests",
                "slow server (package: jq) (retries: 3)",
            ),
            ("again", "slow"),
        ];
        assert_eq!(
            told_so_far,
            texts.map(|(target, text)| (target.to_owned(), text.to_owned()))
        );
        drop(listening);
        tracing::warn!("after");
        assert!(told.try_recv().is_err());
        assert!(
            shown().contains("before") && shown().contains("after") && !shown().contains("slow"),
            "{}",
            shown()
        );
        let log = std::fs::read_to_string(&path).unwrap();
        assert!(log.contains("slow server"), "{log}");
        std::fs::remove_file(&path).unwrap();
    }
}
