//! Coming back to the packages of Homebrew as they were: `ferro rollback`, and the part of
//! `ferro snapshot restore` about them.

use std::process::ExitCode;

use ferro_core::homebrew::BrewError;
use ferro_core::{
    BackBy, BackLeft, BackStep, BrewBack, BrewBackDone, BrewUndo, Error, Ferro, Further,
};
use ferro_model::TransactionRecord;
use serde_json::{Value, json};

use crate::othertap;
use crate::output::{Output, Whose};

/// What `ferro rollback` is asked for.
pub struct Undo<'a> {
    pub package: Option<&'a str>,
    pub transaction: Option<i64>,
    pub all: bool,
    /// Those that are left out.
    pub without: &'a [String],
    pub dry_run: bool,
    pub yes: bool,
}

/// `--without` is about the packages of Homebrew: there are none here.
pub fn only_theirs(without: &[String]) -> Result<(), Error> {
    let Some(name) = without.first() else {
        return Ok(());
    };
    let why = format!("`{name}` is not left out: none of Homebrew's packages is concerned");
    Err(BrewError::Refused(why).into())
}

/// What of Homebrew's a rollback is about, but for what is left out, and whether FERRO's own
/// packages have a part in it. `None`: it is about those alone.
pub fn concerned(ferro: &Ferro, asked: &Undo) -> Result<Option<(BrewBack, bool)>, Error> {
    let Some((back, own)) = whole(ferro, asked)? else {
        return Ok(None);
    };
    Ok(Some((ferro.brew_leave_out(&back, asked.without)?, own)))
}

