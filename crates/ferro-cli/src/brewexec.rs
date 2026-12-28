//! `ferro brew exec`: a command, with the packages it takes; and what a shell says of a command
//! that is not there.

use std::ffi::OsString;
use std::io::IsTerminal;
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

use ferro_core::homebrew::BrewError;
use ferro_core::{Error, Ferro};

use crate::brew::as_brew;
use crate::output::Output;
use crate::shell::{self, find_program};

fn refused<T>(why: impl Into<String>) -> Result<T, Error> {
    Err(BrewError::Refused(why.into()).into())
}

/// The commands of a package that is installed, whether they are linked or not.
fn commands_of(ferro: &Ferro, name: &str) -> Result<[PathBuf; 2], Error> {
    let opt = ferro.brew_place()?.prefix.opt(name);
    Ok(["bin", "sbin"].map(|directory| opt.join(directory)))
}

/// Runs `command` in the place of this program. `with`: the packages it takes, installed when
/// they are not; without any, the one that brings the command.
pub fn exec(
    ferro: &Ferro,
    with: &[String],
    command: &[OsString],
    out: &Output,
) -> Result<ExitCode, Error> {
    if out.json {
        return refused("a command says what it wants: `--json` is not for it");
    }
    let Some((program, arguments)) = command.split_first() else {
        return Ok(ExitCode::SUCCESS);
    };
    let asked = program.to_string_lossy().into_owned();
    let with: Vec<&str> = with.iter().map(|name| name.trim()).collect();
    if with.contains(&"") {
        return refused("the name of a package is empty: `--formulae=jq,yq`");
    }
    let names: Vec<String> = match with.is_empty() {
        true => vec![provider(ferro, &asked)?],
        false => with.iter().map(|&name| name.to_owned()).collect(),
    };
    let mut missing = Vec::new();
    for name in &names {
        if ferro.brew_installed(name)?.is_none() {
            missing.push(name.as_str());
        }
    }
    if !missing.is_empty() {
        let list = missing.join(", ");
        eprintln!("Installing {list}, for `{asked}`.");
        if !install(&missing)? {
            return refused(format!(
                "`{asked}` was not run: {list} could not be installed"
            ));
        }
    }

    // The packages first, in the order they were given, then what they need.
    let mut all = Vec::new();
    for name in &names {
        let Some(package) = ferro.brew_installed(name)? else {
            return refused(format!("{name} is not installed"));
        };
        all.push(package.keg.name);
    }
    let direct = all.len();
    let mut next = 0;
    while next < all.len() {
        if let Some(package) = ferro.brew_installed(&all[next])? {
            for need in ferro.brew_needs(&package)? {
                if !all.contains(&need) {
                    all.push(need);
                }
            }
        }
        next += 1;
    }
    let mut path = Vec::new();
    for name in &all {
        let theirs = commands_of(ferro, name)?.into_iter();
        path.extend(theirs.filter(|directory| directory.is_dir()));
    }
    let of_these: Vec<PathBuf> = match with.is_empty() {
        true => commands_of(ferro, &all[..direct][0])?.into(),
        false => Vec::new(),
    };
    let before = std::env::var_os("PATH").unwrap_or_default();
    path.extend(std::env::split_paths(&before));
    // Another package may have linked a command of the same name.
    let among = if with.is_empty() { &of_these } else { &path };
    let Some(file) = find_program(&asked, among) else {
        return refused(format!("`{asked}` is not in {}", names.join(", ")));
    };
    let error = Command::new(&file)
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

/// The package that brings a command: one that is installed, or the first that Homebrew has.
fn provider(ferro: &Ferro, command: &str) -> Result<String, Error> {
    if command.contains('/') {
        return refused(
            "say which packages a script takes: `ferro brew exec --formulae=jq,yq -- ./script.sh`",
        );
    }
    for package in ferro.brew_list()? {
        let name = package.keg.name;
        if find_program(command, &commands_of(ferro, &name)?).is_some() {
            return Ok(name);
        }
    }
    let found = ferro.brew_index()?.providers(command)?;
    match found.into_iter().next() {
        Some(name) => Ok(name),
        None => refused(format!("no package of Homebrew has the command {command}")),
    }
}

/// By another FERRO, which says what it does on the standard error: the output is that of the
/// command.
fn install(names: &[&str]) -> Result<bool, Error> {
    let failed = |source| Error::Io {
        action: "run",
        path: "ferro".to_owned(),
        source,
    };
    let to = std::io::stderr().as_fd().try_clone_to_owned();
    let mut command = Command::new(std::env::current_exe().map_err(failed)?);
    command
        .args(["brew", "install", "--formula", "--"])
        .args(names)
        .stdout(to.map_err(failed)?);
    if !std::io::stdin().is_terminal() {
        // What comes in is for the command.
        command.stdin(Stdio::null());
    }
    Ok(command.status().map_err(failed)?.success())
}

/// `which-formula --explain`, which shells ask when a command is not there: `None` when there is
/// nothing to propose.
pub fn explain(ferro: &Ferro, command: &str) -> Result<Option<String>, Error> {
    let found = ferro.brew_index()?.providers(command)?;
    let mut others = Vec::new();
    for name in found {
        if ferro.brew_installed(&name)?.is_none() {
            others.push(name);
        }
    }
    let install = match as_brew() {
        true => "brew install",
        false => "ferro install",
    };
    Ok(match others.as_slice() {
        [] => None,
        [one] => Some(format!(
            "`{command}` is not installed. To install it:\n  {install} {one}"
        )),
        several => Some(format!(
            "`{command}` is in these packages:\n  * {}\nTo install one: `{install} <package>`",
            several.join("\n  * ")
        )),
    })
}

/// What the shell runs when a command is not there. Nothing in a pipe, where nobody reads it.
const HANDLER: &str = r#"__ferro_not_found() {
  if [ -t 1 ] && [ -z "${MC_SID-}" ]; then
    case "$1" in
      -*) ;;
      *) FERRO which-formula --explain "$1" 2>/dev/null && return 127 ;;
    esac
  fi
  if [ -n "${ZSH_VERSION-}" ]; then
    printf 'zsh: command not found: %s\n' "$1" >&2
  else
    printf '%s: command not found\n' "$1" >&2
  fi
  return 127
}
command_not_found_handle() { __ferro_not_found "$1"; }
command_not_found_handler() { __ferro_not_found "$1"; }
"#;

