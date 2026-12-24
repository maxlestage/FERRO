//! Logs and diagnostics: what FERRO does is written to a log file, and to the
//! terminal when asked (`--verbose`).

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use tracing::Level;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;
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

/// Starts the logs: the terminal, as `terminal` writes to it, at `verbosity`, and `log_file`
/// with every detail when it can be opened. Does nothing the second time.
pub fn init<W: Write + 'static>(
    log_file: Option<&Path>,
    verbosity: Verbosity,
    terminal: fn() -> W,
) {
    let terminal = tracing_subscriber::fmt::layer()
        .with_writer(terminal)
        .with_target(false)
        .without_time()
        .with_filter(LevelFilter::from_level(verbosity.level()));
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
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_reach_the_file() {
        let path = std::env::temp_dir().join(format!("ferro-logging-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        init(Some(&path), Verbosity::Quiet, std::io::stderr);
        tracing::info!(package = "ripgrep", "installed");
        // A second call keeps the first configuration.
        init(None, Verbosity::Verbose, std::io::stderr);
        let log = std::fs::read_to_string(&path).unwrap();
        assert!(
            log.contains("installed") && log.contains("ripgrep"),
            "{log}"
        );
        std::fs::remove_file(&path).unwrap();
    }
}
