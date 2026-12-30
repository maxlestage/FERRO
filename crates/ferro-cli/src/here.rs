//! The versions of the directory `ferro` runs in: `use`, `unuse`, `current`, `which`,
//! `exec`, `activate`, and `install` without packages.

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

use ferro_config::Paths;
use ferro_core::project::{self, Env, PROJECT_FILE, Resolved, Tool, Want};
use ferro_core::{Error, Ferro, Plan, Provision, WithdrawnPackage};
use ferro_model::{InstalledPackage, PackageSpec, VersionSpec, parse_version};
use serde_json::json;

use crate::args::Command;
use crate::output::{Output, names};
use crate::shell::{self, Shell};

fn here() -> Result<PathBuf, Error> {
    std::env::current_dir().map_err(|source| Error::Io {
        action: "read",
        path: ".".to_owned(),
        source,
    })
}

/// The commands that only read files and links: answered without opening the
/// installation (no database, no registry), which is what makes them immediate.
/// `Ok(None)`: `command` is not one of them.
pub fn without_installation(
    command: &Command,
    paths: &Paths,
    out: &mut Output,
) -> Result<Option<ExitCode>, Error> {
    match command {
        Command::HookEnv { shell } => shell::hook_env(*shell),
        Command::Activate { shell } => {
            let shell = shell.or_else(Shell::detect).ok_or(Error::NoShell)?;
            let ferro = std::env::current_exe().map_err(|source| Error::Io {
                action: "find",
                path: "ferro".to_owned(),
                source,
            })?;
            crate::output::say(&shell.script(&ferro));
            // Read by a person, not by a shell: say where it goes.
            if std::io::stdout().is_terminal() {
                let (line, file) = shell.activation();
                out.hint(&format!(
                    "\nTo install the hook, add this line to {file}:\n  {line}"
                ));
            }
        }
        Command::Current => return current(paths, out).map(Some),
        Command::Which { command } => {
            let env = Env::of(paths, project::tools(&here()?)?);
            let file = match env.commands.get(command) {
                Some(file) => file.clone(),
                // The active version: what the link of bin/ leads to.
                None => std::fs::read_link(paths.bin().join(command))
                    .ok()
                    .filter(|target| target.starts_with(paths.packages()))
                    .ok_or_else(|| Error::UnknownCommand(command.clone()))?,
            };
            let gives = |tool: &&Resolved| {
                let version = tool.version.as_deref().unwrap_or_default();
                file.starts_with(paths.package_dir(&tool.tool.name, version))
            };
            let tool = env.tools.iter().find(gives);
            if out.json {
                let withdrawn = tool.and_then(|tool| tool.withdrawn.as_ref());
                out.json(&json!({ "command": command, "path": file, "withdrawn": withdrawn }));
            } else {
                if let Some(warning) = tool.and_then(Resolved::warning) {
                    out.warning(&warning);
                }
                out.line(&file.display().to_string());
            }
        }
        Command::Unuse { packages } => {
            let directory = here()?;
            let mut removed = Vec::new();
            for name in packages {
                match project::nearest_with(&directory, name)? {
                    Some(file) => {
                        project::unset(&file, name)?;
                        out.done(name, &format!("no longer chosen by {}", file.display()));
                        removed.push(json!({ "name": name, "file": file }));
                    }
                    None => out.line(&format!(
                        "{name} is not chosen by a ferro.toml here: it is its active version already"
                    )),
                }
            }
            if out.json {
                out.json(&json!({ "removed": removed }));
            }
        }
        Command::Exec {
            packages, command, ..
        } if packages.is_empty() => {
            let env = Env::of(paths, project::tools(&here()?)?);
            if env.missing().next().is_some() {
                // Installed first, which takes the installation.
                return Ok(None);
            }
            for warning in env.warnings() {
                out.warning(&warning);
            }
            return exec(paths, &env, command).map(Some);
        }
        _ => return Ok(None),
    }
    Ok(Some(ExitCode::SUCCESS))
}

