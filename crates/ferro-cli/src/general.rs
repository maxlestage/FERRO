//! The general commands (`ferro install`, `list`, `upgrade`…) when they are about
//! packages of Homebrew, alone or with those of FERRO's own registries.

use std::process::ExitCode;

use ferro_core::homebrew::cask::Greedy;
use ferro_core::homebrew::plan::Mode;
use ferro_core::homebrew::{BrewError, Installed, valid_name};
use ferro_core::{Autoremove, BrewWhy, Error, Ferro, SearchResult, VerifyReport, full_name};
use serde_json::{Value, json};

use crate::args::{
    BrewCommand, BrewKind, BrewServicesCommand, Cli, Command, ServicesCommand, SnapshotCommand,
};
use crate::back;
use crate::brew::{self, Agreed, Asked, Removal};
use crate::cask;
use crate::graph;
use crate::othertap;
use crate::output::Output;
use crate::withdrawn;

/// Answers the commands that packages of Homebrew have a part in; `None` leaves the
/// command to FERRO's own packages.
pub fn run(ferro: &mut Ferro, cli: &Cli, out: &mut Output) -> Result<Option<ExitCode>, Error> {
    if !ferro.brew_enabled() {
        // Not a registry of FERRO's that would be missing.
        let named = match &cli.command {
            Command::Install { packages, .. } => packages.as_slice(),
            Command::Info { package } => std::slice::from_ref(package),
            _ => &[],
        };
        let theirs = |name: &String| name.starts_with("homebrew/") || full_name(name).is_some();
        let left_out =
            matches!(&cli.command, Command::Rollback { without, .. } if !without.is_empty());
        if left_out || named.iter().any(theirs) {
            return Err(Error::HomebrewDisabled);
        }
        return Ok(None);
    }
    // Whose package a name is, and what is there, is looked at first. What keeps it from that
    // is told when Homebrew's are changed.
    let changes = match &cli.command {
        Command::Install { dry_run, .. } | Command::Upgrade { dry_run, .. } => !dry_run,
        Command::Uninstall { dry_run, .. } => !dry_run,
        Command::Rollback { dry_run, .. }
        | Command::Snapshot {
            command: SnapshotCommand::Restore { dry_run, .. },
        } => !dry_run,
        _ => false,
    };
    if changes && !cli.explain {
        let _ = ferro.brew_put_right();
    }
    match &cli.command {
        Command::Install {
            packages,
            force,
            no_dependencies,
            dry_run,
            build_from_source,
            yes,
            last_intel,
            side_by_side,
        } if !packages.is_empty() => {
            let (own, theirs) = split(packages, |name| takes(ferro, name, out))?;
            if theirs.is_empty() {
                return Ok(None);
            }
            for (set, option) in [
                (no_dependencies, "--no-dependencies"),
                (build_from_source, "--build-from-source"),
                (side_by_side, "--side-by-side"),
            ] {
                if *set {
                    return Err(not_for_homebrew(option, &theirs));
                }
            }
            let own = Command::Install {
                packages: own,
                force: *force,
                no_dependencies: false,
                dry_run: *dry_run,
                build_from_source: false,
                yes: *yes,
                last_intel: false,
                side_by_side: false,
            };
            let own = (!matches!(&own, Command::Install { packages, .. } if packages.is_empty()))
                .then_some(own);
            let mode = if *force {
                Mode::Reinstall
            } else {
                Mode::Install
            };
            let asked = Asked {
                force: *force,
                overwrite: *force,
                dry_run: *dry_run || cli.explain,
                yes: *yes,
                last_intel: *last_intel,
                ..Asked::default()
            };
            brew::in_its_place(ferro, &theirs, &BrewKind::default(), &asked, out)?;
            let asked = Asked {
                agreed: check(ferro, own.is_some(), &theirs, mode, &asked, out)?,
                ..asked
            };
            out.then(theirs.clone());
            both(ferro, cli, own.as_ref(), out, |ferro, out| {
                brew::install(ferro, &theirs, mode, &BrewKind::default(), &asked, out)
            })
        }
        Command::Upgrade {
            packages,
            all,
            dry_run,
            yes,
        } => {
            let (own, theirs) = split(packages, |name| owns(ferro, name))?;
            if theirs.is_empty() && !(packages.is_empty() && ferro.brew_adopted()?) {
                return Ok(None);
            }
            let own = Command::Upgrade {
                packages: own,
                all: *all,
                dry_run: *dry_run,
                yes: *yes,
            };
            let none = matches!(&own, Command::Upgrade { packages, .. } if packages.is_empty());
            // Nothing to say about FERRO's own packages: only Homebrew's are shown.
            let nothing = match packages.is_empty() && !out.json && !cli.explain {
                true => {
                    let plan = ferro.plan_upgrade(&[])?;
                    let told = plan.withdrawn.is_empty() && plan.unfollowed.is_empty();
                    plan.steps.is_empty() && plan.held.is_empty() && plan.notes.is_empty() && told
                }
                false => false,
            };
            let own = (!nothing && (packages.is_empty() || !none)).then_some(own);
            let asked = Asked {
                dry_run: *dry_run || cli.explain,
                yes: *yes,
                ..Asked::default()
            };
            let agreed = match theirs.is_empty() {
                false => check(ferro, own.is_some(), &theirs, Mode::Upgrade, &asked, out)?,
                // That it cannot be planned does not keep FERRO's own ones back: it is told
                // when their turn comes.
                true if own.is_some() => {
                    brew::agree(ferro, None, Some(&[]), Mode::Upgrade, &asked, out).ok()
                }
                true => None,
            };
            let asked = Asked { agreed, ..asked };
            out.then(match theirs.is_empty() {
                true => vec!["the packages of Homebrew".to_owned()],
                false => theirs.clone(),
            });
            both(ferro, cli, own.as_ref(), out, |ferro, out| {
                let kind = BrewKind::default();
                brew::install(ferro, &theirs, Mode::Upgrade, &kind, &asked, out)?;
                // As JSON, it is the answer of `ferro graph --upgrade`.
                if cli.explain && !out.json {
                    let options = graph::options(*yes || out.can_ask());
                    let mut impact = ferro.brew_upgrade_impact(&theirs, &options)?;
                    // Said with the plan already.
                    impact.notes.clear();
                    if !impact.changes.is_empty() {
                        graph::show_impact(&impact, out);
                    }
                }
                if theirs.is_empty() {
                    brew::say_over(ferro, out);
                    othertap::say_all(ferro, &BrewKind::default(), out)?;
                }
                Ok(())
            })
        }
        Command::Uninstall {
            packages,
            force,
            dry_run,
            yes,
        } => {
            let (own, theirs) = split(packages, |name| {
                ferro.brew_not_theirs(name)?;
                owns(ferro, name)
            })?;
            if theirs.is_empty() {
                return Ok(None);
            }
            let (yes, dry_run) = (*yes, *dry_run);
            let own = (!own.is_empty()).then_some(Command::Uninstall {
                packages: own,
                force: *force,
                dry_run,
                yes,
            });
            let kind = BrewKind::default();
            if own.is_some() {
                let (packages, casks) = cask::split_installed(ferro, &theirs, &kind)?;
                ferro.brew_removal(&packages, *force)?;
                ferro.cask_removal(&casks, *force)?;
            }
            let removal = Removal {
                ignore_dependencies: *force,
                yes,
                ..Removal::default()
            };
            if dry_run || cli.explain {
                return both(ferro, cli, own.as_ref(), out, |ferro, out| {
                    brew::show_removal(ferro, &theirs, &kind, removal, out)
                });
            }
            let accepted = brew::agree_removal(ferro, &theirs, &kind, removal, out)?;
            let Some(accepted) = accepted else {
                return Ok(Some(ExitCode::SUCCESS));
            };
            both(ferro, cli, own.as_ref(), out, |ferro, out| {
                brew::remove(ferro, &theirs, &kind, removal, accepted, out)
            })
        }
        // One list of all of them, by day.
        Command::List { released: true, .. } => Ok(None),
        Command::List {
            versions,
            dependencies,
            released: false,
        } => {
            let packages = adopted(ferro)?;
            let casks = match ferro.brew_adopted()? {
                true => ferro.cask_list()?,
                false => Vec::new(),
            };
            if packages.is_empty() && casks.is_empty() {
                return Ok(None);
            }
            let own = (!ferro.list()?.is_empty()).then_some(&cli.command);
            both(ferro, cli, own, out, |ferro, out| {
                if out.json {
                    let casks = casks.iter().map(cask::json);
                    let packages = brew::packages_json(ferro, &packages)?;
                    out.json(&packages.into_iter().chain(casks).collect::<Vec<Value>>());
                }
                for package in &packages {
                    out.line(&list_line(ferro, package, *versions, *dependencies)?);
                }
                for cask in &casks {
                    out.line(&cask::list_line(cask, *versions));
                }
                Ok(())
            })
        }
        Command::Info { package } => match takes(ferro, package, out)? {
            Some(name) => {
                let command = BrewCommand::Info {
                    packages: vec![ferro.brew_meant(package, name)?],
                    sizes: false,
                    installed: false,
                    format: None,
                };
                run_brew(ferro, command, out)
            }
            None => Ok(None),
        },
        Command::Search {
            query: Some(query),
            category: None,
        } => {
            let (hits, casks) = match brew::search(ferro, query, 20, &BrewKind::default()) {
                Ok(hits) => hits,
                Err(error) => {
                    out.warning(&format!("Homebrew's packages are not searched: {error}"));
                    return Ok(None);
                }
            };
            let own = ferro.search(query, None)?;
            // One of FERRO's own of this name is offered.
            let named = |r: &SearchResult| {
                let name = &r.found.formula.package.name;
                name.eq_ignore_ascii_case(query.trim())
            };
            let refused = match own.iter().any(named) {
                true => None,
                false => ferro.brew_refused(query, true, true),
            };
            if hits.is_empty() && casks.is_empty() && refused.is_none() {
                if own.is_empty() && !out.json {
                    out.search(&own);
                    ferro.brew_misspelt(query).iter().for_each(|m| out.hint(m));
                    return Ok(Some(ExitCode::SUCCESS));
                }
                return Ok(None);
            }
            let own = (!own.is_empty()).then_some(&cli.command);
            both(ferro, cli, own, out, |_, out| {
                if out.json {
                    out.json(&brew::hits_json(&hits, &casks));
                }
                for hit in &hits {
                    out.line(&brew::marked(hit, "homebrew"));
                }
                for hit in &casks {
                    out.line(&brew::marked(hit, "homebrew cask"));
                }
                if let Some(why) = &refused {
                    brew::not_offered(query, why, out);
                }
                Ok(())
            })
        }
        Command::Outdated => {
            if !ferro.brew_adopted()? {
                return Ok(None);
            }
            let outdated = ferro.brew_outdated()?;
            let casks = ferro.cask_outdated(false)?;
            // Only told: without it, the rest is answered all the same.
            let leaving = ferro.on_their_way_out().unwrap_or_default();
            let ended = ferro.without_project()?;
            let elsewhere =
                othertap::compared(ferro, &BrewKind::default(), Greedy::default(), None)?;
            othertap::say(&elsewhere, out);
            brew::mirrored(ferro, out);
            let lasts = ferro.brew_lasts()?;
            brew::say_lasts(&lasts, out);
            let not_all = !lasts.is_empty() || ferro.brew_is_void();
            let none = outdated.is_empty() && casks.is_empty() && elsewhere.newer.is_empty();
            if none && leaving.is_empty() && elsewhere.rest.is_empty() && !not_all {
                return Ok(None);
            }
            // That there is nothing newer is said by the part of FERRO's own packages.
            let own = none
                || !ferro.outdated()?.is_empty()
                || !ferro.withdrawn()?.is_empty()
                || !ferro.unfollowed()?.is_empty()
                || !ended.is_empty();
            let over = !ended.is_empty() || leaving.iter().any(|package| package.retired.is_over());
            out.split();
            let shown = match own {
                true => {
                    let over = over || !elsewhere.is_empty() || not_all;
                    withdrawn::own_outdated(ferro, over, out)
                }
                false => Ok(()),
            };
            if shown.is_ok() {
                if out.json {
                    let rows = brew::outdated_json(&outdated, &casks, &leaving);
                    out.json(&othertap::with_all_rows(rows, &elsewhere));
                } else if !none {
                    brew::show_outdated(&outdated, &casks, &elsewhere, not_all, out);
                }
                let all = [ended, leaving].concat();
                if !all.is_empty() && !out.json {
                    graph::on_their_way_out(&all, out);
                }
            }
            out.join();
            shown.map(|()| Some(ExitCode::SUCCESS))
        }
        Command::Pin { package } => match pinned(ferro, package)? {
            Some(name) => run_brew(
                ferro,
                BrewCommand::Pin {
                    packages: vec![name],
                },
                out,
            ),
            None => Ok(None),
        },
        Command::Unpin { package } => match pinned(ferro, package)? {
            Some(name) => run_brew(
                ferro,
                BrewCommand::Unpin {
                    packages: vec![name],
                },
                out,
            ),
            None => Ok(None),
        },
        Command::Pins => {
            let mut packages = adopted(ferro)?;
            packages.retain(|p| p.pinned.is_some());
            let mut casks = match ferro.brew_adopted()? {
                true => ferro.cask_list()?,
                false => Vec::new(),
            };
            casks.retain(|cask| cask.pinned.is_some());
            if packages.is_empty() && casks.is_empty() {
                return Ok(None);
            }
            let own = (!ferro.pins()?.is_empty()).then_some(&cli.command);
            both(ferro, cli, own, out, |_, out| {
                let mut pins = Vec::new();
                for package in &packages {
                    let version = package.pinned.as_deref().unwrap_or_default();
                    let name = &package.keg.name;
                    out.line(&format!(
                        "{name:<14} {version:<10} ({})",
                        othertap::origin(package)
                    ));
                    pins.push(json!({ "name": name, "version": version, "source": "homebrew" }));
                }
                for cask in &casks {
                    let version = cask.pinned.as_deref().unwrap_or_default();
                    let name = &cask.token;
                    out.line(&format!("{name:<14} {version:<10} (homebrew cask)"));
                    pins.push(json!({
                        "name": name, "version": version, "source": "homebrew", "cask": true,
                    }));
                }
                if out.json {
                    out.json(&pins);
                }
                Ok(())
            })
        }
        Command::Autoremove { dry_run } => {
            if !ferro.brew_adopted()? || ferro.brew_orphans()?.is_empty() {
                return Ok(None);
            }
            // With `--json`, the answer has the same form whoever has orphans.
            let own = out.json || ferro.plan_autoremove()? != Autoremove::default();
            let own = own.then_some(&cli.command);
            let command = BrewCommand::Autoremove { dry_run: *dry_run };
            let mut theirs = ExitCode::SUCCESS;
            let ours = both(ferro, cli, own, out, |ferro, out| {
                theirs = brew::run(ferro, &command, &BrewKind::default(), out)?;
                Ok(())
            })?;
            Ok(ours.map(|code| {
                if code == ExitCode::SUCCESS {
                    theirs
                } else {
                    code
                }
            }))
        }
        // The versions kept to go back to are not leftovers: only `--all` takes them.
        Command::Cleanup { all: true, dry_run } if ferro.brew_adopted()? => {
            let command = BrewCommand::Cleanup {
                scrub: false,
                prune: None,
                packages: Vec::new(),
                prune_prefix: false,
                dry_run: *dry_run,
            };
            both(ferro, cli, Some(&cli.command), out, |ferro, out| {
                brew::run(ferro, &command, &BrewKind::default(), out).map(drop)
            })
        }
        Command::Update { tap } => {
            let update = |ferro: &mut Ferro, out: &mut Output| {
                brew::run(ferro, &BrewCommand::Update, &BrewKind::default(), out).map(drop)?;
                // Said at each refresh, as what was withdrawn.
                if !out.json {
                    let leaving = ferro.on_their_way_out().unwrap_or_default().len();
                    if leaving > 0 {
                        out.line(&format!(
                            "{leaving} installed package(s) are on their way out: `ferro outdated` says why and until when."
                        ));
                    }
                }
                Ok(())
            };
            match tap.as_deref() {
                Some("homebrew") => {
                    update(ferro, out)?;
                    Ok(Some(ExitCode::SUCCESS))
                }
                None if ferro.brew_adopted()? || ferro.brew_known()?.is_some() => {
                    both(ferro, cli, Some(&cli.command), out, update)
                }
                _ => Ok(None),
            }
        }
        Command::Why {
            package,
            tree,
            reverse,
        } => {
            let Some(name) = only(ferro, package, "why")? else {
                return Ok(None);
            };
            if *tree || *reverse {
                let tree = ferro.brew_tree(&name, *reverse)?;
                if out.json {
                    out.json(&tree);
                } else {
                    out.tree(&tree);
                }
            } else {
                why(ferro, &name, out)?;
            }
            Ok(Some(ExitCode::SUCCESS))
        }
        Command::Versions { package } => {
            let package = match only(ferro, package, "versions")? {
                Some(name) => ferro.brew_installed(&name)?,
                None => None,
            };
            let Some(package) = package else {
                return Ok(None);
            };
            if out.json {
                out.json(&json!({
                    "active": package.keg.version,
                    "kept": package.others,
                    "source": "homebrew",
                }));
            }
            out.line(&format!("* {:<12} active", package.keg.version));
            for version in &package.others {
                out.line(&format!("  {version:<12} kept"));
            }
            Ok(Some(ExitCode::SUCCESS))
        }
        Command::Switch { package, version } => match only(ferro, package, "switch")? {
            Some(package) => {
                let version = version.clone();
                run_brew(ferro, BrewCommand::Switch { package, version }, out)
            }
            None => Ok(None),
        },
        Command::Services { command } => services(ferro, cli, command, out),
        // What only knows FERRO's own says so of the others, which are installed.
        Command::Audit {
            packages,
            vulnerabilities: false,
            ..
        } => only_own(ferro, packages, "audit", |name| {
            format!("`ferro verify --deep {name}` compares it with what Homebrew signed")
        }),
        Command::Watch { packages, .. } => only_own(ferro, packages, "watch", |name| {
            format!("`ferro verify {name}` says what changed in it")
        }),
        Command::Conflict { packages } => only_own(ferro, packages, "conflict", |_| {
            "nothing of Homebrew's is installed over the file of another".to_owned()
        }),
        Command::Quarantine {
            command: None,
            package: Some(package),
            ..
        } => {
            let package = std::slice::from_ref(package);
            only_own(ferro, package, "quarantine", |name| {
                format!("`ferro brew unlink {name}` takes its commands off the PATH")
            })
        }
        Command::Rollback {
            package,
            transaction,
            all,
            without,
            dry_run,
            yes,
        } => {
            let asked = back::Undo {
                package: package.as_deref(),
                transaction: *transaction,
                all: *all,
                without,
                dry_run: *dry_run,
                yes: *yes,
            };
            let Some((plan, own)) = back::concerned(ferro, &asked)? else {
                return back::only_theirs(without).map(|()| None);
            };
            if own {
                // What keeps FERRO's own from it is said before anything changes.
                ferro.plan_rollback_batch(*transaction)?;
            }
            // Homebrew's first: it is what a question is asked about.
            let went = back::rollback(ferro, plan, &asked, out)?;
            out.split();
            let mut own_went = Ok(ExitCode::SUCCESS);
            if own && !matches!(went, back::Went::Refused) {
                own_went = crate::own(ferro, cli, &cli.command, out);
            }
            if let Some(said) = went.json() {
                out.json_only(&said);
            }
            out.join();
            Ok(Some(match own_went? {
                ExitCode::SUCCESS => went.code(),
                code => code,
            }))
        }
        _ => Ok(None),
    }
}

