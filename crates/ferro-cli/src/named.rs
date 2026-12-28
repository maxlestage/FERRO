//! What is installed, by the name it has at Homebrew: `python@3.14` for FERRO's own
//! `python3.14`. Done once, for all the commands about what is installed.

use ferro_core::{Error, Ferro};

use crate::args::{Command, GraphArgs, QuarantineCommand, ServicesCommand};

/// Gives the packages of FERRO that `command` names under Homebrew's name their own.
pub fn own(ferro: &Ferro, command: &mut Command) -> Result<(), Error> {
    let called = |name: &mut String| -> Result<(), Error> {
        if let Some(own) = ferro.own_called(name)? {
            *name = own;
        }
        Ok(())
    };
    // What these do to another package than the one that is meant cannot be made good, or is not
    // seen: they refuse a name that can be that of two.
    let alone = |name: &mut String| -> Result<(), Error> {
        if let Some(own) = ferro.own_alone(name)? {
            *name = own;
        }
        Ok(())
    };
    match command {
        Command::Uninstall { packages, .. } => several(packages, alone),
        Command::Upgrade { packages, .. }
        | Command::Audit { packages, .. }
        | Command::Sbom { packages, .. }
        | Command::Watch { packages, .. }
        | Command::Reproduce { packages, .. }
        | Command::Graph(GraphArgs { packages, .. }) => several(packages, called),
        Command::Verify {
            packages, package, ..
        } => {
            packages.append(package);
            several(packages, called)
        }
        Command::Pin { package }
        | Command::Unpin { package }
        | Command::Versions { package }
        | Command::Switch { package, .. }
        | Command::Services {
            command:
                ServicesCommand::Info { package }
                | ServicesCommand::Start { package }
                | ServicesCommand::Stop { package }
                | ServicesCommand::Restart { package },
        } => called(package),
        Command::Why { package, .. }
        | Command::Quarantine {
            command:
                Some(QuarantineCommand::Inspect { package } | QuarantineCommand::Restore { package }),
            ..
        }
        | Command::Quarantine {
            command: None,
            package: Some(package),
            ..
        } => alone(package),
        Command::Rollback {
            package: Some(package),
            ..
        } => {
            if let Some(own) = ferro.own_undone(package)? {
                *package = own;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Each one, once: both of its names may have been given.
fn several(
    names: &mut Vec<String>,
    mut called: impl FnMut(&mut String) -> Result<(), Error>,
) -> Result<(), Error> {
    for at in (0..names.len()).rev() {
        let given = names[at].clone();
        called(&mut names[at])?;
        if names[at] != given && names.iter().filter(|n| **n == names[at]).count() > 1 {
            names.remove(at);
        }
    }
    Ok(())
}
