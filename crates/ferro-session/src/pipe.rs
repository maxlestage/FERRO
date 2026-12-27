//! A session over two pipes, one JSON message a line: for an interface that is another
//! program (`ferro session`).
//!
//! The engine never waits for whoever reads. What was not read yet is kept here, and what is
//! said again takes the place of what it says again: an interface that stopped reading holds
//! neither the installation nor the memory.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::spawn;
use std::time::Duration;

use ferro_config::Paths;
use ferro_messages::{Ask, Tell};
use ferro_security::{is_plain, printable};
use serde_json::Value;

use crate::Session;

/// The longest line that is read, in bytes: what is asked is a name, or what was typed.
const LONGEST: u64 = 64 * 1024;
/// With more messages than that to read, nobody reads.
const UNREAD: usize = 10_000;
/// How long the last messages wait for whoever reads.
const LAST: Duration = Duration::from_secs(5);

enum Heard {
    Ask(Ask),
    /// A line that is no message, and why.
    Wrong(String),
    Over,
    /// One of the pipes failed, which is not its end.
    Failed(io::Error),
}

/// The two pipes of a session.
#[derive(Debug)]
pub struct Pipe {
    heard: Receiver<Heard>,
    leave: Leave,
}

/// Ends the session from elsewhere, as closing the pipe of what is asked does.
#[derive(Clone, Debug)]
pub struct Leave(Sender<Heard>);

impl Leave {
    pub fn ask(&self) {
        let _ = self.0.send(Heard::Over);
    }
}

impl Default for Pipe {
    fn default() -> Pipe {
        let (hears, heard) = channel();
        let leave = Leave(hears);
        Pipe { heard, leave }
    }
}

impl Pipe {
    pub fn leave(&self) -> Leave {
        self.leave.clone()
    }

    /// Answers on `output` what `input` asks, until one of them is closed. The package that is
    /// being put in place is finished then, and the installation left; whatever happens to the
    /// last messages. A pipe that fails is not one that is closed: it is left the same way, and
    /// the error is returned.
    pub fn serve(
        self,
        paths: &Paths,
        input: impl Read + Send + 'static,
        output: impl Write + Send + 'static,
    ) -> io::Result<()> {
        let (to, told) = channel();
        let session = Session::start(paths, &to);
        let hears = self.leave();
        spawn(move || listen(input, &hears.0));

        let unread = Arc::<Unread>::default();
        let (writing, written) = channel::<()>();
        let (from, leave) = (unread.clone(), self.leave());
        spawn(move || {
            // Dropped once it is over.
            let _writing = writing;
            if let Err(error) = write(&from, output) {
                from.drop_all();
                let _ = leave.0.send(match error.kind() {
                    io::ErrorKind::BrokenPipe => Heard::Over,
                    _ => Heard::Failed(error),
                });
            }
        });
        let leave = self.leave;
        spawn(move || {
            for tell in told {
                if !unread.push(tell) {
                    leave.ask();
                }
            }
            unread.close();
        });

        let mut ended = Ok(());
        for heard in self.heard {
            match heard {
                Heard::Ask(ask) => session.ask(ask),
                Heard::Wrong(why) => drop(to.send(Tell::NotUnderstood(why))),
                Heard::Over => break,
                Heard::Failed(error) => {
                    ended = Err(error);
                    break;
                }
            }
        }
        session.end();
        drop(to);
        // The installation is left: nothing is lost with whoever does not read.
        let _ = written.recv_timeout(LAST);
        ended
    }
}

/// Reads what is asked, a line at a time, whatever comes.
fn listen(input: impl Read, to: &Sender<Heard>) {
    let mut input = BufReader::new(input);
    let mut line = Vec::new();
    // The rest of a line that is too long.
    let mut rest = false;
    loop {
        line.clear();
        let read = (&mut input).take(LONGEST).read_until(b'\n', &mut line);
        let whole = line.ends_with(b"\n");
        let heard = match read {
            Ok(read) if whole || read as u64 == LONGEST => {
                match std::mem::replace(&mut rest, !whole) {
                    true => continue,
                    false if !whole => Heard::Wrong("the line is longer than 64 KB".to_owned()),
                    false if line.trim_ascii().is_empty() => continue,
                    false => understood(&line),
                }
            }
            // A line that was cut asks nothing.
            Ok(_) => Heard::Over,
            Err(error) => Heard::Failed(error),
        };
        let over = matches!(heard, Heard::Over | Heard::Failed(_));
        if to.send(heard).is_err() || over {
            return;
        }
    }
}

