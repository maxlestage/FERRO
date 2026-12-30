//! The applications, fonts and commands of Homebrew (its "casks"), for the commands
//! that are about packages too.

use ferro_core::homebrew::caskroom::plain;
use ferro_core::homebrew::plan::Mode;
use ferro_core::homebrew::survey::Cask;
use ferro_core::homebrew::{BrewError, Consent, Lookup, valid_name};
use ferro_core::{
    BundleCask, BundleGap, BundleNeeds, CaskDone, CaskInfo, CaskOptions, CaskOutdated, CaskPlan,
    Error, Ferro, Kind,
};
use serde_json::{Value, json};

use crate::args::BrewKind;
use crate::brew::{self, Accepted, Agreed, Asked, Removal};
use crate::brewsay;
use crate::othertap;
use crate::output::{Coming, NOTHING_NEWER, Output};

/// The names of packages, and those of casks. A name both have is the package, as for
/// Homebrew, unless `--cask` says otherwise.
pub fn split(
    ferro: &Ferro,
    names: &[String],
    kind: &BrewKind,
) -> Result<(Vec<String>, Vec<String>), Error> {
    if kind.cask {
        return Ok((Vec::new(), names.to_vec()));
    }
    let (mut packages, mut casks) = (Vec::new(), Vec::new());
    for name in names {
        match !kind.formula && is_cask(ferro, name)? {
            // `homebrew/name` is said of both.
            true => casks.push(match of_homebrew(name) {
                Some(token) => format!("homebrew/cask/{token}"),
                None => name.clone(),
            }),
            false => packages.push(name.clone()),
        }
    }
    Ok((packages, casks))
}

/// What `homebrew/name` names, in the catalog of Homebrew.
fn of_homebrew(name: &str) -> Option<&str> {
    name.strip_prefix("homebrew/").filter(|n| valid_name(n))
}

fn is_cask(ferro: &Ferro, name: &str) -> Result<bool, Error> {
    if name.starts_with("homebrew/cask/") {
        return Ok(true);
    }
    if let Some(short) = of_homebrew(name) {
        // One that is here can be gone from the catalog.
        return Ok(installed(ferro, name)?
            || (ferro.brew_installed(name)?.is_none() && in_catalog(ferro, short)?));
    }
    if ferro_core::full_name(name).is_some() {
        let here = installed(ferro, name)? || ferro.brew_installed(name)?.is_some();
        return match here {
            true => installed(ferro, name),
            // Its tap says it.
            false => Ok(ferro.brew_tap_kind(name)? == Some(ferro_core::Kind::Cask)),
        };
    }
    if !valid_name(name) || ferro.brew_installed(name)?.is_some() {
        return Ok(false);
    }
    if ferro.cask_installed(name)?.is_some() {
        return Ok(true);
    }
    in_catalog(ferro, name)
}

/// Whether Homebrew's catalog has an application of this name, and no package.
fn in_catalog(ferro: &Ferro, name: &str) -> Result<bool, Error> {
    Ok(match ferro.brew_index()?.resolve(name)? {
        Lookup::Formula(_) | Lookup::Renamed { .. } => false,
        Lookup::Cask(_) => true,
        Lookup::Unknown => ferro.cask_has(name)?,
    })
}

/// Whether `name` is an installed application, and no installed package.
pub fn installed(ferro: &Ferro, name: &str) -> Result<bool, Error> {
    let is_name = valid_name(name) || of_homebrew(name).is_some();
    Ok((is_name || ferro_core::full_name(name).is_some())
        && ferro.brew_installed(name)?.is_none()
        && ferro.cask_installed(name)?.is_some())
}

/// Among names of installed things.
pub fn split_installed(
    ferro: &Ferro,
    names: &[String],
    kind: &BrewKind,
) -> Result<(Vec<String>, Vec<String>), Error> {
    let (mut packages, mut casks) = (Vec::new(), Vec::new());
    for name in names {
        let cask = kind.cask
            || name.starts_with("homebrew/cask/")
            || (!kind.formula && installed(ferro, name)?);
        if cask { &mut casks } else { &mut packages }.push(name.clone());
    }
    Ok((packages, casks))
}

