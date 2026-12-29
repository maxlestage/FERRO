//! What is said of a command line that `ferro` does not understand: to whom comes from
//! Homebrew and types its commands after `ferro`, the command that does the same.

use std::ffi::OsString;

use clap::Parser;
use clap::builder::StyledStr;
use clap::error::{ContextKind, ContextValue, ErrorKind};

use crate::args::{BrewCommand, Cli, Command};
use crate::brew;
use crate::shell::Shell;

/// `error`, on which reading `words` (the name of the program first) ended, with what is of
/// use: the same words for `ferro brew` when they are of Homebrew, else the nearest command.
pub fn explained(mut error: clap::Error, words: &[OsString]) -> clap::Error {
    if !error.use_stderr() {
        return error;
    }
    if let Some(instead) = instead(&error, words) {
        for guess in [
            ContextKind::SuggestedSubcommand,
            ContextKind::SuggestedArg,
            ContextKind::Suggested,
        ] {
            error.remove(guess);
        }
        let tip = StyledStr::from(instead);
        error.insert(ContextKind::Suggested, ContextValue::StyledStrs(vec![tip]));
    } else if let Some(ContextValue::Strings(names)) =
        error.remove(ContextKind::SuggestedSubcommand)
        && let Some(ContextValue::String(word)) = error.get(ContextKind::InvalidSubcommand)
        && let Some(name) = nearest(word, &names)
    {
        let name = ContextValue::Strings(vec![name.to_owned()]);
        error.insert(ContextKind::SuggestedSubcommand, name);
    }
    error
}

/// The command that does what these words ask, or says why FERRO does not, for one that
/// `ferro` does not have, or that it has with other options.
fn instead(error: &clap::Error, words: &[OsString]) -> Option<String> {
    let kinds = [
        ErrorKind::InvalidSubcommand,
        ErrorKind::UnknownArgument,
        ErrorKind::TooManyValues,
    ];
    if !kinds.contains(&error.kind()) {
        return None;
    }
    let (program, rest) = words.split_first()?;
    let at = rest
        .iter()
        .position(|w| !w.to_string_lossy().starts_with('-'));
    let first = at.map(|at| rest[at].to_string_lossy());
    let with = |before: &[&str], rest: &[OsString]| -> Vec<OsString> {
        let before = before.iter().map(OsString::from);
        before.chain(rest.iter().cloned()).collect()
    };
    let read = |words: &[OsString]| {
        let all = std::iter::once(program.clone()).chain(words.iter().cloned());
        Cli::try_parse_from(brew::as_ferro(all)).ok()
    };
    // `ferro tap ad`: one of the commands of `tap`, rather than a source.
    if let Some(ContextValue::String(word)) = error.get(ContextKind::InvalidSubcommand)
        && first.as_deref() != Some(word)
        && let Some(ContextValue::Strings(names)) = error.get(ContextKind::SuggestedSubcommand)
        && nearest(word, names).is_some()
    {
        return None;
    }
    let asks_where = |word: &OsString| {
        let word = word.to_string_lossy();
        [
            "--prefix",
            "--cellar",
            "--caskroom",
            "--repository",
            "--repo",
            "--cache",
        ]
        .contains(&&*word)
    };
    match first.as_deref() {
        // Already said to `ferro brew`, or a slip in a command that both have.
        Some("brew" | "instal" | "uninstal") => return None,
        _ if rest.first().is_some_and(asks_where) => {}
        Some("reinstall") => {
            let mut words = rest.to_vec();
            words.splice(at?..=at?, ["install", "--force"].map(OsString::from));
            if read(&words).is_some() {
                return Some(format!("`{}` does this", written(&words)));
            }
        }
        Some(word) if !brew::is_command(word) => return None,
        _ => {}
    }
    let words = with(&["brew"], rest);
    let does = match read(&words)?.command {
        Command::Brew {
            command: BrewCommand::NotHere { .. },
            ..
        } => "says why FERRO does not do this",
        _ => "does this",
    };
    Some(format!("`{}` {does}", written(&words)))
}

/// The words after `ferro`, for a person to copy.
fn written(words: &[OsString]) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "@%+=:,./_-".contains(c);
    let words = words.iter().map(|word| {
        let word = word.to_string_lossy();
        match !word.is_empty() && word.chars().all(plain) {
            true => word.into_owned(),
            false => Shell::Bash.quote(&word),
        }
    });
    let words: Vec<String> = words.collect();
    format!("ferro {}", words.join(" "))
}

/// The one of `names` that is a slip away from `word`: what is further is another word.
fn nearest<'a>(word: &str, names: &'a [String]) -> Option<&'a str> {
    let far = |name: &&String| ferro_core::distance(name, word);
    let name = names.iter().min_by_key(far)?;
    (far(&name) <= 2).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tips that `ferro <words>` is refused with.
    fn tips(words: &str) -> Vec<String> {
        let words = std::iter::once("ferro").chain(words.split(' '));
        let words: Vec<OsString> = words.map(OsString::from).collect();
        let error = Cli::try_parse_from(&words).unwrap_err();
        let said = explained(error, &words).render().to_string();
        let tips = said
            .lines()
            .filter_map(|line| line.trim().strip_prefix("tip: "));
        tips.map(str::to_owned).collect()
    }

    #[test]
    fn the_commands_of_homebrew_are_found_again() {
        for words in [
            "deps jq",
            "leaves",
            "tap x/y",
            "bundle dump",
            "install --cask zed",
            "uninstall --zap zed",
            "reinstall --cask zed",
            "info --json=v2 jq",
            "list --cask",
            "--prefix",
            "--prefix jq",
        ] {
            assert_eq!(tips(words), [format!("`ferro brew {words}` does this")]);
        }
        let again = "`ferro install --force jq` does this";
        assert_eq!(tips("reinstall jq"), [again]);
        let quoted = "`ferro brew search --desc 'a;b'` does this";
        assert_eq!(tips("search --desc a;b"), [quoted]);
        // One FERRO does not have either.
        let why = "`ferro brew cat jq` says why FERRO does not do this";
        assert_eq!(tips("cat jq"), [why]);
    }

    #[test]
    fn a_slip_gives_the_nearest_command_alone() {
        for (words, name) in [
            ("instal jq", "install"),
            ("upgarde", "upgrade"),
            ("tap ad", "add"),
        ] {
            assert_eq!(
                tips(words),
                [format!("a similar subcommand exists: '{name}'")]
            );
        }
        // Nothing is proposed that is another word.
        assert!(tips("frobnicate").is_empty());
        assert!(tips("brew zork").is_empty());
        let option = "a similar argument exists: '--dry-run'";
        assert_eq!(tips("install --dryrun jq"), [option]);
    }

    #[test]
    fn homebrew_words_that_are_the_same_here_are_understood() {
        for words in [["ferro", "remove", "jq"], ["ferro", "rm", "jq"]] {
            let command = Cli::try_parse_from(words).unwrap().command;
            assert!(matches!(command, Command::Uninstall { .. }));
        }
        let command = Cli::try_parse_from(["ferro", "ls"]).unwrap().command;
        assert!(matches!(command, Command::List { .. }));
    }
}
