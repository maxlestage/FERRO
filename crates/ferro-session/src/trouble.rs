//! Why something is not done, in the words of the engine.

use ferro_core::Error;
use ferro_core::homebrew::BrewError;
use ferro_messages::{Reason, Trouble};

/// An error, with what caused it when it does not say it.
pub(crate) fn text(error: &Error) -> String {
    let mut text = error.to_string();
    let mut cause = std::error::Error::source(error);
    while let Some(error) = cause {
        let more = error.to_string();
        if !text.contains(&more) {
            text = format!("{text}: {more}");
        }
        cause = error.source();
    }
    text
}

/// Whether someone else holds what is to be changed, and will leave it.
pub(crate) fn is_busy(error: &Error) -> bool {
    match error {
        Error::Busy => true,
        Error::Homebrew(error) => matches!(**error, BrewError::Busy(_) | BrewError::Working),
        _ => false,
    }
}

/// What `error` says of `name`. `command` does it in a terminal, where someone can agree to
/// what is refused here.
pub(crate) fn of(error: &Error, name: Option<&str>, command: &str) -> Trouble {
    let (reason, text) = match error {
        Error::Homebrew(error) => match &**error {
            BrewError::NeedsConsent { reason, .. }
                if reason.contains("a program of its vendor") =>
            {
                (Reason::Maker, reason.clone())
            }
            BrewError::NeedsRoot { reason, .. } | BrewError::NeedsConsent { reason, .. } => {
                (Reason::Administrator, reason.clone())
            }
            refused => {
                let text = refused.to_string();
                // No type tells them from the other refusals yet.
                let reason = match text.contains("not allowed") {
                    true if text.contains("administrator") => Reason::Administrator,
                    true => Reason::Maker,
                    false => Reason::Failed,
                };
                (reason, text)
            }
        },
        error => (Reason::Failed, text(error)),
    };
    let commands = match (reason, error) {
        (Reason::Failed, _) => Vec::new(),
        _ => vec![command.to_owned()],
    };
    Trouble {
        reason,
        name: name.map(str::to_owned),
        text,
        commands,
    }
}

/// The same for the service of a package, whose commands are those of the system.
pub(crate) fn of_service(error: &Error, name: &str) -> Trouble {
    let mut trouble = of(error, Some(name), "");
    trouble.commands.clear();
    if let Error::Homebrew(error) = error
        && let BrewError::NeedsRoot { commands, .. } = &**error
    {
        trouble.commands.clone_from(commands);
    }
    trouble
}

pub(crate) fn failed(name: Option<&str>, text: impl Into<String>) -> Trouble {
    Trouble {
        reason: Reason::Failed,
        name: name.map(str::to_owned),
        text: text.into(),
        commands: Vec::new(),
    }
}
