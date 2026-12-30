//! `ferro session`, as another program talks to it: through its pipes.

#![allow(clippy::unwrap_used)]

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use ferro_session::messages::{
    Ask, Card, Change, End, Hello, How, Id, Kind, Lists, PROTOCOL, Reason, Source, Step, Tell,
    Trouble, Want, What,
};
use ferro_testkit::{Entry, TempDir, TestServer, publish_source, publish_tool};
use serde_json::Value;

/// Longer than anything takes: it is wrong before.
const LONG: Duration = Duration::from_secs(60);

struct World {
    dir: TempDir,
    server: TestServer,
}

impl World {
    fn new() -> World {
        ferro_testkit::hear_ctrl_c();
        let world = World {
            dir: TempDir::new("cli-session"),
            server: TestServer::start(),
        };
        let paths = ferro_config::Paths::at(world.home());
        paths.ensure().unwrap();
        world
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("ferro")
    }

    fn registry(&self) -> PathBuf {
        self.home().join("registries/test")
    }

    fn publish(&self, name: &str, needs: &[&str]) -> PathBuf {
        let registries = self.home().join("registries");
        publish_tool(&self.server, &registries, "test", name, "1.0.0", needs)
    }

    fn set(&self, config: &str) {
        std::fs::write(self.home().join("config.toml"), config).unwrap();
    }

    fn surrounded(&self, mut command: Command) -> Command {
        command
            .env("FERRO_HOME", self.home())
            .env("HOME", self.dir.path())
            .env_remove("XDG_CONFIG_HOME")
            .env("FERRO_HOMEBREW", "0")
            .env("LC_ALL", "fr_FR.UTF-8")
            .env("NO_COLOR", "1");
        command
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command.args(args);
        self.surrounded(command)
    }

    fn ferro(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn installed(&self) -> Vec<String> {
        let list: Value = serde_json::from_slice(&self.ferro(&["list", "--json"]).stdout).unwrap();
        let names = list.as_array().unwrap().iter();
        names
            .map(|p| p["name"].as_str().unwrap().to_owned())
            .collect()
    }

    fn is_sound(&self) {
        let output = self.ferro(&["verify"]);
        assert!(output.status.success(), "{output:?}");
    }

    fn talk(&self) -> Talk {
        Talk::with(self.command(&["session"]))
    }
}

/// A session, and what it told.
struct Talk {
    child: Child,
    asks: Option<ChildStdin>,
    told: Receiver<Tell>,
    heard: Vec<Tell>,
}

impl Talk {
    fn with(command: Command) -> Talk {
        Talk::after(None, command)
    }

    /// `first`: the line before the messages.
    fn after(first: Option<&'static str>, command: Command) -> Talk {
        let (mut talk, told) = Talk::unread(command);
        let (to, heard) = channel();
        std::thread::spawn(move || {
            let mut lines = BufReader::new(told).lines().map(Result::unwrap);
            if let Some(first) = first {
                lines.find(|line| line == first).unwrap();
            }
            for line in lines {
                let tell = serde_json::from_str(&line);
                // Said, and the test hears nothing more.
                let tell = tell.unwrap_or_else(|e| panic!("no message: {e}: {line}"));
                if to.send(tell).is_err() {
                    return;
                }
            }
        });
        talk.told = heard;
        talk
    }

    /// One whose messages nobody reads.
    fn unread(mut command: Command) -> (Talk, std::process::ChildStdout) {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let told = child.stdout.take().unwrap();
        let talk = Talk {
            asks: child.stdin.take(),
            child,
            told: channel().1,
            heard: Vec::new(),
        };
        (talk, told)
    }

    fn write(&mut self, line: &[u8]) {
        let asks = self.asks.as_mut().unwrap();
        asks.write_all(line)
            .and_then(|()| asks.write_all(b"\n"))
            .unwrap();
    }

