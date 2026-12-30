//! `ferro brew services`: the packages that run in the background, as `brew services` says it.

use std::process::ExitCode;

use ferro_core::homebrew::BrewError;
use ferro_core::homebrew::service::State;
use ferro_core::{BrewService, Error, Ferro, ServiceAction};
use serde_json::{Value, json};

use crate::args::{BrewServicesCommand, BrewServicesNamed};
use crate::brew::as_brew;
use crate::output::Output;

pub fn run(
    ferro: &mut Ferro,
    command: Option<&BrewServicesCommand>,
    out: &Output,
) -> Result<ExitCode, Error> {
    let (which, action, what) = match command {
        None | Some(BrewServicesCommand::List) => {
            let services = ferro.brew_services()?;
            list(&services, out);
            return Ok(ExitCode::SUCCESS);
        }
        Some(BrewServicesCommand::Info { which }) => {
            info(ferro, which, out)?;
            return Ok(ExitCode::SUCCESS);
        }
        Some(BrewServicesCommand::Cleanup) => return cleanup(ferro, out),
        Some(BrewServicesCommand::Start { which }) => (which, ServiceAction::Start, "started"),
        Some(BrewServicesCommand::Run { which }) => (which, ServiceAction::Run, "running"),
        Some(BrewServicesCommand::Stop { which, keep: false }) => {
            (which, ServiceAction::Stop, "stopped")
        }
        Some(BrewServicesCommand::Stop { which, .. } | BrewServicesCommand::Kill { which }) => {
            (which, ServiceAction::Kill, "stopped until the next login")
        }
        Some(BrewServicesCommand::Restart { which }) => {
            (which, ServiceAction::Restart, "started again")
        }
    };
    let names = named(ferro, which, action, out)?;
    if names.is_empty() {
        out.hint("There is no such service.");
    }
    let mut done = Vec::new();
    let mut failed = None;
    let as_brew = as_brew() && !out.json;
    for name in &names {
        let before = match as_brew {
            true => label(ferro, name),
            false => None,
        };
        let stops = match action {
            ServiceAction::Stop => before.is_some(),
            action => action == ServiceAction::Restart,
        };
        if as_brew && stops {
            out.note(&format!("Stopping `{name}`... (might take a while)"));
        }
        let messages = match ferro.brew_service(name, action) {
            Ok(messages) => messages,
            // One that fails does not keep the others from it.
            Err(error) if names.len() > 1 => {
                if let Some(before) = failed.replace(error) {
                    out.error(&before);
                }
                continue;
            }
            Err(error) => return Err(error),
        };
        let Some(messages) = messages else {
            out.warning(&match as_brew {
                true => format!("Service `{name}` is not started."),
                false => format!("{name} is not started: there is nothing to stop"),
            });
            done.push(json!({ "name": name, "action": "not started" }));
            continue;
        };
        for message in messages {
            out.note(&message);
        }
        if as_brew {
            // One that is stopped is no longer registered.
            let label = label(ferro, name).or(before);
            let label = label.unwrap_or_else(|| name.clone());
            let what = match action {
                ServiceAction::Start | ServiceAction::Restart => "started",
                ServiceAction::Run => "ran",
                ServiceAction::Stop => "stopped",
                ServiceAction::Kill => "killed",
            };
            out.note(&format!(
                "==> Successfully {what} `{name}` (label: {label})"
            ));
        } else if !out.json {
            out.done(name, what);
        }
        done.push(json!({ "name": name, "action": what }));
    }
    match done.as_slice() {
        _ if !out.json => {}
        [one] if names.len() == 1 => out.json(one),
        several => out.json(&several),
    }
    failed.map_or(Ok(ExitCode::SUCCESS), Err)
}

/// Those that are meant. With `--all`, what is stopped is what is there to stop, and what is
/// started again what was started.
fn named(
    ferro: &Ferro,
    which: &BrewServicesNamed,
    action: ServiceAction,
    out: &Output,
) -> Result<Vec<String>, Error> {
    if !which.all {
        return Ok(which.packages.clone());
    }
    let mut services = ferro.brew_services()?;
    services.retain(|service| match action {
        ServiceAction::Start | ServiceAction::Run => true,
        _ => service.registered.is_some() || service.state != State::NotRegistered,
    });
    if action == ServiceAction::Stop {
        // As Homebrew, which leaves them: only root stops them.
        services.retain(|service| {
            let of_root = service.registered.as_ref().is_some_and(|r| r.root);
            if of_root {
                out.hint(&format!(
                    "{} was started by root, and goes on.",
                    service.name
                ));
            }
            !of_root
        });
    }
    Ok(services.into_iter().map(|service| service.name).collect())
}

