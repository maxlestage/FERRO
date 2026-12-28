//! The words that the user added to `brew`: their aliases (`brew alias`), which are kept where
//! Homebrew keeps them, and the programs `brew-<name>` of their `PATH`.

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use ferro_core::homebrew::BrewError;
use ferro_core::{Error, Ferro};
use serde_json::json;

use crate::output::Output;
use crate::shell;

fn refused<T>(why: impl Into<String>) -> Result<T, Error> {
    Err(BrewError::Refused(why.into()).into())
}

fn failed(action: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> Error {
    let path = path.display().to_string();
    move |source| Error::Io {
        action,
        path,
        source,
    }
}

/// Where Homebrew has the aliases of the user.
fn directory() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
    let home = PathBuf::from(home);
    let own = home.join(".config/brew-aliases");
    Some(match own.exists() {
        true => own,
        false => home.join(".brew-aliases"),
    })
}

/// The file of an alias, named as Homebrew does.
fn script(directory: &Path, name: &str) -> PathBuf {
    let plain = |c: char| match c.is_ascii_alphanumeric() {
        true => c,
        false => '_',
    };
    directory.join(name.chars().map(plain).collect::<String>())
}

/// The name that an alias has, and what it does, as `brew alias` writes it: without the `brew`
/// of its command, and with a `!` before any other program.
fn read(path: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines().skip(1);
    let said = lines.next().unwrap_or_default();
    let name = said.split_once("alias: brew ").and_then(|(_, name)| {
        let name = name.split_whitespace().next()?;
        Some(name.to_owned())
    });
    let name = name.or_else(|| Some(path.file_name()?.to_str()?.to_owned()))?;
    let command = lines.find(|line| !line.trim().is_empty() && !line.starts_with('#'))?;
    let command = command.strip_suffix(" $*").unwrap_or(command);
    let command = match command.strip_prefix("brew ") {
        Some(command) => command.to_owned(),
        None => format!("!{command}"),
    };
    Some((name, command))
}

/// All the aliases, by name.
fn all() -> Vec<(String, String)> {
    let files = directory().and_then(|directory| std::fs::read_dir(directory).ok());
    let files = files
        .into_iter()
        .flatten()
        .flatten()
        .map(|file| file.path());
    let mut all: Vec<_> = files
        .filter(|file| file.is_file() && !file.to_string_lossy().ends_with('~'))
        .filter_map(|file| read(&file))
        .collect();
    all.sort_unstable();
    all
}

fn path() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).collect()
}

/// Whether a word can be one that someone added.
fn is_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with(['-', '.']) && !name.contains(['/', '\0'])
}

/// The program of a word that the user added to `brew`.
pub fn program(name: &str) -> Option<PathBuf> {
    if !is_name(name) {
        return None;
    }
    let of_the_path = shell::find_program(&format!("brew-{name}"), &path());
    of_the_path.or_else(|| {
        let file = script(&directory()?, name);
        (read(&file)?.0 == name).then_some(file)
    })
}

/// Those there are, for `brew commands`.
pub fn names() -> Vec<String> {
    let mut names: Vec<String> = all().into_iter().map(|(name, _)| name).collect();
    for directory in path() {
        let files = std::fs::read_dir(directory).into_iter().flatten().flatten();
        for file in files {
            let name = file.file_name();
            let name = name.to_str().and_then(|name| name.strip_prefix("brew-"));
            // Another file can be there: only what runs is a command.
            if let Some(name) = name
                && !name.contains('.')
                && program(name).is_some()
            {
                names.push(name.to_owned());
            }
        }
    }
    names.sort_unstable();
    names.dedup();
    names
}

/// Runs one in the place of this program, told where the packages are, as Homebrew does.
pub fn run(ferro: &Ferro, name: &str, given: &[OsString], out: &Output) -> Result<ExitCode, Error> {
    if out.json {
        return refused("a command says what it wants: `--json` is not for it");
    }
    let Some(file) = program(name) else {
        return refused(format!("`brew-{name}` is no longer there"));
    };
    let place = ferro.brew_place()?;
    let root = place.prefix.root().to_path_buf();
    let repository = place.as_homebrew().repository.unwrap_or(root);
    let error = Command::new(&file)
        .args(given)
        .env("HOMEBREW_PREFIX", place.prefix.root())
        .env("HOMEBREW_CELLAR", place.prefix.cellar())
        .env("HOMEBREW_REPOSITORY", repository)
        .env("HOMEBREW_CACHE", ferro.paths().cache())
        .exec();
    Err(failed("run", &file)(error))
}

