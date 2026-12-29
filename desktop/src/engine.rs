//! `ferro session`, at the other end of two pipes: this program does not contain the engine.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread::JoinHandle;

use ferro_messages::{Ask, Tell};

/// What comes from the session.
#[derive(Debug, PartialEq, Eq)]
pub enum Heard {
    Tell(Box<Tell>),
    /// It is no longer there, and what it said of it.
    Gone(String),
}

#[derive(Debug)]
pub struct Engine {
    child: Child,
    /// Closed to end the session, which finishes the package in hand first.
    asks: Option<ChildStdin>,
    heard: Receiver<Heard>,
}

/// Where the `ferro` to talk to can be, the first one that is there being the right one.
pub fn places(told: Option<PathBuf>, home: Option<&Path>, own: Option<PathBuf>) -> Vec<PathBuf> {
    // The one that opened this window, or that of the user, knows its installation.
    if let Some(told) = told {
        return vec![told];
    }
    let own = own.map(|root| root.join("bin/ferro"));
    let usual = home.map(|home| home.join(".ferro/bin/ferro"));
    // Opened from the Finder, a program has the `PATH` of the system, and not of the shell.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::split_paths(&path).map(|directory| directory.join("ferro"));
    let shared = ["/usr/local/bin/ferro", "/opt/homebrew/bin/ferro"].map(PathBuf::from);
    own.into_iter()
        .chain(usual)
        .chain(path)
        .chain(shared)
        .collect()
}

/// Reads the messages, one a line; those it does not know are of a newer FERRO, and passed over.
fn read(tells: impl Read, mut hear: impl FnMut(Tell) -> bool) {
    let mut tells = BufReader::new(tells);
    let mut line = Vec::new();
    while tells
        .read_until(b'\n', &mut line)
        .is_ok_and(|read| read > 0)
    {
        if let Ok(tell) = serde_json::from_slice(&line)
            && !hear(tell)
        {
            return;
        }
        line.clear();
    }
}

/// The last lines of what a program says as it dies.
fn last_words(errors: impl Read) -> String {
    let mut last = VecDeque::new();
    for line in BufReader::new(errors).lines().map_while(Result::ok) {
        if last.len() == 6 {
            last.pop_front();
        }
        last.push_back(line);
    }
    Vec::from(last).join("\n")
}

impl Engine {
    /// `wake` is called whenever there is something to hear.
    pub fn start(ferro: &Path, wake: impl Fn() + Send + 'static) -> std::io::Result<Engine> {
        // Not as the leader of a group of processes: the session leaves the terminal, which the
        // system refuses to one.
        let mut child = Command::new(ferro)
            .arg("session")
            .env_remove("FERRO_AS_BREW")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (tell, heard) = channel();
        let errors = child.stderr.take();
        let errors: Option<JoinHandle<String>> =
            errors.map(|errors| std::thread::spawn(move || last_words(errors)));
        if let Some(tells) = child.stdout.take() {
            std::thread::spawn(move || {
                read(tells, |message| {
                    let sent = tell.send(Heard::Tell(Box::new(message)));
                    wake();
                    sent.is_ok()
                });
                let words = errors.and_then(|errors| errors.join().ok());
                let _ = tell.send(Heard::Gone(words.unwrap_or_default()));
                wake();
            });
        }
        let asks = child.stdin.take();
        Ok(Engine { child, asks, heard })
    }

    /// Whether it could be asked: a session that is gone says so by itself.
    pub fn ask(&mut self, ask: &Ask) -> bool {
        let Some(asks) = &mut self.asks else {
            return false;
        };
        let Ok(mut line) = serde_json::to_vec(ask) else {
            return false;
        };
        line.push(b'\n');
        asks.write_all(&line).and_then(|()| asks.flush()).is_ok()
    }

    pub fn hear(&self) -> Option<Heard> {
        self.heard.try_recv().ok()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // It leaves by itself once what it is doing is whole: it is neither killed nor waited for.
        drop(self.asks.take());
        let _ = self.child.try_wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ferro_that_was_named_is_the_only_one_looked_for() {
        let named = PathBuf::from("/x/ferro");
        assert_eq!(places(Some(named.clone()), None, None), [named]);
        let places = places(
            None,
            Some(Path::new("/home/me")),
            Some("/data/ferro".into()),
        );
        assert_eq!(places[0], Path::new("/data/ferro/bin/ferro"));
        assert_eq!(places[1], Path::new("/home/me/.ferro/bin/ferro"));
    }

    #[test]
    fn what_is_not_understood_is_passed_over() {
        let lines = "{\"new_message\": 1}\nnot json\n\"followed\"\n{\"together\": 3}";
        let mut heard = Vec::new();
        read(lines.as_bytes(), |tell| {
            heard.push(tell);
            true
        });
        assert_eq!(heard, [Tell::Followed, Tell::Together(3)]);
        assert_eq!(
            last_words("1\n2\n3\n4\n5\n6\n7".as_bytes()),
            "2\n3\n4\n5\n6\n7"
        );
    }
}
