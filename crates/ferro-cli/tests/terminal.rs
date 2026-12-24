//! What `ferro` shows on a terminal.

#![allow(clippy::unwrap_used)]

use std::fs::File;
use std::io::Read;
use std::os::unix::ffi::OsStringExt;
use std::process::Command;

use ferro_testkit::{TempDir, TestServer, publish_tool};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

/// Runs `command` on a terminal, and calls `at` with all it has shown each time there is
/// more.
fn on_a_terminal(mut command: Command, mut at: impl FnMut(&str)) -> String {
    let ours = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&ours).unwrap();
    unlockpt(&ours).unwrap();
    let name = ptsname(&ours, Vec::new()).unwrap().into_bytes();
    let theirs = File::options()
        .read(true)
        .write(true)
        .open(std::ffi::OsString::from_vec(name))
        .unwrap();
    command.stdin(theirs.try_clone().unwrap());
    command.stdout(theirs.try_clone().unwrap()).stderr(theirs);
    let mut child = command.spawn().unwrap();
    // It keeps the terminal, whose end would never come.
    drop(command);
    let (mut ours, mut shown, mut some) = (File::from(ours), Vec::new(), [0; 4096]);
    // Once nobody writes there: an error on Linux, nothing more to read elsewhere.
    while let Ok(count @ 1..) = ours.read(&mut some) {
        shown.extend_from_slice(&some[..count]);
        at(&String::from_utf8_lossy(&shown));
    }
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
        let shown = on_a_terminal(command, |shown| {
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
