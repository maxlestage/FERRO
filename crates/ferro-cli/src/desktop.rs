//! `ferro desktop`: installs FERRO Desktop, keeps it up to date, opens it.

use std::process::ExitCode;

use ferro_core::{DesktopInstalled, Error, Ferro, Signer};
use serde_json::json;

use crate::output::Output;

pub struct Asked {
    pub check: bool,
    pub remove: bool,
    pub open: bool,
    pub yes: bool,
}

pub fn run(ferro: &Ferro, asked: Asked, out: &mut Output) -> Result<ExitCode, Error> {
    if asked.remove {
        return remove(ferro, asked.yes, out);
    }
    let here = ferro.desktop();
    // The one that goes with this FERRO is there: nothing to ask of the network.
    if !asked.check
        && let Some(here) = &here
        && here.version == ferro_core::VERSION
    {
        return open(ferro, here, None, asked.open, out);
    }
    let (published, newer) = match (ferro.desktop_check(&Ferro::self_sources()), &here) {
        (Ok(found), _) => found,
        // The one here does without the network.
        (Err(error), Some(here)) if !asked.check => {
            out.warning(&error.to_string());
            return open(ferro, here, None, asked.open, out);
        }
        (Err(error), _) => return Err(error),
    };
    if asked.check {
        if out.json {
            out.json(&json!({ "installed": here, "published": published, "newer": newer }));
        } else {
            let here = here.map_or("is not installed".to_owned(), |h| {
                format!("{} here", h.version)
            });
            out.line(&format!(
                "FERRO Desktop {here}; {} published at {}",
                published.version, published.source
            ));
            out.line(match newer {
                true => "`ferro desktop` installs it.",
                false => "It is up to date.",
            });
        }
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(here) = here.as_ref().filter(|_| !newer) {
        return open(ferro, here, None, asked.open, out);
    }
    if !out.json {
        let from = here.as_ref().map(|here| format!("{} → ", here.version));
        out.line(&format!(
            "FERRO Desktop {}{} (from {}), a window on the packages of this machine",
            from.unwrap_or_default(),
            published.version,
            published.source
        ));
    }
    match &here {
        // Without it, the one here is opened as it is.
        Some(here) if !asked.yes && !out.ask("Update it?") => {
            return open(ferro, here, None, asked.open, out);
        }
        None if !out.agreed(asked.yes, "Install it?") => return Ok(ExitCode::FAILURE),
        _ => {}
    }
    let engine = crate::in_use()?;
    let installed = ferro.desktop_install(&published, &Signer::default(), &engine)?;
    if !out.json {
        told(&installed, out);
    }
    open(ferro, &installed.desktop, Some(&installed), asked.open, out)
}

/// Opens it when it is asked, and says all that was done, with `--json`.
fn open(
    ferro: &Ferro,
    desktop: &ferro_core::Desktop,
    installed: Option<&DesktopInstalled>,
    asked: bool,
    out: &Output,
) -> Result<ExitCode, Error> {
    if asked {
        ferro.desktop_open(desktop, &crate::in_use()?)?;
    }
    if out.json {
        out.json(&json!({ "desktop": desktop, "installed": installed, "opened": asked }));
    } else if asked {
        out.line(&format!("FERRO Desktop {} is open.", desktop.version));
    } else if installed.is_none() {
        out.line(&format!(
            "FERRO Desktop {} is in {}.",
            desktop.version,
            desktop.path.display()
        ));
    }
    Ok(ExitCode::SUCCESS)
}

fn remove(ferro: &Ferro, yes: bool, out: &Output) -> Result<ExitCode, Error> {
    if !out.agreed(yes, "Take FERRO Desktop away? The packages stay.") {
        return Ok(ExitCode::FAILURE);
    }
    let removed = ferro.desktop_remove()?;
    if out.json {
        out.json(&json!({ "removed": removed }));
    } else {
        match &removed {
            Some(path) => out.done("FERRO Desktop", &format!("removed ({})", path.display())),
            None => out.line("FERRO Desktop is not installed."),
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// After an update of FERRO: the window that goes with it, when there is one here.
pub fn follow(ferro: &Ferro, engine: &std::path::Path) -> Option<Result<DesktopInstalled, Error>> {
    ferro.desktop()?;
    match ferro.desktop_check(&Ferro::self_sources()) {
        Ok((_, false)) => None,
        Ok((published, true)) => {
            Some(ferro.desktop_install(&published, &Signer::default(), engine))
        }
        Err(error) => Some(Err(error)),
    }
}

pub fn told(installed: &DesktopInstalled, out: &Output) {
    out.done(
        "FERRO Desktop",
        &format!(
            "{} installed in {}: SHA-256 checked, signed by {} (logged {})",
            installed.desktop.version,
            installed.desktop.path.display(),
            installed.attestation,
            ferro_model::format_date(installed.attestation.logged_at)
        ),
    );
}