/// Verifies packages of both kinds: one report.
pub fn verify(
    ferro: &mut Ferro,
    names: &[String],
    deep: bool,
    out: &mut Output,
) -> Result<VerifyReport, Error> {
    let (own, theirs) = split(names, |name| only(ferro, name, "verify"))?;
    let all = names.is_empty() && ferro.brew_adopted()?;
    if theirs.is_empty() && !all {
        return ferro.verify(&own, deep, out);
    }
    let homebrew = ferro.brew_verify(&theirs, deep, out)?;
    if own.is_empty() && !all {
        return Ok(homebrew);
    }
    Ok(ferro.verify(&own, deep, out)?.and(homebrew))
}

/// The names that are FERRO's own to handle, and those that are Homebrew's.
fn split(
    names: &[String],
    theirs: impl Fn(&str) -> Result<Option<String>, Error>,
) -> Result<(Vec<String>, Vec<String>), Error> {
    let (mut own, mut brew) = (Vec::new(), Vec::new());
    for name in names {
        match theirs(name)? {
            Some(name) => brew.push(name),
            None => own.push(name.clone()),
        }
    }
    Ok((own, brew))
}

/// Whether `text` is to be looked for at Homebrew. Without its catalog (no network),
/// only FERRO's own registries answer, unless it was named.
fn takes(ferro: &Ferro, text: &str, out: &Output) -> Result<Option<String>, Error> {
    if let Some(name) = ferro.brew_named(text)? {
        return Ok(Some(name));
    }
    let taken = ferro.brew_takes(text).or_else(|error| {
        out.warning(&format!(
            "{text} is not looked for among Homebrew's packages: {error}"
        ));
        Ok::<_, Error>(None)
    })?;
    // A registry had it, and says why it has it no more: Homebrew's is not the same one.
    if taken.is_some() && !text.contains('/') && ferro.brew_owns(text)?.is_none() {
        for told in ferro.withdrawn_elsewhere(text, "homebrew") {
            out.warning(&told);
        }
    }
    Ok(taken)
}

