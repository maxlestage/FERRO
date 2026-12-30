//! `ferro brew bundle`: a Brewfile installed, checked, written, changed, and a command run
//! with what it lists.

use std::ffi::OsString;
use std::io::IsTerminal;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use ferro_core::homebrew::BrewError;
use ferro_core::homebrew::brewfile::{self, Brewfile, BrewfileError, Written};
use ferro_core::{BundleDump, Error, Ferro, Kind};
use serde_json::{Value, json};

use crate::args::{BrewBundleCommand, BrewBundleRun, BrewBundleWith, BrewEntries, BrewKind};
use crate::brew::{self, Removal, as_brew};
use crate::cask;
use crate::output::Output;
use crate::shell::{self, Shell};

/// What was asked of a Brewfile, whatever the command.
pub struct Asked<'a> {
    pub path: &'a Path,
    pub kind: &'a BrewKind,
    pub with: &'a BrewBundleWith,
    pub yes: bool,
}

/// What Homebrew's `--no-secrets` takes away.
const SECRETS: [&str; 7] = [
    "cookie",
    "key",
    "token",
    "password",
    "passphrase",
    "auth",
    "secret",
];

pub fn run(
    ferro: &mut Ferro,
    command: &BrewBundleCommand,
    asked: &Asked<'_>,
    out: &mut Output,
) -> Result<ExitCode, Error> {
    let Asked { path, with, .. } = *asked;
    let installs = matches!(
        command,
        BrewBundleCommand::Install | BrewBundleCommand::Upgrade
    );
    let cleans = installs && (with.cleanup || with.force_cleanup);
    if out.json && (cleans || with.install && !installs) {
        return refused("with `--json`, ask for one thing at a time");
    }
    if installs || with.install {
        let upgrades = matches!(command, BrewBundleCommand::Upgrade);
        let code = install(ferro, asked, upgrades, out)?;
        if code != ExitCode::SUCCESS || installs && !cleans {
            return Ok(code);
        }
    }
    match command {
        BrewBundleCommand::Install | BrewBundleCommand::Upgrade => {
            cleanup(ferro, asked, with.force_cleanup, out)
        }
        BrewBundleCommand::Cleanup => cleanup(ferro, asked, with.force, out),
        BrewBundleCommand::Check => {
            let file = to_follow(ferro, path)?;
            brew::bundle_check(ferro, &file, &upgrade(ferro, with, false), true, out)
        }
        BrewBundleCommand::List => {
            list(&ferro.brewfile(path)?, asked, out);
            Ok(ExitCode::SUCCESS)
        }
        BrewBundleCommand::Dump {
            no_describe,
            no_restart,
            ..
        } => dump(ferro, asked, (*no_describe, *no_restart), out),
        BrewBundleCommand::Add {
            names, no_describe, ..
        } => add(ferro, asked, names, *no_describe, out),
        BrewBundleCommand::Remove { names } => remove(ferro, asked, names, out),
        BrewBundleCommand::Edit => edit(ferro, path),
        BrewBundleCommand::Exec { with, command } => {
            exec(prepared(ferro, path, *with)?, command, out)
        }
        BrewBundleCommand::Sh { with } => {
            let environment = prepared(ferro, path, *with)?;
            let shell = std::env::var("SHELL")
                .ok()
                .filter(|shell| !shell.is_empty());
            out.note("This shell finds what the Brewfile lists first; `exit` leaves it.");
            exec(environment, &[shell.unwrap_or("/bin/sh".to_owned())], out)
        }
        BrewBundleCommand::Env { with } => {
            print(&prepared(ferro, path, *with)?, out);
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn refused<T>(why: impl Into<String>) -> Result<T, Error> {
    Err(BrewError::Refused(why.into()).into())
}

/// A variable that is set to something.
fn is_set(ferro: &Ferro, name: &str) -> bool {
    ferro.brew_settings().is_set(name)
}

/// Which packages are brought up to date.
fn upgrade(ferro: &Ferro, with: &BrewBundleWith, asked: bool) -> impl Fn(&str) -> bool + use<> {
    let not = with.no_upgrade || is_set(ferro, "BUNDLE_NO_UPGRADE");
    let all = asked || with.upgrade || !not;
    let named = with.upgrade_formulae.clone();
    move |name| all || named.iter().any(|one| one.eq_ignore_ascii_case(name))
}

/// A Brewfile without what the variables of Homebrew say to leave out.
fn to_follow(ferro: &Ferro, path: &Path) -> Result<Brewfile, Error> {
    let mut file = ferro.brewfile(path)?;
    let settings = ferro.brew_settings();
    file.leave_out(|name| {
        let name = name.strip_prefix("HOMEBREW_")?;
        settings.get(name).map(str::to_owned)
    });
    Ok(file)
}

fn install(
    ferro: &mut Ferro,
    asked: &Asked<'_>,
    upgrades: bool,
    out: &mut Output,
) -> Result<ExitCode, Error> {
    let file = to_follow(ferro, asked.path)?;
    let newer = upgrades || asked.with.upgrade;
    let upgrade = upgrade(ferro, asked.with, upgrades);
    brew::bundle_install(
        ferro,
        (asked.path, &file),
        (&upgrade, newer),
        asked.yes,
        out,
    )
}

/// The entries that are neither packages nor applications of Homebrew, asked for by name.
fn others(entries: &BrewEntries) -> Vec<&'static str> {
    let all = [
        ("mas", entries.mas),
        ("vscode", entries.vscode),
        ("go", entries.go),
        ("cargo", entries.cargo),
        ("uv", entries.uv),
        ("flatpak", entries.flatpak),
        ("winget", entries.winget),
        ("krew", entries.krew),
        ("npm", entries.npm),
    ];
    let asked = all.into_iter().filter(|(_, asked)| *asked);
    asked.map(|(kind, _)| kind).collect()
}

impl Asked<'_> {
    /// The kinds of entries asked for, one by one.
    fn kinds(&self) -> Vec<&'static str> {
        let entries = &self.with.entries;
        let own = [
            ("brew", self.kind.formula),
            ("cask", self.kind.cask),
            ("tap", entries.tap),
        ];
        let own = own.into_iter().filter(|(_, asked)| *asked);
        let mut kinds: Vec<&str> = own.map(|(kind, _)| kind).collect();
        kinds.extend(others(entries));
        kinds
    }

    /// Whether an entry of this kind is meant; `usual`: when nothing says it.
    fn means(&self, kind: &str, usual: bool) -> bool {
        let entries = &self.with.entries;
        let not = match kind {
            "brew" => entries.no_formula,
            "cask" => entries.no_cask,
            "tap" => entries.no_tap,
            "mas" => entries.no_mas,
            "vscode" => entries.no_vscode,
            "go" => entries.no_go,
            "cargo" => entries.no_cargo,
            "uv" => entries.no_uv,
            "flatpak" => entries.no_flatpak,
            "krew" => entries.no_krew,
            "npm" => entries.no_npm,
            _ => false,
        };
        let kinds = self.kinds();
        !not && (entries.all || kinds.contains(&kind) || kinds.is_empty() && usual)
    }

    /// What other programs installed is only removed by them.
    fn only_of_homebrew(&self, verb: &str) -> Result<(), Error> {
        match others(&self.with.entries).first() {
            None => Ok(()),
            Some(kind) => refused(format!(
                "FERRO {verb} the packages and the applications of Homebrew: `--{kind}` is left \
                 to the program that installs these"
            )),
        }
    }
}