/// `brew alias`: `reserved` says which words are commands already.
pub fn alias(
    ferro: &Ferro,
    asked: Option<&str>,
    edit: bool,
    reserved: impl Fn(&str) -> bool,
    out: &Output,
) -> Result<ExitCode, Error> {
    let Some(directory) = directory() else {
        return refused("`HOME` does not say where your aliases are");
    };
    let (name, command) = match asked.map(|asked| asked.split_once('=')) {
        Some(Some((name, command))) => (Some(name.trim()), Some(command)),
        _ => (asked.map(str::trim), None),
    };
    let (Some(name), true) = (name, edit || command.is_some()) else {
        if edit {
            std::fs::create_dir_all(&directory).map_err(failed("create", &directory))?;
            return crate::brewbundle::edit(ferro, &directory);
        }
        show(name, out);
        return Ok(ExitCode::SUCCESS);
    };
    let file = script(&directory, name);
    match command {
        Some(_) if file.exists() => {
            return refused(format!("the alias `brew {name}` already exists"));
        }
        None if file.exists() => {}
        _ => add(ferro, (&directory, &file), name, command, reserved)?,
    }
    match edit {
        true => crate::brewbundle::edit(ferro, &file),
        false => Ok(ExitCode::SUCCESS),
    }
}

fn show(name: Option<&str>, out: &Output) {
    let all = all().into_iter();
    let all: Vec<_> = all
        .filter(|(of, _)| name.is_none_or(|name| name == of))
        .collect();
    if out.json {
        let all = all.iter();
        let all = all.map(|(name, command)| json!({ "name": name, "command": command }));
        out.json(&json!({ "aliases": all.collect::<Vec<_>>() }));
        return;
    }
    for (name, command) in all {
        out.line(&format!("brew alias {name}='{command}'"));
    }
}

/// Writes one as Homebrew does: it is still there when Homebrew comes back.
fn add(
    ferro: &Ferro,
    (directory, file): (&Path, &Path),
    name: &str,
    command: Option<&str>,
    reserved: impl Fn(&str) -> bool,
) -> Result<(), Error> {
    let plain = |c: char| !c.is_whitespace() && !c.is_control();
    if !is_name(name) || !name.chars().all(plain) {
        return refused(format!("`{name}` cannot be the name of an alias"));
    }
    if reserved(name) {
        return refused(format!(
            "`brew {name}` is a command already: choose another alias"
        ));
    }
    if let Some(other) = program(name) {
        let other = other.display();
        return refused(format!(
            "`brew {name}` is there already ({other}): choose another alias"
        ));
    }
    if command.is_some_and(|command| command.trim().is_empty() || command.contains('\n')) {
        return refused("an alias is one line: `brew alias up2='upgrade --greedy'`");
    }
    let bash = shell::find_program("bash", &path());
    let bash = bash.unwrap_or_else(|| PathBuf::from("/bin/bash"));
    let head = format!(
        "#! {}\n# alias: brew {name}\n#:  * `{name}` [args...]\n",
        bash.display()
    );
    let text = match command {
        Some(command) => {
            let command = match command.strip_prefix(['!', '%']) {
                Some(program) => program.to_owned(),
                None => format!("brew {command}"),
            };
            format!("{head}#:    `brew {name}` is an alias for `{command}`\n{command} $*\n")
        }
        None => format!(
            "{head}#:    `brew {name}` is an alias for *command*\n\n\
             # Write what `brew {name}` does in the place of the line below, on one line. What is\n\
             # typed after it is in $*.\n\
             echo \"brew {name}:\" $*\n"
        ),
    };
    std::fs::create_dir_all(directory).map_err(failed("create", directory))?;
    std::fs::write(file, text).map_err(failed("write", file))?;
    let mode = std::fs::Permissions::from_mode(0o744);
    std::fs::set_permissions(file, mode).map_err(failed("change", file))?;
    // What makes Homebrew find it. FERRO does without, where it cannot write.
    let link = link(ferro, name)?;
    if link.parent().is_some_and(Path::is_dir)
        && let Err(error) = std::os::unix::fs::symlink(file, &link)
    {
        tracing::warn!("{} is not made: {error}", link.display());
    }
    Ok(())
}

fn link(ferro: &Ferro, name: &str) -> Result<PathBuf, Error> {
    let place = ferro.brew_place()?;
    Ok(place.prefix.root().join("bin").join(format!("brew-{name}")))
}

/// `brew unalias`: all of them are aliases, or none goes.
pub fn unalias(ferro: &Ferro, names: &[String]) -> Result<(), Error> {
    let directory = directory().unwrap_or_default();
    let mut files = Vec::new();
    for name in names {
        let file = script(&directory, name);
        if read(&file).is_none_or(|(of, _)| of != *name) {
            return refused(format!("`brew {name}` is not an alias"));
        }
        files.push((file, link(ferro, name)?));
    }
    for (file, link) in files {
        // Only the link that leads to it.
        if std::fs::read_link(&link).is_ok_and(|to| to.file_name() == file.file_name()) {
            std::fs::remove_file(&link).map_err(failed("remove", &link))?;
        }
        std::fs::remove_file(&file).map_err(failed("remove", &file))?;
    }
    Ok(())
}