/// Like [`Ferro::brew_owns`], but `go@1.26` kept beside FERRO's own `go` is that one.
fn owns(ferro: &Ferro, text: &str) -> Result<Option<String>, Error> {
    if let Some(name) = ferro.brew_called(text)? {
        return Ok(Some(name));
    }
    if let Some((name, version)) = text.split_once('@')
        && let (active, kept) = ferro.versions(name)?
        && active.iter().chain(&kept).any(|p| p.version == version)
    {
        return Ok(None);
    }
    // The application, even beside a package of the same name.
    if text.starts_with("homebrew/cask/") {
        return Ok(Some(text.to_owned()));
    }
    if let Some(name) = ferro.brew_owns(text)? {
        return Ok(Some(name));
    }
    // An application of Homebrew, unless FERRO has a package of this name.
    let free = ferro.versions(text)?.0.is_none() && ferro.brew_adopted()?;
    let cask = text.strip_prefix("homebrew/").unwrap_or(text);
    let there = free && valid_name(cask) && ferro.cask_installed(cask)?.is_some();
    Ok(there.then(|| cask.to_owned()))
}

/// Like [`Ferro::brew_owns`], where only what is installed is meant.
fn installed(ferro: &Ferro, text: &str) -> Result<Option<String>, Error> {
    ferro.brew_not_theirs(text)?;
    ferro.brew_owns(text)
}