/// The applications that run something their user has to accept: programs of their vendors,
/// and what only an administrator can do. With what they run, that of the version that is
/// taken away first.
fn vendors(plan: &CaskPlan) -> Accepted {
    let steps = plan.steps.iter().filter_map(|step| {
        let consent = step.consent.as_ref()?;
        Some((step.cask.token.clone(), consent.clone()))
    });
    steps.collect()
}

/// Whether all that an application runs is among what was accepted.
fn is_agreed(agreed: &Accepted, (name, consent): (&str, &Consent)) -> bool {
    let own = agreed.iter().filter(|(of, _)| of == name);
    consent.beyond(own.map(|(_, accepted)| accepted)).is_none()
}

fn are_agreed(agreed: &Accepted, plan: &CaskPlan) -> bool {
    let mut all = vendors(plan).into_iter();
    all.all(|(name, consent)| is_agreed(agreed, (&name, &consent)))
}

/// Says what a list of applications run, `allowed` or not, before it is.
fn show_consents<'a>(
    consents: impl Iterator<Item = (&'a str, &'a Consent)>,
    allowed: bool,
    say: impl Fn(&str),
) {
    let (mut vendor, mut root) = (false, false);
    for (name, consent) in consents {
        let removes = consent.commands.is_empty();
        let parts = [
            (
                &consent.removal,
                match removes {
                    true => format!("take {name} away"),
                    false => format!("take the version of {name} that is there away first"),
                },
            ),
            (&consent.commands, format!("install {name}")),
        ];
        for (commands, what) in parts.iter().filter(|(commands, _)| !commands.is_empty()) {
            say(&match (allowed, consent.needed) {
                (true, _) => format!("To {what}, FERRO runs:"),
                (false, true) => {
                    format!("To {what}, FERRO runs, once accepted (with `--yes` here):")
                }
                (false, false) => {
                    format!("To {what}, nobody can be asked: this is left for you to type:")
                }
            });
            for command in *commands {
                say(&format!("    {command}"));
            }
        }
        vendor |= consent.vendor;
        root |= consent.vendor && consent.runs().iter().any(|c| c.starts_with("sudo "));
    }
    if vendor {
        say(&format!(
            "FERRO does not see what the program of a vendor does, and cannot undo it.{}",
            match root {
                true => " With `sudo`, it has the rights of the administrator.",
                false => "",
            }
        ));
    }
}

/// Says what the applications of a plan run; not again for those that are `agreed` already.
fn show_runs(plan: &CaskPlan, agreed: &Accepted, allowed: bool, say: impl Fn(&str)) {
    let steps = plan.steps.iter().filter_map(|step| {
        let (name, consent) = (step.cask.token.as_str(), step.consent.as_ref()?);
        (!is_agreed(agreed, (name, consent))).then_some((name, consent))
    });
    show_consents(steps, allowed, say);
}

/// Asks before any of that is run, but for those that are `agreed` already. Nobody can be
/// asked: what is needed was refused, and the rest is left to type.
fn accepts(plan: &CaskPlan, agreed: &Accepted, out: &Output) -> bool {
    if are_agreed(agreed, plan) {
        return true;
    }
    show_runs(plan, agreed, out.can_ask(), |line| out.line(line));
    !out.can_ask() || out.ask("Go on?")
}

/// With these options, only what was accepted is run, when somebody was asked.
fn only(options: &CaskOptions, plan: &CaskPlan, yes: bool, out: &Output) -> CaskOptions {
    CaskOptions {
        accepted: (!yes && out.can_ask()).then(|| vendors(plan)),
        ..options.clone()
    }
}

/// Has accepted, before anything of a command is done, what the applications run.
/// Not accepted, nothing is installed; the rest of an upgrade goes on.
pub fn agree(
    ferro: &Ferro,
    plan: &CaskPlan,
    mode: Mode,
    agreed: &mut Agreed,
    out: &Output,
) -> Result<(), Error> {
    agreed.vendors = vendors(plan);
    if agreed.vendors.is_empty() {
        return Ok(());
    }
    show_plan(ferro, plan, None, Runs::Asked, out)?;
    if accepts(plan, &Accepted::new(), out) {
        return Ok(());
    }
    if mode == Mode::Upgrade {
        out.warning("the applications stay as they are: `--yes` accepts what they run");
        agreed.declined = true;
        return Ok(());
    }
    Err(BrewError::Refused(
        "nothing was installed: what the applications run is to be accepted (`--yes` accepts)"
            .to_owned(),
    )
    .into())
}

