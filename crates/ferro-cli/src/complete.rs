//! `complete-words`: what a shell proposes when Tab is pressed (see
//! `ferro_brew::shellenv::completion`). One proposal a line, with what it is after a tab;
//! `:files` alone when it is about files. Nothing is asked of the network, and no error is
//! said: there would be nobody to read it.

use std::ffi::OsString;
use std::io::Write;

use clap::{Arg, ArgAction, Command, CommandFactory};
use ferro_config::Paths;
use ferro_core::Ferro;

use crate::args::Cli;
use crate::brewalias;

const NAME: &str = "complete-words";

/// The commands about what is not installed yet.
const NEW: [&str; 14] = [
    "install", "info", "fetch", "deps", "uses", "desc", "home", "source", "graph", "conflict",
    "versions", "cache", "exec", "mirror",
];

/// The words to complete, the last one being under the cursor, and those of `brew` with it
/// before them.
pub fn asked(arguments: &[OsString]) -> Option<Vec<String>> {
    let text = |at: usize| arguments.get(at).and_then(|a| a.to_str());
    let (is_brew, from) = match (text(1), text(2)) {
        (Some(NAME), _) => (false, 2),
        (Some("brew"), Some(NAME)) => (true, 3),
        _ => return None,
    };
    let words = arguments[from..].iter();
    let words = words.map(|word| word.to_string_lossy().into_owned());
    let brew = is_brew.then(|| "brew".to_owned());
    Some(brew.into_iter().chain(words).collect())
}

pub fn answer(words: &[String]) {
    let mut text = String::new();
    for (value, about) in proposals(words, installation) {
        let about = about.lines().next().unwrap_or_default().trim();
        text.push_str(&value);
        if !about.is_empty() {
            text.push('\t');
            text.push_str(about);
        }
        text.push('\n');
    }
    // A closed pipe is not an error.
    let _ = std::io::stdout().write_all(text.as_bytes());
}

type Proposal = (String, String);

/// What the names of packages are taken from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Names {
    /// Of Homebrew alone.
    brew: bool,
    /// Those that can be installed too.
    new: bool,
    formulas: bool,
    casks: bool,
}

/// Where the command line is, once its first words are read.
struct Place<'a> {
    command: &'a Command,
    brew: bool,
    /// How many of the values of the command are given.
    given: usize,
    /// The option whose value comes next.
    option: Option<&'a Arg>,
    formulas: bool,
    casks: bool,
}

fn takes_value(arg: &Arg) -> bool {
    matches!(arg.get_action(), ArgAction::Set | ArgAction::Append)
}

fn is_named(arg: &Arg, word: &str) -> bool {
    if let Some(long) = word.strip_prefix("--") {
        let others = arg.get_all_aliases().unwrap_or_default();
        return arg.get_long() == Some(long) || others.contains(&long);
    }
    // `-nq`: the last one takes the value.
    let short = word.chars().next_back();
    let others = arg.get_all_short_aliases().unwrap_or_default();
    short.is_some_and(|short| arg.get_short() == Some(short) || others.contains(&short))
}

fn read<'a>(root: &'a Command, words: &[String]) -> Option<Place<'a>> {
    let mut place = Place {
        command: root,
        brew: false,
        given: 0,
        option: None,
        formulas: false,
        casks: false,
    };
    for word in words {
        if place.option.take().is_some() {
            continue;
        }
        if word == "--" {
            // What comes after is the command of someone else.
            return None;
        }
        if word.len() > 1 && word.starts_with('-') {
            place.formulas |= word == "--formula" || word == "--formulae";
            place.casks |= word == "--cask" || word == "--casks";
            if !word.contains('=') {
                let mut options = place.command.get_arguments();
                place.option = options.find(|arg| takes_value(arg) && is_named(arg, word));
            }
            continue;
        }
        match place.command.find_subcommand(word) {
            Some(next) if place.given == 0 => {
                place.brew |= next.get_name() == "brew";
                place.command = next;
            }
            _ => place.given += 1,
        }
    }
    Some(place)
}