    fn ask(&mut self, ask: &Ask) {
        self.write(serde_json::to_string(ask).unwrap().as_bytes());
    }

    /// Waits for what `wanted` recognises.
    fn until<T>(&mut self, mut wanted: impl FnMut(&Tell) -> Option<T>) -> T {
        let end = Instant::now() + LONG;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let told = self.told.recv_timeout(left);
            let told = told.unwrap_or_else(|e| panic!("{e}: {:#?}", self.heard));
            let found = wanted(&told);
            self.heard.push(told);
            if let Some(found) = found {
                return found;
            }
        }
    }

    fn lists(&mut self) -> Lists {
        self.ask(&Ask::Lists);
        self.until(|told| match told {
            Tell::Lists(lists) => Some(lists.clone()),
            _ => None,
        })
    }

    fn plan(&mut self, want: Want) -> (u64, Card) {
        self.ask(&Ask::Plan(want));
        self.until(|told| match told {
            Tell::Plan { number, card } => Some((*number, card.clone())),
            Tell::Trouble(_) | Tell::End(_) => panic!("{told:?}"),
            _ => None,
        })
    }

    fn trouble(&mut self) -> Trouble {
        self.until(|told| match told {
            Tell::Trouble(trouble) => Some(trouble.clone()),
            Tell::Plan { .. } | Tell::End(_) => panic!("{told:?}"),
            _ => None,
        })
    }

    /// Agrees to it as soon as it is shown.
    fn go(&mut self, want: Want) -> Card {
        let (plan, card) = self.plan(want);
        self.ask(&Ask::Go { plan });
        card
    }

    fn end(&mut self) -> End {
        self.until(|told| match told {
            Tell::End(end) => Some(end.clone()),
            Tell::Trouble(_) | Tell::Plan { .. } => panic!("{told:?}"),
            _ => None,
        })
    }

    /// Waits for `package` to begin to be put in place.
    fn installs(&mut self, package: &str) {
        self.until(|told| match told {
            Tell::Step { package: of, step } => {
                (*step == Step::Install && of == package).then_some(())
            }
            _ => None,
        });
    }

    /// Closes the pipe of what is asked; how it ended, and what it said beside the messages.
    fn leave(&mut self) -> (ExitStatus, String) {
        self.asks = None;
        self.ended()
    }