fn whole(ferro: &Ferro, asked: &Undo) -> Result<Option<(BrewBack, bool)>, Error> {
    if let Some(id) = asked.transaction {
        let which = match asked.all {
            true => BrewUndo::Command(id),
            false => BrewUndo::Operation(id),
        };
        return Ok(match ferro.whose_operation(id, asked.all)? {
            (true, own) => Some((ferro.brew_plan_rollback(&which)?, own)),
            (false, _) => None,
        });
    }
    let named = asked.package;
    let name = named.map(|name| name.strip_prefix("homebrew/").unwrap_or(name));
    let which = match name {
        Some(name) => BrewUndo::Package(name.to_owned()),
        None => BrewUndo::Last,
    };
    let own = match name == named {
        true => ferro.last_undoable(name)?,
        false => None,
    };
    let back = match ferro.brew_plan_rollback(&which) {
        Ok(back) => back,
        // Said about all of them.
        Err(Error::NothingToRollBack | Error::NothingToRollBackFor(_)) if name == named => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let last = |record: &TransactionRecord| Some(record.id) > own.as_ref().map(|own| own.id);
    let together = |record: &TransactionRecord| {
        let own = own.as_ref().and_then(|own| own.batch);
        asked.all && own.is_some() && own == record.batch
    };
    if back.undoes.iter().any(together) {
        return Ok(Some((back, true)));
    }
    Ok(back.undoes.iter().any(last).then_some((back, false)))
}

/// Undoes it. What was asked of FERRO's own packages too is left to the caller, which prints
/// [`Went::json`] afterwards.
pub fn rollback(
    ferro: &mut Ferro,
    back: BrewBack,
    asked: &Undo,
    out: &mut Output,
) -> Result<Went, Error> {
    out.banner();
    let undoes = back.undoes.clone();
    for record in back.undoes.iter().rev() {
        let what = record.action.strip_prefix("brew-");
        out.note(&format!(
            "Undoing #{}: {} {} {} (homebrew)",
            record.id,
            what.unwrap_or(&record.action),
            record.package,
            record.version
        ));
    }
    show(ferro, &back, out)?;
    if asked.dry_run {
        out.note(&out.paint_bold("Dry run: nothing was changed."));
        return Ok(Went::Planned(back));
    }
    if back.changes() && !out.agreed(asked.yes, "Do this?") {
        return Ok(Went::Refused);
    }
    let gone = perform(ferro, back, asked.yes, false, out)?;
    if let Went::Done(back, _) = &gone {
        // The last one is what the others are for.
        let newer = |step: &&BackStep| step.now.is_some() && step.then.is_some();
        let one = back.steps.iter().rfind(newer);
        if let Some(step) = one.filter(|_| undoes.iter().any(|r| r.action == "brew-upgrade")) {
            out.hint(&format!(
                "The next `ferro upgrade` brings the newer version again: `ferro pin {}` keeps this one.",
                step.name
            ));
        }
    }
    Ok(gone)
}

/// How far it went.
pub enum Went {
    /// Only shown.
    Planned(BrewBack),
    Refused,
    Done(BrewBack, BrewBackDone),
}

impl Went {
    /// For `--json`; nothing when it was refused.
    pub fn json(&self) -> Option<Value> {
        let (back, done) = match self {
            Went::Refused => return None,
            Went::Planned(back) => (back, None),
            Went::Done(back, done) => (back, Some(done)),
        };
        let mut said = json!(back);
        said["source"] = json!("homebrew");
        said["dry_run"] = json!(done.is_none());
        said["notes"] = json!(done.map(|done| &done.notes[..]).unwrap_or_default());
        if let Some(done) = done {
            said["steps"] = json!(done.done);
            said["left"] = json!(back.left.iter().chain(&done.left).collect::<Vec<_>>());
        }
        Some(said)
    }

    /// What could not come back makes the command fail: a script is to know it, unless it
    /// asked for that itself.
    pub fn code(&self) -> ExitCode {
        match self {
            Went::Planned(_) => ExitCode::SUCCESS,
            Went::Done(back, done) if back.left.iter().chain(&done.left).all(|l| l.asked) => {
                ExitCode::SUCCESS
            }
            _ => ExitCode::FAILURE,
        }
    }

    /// The same for what `ferro snapshot restore` says at the end. `stays`: none of
    /// Homebrew's was looked at.
    pub fn of_snapshot(&self, stays: bool) -> Whose {
        let (changed, left) = match self {
            Went::Done(back, done) => (
                !done.done.is_empty(),
                !back.left.is_empty() || !done.left.is_empty(),
            ),
            _ => (false, false),
        };
        Whose::Snapshot {
            changed,
            left: left || stays,
        }
    }
}

/// Makes Homebrew's packages those of a snapshot, as `back` says, which was accepted. Those
/// whose file cannot be had are said; with `yes`, the others come back all the same.
pub fn restore(
    ferro: &mut Ferro,
    back: BrewBack,
    yes: bool,
    out: &mut Output,
) -> Result<Went, Error> {
    perform(ferro, back, yes, true, out)
}

/// Does what `back` says, which was accepted. When files cannot be had, nothing changed: it
/// is planned, shown and asked for again without them. With `yes` nobody answers: `go_on`
/// says whether the others come back.
fn perform(
    ferro: &mut Ferro,
    mut back: BrewBack,
    yes: bool,
    go_on: bool,
    out: &mut Output,
) -> Result<Went, Error> {
    loop {
        if back.is_empty() {
            // The history may have to say it.
            let done = ferro.brew_go_back(&back, out)?;
            return Ok(Went::Done(back, done));
        }
        let names = back.steps.iter().map(|step| step.name.clone());
        let went = out.stoppable(names.collect(), |out| ferro.brew_go_back(&back, out));
        let (missing, gone) = match went {
            Ok(done) => {
                show_done(&done, out);
                return Ok(Went::Done(back, done));
            }
            Err(Error::BrewNotHad { missing, gone }) if !yes || (go_on && gone) => (missing, gone),
            Err(error) => return Err(error),
        };
        // What each lacks is said with the plan.
        let names: Vec<&str> = missing.iter().map(|(name, _)| name.as_str()).collect();
        let error = Error::BrewNotHad {
            missing: missing.clone(),
            gone,
        };
        out.warning(&format!(
            "{} cannot come back. Nothing was changed yet; without {}:",
            names.join(", "),
            match names.len() {
                1 => "it",
                _ => "them",
            }
        ));
        back = ferro.brew_plan_without(&back, &missing)?;
        show(ferro, &back, out)?;
        // What comes after goes on without them too: to try again later may be better.
        let asks = back.changes() || (go_on && !gone);
        if !asks && !gone {
            return Err(error);
        }
        if asks && !out.agreed(yes, "Do this?") {
            return Ok(Went::Refused);
        }
    }
}

/// What coming back comes to.
pub fn show(ferro: &Ferro, back: &BrewBack, out: &Output) -> Result<(), Error> {
    for step in &back.steps {
        out.note(&format!("  {}", line(step)));
    }
    for service in &back.services {
        out.note(&format!(
            "  {service} (homebrew), its service started again"
        ));
    }
    if back.finished {
        out.note("It is all undone already: it ended just before that was known.");
    }
    show_left(&back.left, out);
    for warning in &back.warnings {
        out.warning(warning);
    }
    if !back.is_empty() {
        let root = ferro.brew_place()?.prefix.root().display().to_string();
        out.step(&format!("In {root}"));
    }
    if let Some(Further { operation, all }) = &back.further {
        let action = &operation.action;
        out.hint(&format!(
            "What came before is not undone unless you name it: `ferro rollback --transaction {}{}` undoes {} {} {}{}.",
            operation.id,
            if *all { " --all" } else { "" },
            action.strip_prefix("brew-").unwrap_or(action),
            operation.package,
            operation.version,
            if *all { ", and the others of that command" } else { "" },
        ));
    }
    Ok(())
}

fn show_left(left: &[BackLeft], out: &Output) {
    for left in left {
        let stays = match (&left.now, &left.wanted) {
            (Some(now), _) => format!("{} stays at {now}", left.name),
            (None, Some(wanted)) => format!("{} {wanted} does not come back", left.name),
            (None, None) => format!("{} stays as it is", left.name),
        };
        out.warning(&format!("{stays}: {}", left.why));
    }
}

fn line(step: &BackStep) -> String {
    let from = step.from.as_deref().map_or("homebrew", othertap::source);
    let what = match step.application {
        true => format!("{from} cask"),
        false => from.to_owned(),
    };
    let name = &step.name;
    let then = step.then.as_deref().unwrap_or_default();
    let now = step.now.as_deref().unwrap_or_default();
    let mut line = match &step.by {
        BackBy::Switching => format!("{name} {now} → {then} ({what}), which is still here"),
        BackBy::Installing { cached, day } => {
            let mut line = match now {
                "" => format!("{name} {then} ({what}), installed again"),
                now => format!("{name} {now} → {then} ({what})"),
            };
            line.push_str(match cached {
                true => ", from the cache",
                false => ", downloaded",
            });
            if let Some(day) = day {
                line.push_str(&format!(", as Homebrew described it on {day}"));
            }
            line
        }
        BackBy::Removing => format!("{name} {now} ({what}), removed"),
        BackBy::Marking { to } => format!("{name} {now} ({what}): {}", to.join(", ")),
    };
    if !step.also.is_empty() {
        line.push_str(&format!("; {}", step.also.join(", ")));
    }
    for (key, path) in &step.places {
        line.push_str(&format!("; {key}: {path}"));
    }
    line
}

fn show_done(done: &BrewBackDone, out: &Output) {
    for step in &done.done {
        let detail = match (&step.by, &step.now, &step.then) {
            (BackBy::Marking { to }, ..) => to.join(", "),
            (_, Some(now), Some(then)) => format!("{now} → {then}"),
            (_, None, Some(then)) => format!("{then} installed again"),
            (_, now, None) => format!("{} removed", now.as_deref().unwrap_or_default()),
        };
        out.done(&step.name, &detail);
        for (_, note) in done.notes.iter().filter(|(name, _)| *name == step.name) {
            out.note(&format!("    {note}"));
        }
    }
    if !done.done.is_empty() {
        out.summary(done.done.len(), "as before");
    }
    show_left(&done.left, out);
}

/// What `ferro snapshot create` says of Homebrew's: what could not come back.
pub fn doubts(doubts: &[(String, Vec<String>)], out: &Output) {
    for (why, names) in doubts {
        let shown = names.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
        let more = match names.len().checked_sub(8) {
            None | Some(0) => String::new(),
            Some(more) => format!(" and {more} more"),
        };
        out.warning(&format!(
            "{shown}{more} could not be put back from this snapshot once gone or upgraded: {why}"
        ));
    }
}
