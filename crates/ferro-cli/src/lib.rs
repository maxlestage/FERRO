//! `ferro`: the command line of FERRO. It reads the arguments, asks the engine
//! (`ferro-core`) and shows the result; it decides nothing itself. The program alone
//! (`bin/ferro.rs`) says where the policy of the machine is: its tests have one of their own.

mod administrator;
mod args;
mod back;
mod brew;
mod brewalias;
mod brewask;
mod brewbundle;
mod brewexec;
mod brewjson;
mod brewlinkage;
mod brewonly;
mod brewpages;
mod brewsay;
mod brewservices;
mod brewsync;
mod brewtaps;
mod cask;
mod complete;
mod desktop;
mod formula;
mod general;
mod graph;
mod habits;
mod here;
mod interrupt;
mod mirror;
mod named;
mod near;
mod othertap;
mod output;
mod policy;
mod reproduce;
mod sbom;
mod session;
mod shell;
mod vulns;
mod withdrawn;

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use clap::Parser;
use ferro_config::Paths;
use ferro_core::{Ferro, InForce, InstallOptions, Status, Target};
use ferro_logging::Verbosity;
use serde_json::json;

use args::{
    BundleCommand, CacheCommand, Cli, Command, ConfigCommand, EnvCommand, FormulaCommand,
    KeyCommand, PolicyCommand, ProfileCommand, QuarantineCommand, SelfCommand, ServicesCommand,
    SnapshotCommand, SnapshotFormat, TapCommand,
};
use output::{Output, Whose};

/// Does what these arguments ask, the name of the program first. `machine_policy`: the policy
/// that holds for the whole machine.
pub fn run(arguments: Vec<OsString>, machine_policy: &Path) -> ExitCode {
    // The shell hook runs at every prompt: it is answered before anything else is
    // set up, the command line included.
    let mut after = arguments.iter().skip(1);
    if after.next().is_some_and(|first| first == "hook-env")
        && let Some(shell) = after
            .next()
            .and_then(|name| shell::Shell::parse(&name.to_string_lossy()))
    {
        shell::hook_env(shell);
        return ExitCode::SUCCESS;
    }
    if let Some(words) = complete::asked(&arguments) {
        complete::answer(&words);
        return ExitCode::SUCCESS;
    }
    let words = brew::as_ferro(arguments.into_iter());
    let mut cli = match Cli::try_parse_from(&words) {
        Ok(cli) => cli,
        Err(error) if brew::as_brew() => return brew::not_understood(&error, &words),
        Err(error) => habits::explained(error, &words).exit(),
    };
    let mut out = Output::new(cli.quiet, cli.json);
    let code = match answer(&mut cli, machine_policy, &mut out) {
        Ok(code) if code == ExitCode::SUCCESS && out.is_unfinished() => ExitCode::FAILURE,
        Ok(code) => code,
        Err(ferro_core::Error::Stopped { .. }) => {
            out.stopped();
            // What shells make of the signal below, should it not end FERRO.
            ExitCode::from(interrupt::BY_CTRL_C)
        }
        Err(error) => {
            out.error(&error);
            ExitCode::FAILURE
        }
    };
    // Also when all was done: whoever presses Ctrl+C wants the script to stop too.
    if out.stop().asked() {
        interrupt::end();
    }
    code
}