fn list(file: &Brewfile, asked: &Asked<'_>, out: &Output) {
    let listed = file.in_order().into_iter().filter(|(kind, _)| {
        let usual = kind == "brew" || kind == "cask" && !as_brew();
        asked.means(kind, usual)
    });
    let names: Vec<String> = listed
        .map(|(kind, name)| match kind.as_str() {
            // As Homebrew: without its source.
            "cask" => name.rsplit('/').next().unwrap_or_default().to_owned(),
            _ => name,
        })
        .collect();
    brew::names(&names, out);
}

fn dump(
    ferro: &Ferro,
    asked: &Asked<'_>,
    (no_describe, no_restart): (bool, bool),
    out: &Output,
) -> Result<ExitCode, Error> {
    let mut text = ferro.brew_bundle_dump(&BundleDump {
        taps: asked.means("tap", true) && !is_set(ferro, "BUNDLE_DUMP_NO_TAP"),
        formulas: asked.means("brew", true) && !is_set(ferro, "BUNDLE_DUMP_NO_BREW"),
        casks: asked.means("cask", true) && !is_set(ferro, "BUNDLE_DUMP_NO_CASK"),
        services: !no_restart,
        describe: !no_describe && !ferro.brew_settings().is_true("BUNDLE_NO_DESCRIBE"),
    })?;
    let (others, unknown) = ferro.brew_bundle_dump_others(|kind| {
        asked.means(kind, true)
            && !is_set(ferro, &format!("BUNDLE_DUMP_NO_{}", kind.to_uppercase()))
    })?;
    text.push_str(&others);
    for why in unknown {
        out.warning(&why);
    }
    if out.json {
        out.json(&json!({ "brewfile": text }));
        return Ok(ExitCode::SUCCESS);
    }
    // As with Homebrew, to read it or to send it on.
    if asked.path == Path::new("-") {
        crate::output::say(&text);
        return Ok(ExitCode::SUCCESS);
    }
    let path = asked.path.display();
    if asked.path.exists() && !asked.with.force {
        return refused(format!("{path} is there already: `--force` replaces it"));
    }
    write(asked.path, &text)?;
    out.done(&path.to_string(), "written");
    Ok(ExitCode::SUCCESS)
}