/// Says how to allow what was refused because nobody could be asked.
fn how(error: Error, consent: bool) -> Error {
    let allowing = |why: String| format!("{why}. Type the command in a terminal, or add --yes");
    match error {
        Error::Homebrew(refused) if !consent => match *refused {
            BrewError::Refused(why) if why.contains("not allowed") => {
                BrewError::Refused(allowing(why)).into()
            }
            BrewError::Unavailable { name, reason } if reason.contains("not allowed") => {
                let reason = allowing(reason);
                BrewError::Unavailable { name, reason }.into()
            }
            BrewError::Dependency { name, of, reason } if reason.contains("not allowed") => {
                let reason = allowing(reason);
                BrewError::Dependency { name, of, reason }.into()
            }
            other => other.into(),
        },
        Error::CasksPartly { done, failed, what } => {
            let failed = failed.into_iter();
            Error::CasksPartly {
                failed: failed
                    .map(|(name, why)| (name, how(why, consent)))
                    .collect(),
                done,
                what,
            }
        }
        other => other,
    }
}

/// Shows what was done all the same when only some of the applications failed.
fn partly(error: Error, verb: &str, out: &Output) -> Error {
    if let Error::CasksPartly { done, .. } = &error {
        show_done(done, verb, out);
    }
    error
}

/// What it comes to. What it takes that nobody can allow is refused here, before anything.
pub fn planned(
    ferro: &Ferro,
    names: &[String],
    mode: Mode,
    options: &CaskOptions,
) -> Result<CaskPlan, Error> {
    let plan = ferro.cask_plan(names, mode, options);
    plan.map_err(|error| how(error, options.administrator))
}

/// What a plan installs: the packages, then the applications.
fn installs(plan: &CaskPlan) -> Vec<String> {
    let mut names = brew::step_names(&plan.packages);
    let casks = plan.steps.iter().map(|step| &step.cask);
    names.extend(casks.map(|cask| format!("{} {}", cask.token, cask.version)));
    names
}

/// What installing an application of a Brewfile comes to. `failed` has why it cannot be: that
/// does not keep the others back. One that only waits for an answer nobody can give is refused.
fn planned_of_a_bundle(
    ferro: &Ferro,
    cask: &BundleCask,
    yes: bool,
    failed: &mut Vec<BundleGap>,
    out: &Output,
) -> Result<Option<(CaskPlan, CaskOptions)>, Error> {
    let consent = yes || out.can_ask();
    let with = |consent| CaskOptions {
        administrator: consent,
        vendor_programs: consent,
        ..CaskOptions::default()
    };
    match ferro.brew_bundle_cask(cask, &with(consent)) {
        Ok(planned) => Ok(Some(planned)),
        Err(error) if !consent && ferro.brew_bundle_cask(cask, &with(true)).is_ok() => {
            Err(how(error, consent))
        }
        Err(error) => {
            failed.push(left_out(cask, &error));
            Ok(None)
        }
    }
}

fn left_out(cask: &BundleCask, why: &Error) -> BundleGap {
    BundleGap {
        line: cask.line,
        what: format!("{} is not installed: {why}", cask.name),
        possible: false,
    }
}

