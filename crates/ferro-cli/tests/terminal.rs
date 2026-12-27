//! What `ferro` shows on a terminal.

#![allow(clippy::unwrap_used)]

use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::process::Command;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use ferro_testkit::{TempDir, TestServer, publish_tool};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};

/// How large the terminals are: columns, then lines.
const SIZE: (u16, u16) = (60, 15);

/// Runs `command` on a terminal, and calls `at` with all it has shown each time there is
/// more, and with its keyboard.
fn on_a_terminal(mut command: Command, mut at: impl FnMut(&str, &mut File)) -> String {
    let ours = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&ours).unwrap();
    unlockpt(&ours).unwrap();
    let name = ptsname(&ours, Vec::new()).unwrap().into_bytes();
    let theirs = File::options()
        .read(true)
        .write(true)
        .open(std::ffi::OsString::from_vec(name))
        .unwrap();
    let size = Winsize {
        ws_col: SIZE.0,
        ws_row: SIZE.1,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    tcsetwinsize(&theirs, size).unwrap();
    command.stdin(theirs.try_clone().unwrap());
    command.stdout(theirs.try_clone().unwrap()).stderr(theirs);
    let mut child = command.spawn().unwrap();
    // One that waits for ever fails, with what it shows.
    let (ended, is_over) = std::sync::mpsc::channel::<()>();
    let id = rustix::process::Pid::from_child(&child);
    let watch = std::thread::spawn(move || {
        if is_over.recv_timeout(Duration::from_secs(60)) == Err(RecvTimeoutError::Timeout) {
            let _ = rustix::process::kill_process(id, rustix::process::Signal::KILL);
        }
    });
    // It keeps the terminal, whose end would never come.
    drop(command);
    let (mut ours, mut shown, mut some) = (File::from(ours), Vec::new(), [0; 4096]);
    let mut keys = ours.try_clone().unwrap();
    // Once nobody writes there: an error on Linux, nothing more to read elsewhere.
    while let Ok(count @ 1..) = ours.read(&mut some) {
        shown.extend_from_slice(&some[..count]);
        at(&String::from_utf8_lossy(&shown), &mut keys);
    }
    drop(ended);
    watch.join().unwrap();
    let shown = String::from_utf8(shown).unwrap();
    assert!(child.wait().unwrap().success(), "{shown}");
    shown
}

/// What is left on each line, the last thing written at a place being what is seen.
fn lines(shown: &str) -> Vec<String> {
    let seen = |line: &str| {
        let mut seen = Vec::new();
        for text in line.split('\r') {
            for (at, c) in text.chars().enumerate() {
                seen.resize(seen.len().max(at + 1), ' ');
                seen[at] = c;
            }
        }
        seen.into_iter().collect::<String>().trim_end().to_owned()
    };
    shown.lines().map(seen).collect()
}

#[test]
fn a_warning_takes_the_place_of_the_line_of_the_downloads() {
    for names in [&["one", "two"][..], &["one"]] {
        let (server, dir) = (TestServer::start(), TempDir::new("cli-terminal"));
        let home = dir.path().join("ferro");
        for name in names {
            let registries = home.join("registries");
            publish_tool(&server, &registries, "test", name, "1.0.0", &[]);
            // A part comes, then nothing until it is tried again.
            server.hold_after(&format!("/{name}-1.0.0.tar.gz"), 100);
        }
        std::fs::write(home.join("config.toml"), "[download]\ntimeout_secs = 1\n").unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .arg("install")
            .args(names)
            .env("FERRO_HOME", &home)
            .env("HOME", dir.path())
            .env("FERRO_HOMEBREW", "0")
            .env("NO_COLOR", "1");
        let shown = on_a_terminal(command, |shown, _| {
            if shown.contains("WARN") {
                for name in names {
                    server.release(&format!("/{name}-1.0.0.tar.gz"));
                }
            }
        });
        let before = shown.split("WARN").next().unwrap();
        let line = if names.len() > 1 { "%" } else { " MB" };
        assert!(before.contains(line), "{shown:?}");
        let lines = lines(&shown);
        let mut warnings = lines.iter().filter(|line| line.contains("WARN"));
        assert!(
            warnings.all(|line| line.starts_with(" WARN download failed")),
            "{lines:#?}"
        );
        // Nothing is left of the line itself.
        assert!(!lines.iter().any(|line| line.contains('%')), "{lines:#?}");
    }
}

/// It is asked about after it is shown, and not before.
#[test]
fn a_policy_is_followed_once_somebody_says_yes() {
    let dir = TempDir::new("cli-terminal");
    let home = dir.path().join("ferro");
    let (registry, key) = (dir.path().join("company"), dir.path().join("key"));
    std::fs::create_dir_all(registry.join("formulas")).unwrap();
    let rules = "[packages]\ndeny = [\"other\"]\n";
    std::fs::write(registry.join("formulas/RULES.policy"), rules).unwrap();
    let public = ferro_core::generate_key(&key).unwrap().to_string();
    ferro_core::sign_registry(&registry, &key, 30).unwrap();
    let ferro = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(args)
            .env("FERRO_HOME", &home)
            .env("HOME", dir.path())
            .env("FERRO_HOMEBREW", "0")
            .env("NO_COLOR", "1");
        command
    };
    let source = registry.to_str().unwrap();
    let added = ferro(&["tap", "add", "company", source, "--key", &public]);
    on_a_terminal(added, |_, _| {});
    let mut answers = ["y\n"].into_iter();
    let shown = on_a_terminal(ferro(&["policy", "follow", "company"]), |shown, keys| {
        if shown.contains("Follow it? [y/N]")
            && let Some(answer) = answers.next()
        {
            keys.write_all(answer.as_bytes()).unwrap();
        }
    });
    let (before, after) = shown.split_once("Follow it?").unwrap();
    assert!(before.contains("deny = [\"other\"]"), "{shown}");
    assert!(after.contains("that of company is followed"), "{shown}");
    assert!(home.join("policy/followed.json").exists());
}