fn write(path: &Path, text: &str) -> Result<(), Error> {
    if path == Path::new("-") {
        crate::output::say(text);
        return Ok(());
    }
    // In place: it is often a link to a directory of settings.
    std::fs::write(path, text).map_err(|source| Error::Io {
        action: "write",
        path: path.display().to_string(),
        source,
    })
}

fn said_of(path: &Path) -> impl Fn(BrewfileError) -> Error {
    move |e| BrewError::Refused(format!("{}: {e}", path.display())).into()
}

fn kind_of(kind: &str) -> Kind {
    match kind {
        "cask" => Kind::Cask,
        _ => Kind::Package,
    }
}

fn add(
    ferro: &Ferro,
    asked: &Asked<'_>,
    names: &[String],
    no_describe: bool,
    out: &Output,
) -> Result<ExitCode, Error> {
    let kind = match asked.kinds().as_slice() {
        [] => "brew",
        // They need more than a name.
        ["mas" | "winget"] => {
            return refused("this entry needs a number or a source: `ferro brew bundle edit`");
        }
        [kind] => *kind,
        _ => return refused("add entries of one kind at a time"),
    };
    let mut text = match asked.path != Path::new("-") && !asked.path.exists() {
        true => String::new(),
        false => Ferro::brewfile_text(asked.path)?,
    };
    let there = brewfile::written(&text).map_err(said_of(asked.path))?;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let describe = !no_describe && !ferro.brew_settings().is_true("BUNDLE_NO_DESCRIBE");
    let (mut added, mut already) = (Vec::new(), Vec::new());
    for name in names {
        // One that does not exist is not written down; those of other sources are not known.
        match kind {
            "brew" if !name.contains('/') => drop(ferro.brew_info(name)?),
            "cask" if !name.contains('/') => drop(ferro.cask_info(name)?),
            _ => {}
        }
        let described = ferro.brew_bundle_described(kind_of(kind), name);
        let description = described.map(|(_, text)| text).filter(|_| describe);
        let description = description.filter(|_| matches!(kind, "brew" | "cask"));
        let line = brewfile::entry_line(kind, name, description.as_deref());
        // As it is read back: a name that is not one is said here.
        let read = brewfile::written(&line).map_err(|e| BrewError::Refused(e.problem))?;
        let is_there = |one: &Written| {
            read.iter()
                .any(|r| r.kind == one.kind && r.name == one.name)
        };
        match there.iter().any(is_there) || added.contains(name) {
            true => already.push(name.clone()),
            false => {
                text.push_str(&line);
                added.push(name.clone());
            }
        }
    }
    if !added.is_empty() || asked.path == Path::new("-") {
        write(asked.path, &text)?;
    }
    told(
        asked.path,
        ("added", &added),
        ("already there", &already),
        out,
    );
    Ok(ExitCode::SUCCESS)
}