/// Has accepted, before anything of a Brewfile is installed, what each of its applications
/// runs. One of which it is not is left out, with those that need it.
pub fn agree_bundle(
    ferro: &Ferro,
    needs: &BundleNeeds,
    yes: bool,
    out: &Output,
) -> Result<Agreed, Error> {
    let mut agreed = Agreed::default();
    for cask in &needs.casks {
        let name = &cask.name;
        let Some((plan, _)) = &planned_of_a_bundle(ferro, cask, yes, &mut agreed.failed, out)?
        else {
            continue;
        };
        let asked = vendors(plan);
        if yes || asked.is_empty() {
            continue;
        }
        // Another one can need the same.
        match agreed.of(name, plan) {
            Some(true) => continue,
            Some(false) => {
                agreed.refused.push(name.clone());
                continue;
            }
            None => show_plan(ferro, plan, None, Runs::Asked, out)?,
        }
        if accepts(plan, &agreed.vendors, out) {
            agreed.vendors.extend(asked);
        } else {
            agreed.refused.push(name.clone());
            let new = asked.into_iter();
            let new = new.filter(|(name, consent)| !is_agreed(&agreed.vendors, (name, consent)));
            agreed.kept_out.push(new.map(|(name, _)| name).collect());
        }
    }
    Ok(agreed)
}

impl Agreed {
    pub fn has_failed(&self, name: &str) -> bool {
        let start = format!("{name} is not installed: ");
        self.failed.iter().any(|gap| gap.what.starts_with(&start))
    }

    /// Whether what `plan` does for the application `name` was accepted; `None`: nobody was
    /// asked about all of it.
    fn of(&self, name: &String, plan: &CaskPlan) -> Option<bool> {
        let vendors = vendors(plan);
        let is_there = |name: &String| vendors.iter().any(|(of, _)| of == name);
        let brings = |kept: &Vec<String>| kept.iter().all(is_there);
        if self.refused.contains(name) || self.kept_out.iter().any(brings) {
            return Some(false);
        }
        (are_agreed(&self.vendors, plan) && !vendors.is_empty()).then_some(true)
    }
}

/// Installs the applications of a Brewfile.
pub fn bundle(
    ferro: &mut Ferro,
    needs: &BundleNeeds,
    yes: bool,
    agreed: &mut Agreed,
    out: &mut Output,
) -> Result<Vec<CaskDone>, Error> {
    let mut done = Vec::new();
    let casks = needs.casks.iter();
    let casks: Vec<&BundleCask> = casks
        .filter(|cask| !agreed.has_failed(&cask.name))
        .collect();
    // Said again when its turn comes, if it still cannot be.
    let mut later = Vec::new();
    let of = |cask: &&BundleCask| planned_of_a_bundle(ferro, cask, yes, &mut later, out);
    let plans = casks.iter().map(of).collect::<Result<Vec<_>, _>>()?;
    for (at, wanted) in casks.into_iter().enumerate() {
        let name = &wanted.name;
        let after = |at: usize| {
            let plans = plans[at..].iter().flatten();
            plans.flat_map(|(plan, _)| installs(plan)).collect()
        };
        out.then(after(at));
        out.go_on()?;
        out.then(after(at + 1));
        // Those before it can have brought what it needs, or itself.
        let now = planned_of_a_bundle(ferro, wanted, yes, &mut agreed.failed, out)?;
        let Some((plan, options)) = &now else {
            continue;
        };
        // Shown when it was asked about.
        let answered = agreed.of(name, plan);
        if answered.is_none() {
            show_plan(ferro, plan, None, Runs::unless(yes), out)?;
        }
        if !yes && !answered.unwrap_or_else(|| accepts(plan, &agreed.vendors, out)) {
            out.line(&format!("{name} was not installed."));
            agreed.refused.push(name.clone());
            continue;
        }
        let options = only(options, plan, yes, out);
        out.coming(coming(plan));
        let installed = out
            .stoppable(installs(plan), |out| {
                ferro.cask_install(plan, &options, out)
            })
            .map_err(|error| partly(error, "installed", out));
        let installed = match installed {
            Err(error) if !matches!(error, Error::Stopped { .. }) => {
                agreed.failed.push(left_out(wanted, &error));
                continue;
            }
            installed => installed?,
        };
        show_done(&installed, "installed", out);
        done.extend(installed);
    }
    Ok(done)
}