fn answer(
    cli: &mut Cli,
    machine_policy: &Path,
    out: &mut Output,
) -> Result<ExitCode, ferro_core::Error> {
    // `ferro version` answers even when the installation cannot be opened.
    // Completions need no installation either: they describe the command line.
    if let Command::Completions { shell, brew } = &cli.command {
        use clap::CommandFactory;
        // Those that are not for people are offered to nobody.
        let whole = Cli::command();
        let shown = whole.get_subcommands().filter(|c| !c.is_hide_set());
        let mut command = clap::Command::new("ferro")
            .version(args::VERSION.as_str())
            .args(whole.get_arguments().cloned())
            .subcommands(shown.cloned());
        let program = if *brew { "brew" } else { "ferro" };
        let own = ferro_core::homebrew::shellenv::completion(program, &shell.to_string());
        let mut script = own.unwrap_or_default().into_bytes();
        if script.is_empty() {
            clap_complete::generate(*shell, &mut command, "ferro", &mut script);
        }
        // A closed pipe (`| head`) is not an error.
        let _ = std::io::Write::write_all(&mut std::io::stdout(), &script);
        return Ok(ExitCode::SUCCESS);
    }
    if let Command::Version = cli.command {
        let platform = ferro_platform_description();
        if out.json {
            out.json(&json!({ "version": ferro_core::VERSION, "platform": platform, "schema": ferro_core::SCHEMA }));
        } else {
            out.line(&format!("ferro {}", *args::VERSION));
        }
        return Ok(ExitCode::SUCCESS);
    }
    if cli.explain
        && !matches!(
            cli.command,
            Command::Install { .. } | Command::Upgrade { .. } | Command::Uninstall { .. }
        )
    {
        let name = format!("{:?}", cli.command);
        let name = name
            .split([' ', '{', '('])
            .next()
            .unwrap_or("")
            .to_lowercase();
        return Err(ferro_core::Error::NotExplained(name));
    }
    // Keys and signatures are for those who publish registries: no installation needed.
    match &cli.command {
        Command::Key { command } => {
            let (file, public) = match command {
                KeyCommand::Generate { file } => (file, ferro_core::generate_key(file)?),
                KeyCommand::Public { file } => (file, ferro_core::public_key(file)?),
            };
            if out.json {
                out.json(&json!({ "file": file, "public_key": public.to_string() }));
            } else {
                if matches!(command, KeyCommand::Generate { .. }) {
                    out.done(
                        &file.display().to_string(),
                        "created: keep this file secret, never commit it",
                    );
                }
                out.line(&public.to_string());
            }
            return Ok(ExitCode::SUCCESS);
        }
        Command::Tap {
            command:
                TapCommand::Sign {
                    directory,
                    key,
                    days,
                    add,
                    delegation,
                },
        } => {
            let signed = match delegation {
                Some(name) if *add => ferro_core::cosign_delegation(directory, key, name)?,
                Some(name) => ferro_core::sign_delegation(directory, key, name, *days)?,
                None if *add => ferro_core::cosign_registry(directory, key)?,
                None => ferro_core::sign_registry(directory, key, *days)?,
            };
            signed_registry(out, directory, &signed);
            return Ok(ExitCode::SUCCESS);
        }
        Command::Tap {
            command:
                TapCommand::Withdraw {
                    directory,
                    package,
                    reason,
                    severity,
                    instead,
                    undo,
                },
        } => {
            let severity = match severity.as_str() {
                "dangerous" => ferro_core::WithdrawalSeverity::Dangerous,
                _ => ferro_core::WithdrawalSeverity::Broken,
            };
            let advice = (reason.as_deref(), severity, instead.as_deref());
            return withdrawn::withdraw(out, directory, package, advice, *undo);
        }
        Command::Tap {
            command:
                TapCommand::Delegate {
                    directory,
                    name,
                    to,
                    threshold,
                    under,
                    packages,
                    remove,
                    key,
                    days,
                },
        } => {
            let to = if *remove {
                None
            } else {
                key_set(to, *threshold)
            };
            let signed = ferro_core::delegate_registry(
                directory,
                key,
                name,
                to.as_deref(),
                packages,
                under.as_deref(),
                *days,
            )?;
            signed_registry(out, directory, &signed);
            return Ok(ExitCode::SUCCESS);
        }
        Command::Tap {
            command:
                TapCommand::Rotate {
                    directory,
                    to,
                    threshold,
                    add,
                    key,
                },
        } => {
            let number = if *add {
                ferro_core::cosign_rotation(directory, key)?
            } else {
                let to = key_set(to, *threshold).unwrap_or_default();
                ferro_core::rotate_registry(directory, key, &to)?
            };
            if out.json {
                out.json(&json!({ "rotation": number }));
            } else {
                out.done(
                    &directory.display().to_string(),
                    &format!(
                        "rotation {number} signed: it is followed once the keys it replaces and the keys it announces have signed it"
                    ),
                );
            }
            return Ok(ExitCode::SUCCESS);
        }
        _ => {}
    }

    if let Some(name) = &cli.profile {
        ferro_model::PackageName::new(name).map_err(ferro_core::Error::from)?;
    }
    let mut paths = Paths::resolve_in(cli.profile.as_deref())?;
    // What lists, creates and chooses profiles can be asked from one that is not there yet.
    let about_profiles = matches!(
        &cli.command,
        Command::Profile {
            command: ProfileCommand::List
                | ProfileCommand::Create { .. }
                | ProfileCommand::Switch { .. }
        }
    );
    if about_profiles && !paths.root.is_dir() {
        paths = Paths::at(paths.base);
    }
    let paths = paths.with_machine_policy(machine_policy);
    // Also the one that `FERRO_PROFILE` names; the one that was switched to is there.
    if let Some(name) = &paths.profile {
        ferro_model::PackageName::new(name).map_err(ferro_core::Error::from)?;
        if !paths.root.is_dir() {
            return Err(ferro_core::Error::UnknownEnvironment(name.clone()));
        }
    }
    // The versions of the directory are read from files and links alone.
    if let Some(code) = here::without_installation(&cli.command, &paths, out)? {
        return Ok(code);
    }
    // The log file exists once the directories do; before that, the terminal only.
    let verbosity = match (cli.quiet, cli.verbose) {
        (_, true) => Verbosity::Verbose,
        // With --json, standard error carries the error as JSON and nothing else.
        (true, _) => Verbosity::Quiet,
        _ if cli.json => Verbosity::Quiet,
        _ => Verbosity::Normal,
    };
    let _ = paths.ensure();
    ferro_logging::init(Some(&paths.log_file()), verbosity, || output::Warnings);
    if let Command::FerroSelf { command } = &cli.command {
        let ferro = Ferro::for_self_update(paths)?;
        out.configure(&ferro);
        return ferro_self(&ferro, command, out);
    }
    // It asks FERRO by itself, once open.
    if let Command::Desktop {
        check,
        remove,
        no_open,
        yes,
    } = &cli.command
    {
        let ferro = Ferro::for_self_update(paths)?;
        out.configure(&ferro);
        let asked = desktop::Asked {
            check: *check,
            remove: *remove,
            open: !no_open,
            yes: *yes,
        };
        return desktop::run(&ferro, asked, out);
    }
    // What cannot be opened is told in a message, by the session.
    if let Command::Session = &cli.command {
        session::run(&paths)?;
        return Ok(ExitCode::SUCCESS);
    }
    let mut ferro = Ferro::open(paths)?;
    // The operations of this command share a batch (`ferro rollback --all`).
    ferro.start_batch();
    ferro.set_stop(out.stop());
    ferro.set_runner(std::sync::Arc::new(administrator::Shown {
        through: ferro_core::homebrew::caskroom::System,
        json: cli.json,
        to: administrator::on_standard_error,
    }));
    named::own(&ferro, &mut cli.command)?;
    out.configure(&ferro);
    // The interface says them itself.
    if !matches!(cli.command, Command::Ui) {
        for warning in ferro.registries().warnings() {
            tracing::warn!("{}", warning.replace('\n', " "));
        }
        if let Some(warning) = ferro.policy_warning() {
            tracing::warn!("{warning}");
        }
    }

    if let Command::Exec {
        packages,
        command,
        yes,
    } = &cli.command
    {
        output::aside();
        return here::exec_with(ferro, packages, command, *yes, out);
    }
    if matches!(cli.command, Command::Ui) {
        use std::io::IsTerminal;
        if out.json || !std::io::stdout().is_terminal() || !std::io::stdin().is_terminal() {
            return Err(ferro_core::Error::NoTerminal);
        }
        // The interface opens the installation each time it needs it.
        let paths = ferro.paths().clone();
        drop(ferro);
        ferro_tui::run(
            &paths,
            ferro_tui::Theme {
                colors: out.colors(),
            },
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    let done = match general::run(&mut ferro, cli, out) {
        Ok(None) => own(&mut ferro, cli, &cli.command, out),
        Ok(Some(code)) => Ok(code),
        Err(error) => Err(error),
    };
    if let Err(error) = &done {
        near::advise(&ferro, &cli.command, error, out);
    }
    done
}

/// The file of the policy of the machine, when there is one: the commands that change the
/// policy of an environment leave it alone.
fn stays(ferro: &Ferro) -> Option<&Path> {
    let (file, held) = ferro.machine_policy()?;
    (*held != InForce::Absent).then_some(file)
}

/// A command, for the packages of FERRO's own registries.
fn own(
    ferro: &mut Ferro,
    cli: &Cli,
    command: &Command,
    out: &mut Output,
) -> Result<ExitCode, ferro_core::Error> {
    match command {
        Command::Version
        | Command::Completions { .. }
        | Command::Activate { .. }
        | Command::HookEnv { .. }
        | Command::Current
        | Command::Which { .. }
        | Command::Exec { .. }
        | Command::Ui
        | Command::Session
        | Command::Unuse { .. } => unreachable!("handled above"),
        Command::Install {
            packages,
            dry_run,
            yes,
            ..
        } if packages.is_empty() => {
            return here::install_asked(ferro, *dry_run || cli.explain, *yes, out);
        }
        Command::Use {
            packages,
            global,
            yes,
        } => return here::use_versions(ferro, packages, *global, *yes, out),
        Command::Install {
            packages,
            yes,
            side_by_side: true,
            ..
        } => {
            out.banner();
            let mut kept = Vec::new();
            for (at, spec) in packages.iter().enumerate() {
                out.then(packages[at..].to_vec());
                out.go_on()?;
                let plan = ferro.plan_side_by_side(spec)?;
                out.plan(&plan, false);
                confirm_builds(ferro, &plan, *yes, out)?;
                out.then(packages[at + 1..].to_vec());
                let package = out.stoppable(output::names(&plan), |out| {
                    ferro.install_side_by_side(&plan, out)
                })?;
                out.done(
                    &package.name,
                    &format!(
                        "{} installed side by side: {}",
                        package.version,
                        package.bins.join(", ")
                    ),
                );
                kept.push(package);
            }
            if out.json {
                out.json(&json!({ "kept": kept }));
            }
        }
        Command::Install {
            packages,
            force,
            no_dependencies,
            dry_run,
            build_from_source,
            yes,
            ..
        } => {
            let targets = packages
                .iter()
                .map(|p| Target::parse(p))
                .collect::<Result<Vec<_>, _>>()?;
            let options = InstallOptions {
                force: *force,
                no_dependencies: *no_dependencies,
                build_from_source: *build_from_source,
            };
            out.banner();
            out.step("Resolving packages...");
            let plan = ferro.plan_install(&targets, options)?;
            if cli.explain {
                let explanation = ferro.explain_plan(&plan);
                if out.json {
                    out.json(&explanation);
                } else {
                    out.explanation(&explanation);
                }
                return Ok(ExitCode::SUCCESS);
            }
            out.plan(&plan, *dry_run);
            if !*force {
                note_held(ferro, &plan, out);
            }
            confirm_builds(ferro, &plan, *yes || *dry_run, out)?;
            if *dry_run {
                if out.json {
                    out.json(&output::plan_json(&plan, &[]));
                }
                return Ok(ExitCode::SUCCESS);
            }
            let installed = out.stoppable(output::names(&plan), |out| ferro.install(&plan, out))?;
            if out.json {
                out.json(&output::plan_json(&plan, &installed));
            } else {
                out.installed(&installed, &plan);
            }
        }
        Command::Uninstall {
            packages,
            force,
            dry_run,
            ..
        } => {
            if cli.explain {
                let names: Vec<String> = packages
                    .iter()
                    .map(|p| p.split('@').next().unwrap_or(p).to_owned())
                    .collect();
                let explanation = ferro.explain_uninstall(&names, *force)?;
                if out.json {
                    out.json(&explanation);
                } else {
                    out.explanation(&explanation);
                }
                return Ok(ExitCode::SUCCESS);
            }
            let mut targets = Vec::new();
            for target in packages {
                let (name, version) = match target.split_once('@') {
                    Some((name, version)) => (name, Some(version)),
                    None => (target.as_str(), None),
                };
                // Named like a package: a typo is told apart from "not installed".
                let name = ferro_model::PackageName::new(name)?;
                targets.push((ferro.is_here(name.as_str(), version)?, name, version));
            }
            // What is not here fails before anything is removed.
            targets.sort_by_key(|(here, ..)| *here);
            if *dry_run {
                let asked: Vec<_> = targets.iter().map(|(_, n, v)| (n.as_str(), *v)).collect();
                let going = ferro.would_uninstall(&asked, *force)?;
                for package in &going {
                    out.note(&format!("  {} {}", package.name, package.version));
                }
                let plan = going
                    .iter()
                    .map(|p| json!({ "name": p.name, "version": p.version }));
                brew::would_go(plan.collect(), out);
                return Ok(ExitCode::SUCCESS);
            }
            let mut removed = Vec::new();
            for (_, name, version) in targets {
                let active = ferro.installed(name.as_str())?;
                let package = match version {
                    // A version kept side by side, not the active one.
                    Some(version) if active.as_ref().is_none_or(|a| a.version != version) => {
                        ferro.remove_kept(name.as_str(), version)?
                    }
                    _ => ferro.uninstall(name.as_str(), *force)?,
                };
                out.done(&package.name, &format!("{} uninstalled", package.version));
                removed.push(package);
            }
            if out.json {
                out.json(&json!({ "uninstalled": removed }));
            } else {
                out.summary(removed.len(), "removed");
            }
        }
        Command::List {
            released: true,
            dependencies,
            ..
        } => {
            let list = ferro.released(*dependencies)?;
            let withdrawn = ferro.withdrawn()?;
            if out.json {
                out.json(&withdrawn::list_json(&list.packages, &withdrawn));
            } else {
                out.released(&list);
                withdrawn::warn(out, &withdrawn);
            }
        }
        Command::List {
            versions,
            dependencies,
            released: false,
        } => {
            let packages = ferro.list()?;
            let withdrawn = ferro.withdrawn()?;
            if out.json {
                match withdrawn.is_empty() {
                    true => out.json(&packages),
                    false => out.json(&withdrawn::list_json(&packages, &withdrawn)),
                }
            } else {
                out.list(&packages, *versions, *dependencies);
                withdrawn::warn(out, &withdrawn);
            }
        }
        Command::Info { package } => {
            let info = ferro.info(&Target::parse(package)?)?;
            if out.json {
                out.json(&output::info_json(&info));
            } else {
                out.info(&info);
            }
        }
        Command::Search { query, category } => {
            let results = ferro.search(query.as_deref().unwrap_or(""), category.as_deref())?;
            if out.json {
                out.json(&output::search_json(&results));
            } else {
                out.search(&results);
            }
        }
        Command::Outdated => {
            let ended = ferro.without_project()?;
            withdrawn::own_outdated(ferro, !ended.is_empty(), out)?;
            if !out.json && !ended.is_empty() {
                graph::on_their_way_out(&ended, out);
            }
        }
        Command::Upgrade {
            packages,
            dry_run,
            yes,
            ..
        } => {
            out.banner();
            out.step("Looking for newer versions...");
            let plan = ferro.plan_upgrade(packages)?;
            if cli.explain {
                let explanation = ferro.explain_plan(&plan);
                if out.json {
                    out.json(&explanation);
                } else {
                    out.explanation(&explanation);
                }
                return Ok(ExitCode::SUCCESS);
            }
            out.plan(&plan, *dry_run);
            note_held(ferro, &plan, out);
            out.unfollowed(&plan.unfollowed);
            confirm_builds(ferro, &plan, *yes || *dry_run, out)?;
            if *dry_run {
                if out.json {
                    out.json(&output::plan_json(&plan, &[]));
                }
                return Ok(ExitCode::SUCCESS);
            }
            let upgraded = out.stoppable(output::names(&plan), |out| ferro.install(&plan, out))?;
            if out.json {
                out.json(&output::plan_json(&plan, &upgraded));
            } else {
                let over =
                    upgraded.is_empty() && packages.is_empty() && brew::gets_nothing_newer(ferro);
                out.upgraded(&upgraded, &plan, over);
            }
        }
        Command::Brew { kind, command } => return brew::run(ferro, command, kind, out),
        Command::Pin { package } => {
            let (name, version) = ferro.pin(package)?;
            if out.json {
                out.json(&json!({ "pinned": name, "version": version }));
            } else {
                out.done(&name, &format!("pinned at {version}"));
            }
        }
        Command::Unpin { package } => {
            let released = ferro.unpin(package)?;
            if out.json {
                out.json(&json!({ "unpinned": package, "was_pinned": released }));
            } else if released {
                out.done(package, "unpinned");
            } else {
                out.line(&format!("{package} was not pinned"));
            }
        }
        Command::Pins => {
            let pins = ferro.pins()?;
            if out.json {
                let pins: Vec<_> = pins
                    .iter()
                    .map(|(name, version, at)| json!({ "name": name, "version": version, "pinned_at": at }))
                    .collect();
                out.json(&pins);
            } else {
                out.pins(&pins);
            }
        }
        Command::Autoremove { dry_run } => {
            let done = if *dry_run {
                ferro.plan_autoremove()?
            } else {
                ferro.autoremove()?
            };
            if out.json {
                out.json(
                    &json!({ "removed": done.removed, "left": done.left, "dry_run": dry_run }),
                );
            } else {
                out.autoremoved(&done, *dry_run);
            }
            if done.left.iter().any(|package| package.failed) {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Cleanup { all, dry_run } => {
            let report = ferro.cleanup(*all, *dry_run)?;
            if out.json {
                out.json(&json!({ "cleanup": report, "dry_run": dry_run }));
            } else {
                out.cleanup(&report, *dry_run);
            }
        }
        Command::Cache { command } => match command {
            CacheCommand::Info => {
                let usage = ferro.cache_usage();
                let path = ferro.paths().cache();
                let cloned = ferro.cloned()?;
                if out.json {
                    out.json(&json!({
                        "files": usage.files,
                        "bytes": usage.bytes,
                        "path": path,
                        "enabled": ferro.config().cache.enabled,
                        "cloned": { "files": cloned.files, "bytes": cloned.bytes },
                    }));
                } else {
                    out.cache_info(
                        usage.files,
                        usage.bytes,
                        &path,
                        ferro.config().cache.enabled,
                    );
                    out.cloned(cloned.files, cloned.bytes);
                }
            }
            CacheCommand::List => {
                let entries = ferro.cache_entries()?;
                if out.json {
                    out.json(&entries);
                } else {
                    out.cache_list(&entries);
                }
            }
            CacheCommand::Clean => {
                let report = ferro.cleanup(false, false)?;
                if out.json {
                    out.json(&json!({ "cleanup": report }));
                } else {
                    out.cleanup(&report, false);
                }
            }
            CacheCommand::Clear => {
                let freed = ferro.cache_clear()?;
                if out.json {
                    out.json(&json!({ "files": freed.files, "bytes": freed.bytes }));
                } else {
                    out.done(
                        "cache",
                        &format!(
                            "{} artifact(s) removed, {} freed",
                            freed.files,
                            output::size(freed.bytes)
                        ),
                    );
                }
            }
        },
        Command::Rollback {
            package,
            transaction,
            all: true,
            dry_run,
            yes,
            ..
        } => {
            let _ = package;
            let plans = ferro.plan_rollback_batch(*transaction)?;
            for rollback in &plans {
                out.rollback_plan(rollback, *dry_run);
            }
            let builds: Vec<(String, String, Vec<String>)> = plans
                .iter()
                .filter(|r| r.build)
                .filter_map(|r| match &r.action {
                    ferro_core::RollbackAction::Restore { formula, .. } => Some(formula),
                    _ => None,
                })
                .map(|formula| {
                    Ok((
                        formula.package.name.clone(),
                        formula.package.version.clone(),
                        ferro.build_steps(formula)?,
                    ))
                })
                .collect::<Result<_, ferro_core::Error>>()?;
            if !builds.is_empty() {
                let isolation = ferro.build_isolation()?.map(|i| i.to_string());
                out.build_notice(&builds, isolation.as_deref());
                accept(*yes || *dry_run, out)?;
            }
            if *dry_run {
                if out.json {
                    let plans: Vec<_> = plans
                        .iter()
                        .map(|r| output::rollback_json(r, None, true))
                        .collect();
                    out.json(&plans);
                }
                return Ok(ExitCode::SUCCESS);
            }
            let restored = ferro.rollback_batch(*transaction, true, out)?;
            if out.json {
                let done: Vec<_> = plans
                    .iter()
                    .zip(&restored)
                    .map(|(r, p)| output::rollback_json(r, p.as_ref(), false))
                    .collect();
                out.json(&done);
            } else {
                for (rollback, package) in plans.iter().zip(&restored) {
                    out.rolled_back(rollback, package.as_ref());
                }
                for (name, version) in ferro.left_beside(&plans)? {
                    out.hint(&format!(
                        "{name} {version} stays the active version: what it replaced is beside it \
                         (`ferro list {name}`, `ferro switch {name} <version>`)."
                    ));
                }
            }
        }
        Command::Rollback {
            package,
            transaction,
            dry_run,
            yes,
            ..
        } => {
            let rollback = match package {
                Some(package) => ferro.plan_rollback_package(package)?,
                None => ferro.plan_rollback(*transaction)?,
            };
            out.rollback_plan(&rollback, *dry_run);
            if rollback.build
                && let ferro_core::RollbackAction::Restore { formula, .. } = &rollback.action
            {
                let steps = ferro.build_steps(formula)?;
                let isolation = ferro.build_isolation()?.map(|i| i.to_string());
                out.build_notice(
                    &[(
                        formula.package.name.clone(),
                        formula.package.version.clone(),
                        steps,
                    )],
                    isolation.as_deref(),
                );
                accept(*yes || *dry_run, out)?;
            }
            if *dry_run {
                if out.json {
                    out.json(&output::rollback_json(&rollback, None, true));
                }
                return Ok(ExitCode::SUCCESS);
            }
            let restored = ferro.rollback(&rollback, out)?;
            if out.json {
                out.json(&output::rollback_json(&rollback, restored.as_ref(), false));
            } else {
                out.rolled_back(&rollback, restored.as_ref());
            }
        }
        Command::Snapshot { command } => return snapshot(ferro, command, out),
        Command::Policy { command } => match command {
            PolicyCommand::Show => {
                ferro.policy_usable()?;
                let here = ferro.environment_policy().cloned().unwrap_or_default();
                let file = ferro.policy_file();
                let machine = ferro.machine_policy();
                let machine = machine.and_then(|(at, held)| Some((at, held, held.policy()?)));
                let (of, held) = ferro.followed_policy();
                let followed = of.zip(held.policy());
                if out.json {
                    let machine = machine.map(|(file, held, policy)| {
                        json!({ "file": file, "policy": policy, "problem": held.problem() })
                    });
                    out.json(&json!({
                        "file": file,
                        "exists": file.is_file(),
                        "policy": here,
                        "machine": machine,
                        "followed": followed.map(|(of, rules)| policy::followed_json(of, rules)),
                    }));
                } else {
                    if let Some((at, _, policy)) = &machine {
                        let whose = "it holds for every account, profile and FERRO_HOME";
                        out.line(&format!("# {}, of this machine: {whose}", at.display()));
                        crate::output::say(&policy.to_toml());
                        out.line("");
                    }
                    if let Some((of, rules)) = &followed {
                        out.line(&policy::title(of));
                        crate::output::say(&rules.to_show());
                        out.line("");
                    }
                    let others = machine.is_some() || followed.is_some();
                    if !file.is_file() {
                        let none = match others {
                            true => "No other policy in this environment",
                            false => "No policy: the default rules apply",
                        };
                        out.line(&format!(
                            "{none} ({} would hold it; `ferro policy apply <file>`).",
                            file.display()
                        ));
                    } else {
                        out.line(&format!("# {}", file.display()));
                        crate::output::say(&here.to_toml());
                        if others {
                            out.line("\n# What one of them refuses is refused.");
                        }
                    }
                    for apart in ferro.policies_apart() {
                        out.warning(&apart);
                    }
                }
            }
            PolicyCommand::Test { file } => {
                let candidate = match file {
                    Some(file) => Some(ferro_core::Policy::load(file)?),
                    None => None,
                };
                let check = ferro.policy_check(candidate.as_ref())?;
                if out.json {
                    // Whoever wants a report writes it to a file.
                    let judged = match &candidate {
                        Some(policy) => vec![policy],
                        None => ferro.policies(),
                    };
                    let from = judged.iter().map(|policy| json!({ "from": policy.origin }));
                    let mut policies: Vec<_> = from.collect();
                    if candidate.is_none()
                        && let Some((_, held)) = ferro.machine_policy()
                        && let (Some(_), Some(problem)) = (held.policy(), held.problem())
                    {
                        policies[0]["problem"] = problem.into();
                    }
                    out.json(&json!({
                        "valid": true,
                        "violations": check.violations,
                        "not_judged": check.not_judged,
                        "policies": policies,
                        "ferro": env!("CARGO_PKG_VERSION"),
                    }));
                } else {
                    let policies = match candidate {
                        Some(_) => 1,
                        None => ferro.policies().len(),
                    };
                    out.policy_check(&check, policies);
                }
                if !check.violations.is_empty() {
                    return Ok(ExitCode::FAILURE);
                }
            }
            PolicyCommand::Apply { file, force } => {
                let policy = ferro_core::Policy::load(file)?;
                let check = ferro.policy_check(Some(&policy))?;
                let broken = !check.violations.is_empty();
                if broken && !force {
                    out.violations(&check);
                    return Err(ferro_core::Error::PolicyFile {
                        origin: file.display().to_string(),
                        problem: format!(
                            "{} installed package(s) break it: uninstall or stop them, or apply it with --force",
                            check.names().len()
                        ),
                    });
                }
                let (written, lost) = ferro.policy_apply(&policy)?;
                if out.json {
                    out.json(&json!({
                        "applied": written,
                        "not_kept": lost,
                        "violations": check.violations,
                        "not_judged": check.not_judged,
                        "machine": stays(ferro),
                        "followed": policy::followed_name(ferro),
                    }));
                } else {
                    out.done("policy", &format!("in force: {}", written.display()));
                    if !lost.is_empty() {
                        out.warning(&format!(
                            "{} is a new file, and could not keep of the one that was there: {}",
                            written.display(),
                            lost.join(", ")
                        ));
                    }
                    if broken || !check.not_judged.is_empty() {
                        out.policy_check(&check, 1);
                    }
                    for (other, _) in policy::others(ferro) {
                        out.line(&format!(
                            "{other} holds too: what one of them refuses is refused."
                        ));
                    }
                    for apart in ferro.policies_apart() {
                        out.warning(&apart);
                    }
                    if let Err(unusable) = ferro.policy_usable() {
                        out.warning(&unusable.to_string());
                    }
                }
            }
            PolicyCommand::Clear => {
                let existed = ferro.policy_clear()?;
                if out.json {
                    out.json(&json!({
                        "cleared": existed,
                        "machine": stays(ferro),
                        "followed": policy::followed_name(ferro),
                    }));
                } else {
                    let others = policy::others(ferro);
                    match (existed, others.is_empty()) {
                        (true, true) => out.done("policy", "removed: the default rules apply"),
                        (true, false) => out.done("policy", "removed, for this environment"),
                        (false, true) => out.line("There was no policy."),
                        (false, false) => out.line("There was no policy in this environment."),
                    }
                    for (other, how) in others {
                        out.line(&format!("{other} stays: {how}."));
                    }
                    if let Err(unusable) = ferro.policy_usable() {
                        out.warning(&unusable.to_string());
                    }
                }
            }
            PolicyCommand::Follow { registry, yes } => {
                return policy::follow(ferro, registry, *yes, out);
            }
            PolicyCommand::Unfollow { yes } => return policy::unfollow(ferro, *yes, out),
        },
        Command::Verify {
            packages,
            package,
            deep,
            run,
            allow_no_isolation,
        } => {
            let names: Vec<String> = packages.iter().chain(package).cloned().collect();
            let how = formula::trying(*allow_no_isolation);
            if *run {
                // Said before the files are read, which may take long.
                ferro.trying(how)?;
            }
            let report = general::verify(ferro, &names, *deep, out)?;
            if !out.json {
                out.verify(&report);
            }
            let mut passed = true;
            if *run {
                let (tests, all) = formula::verify_run(ferro, &names, &report, how, out)?;
                let mut whole = json!(report);
                whole["tests"] = json!(tests);
                out.json_only(&whole);
                passed = all;
            } else {
                out.json_only(&report);
            }
            if !report.intact() || !passed {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Reproduce {
            packages,
            yes,
            pack,
        } => {
            return reproduce::run(ferro, packages, *yes, pack.as_deref(), out);
        }
        Command::Quarantine {
            command,
            package,
            reason,
        } => match (command, package) {
            (Some(QuarantineCommand::Inspect { package }), _) => {
                let report = ferro.quarantine_inspect(package, out)?;
                if out.json {
                    out.json(&report);
                } else {
                    out.verify(&report);
                }
            }
            (Some(QuarantineCommand::Restore { package }), _) => {
                let restored = ferro.quarantine_restore(package)?;
                let check = ferro.verify(std::slice::from_ref(package), false, out)?;
                if out.json {
                    out.json(&json!({ "restored": restored, "verification": check }));
                } else {
                    out.done(
                        &restored.name,
                        &format!(
                            "out of quarantine: {} command(s) and {} file(s) back",
                            restored.commands.len(),
                            restored.files
                        ),
                    );
                    let installed = ferro.installed(&restored.name)?;
                    let withdrawn = installed.map(|p| ferro.withdrawn_here(&p)).transpose()?;
                    let withdrawn = withdrawn.flatten();
                    if !check.intact() {
                        out.line(&format!(
                            "warning: its files are still not what was installed{}",
                            match &withdrawn {
                                // What to do is said next.
                                Some(_) => String::new(),
                                None => format!(
                                    ": `ferro install --force {}` installs it again",
                                    restored.name
                                ),
                            }
                        ));
                    }
                    if let Some(withdrawn) = withdrawn {
                        out.warning(&withdrawn.line());
                    }
                }
            }
            (Some(QuarantineCommand::List), _) => {
                let list = ferro.quarantined()?;
                if out.json {
                    out.json(&list);
                } else if list.is_empty() {
                    out.line("No package is in quarantine.");
                } else {
                    for q in &list {
                        out.line(&format!(
                            "{:<14} {:<10} since {}: {}",
                            q.name,
                            q.version,
                            ferro_model::format_date(q.at),
                            q.reason
                        ));
                    }
                }
            }
            (None, Some(package)) => {
                let report = ferro.verify(std::slice::from_ref(package), false, out)?;
                let reason = reason.clone().unwrap_or_else(|| {
                    let issues: usize = report.packages.iter().map(|p| p.issues.len()).sum();
                    if issues == 0 {
                        "asked by the user".to_owned()
                    } else {
                        format!("{issues} difference(s) with what was installed")
                    }
                });
                let quarantine = ferro.quarantine(package, &reason, &report)?;
                if out.json {
                    out.json(&quarantine);
                } else {
                    out.done(
                        &quarantine.name,
                        &format!(
                            "in quarantine: {} command(s) off the PATH, {} file(s) no longer executable{}",
                            quarantine.commands.len(),
                            quarantine.files,
                            if quarantine.service_stopped { ", its service stopped" } else { "" }
                        ),
                    );
                    if let Some(file) = &quarantine.report_file {
                        out.line(&format!("Incident report: {}", file.display()));
                    }
                    out.line("A copy run by its full path, or given back its permission, is not stopped.");
                }
            }
            (None, None) => {
                return Err(ferro_core::Error::NotQuarantined(
                    "(no package named)".to_owned(),
                ));
            }
        },
        Command::Clean { dry_run, deep, yes } => {
            let plan = ferro.plan_clean(*deep)?;
            if out.json && *dry_run {
                out.json(&json!({ "plan": plan, "total": plan.total() }));
                return Ok(ExitCode::SUCCESS);
            }
            out.clean_plan(&plan);
            if plan.is_empty() || *dry_run {
                if *dry_run && !plan.is_empty() {
                    out.line("Dry run: nothing was removed.");
                }
                return Ok(ExitCode::SUCCESS);
            }
            if !out.agreed(*yes, "Remove all of this?") {
                return Ok(ExitCode::FAILURE);
            }
            let done = ferro.clean(&plan)?;
            let failed: Vec<_> = done.left.iter().filter(|p| p.failed).cloned().collect();
            if out.json {
                out.json(&json!({ "plan": plan, "freed": done.freed, "left": done.left }));
            } else {
                out.left(&failed);
                out.done("clean", &format!("{} freed", output::size(done.freed)));
            }
            if !failed.is_empty() {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Update { tap } => update(ferro, tap.as_deref(), out)?,
        Command::Tap { command } => match command {
            TapCommand::List => {
                let taps = ferro.taps()?;
                if out.json {
                    out.json(&taps);
                } else {
                    out.taps(&taps);
                }
            }
            TapCommand::Add {
                name,
                source,
                key,
                threshold,
            } => {
                out.step(&format!("Fetching {source}..."));
                let info = ferro.tap_add(name, source, key_set(key, *threshold).as_deref())?;
                if out.json {
                    out.json(&info);
                } else {
                    out.tap_added(&info);
                }
            }
            TapCommand::Remove { name, force } => {
                let tap = ferro.tap_remove(name, *force)?;
                if out.json {
                    out.json(&json!({ "removed": tap }));
                } else {
                    out.done(&tap.name, "removed");
                    if policy::followed_name(ferro) == Some(&tap.name) {
                        out.line("Its policy is still followed: `ferro policy unfollow` stops it.");
                    }
                }
            }
            TapCommand::Info { name } => {
                let info = ferro.tap_info(name)?;
                if out.json {
                    out.json(&info);
                } else {
                    out.tap_info(&info);
                }
            }
            TapCommand::Update { name } => update(ferro, name.as_deref(), out)?,
            TapCommand::Verify { name } if name == "official" => {
                let (official, attestation) = ferro.official_verify()?;
                if out.json {
                    out.json(&serde_json::json!({
                        "official": official,
                        "attestation": attestation,
                    }));
                } else {
                    out.official_verified(&official, attestation.as_ref());
                }
            }
            TapCommand::Verify { name } => {
                let verified = ferro.tap_verify(name)?;
                if out.json {
                    out.json(&verified);
                } else {
                    out.signed(name, &verified);
                }
            }
            TapCommand::Policy {
                name,
                builds,
                hosts,
                provenance,
            } => {
                let tap = if builds.is_none() && hosts.is_none() && provenance.is_none() {
                    ferro.tap_info(name)?.tap
                } else {
                    let hosts = hosts.as_ref().map(|hosts| {
                        if hosts.iter().any(|h| h == "any") {
                            Vec::new()
                        } else {
                            hosts.clone()
                        }
                    });
                    ferro.tap_policy(
                        name,
                        builds.as_deref().map(|b| b == "allow"),
                        hosts,
                        provenance.as_deref().map(|p| p == "declared"),
                    )?
                };
                if out.json {
                    out.json(&json!({
                        "name": tap.name,
                        "allow_builds": tap.allow_builds,
                        "hosts": tap.hosts,
                        "declared_origin": tap.declared_origin,
                    }));
                } else {
                    out.policy(&tap);
                }
            }
            TapCommand::Key {
                name,
                key,
                threshold,
                remove,
            } => {
                let keys = if *remove {
                    None
                } else {
                    key_set(key, *threshold)
                };
                let tap = ferro.tap_key(name, keys.as_deref())?;
                if out.json {
                    out.json(&tap);
                } else {
                    match &tap.key {
                        Some(key) => out.done(&tap.name, &format!("now signed with {key}")),
                        None => out.done(
                            &tap.name,
                            "is no longer signed: its signature is not checked",
                        ),
                    }
                }
            }
            TapCommand::Sign { .. }
            | TapCommand::Withdraw { .. }
            | TapCommand::Delegate { .. }
            | TapCommand::Rotate { .. } => {
                unreachable!("handled above")
            }
        },
        Command::Key { .. } => unreachable!("handled above"),
        Command::Bundle { command } => return bundle(ferro, command, out),
        Command::Mirror { command } => return mirror::run(ferro, command, out),
        Command::Profile { command } => return profile(ferro, command, out),
        Command::Versions { package } => {
            let (active, kept) = ferro.versions(package)?;
            if out.json {
                let mut found = json!({ "active": active, "kept": kept });
                let withdrawn = ferro.withdrawn()?;
                let withdrawn = withdrawn.iter().filter(|w| w.name == *package);
                let withdrawn: Vec<_> = withdrawn.collect();
                if !withdrawn.is_empty() {
                    found["withdrawn"] = json!(withdrawn);
                }
                out.json(&found);
            } else if active.is_none() && kept.is_empty() {
                out.line(&format!("{package} is not installed"));
            } else {
                if let Some(active) = &active {
                    out.line(&format!(
                        "* {:<12} active: {}",
                        active.version,
                        active.bins.join(", ")
                    ));
                }
                for version in &kept {
                    out.line(&format!(
                        "  {:<12} kept: {}",
                        version.version,
                        version.bins.join(", ")
                    ));
                }
                let mut withdrawn = ferro.withdrawn()?;
                withdrawn.retain(|w| w.name == *package);
                withdrawn::warn(out, &withdrawn);
            }
        }
        Command::Switch { package, version } => {
            let (active, kept) = ferro.switch(package, version)?;
            let withdrawn = ferro.withdrawn_here(&kept)?;
            if out.json {
                out.json(&json!({ "active": active, "kept": kept, "withdrawn": withdrawn }));
            } else {
                out.done(
                    &active.name,
                    &format!(
                        "{} is active; {} is kept as {}",
                        active.version,
                        kept.version,
                        kept.bins.join(", ")
                    ),
                );
                if let Some(withdrawn) = withdrawn {
                    out.warning(&withdrawn.line());
                }
            }
        }
        Command::Formula { command } => return formula(ferro, command, out),
        Command::FerroSelf { .. } | Command::Desktop { .. } => unreachable!("handled above"),
        Command::Watch {
            packages,
            interval,
            once,
            quarantine,
        } => return watch(ferro, packages, *interval, *once, *quarantine, out),
        Command::Env { command } => return environment(ferro, command.as_ref(), out),
        Command::Conflict { packages } => {
            let path: Vec<std::path::PathBuf> = std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).collect())
                .unwrap_or_default();
            let conflicts = ferro.conflicts(packages, &path)?;
            if out.json {
                out.json(&conflicts);
            } else if conflicts.is_empty() {
                out.line(match packages.is_empty() {
                    true if general::has_theirs(ferro) => {
                        "No conflict between the packages of FERRO's own registries. Those of Homebrew are not compared: none is installed over the file of another."
                    }
                    true => "No conflict between the installed packages.",
                    false => "No conflict: they can be installed.",
                });
            } else {
                for conflict in &conflicts {
                    out.line(&format!("{:<10} {}", conflict.kind, conflict.detail));
                    if let Some(fix) = &conflict.fix {
                        out.line(&format!("{:<10} → {fix}", ""));
                    }
                }
                out.line(&format!("{} conflict(s).", conflicts.len()));
            }
            return Ok(if conflicts.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            });
        }
        Command::Services { command } => match command {
            ServicesCommand::List => {
                let services = ferro.services()?;
                if out.json {
                    out.json(&services);
                } else {
                    out.services(&services, &ferro.service_manager().to_string());
                }
            }
            ServicesCommand::Info { package } => {
                let (info, file) = ferro.service_info(package)?;
                if out.json {
                    out.json(&json!({ "service": info, "manager_file": file }));
                } else {
                    out.service_info(&info, &file);
                }
            }
            ServicesCommand::Start { package } | ServicesCommand::Restart { package } => {
                let info = ferro.service_start(package)?;
                if out.json {
                    out.json(&info);
                } else {
                    out.done(
                        &info.package,
                        &format!("started ({}), log in {}", info.state, info.log.display()),
                    );
                }
            }
            ServicesCommand::Stop { package } => {
                let info = ferro.service_stop(package)?;
                if out.json {
                    out.json(&info);
                } else {
                    out.done(&info.package, "stopped");
                }
            }
        },
        Command::History { limit } => {
            let history = ferro.history(*limit)?;
            if out.json {
                out.json(&history);
            } else {
                out.history(&history);
            }
        }
        Command::Audit {
            packages,
            vulnerabilities: true,
            as_homebrew,
            brewfile,
            severity,
            fix_available,
            no_fix_available,
            ..
        } => {
            let only = vulns::Only {
                severity: severity.as_deref().map(vulns::severity),
                corrected: (*fix_available || *no_fix_available).then_some(*fix_available),
            };
            let mut packages = packages.clone();
            let mut absent = Vec::new();
            if let Some(file) = brewfile {
                let [here, others] = vulns::listed(ferro, file)?;
                packages.extend(here);
                absent = others;
                if packages.is_empty() && absent.is_empty() {
                    out.json_only(&serde_json::json!({ "packages": [] }));
                    return Ok(ExitCode::SUCCESS);
                }
            }
            return vulns::run(ferro, &packages, &absent, only, *as_homebrew, out);
        }
        Command::Audit { packages, deep, .. } => {
            let audits = if *deep {
                ferro.audit_deep(packages, out)?
            } else {
                ferro.audit(packages)?
            };
            let broken = audits.iter().any(|a| a.status == Status::Failure);
            if out.json {
                out.json(&audits);
            } else {
                let theirs = packages.is_empty() && general::has_theirs(ferro);
                if !(audits.is_empty() && theirs) {
                    out.audit(&audits);
                }
                if theirs {
                    out.line("The packages of Homebrew are not audited here: `ferro verify --deep` compares them with what Homebrew signed.");
                }
                if packages.is_empty() {
                    match ferro.policy_check_homebrew() {
                        Ok(check) => out.audit_homebrew(&check),
                        // It is no part of the audit, whose result stays what it is.
                        Err(error) => out.warning(&format!(
                            "whether the packages of Homebrew follow the policy is not known: {error}"
                        )),
                    }
                }
            }
            if broken {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Doctor {
            report: Some(file), ..
        } => write_report(&ferro.report()?, file, out)?,
        Command::Doctor {
            list_checks: true, ..
        } => {
            let names = ferro_core::CHECKS.map(|name| match brew::as_brew() {
                true => format!("check_{}", name.to_lowercase().replace('-', "_")),
                false => name.to_owned(),
            });
            names.iter().for_each(|name| out.line(name));
            out.json_only(&names.as_slice());
        }
        Command::Doctor {
            fix,
            yes,
            checks: asked,
            ..
        } => {
            let mut only = Vec::new();
            for name in asked {
                let known = ferro_core::check_named(name);
                only.push(known.ok_or_else(|| ferro_core::Error::UnknownCheck(name.clone()))?);
            }
            // Those who only have packages of Homebrew need nothing of what FERRO needs for its
            // own: another directory on the PATH, the tools that build.
            let as_brew = brew::as_brew();
            let brew_alone = as_brew && ferro.list().is_ok_and(|own| own.is_empty());
            let look = |ferro: &Ferro| {
                let mut checks = ferro.doctor();
                checks.retain(|check| {
                    let name = ferro_core::check_named(check.name).unwrap_or(check.name);
                    let of_ferro = ["PATH", "build-tools", "build-isolation"].contains(&name);
                    (only.is_empty() || only.contains(&name)) && !(brew_alone && of_ferro)
                });
                checks
            };
            let checks = look(ferro);
            if !*fix {
                // As with Homebrew, `brew doctor` fails as soon as there is something to say.
                let broken = checks.iter().any(|c| match as_brew {
                    true => c.status != Status::Ok,
                    false => c.status == Status::Failure,
                });
                if out.json && as_brew {
                    out.json(&brewsay::findings(&checks));
                } else if out.json {
                    out.json(&checks);
                } else {
                    out.doctor(&checks);
                }
                return Ok(if broken {
                    ExitCode::FAILURE
                } else {
                    ExitCode::SUCCESS
                });
            }
            let fixes: Vec<ferro_core::Fix> =
                checks.iter().filter_map(|c| c.action.clone()).collect();
            if !out.json {
                out.doctor(&checks);
            }
            let mut applied = Vec::new();
            if fixes.is_empty() {
                out.line("Nothing FERRO can correct by itself.");
            } else {
                out.line("FERRO will:");
                for fix in &fixes {
                    out.line(&format!("  - {}", fix.describe()));
                }
                if !out.agreed(*yes, "Apply these corrections?") {
                    return Ok(ExitCode::FAILURE);
                }
                for fix in &fixes {
                    match ferro.apply_fix(fix, *yes, out) {
                        Ok(message) => {
                            out.done("doctor", &message);
                            applied.push(json!({ "fix": fix.describe(), "done": message }));
                        }
                        Err(error) => {
                            out.error(&error);
                            applied
                                .push(json!({ "fix": fix.describe(), "error": error.to_string() }));
                        }
                    }
                }
            }
            let after = look(ferro);
            let broken = after.iter().any(|c| c.status == Status::Failure);
            if out.json {
                out.json(&json!({ "before": checks, "applied": applied, "after": after }));
            } else if !fixes.is_empty() {
                out.line("");
                out.doctor(&after);
            }
            if broken {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Sbom {
            packages,
            format,
            output,
        } => sbom::run(ferro, packages, *format, output.as_deref(), out)?,
        Command::Why {
            package,
            tree,
            reverse,
        } => {
            if *tree || *reverse {
                let tree = ferro.why_tree(package, *reverse)?;
                if out.json {
                    out.json(&tree);
                } else {
                    out.tree(&tree);
                }
            } else {
                let why = ferro.why(package)?;
                if out.json {
                    out.json(&why);
                } else {
                    out.why(&why);
                }
            }
        }
        Command::Graph(asked) => graph::run(ferro, asked, out)?,
        Command::Config { command } => match command {
            ConfigCommand::List => {
                let settings = ferro.config().list();
                if out.json {
                    let map: serde_json::Map<String, serde_json::Value> = settings
                        .into_iter()
                        .map(|(key, value)| (key.to_owned(), json!(value)))
                        .collect();
                    out.json(&map);
                } else {
                    out.settings(&settings);
                }
            }
            ConfigCommand::Get { key } => {
                let value = ferro.config().get(key)?;
                if out.json {
                    out.json(&json!({ key.as_str(): value }));
                } else {
                    out.line(&value);
                }
            }
            ConfigCommand::Set { key, value } => {
                ferro.set_config(key, value)?;
                out.done(key, &format!("set to {value}"));
            }
            ConfigCommand::Reset => {
                ferro.reset_config()?;
                out.done("configuration", "back to the defaults");
            }
            ConfigCommand::Path => out.line(&ferro.paths().config_file().display().to_string()),
        },
    }
    Ok(ExitCode::SUCCESS)
}

/// Says which versions a plan replaces will stay beside the new ones, because a
/// directory still asks for them in its `ferro.toml`.
fn note_held(ferro: &Ferro, plan: &ferro_core::Plan, out: &Output) {
    for step in &plan.steps {
        let package = &step.formula.package;
        let Some(replaced) = &step.replaces else {
            continue;
        };
        let files = ferro.projects_holding(&package.name, replaced, &package.version);
        if let Some(file) = files.first() {
            out.step(&format!(
                "  {} {replaced} stays beside it: {} asks for it",
                package.name,
                file.display()
            ));
        }
    }
}

/// Shows what the builds of a plan will run, and has the user accept it: `--yes`, or
/// an answer on a terminal. Without either, nothing is built.
fn confirm_builds(
    ferro: &Ferro,
    plan: &ferro_core::Plan,
    accepted: bool,
    out: &mut Output,
) -> Result<(), ferro_core::Error> {
    let builds: Vec<(String, String, Vec<String>)> = plan
        .builds()
        .map(|step| {
            let package = &step.formula.package;
            Ok((
                package.name.clone(),
                package.version.clone(),
                ferro.build_steps(&step.formula)?,
            ))
        })
        .collect::<Result<_, ferro_core::Error>>()?;
    if builds.is_empty() {
        return Ok(());
    }
    let isolation = ferro.build_isolation()?.map(|i| i.to_string());
    out.build_notice(&builds, isolation.as_deref());
    accept(accepted, out)
}

fn accept(accepted: bool, out: &mut Output) -> Result<(), ferro_core::Error> {
    if accepted || out.ask("Build from source?") {
        Ok(())
    } else {
        Err(ferro_core::Error::BuildNotAccepted)
    }
}

/// `ferro formula …`
/// The time of day of an event (UTC), for `ferro watch`.
fn clock(at: i64) -> String {
    let seconds = at.rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds % 3600 / 60,
        seconds % 60
    )
}

fn watch(
    ferro: &mut Ferro,
    packages: &[String],
    interval: u64,
    once: bool,
    quarantine: bool,
    out: &mut Output,
) -> Result<ExitCode, ferro_core::Error> {
    let (mut watch, mut events) = ferro.watch_start(packages)?;
    if !once && !out.json {
        let count = if packages.is_empty() {
            ferro.list()?.len()
        } else {
            packages.len()
        };
        out.line(&format!(
            "Watching {count} package(s), every {interval} s (Ctrl-C stops)."
        ));
        if packages.is_empty() && general::has_theirs(ferro) {
            out.line(
                "Those of Homebrew are not watched: `ferro verify` says what changed in them.",
            );
        }
    }
    let mut changed = false;
    loop {
        for event in &events {
            changed |= event.is_tampering();
            if out.json {
                crate::output::say(&format!(
                    "{}\n",
                    serde_json::to_string(event).unwrap_or_default()
                ));
            } else {
                let mut line = format!(
                    "{}  {:<14} {:<10} {}",
                    clock(event.at),
                    event.package,
                    event.kind,
                    event.path
                );
                match (event.kind, &event.expected, &event.actual) {
                    ("modified", Some(expected), Some(actual)) => line.push_str(&format!(
                        " (SHA-256 {}…, installed {}…)",
                        &actual[..actual.len().min(12)],
                        &expected[..expected.len().min(12)]
                    )),
                    ("upgraded", Some(before), _) => line.push_str(&format!(" (was {before})")),
                    ("command", _, Some(actual)) => line.push_str(&format!(" → {actual}")),
                    _ => {}
                }
                out.line(&line);
            }
        }
        if quarantine {
            let mut names: Vec<&str> = events
                .iter()
                .filter(|e| e.is_tampering())
                .map(|e| e.package.as_str())
                .collect();
            names.dedup();
            for name in names {
                if ferro.quarantined()?.iter().any(|q| q.name == name) {
                    continue;
                }
                let report = ferro.verify(&[name.to_owned()], false, &mut ferro_core::Silent)?;
                let done =
                    ferro.quarantine(name, "changed while ferro watch was watching it", &report)?;
                if !out.json {
                    out.done(
                        &done.name,
                        "put in quarantine (`ferro quarantine restore` puts it back)",
                    );
                }
            }
        }
        if once {
            if !out.json && events.is_empty() {
                out.line("Every watched file is what was installed.");
            }
            return Ok(if changed {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            });
        }
        std::thread::sleep(std::time::Duration::from_secs(interval));
        events = ferro.watch_next(&mut watch)?;
    }
}

fn environment(
    ferro: &Ferro,
    command: Option<&EnvCommand>,
    out: &mut Output,
) -> Result<ExitCode, ferro_core::Error> {
    let shell_path: Vec<std::path::PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let here = |dir: &Option<std::path::PathBuf>| -> Result<std::path::PathBuf, ferro_core::Error> {
        match dir {
            Some(dir) => Ok(dir.clone()),
            None => std::env::current_dir().map_err(|source| ferro_core::Error::Io {
                action: "read",
                path: "the current directory".to_owned(),
                source,
            }),
        }
    };
    let show = EnvCommand::Show { dir: None };
    match command.unwrap_or(&show) {
        EnvCommand::Show { dir } => {
            let env = ferro.environment_in(&here(dir)?, &shell_path)?;
            if out.json {
                out.json(&env);
                return Ok(ExitCode::SUCCESS);
            }
            out.line(&format!(
                "FERRO's environment in {}",
                env.directory.display()
            ));
            out.line("PATH, ahead of the directories of the shell:");
            for entry in &env.path_entries {
                out.line(&format!("  {}  ({})", entry.directory.display(), entry.why));
            }
            if !env.variables.is_empty() {
                out.line("Variables:");
                for variable in &env.variables {
                    out.line(&format!(
                        "  {}={}  ({})",
                        variable.name, variable.value, variable.why
                    ));
                }
            }
            if !env.versions.is_empty() {
                out.line("This directory asks for:");
                for version in &env.versions {
                    out.line(&format!(
                        "  {} {} → {}  ({})",
                        version.package,
                        version.wanted,
                        version
                            .version
                            .as_deref()
                            .unwrap_or("not installed: `ferro install`"),
                        version.file.display()
                    ));
                }
            }
            if !env.services.is_empty() {
                out.line("Services run with:");
                for service in &env.services {
                    for (name, value) in &service.variables {
                        out.line(&format!("  {}: {name}={value}", service.package));
                    }
                }
            }
        }
        EnvCommand::Export { dir, format } => {
            let env = ferro.environment_in(&here(dir)?, &shell_path)?;
            crate::output::say(&env.export(format));
        }
        EnvCommand::Diff { dir, with } => {
            let env = ferro.environment_in(&here(dir)?, &shell_path)?;
            let differences = match with {
                Some(other) => env.compare_with(&ferro.environment_in(other, &shell_path)?),
                None => env.compare_with_shell(&shell_path, &|name| std::env::var(name).ok()),
            };
            if out.json {
                out.json(&differences);
            } else if differences.is_empty() {
                out.line(match with {
                    Some(_) => "The two directories have the same environment.",
                    None => "This shell has the environment FERRO gives it here.",
                });
            } else {
                for difference in &differences {
                    out.line(&format!(
                        "{:<14} {} | {}  ({})",
                        difference.name,
                        difference.expected.as_deref().unwrap_or("-"),
                        difference.actual.as_deref().unwrap_or("-"),
                        difference.note
                    ));
                }
            }
            if !differences.is_empty() {
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The binary of FERRO that runs this.
fn in_use() -> Result<std::path::PathBuf, ferro_core::Error> {
    std::env::current_exe()
        .and_then(|path| path.canonicalize())
        // The one that was kept is run to put the other right, and not to be replaced.
        .map(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let own = name.trim_end_matches(".previous");
            match own.is_empty() {
                true => path.clone(),
                false => path.with_file_name(own),
            }
        })
        .map_err(|source| ferro_core::Error::Io {
            action: "find",
            path: "the ferro binary in use".to_owned(),
            source,
        })
}

fn ferro_self(
    ferro: &Ferro,
    command: &SelfCommand,
    out: &mut Output,
) -> Result<ExitCode, ferro_core::Error> {
    let SelfCommand::Update { check, force, yes } = command;
    let found = ferro.self_check(&Ferro::self_sources())?;
    let published = &found.published;
    let commit = published
        .commit
        .as_deref()
        .map(|c| format!(", commit {}", &c[..c.len().min(12)]))
        .unwrap_or_default();
    let from = match published.mirrored {
        true => format!("{}, from the mirror", published.source),
        false => published.source.clone(),
    };
    let newer = found.comparison == "newer";
    let database = |out: &Output| {
        if found.refuses_database {
            out.line(&format!(
                "ferro {} would refuse the database here, written by a newer FERRO: every command \
                 that opens it would fail. To come back then, put `ferro.previous` in its place, \
                 or run `ferro.previous self update` once a newer FERRO is published. Nothing \
                 would be lost.",
                published.version
            ));
        } else if found.no_way_back {
            out.line(&format!(
                "The first command of ferro {} changes the database: ferro {} will refuse it from \
                 then on.",
                published.version, found.current
            ));
        }
    };
    if *check || (!newer && !*force) {
        if out.json {
            out.json(&found);
        } else {
            out.line(&format!(
                "ferro {} here; {} published at {}{commit}",
                found.current, published.version, from
            ));
            out.line(match found.comparison {
                "newer" => "A newer FERRO is published: `ferro self update` installs it.",
                "same" => "FERRO is up to date.",
                _ => "The published FERRO is older than this one: nothing to do (--force installs it).",
            });
            database(out);
        }
        return Ok(ExitCode::SUCCESS);
    }
    let target = in_use()?;
    if !out.json {
        out.line(&format!(
            "ferro {} → {} (from {}{commit}), in place of {}",
            found.current,
            published.version,
            from,
            target.display()
        ));
        database(out);
    }
    if !out.agreed(*yes, "Replace it?") {
        return Ok(ExitCode::FAILURE);
    }
    let updated = ferro.self_update(published, &ferro_core::Signer::default(), &target)?;
    // The window goes with it; without it, FERRO is updated all the same.
    let window = desktop::follow(ferro, &target);
    if out.json {
        let mut updated = json!(updated);
        updated["refuses_database"] = found.refuses_database.into();
        updated["no_way_back"] = found.no_way_back.into();
        match &window {
            Some(Ok(window)) => updated["desktop"] = json!(window.desktop),
            Some(Err(error)) => updated["desktop_error"] = error.to_string().into(),
            None => {}
        }
        out.json(&updated);
    } else {
        out.done(
            "ferro",
            &format!(
                "{} installed in {}: SHA-256 checked, signed by {} (logged {})",
                updated.to,
                updated.binary.display(),
                updated.attestation,
                ferro_model::format_date(updated.attestation.logged_at)
            ),
        );
        if let Some(previous) = &updated.previous {
            out.line(&format!(
                "    the previous one is kept as {}",
                previous.display()
            ));
        }
        match &window {
            Some(Ok(window)) => desktop::told(window, out),
            Some(Err(error)) => out.warning(&format!("{error} (`ferro desktop` tries again)")),
            None => {}
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn formula(
    ferro: &mut Ferro,
    command: &FormulaCommand,
    out: &mut Output,
) -> Result<ExitCode, ferro_core::Error> {
    match command {
        FormulaCommand::Check {
            files,
            deep,
            run,
            build,
            strict,
            against,
            with,
            allow_no_isolation,
        } => {
            let options = ferro_core::CheckOptions {
                deep: *deep || *run,
                run: *run,
                build: *build,
                strict: *strict,
                against: against.clone(),
                with: with.clone(),
                trying: formula::trying(*allow_no_isolation),
            };
            return formula::check(ferro, files, &options, out);
        }
        FormulaCommand::New {
            name,
            version,
            output,
        } => {
            let name = ferro_model::PackageName::new(name)?;
            let version = ferro_model::parse_version(version)?;
            let path = output
                .clone()
                .unwrap_or_else(|| std::path::PathBuf::from(format!("{}.toml", name.as_str())));
            let io = |source| ferro_core::Error::Io {
                action: "write",
                path: path.display().to_string(),
                source,
            };
            // `my-registry/formulas/tool/tool.toml`, of a registry that is not there yet.
            if let Some(directory) = path.parent() {
                std::fs::create_dir_all(directory).map_err(|source| ferro_core::Error::Io {
                    action: "create",
                    path: directory.display().to_string(),
                    source,
                })?;
            }
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(io)?;
            std::io::Write::write_all(
                &mut file,
                ferro_formula::template(name.as_str(), &ferro_model::written_version(&version))
                    .as_bytes(),
            )
            .map_err(io)?;
            if out.json {
                out.json(&json!({ "file": path }));
            } else {
                out.done(
                    &path.display().to_string(),
                    "written: fill in what is marked REPLACE, then `ferro formula check`",
                );
            }
        }
        FormulaCommand::Digest { source } => {
            let (digest, size) = ferro.artifact_digest(source)?;
            if out.json {
                out.json(&json!({ "source": source, "sha256": digest, "bytes": size }));
            } else {
                out.line(&digest);
            }
        }
        FormulaCommand::Binaries { file, archives, at } => {
            let written = ferro.formula_binaries(file, archives, at)?;
            for archive in &written {
                out.passed(&format!("{}: SHA-256 {}", archive.platform, archive.sha256));
            }
            if written.is_empty() {
                out.passed(&format!("{}: none at {at}", file.display()));
            }
            out.json_only(&written);
        }
        FormulaCommand::Bump {
            files,
            version,
            check,
            run,
            build,
            with,
            allow_no_isolation,
            health,
        } => {
            if *health {
                return formula::health(ferro, files, out);
            }
            let options = ferro_core::BumpOptions {
                version: version.clone(),
                check: *check,
                run: *run,
                build: *build,
                with: with.clone(),
                trying: formula::trying(*allow_no_isolation),
            };
            return formula::bump(ferro, files, &options, out);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The end of a dry run: an error for what the command itself would refuse, a withdrawn
/// version for one.
fn would_be_refused(
    ferro: &Ferro,
    bundle: &ferro_core::Bundle,
    out: &Output,
) -> Result<(), ferro_core::Error> {
    let missing = ferro.bundle_taps_missing(bundle)?;
    if missing.is_empty() {
        for note in ferro.plan_bundle(bundle)?.notes {
            out.warning(&note);
        }
        return Ok(());
    }
    out.warning(&format!(
        "whether its packages can be had is not known yet: {} would be added first",
        missing.join(", ")
    ));
    Ok(())
}

/// Makes the environment what `bundle` says (`bundle import|sync`, `profile use`).
fn sync_bundle(
    ferro: &mut Ferro,
    bundle: &ferro_core::Bundle,
    prune: bool,
    dry_run: bool,
    yes: bool,
    out: &mut Output,
) -> Result<(), ferro_core::Error> {
    out.banner();
    let diff = ferro.bundle_diff(bundle)?;
    if dry_run {
        if out.json {
            out.json(&diff);
        } else {
            out.bundle_diff(&diff);
            out.line("Dry run: nothing was changed.");
        }
        return would_be_refused(ferro, bundle, out);
    }
    let synced = with_taps(ferro, bundle, out, |ferro, added, out| {
        let plan = ferro.plan_bundle(bundle)?;
        out.plan(&plan, false);
        confirm_builds(ferro, &plan, yes, out)?;
        let mut synced = ferro.bundle_sync(bundle, prune, out)?;
        synced.taps_added = added.to_vec();
        Ok(Some(synced))
    })?;
    let synced = synced.unwrap_or_default();
    if out.json {
        out.json(&synced);
    } else {
        out.synced(&synced, Whose::Bundle);
    }
    Ok(())
}

/// Does `rest` once the registries of `bundle` are added, and takes them back if it fails, or
/// if it is not agreed to (`None`): but for those that something was installed from.
fn with_taps<T>(
    ferro: &mut Ferro,
    bundle: &ferro_core::Bundle,
    out: &mut Output,
    rest: impl FnOnce(&mut Ferro, &[String], &mut Output) -> Result<Option<T>, ferro_core::Error>,
) -> Result<Option<T>, ferro_core::Error> {
    let added = ferro.bundle_add_taps(bundle)?;
    for tap in &added.names {
        out.done(tap, "registry added");
    }
    let done = rest(ferro, &added.names, out);
    if !matches!(done, Ok(Some(_))) {
        for tap in ferro.bundle_drop_taps(&added) {
            out.done(&tap, "registry removed: nothing was installed from it");
        }
    }
    done
}

/// `ferro snapshot …`
fn snapshot(
    ferro: &mut Ferro,
    command: &SnapshotCommand,
    out: &mut Output,
) -> Result<ExitCode, ferro_core::Error> {
    match command {
        SnapshotCommand::Create { name } => {
            let (name, file, bundle) = ferro.snapshot_create(name.as_deref())?;
            let doubts = ferro.snapshot_doubts(&bundle);
            if out.json {
                out.json(&json!({
                    "name": name,
                    "file": file,
                    "snapshot": bundle,
                    "doubts": doubts,
                }));
            } else {
                let homebrew = bundle.homebrew.as_ref();
                let homebrew = homebrew.map(|part| part.packages.len() + part.applications.len());
                let homebrew = homebrew.filter(|count| *count > 0);
                out.done(
                    &name,
                    &format!(
                        "{} package(s){}, {} registr{}, {} running service(s): {}",
                        bundle.packages.len(),
                        homebrew
                            .map(|count| format!(" and {count} of Homebrew"))
                            .unwrap_or_default(),
                        bundle.taps.len(),
                        if bundle.taps.len() == 1 { "y" } else { "ies" },
                        bundle.services.len()
                            + (bundle.homebrew.as_ref()).map_or(0, |part| part.services.len()),
                        file.display()
                    ),
                );
                back::doubts(&doubts, out);
                if bundle.homebrew.is_none() && ferro.brew_enabled() {
                    let there = ferro.brew_list().is_ok_and(|all| !all.is_empty());
                    if there {
                        out.hint("The packages of Homebrew are not in it: FERRO does not take care of them.");
                    }
                }
            }
        }
        SnapshotCommand::List => {
            let snapshots = ferro.snapshots()?;
            if out.json {
                out.json(&snapshots);
            } else if snapshots.is_empty() {
                out.line("No snapshot yet: `ferro snapshot create` takes one.");
            } else {
                for snapshot in &snapshots {
                    out.line(&format!(
                        "{:<28} {}  {} package(s){}, {} service(s){}",
                        snapshot.name,
                        snapshot.created,
                        snapshot.packages,
                        snapshot
                            .homebrew
                            .filter(|count| *count > 0)
                            .map(|count| format!(" and {count} of Homebrew"))
                            .unwrap_or_default(),
                        snapshot.services,
                        snapshot
                            .platform
                            .as_deref()
                            .map(|p| format!(", {p}"))
                            .unwrap_or_default()
                    ));
                }
            }
        }
        SnapshotCommand::Show { name } => {
            let (_, bundle) = ferro.snapshot(name)?;
            crate::output::say(&bundle.to_toml());
        }
        SnapshotCommand::Export {
            name,
            format,
            output,
        } => {
            let (_, bundle) = ferro.snapshot(name)?;
            let text = match format {
                SnapshotFormat::Toml => bundle.to_toml(),
                SnapshotFormat::Json => format!("{}\n", ferro_core::snapshot_json(&bundle)),
            };
            match output {
                Some(file) => {
                    std::fs::write(file, text).map_err(|source| ferro_core::Error::Io {
                        action: "write",
                        path: file.display().to_string(),
                        source,
                    })?;
                    out.done(name, &format!("written to {}", file.display()));
                }
                None => crate::output::say(&text),
            }
        }
        SnapshotCommand::Remove { name } => {
            let file = ferro.snapshot_remove(name)?;
            if out.json {
                out.json(&json!({ "removed": name, "file": file }));
            } else {
                out.done(name, "forgotten: the installed packages stay");
            }
        }
        SnapshotCommand::Restore {
            name,
            file,
            without,
            dry_run,
            yes,
        } => {
            let which = match (name, file) {
                (_, Some(file)) => file.display().to_string(),
                (Some(name), None) => name.clone(),
                (None, None) => ferro
                    .snapshots()?
                    .first()
                    .map(|s| s.name.clone())
                    .ok_or_else(|| ferro_core::Error::UnknownSnapshot("(none)".to_owned()))?,
            };
            let (path, bundle) = ferro.snapshot(&which)?;
            out.banner();
            let diff = ferro.bundle_diff(&bundle)?;
            // Homebrew's are planned, shown and accepted before anything changes.
            let stays = ferro.snapshot_leaves_homebrew(&bundle)?;
            if let Some(why) = &stays {
                out.warning(&format!("the packages of Homebrew stay as they are: {why}"));
            }
            let part = bundle.homebrew.as_ref().filter(|_| stays.is_none());
            // The directories of applications are chosen by who has this machine.
            let given = !ferro.is_saved_snapshot(&path);
            let plan = part.map(|part| ferro.brew_plan_restore(part, given));
            let plan = match plan.transpose()? {
                Some(plan) => Some(ferro.brew_leave_out(&plan, without)?),
                None if stays.is_none() => back::only_theirs(without).map(|()| None)?,
                None => None,
            };
            // For a script, which does not see the warning.
            let left = stays.as_ref().map(|why| json!({ "stays": why }));
            if let Some(plan) = plan.as_ref().filter(|_| !*dry_run) {
                back::show(ferro, plan, out)?;
                if plan.changes() && !out.agreed(*yes, "Do this?") {
                    return Ok(ExitCode::FAILURE);
                }
            }
            if *dry_run {
                if out.json {
                    let mut said = json!(diff);
                    if let Some(plan) = plan {
                        let planned = back::Went::Planned(plan).json();
                        said["homebrew"] = json!(planned);
                    } else if let Some(left) = left {
                        said["homebrew"] = left;
                    }
                    out.json(&said);
                } else {
                    out.bundle_diff(&diff);
                    if !bundle.services.is_empty() {
                        out.line(&format!(
                            "Services started again: {}",
                            bundle.services.join(", ")
                        ));
                    }
                    if let Some(plan) = &plan {
                        back::show(ferro, plan, out)?;
                        if !plan.changes() && plan.left.is_empty() {
                            out.line("The packages of Homebrew are those of the snapshot.");
                        }
                    }
                    out.line("Dry run: nothing was changed.");
                }
                would_be_refused(ferro, &bundle, out)?;
                return Ok(ExitCode::SUCCESS);
            }
            let done = with_taps(ferro, &bundle, out, |ferro, added, out| {
                let own = ferro.plan_bundle(&bundle)?;
                out.plan(&own, false);
                confirm_builds(ferro, &own, *yes, out)?;
                let went = match plan {
                    Some(plan) => back::restore(ferro, plan, *yes, out)?,
                    None => back::Went::Done(Default::default(), Default::default()),
                };
                if let back::Went::Refused = went {
                    return Ok(None);
                }
                let mut restored = ferro.snapshot_restore(&bundle, out)?;
                restored.synced.taps_added = added.to_vec();
                Ok(Some((went, restored)))
            })?;
            let Some((went, mut restored)) = done else {
                return Ok(ExitCode::FAILURE);
            };
            if let back::Went::Done(plan, _) = &went {
                let (started, problems) = ferro.brew_restore_services(&plan.services);
                restored.services_started.extend(started);
                restored.warnings.extend(problems);
            }
            if out.json {
                let mut said = json!(restored);
                if part.is_some() {
                    said["homebrew"] = json!(went.json());
                } else if let Some(left) = left {
                    said["homebrew"] = left;
                }
                out.json(&said);
            } else {
                out.synced(&restored.synced, went.of_snapshot(stays.is_some()));
                for service in &restored.services_started {
                    out.done(service, "service started again");
                }
                for warning in &restored.warnings {
                    out.line(&format!("warning: {warning}"));
                }
            }
            return Ok(went.code());
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The profile named, or the Ferrofile.toml of the project of the current
/// directory.
fn profile_ref(name: Option<&str>) -> Result<ferro_core::ProfileRef, ferro_core::Error> {
    match name {
        Some(name) => Ok(ferro_core::ProfileRef::Named(name.to_owned())),
        None => {
            let here = std::env::current_dir().map_err(|source| ferro_core::Error::Io {
                action: "read",
                path: ".".to_owned(),
                source,
            })?;
            Ok(ferro_core::ProfileRef::Project(
                ferro_core::project_profile(&here)?,
            ))
        }
    }
}

fn profile(
    ferro: &mut Ferro,
    command: &ProfileCommand,
    out: &mut Output,
) -> Result<ExitCode, ferro_core::Error> {
    match command {
        ProfileCommand::Create { name, description } => {
            let root = ferro.environment_create(name, description)?;
            if out.json {
                out.json(&json!({ "created": name, "path": root }));
            } else {
                out.done(
                    name,
                    &format!(
                        "created in {}: `ferro profile switch {name}` uses it",
                        root.display()
                    ),
                );
            }
        }
        ProfileCommand::Switch { name } => {
            let root = ferro.environment_switch(name)?;
            let active_bin = ferro.paths().active_bin();
            if out.json {
                out.json(&json!({ "profile": name, "path": root, "path_entry": active_bin }));
            } else {
                out.done(name, "is the profile in use");
                if name != ferro_config::DEFAULT_PROFILE
                    && !ferro_platform::path_contains(&active_bin)
                {
                    out.line(&format!(
                        "Its commands are in {}: put it on your PATH (instead of {}) to follow the profile in use.",
                        active_bin.display(),
                        ferro.paths().base.join("bin").display()
                    ));
                }
            }
        }
        ProfileCommand::Current => {
            let name = ferro
                .paths()
                .profile
                .clone()
                .unwrap_or_else(|| ferro_config::DEFAULT_PROFILE.to_owned());
            if out.json {
                out.json(&json!({ "profile": name, "path": ferro.paths().root }));
            } else {
                out.line(&format!("{name} ({})", ferro.paths().root.display()));
            }
        }
        ProfileCommand::Delete { name, yes } => {
            let question = format!("Delete the profile {name} and everything it installed?");
            if !out.agreed(*yes, &question) {
                return Ok(ExitCode::FAILURE);
            }
            let root = ferro.environment_delete(name)?;
            if out.json {
                out.json(&json!({ "deleted": name, "path": root }));
            } else {
                out.done(name, "deleted, with everything it installed");
            }
        }
        ProfileCommand::List => {
            let environments = ferro.environments()?;
            let profiles = ferro.profiles()?;
            let active = ferro.active_profile();
            if out.json {
                out.json(&json!({ "isolated": environments, "saved": profiles, "active": active }));
                return Ok(ExitCode::SUCCESS);
            }
            out.line(&out.paint_bold("Isolated profiles"));
            for env in &environments {
                out.line(&format!(
                    "{} {:<16} {:<9} {} package(s){}",
                    if env.active { "*" } else { " " },
                    env.name,
                    if env.active { "active" } else { "inactive" },
                    env.packages,
                    if env.description.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", env.description)
                    }
                ));
            }
            out.line("");
            out.line(&out.paint_bold("Saved environments (applied to the profile in use)"));
            if profiles.is_empty() && active.is_none() {
                out.line("  none: `ferro profile save <name>` saves the environment.");
            } else {
                for profile in &profiles {
                    let mark = if profile.active { "*" } else { " " };
                    out.line(&format!(
                        "{mark} {:<16} {} package(s), {} registr(y/ies)",
                        profile.name, profile.packages, profile.taps
                    ));
                }
                if let Some(project @ ferro_core::ProfileRef::Project(_)) = &active {
                    out.line(&format!("* {project}"));
                }
            }
        }
        ProfileCommand::Save { name } => {
            let (file, bundle) = ferro.profile_save(name)?;
            if out.json {
                out.json(&json!({ "name": name, "file": file, "packages": bundle.packages.len() }));
            } else {
                out.done(
                    name,
                    &format!(
                        "saved: {} package(s), {} registr(y/ies) ({})",
                        bundle.packages.len(),
                        bundle.taps.len(),
                        file.display()
                    ),
                );
            }
        }
        ProfileCommand::Use {
            name,
            keep,
            dry_run,
            yes,
        } => {
            let profile = profile_ref(name.as_deref())?;
            let bundle = ferro.profile(&profile)?;
            sync_bundle(ferro, &bundle, !keep, *dry_run, *yes, out)?;
            if !dry_run {
                ferro.set_active_profile(&profile)?;
                if !out.json {
                    out.done(&profile.to_string(), "is the profile in use");
                }
            }
        }
        ProfileCommand::Diff { name } => {
            let bundle = ferro.profile(&profile_ref(name.as_deref())?)?;
            let diff = ferro.bundle_diff(&bundle)?;
            if out.json {
                out.json(&diff);
            } else {
                out.bundle_diff(&diff);
            }
            if !diff.is_empty() {
                return Ok(ExitCode::FAILURE);
            }
        }
        ProfileCommand::Show { name } => {
            let bundle = ferro.profile(&profile_ref(name.as_deref())?)?;
            crate::output::say(&bundle.to_toml());
        }
        ProfileCommand::Remove { name } => {
            let file = ferro.profile_remove(name)?;
            if out.json {
                out.json(&json!({ "removed": name, "file": file }));
            } else {
                out.done(name, "forgotten: the installed packages stay");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn bundle(
    ferro: &mut Ferro,
    command: &BundleCommand,
    out: &mut Output,
) -> Result<ExitCode, ferro_core::Error> {
    match command {
        BundleCommand::Export { file } => {
            let bundle = ferro.bundle_export()?;
            let text = bundle.to_toml();
            if file.as_os_str() == "-" {
                crate::output::say(&text);
            } else {
                std::fs::write(file, &text).map_err(|source| ferro_core::Error::Io {
                    action: "write",
                    path: file.display().to_string(),
                    source,
                })?;
                if out.json {
                    out.json(&json!({ "file": file, "packages": bundle.packages.len(), "taps": bundle.taps.len() }));
                } else {
                    out.done(
                        &file.display().to_string(),
                        &format!(
                            "written: {} package(s), {} registr(y/ies)",
                            bundle.packages.len(),
                            bundle.taps.len()
                        ),
                    );
                }
            }
        }
        BundleCommand::Pack {
            output,
            all_platforms,
        } => {
            out.step("Packing the environment, with every artifact...");
            let packed = ferro.bundle_pack(output, *all_platforms)?;
            if out.json {
                out.json(&packed);
            } else {
                out.done(
                    &packed.file.display().to_string(),
                    &format!(
                        "written: {} package(s), {} artifact(s), {} attestation(s), {:.1} MB, for {}",
                        packed.packages,
                        packed.artifacts,
                        packed.attestations,
                        packed.bytes as f64 / 1_000_000.0,
                        packed.platforms.join(", ")
                    ),
                );
                if packed.packages > 0 {
                    out.line("    `ferro bundle import <file>` installs it, without a network.");
                }
            }
            if !packed.left_out.is_empty() {
                out.warning(&format!(
                    "{} package(s) of Homebrew are not in it, a portable bundle holds only FERRO's own: {}",
                    packed.left_out.len(),
                    packed.left_out.join(", ")
                ));
            }
            if packed.packages == 0 {
                out.warning("it holds no package: there is nothing to install from it");
            }
        }
        BundleCommand::Diff { file } => {
            let bundle = open_bundle(ferro, file, out)?;
            let diff = ferro.bundle_diff(&bundle)?;
            if out.json {
                out.json(&diff);
            } else {
                out.bundle_diff(&diff);
            }
            if !diff.is_empty() {
                return Ok(ExitCode::FAILURE);
            }
        }
        BundleCommand::Import { file, dry_run, yes }
        | BundleCommand::Sync {
            file, dry_run, yes, ..
        } => {
            let prune = matches!(command, BundleCommand::Sync { prune: true, .. });
            let bundle = open_bundle(ferro, file, out)?;
            sync_bundle(ferro, &bundle, prune, *dry_run, *yes, out)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// A bundle file, or a portable bundle (its artifacts put in the cache first).
fn open_bundle(
    ferro: &Ferro,
    file: &std::path::Path,
    out: &Output,
) -> Result<ferro_core::Bundle, ferro_core::Error> {
    if ferro_core::is_portable(file) {
        return ferro.bundle_unpack(file);
    }
    let bundle = ferro_core::Bundle::load(file)?;
    if bundle.homebrew.is_some() {
        out.warning(
            "this is a snapshot: what it says of Homebrew's packages is left out here, `ferro snapshot restore --file` puts them back",
        );
    }
    Ok(bundle)
}

/// `ferro update` and `ferro tap update`: fails when a registry could not be refreshed, or the
/// policy that is followed not renewed.
fn update(ferro: &mut Ferro, tap: Option<&str>, out: &mut Output) -> Result<(), ferro_core::Error> {
    out.step("Refreshing the registries...");
    let report = ferro.update(tap)?;
    let failed = report.iter().filter(|r| r.error.is_some()).count();
    let mut policies = report.iter().filter_map(|r| r.policy.as_ref());
    let policy = policies.find_map(ferro_core::PolicyUpdate::failure);
    if out.json {
        out.json(&report);
    } else {
        out.updated(&report);
    }
    if failed > 0 || policy.is_some() {
        return Err(ferro_core::Error::UpdateFailed { failed, policy });
    }
    // What the refreshed registries offer.
    if !out.json {
        let outdated = ferro.outdated()?.len();
        if outdated > 0 {
            out.line(&format!(
                "{outdated} package(s) can be upgraded: run `ferro upgrade`."
            ));
        }
        // Said at each refresh, and not only the day it was withdrawn.
        let withdrawn = ferro.withdrawn()?.len();
        if withdrawn > 0 {
            out.line(&format!(
                "{withdrawn} installed version(s) were withdrawn: `ferro outdated` says why and what to do."
            ));
        }
        let ended = ferro.without_project()?.len();
        if ended > 0 {
            out.line(&format!(
                "{ended} installed package(s) come from a project that is archived or gone: `ferro outdated` says which."
            ));
        }
    }
    Ok(())
}

/// `linux x86_64`, even on a system FERRO does not support.
fn ferro_platform_description() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Says that a registry was signed, and which of its formulas a delegation would leave out.
fn signed_registry(out: &Output, directory: &std::path::Path, signed: &ferro_core::Verified) {
    if out.json {
        out.json(signed);
    } else {
        out.signed(&directory.display().to_string(), signed);
    }
    for problem in ferro_core::out_of_place(directory) {
        misplaced(out, &problem);
    }
}

/// Says that a formula is not in its place in a registry that does not require it.
fn misplaced(out: &Output, problem: &str) {
    out.warning(&format!(
        "{problem}. It is used as long as the registry delegates no package"
    ));
}

/// The keys of a registry as FERRO records them: one key, or `N of key, key…` (all
/// of them when no threshold is given); `None` without any key.
fn key_set(keys: &[String], threshold: Option<usize>) -> Option<String> {
    match (keys, threshold) {
        ([], _) => None,
        ([key], None | Some(1)) => Some(key.clone()),
        (keys, threshold) => Some(format!(
            "{} of {}",
            threshold.unwrap_or(keys.len()),
            keys.join(", ")
        )),
    }
}

/// Writes what `ferro doctor --report` found, over a former report only.
fn write_report(text: &str, file: &std::path::Path, out: &Output) -> Result<(), ferro_core::Error> {
    if file.as_os_str() == "-" {
        match out.json {
            true => out.json(&serde_json::json!({ "report": text })),
            false => output::say(text.trim_end()),
        }
        return Ok(());
    }
    let failed = |source| ferro_core::Error::Io {
        action: "write",
        path: file.display().to_string(),
        source,
    };
    match std::fs::read(file) {
        Ok(there) if !there.starts_with(ferro_core::REPORT_TITLE.as_bytes()) => {
            return Err(failed(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "it is there already, and is no report of FERRO",
            )));
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(failed(error)),
        _ => {}
    }
    std::fs::write(file, text).map_err(failed)?;
    out.done(&file.display().to_string(), "written");
    out.line("It was sent to nobody: read it before you give it to someone.");
    out.json_only(&serde_json::json!({ "file": file }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::key_set;

    #[test]
    fn keys_are_recorded_with_their_threshold() {
        let keys = |list: &[&str]| list.iter().map(|k| (*k).to_owned()).collect::<Vec<_>>();
        assert_eq!(key_set(&[], Some(2)), None);
        assert_eq!(
            key_set(&keys(&["ed25519:a"]), None).as_deref(),
            Some("ed25519:a")
        );
        assert_eq!(
            key_set(&keys(&["ed25519:a", "ed25519:b"]), None).as_deref(),
            Some("2 of ed25519:a, ed25519:b")
        );
        assert_eq!(
            key_set(&keys(&["ed25519:a", "ed25519:b"]), Some(1)).as_deref(),
            Some("1 of ed25519:a, ed25519:b")
        );
    }
}