/// The same for a package or an application to hold at its version.
fn pinned(ferro: &Ferro, text: &str) -> Result<Option<String>, Error> {
    // `homebrew/cask/docker` is the application, whatever else has this name.
    let said = text.starts_with("homebrew/cask/");
    if said && ferro.brew_adopted()? && ferro.cask_installed(text)?.is_some() {
        return Ok(Some(text.to_owned()));
    }
    let name = installed(ferro, text)?;
    let own = name.is_some() || ferro.versions(text)?.0.is_some();
    let is_cask = !own && cask::installed(ferro, text)?;
    Ok(name.or_else(|| is_cask.then(|| text.to_owned())))
}

/// The same, for a command that applications do not have.
fn only(ferro: &Ferro, text: &str, command: &str) -> Result<Option<String>, Error> {
    let name = installed(ferro, text)?;
    if name.is_none() && ferro.versions(text)?.0.is_none() {
        cask::only_packages(ferro, text, command)?;
    }
    Ok(name)
}

/// The packages of Homebrew, if FERRO takes care of them.
fn adopted(ferro: &Ferro) -> Result<Vec<Installed>, Error> {
    match ferro.brew_adopted()? {
        true => ferro.brew_list(),
        false => Ok(Vec::new()),
    }
}

/// Whether FERRO takes care of packages of Homebrew, which the commands about its own alone
/// did not look at.
pub fn has_theirs(ferro: &Ferro) -> bool {
    ferro.brew_enabled() && adopted(ferro).is_ok_and(|packages| !packages.is_empty())
}