/// What was agreed to, to install or upgrade casks.
pub fn options(asked: &Asked, out: &Output) -> CaskOptions {
    // To look at what would be done, nobody has to accept it.
    let consent = asked.yes || asked.dry_run || out.can_ask();
    CaskOptions {
        adopt: asked.adopt,
        replace: asked.force,
        greedy: asked.greedy,
        needed: asked.as_dependency,
        require_digest: asked.require_sha,
        places: asked.places.clone(),
        administrator: consent,
        vendor_programs: consent,
        accepted: None,
        no_sudo: false,
        leave_open: asked.leave_open,
        no_commands: asked.no_binaries,
        commands: asked.binaries,
        zap: false,
        unpin: false,
    }
}

/// Installs or upgrades casks. Returns what is said with `--json`. `alone`: without any
/// package, of which something was said before.
pub fn install(
    ferro: &mut Ferro,
    names: &[String],
    mode: Mode,
    asked: &Asked,
    alone: bool,
    out: &mut Output,
) -> Result<Value, Error> {
    let (dry_run, yes) = (asked.dry_run, asked.yes);
    let options = options(asked, out);
    let plan = planned(ferro, names, mode, &options)?;
    let agreed = asked.agreed.as_ref().filter(|a| !a.vendors.is_empty());
    if agreed.is_some_and(|agreed| agreed.declined) {
        return Ok(json!({ "plan": steps_json(&plan), "installed": [] }));
    }
    // What changed since is asked about again.
    let vendors = agreed.map(|agreed| agreed.vendors.clone());
    let agreed = vendors
        .as_ref()
        .is_some_and(|agreed| are_agreed(agreed, &plan));
    if !agreed {
        let runs = match dry_run {
            true => Runs::Told(yes || out.can_ask()),
            false => Runs::unless(yes),
        };
        show_plan(ferro, &plan, dry_run.then_some(mode), runs, out)?;
    }
    let mut done = Vec::new();
    if !dry_run {
        if !yes && !agreed && !accepts(&plan, &vendors.unwrap_or_default(), out) {
            out.line("Nothing was changed.");
            return Ok(json!({ "plan": steps_json(&plan), "installed": [] }));
        }
        let options = only(&options, &plan, yes, out);
        out.coming(coming(&plan));
        done = out
            .stoppable(installs(&plan), |out| {
                ferro.cask_install(&plan, &options, out)
            })
            .map_err(|error| partly(how(error, options.administrator), "installed", out))?;
        show_done(&done, "installed", out);
        if done.is_empty() && mode == Mode::Upgrade && plan.already.is_empty() {
            // What is over is told once, with the packages when they are upgraded too.
            let over = ferro.on_their_way_out().unwrap_or_default();
            let mut over = over.iter().filter(|p| p.kind == Kind::Cask);
            match (over.any(|p| p.retired.is_over()), alone) {
                (false, _) => {
                    let kind = BrewKind {
                        cask: true,
                        ..BrewKind::default()
                    };
                    let rest = othertap::not_compared(ferro, &kind).unwrap_or_default();
                    let known = rest.is_empty() && !ferro.brew_is_void();
                    let nothing = match (known, alone) {
                        (true, _) => "The applications are up to date.",
                        (false, true) => NOTHING_NEWER,
                        (false, false) => "No application to upgrade.",
                    };
                    brew::unchanged(out, nothing);
                }
                (true, true) => brew::unchanged(out, NOTHING_NEWER),
                (true, false) => {}
            }
        }
    }
    Ok(json!({
        "plan": steps_json(&plan),
        "packages": brew::plan_json(&plan.packages, &[])["plan"],
        "already_installed": plan.already.iter()
            .map(|(name, version)| json!({ "name": name, "version": version }))
            .collect::<Vec<_>>(),
        "warnings": plan.warnings,
        "installed": done,
    }))
}

fn steps_json(plan: &CaskPlan) -> Vec<Value> {
    let steps = plan.steps.iter().map(|step| {
        json!({
            "name": step.cask.token,
            "version": step.cask.version,
            "replaces": step.replaces,
            "on_request": step.on_request,
            "runs": step.consent.as_ref().map(Consent::runs).unwrap_or_default(),
        })
    });
    steps.collect()
}

/// Who says what is run.
#[derive(Clone, Copy)]
enum Runs {
    /// [`accepts`], which comes next.
    Asked,
    /// The plan: it is allowed, or not.
    Told(bool),
}