/// It never has the terminal: fish keeps what it says, and shows it on the standard error.
const FISH: &str = r#"function fish_command_not_found
    if not string match -q -- '-*' $argv[1]
        FERRO which-formula --explain $argv[1] 2>/dev/null; and return
    end
    __fish_default_command_not_found_handler $argv[1]
end
"#;

/// `command-not-found-init`: for the file of the shell, or for whoever reads the terminal.
pub fn not_found_init(shell: Option<&str>, out: &Output) -> Result<ExitCode, Error> {
    let own = std::env::var("SHELL").unwrap_or_default();
    let shell = shell.unwrap_or(&own).rsplit('/').next().unwrap_or_default();
    let ferro = match as_brew() {
        true => "brew",
        false => "ferro brew",
    };
    let (text, file, line) = match shell {
        "fish" => (
            FISH,
            "~/.config/fish/config.fish",
            format!("{ferro} command-not-found-init fish | source"),
        ),
        "bash" | "zsh" => (
            HANDLER,
            if shell == "zsh" {
                "~/.zshrc"
            } else {
                "~/.bashrc"
            },
            format!("eval \"$({ferro} command-not-found-init {shell})\""),
        ),
        _ => return refused("it is for bash, zsh and fish: name one of them"),
    };
    if std::io::stdout().is_terminal() {
        out.line(&format!(
            "To be told which package has a command that is not there, add this line to {file}:\n\
             \n    {line}"
        ));
    } else {
        print!("{}", text.replace("FERRO ", &format!("{ferro} ")));
    }
    Ok(ExitCode::SUCCESS)
}