fn remove(
    ferro: &Ferro,
    asked: &Asked<'_>,
    names: &[String],
    out: &Output,
) -> Result<ExitCode, Error> {
    let text = Ferro::brewfile_text(asked.path)?;
    let written = brewfile::written(&text).map_err(said_of(asked.path))?;
    // The name of today, for a package that is written with another one.
    let now = |kind: &str, name: &str| {
        let known = match kind {
            "brew" | "cask" => ferro.brew_bundle_described(kind_of(kind), name),
            _ => None,
        };
        known.map_or_else(|| name.to_lowercase(), |(name, _)| name)
    };
    let is = |entry: &Written, name: &str| {
        asked.means(&entry.kind, true)
            && (entry.name.eq_ignore_ascii_case(name)
                || now(&entry.kind, &entry.name) == now(&entry.kind, name))
    };
    let missing = { names.iter() }.filter(|name| !written.iter().any(|entry| is(entry, name)));
    let missing: Vec<String> = missing.cloned().collect();
    let gone = { written.iter() }.filter(|entry| names.iter().any(|name| is(entry, name)));
    let gone: Vec<Written> = gone.cloned().collect();
    let describes = |entry: &Written| {
        let described = ferro.brew_bundle_described(kind_of(&entry.kind), &entry.name);
        described.map(|(_, text)| text)
    };
    let left = brewfile::without(&text, &gone, &describes).map_err(said_of(asked.path))?;
    if !gone.is_empty() || asked.path == Path::new("-") {
        write(asked.path, &left)?;
    }
    let gone: Vec<String> = gone.into_iter().map(|entry| entry.name).collect();
    told(asked.path, ("removed", &gone), ("not there", &missing), out);
    Ok(match missing.is_empty() {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    })
}

/// What was done to a Brewfile, and what had not to be.
fn told(path: &Path, done: (&str, &[String]), not: (&str, &[String]), out: &Output) {
    // The file itself is on the standard output.
    if path == Path::new("-") {
        return;
    }
    if out.json {
        let words = [done, not].map(|(word, names)| (word.replace(' ', "_"), json!(names)));
        out.json(&Value::Object(words.into_iter().collect()));
        return;
    }
    for name in done.1 {
        out.done(name, done.0);
    }
    for name in not.1 {
        out.note(&format!("{name} is {} in {}.", not.0, path.display()));
    }
}

/// Removes what a Brewfile does not list. Nothing is, and the exit code is 1, when nobody
/// accepts it.
fn cleanup(
    ferro: &mut Ferro,
    asked: &Asked<'_>,
    agreed: bool,
    out: &Output,
) -> Result<ExitCode, Error> {
    asked.only_of_homebrew("removes")?;
    let file = ferro.brewfile(asked.path)?;
    let [mut packages, mut casks] = ferro.brew_bundle_extra(&file)?;
    if !asked.means("brew", true) || is_set(ferro, "BUNDLE_CLEANUP_NO_BREW") {
        packages.clear();
    }
    if !asked.means("cask", true) || is_set(ferro, "BUNDLE_CLEANUP_NO_CASK") {
        casks.clear();
    }
    let nothing = packages.is_empty() && casks.is_empty();
    let agreed = agreed || asked.yes;
    if nothing || !agreed && !out.can_ask() {
        if out.json {
            let plan = json!({ "packages": packages, "casks": casks });
            out.json(&json!({ "would_uninstall": plan, "uninstalled": [] }));
        } else if nothing {
            out.hint("All that is here is in the Brewfile, or needed by what it lists.");
        } else {
            would_go(&packages, &casks, out);
            out.hint("`--force` removes them.");
        }
        return Ok(match nothing {
            true => ExitCode::SUCCESS,
            false => ExitCode::FAILURE,
        });
    }
    if !agreed {
        would_go(&packages, &casks, out);
        if !out.ask("Remove them?") {
            return Ok(ExitCode::FAILURE);
        }
    }
    // What it lists stays when nothing else needs it any more.
    ferro.brew_bundle_ask_for(&file)?;
    let removal = Removal {
        ignore_dependencies: false,
        force: false,
        zap: asked.with.zap,
        yes: asked.yes,
    };
    let mut removed: Vec<Value> = Vec::new();
    if !casks.is_empty() {
        let Some(accepted) = cask::agree_removal(ferro, &casks, removal, out)? else {
            return Ok(ExitCode::FAILURE);
        };
        let casks = cask::uninstall(ferro, &casks, removal, accepted, out)?;
        removed.extend(casks.iter().map(|cask| json!(cask)));
    }
    if !packages.is_empty() {
        removed.extend(brew::uninstall(ferro, &packages, false, out)?);
    }
    if out.json {
        out.json(&json!({ "uninstalled": removed }));
    } else {
        out.summary(removed.len(), "removed");
    }
    Ok(ExitCode::SUCCESS)
}