impl Runs {
    fn unless(yes: bool) -> Runs {
        match yes {
            true => Runs::Told(true),
            false => Runs::Asked,
        }
    }
}

fn show_plan(
    ferro: &Ferro,
    plan: &CaskPlan,
    dry: Option<Mode>,
    runs: Runs,
    out: &Output,
) -> Result<(), Error> {
    for (name, version) in &plan.already {
        if !plan.over.contains(name) {
            brew::unchanged(out, &format!("  {name} {version} is already installed"));
        }
    }
    if !plan.packages.steps.is_empty() {
        brew::show_plan(ferro, &plan.packages, dry, out)?;
    }
    let as_brew = brew::as_brew();
    if as_brew {
        let rows = |asked: bool| -> Vec<brewsay::Row> {
            let steps = plan.steps.iter().filter(|s| s.on_request == asked);
            steps
                .map(|s| (&*s.cask.token, s.replaces.as_deref(), &*s.cask.version))
                .collect()
        };
        if let Some(mode) = dry {
            brewsay::would(mode, ("cask", "casks"), &rows(true), out);
        }
        brewsay::would_for_others(&rows(true), &rows(false), out);
    }
    for step in plan.steps.iter().filter(|_| !as_brew) {
        let from = step.file.as_ref().map_or("homebrew", |file| &file.tap);
        let mut line = format!("  {} {} ({from} cask)", step.cask.token, step.cask.version);
        if !step.on_request {
            line.push_str(", needed");
        }
        if let Some(old) = &step.replaces {
            line.push_str(&format!(", replaces {old}"));
        }
        out.note(&line);
    }
    for warning in &plan.warnings {
        out.warning(&plain(warning));
    }
    if let Runs::Told(allowed) = runs {
        show_runs(plan, &Accepted::new(), allowed, |line| out.note(line));
    }
    if as_brew && dry.is_none() {
        let names: Vec<&str> = plan.steps.iter().map(|s| &*s.cask.token).collect();
        brewsay::fetching(&names, out);
    }
    if dry.is_some() && !as_brew && !plan.is_empty() {
        out.note(&format!(
            "Dry run: {} application(s) would be installed, nothing was changed.",
            plan.steps.len()
        ));
    }
    Ok(())
}

/// What `brew` says of applications while they are installed.
fn coming(plan: &CaskPlan) -> Vec<Coming> {
    let steps = plan.steps.iter().map(|step| Coming {
        token: step.cask.token.clone(),
        version: step.cask.version.clone(),
        newer: is_newer(step.replaces.as_ref(), &step.cask.version),
    });
    steps.collect()
}

fn is_newer(replaces: Option<&String>, version: &str) -> bool {
    replaces.is_some_and(|old| old != version)
}

pub fn show_done(done: &[CaskDone], verb: &str, out: &Output) {
    let as_brew = brew::as_brew() && verb == "installed";
    for cask in done {
        let detail = match &cask.replaces {
            Some(old) if *old != cask.version => format!("{old} → {}", cask.version),
            _ => format!("{} {verb}", cask.version),
        };
        match as_brew {
            true => out.cask_done(&cask.name, is_newer(cask.replaces.as_ref(), &cask.version)),
            false => out.done(&cask.name, &detail),
        }
        for note in &cask.notes {
            out.note(&format!("    {note}"));
        }
        if !cask.remaining.is_empty() {
            out.warning(&format!(
                "{} is not finished. To type yourself, as the administrator:\n    {}",
                cask.name,
                cask.remaining.join("\n    ")
            ));
        }
        if let Some(caveats) = &cask.caveats {
            for line in caveats.trim().lines() {
                out.note(&format!("  {line}"));
            }
        }
    }
}