/// What is on the screen once `shown` was written there: only what an interface uses, which
/// goes to a place and writes.
fn screen(shown: &str) -> String {
    let (columns, rows) = (usize::from(SIZE.0), usize::from(SIZE.1));
    let empty = vec![vec![' '; columns]; rows];
    let (mut screen, mut row, mut column) = (empty.clone(), 0, 0);
    let mut chars = shown.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => {
                if chars.next() != Some('[') {
                    continue;
                }
                let mut asked = String::new();
                let end = loop {
                    match chars.next() {
                        Some(c) if c.is_ascii_alphabetic() => break c,
                        Some(c) => asked.push(c),
                        None => break ' ',
                    }
                };
                match end {
                    'H' => {
                        let at = asked.split_once(';').unwrap_or(("1", "1"));
                        row = at.0.parse().unwrap_or(1) - 1;
                        column = at.1.parse().unwrap_or(1) - 1;
                    }
                    'J' => screen.clone_from(&empty),
                    // Another screen, for the interface alone.
                    'h' if asked == "?1049" => screen.clone_from(&empty),
                    _ => {}
                }
            }
            '\r' => column = 0,
            '\n' => row += 1,
            c => {
                if let Some(cell) = screen.get_mut(row).and_then(|row| row.get_mut(column)) {
                    *cell = c;
                }
                column += 1;
            }
        }
    }
    let lines = screen.iter().map(|line| line.iter().collect::<String>());
    lines.collect::<Vec<_>>().join("\n")
}

#[test]
fn the_interface_from_its_start_to_its_end() {
    let (server, dir) = (TestServer::start(), TempDir::new("cli-ui"));
    let home = dir.path().join("ferro");
    let registries = home.join("registries");
    let publish = |name: &str, version: &str, needs: &[&str]| {
        publish_tool(&server, &registries, "test", name, version, needs);
    };
    let ferro = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(args)
            .env("FERRO_HOME", &home)
            .env("HOME", dir.path())
            .env("FERRO_HOMEBREW", "0")
            .env("NO_COLOR", "1");
        command
    };
    publish("old", "1.0.0", &[]);
    assert!(
        ferro(&["install", "old"])
            .output()
            .unwrap()
            .status
            .success()
    );
    publish("old", "1.1.0", &[]);
    publish("base", "1.0.0", &[]);
    publish("app", "1.0.0", &["base"]);
    // The engine warns of this one each time it reads the registries.
    let bad = registries.join("test/formulas/bad");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::write(bad.join("bad-1.0.0.toml"), "schema = ").unwrap();
    for file in ["/app-1.0.0.tar.gz", "/old-1.1.0.tar.gz"] {
        server.hold_after(file, 100);
    }

    std::fs::write(home.join("config.toml"), "[ui]\ncolor = \"never\"\n").unwrap();
    // What is on the screen, then the keys that are pressed.
    let steps: [(&[&str], &str); 13] = [
        (
            &["[Updates 1]", "old", "1.0.0 → 1.1.0", "(w reads it)"],
            "ll/ap",
        ),
        (&["[Find]", "/ap_"], "p"),
        (&["search: app ─", "/app_"], "\ri"),
        // Enter refuses.
        (
            &["Install app?", "2 packages: app 1.0.0", ">[ Cancel ]"],
            "\r",
        ),
        (&["Cancelled. Nothing was changed."], "i"),
        (&["Install app?", "ferro install app"], "y"),
        (&["Downloading", "app", "Esc stop"], ""),
        (&["Done: base 1.0.0 installed, app 1.0.0 installed."], "h"),
        // `old` is still the one selected, below the two others.
        (&["[Installed 3]"], "k"),
        (&["needed by 1 · The base tool"], "h"),
        (&["[Updates 1]"], "u"),
        (&["Update old?", "↑ old 1.0.0 → 1.1.0"], "\t\r"),
        (&["Downloading", "old"], "\x03"),
    ];
    let mut steps = steps.into_iter().peekable();
    let mut command = ferro(&["ui"]);
    // The settings say it, and nothing else.
    command.env_remove("NO_COLOR").env("TERM", "xterm-256color");
    let shown = on_a_terminal(command, |shown, keys| {
        let screen = screen(shown);
        while let Some((_, pressed)) =
            steps.next_if(|(wanted, _)| wanted.iter().all(|text| screen.contains(text)))
        {
            keys.write_all(pressed.as_bytes()).unwrap();
            if pressed.is_empty() {
                server.release("/app-1.0.0.tar.gz");
            }
        }
    });
    assert!(
        steps.peek().is_none(),
        "{:?}\n{}",
        steps.peek(),
        screen(&shown)
    );
    // The terminal is given back, then it is said how it ended.
    let (inside, after) = shown.rsplit_once("\x1b[?1049l").unwrap();
    assert!(after.contains("Stopped. Nothing was changed."), "{after:?}");
    // Neither colors, nor a line that the engine wrote over the interface.
    assert!(
        !inside.contains(";5;") && !inside.contains(";2;"),
        "{inside:?}"
    );
    assert!(!inside.contains("WARN"), "{inside:?}");
    let list = ferro(&["list", "--json"]).output().unwrap();
    let list = String::from_utf8(list.stdout).unwrap();
    for package in ["app", "base", "1.0.0"] {
        assert!(list.contains(package), "{list}");
    }
    assert!(!list.contains("1.1.0"), "{list}");
}