/// `ferro current`: fails (exit code 1) when a version asked for is not installed.
fn current(paths: &Paths, out: &mut Output) -> Result<ExitCode, Error> {
    let directory = here()?;
    let env = Env::of(paths, project::tools(&directory)?);
    let missing = env.missing().count();
    if out.json {
        let tools: Vec<_> = env
            .tools
            .iter()
            .map(|resolved| {
                json!({
                    "name": resolved.tool.name,
                    "asked": resolved.tool.want.to_string(),
                    "version": resolved.version,
                    "active": resolved.version.is_some() && resolved.active,
                    "file": resolved.tool.file,
                    "withdrawn": resolved.withdrawn,
                })
            })
            .collect();
        out.json(&json!({ "directory": directory, "tools": tools, "hook": shell::active() }));
    } else if env.tools.is_empty() {
        out.line(
            "No version is chosen here: every command is its active version (`ferro use <package>@<version>` chooses one for this directory).",
        );
    } else {
        for resolved in &env.tools {
            let version = resolved.version.as_deref().unwrap_or("not installed");
            out.line(&format!(
                "{:<14} {:<14} {:<8} {}",
                resolved.tool.name,
                version,
                resolved.tool.want.to_string(),
                resolved.tool.file.display()
            ));
        }
        for warning in env.warnings() {
            out.warning(&warning);
        }
        if missing > 0 {
            out.hint("`ferro install` installs what is not installed.");
        } else if !env.commands.is_empty() {
            hook_hint(out);
        }
    }
    Ok(if missing == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Says how to make the commands follow the directory, to a shell without the hook.
fn hook_hint(out: &Output) {
    if shell::active() {
        return;
    }
    let (line, file) = Shell::detect().unwrap_or(Shell::Bash).activation();
    out.hint(&format!(
        "The commands follow the directory once your shell has the hook: add `{line}` to {file} (until then: `ferro exec -- <command>`)."
    ));
}

/// A version made available, and how.
struct Provided {
    package: InstalledPackage,
    /// It is the active version of its package.
    active: bool,
    /// It was installed just now.
    installed: bool,
    /// It was withdrawn, and no other answers.
    withdrawn: Option<WithdrawnPackage>,
}

/// Says that a version about to be used was withdrawn, and what to do.
fn warn_withdrawn(
    ferro: &Ferro,
    package: &InstalledPackage,
    out: &Output,
) -> Result<Option<WithdrawnPackage>, Error> {
    let withdrawn = ferro.withdrawn_here(package)?;
    if let Some(withdrawn) = &withdrawn {
        out.warning(&withdrawn.line());
    }
    Ok(withdrawn)
}

/// Makes a version of `name` that answers `want` available: the newest installed
/// one, or the newest of the registries, installed now (as the active version of a
/// package that is new, beside the active one otherwise). `stoppable`: Ctrl+C asks it to
/// stop between two packages, when installing is all there is to do.
fn provide(
    ferro: &mut Ferro,
    registry: Option<&str>,
    name: &str,
    want: &Want,
    yes: bool,
    stoppable: bool,
    out: &mut Output,
) -> Result<Provided, Error> {
    let stoppable = |plan: &Plan| stoppable.then(|| names(plan));
    match ferro.plan_tool(registry, name, want)? {
        Provision::Present { package, active } => Ok(Provided {
            withdrawn: warn_withdrawn(ferro, &package, out)?,
            package: *package,
            active,
            installed: false,
        }),
        Provision::Install(plan) => {
            out.plan(&plan, false);
            crate::confirm_builds(ferro, &plan, yes, out)?;
            let installed = match stoppable(&plan) {
                Some(names) => out.stoppable(names, |out| ferro.install(&plan, out))?,
                None => ferro.install(&plan, out)?,
            };
            let package = installed
                .into_iter()
                .find(|package| package.name == name)
                .or(ferro.installed(name)?)
                .ok_or_else(|| Error::Conflict {
                    message: format!("{name} was not installed"),
                })?;
            Ok(Provided {
                package,
                active: true,
                installed: true,
                withdrawn: None,
            })
        }
        Provision::Beside(plan) => {
            out.plan(&plan, false);
            crate::confirm_builds(ferro, &plan, yes, out)?;
            let package = match stoppable(&plan) {
                Some(names) => {
                    out.stoppable(names, |out| ferro.install_side_by_side(&plan, out))?
                }
                None => ferro.install_side_by_side(&plan, out)?,
            };
            Ok(Provided {
                package,
                active: false,
                installed: true,
                withdrawn: None,
            })
        }
    }
}

/// `ferro use`: the versions named are made available, then written to the
/// `ferro.toml` of the directory, or (`--global`) made the active ones.
pub fn use_versions(
    ferro: &mut Ferro,
    packages: &[String],
    global: bool,
    yes: bool,
    out: &mut Output,
) -> Result<ExitCode, Error> {
    let directory = here()?;
    let file = directory.join(PROJECT_FILE);
    let mut used = Vec::new();
    let mut needs_hook = false;
    for text in packages {
        let spec = PackageSpec::parse(text)?;
        let want = spec.version.map_or(Want::Latest, Want::Version);
        let name = spec.name.as_str();
        if !global
            && let Provision::Present { package, .. } =
                ferro.plan_tool(spec.registry.as_deref(), name, &want)?
        {
            ferro.refuse_to_ask_for(&package, &want, &file)?;
        }
        let provided = provide(
            ferro,
            spec.registry.as_deref(),
            name,
            &want,
            yes,
            false,
            out,
        );
        let provided = provided.map_err(|error| match error {
            Error::Elsewhere {
                name,
                registry,
                version,
                other,
                ..
            } if global => Error::Elsewhere {
                name,
                registry,
                version,
                other,
                command: "ferro use --global",
            },
            error => error,
        })?;
        let version = &provided.package.version;
        if global {
            // Before anything changes.
            ferro.check_ask_for(name)?;
            if !provided.active {
                ferro.switch(name, version)?;
            }
            if ferro.ask_for(name)? {
                out.now_asked(name);
            }
            out.done(
                name,
                &format!(
                    "{version} is the active version: used wherever no ferro.toml asks for another"
                ),
            );
        } else {
            project::set(&file, name, &want)?;
            needs_hook |= !provided.active;
            out.done(
                name,
                &format!("{version} is used in {}", directory.display()),
            );
        }
        used.push(json!({
            "name": name,
            "asked": want.to_string(),
            "version": version,
            "installed": provided.installed,
            "withdrawn": provided.withdrawn,
        }));
    }
    if out.json {
        out.json(&json!({ "used": used, "global": global, "file": (!global).then_some(&file) }));
    }
    if !global {
        project::remember(ferro.paths(), &file);
        if needs_hook {
            hook_hint(out);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// `ferro install` without packages: the versions the directory asks for.
pub fn install_asked(
    ferro: &mut Ferro,
    dry_run: bool,
    yes: bool,
    out: &mut Output,
) -> Result<ExitCode, Error> {
    let directory = here()?;
    let tools = project::tools(&directory)?;
    if tools.is_empty() {
        return Err(Error::NoProjectFile(directory.display().to_string()));
    }
    out.banner();
    let mut report = Vec::new();
    for (at, tool) in tools.iter().enumerate() {
        let after = |at: usize| tools[at..].iter().map(|tool| tool.name.clone()).collect();
        if dry_run {
            match ferro.plan_tool(None, &tool.name, &tool.want)? {
                Provision::Present { package, .. } => {
                    warn_withdrawn(ferro, &package, out)?;
                    out.line(&format!(
                        "  {} {} is already installed",
                        package.name, package.version
                    ));
                }
                Provision::Install(plan) | Provision::Beside(plan) => out.plan(&plan, true),
            }
            continue;
        }
        out.then(after(at));
        out.go_on()?;
        out.then(after(at + 1));
        let provided = provide(ferro, None, &tool.name, &tool.want, yes, true, out)?;
        out.done(
            &tool.name,
            &format!(
                "{} {}",
                provided.package.version,
                if provided.installed {
                    "installed"
                } else {
                    "is already installed"
                }
            ),
        );
        project::remember(ferro.paths(), &tool.file);
        report.push(json!({
            "name": tool.name,
            "asked": tool.want.to_string(),
            "version": provided.package.version,
            "installed": provided.installed,
            "withdrawn": provided.withdrawn,
        }));
    }
    if out.json && !dry_run {
        out.json(&json!({ "tools": report }));
    }
    Ok(ExitCode::SUCCESS)
}

/// `ferro exec` with versions named, or with versions of the directory that are not
/// installed yet: they are installed, then the command runs.
pub fn exec_with(
    mut ferro: Ferro,
    packages: &[String],
    command: &[String],
    yes: bool,
    out: &mut Output,
) -> Result<ExitCode, Error> {
    let mut tools = project::tools(&here()?)?;
    let named: Vec<PackageSpec> = packages
        .iter()
        .map(|text| PackageSpec::parse(text))
        .collect::<Result<_, _>>()?;
    // What the directory asks for, but for the packages named here.
    tools.retain(|tool| named.iter().all(|spec| spec.name.as_str() != tool.name));
    for tool in &tools {
        provide(&mut ferro, None, &tool.name, &tool.want, yes, false, out)?;
    }
    for spec in named {
        let want = spec.version.map_or(Want::Latest, Want::Version);
        let name = spec.name.as_str();
        let provided = provide(
            &mut ferro,
            spec.registry.as_deref(),
            name,
            &want,
            yes,
            false,
            out,
        )?;
        // Exactly the version made available, whatever else is installed.
        let exact = parse_version(&provided.package.version).map_or(want, |version| {
            Want::Version(VersionSpec::exactly(&version))
        });
        tools.push(Tool {
            name: name.to_owned(),
            want: exact,
            file: PathBuf::from("the command line"),
        });
    }
    let paths = ferro.paths().clone();
    // The command may run for long: the installation is not held meanwhile.
    drop(ferro);
    exec(&paths, &Env::of(&paths, tools), command)
}

/// Replaces this process by `command`, its `PATH` giving the versions of `env`.
fn exec(paths: &Paths, env: &Env, command: &[String]) -> Result<ExitCode, Error> {
    use std::os::unix::process::CommandExt;
    let Some((program, arguments)) = command.split_first() else {
        return Ok(ExitCode::SUCCESS);
    };
    let directory = env.directory(paths).map_err(|source| Error::Io {
        action: "create",
        path: paths.tools().display().to_string(),
        source,
    })?;
    let mut path = project::path_with(shell::current_path(), paths, directory.as_deref());
    if !env.tools.is_empty() {
        // Before those of the system too: these versions were asked for.
        let first: Vec<PathBuf> = directory.into_iter().chain([paths.bin()]).collect();
        path.retain(|entry| !first.contains(entry));
        path.splice(..0, first);
    }
    let file = shell::find_program(program, &path).ok_or_else(|| Error::Io {
        action: "run",
        path: program.clone(),
        source: std::io::Error::new(std::io::ErrorKind::NotFound, "no such command on the PATH"),
    })?;
    let error = std::process::Command::new(&file)
        .arg0(program)
        .args(arguments)
        .env("PATH", shell::join(&path))
        .exec();
    Err(Error::Io {
        action: "run",
        path: file.display().to_string(),
        source: error,
    })
}