/// Leaves the command to FERRO's own packages, unless one of `names` is of Homebrew alone.
fn only_own(
    ferro: &Ferro,
    names: &[String],
    command: &str,
    instead: impl Fn(&str) -> String,
) -> Result<Option<ExitCode>, Error> {
    for name in names {
        if ferro.versions(name)?.0.is_none()
            && let Some(theirs) = ferro.brew_owns(name)?
        {
            let what = format!(
                "{name} is a package of Homebrew: `ferro {command}` is only about FERRO's own; {}",
                instead(&theirs)
            );
            return Err(BrewError::Refused(what).into());
        }
    }
    Ok(None)
}

fn not_for_homebrew(option: &str, packages: &[String]) -> Error {
    BrewError::Refused(format!(
        "`{option}` is not for packages of Homebrew ({})",
        packages.join(", ")
    ))
    .into()
}

fn run_brew(
    ferro: &mut Ferro,
    command: BrewCommand,
    out: &mut Output,
) -> Result<Option<ExitCode>, Error> {
    brew::run(ferro, &command, &BrewKind::default(), out).map(Some)
}

/// Says what cannot be done of `theirs`, and has accepted what has to be, before anything is
/// done, when there are several things to do: `own`, among FERRO's packages too.
fn check(
    ferro: &Ferro,
    own: bool,
    theirs: &[String],
    mode: Mode,
    asked: &Asked,
    out: &Output,
) -> Result<Option<Agreed>, Error> {
    if theirs.is_empty() || (!own && theirs.len() == 1) {
        return Ok(None);
    }
    let kind = BrewKind::default();
    let (packages, casks) = match mode {
        Mode::Upgrade => cask::split_installed(ferro, theirs, &kind)?,
        _ => cask::split(ferro, theirs, &kind)?,
    };
    // Without any name, all of them would be planned.
    let packages = Some(&*packages).filter(|packages| !packages.is_empty());
    let casks = Some(&*casks).filter(|casks| !casks.is_empty());
    brew::agree(ferro, packages, casks, mode, asked, out).map(Some)
}