/// The proposals for the last of `words`; `names` gives those of packages.
fn proposals(words: &[String], names: impl Fn(Names) -> Vec<String>) -> Vec<Proposal> {
    let files = || vec![(":files".to_owned(), String::new())];
    let mut root = Cli::command();
    // The global options, and `help`, are then in each command.
    root.build();
    let Some((now, before)) = words.split_last() else {
        return Vec::new();
    };
    let Some(place) = read(&root, before) else {
        return files();
    };
    let starting = |all: Vec<Proposal>| -> Vec<Proposal> {
        let all = all.into_iter();
        all.filter(|(value, _)| value.starts_with(now.as_str()))
            .collect()
    };
    let help =
        |text: Option<&clap::builder::StyledStr>| text.map(ToString::to_string).unwrap_or_default();
    let values = |arg: &Arg| -> Vec<Proposal> {
        let values = arg.get_possible_values().into_iter();
        let values = values.filter(|value| !value.is_hide_set());
        values
            .map(|value| (value.get_name().to_owned(), help(value.get_help())))
            .collect()
    };
    if let Some(option) = place.option {
        return match values(option) {
            none if none.is_empty() => files(),
            some => starting(some),
        };
    }
    if now.starts_with('-') {
        let options = place.command.get_arguments();
        let options = options.filter(|arg| !arg.is_hide_set());
        let options = options.filter_map(|arg| {
            let long = arg.get_long()?;
            Some((format!("--{long}"), help(arg.get_help())))
        });
        return starting(options.collect());
    }
    let mut all: Vec<Proposal> = Vec::new();
    if place.given == 0 {
        let commands = place.command.get_subcommands();
        let commands = commands.filter(|command| !command.is_hide_set());
        all.extend(commands.map(|c| (c.get_name().to_owned(), help(c.get_about()))));
        if place.command.get_name() == "brew" {
            let own = brewalias::names().into_iter();
            all.extend(own.map(|name| (name, String::new())));
        }
    }
    let positionals: Vec<&Arg> = place.command.get_positionals().collect();
    let positional = positionals.get(place.given).or(positionals.last());
    let Some(positional) = positional.filter(|arg| {
        place.given < positionals.len() || arg.get_num_args().is_some_and(|n| n.max_values() > 1)
    }) else {
        return starting(all);
    };
    all.extend(values(positional));
    let is_package = matches!(
        positional.get_id().as_str(),
        "package" | "packages" | "applications"
    );
    if is_package {
        let casks_alone = positional.get_id() == "applications" || place.casks;
        let name = place.command.get_name();
        let found = names(Names {
            brew: place.brew,
            new: NEW.contains(&name),
            formulas: !casks_alone,
            casks: !place.formulas,
        });
        all.extend(found.into_iter().map(|name| (name, String::new())));
    } else if all.is_empty() {
        return files();
    }
    starting(all)
}

/// The names of packages, of this machine or of the catalogs that are here.
fn installation(of: Names) -> Vec<String> {
    let mut all = Vec::new();
    let paths = Paths::resolve().ok().filter(|paths| paths.root.exists());
    let Some(ferro) = paths.and_then(|paths| Ferro::open(paths).ok()) else {
        return all;
    };
    if !of.brew && of.formulas {
        let own = ferro.list().unwrap_or_default().into_iter();
        all.extend(own.map(|package| package.name.to_string()));
        if of.new {
            let own = ferro.search("", None).unwrap_or_default().into_iter();
            all.extend(own.map(|package| package.found.formula.package.name.to_string()));
        }
    }
    let index = match of.new {
        true => ferro.brew_known().ok().flatten(),
        false => None,
    };
    if of.formulas {
        let here = ferro.brew_list().unwrap_or_default().into_iter();
        all.extend(here.map(|package| package.keg.name));
        all.extend(
            index
                .iter()
                .flat_map(|index| index.names().unwrap_or_default()),
        );
    }
    if of.casks {
        let here = ferro.cask_list().unwrap_or_default().into_iter();
        all.extend(here.map(|cask| cask.token));
        all.extend(
            index
                .iter()
                .flat_map(|index| index.tokens().unwrap_or_default()),
        );
    }
    all.sort_unstable();
    all.dedup();
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(line: &str) -> Vec<String> {
        let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
        let names = |of: Names| {
            let of = [
                (of.brew, "brew"),
                (of.new, "new"),
                (of.formulas, "formulas"),
                (of.casks, "casks"),
            ];
            let of = of.into_iter().filter(|(is, _)| *is);
            vec![of.map(|(_, name)| name).collect::<Vec<_>>().join("-")]
        };
        let found = proposals(&words, names).into_iter();
        found.map(|(value, _)| value).collect()
    }

    #[test]
    fn a_word_is_completed_by_what_can_come_there() {
        assert_eq!(said("unin"), ["uninstall"]);
        assert_eq!(said("brew uninst"), ["uninstall"]);
        assert!(!said("brew ").contains(&"not-here".to_owned()));
        assert_eq!(said("brew install "), ["brew-new-formulas-casks"]);
        assert_eq!(said("brew install a b"), ["brew-new-formulas-casks"]);
        assert_eq!(said("brew uninstall --cask "), ["brew-casks"]);
        assert_eq!(said("brew upgrade --formula "), ["brew-formulas"]);
        assert_eq!(said("install f"), [""; 0]);
        assert_eq!(said("install "), ["new-formulas-casks"]);
        assert_eq!(said("upgrade "), ["formulas-casks"]);
        assert_eq!(said("brew install --no-suc"), [""; 0]);
        assert_eq!(said("brew outdated --greedy-l"), ["--greedy-latest"]);
        // The value of an option, then what comes after it.
        let ratings = ["low", "medium", "high", "critical"];
        assert_eq!(said("brew upgrade --severity "), ratings);
        assert_eq!(
            said("brew upgrade --severity high "),
            ["brew-formulas-casks"]
        );
        assert_eq!(said("brew services sta"), ["start"]);
        assert_eq!(said("completions zs"), ["zsh"]);
        assert_eq!(said("brew exec jq -- "), [":files"]);
        assert_eq!(said("brew bundle --file "), [":files"]);
        assert!(said("brew inst --j").contains(&"--json".to_owned()));
    }
}
