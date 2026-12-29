//! After « there is no such package », or « it cannot be installed »: what the person may
//! have meant, and what else keeps an installation of several packages from being done.

use ferro_core::homebrew::BrewError;
use ferro_core::homebrew::plan::Mode;
use ferro_core::{Error, Ferro, InstallOptions, Target};

use crate::args::{BrewCommand, BrewKind, Command};
use crate::brew::{self, Asked};
use crate::cask;
use crate::output::Output;

/// Tells it once `error`, on which `command` ends, is.
pub fn advise(ferro: &Ferro, command: &Command, error: &Error, out: &Output) {
    let mut said: Vec<String> = meant(ferro, error).into_iter().collect();
    said.extend(here(ferro, command, error));
    said.extend(others(ferro, command, error, out));
    if !said.is_empty() {
        out.advise(&said.join("\n"));
    }
}

/// What the person may have meant by the name that `error` says there is not.
fn meant(ferro: &Ferro, error: &Error) -> Option<String> {
    let (name, near) = ferro.brew_unknown(error)?;
    near.sentence(&name)
}

/// The same for a name that is not installed, among what is. To upgrade what is not there is
/// to install it.
fn here(ferro: &Ferro, command: &Command, error: &Error) -> Option<String> {
    let (name, near) = ferro.installed_near(error)?;
    let program = match command {
        _ if brew::as_brew() => "brew install",
        Command::Upgrade { .. } => "ferro install",
        Command::Brew { .. } => "ferro brew install",
        _ => "",
    };
    let upgrades = matches!(
        command,
        Command::Upgrade { .. }
            | Command::Brew {
                command: BrewCommand::Upgrade { .. } | BrewCommand::Reinstall { .. },
                ..
            }
    );
    let known = || matches!(ferro.brew_takes(&name), Ok(Some(_)));
    if upgrades && near.versions.is_empty() && known() {
        return Some(format!("To install it: `{program} {name}`"));
    }
    if !near.versions.is_empty() {
        return Some(match &*near.versions {
            [one] => format!("{one} is installed."),
            some => format!("{} are installed.", some.join(", ")),
        });
    }
    match &*near.providers {
        [] => near.sentence(&name),
        [one, ..] => Some(format!(
            "`{name}` is a command of {one}, which is installed."
        )),
    }
}

/// When one of several packages cannot be installed, the others that cannot be either, all at
/// once, and the command for those that can.
fn others(ferro: &Ferro, command: &Command, error: &Error, out: &Output) -> Vec<String> {
    let (names, kind) = match command {
        Command::Install { packages, .. } => (packages, None),
        Command::Brew {
            kind,
            command: BrewCommand::Install { packages, .. },
        } => (packages, Some(kind)),
        _ => return Vec::new(),
    };
    if names.len() < 2 || !is_of_one(error) {
        return Vec::new();
    }
    let (mut good, mut refused) = (Vec::new(), Vec::new());
    for name in names {
        match alone(ferro, kind, name, out) {
            Ok(()) => good.push(name.as_str()),
            Err(other) if is_same(&other, error) => {}
            Err(other) => {
                refused.push(format!("  {other}"));
                refused.extend(meant(ferro, &other).map(|meant| format!("    {meant}")));
            }
        }
    }
    if !refused.is_empty() {
        refused.insert(0, "These cannot be installed either:".to_owned());
    }
    if !good.is_empty() {
        let program = match kind {
            _ if brew::as_brew() => "brew install",
            Some(BrewKind { cask: true, .. }) => "ferro brew install --cask",
            Some(BrewKind { formula: true, .. }) => "ferro brew install --formula",
            Some(_) => "ferro brew install",
            None => "ferro install",
        };
        refused.push(format!(
            "The rest can be installed: `{program} {}`",
            good.join(" ")
        ));
    }
    refused
}

/// Whether it is about one package, rather than about the machine or the network.
fn is_of_one(error: &Error) -> bool {
    match error {
        Error::Homebrew(error) => matches!(
            &**error,
            BrewError::Missing { .. }
                | BrewError::Unavailable { .. }
                | BrewError::Dependency { .. }
                | BrewError::Cask { .. }
        ),
        Error::Registry(ferro_core::RegistryError::NotFound { .. }) => true,
        _ => false,
    }
}

/// Whether both say the same thing: that something needed is refused is said once.
fn is_same(one: &Error, other: &Error) -> bool {
    if let (Error::Homebrew(one), Error::Homebrew(other)) = (one, other)
        && let (BrewError::Dependency { name: one, .. }, BrewError::Dependency { name: other, .. }) =
            (&**one, &**other)
    {
        return one == other;
    }
    one.to_string() == other.to_string()
}

/// Whether it could be installed by itself: nothing is done.
fn alone(ferro: &Ferro, kind: Option<&BrewKind>, name: &str, out: &Output) -> Result<(), Error> {
    let theirs = match kind {
        Some(_) => Some(name.to_owned()),
        None if !ferro.brew_enabled() => None,
        None => match ferro.brew_called(name)? {
            Some(name) => Some(name),
            None => ferro.brew_takes(name)?,
        },
    };
    let Some(name) = theirs else {
        ferro.plan_install(&[Target::parse(name)?], InstallOptions::default())?;
        return Ok(());
    };
    let names = std::slice::from_ref(&name);
    let (packages, casks) = cask::split(ferro, names, kind.unwrap_or(&BrewKind::default()))?;
    if !packages.is_empty() {
        ferro.brew_plan(&packages, Mode::Install)?;
    }
    if !casks.is_empty() {
        let look = Asked {
            dry_run: true,
            ..Asked::default()
        };
        cask::planned(ferro, &casks, Mode::Install, &cask::options(&look, out))?;
    }
    Ok(())
}