/// Runs the part about FERRO's own packages, if any, then the one about Homebrew's.
fn both(
    ferro: &mut Ferro,
    cli: &Cli,
    own: Option<&Command>,
    out: &mut Output,
    theirs: impl FnOnce(&mut Ferro, &mut Output) -> Result<(), Error>,
) -> Result<Option<ExitCode>, Error> {
    let Some(own) = own else {
        theirs(ferro, out)?;
        return Ok(Some(ExitCode::SUCCESS));
    };
    out.split();
    let result = crate::own(ferro, cli, own, out).and_then(|code| {
        // A dependency that stays does not stop the others.
        if code == ExitCode::SUCCESS || matches!(own, Command::Autoremove { .. }) {
            theirs(ferro, out)?;
        }
        Ok(code)
    });
    // What was done is said, even if the rest failed.
    out.join();
    result.map(Some)
}

fn list_line(
    ferro: &Ferro,
    package: &Installed,
    versions: bool,
    dependencies: bool,
) -> Result<String, Error> {
    let name = &package.keg.name;
    if !versions && !dependencies {
        return Ok(name.clone());
    }
    let mut line = format!(
        "{name:<16} {}  ({})",
        package.keg.version,
        othertap::origin(package)
    );
    if dependencies {
        if !package.receipt.on_request() {
            line.push_str("  (dependency)");
        }
        let needs = ferro.brew_needs(package)?;
        if !needs.is_empty() {
            line.push_str(&format!("  needs: {}", needs.join(", ")));
        }
    }
    Ok(line)
}