fn understood(line: &[u8]) -> Heard {
    match serde_json::from_slice(line) {
        Ok(ask) => Heard::Ask(ask),
        Err(error) => Heard::Wrong(printable(&error.to_string(), 300)),
    }
}

fn write(unread: &Unread, mut output: impl Write) -> io::Result<()> {
    while let Some(tell) = unread.next() {
        let mut message = serde_json::to_value(tell)?;
        clean(&mut message);
        output.write_all(format!("{message}\n").as_bytes())?;
        output.flush()?;
    }
    Ok(())
}

/// Text of others is in the messages: nothing that a terminal would obey gets through, nor
/// what turns a text around. Several lines stay so.
fn clean(message: &mut Value) {
    match message {
        Value::String(text) if !text.chars().all(is_plain) => {
            *text = text
                .chars()
                .map(|c| if is_plain(c) || c == '\n' { c } else { ' ' })
                .collect();
        }
        Value::Array(values) => values.iter_mut().for_each(clean),
        Value::Object(fields) => fields.values_mut().for_each(clean),
        _ => {}
    }
}

/// What was told, until it is read.
#[derive(Default)]
struct Unread {
    kept: Mutex<Kept>,
    changed: Condvar,
}

#[derive(Default)]
struct Kept {
    tells: VecDeque<Tell>,
    /// Nothing more comes, or nobody reads.
    over: bool,
}

impl Unread {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `false` when nobody reads.
    fn push(&self, tell: Tell) -> bool {
        let mut kept = self.kept();
        if kept.over {
            return false;
        }
        kept.tells.retain(|old| !says_again(&tell, old));
        kept.tells.push_back(tell);
        if kept.tells.len() > UNREAD {
            drop(kept);
            self.drop_all();
            return false;
        }
        self.changed.notify_one();
        true
    }

    /// The next one, once there is one; `None` when there is none to come.
    fn next(&self) -> Option<Tell> {
        let kept = self.kept();
        let nothing = |kept: &mut Kept| kept.tells.is_empty() && !kept.over;
        let kept = self.changed.wait_while(kept, nothing);
        kept.unwrap_or_else(PoisonError::into_inner)
            .tells
            .pop_front()
    }

    fn close(&self) {
        self.kept().over = true;
        self.changed.notify_one();
    }

    fn drop_all(&self) {
        self.kept().tells.clear();
        self.close();
    }
}

