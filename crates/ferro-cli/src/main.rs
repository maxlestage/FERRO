//! `ferro`: the command line of FERRO. It reads the arguments, asks the engine
//! (`ferro-core`) and shows the result; it decides nothing itself.

mod args;
mod output;

use std::process::ExitCode;

use clap::Parser;
use ferro_config::Paths;
use ferro_core::{Ferro, InstallOptions, Status, Target};
use ferro_logging::Verbosity;
use serde_json::json;

use args::{Cli, Command, ConfigCommand};
use output::Output;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let mut out = Output::new(cli.quiet, cli.json);
    match run(&cli, &mut out) {
        Ok(code) => code,
        Err(error) => {
            out.error(&error);
            ExitCode::FAILURE
        }
    }
}

fn run(cli: &Cli, out: &mut Output) -> Result<ExitCode, ferro_core::Error> {
    // `ferro version` answers even when the installation cannot be opened.
    if let Command::Version = cli.command {
        let platform = ferro_platform_description();
        if out.json {
            out.json(&json!({ "version": ferro_core::VERSION, "platform": platform }));
        } else {
            out.line(&format!("ferro {} ({platform})", ferro_core::VERSION));
        }
        return Ok(ExitCode::SUCCESS);
    }

    let paths = Paths::resolve()?;
    // The log file exists once the directories do; before that, the terminal only.
    let verbosity = match (cli.quiet, cli.verbose) {
        (_, true) => Verbosity::Verbose,
        // With --json, standard error carries the error as JSON and nothing else.
        (true, _) => Verbosity::Quiet,
        _ if cli.json => Verbosity::Quiet,
        _ => Verbosity::Normal,
    };
    let _ = paths.ensure();
    ferro_logging::init(Some(&paths.log_file()), verbosity);
    let mut ferro = Ferro::open(paths)?;
    out.configure(ferro.config());
    for warning in ferro.registries().warnings() {
        tracing::warn!("{}", warning.replace('\n', " "));
    }

    match &cli.command {
        Command::Version => unreachable!("handled above"),
        Command::Install {
            packages,
            force,
            no_dependencies,
            dry_run,
        } => {
            let targets = packages
                .iter()
                .map(|p| Target::parse(p))
                .collect::<Result<Vec<_>, _>>()?;
            let options = InstallOptions {
                force: *force,
                no_dependencies: *no_dependencies,
            };
            out.banner();
            out.step("Resolving packages...");
            let plan = ferro.plan_install(&targets, options)?;
            out.plan(&plan, *dry_run);
            if *dry_run {
                if out.json {
                    out.json(&output::plan_json(&plan, &[]));
                }
                return Ok(ExitCode::SUCCESS);
            }
            let installed = ferro.install(&plan, out)?;
            if out.json {
                out.json(&output::plan_json(&plan, &installed));
            } else {
                out.installed(&installed, &plan);
            }
        }
        Command::Uninstall { packages, force } => {
            let mut removed = Vec::new();
            for name in packages {
                // Named like a package: a typo is told apart from "not installed".
                let name = ferro_model::PackageName::new(name)?;
                let package = ferro.uninstall(name.as_str(), *force)?;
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
            versions,
            dependencies,
        } => {
            let packages = ferro.list()?;
            if out.json {
                out.json(&packages);
            } else {
                out.list(&packages, *versions, *dependencies);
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
        Command::History { limit } => {
            let history = ferro.history(*limit)?;
            if out.json {
                out.json(&history);
            } else {
                out.history(&history);
            }
        }
        Command::Doctor => {
            let checks = ferro.doctor();
            let broken = checks.iter().any(|c| c.status == Status::Failure);
            if out.json {
                out.json(&checks);
            } else {
                out.doctor(&checks);
            }
            if broken {
                return Ok(ExitCode::FAILURE);
            }
        }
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

/// `linux x86_64`, even on a system FERRO does not support.
fn ferro_platform_description() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}