    fn ended(&mut self) -> (ExitStatus, String) {
        let begun = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            if begun.elapsed() > LONG {
                self.child.kill().unwrap();
                panic!("it is still there: {:#?}", self.heard);
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let said = std::io::read_to_string(self.child.stderr.take().unwrap()).unwrap();
        (status, said)
    }

    /// The same, when nothing is to be said.
    fn leaves(&mut self) {
        let (status, said) = self.leave();
        assert!(status.success() && said.is_empty(), "{status}: {said}");
    }
}

fn own(name: &str) -> Id {
    Id {
        name: name.to_owned(),
        source: Source::Ferro,
        kind: Kind::Package,
    }
}

fn names(changes: &[Change]) -> Vec<&str> {
    changes
        .iter()
        .map(|change| change.id.name.as_str())
        .collect()
}

/// Waits for something that is about to happen.
#[track_caller]
fn wait(what: &str, mut happened: impl FnMut() -> bool) {
    let start = Instant::now();
    while !happened() {
        assert!(start.elapsed() < LONG, "{what}: never");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_package_is_found_shown_installed_and_removed() {
    let world = World::new();
    world.publish("base", &[]);
    world.publish("app", &["base"]);
    let mut talk = world.talk();
    talk.ask(&Ask::Hello);
    let hello = talk.until(|told| match told {
        Tell::Hello(hello) => Some(hello.clone()),
        _ => None,
    });
    let languages = hello.languages.clone();
    let expected = Hello {
        protocol: PROTOCOL,
        version: ferro_core::VERSION.to_owned(),
        home: world.home().display().to_string(),
        languages: hello.languages.clone(),
    };
    assert_eq!(hello, expected);
    // Those of the settings, on macOS.
    if cfg!(target_os = "linux") {
        assert_eq!(languages, ["fr-FR"]);
    }
    assert_eq!(talk.lists().installed, []);
    let text = "ap".to_owned();
    talk.ask(&Ask::Search { number: 4, text });
    let found = talk.until(|told| match told {
        Tell::Found(found) => Some(found.clone()),
        _ => None,
    });
    assert_eq!((found.number, &found.rows[0].id), (4, &own("app")));

    let card = talk.go(Want::Install(own("app")));
    assert_eq!(names(&card.changes), ["base", "app"]);
    let end = talk.end();
    assert_eq!(end.done, card.changes, "{end:?}");
    // Another command sees it, and what it does is seen.
    assert_eq!(world.installed(), ["app", "base"]);
    assert!(world.ferro(&["pin", "base"]).status.success());
    let lists = talk.lists();
    assert_eq!(lists.installed[1].notes[0].what, What::Pinned);
    talk.go(Want::Remove(own("app")));
    assert_eq!(names(&talk.end().done), ["app"]);
    assert_eq!(world.installed(), ["base"]);
    talk.leaves();
}

#[test]
fn what_is_no_message_is_answered_and_the_session_goes_on() {
    let world = World::new();
    let mut talk = world.talk();
    let mut wrong = |line: &[u8], why: &str| {
        talk.write(line);
        let told = talk.until(|told| match told {
            Tell::NotUnderstood(why) => Some(why.clone()),
            _ => None,
        });
        assert!(told.contains(why), "{told}");
    };
    wrong(b"hello?", "expected value");
    wrong(b"{\"run\": \"rm -rf /\"}", "unknown variant `run`");
    wrong(b"{\"plan\": {\"install\": \"jq\"}}", "invalid type");
    wrong(b"\"\xff\xfe\"", "unicode");
    wrong(&vec![b'a'; 5_000_000], "longer than 64 KB");
    // Of a later version, a field that this one does not know.
    talk.write(br#"{"search": {"number": 2, "text": "", "within": ["names"]}}"#);
    talk.until(|told| matches!(told, Tell::Found(found) if found.number == 2).then_some(()));
    talk.leaves();
}

/// A formula says where what it installs comes from. The file of one is not a package that a
/// registry has, and would be shown as if it were.
#[test]
fn the_file_of_a_formula_is_not_installed_from_here() {
    let world = World::new();
    let file = world.publish("app", &[]);
    let here = world.dir.path().join("here");
    std::fs::create_dir(&here).unwrap();
    for name in ["mine.toml", "app"] {
        std::fs::rename(&file, here.join(name)).unwrap();
        std::fs::copy(here.join(name), &file).unwrap();
    }
    let mut command = world.command(&["session"]);
    command.current_dir(&here);
    let mut talk = Talk::with(command);
    let whole = here.join("mine.toml").display().to_string();
    for name in [&whole, "mine.toml", "./mine.toml", "../here/mine.toml"] {
        talk.ask(&Ask::Plan(Want::Install(own(name))));
        let trouble = talk.trouble();
        assert!(trouble.text.contains("is a file"), "{trouble:?}");
        // Nowhere else is it one either.
        for want in [Want::Upgrade, Want::Remove] {
            talk.ask(&Ask::Plan(want(own(name))));
            talk.trouble();
        }
    }
    // The path of one is nothing in Homebrew's catalog; and a file named as a package is not
    // taken for it.
    let id = Id {
        source: Source::Homebrew,
        ..own(&whole)
    };
    talk.ask(&Ask::Plan(Want::Install(id)));
    talk.trouble();
    let (_, card) = talk.plan(Want::Install(own("app")));
    assert_eq!(card.command, "ferro install app");
    talk.leaves();
    assert!(world.installed().is_empty());
}

/// Some programs give pipes that do not wait: what they ask later is read all the same, and
/// what they do not read yet is kept.
#[test]
fn pipes_that_do_not_wait_are_waited_for() {
    use rustix::fs::{OFlags, fcntl_setfl};
    let world = World::new();
    let (input, mut asks) = std::io::pipe().unwrap();
    let (told, output) = std::io::pipe().unwrap();
    fcntl_setfl(&input, OFlags::NONBLOCK).unwrap();
    fcntl_setfl(&output, OFlags::NONBLOCK).unwrap();
    let mut command = world.command(&["session"]);
    let mut session = command.stdin(input).stdout(output).spawn().unwrap();
    // The ends that it was given are its own now.
    drop(command);
    let mut told = BufReader::new(told);
    let mut line = String::new();
    asks.write_all(b"\"hello\"\n").unwrap();
    told.read_line(&mut line).unwrap();
    assert!(line.contains("\"hello\""), "{line}");
    // It had nothing more to read, and now has more to say than a pipe holds.
    let many = 5_000;
    asks.write_all("?\n".repeat(many).as_bytes()).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    asks.write_all(b"\"hello\"\n").unwrap();
    drop(asks);
    let lines = told.lines().map(Result::unwrap).count();
    assert_eq!(lines, many + 1);
    assert!(session.wait().unwrap().success());
}

/// One that cannot be opened is no reason to say nothing.
#[test]
fn an_installation_that_cannot_be_opened_is_told_in_messages() {
    let world = World::new();
    world.set("[future]\nthis = \"is not written so\"\n[download\n");
    let mut talk = world.talk();
    talk.ask(&Ask::Hello);
    talk.until(|told| matches!(told, Tell::Hello(_)).then_some(()));
    let file = "config.toml";
    talk.ask(&Ask::Lists);
    talk.until(|told| matches!(told, Tell::Warning(text) if text.contains(file)).then_some(()));
    talk.ask(&Ask::Plan(Want::UpgradeAll));
    talk.until(|told| match told {
        Tell::Trouble(trouble) => trouble.text.contains(file).then_some(()),
        _ => None,
    });
    // Put right, it is read again.
    world.set("");
    assert_eq!(talk.lists().installed, []);
    talk.leaves();
}

#[test]
fn lists_and_searches_are_answered_during_an_installation_that_stops_when_asked() {
    let world = World::new();
    world.publish("one", &[]);
    world.publish("two", &["one"]);
    world.set("[download]\nparallel = 1\n");
    let path = "/two-1.0.0.tar.gz";
    world.server.hold_after(path, 100);
    let mut talk = world.talk();
    talk.go(Want::Install(own("two")));
    let part = |told: &Tell| match told {
        Tell::Bytes {
            package, received, ..
        } => (package == "two" && *received > 0).then_some(()),
        _ => None,
    };
    talk.until(part);
    assert_eq!(talk.lists().installed.len(), 1);
    let text = "tw".to_owned();
    talk.ask(&Ask::Search { number: 1, text });
    talk.until(|told| {
        matches!(told, Tell::Found(found) if found.rows[0].id == own("two")).then_some(())
    });
    talk.ask(&Ask::Stop);
    let end = talk.end();
    assert!(end.stopped, "{end:?}");
    assert_eq!(
        (names(&end.done), names(&end.left)),
        (vec!["one"], vec!["two"])
    );
    world.server.release(path);
    talk.go(Want::Install(own("two")));
    assert_eq!(names(&talk.end().done), ["two"]);
    talk.leaves();
}

#[test]
fn another_ferro_is_waited_for_until_it_is_done_or_not() {
    let world = World::new();
    world.publish("app", &[]);
    let lock = File::create(ferro_config::Paths::at(world.home()).lock_file()).unwrap();
    lock.lock().unwrap();
    let waiting = |told: &Tell| matches!(told, Tell::Waiting).then_some(());
    let mut talk = world.talk();
    talk.go(Want::Install(own("app")));
    talk.until(waiting);
    talk.ask(&Ask::Stop);
    assert!(talk.end().stopped);
    talk.go(Want::Install(own("app")));
    talk.until(waiting);
    lock.unlock().unwrap();
    assert_eq!(names(&talk.end().done), ["app"]);

    // Left while it waits, it does not.
    lock.lock().unwrap();
    talk.go(Want::Remove(own("app")));
    talk.until(waiting);
    talk.leaves();
    lock.unlock().unwrap();
    assert_eq!(world.installed(), ["app"]);
}

/// Several packages, each needing the one before, downloaded one after the other.
fn many(world: &World, count: usize) -> Vec<String> {
    world.set("[download]\nparallel = 1\n");
    let all: Vec<String> = (0..count).map(|n| format!("p{n:02}")).collect();
    for (at, name) in all.iter().enumerate() {
        let needs: Vec<&str> = all[..at].last().map(String::as_str).into_iter().collect();
        world.publish(name, &needs);
    }
    all
}

/// The installation goes no further than before `package`, however long a test takes to act.
fn hold(world: &World, package: &str) -> String {
    let path = format!("/{package}-1.0.0.tar.gz");
    world.server.hold_after(&path, 100);
    path
}

#[test]
fn left_during_an_installation_it_finishes_a_package_and_frees_the_rest() {
    let world = World::new();
    let all = many(&world, 12);
    let held = hold(&world, "p08");
    let mut talk = world.talk();
    talk.go(Want::Install(own("p11")));
    talk.installs("p03");
    let (status, said) = talk.leave();
    assert!(status.success() && said.is_empty(), "{status}: {said}");
    let end = talk.end();
    assert!(end.stopped && end.troubles.is_empty(), "{end:?}");
    // Those that were begun, and no other.
    let done = names(&end.done);
    assert!((4..9).contains(&done.len()), "{done:?}");
    assert_eq!(done, all[..done.len()]);
    assert_eq!(world.installed(), done);
    world.is_sound();
    // Nobody holds it.
    world.server.release(&held);
    assert!(world.ferro(&["install", "p11"]).status.success());
    assert_eq!(world.installed(), all);
}

/// The same when what is told is not read any more, and the pipe of what is asked stays open.
#[test]
fn when_what_it_tells_is_read_no_more_it_leaves() {
    let world = World::new();
    many(&world, 12);
    let held = hold(&world, "p08");
    let (mut talk, told) = Talk::unread(world.command(&["session"]));
    talk.ask(&Ask::Plan(Want::Install(own("p11"))));
    let mut told = BufReader::new(told);
    told.read_line(&mut String::new()).unwrap();
    talk.ask(&Ask::Go { plan: 1 });
    let mut line = String::new();
    while !line.contains("\"install\"") {
        line.clear();
        assert!(told.read_line(&mut line).unwrap() > 0, "it left already");
    }
    drop(told);
    // It may have told all it has to before that, and be waiting for what is held.
    talk.ask(&Ask::Hello);
    let (status, said) = talk.ended();
    assert!(status.success() && said.is_empty(), "{status}: {said}");
    let installed = world.installed();
    assert!((1..9).contains(&installed.len()), "{installed:?}");
    world.is_sound();
    world.server.release(&held);
    assert!(world.ferro(&["install", "p11"]).status.success());

    // With nothing going on, the first message that nobody can read is enough.
    let (mut talk, told) = Talk::unread(world.command(&["session"]));
    drop(told);
    talk.ask(&Ask::Hello);
    let (status, said) = talk.ended();
    assert!(status.success() && said.is_empty(), "{status}: {said}");
}

/// It is there, and does not read: a window that hangs, or that is asleep.
#[test]
fn an_installation_does_not_wait_for_whoever_does_not_read() {
    let world = World::new();
    let all = many(&world, 10);
    let (mut talk, told) = Talk::unread(world.command(&["session"]));
    talk.ask(&Ask::Plan(Want::Install(own("p09"))));
    let mut told = BufReader::new(told);
    told.read_line(&mut String::new()).unwrap();
    // More than any pipe holds.
    talk.write("?\n".repeat(5_000).as_bytes());
    talk.ask(&Ask::Go { plan: 1 });
    wait("the installation", || world.installed() == all);
    // It holds nothing: another one works.
    world.publish("other", &[]);
    let other = || world.ferro(&["install", "other"]).status.success();
    wait("the lock", other);
    // Read again, it is all there.
    let end = told
        .by_ref()
        .lines()
        .map(Result::unwrap)
        .find(|line| line.contains("\"end\""));
    let end: Tell = serde_json::from_str(&end.unwrap()).unwrap();
    assert!(
        matches!(&end, Tell::End(end) if names(&end.done) == all),
        "{end:?}"
    );

    // Not read for ever, it leaves by itself, although nobody told it to.
    let lines = "?\n".repeat(20_000);
    let _ = talk.asks.as_mut().unwrap().write_all(lines.as_bytes());
    let (status, said) = talk.ended();
    assert!(status.success() && said.is_empty(), "{status}: {said}");
    world.is_sound();
}

#[test]
fn killed_at_any_moment_it_leaves_what_the_next_one_puts_right() {
    let world = World::new();
    let all = many(&world, 24);
    let mut pauses = [0, 1, 3, 7, 13, 21].into_iter();
    loop {
        let mut talk = world.talk();
        let (plan, card) = talk.plan(Want::Install(own("p23")));
        let Some(pause) = pauses.next() else {
            talk.ask(&Ask::Go { plan });
            let end = talk.end();
            assert!(end.troubles.is_empty() && end.left.is_empty(), "{end:?}");
            talk.leaves();
            break;
        };
        let first = card.changes.first().unwrap();
        assert!(matches!(first.how, How::Install { .. }), "{first:?}");
        let name = first.id.name.clone();
        // Killed late, it has not done all of it.
        let held = hold(&world, &card.changes[3].id.name);
        talk.ask(&Ask::Go { plan });
        talk.installs(&name);
        std::thread::sleep(Duration::from_millis(pause));
        talk.child.kill().unwrap();
        assert_eq!(talk.child.wait().unwrap().signal(), Some(9));
        world.server.release(&held);
    }
    assert_eq!(world.installed(), all);
    world.is_sound();
}

/// What the harness of the tests writes is before this line.
const BEGINS: &str = "=== session ===";

/// The managers of services, systemd's and launchd's. They write where they can, and note
/// what they can read.
const MANAGER: &str = r#"#!/bin/sh
at="$(dirname "$0")"
cat >> "$at/read"
echo noise >&2
case "$2" in
  is-system-running) echo running ;;
  restart | start) : > "$at/on" ;;
  disable | stop) rm -f "$at/on" ;;
  is-active) if [ -e "$at/on" ]; then echo active; else echo inactive; exit 3; fi ;;
  show) if [ -e "$at/on" ]; then echo ActiveState=active; echo MainPID=42
    else echo ActiveState=inactive; fi ;;
  *) case "$1" in
    bootstrap) : > "$at/on" ;;
    bootout) rm -f "$at/on" ;;
    print) case "$2" in
      # The session of the user, which is there without any service.
      gui/*/*) if [ -e "$at/on" ]; then echo "	state = running"; else exit 113; fi ;;
    esac ;;
  esac ;;
esac
"#;

impl World {
    /// With a package that has a service, and one that is built from source by something
    /// that writes and reads all it can.
    fn whole() -> World {
        let world = World::new();
        let bin = world.dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        for name in ["systemctl", "launchctl"] {
            std::fs::write(bin.join(name), MANAGER).unwrap();
            let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
            std::fs::set_permissions(bin.join(name), mode).unwrap();
        }
        let daemon = world.publish("daemon", &[]);
        let mut formula = std::fs::read_to_string(&daemon).unwrap();
        formula.push_str("\n[service]\ncommand = [\"daemon\"]\n");
        std::fs::write(&daemon, formula).unwrap();
        world.set("[build]\nsandbox = \"auto\"\n");
        let makefile = "all:\n\techo noise; echo noise >&2; cat > read\n\tmkdir out\n\t\
                        if [ -s read ]; then exit 9; fi\n\t\
                        printf '#!/bin/sh\\necho built\\n' > out/built; chmod +x out/built\n";
        publish_source(
            &world.server,
            &world.registry(),
            ("built", "1.0.0"),
            &[(Entry::file("Makefile", makefile), 0)],
            "system = \"make\"",
            &["out/built"],
        );
        world
    }

    fn with_managers(&self, mut command: Command) -> Command {
        let path = std::env::var("PATH").unwrap_or_default();
        let bin = self.dir.path().join("bin");
        command.env("PATH", format!("{}:{path}", bin.display()));
        command
    }
}

#[test]
fn only_messages_are_written_and_nothing_else_reads_what_is_asked() {
    let world = World::whole();
    // The same, in a program that also does the rest beside it: builds, writes, and runs
    // others that do.
    let mut beside = Command::new(std::env::current_exe().unwrap());
    beside.args([
        "a_session_and_the_rest",
        "--exact",
        "--ignored",
        "--nocapture",
        "-q",
    ]);
    let beside = world.surrounded(beside);
    for command in [world.command(&["session", "--verbose"]), beside] {
        let is_beside = command.get_program() != env!("CARGO_BIN_EXE_ferro");
        let mut command = world.with_managers(command);
        if is_beside {
            let _ = world.ferro(&["uninstall", "daemon"]);
            command.env("FERRO_TEST_BESIDE", world.home());
        }
        // Any line that is no message ends the test, and so does any ask that is lost.
        let mut talk = Talk::after(is_beside.then_some(BEGINS), command);
        talk.go(Want::Install(own("daemon")));
        assert_eq!(names(&talk.end().done), ["daemon"]);
        for _ in 0..5 {
            for (want, running) in [
                (Want::Start(own("daemon")), true),
                (Want::Stop(own("daemon")), false),
            ] {
                talk.go(want);
                let end = talk.end();
                assert!(end.troubles.is_empty(), "{end:?}");
                assert_eq!(talk.lists().services[0].running, running);
            }
        }
        if is_beside {
            wait("the build", || {
                let lists = talk.lists();
                lists.installed.iter().any(|row| row.id == own("built"))
            });
        } else {
            // What it runs is to be read first: it is not built from here.
            talk.ask(&Ask::Plan(Want::Install(own("built"))));
            let trouble = talk.trouble();
            assert_eq!(trouble.reason, Reason::Build);
            assert_eq!(trouble.commands, ["ferro install built"]);
        }
        let warned = |told: &Tell| matches!(told, Tell::NotUnderstood(_) | Tell::Warning(_));
        assert!(!talk.heard.iter().any(warned), "{:#?}", talk.heard);
        let (status, _) = talk.leave();
        assert!(status.success(), "{status}");
    }
    let read = std::fs::read_to_string(world.dir.path().join("bin/read"));
    assert_eq!(read.unwrap(), "");
}

#[test]
#[ignore = "run by only_messages_are_written_and_nothing_else_reads_what_is_asked"]
fn a_session_and_the_rest() {
    use ferro_core::{Ferro, InstallOptions, Silent, Target};
    let paths = ferro_config::Paths::at(std::env::var_os("FERRO_TEST_BESIDE").unwrap());
    println!("{BEGINS}");
    let (input, output) = ferro_platform::take_pipes().unwrap();
    let served = std::thread::spawn({
        let paths = paths.clone();
        move || ferro_session::Pipe::default().serve(&paths, input, output)
    });
    let noise = || {
        println!("noise");
        // With what this one has.
        let status = Command::new("/bin/sh")
            .args(["-c", "echo noise; if [ -n \"$(cat)\" ]; then exit 9; fi"])
            .status();
        assert!(status.unwrap().success());
    };
    noise();
    let target = [Target::parse("built").unwrap()];
    let built = loop {
        let mut ferro = Ferro::open(paths.clone()).unwrap();
        let plan = ferro
            .plan_install(&target, InstallOptions::default())
            .unwrap();
        assert_eq!(plan.builds().count(), 1);
        match ferro.install(&plan, &mut Silent) {
            Err(ferro_core::Error::Busy) => std::thread::sleep(Duration::from_millis(20)),
            built => break built,
        }
    };
    assert_eq!(built.unwrap()[0].name, "built");
    noise();
    served.join().unwrap().unwrap();
}

/// What an engine warns of travels as a message, and so does the text of others: without what
/// is not seen. (One that a terminal obeys makes the formula refused.)
#[test]
fn warnings_are_messages_and_the_text_of_others_is_only_text() {
    let world = World::new();
    let formula = world.publish("app", &[]);
    let text = std::fs::read_to_string(&formula).unwrap();
    let text = text.replace("The app tool", "The \\u200bapp\\u2060 tool\\u00ad");
    std::fs::write(&formula, text).unwrap();
    let broken = world.registry().join("formulas/bad");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("bad-1.0.0.toml"), "schema = ").unwrap();
    let mut talk = world.talk();
    talk.lists();
    let warned = |told: &Tell| matches!(told, Tell::Warning(text) if text.contains("bad-1.0.0"));
    assert!(talk.heard.iter().any(warned), "{:#?}", talk.heard);
    let text = "app".to_owned();
    talk.ask(&Ask::Search { number: 1, text });
    let about = talk.until(|told| match told {
        Tell::Found(found) => Some(found.rows[0].about.clone()),
        _ => None,
    });
    assert_eq!(about, "The  app  tool ");
    talk.leaves();
}

/// A window can be started from a terminal: Ctrl+C there ends the window, and the session as
/// the window leaves it, not in the middle of something.
#[test]
fn ctrl_c_in_the_terminal_of_the_window_is_not_for_the_session() {
    let world = World::new();
    let mut window = Command::new("sleep");
    let mut window = window.arg("600").process_group(0).spawn().unwrap();
    let mut session = world.command(&["session"]);
    session.process_group(window.id().try_into().unwrap());
    let mut talk = Talk::with(session);
    talk.ask(&Ask::Hello);
    let hello = |told: &Tell| matches!(told, Tell::Hello(_)).then_some(());
    talk.until(hello);
    let group = format!("-{}", window.id());
    let sent = Command::new("kill")
        .args(["-s", "INT", "--", &group])
        .status();
    assert!(sent.unwrap().success());
    assert_eq!(window.wait().unwrap().signal(), Some(2));
    talk.ask(&Ask::Hello);
    talk.until(hello);
    talk.leaves();
}

#[test]
fn in_a_terminal_it_says_what_it_is_and_leaves() {
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
    let world = World::new();
    let ours = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&ours).unwrap();
    unlockpt(&ours).unwrap();
    let name = ptsname(&ours, Vec::new()).unwrap().into_string().unwrap();
    let theirs = File::options().read(true).write(true).open(name).unwrap();
    let (mut from_one, mut to_one) = (world.command(&["session"]), world.command(&["session"]));
    from_one.stdin(theirs.try_clone().unwrap());
    to_one.stdin(Stdio::null()).stdout(theirs);
    for mut command in [from_one, to_one] {
        let output = command.output().unwrap();
        let said = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1), "{said}");
        assert!(
            said.contains("`ferro session` is for programs") && said.contains("`ferro ui`"),
            "{said}"
        );
        assert!(output.stdout.is_empty());
    }
}