fn would_go(packages: &[String], casks: &[String], out: &Output) {
    for (what, names) in [("applications", casks), ("packages", packages)] {
        if !names.is_empty() {
            out.line(&format!("These {what} are not in the Brewfile:"));
            names.iter().for_each(|name| out.line(&format!("  {name}")));
        }
    }
}

pub fn edit(ferro: &Ferro, path: &Path) -> Result<ExitCode, Error> {
    if path == Path::new("-") {
        return refused("the standard input is not a file to edit");
    }
    let told = ferro.brew_settings().get("EDITOR").map(str::to_owned);
    let editor = told.or_else(|| {
        ["VISUAL", "EDITOR"].iter().find_map(|name| {
            let editor = std::env::var(name).ok();
            editor.filter(|editor| !editor.is_empty())
        })
    });
    let editor = editor.unwrap_or("vi".to_owned());
    // It may have options: `code --wait`.
    let error = Command::new("/bin/sh")
        .args(["-c", &format!("exec {editor} \"$1\""), "sh"])
        .arg(path)
        .exec();
    Err(not_run(&editor, error))
}

fn not_run(program: &str, source: std::io::Error) -> Error {
    Error::Io {
        action: "run",
        path: program.to_owned(),
        source,
    }
}

/// What changes in the environment of a command; `None`: the variable goes.
type Changes = Vec<(String, Option<String>)>;

fn prepared(ferro: &Ferro, path: &Path, with: BrewBundleRun) -> Result<Changes, Error> {
    let file = to_follow(ferro, path)?;
    if with.check || is_set(ferro, "BUNDLE_CHECK") {
        // One that is there but is not the newest does.
        let gaps = ferro.brew_bundle_needs(&file, |_| false)?.gaps;
        if let Some(gap) = gaps.first() {
            let path = path.display();
            return refused(format!(
                "{path}, line {}: {}: `ferro brew bundle` installs what it lists",
                gap.line, gap.what
            ));
        }
    }
    let mut changes: Changes = Vec::new();
    if with.no_secrets {
        let names = std::env::vars_os().filter_map(|(name, _)| name.into_string().ok());
        let secret = |name: &String| {
            let name = name.to_lowercase();
            SECRETS.iter().any(|word| name.contains(word))
        };
        changes.extend(names.filter(secret).map(|name| (name, None)));
    }
    let own = ferro.brew_bundle_environment(&file)?;
    changes.extend(
        own.into_iter()
            .map(|(name, value)| (name.to_owned(), Some(value))),
    );
    Ok(changes)
}

/// Replaces this process by the command.
fn exec(changes: Changes, command: &[String], out: &Output) -> Result<ExitCode, Error> {
    let Some((program, arguments)) = command.split_first() else {
        return Ok(ExitCode::SUCCESS);
    };
    if out.json {
        return refused("a command says what it wants: `--json` is not for it");
    }
    let path = changes.iter().find(|(name, _)| name == "PATH");
    let path = path.and_then(|(_, path)| path.clone()).unwrap_or_default();
    let path: Vec<PathBuf> = std::env::split_paths(&OsString::from(path)).collect();
    let Some(file) = shell::find_program(program, &path) else {
        let none = std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no such command on the PATH, nor among what the Brewfile lists",
        );
        return Err(not_run(program, none));
    };
    let mut command = Command::new(&file);
    command.arg0(program).args(arguments);
    for (name, value) in &changes {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    Err(not_run(program, command.exec()))
}

fn print(changes: &Changes, out: &Output) {
    if out.json {
        let all = changes
            .iter()
            .map(|(name, value)| (name.clone(), json!(value)));
        out.json(&Value::Object(all.collect()));
        return;
    }
    for (name, value) in changes {
        match value {
            Some(value) => out.line(&format!("export {name}={}", Shell::Bash.quote(value))),
            None => out.line(&format!("unset {name}")),
        }
    }
    if std::io::stdout().is_terminal() {
        out.hint("eval \"$(ferro brew bundle env)\" sets them in this shell.");
    }
}