fn why(ferro: &Ferro, name: &str, out: &Output) -> Result<(), Error> {
    let package = ferro
        .brew_installed(name)?
        .ok_or_else(|| BrewError::NotInstalled {
            name: name.to_owned(),
        })?;
    let BrewWhy { needed_by, chains } = ferro.brew_why(name)?;
    let asked = package.receipt.on_request();
    let needs = ferro.brew_needs(&package)?;
    if out.json {
        out.json(&json!({
            "name": name,
            "version": package.keg.version,
            "explicit": asked,
            "pinned": package.pinned,
            "needed_by": needed_by,
            "chains": chains,
            "dependencies": needs,
            "path": package.keg.path,
            "source": "homebrew",
        }));
        return Ok(());
    }
    let row = |label: &str, value: String| {
        if !value.is_empty() {
            out.line(&format!("  {label:<13} {value}"));
        }
    };
    out.line(&format!(
        "{}  ({})",
        out.paint_bold(&format!("{name} {}", package.keg.version)),
        othertap::origin(&package)
    ));
    let how = if asked {
        "asked for"
    } else {
        "as a dependency"
    };
    row("Installed:", how.to_owned());
    row("Needed by:", needed_by.join(", "));
    for (i, chain) in chains.iter().take(8).enumerate() {
        row(if i == 0 { "Through:" } else { "" }, chain.join(" → "));
    }
    if chains.len() > 8 {
        row("", format!("and {} more", chains.len() - 8));
    }
    if !asked && chains.is_empty() {
        row("Asked for:", "nothing that needs it".to_owned());
    }
    row("Needs:", needs.join(", "));
    row("In:", package.keg.path.display().to_string());
    Ok(())
}

