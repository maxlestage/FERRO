//! What the packages and the applications of Homebrew need the administrator for: every
//! command is shown, then run with `sudo`, which may ask for the password.

use std::io::{self, Write};
use std::time::Duration;

use ferro_core::homebrew::caskroom::{Answer, Call, Runner, plain};
use serde_json::json;

/// Runs programs with `through`, those of the administrator after having shown them: with
/// `--quiet` too, and as a line of JSON on standard error with `--json`.
#[derive(Debug)]
pub struct Shown<R> {
    pub through: R,
    pub json: bool,
    /// Where they are shown.
    pub to: fn(&str) -> io::Result<()>,
}

pub fn on_standard_error(line: &str) -> io::Result<()> {
    writeln!(io::stderr(), "{line}")
}

/// Whether a command for a shell asks for the administrator somewhere.
pub fn is_for(command: &str) -> bool {
    let in_a_word = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.');
    command.split(|c| !in_a_word(c)).any(|word| word == "sudo")
}

/// How a command is shown just before it runs.
pub fn line(command: &str, json: bool) -> String {
    let command = in_lines(command);
    match json {
        true => json!({ "administrator": command }).to_string(),
        false => format!("Running as the administrator: {command}"),
    }
}

/// How a command of a Brewfile is shown just before it runs, unless it was already said that
/// it would: that is for a person, and `--json` leaves it out.
pub fn of_a_brewfile(command: &str, json: bool) -> Option<String> {
    match (is_for(command), json) {
        (true, _) => Some(line(command, json)),
        (false, true) => Some(json!({ "command": in_lines(command) }).to_string()),
        (false, false) => None,
    }
}

impl<R: Runner> Runner for Shown<R> {
    fn run(&self, call: &Call) -> io::Result<Answer> {
        if call.root {
            // What cannot be shown is not run.
            (self.to)(&line(&call.typed(), self.json))?;
        }
        self.through.run(call)
    }

    fn wait(&self, time: Duration) {
        self.through.wait(time);
    }
}

/// A command of several lines stays one.
fn in_lines(command: &str) -> String {
    command
        .split('\n')
        .map(plain)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn a_command_is_shown_whole_and_without_what_a_terminal_obeys() {
        let call = Call::new("/bin/rm").args(["-f", "--", "/Library/An app"]);
        let call = call.root(true);
        assert_eq!(
            line(&call.typed(), false),
            "Running as the administrator: sudo /bin/rm -f -- '/Library/An app'"
        );
        assert_eq!(
            line(&call.typed(), true),
            r#"{"administrator":"sudo /bin/rm -f -- '/Library/An app'"}"#
        );
        let sly = Call::new("/bin/rm").args(["/a\u{1b}[2K\u{202e}b"]);
        assert_eq!(
            line(&sly.root(true).typed(), false),
            "Running as the administrator: sudo /bin/rm $'/a\\x1b[2K\\u202eb'"
        );
    }

    #[test]
    fn a_command_of_a_brewfile_that_asks_for_it_is_known() {
        for command in ["sudo a", "a && /usr/bin/sudo -n b", "(sudo a)"] {
            assert!(is_for(command), "{command}");
        }
        for command in ["a", "a pseudo", "visudo -c", "rm sudo.log", "./no-sudo"] {
            assert!(!is_for(command), "{command}");
        }
    }

    #[test]
    fn no_command_of_a_brewfile_runs_unseen() {
        let of = |command: &str, json: bool| of_a_brewfile(command, json);
        assert_eq!(of("make all", true).unwrap(), r#"{"command":"make all"}"#);
        assert_eq!(of("make all", false), None);
        // Its lines stay, and nothing else that a terminal obeys.
        let shown = "Running as the administrator: sudo a\n\\u{d}b";
        assert_eq!(of("sudo a\n\rb", false).unwrap(), shown);
        let shown = r#"{"administrator":"sudo a"}"#;
        assert_eq!(of("sudo a", true).unwrap(), shown);
        let shown = "Running as the administrator: sudo a";
        assert_eq!(of("sudo a", false).unwrap(), shown);
    }

    thread_local! {
        /// What was shown, and what was run, in order.
        static DONE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    fn note(line: &str) -> io::Result<()> {
        DONE.with_borrow_mut(|done| done.push(line.to_owned()));
        Ok(())
    }

    #[derive(Debug)]
    struct Runs;

    impl Runner for Runs {
        fn run(&self, call: &Call) -> io::Result<Answer> {
            note(&format!("runs {}", call.program.display()))?;
            Ok(Answer::default())
        }
    }

    #[test]
    fn it_is_shown_before_it_runs_or_it_does_not_run() {
        let mut shown = Shown {
            through: Runs,
            json: false,
            to: note,
        };
        shown.run(&Call::new("/a")).unwrap();
        shown.run(&Call::new("/b").root(true)).unwrap();
        shown.to = |_| Err(io::ErrorKind::BrokenPipe.into());
        shown.run(&Call::new("/c").root(true)).unwrap_err();
        assert_eq!(
            DONE.take(),
            [
                "runs /a",
                "Running as the administrator: sudo /b",
                "runs /b"
            ]
        );
    }
}