/// Says what removing applications runs, and has it accepted when somebody can be asked;
/// `None`: it was not. When nobody can, nothing of it is said to be run: what is not allowed
/// is refused, or left to type.
pub fn agree_removal(
    ferro: &Ferro,
    names: &[String],
    removal: Removal,
    out: &Output,
) -> Result<Option<Accepted>, Error> {
    if names.is_empty() || !(removal.yes || out.can_ask()) {
        return Ok(Some(Accepted::new()));
    }
    let casks = ferro.cask_removal(names, removal.ignore_dependencies)?;
    let runs = ferro.cask_removal_runs(&casks, (removal.zap, removal.force))?;
    let consents = runs.iter().map(|(name, consent)| (name.as_str(), consent));
    match removal.yes {
        true => show_consents(consents, true, |line| out.note(line)),
        false => show_consents(consents, true, |line| out.line(line)),
    }
    if !removal.yes && !runs.is_empty() && !out.ask("Go on?") {
        out.line("Nothing was changed.");
        return Ok(None);
    }
    Ok(Some(runs))
}

/// Says what removing these applications takes away and runs, or why it would be refused, and
/// changes nothing.
pub fn show_removal(
    ferro: &Ferro,
    names: &[String],
    removal: Removal,
    out: &Output,
) -> Result<Vec<Value>, Error> {
    let casks = ferro.cask_removal(names, removal.ignore_dependencies)?;
    // Nobody has to accept what is only looked at.
    let options = CaskOptions {
        administrator: true,
        vendor_programs: true,
        zap: removal.zap,
        unpin: removal.force,
        ..CaskOptions::default()
    };
    for cask in &casks {
        ferro.cask_can_go(&cask.token, &options)?;
    }
    let runs = ferro.cask_removal_runs(&casks, (removal.zap, removal.force))?;
    for cask in &casks {
        let version = cask.version.as_deref().unwrap_or("of an unknown version");
        let mut line = format!("  {} {version} (homebrew cask)", cask.token);
        if removal.zap {
            line.push_str(", and what it wrote for you, which goes to the trash");
        }
        out.note(&line);
    }
    let consents = runs.iter().map(|(name, consent)| (name.as_str(), consent));
    show_consents(consents, removal.yes || out.can_ask(), |line| {
        out.note(line)
    });
    let plan = casks.iter().map(|cask| {
        let own = runs.iter().find(|(name, _)| *name == cask.token);
        let runs = own.map(|(_, consent)| consent.runs()).unwrap_or_default();
        json!({ "name": cask.token, "version": cask.version, "runs": runs })
    });
    Ok(plan.collect())
}

/// Removes installed casks, of which `accepted` was.
pub fn uninstall(
    ferro: &mut Ferro,
    names: &[String],
    removal: Removal,
    accepted: Accepted,
    out: &Output,
) -> Result<Vec<CaskDone>, Error> {
    let consent = removal.yes || out.can_ask();
    let options = CaskOptions {
        administrator: consent,
        vendor_programs: consent,
        accepted: (consent && !removal.yes).then_some(accepted),
        unpin: removal.force,
        ..CaskOptions::default()
    };
    let removed = ferro
        .cask_uninstall(names, removal.zap, removal.ignore_dependencies, &options)
        .map_err(|error| partly(how(error, consent), "uninstalled", out))?;
    show_done(&removed, "uninstalled", out);
    Ok(removed)
}

pub fn json(cask: &Cask) -> Value {
    let said = json!({
        "name": cask.token,
        "version": cask.version,
        "on_request": cask.on_request,
        "pinned": cask.pinned,
        "dependencies": cask.dependencies,
        "source": "homebrew",
        "kind": "cask",
    });
    othertap::with_tap(said, cask.other_tap().map(str::to_owned))
}

pub fn list_line(cask: &Cask, versions: bool) -> String {
    match versions {
        true => format!(
            "{:<16} {}  ({} cask)",
            cask.token,
            cask.version.as_deref().unwrap_or("?"),
            match cask.from_file {
                true => othertap::source("file"),
                false => cask.other_tap().unwrap_or("homebrew"),
            }
        ),
        false => cask.token.clone(),
    }
}

pub fn outdated_line(cask: &CaskOutdated) -> String {
    let pinned = if cask.pinned { "  (pinned)" } else { "" };
    format!(
        "{:<14} {} → {}{pinned}",
        cask.name, cask.installed, cask.available
    )
}

