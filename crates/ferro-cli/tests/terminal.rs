//! What `ferro` shows on a terminal.

#![allow(clippy::unwrap_used)]

use std::fs::File;
use std::io::Write;
use std::process::Command;

use ferro_core::homebrew::cask::CaskEntry;
use ferro_core::homebrew::{Bottle, BrewFormula, Catalog, Index, Tag, store::Store};
use ferro_testkit::{Entry, TempDir, TestServer, publish_tool, sha256, tar_gz};
use pty::SIZE;

#[path = "support/pty.rs"]
mod pty;

/// Runs what is to go well: see [`pty::run`].
fn on_a_terminal(command: Command, at: impl FnMut(&str, &mut File)) -> String {
    let (shown, good) = ended_on_a_terminal(command, at);
    assert!(good, "{shown}");
    shown
}

/// The same, with whether it ended well.
fn ended_on_a_terminal(command: Command, at: impl FnMut(&str, &mut File)) -> (String, bool) {
    let (good, shown) = pty::run(command, at);
    (shown, good)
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

/// A package of FERRO, one of Homebrew, and an application that a program of its vendor
/// installs: this one is asked about once, before any of the three is there.
#[test]
fn all_is_accepted_before_anything_is_installed() {
    let runtime = || ferro_core::homebrew::runtime::missing_runtime().any();
    if cfg!(target_os = "linux") && runtime() {
        return;
    }
    let (server, dir) = (TestServer::start(), TempDir::new("cli-terminal"));
    let (home, prefix) = (dir.path().join("ferro"), dir.path().join("prefix"));
    let registries = home.join("registries");
    publish_tool(&server, &registries, "test", "mine", "1.0.0", &[]);
    let url = server.url("");
    let config = format!(
        "[homebrew]\nprefix = \"{}\"\napi = \"{url}\"\nbottles = \"{url}/bottles\"\n\
         taps = \"off\"\n[download]\nretries = 0\n",
        prefix.display(),
    );
    std::fs::write(home.join("config.toml"), config).unwrap();
    let bottle = tar_gz(&[Entry::bin("tool/1/bin/tool", "#!/bin/sh\n")]);
    let setup = "#!/bin/sh\necho \"$*\" >> \"$HOME/ran\"\n";
    let program = tar_gz(&[Entry::bin("setup.sh", setup)]);
    let (of_tool, of_app) = (sha256(&bottle), sha256(&program));
    server.serve(&format!("/bottles/tool/blobs/sha256:{of_tool}"), bottle);
    server.serve("/app.tar.gz", program);
    // It installs, and is run again once all is there.
    let setup = r#"{"installer": [{"script": {"executable": "setup.sh"}}]}"#;
    let after = r#"{"postflight_steps": [{"steps": [{"type": "run", "args": ["{{token}}", "$(id) b"],
        "command": {"base": "staged_path", "path": "setup.sh"}}]}]}"#;
    let mut catalog = Catalog {
        generated_at: 1_798_070_400,
        homebrew_version: "7.0.0".into(),
        formulas: vec![BrewFormula {
            name: "tool".into(),
            version: "1".into(),
            bottle: Some(Bottle {
                sha256: of_tool,
                cellar: ":any".into(),
                tag: None,
            }),
            ..BrewFormula::default()
        }],
        casks: vec![CaskEntry {
            token: "app".into(),
            version: "1".into(),
            urls: vec![server.url("/app.tar.gz")],
            sha256: Some(of_app),
            artifacts: [setup, after]
                .map(|text| serde_json::from_str(text).unwrap())
                .to_vec(),
            ..CaskEntry::default()
        }],
        ..Catalog::default()
    };
    let ferro = ferro_core::Ferro::open(ferro_config::Paths::at(home.clone())).unwrap();
    let macos = Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
    let tag = Tag::of(ferro.platform(), macos.ok().as_deref()).unwrap();
    let index = Store::new(&home.join("homebrew"), &tag).index_file();
    std::fs::create_dir_all(index.parent().unwrap()).unwrap();
    Index::write(&index, &catalog, &tag).unwrap();
    std::fs::write(index.with_extension("etag"), "").unwrap();

    let there = || {
        let mine = home.join("bin/mine").exists();
        let at = |path: &str| prefix.join(path).exists();
        [mine, at("Cellar/tool"), at("Caskroom/app")]
    };
    let version = std::cell::Cell::new(1);
    let ask = |answer: &str, args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(args)
            .env("FERRO_HOME", &home)
            .env("HOME", dir.path())
            .env("NO_COLOR", "1");
        let mut answer = Some(answer);
        let (shown, good) = ended_on_a_terminal(command, |shown, keys| {
            if shown.contains("Go on? [y/N]")
                && let Some(answer) = answer.take()
            {
                keys.write_all(answer.as_bytes()).unwrap();
            }
        });
        let before = shown.split("Go on? [y/N]").next().unwrap();
        assert!(before.len() < shown.len(), "{args:?}: {shown}");
        assert!(!before.contains(" installed"), "{args:?}: {shown}");
        // What it says yes to.
        assert!(before.contains("To install app, FERRO runs:"), "{shown}");
        let run = format!("Caskroom/app/{}/setup.sh app '$(id) b'", version.get());
        assert!(before.contains(&run), "{run}: {shown}");
        assert!(before.contains("cannot undo it"), "{shown}");
        (shown, good)
    };
    // Without anybody to ask, it is told, and nothing is done; nor when it is only looked at.
    let alone = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command.args(args).stdin(std::process::Stdio::null());
        let command = command.env("FERRO_HOME", &home).env("HOME", dir.path());
        let output = command.env("NO_COLOR", "1").output().unwrap();
        let said = [output.stdout, output.stderr].map(|said| String::from_utf8(said).unwrap());
        (output.status.success(), said)
    };
    let (good, [_, said]) = alone(&["install", "app"]);
    assert!(!good && said.contains("nobody can be asked"), "{said}");
    assert!(said.contains("setup.sh app '$(id) b'"), "{said}");
    let (good, said) = alone(&["brew", "install", "--yes", "--dry-run", "app"]);
    let said = said.concat();
    assert!(good && said.contains("setup.sh app '$(id) b'"), "{said}");
    let (good, [said, _]) = alone(&["--json", "brew", "install", "--yes", "--dry-run", "app"]);
    let plan: serde_json::Value = serde_json::from_str(&said).unwrap();
    let text = plan.to_string();
    assert!(good && text.contains(r#""runs":["setup.sh","#), "{text}");
    assert!(!dir.path().join("ran").exists());
    for args in [
        &["install", "mine", "tool", "app"][..],
        &["brew", "install", "tool", "app"],
    ] {
        let (shown, good) = ask("n\n", args);
        assert!(shown.contains("nothing was installed"), "{args:?}: {shown}");
        assert!(!good, "{args:?}: {shown}");
        assert_eq!(there(), [false; 3], "{args:?}: {shown}");
    }
    let (shown, good) = ask("y\n", &["install", "mine", "tool", "app"]);
    assert!(good, "{shown}");
    assert_eq!(there(), [true; 3], "{shown}");
    let ran = std::fs::read_to_string(dir.path().join("ran")).unwrap();
    assert_eq!(ran, "\napp $(id) b\n");
    assert_eq!(shown.matches("Go on?").count(), 1, "{shown}");
    assert_eq!(shown.matches("app 1 (homebrew cask)").count(), 1, "{shown}");

    // Refused in an upgrade, the applications stay as they are, and the rest goes on.
    publish_tool(&server, &registries, "test", "mine", "1.1.0", &[]);
    catalog.casks[0].version = "2".into();
    version.set(2);
    Index::write(&index, &catalog, &tag).unwrap();
    let (shown, good) = ask("n\n", &["upgrade"]);
    let (before, after) = shown.split_once("Go on? [y/N]").unwrap();
    assert!(good && !before.contains("→"), "{shown}");
    assert!(after.contains("1.0.0 → 1.1.0"), "{shown}");
    assert!(
        after.contains("the applications stay as they are"),
        "{shown}"
    );
    assert!(prefix.join("Caskroom/app/1").exists(), "{shown}");
    assert!(!prefix.join("Caskroom/app/2").exists(), "{shown}");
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
