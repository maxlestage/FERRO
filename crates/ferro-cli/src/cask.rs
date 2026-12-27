//! The applications, fonts and commands of Homebrew (its "casks"), for the commands
//! that are about packages too.

use ferro_core::homebrew::plan::Mode;
use ferro_core::homebrew::survey::Cask;
use ferro_core::homebrew::{BrewError, Lookup, valid_name};
use ferro_core::{
    BundleNeeds, CaskDone, CaskInfo, CaskOptions, CaskOutdated, CaskPlan, Error, Ferro, Kind,
};
use serde_json::{Value, json};

use crate::args::BrewKind;
use crate::brew::{self, Agreed, Asked};
use crate::othertap;
use crate::output::{NOTHING_NEWER, Output};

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
        // Only what is installed is known of another tap.
        return installed(ferro, name);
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
fn installed(ferro: &Ferro, name: &str) -> Result<bool, Error> {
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
/// and what only an administrator can do.
fn vendors(plan: &CaskPlan) -> Vec<&str> {
    let steps = plan.steps.iter().filter(|step| step.consent.is_some());
    steps.map(|step| step.cask.token.as_str()).collect()
}

/// Says what these run, before it is; not again for those that are `agreed` already.
fn show_runs(plan: &CaskPlan, agreed: &[String], say: impl Fn(&str)) {
    let (mut vendor, mut root) = (false, false);
    for step in &plan.steps {
        let Some(consent) = &step.consent else {
            continue;
        };
        if agreed.contains(&step.cask.token) {
            continue;
        }
        say(&format!("To install {}, FERRO runs:", step.cask.token));
        for command in &consent.commands {
            say(&format!("    {command}"));
        }
        vendor |= consent.vendor;
        root |= consent.vendor && consent.commands.iter().any(|c| c.starts_with("sudo "));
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

/// Asks before any of that is run, but for those that are `agreed` already.
fn accepts(plan: &CaskPlan, agreed: &[String], out: &Output) -> bool {
    if vendors(plan).iter().all(|name| is_in(agreed, name)) {
        return true;
    }
    show_runs(plan, agreed, |line| out.line(line));
    out.ask("Go on?")
}

fn is_in(names: &[String], name: &str) -> bool {
    names.iter().any(|it| it == name)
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
    agreed.vendors = vendors(plan).into_iter().map(str::to_owned).collect();
    if agreed.vendors.is_empty() {
        return Ok(());
    }
    show_plan(ferro, plan, false, true, out)?;
    if accepts(plan, &[], out) {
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
        other => other,
    }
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

/// What installing these applications of a Brewfile comes to, each with its places.
fn planned_bundle(
    ferro: &Ferro,
    casks: &[Wanted],
    yes: bool,
    out: &Output,
) -> Result<Vec<(CaskPlan, CaskOptions)>, Error> {
    let consent = yes || out.can_ask();
    let options = CaskOptions {
        administrator: consent,
        vendor_programs: consent,
        ..CaskOptions::default()
    };
    let plans = ferro.brew_bundle_casks(casks, &options);
    plans.map_err(|error| how(error, consent))
}

/// An application of a Brewfile, and the places it is to be put in.
type Wanted = (String, Vec<(String, String)>);

/// Has accepted, before anything of a Brewfile is installed, what each of its applications
/// runs. One of which it is not is left out, with those that need it.
pub fn agree_bundle(
    ferro: &Ferro,
    needs: &BundleNeeds,
    yes: bool,
    out: &Output,
) -> Result<Agreed, Error> {
    let mut agreed = Agreed::default();
    let plans = planned_bundle(ferro, &needs.casks, yes, out)?;
    for ((name, _), (plan, _)) in needs.casks.iter().zip(&plans) {
        if yes || vendors(plan).is_empty() {
            continue;
        }
        // Another one can need the same.
        match agreed.of(name, plan) {
            Some(true) => continue,
            Some(false) => {
                agreed.refused.push(name.clone());
                continue;
            }
            None => show_plan(ferro, plan, false, true, out)?,
        }
        let asked = vendors(plan).into_iter();
        let asked = asked.filter(|name| !is_in(&agreed.vendors, name));
        let asked: Vec<String> = asked.map(str::to_owned).collect();
        if accepts(plan, &agreed.vendors, out) {
            agreed.vendors.extend(asked);
        } else {
            agreed.refused.push(name.clone());
            agreed.kept_out.push(asked);
        }
    }
    Ok(agreed)
}

impl Agreed {
    /// Whether what `plan` does for the application `name` was accepted; `None`: nobody was
    /// asked about all of it.
    fn of(&self, name: &String, plan: &CaskPlan) -> Option<bool> {
        let vendors = vendors(plan);
        let brings = |kept: &Vec<String>| kept.iter().all(|name| vendors.contains(&&**name));
        if self.refused.contains(name) || self.kept_out.iter().any(brings) {
            return Some(false);
        }
        let all = vendors.iter().all(|name| is_in(&self.vendors, name));
        (all && !vendors.is_empty()).then_some(true)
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
    let plans = planned_bundle(ferro, &needs.casks, yes, out)?;
    for (at, wanted) in needs.casks.iter().enumerate() {
        let name = &wanted.0;
        let after = |at: usize| {
            plans[at..]
                .iter()
                .flat_map(|(plan, _)| installs(plan))
                .collect()
        };
        out.then(after(at));
        out.go_on()?;
        out.then(after(at + 1));
        // Those before it can have brought what it needs, or itself.
        let now = planned_bundle(ferro, std::slice::from_ref(wanted), yes, out)?;
        let Some((plan, options)) = now.first() else {
            continue;
        };
        // Shown when it was asked about.
        let answered = agreed.of(name, plan);
        if answered.is_none() {
            show_plan(ferro, plan, false, !yes, out)?;
        }
        if !yes && !answered.unwrap_or_else(|| accepts(plan, &agreed.vendors, out)) {
            out.line(&format!("{name} was not installed."));
            agreed.refused.push(name.clone());
            continue;
        }
        let installed =
            out.stoppable(installs(plan), |out| ferro.cask_install(plan, options, out))?;
        show_done(&installed, "installed", out);
        done.extend(installed);
    }
    Ok(done)
}

/// What was agreed to, to install or upgrade casks.
pub fn options(asked: &Asked, out: &Output) -> CaskOptions {
    let consent = asked.yes || out.can_ask();
    CaskOptions {
        adopt: asked.adopt,
        greedy: asked.greedy,
        places: asked
            .appdir
            .iter()
            .map(|path| ("appdir".to_owned(), path.clone()))
            .collect(),
        administrator: consent,
        vendor_programs: consent,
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
    let agreed = agreed.map(|agreed| {
        let mut vendors = vendors(&plan).into_iter();
        let all = vendors.all(|name| agreed.vendors.iter().any(|agreed| agreed == name));
        (all, agreed.declined)
    });
    if let Some((_, true)) = agreed {
        return Ok(json!({ "plan": steps_json(&plan), "installed": [] }));
    }
    let agreed = agreed.is_some_and(|(all, _)| all);
    if !agreed {
        show_plan(ferro, &plan, dry_run, !yes && !dry_run, out)?;
    }
    let mut done = Vec::new();
    if !dry_run {
        if !yes && !agreed && !accepts(&plan, &[], out) {
            out.line("Nothing was changed.");
            return Ok(json!({ "plan": steps_json(&plan), "installed": [] }));
        }
        done = out
            .stoppable(installs(&plan), |out| {
                ferro.cask_install(&plan, &options, out)
            })
            .map_err(|error| how(error, options.administrator))?;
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
                    out.note(match (known, alone) {
                        (true, _) => "The applications are up to date.",
                        (false, true) => NOTHING_NEWER,
                        (false, false) => "No application to upgrade.",
                    });
                }
                (true, true) => out.note(NOTHING_NEWER),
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
            "runs": step.consent.as_ref().map_or(&[][..], |consent| &consent.commands),
        })
    });
    steps.collect()
}

/// `asks`: what is run is said by [`accepts`], which comes next.
fn show_plan(
    ferro: &Ferro,
    plan: &CaskPlan,
    dry_run: bool,
    asks: bool,
    out: &Output,
) -> Result<(), Error> {
    for (name, version) in &plan.already {
        if !plan.over.contains(name) {
            out.note(&format!("  {name} {version} is already installed"));
        }
    }
    if !plan.packages.steps.is_empty() {
        brew::show_plan(ferro, &plan.packages, false, out)?;
    }
    for step in &plan.steps {
        let mut line = format!(
            "  {} {} (homebrew cask)",
            step.cask.token, step.cask.version
        );
        if !step.on_request {
            line.push_str(", needed");
        }
        if let Some(old) = &step.replaces {
            line.push_str(&format!(", replaces {old}"));
        }
        out.note(&line);
    }
    for warning in &plan.warnings {
        out.warning(warning);
    }
    if !asks {
        show_runs(plan, &[], |line| out.note(line));
    }
    if dry_run && !plan.is_empty() {
        out.note(&format!(
            "Dry run: {} application(s) would be installed, nothing was changed.",
            plan.steps.len()
        ));
    }
    Ok(())
}

pub fn show_done(done: &[CaskDone], verb: &str, out: &Output) {
    for cask in done {
        let detail = match &cask.replaces {
            Some(old) if *old != cask.version => format!("{old} → {}", cask.version),
            _ => format!("{} {verb}", cask.version),
        };
        out.done(&cask.name, &detail);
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

/// Removes installed casks.
pub fn uninstall(
    ferro: &mut Ferro,
    names: &[String],
    zap: bool,
    force: bool,
    yes: bool,
    out: &Output,
) -> Result<Vec<CaskDone>, Error> {
    let consent = yes || out.can_ask();
    let options = CaskOptions {
        administrator: consent,
        vendor_programs: consent,
        ..CaskOptions::default()
    };
    let removed = ferro
        .cask_uninstall(names, zap, force, &options)
        .map_err(|error| how(error, consent))?;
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
    if info.from.is_none() {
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
            "itself (`ferro brew upgrade --greedy` does it too)",
        );
    }
    let version = info.installed.as_ref().map(|here| {
        let version = here.version.as_deref().unwrap_or("?");
        match info.elsewhere {
            true => othertap::another(version, here.other_tap().unwrap_or("file")),
            false => version.to_owned(),
        }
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