/// Whether nobody misses `old`, that was not read yet, once there is `new`.
fn says_again(new: &Tell, old: &Tell) -> bool {
    match (new, old) {
        (Tell::Lists(_), Tell::Lists(_)) | (Tell::Found(_), Tell::Found(_)) => true,
        (Tell::Bytes { package, .. }, Tell::Bytes { package: of, .. }) => package == of,
        (Tell::Warning(_) | Tell::Again(_), _) => new == old,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use ferro_messages::{Found, Lists, Step};

    use super::*;

    fn heard(input: impl Read) -> Vec<String> {
        let (to, heard) = channel();
        listen(input, &to);
        drop(to);
        let heard = heard.iter().map(|heard| match heard {
            Heard::Ask(ask) => format!("{ask:?}"),
            Heard::Wrong(why) => format!("wrong: {why}"),
            Heard::Over => "over".to_owned(),
            Heard::Failed(error) => format!("failed: {:?}", error.kind()),
        });
        heard.collect()
    }

    /// One of which nothing can be read, nor written.
    struct Broken(io::ErrorKind);

    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
    }

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(self.0.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_pipe_that_fails_does_not_pass_for_one_that_is_closed() {
        let why = io::ErrorKind::WouldBlock;
        let input = (&b"\"lists\"\n\"li"[..]).chain(Broken(why));
        assert_eq!(heard(input), ["Lists", "failed: WouldBlock"]);

        let dir = ferro_testkit::TempDir::new("session-broken");
        let paths = Paths::at(dir.path());
        let served = Pipe::default().serve(&paths, Broken(why), io::sink());
        assert_eq!(served.unwrap_err().kind(), why);
        // The pipe of what is asked stays open: only the answer fails.
        let serve = |fails| {
            let (input, mut asks) = io::pipe().unwrap();
            asks.write_all(b"\"hello\"\n").unwrap();
            Pipe::default().serve(&paths, input, Broken(fails))
        };
        assert_eq!(serve(why).unwrap_err().kind(), why);
        serve(io::ErrorKind::BrokenPipe).unwrap();
    }

    #[test]
    fn a_line_that_is_no_message_is_said_to_be_and_the_next_one_is_read() {
        let mut input = b"\"lists\"\r\n\n  \n{\"run\":\"\x1b[2J\"}\n\"li\xffsts\"\n[[[\n".to_vec();
        input.extend(b"{\"go\":{\"plan\":-1}}\n\0\n");
        input.extend([b'['; 2000]);
        input.extend(b"\n\"retry\"\n\"stop\"");
        let heard = heard(&input[..]);
        let wrong = heard.iter().filter_map(|h| h.strip_prefix("wrong: "));
        let wrong: Vec<&str> = wrong.collect();
        assert_eq!(wrong.len(), 6, "{heard:#?}");
        assert!(wrong[0].contains("unknown variant `run`"), "{heard:#?}");
        // What cuts a line cuts what it asks.
        assert_eq!(
            (&*heard[0], &heard[7..]),
            ("Lists", ["Retry", "over"].map(str::to_owned).as_slice())
        );
    }

    #[test]
    fn a_line_that_never_ends_is_refused_once_and_not_kept() {
        // The end comes, for the test to have one.
        let endless = io::repeat(b'"').take(50_000_000);
        let long = "wrong: the line is longer than 64 KB";
        assert_eq!(heard(endless), [long, "over"]);
        // What follows it is read.
        let mut input = vec![b'x'; 3 * LONGEST as usize];
        input.extend(b"\n\"lists\"\n");
        assert_eq!(heard(&input[..]), [long, "Lists", "over"]);
        // The longest one is read as well.
        let mut text = "a".repeat(LONGEST as usize);
        let ask = |text: &str| format!("{{\"search\":{{\"number\":1,\"text\":\"{text}\"}}}}\n");
        text.truncate(LONGEST as usize - ask("").len());
        assert!(heard(ask(&text).as_bytes())[0].starts_with("Search"));
        assert_eq!(heard(ask(&(text + "a")).as_bytes()), [long, "over"]);
    }

    fn step(package: &str, step: Step) -> Tell {
        let package = package.to_owned();
        Tell::Step { package, step }
    }

    fn bytes(package: &str, received: u64) -> Tell {
        Tell::Bytes {
            package: package.to_owned(),
            received,
            total: None,
        }
    }

    #[test]
    fn what_is_said_again_is_kept_once_until_it_is_read() {
        let unread = Unread::default();
        let found = |number| {
            Tell::Found(Found {
                number,
                ..Found::default()
            })
        };
        let lists = |complete| {
            Tell::Lists(Lists {
                complete,
                ..Lists::default()
            })
        };
        let warning = |text: &str| Tell::Warning(text.to_owned());
        for tell in [
            warning("one"),
            lists(false),
            found(1),
            step("a", Step::Download),
        ] {
            assert!(unread.push(tell));
        }
        for received in 0..50_000 {
            assert!(unread.push(bytes("a", received)) && unread.push(bytes("b", received)));
        }
        for tell in [
            step("a", Step::Install),
            lists(true),
            warning("two"),
            warning("one"),
            found(2),
        ] {
            assert!(unread.push(tell));
        }
        unread.close();
        let told: Vec<Tell> = std::iter::from_fn(|| unread.next()).collect();
        let expected = [
            step("a", Step::Download),
            bytes("a", 49_999),
            bytes("b", 49_999),
            step("a", Step::Install),
            lists(true),
            warning("two"),
            warning("one"),
            found(2),
        ];
        assert_eq!(told, expected);
    }

    #[test]
    fn what_nobody_reads_is_not_kept_for_ever() {
        let unread = Unread::default();
        for _ in 0..UNREAD {
            assert!(unread.push(step("a", Step::Verify)));
        }
        assert!(!unread.push(step("a", Step::Verify)));
        assert!(!unread.push(step("a", Step::Verify)));
        assert_eq!(unread.next(), None);
        assert_eq!(unread.kept().tells.len(), 0);
    }

    #[test]
    fn nothing_that_a_terminal_obeys_gets_through() {
        let unread = Unread::default();
        let text = "red \x1b[31m\u{202e}\u{9b}2J\tand\na line, é";
        unread.push(Tell::Warning(text.to_owned()));
        unread.push(step("a\x07", Step::Verify));
        unread.close();
        let mut written = Vec::new();
        write(&unread, &mut written).unwrap();
        assert_eq!(
            String::from_utf8(written).unwrap(),
            "{\"warning\":\"red  [31m  2J and\\na line, é\"}\n\
             {\"step\":{\"package\":\"a \",\"step\":\"verify\"}}\n"
        );
    }
}