fn list(services: &[BrewService], out: &Output) {
    if out.json {
        let services: Vec<Value> = services.iter().map(json_of).collect();
        out.json(&services);
        return;
    }
    if services.is_empty() {
        out.hint("No installed package of Homebrew runs in the background.");
        return;
    }
    if !as_brew() {
        for service in services {
            out.line(&format!("{:<20} {}", service.name, service.state));
        }
        return;
    }
    // The columns scripts look at.
    let width = |least: usize, of: &dyn Fn(&BrewService) -> usize| {
        services.iter().map(of).max().unwrap_or(0).max(least)
    };
    let names = width(4, &|service| service.name.len());
    let states = width(6, &|service| status(service).len());
    let users = width(4, &|service| user(service).len());
    let row = |cells: [&str; 4]| {
        let [name, status, user, file] = cells;
        let row = format!("{name:<names$} {status:<states$} {user:<users$} {file}");
        out.line(row.trim_end());
    };
    row(["Name", "Status", "User", "File"]);
    for service in services {
        let file = service.registered.as_ref().map(|r| r.file.display());
        let file = file.map(|file| file.to_string()).unwrap_or_default();
        row([&service.name, status(service), &user(service), &file]);
    }
}

fn info(ferro: &Ferro, which: &BrewServicesNamed, out: &Output) -> Result<(), Error> {
    let mut services = ferro.brew_services()?;
    // As Homebrew, for the programs that ask before they start anything.
    let mut without = Vec::new();
    if !which.all {
        let mut found = Vec::new();
        for name in &which.packages {
            let name = ferro.brew_name(name)?;
            let service = services.iter().find(|service| service.name == name);
            if service.is_none() && out.json && as_brew() {
                without.push(json!({
                    "name": name, "service_name": null, "running": false, "loaded": false,
                    "schedulable": false, "pid": null, "exit_code": null, "user": null,
                    "status": "none", "file": null, "registered": false,
                }));
                continue;
            }
            found.push(service.cloned().ok_or_else(|| {
                BrewError::Service(match ferro.brew_installed(&name) {
                    Ok(None) => format!("{name} is not installed"),
                    _ => format!("{name} does not run in the background"),
                })
            })?);
        }
        services = found;
    }
    if out.json {
        let services = services.iter().map(json_of);
        out.json(&services.chain(without).collect::<Vec<_>>());
        return Ok(());
    }
    for (at, service) in services.iter().enumerate() {
        if at > 0 {
            out.line("");
        }
        out.line(&format!("{} {}", service.name, service.version));
        let row = |what: &str, value: &str| out.line(&format!("  {what:<14}{value}"));
        row("State", &service.state.to_string());
        row(
            "At login",
            match &service.registered {
                Some(registered) if registered.root => "started by root, when the machine is",
                Some(_) => "started",
                None => "not started",
            },
        );
        if service.timed {
            row("Runs", "at given times");
        }
        if service.root {
            row("Needs", "to be started by root");
        }
        if let Some(registered) = &service.registered {
            row("File", &registered.file.display().to_string());
        }
    }
    Ok(())
}

fn cleanup(ferro: &mut Ferro, out: &Output) -> Result<ExitCode, Error> {
    let (gone, left) = ferro.brew_services_cleanup()?;
    if out.json {
        let left: Vec<String> = left.iter().map(ToString::to_string).collect();
        out.json(&json!({ "removed": gone, "left": left }));
    } else {
        for name in &gone {
            out.done(name, "is gone: it is no longer started");
        }
        if gone.is_empty() && left.is_empty() {
            out.hint("Every service is that of an installed package.");
        }
    }
    let good = left.is_empty();
    left.iter().for_each(|error| out.error(error));
    Ok(match good {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    })
}

/// In a word, as Homebrew says it.
fn status(service: &BrewService) -> &'static str {
    match service.state {
        State::NotRegistered => "none",
        State::Stopped => "stopped",
        State::Running { .. } => "started",
        State::Scheduled => "scheduled",
        State::Failed { .. } => "error",
        State::Unknown(_) => "unknown",
    }
}

/// Whose it is, when it is there.
fn user(service: &BrewService) -> String {
    match &service.registered {
        Some(registered) if registered.root => "root".to_owned(),
        None if service.state == State::NotRegistered => String::new(),
        _ => std::env::var("USER").unwrap_or_default(),
    }
}

/// With the words of `brew services list --json` too.
pub fn json_of(service: &BrewService) -> Value {
    let user = Some(user(service)).filter(|user| !user.is_empty());
    let registered = service.registered.as_ref();
    // Homebrew gives the file of the package too, and the name it would have.
    let own = service.file.as_ref().filter(|_| as_brew());
    let own_name = own.and_then(|file| file.file_stem()?.to_str());
    json!({
        "package": service.name,
        "version": service.version,
        "state": service.state.to_string(),
        "file": registered.map(|r| &r.file).or(own),
        "timed": service.timed,
        "root": service.root,
        "source": "homebrew",
        "name": service.name,
        "status": status(service),
        "user": user,
        "running": matches!(service.state, State::Running { .. }),
        "schedulable": service.timed,
        "service_name": registered.map(|r| r.label.as_str()).or(own_name),
        "loaded": !matches!(service.state, State::NotRegistered | State::Stopped),
        "registered": service.registered.is_some(),
        "pid": match service.state {
            State::Running { pid } => Some(pid),
            _ => None,
        },
        "exit_code": match service.state {
            State::Failed { code } => Some(code),
            State::Running { .. } | State::Scheduled => Some(0),
            _ => None,
        },
    })
}

/// What the system calls a service that is registered.
fn label(ferro: &Ferro, name: &str) -> Option<String> {
    let services = ferro.brew_services().ok()?;
    let service = services.into_iter().find(|service| service.name == name)?;
    Some(service.registered?.label)
}