pub fn info_json(info: &CaskInfo) -> Value {
    let said = json!({
        "source": "homebrew",
        "kind": "cask",
        "cask": info.cask,
        "installed": info.installed.as_ref().map(json),
        "updated_itself_to": info.moved_to,
        "refusal": info.refusal,
    });
    let said = othertap::with_tap(said, othertap::tap(info.from.as_deref()));
    let said = brew::with_kept(said, info.kept.as_deref());
    brew::with_retired(said, info.retired.as_ref())
}

pub fn show_info(info: &CaskInfo, out: &Output) {
    let cask = &info.cask;
    out.line(&format!(
        "{} {}  ({} cask)",
        out.paint_bold(&cask.token),
        cask.version,
        info.from.as_deref().map_or("homebrew", othertap::source)
    ));
    let about = match (cask.names.first(), cask.description.as_str()) {
        (Some(name), "") => name.clone(),
        (Some(name), description) => format!("{name}: {description}"),
        (None, description) => description.to_owned(),
    };
    if !cask.description.is_empty() || !cask.names.is_empty() {
        out.line(&about);
    }
    let row = |name: &str, value: &str| {
        if !value.is_empty() {
            out.line(&format!("  {name:<13} {value}"));
        }
    };
    row("Homepage", &cask.homepage);
    row("From", cask.urls.first().map_or("", String::as_str));
    let digest = cask.sha256.as_deref();
    row(
        "SHA-256",
        match info.from {
            Some(_) => "",
            None => digest.unwrap_or("none is published: only its address (HTTPS) protects it"),
        },
    );
    let needs = &cask.depends_on;
    let needs: Vec<&str> = needs
        .formulas
        .iter()
        .chain(&needs.casks)
        .map(|n| &**n)
        .collect();
    row("Needs", &needs.join(", "));
    let mut holds = Vec::new();
    for (stanza, value) in cask.stanzas() {
        if matches!(stanza, "app" | "font" | "binary" | "pkg" | "installer")
            && let Some(name) = value.as_array().and_then(|v| v.first()?.as_str())
        {
            holds.push(name.rsplit('/').next().unwrap_or(name));
        }
    }
    let more = holds.len().saturating_sub(6);
    holds.truncate(6);
    let more = match more {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    row("Installs", &format!("{}{more}", holds.join(", ")));
    if cask.auto_updates {
        row(
            "Updates",
            "itself (`ferro brew upgrade` does it when it did not)",
        );
    }
    let version = info.installed.as_ref().map(|here| {
        let version = here.version.as_deref().unwrap_or("?");
        match info.elsewhere {
            true => othertap::another(version, here.other_tap().unwrap_or("file")),
            false => version.to_owned(),
        }
    });
    let version = version.map(|version| match &info.moved_to {
        Some(now) => format!("{version}, and it updated itself to {now}"),
        None => version,
    });
    row("Installed", version.as_deref().unwrap_or("no"));
    if let Some(from) = &info.from {
        let theirs = info
            .namesake
            .then(|| format!("homebrew/cask/{}", cask.token));
        othertap::source_rows(from, theirs.as_deref(), row);
    }
    let refusal = info.refusal.as_deref();
    let state = brew::state_row(&cask.token, info.retired.as_ref(), refusal, info.elsewhere);
    row("State", &state);
    row("Described", &brew::kept_row(info.kept.as_deref()));
    if let Some(refusal) = refusal {
        out.warning(refusal);
    }
    if let Some(caveats) = &cask.caveats {
        out.line("");
        for line in caveats.trim().lines() {
            out.line(&format!("  {line}"));
        }
    }
}

/// `command` is only for packages: says so when `name` is an application.
pub fn only_packages(ferro: &Ferro, name: &str, command: &str) -> Result<(), Error> {
    let (name, said) = match name.strip_prefix("homebrew/cask/") {
        Some(name) => (name, true),
        None => (name, false),
    };
    if (valid_name(name) || ferro_core::full_name(name).is_some())
        && ferro.brew_adopted()?
        && (said || ferro.brew_installed(name)?.is_none())
        && ferro.cask_installed(name)?.is_some()
    {
        return Err(BrewError::Refused(format!(
            "{name} is an application of Homebrew (a cask): `ferro {command}` is only for packages"
        ))
        .into());
    }
    Ok(())
}