fn services(
    ferro: &mut Ferro,
    cli: &Cli,
    command: &ServicesCommand,
    out: &mut Output,
) -> Result<Option<ExitCode>, Error> {
    let command = match command {
        ServicesCommand::List => {
            if !ferro.brew_adopted()? || ferro.brew_services()?.is_empty() {
                return Ok(None);
            }
            let own = (!ferro.services()?.is_empty()).then_some(&cli.command);
            return both(ferro, cli, own, out, |ferro, out| {
                let command = BrewCommand::Services {
                    command: Some(BrewServicesCommand::List),
                };
                brew::run(ferro, &command, &BrewKind::default(), out).map(drop)
            });
        }
        ServicesCommand::Start { package } => {
            installed(ferro, package)?.map(|package| BrewServicesCommand::Start {
                which: package.into(),
            })
        }
        ServicesCommand::Stop { package } => {
            installed(ferro, package)?.map(|package| BrewServicesCommand::Stop {
                which: package.into(),
                keep: false,
            })
        }
        ServicesCommand::Restart { package } => {
            installed(ferro, package)?.map(|package| BrewServicesCommand::Restart {
                which: package.into(),
            })
        }
        ServicesCommand::Info { package } => {
            let Some(name) = installed(ferro, package)? else {
                return Ok(None);
            };
            let services = ferro.brew_services()?;
            let Some(service) = services.iter().find(|s| s.name == name) else {
                return Err(BrewError::Unavailable {
                    name,
                    reason: "it does not run in the background".to_owned(),
                }
                .into());
            };
            if out.json {
                out.json(&crate::brewservices::json_of(service));
            } else {
                out.line(&format!("{name} {}  {}", service.version, service.state));
                if let Some(registered) = &service.registered {
                    out.line(&format!("  {}", registered.file.display()));
                }
            }
            return Ok(Some(ExitCode::SUCCESS));
        }
    };
    match command {
        Some(command) => {
            let command = Some(command);
            run_brew(ferro, BrewCommand::Services { command }, out)
        }
        None => Ok(None),
    }
}
