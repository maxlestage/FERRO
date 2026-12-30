//! What `ferro` shows on a terminal.

#![allow(clippy::unwrap_used)]

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use ferro_core::homebrew::cask::CaskEntry;
use ferro_core::homebrew::{Bottle, BrewFormula, Catalog, Index, Tag, store::Store};
use ferro_testkit::{Entry, TempDir, TestServer, publish_tool, sha256, tar_gz};
use pty::SIZE;
use serde_json::json;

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

/// A package of FERRO, `mine`, one of Homebrew, `tool`, and three applications: `app`, that a
/// program of its vendor installs, finishes, and removes, `link`, which deletes its directory when it
/// goes, and `suite`, which needs `app`.
struct Shop {
    server: TestServer,
    dir: TempDir,
    home: PathBuf,
    prefix: PathBuf,
    registries: PathBuf,
    index: PathBuf,
    tag: Tag,
    catalog: Catalog,
}

impl Shop {
    fn open() -> Shop {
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
        let setup = "#!/bin/sh\necho \"$*\" >> \"$HOME/setup.ran\"\n";
        let program = tar_gz(&[Entry::bin("setup.sh", setup)]);
        let (of_tool, of_app) = (sha256(&bottle), sha256(&program));
        server.serve(&format!("/bottles/tool/blobs/sha256:{of_tool}"), bottle);
        server.serve("/app.tar.gz", program);
        let link = tar_gz(&[Entry::bin("x", "#!/bin/sh\n"), Entry::file("y", "")]);
        let of_link = sha256(&link);
        server.serve("/link.tar.gz", link);
        std::fs::create_dir_all(dir.path().join("vendor/suite")).unwrap();
        let after = json!({"type": "run", "args": ["{{token}}", "$(id) b"],
            "command": {"base": "staged_path", "path": "setup.sh"}});
        let suite = CaskEntry {
            token: "suite".into(),
            version: "1".into(),
            urls: vec![server.url("/link.tar.gz")],
            sha256: Some(of_link.clone()),
            artifacts: vec![
                json!({"binary": ["x", {"target": "suite"}]}),
                json!({"postflight_steps": [{"steps": [
                    {"type": "run", "command": {"path": "true"}, "args": ["suite"]},
                ]}]}),
            ],
            depends_on: serde_json::from_value(json!({"casks": ["app"]})).unwrap(),
            ..CaskEntry::default()
        };
        let catalog = Catalog {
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
            casks: vec![
                CaskEntry {
                    token: "app".into(),
                    version: "1".into(),
                    urls: vec![server.url("/app.tar.gz")],
                    sha256: Some(of_app),
                    artifacts: vec![
                        json!({"installer": [{"script": {"executable": "setup.sh"}}]}),
                        json!({"postflight_steps": [{"steps": [after]}]}),
                        json!({"uninstall": [{"script": {"executable": "setup.sh", "args": ["bye"]}}]}),
                    ],
                    ..CaskEntry::default()
                },
                CaskEntry {
                    token: "link".into(),
                    version: "1".into(),
                    urls: vec![server.url("/link.tar.gz")],
                    sha256: Some(of_link),
                    artifacts: vec![
                        json!({"uninstall": [{"delete": "~/vendor/suite"}]}),
                        json!({"binary": ["x", {"target": "~/vendor/suite/x"}]}),
                    ],
                    ..CaskEntry::default()
                },
                suite,
            ],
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
        std::fs::write(index.with_extension("etag"), "").unwrap();
        let shop = Shop {
            server,
            dir,
            home,
            prefix,
            registries,
            index,
            tag,
            catalog,
        };
        shop.publish(0, "1");
        shop
    }

    /// Has the catalog give `version` for one of its applications.
    fn publish(&self, cask: usize, version: &str) {
        let mut catalog = self.catalog.clone();
        catalog.casks[cask].version = version.into();
        Index::write(&self.index, &catalog, &self.tag).unwrap();
    }

    fn ferro(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(args)
            .env("FERRO_HOME", &self.home)
            .env("HOME", self.dir.path())
            .env("NO_COLOR", "1");
        command
    }

    /// What the program of `app` was given, each time it was run.
    fn ran(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("setup.ran")).unwrap_or_default()
    }
}

/// Applite and Cork follow an application by these lines, and count what is downloaded on a
/// terminal.
#[test]
fn as_brew_an_application_is_followed_as_with_homebrew() {
    let shop = Shop::open();
    let brew = |args: &[&str], told: &[(&str, &str)]| {
        let mut command = shop.ferro(&["brew"]);
        command.args(args).env("FERRO_AS_BREW", "1");
        command.envs(told.iter().copied());
        ended_on_a_terminal(command, |_, _| {})
    };
    let (shown, good) = brew(&["install", "--cask", "link"], &[]);
    assert!(good, "{shown}");
    let shown = lines(&shown);
    let expected = [
        "==> Fetching downloads for: link",
        "==> Downloading link",
        "==> Installing Cask link",
        "🍺  link was successfully installed!",
    ];
    let mut left = shown.iter();
    for line in expected {
        assert!(left.any(|one| one == line), "{line}: {shown:#?}");
    }
    let counted = shown
        .iter()
        .find(|line| line.starts_with("Cask link (1) Downloading "));
    assert!(
        counted.is_some_and(|line| line.contains("B/")),
        "{shown:#?}"
    );

    shop.publish(1, "2");
    let (shown, good) = brew(
        &["upgrade", "--cask", "link"],
        &[("HOMEBREW_NO_EMOJI", "1")],
    );
    assert!(good, "{shown}");
    let shown = lines(&shown);
    for line in [
        "Already downloaded: link",
        "==> Upgrading link",
        "link was successfully upgraded!",
    ] {
        assert!(shown.iter().any(|one| one == line), "{line}: {shown:#?}");
    }
}

/// What `app` runs, which is told before it is.
const RUN: &str = "setup.sh app '$(id) b'";

/// A package of FERRO, one of Homebrew, and an application that a program of its vendor
/// installs: this one is asked about once, before any of the three is there.
#[test]
fn all_is_accepted_before_anything_is_installed() {
    let runtime = || ferro_core::homebrew::runtime::missing_runtime().any();
    if cfg!(target_os = "linux") && runtime() {
        return;
    }
    let shop = Shop::open();
    let there = || {
        let mine = shop.home.join("bin/mine").exists();
        let at = |path: &str| shop.prefix.join(path).exists();
        [mine, at("Cellar/tool"), at("Caskroom/app")]
    };
    let version = std::cell::Cell::new(1);
    let ask = |answer: &str, args: &[&str]| {
        let mut answer = Some(answer);
        let (shown, good) = ended_on_a_terminal(shop.ferro(args), |shown, keys| {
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
        let run = format!("Caskroom/app/{}/{RUN}", version.get());
        assert!(before.contains(&run), "{run}: {shown}");
        assert!(before.contains("cannot undo it"), "{shown}");
        (shown, good)
    };
    // Without anybody to ask, it is told, and nothing is done; nor when it is only looked at.
    let alone = |args: &[&str]| {
        let output = shop.ferro(args).stdin(Stdio::null()).output().unwrap();
        let said = [output.stdout, output.stderr].map(|said| String::from_utf8(said).unwrap());
        (output.status.success(), said)
    };
    let (good, [_, said]) = alone(&["install", "app"]);
    assert!(!good && said.contains("nobody can be asked"), "{said}");
    assert!(said.contains(RUN), "{said}");
    let (good, said) = alone(&["brew", "install", "--yes", "--dry-run", "app"]);
    let said = said.concat();
    assert!(good && said.contains(RUN), "{said}");
    // Only looked at: nobody has to accept it, and it says that somebody will have to.
    for args in [
        &["install", "--dry-run", "app"][..],
        &["brew", "install", "--cask", "--dry-run", "app"],
    ] {
        let (good, said) = alone(args);
        let said = said.concat();
        assert!(good && said.contains(RUN), "{args:?}: {said}");
        assert!(said.contains("once accepted (with `--yes` here)"), "{said}");
        assert!(said.contains("nothing was changed"), "{said}");
    }
    let (good, [said, _]) = alone(&["--json", "brew", "install", "--yes", "--dry-run", "app"]);
    let plan: serde_json::Value = serde_json::from_str(&said).unwrap();
    let text = plan.to_string();
    assert!(
        good && text.contains(r#"Caskroom/app/1/setup.sh app '$(id) b'"]"#),
        "{text}"
    );
    assert_eq!(shop.ran(), "");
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
    assert_eq!(shop.ran(), "\napp $(id) b\n");
    assert_eq!(shown.matches("Go on?").count(), 1, "{shown}");
    assert_eq!(shown.matches("app 1 (homebrew cask)").count(), 1, "{shown}");

    // Refused in an upgrade, the applications stay as they are, and the rest goes on.
    publish_tool(&shop.server, &shop.registries, "test", "mine", "1.1.0", &[]);
    shop.publish(0, "2");
    version.set(2);
    let (shown, good) = ask("n\n", &["upgrade"]);
    let (before, after) = shown.split_once("Go on? [y/N]").unwrap();
    // What takes the older one away is accepted with the rest.
    let first = "To take the version of app that is there away first, FERRO runs:";
    assert!(before.contains(first), "{shown}");
    assert!(before.contains("Caskroom/app/1/setup.sh bye"), "{shown}");
    assert!(good && !before.contains("→"), "{shown}");
    assert!(after.contains("1.0.0 → 1.1.0"), "{shown}");
    assert!(
        after.contains("the applications stay as they are"),
        "{shown}"
    );
    assert!(shop.prefix.join("Caskroom/app/1").exists(), "{shown}");
    assert!(!shop.prefix.join("Caskroom/app/2").exists(), "{shown}");
}

/// `brew fetch` keeps what an installation then finds without its servers; what cannot be checked
/// is not kept, and nothing is downloaded when one of those asked for cannot be had.
#[test]
fn what_is_fetched_is_installed_without_a_server() {
    let runtime = || ferro_core::homebrew::runtime::missing_runtime().any();
    if cfg!(target_os = "linux") && runtime() {
        return;
    }
    let mut shop = Shop::open();
    let alone = |shop: &Shop, args: &[&str]| {
        let output = shop.ferro(args).stdin(Stdio::null()).output().unwrap();
        let said = [output.stdout, output.stderr].map(|said| String::from_utf8(said).unwrap());
        (output.status.success(), said.concat())
    };
    let json = |shop: &Shop, args: &[&str]| -> serde_json::Value {
        let output = shop.ferro(args).stdin(Stdio::null()).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    };
    for none in [&["tool", "nope"][..], &["--cask", "nope"]] {
        let (good, said) = alone(&shop, &[&["brew", "fetch"], none].concat());
        assert!(!good && said.contains("nope"), "{said}");
    }
    let kept = std::fs::read_dir(shop.home.join("cache"));
    assert!(kept.is_ok_and(|mut kept| kept.next().is_none()));

    // What `suite` needs too, once each, and nothing of it is run or put in place.
    let args = ["--json", "brew", "fetch", "--deps", "tool", "suite", "app"];
    let fetched = json(&shop, &args);
    let fetched = fetched["fetched"].as_array().unwrap();
    let names: Vec<&str> = fetched
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["tool", "app", "suite"], "{fetched:?}");
    assert!(!shop.prefix.join("Cellar").exists() && !shop.prefix.join("Caskroom").exists());
    assert!(!shop.dir.path().join("setup.ran").exists());
    for one in fetched {
        let path = one["path"].as_str().unwrap();
        let there = std::fs::read(path).unwrap();
        assert_eq!(sha256(&there), one["sha256"], "{one}");
        assert_eq!(there.len(), one["size"], "{one}");
        // Where scripts look for it.
        let name = one["name"].as_str().unwrap();
        assert_eq!(
            json(&shop, &["--json", "brew", "--cache", name])["path"],
            path
        );
    }
    // One that was damaged is not taken for the right one.
    std::fs::write(fetched[0]["path"].as_str().unwrap(), "other").unwrap();
    let (good, said) = alone(&shop, &["brew", "fetch", "tool"]);
    assert!(good && said.contains("1 is there"), "{said}");

    // Its servers are gone.
    for path in ["/app.tar.gz", "/link.tar.gz"] {
        shop.server.serve(path, "gone");
    }
    let bottle = shop.catalog.formulas[0].bottle.as_ref().unwrap();
    let bottle = format!("/bottles/tool/blobs/sha256:{}", bottle.sha256);
    shop.server.serve(&bottle, "gone");
    let (good, said) = alone(&shop, &["install", "--yes", "tool", "suite"]);
    assert!(good, "{said}");
    assert!(shop.prefix.join("Caskroom/suite/1").exists());

    shop.catalog.casks[1].sha256 = None;
    shop.publish(0, "1");
    let (good, said) = alone(&shop, &["brew", "fetch", "tool", "link"]);
    assert!(!good && said.contains("cannot be checked"), "{said}");
    // Nothing would be kept.
    let config = shop.home.join("config.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("{text}[cache]\nenabled = false\n")).unwrap();
    let (good, said) = alone(&shop, &["brew", "fetch", "tool"]);
    assert!(!good && said.contains("the cache is off"), "{said}");
}

/// The other words of `brew`: those that only read, and those FERRO does not have, which are
/// named with what to do. A mistyped one is still one.
#[test]
fn the_words_of_homebrew_are_all_answered() {
    let mut shop = Shop::open();
    shop.catalog.formulas[0].executables = vec!["tl".into()];
    shop.publish(0, "1");
    let said = |args: &[&str]| {
        let output = shop.ferro(&[&["brew"], args].concat()).output().unwrap();
        let said = [output.stdout, output.stderr].map(|said| String::from_utf8(said).unwrap());
        (output.status.code(), said)
    };
    assert_eq!(said(&["formulae"]).1[0], "tool\n");
    assert_eq!(said(&["casks"]).1[0], "app\nlink\nsuite\n");
    assert_eq!(
        said(&["which-formula", "tl"]),
        (Some(0), ["tool\n".into(), String::new()])
    );
    let (code, [out, err]) = said(&["which-formula", "tl", "nope"]);
    assert_eq!((code, &*out), (Some(1), "tool\n"));
    assert!(err.contains("nope"), "{err}");
    let commands = said(&["commands"]).1[0].clone();
    let commands: Vec<&str> = commands.lines().collect();
    assert!(commands.contains(&"fetch") && commands.contains(&"which-formula"));
    assert!(!commands.contains(&"not-here"), "{commands:?}");
    assert_eq!(said(&["--config"]), said(&["config"]));

    for args in [&["log", "tool", "--oneline"][..], &["audit"], &["--env"]] {
        let (code, [_, err]) = said(args);
        let named = format!("`brew {}` is not a command of FERRO; ", args[0]);
        assert!(code == Some(1) && err.contains(&named), "{args:?}: {err}");
    }
    let (code, [_, err]) = said(&["fetc"]);
    assert!(code == Some(2) && err.contains("'fetch'"), "{err}");
}

/// What a removal takes away and runs is known before: FERRO's package, Homebrew's, and the
/// application that a program of its vendor removes.
#[test]
fn a_removal_is_looked_at_before_it_is_done() {
    let runtime = || ferro_core::homebrew::runtime::missing_runtime().any();
    if cfg!(target_os = "linux") && runtime() {
        return;
    }
    let shop = Shop::open();
    let alone = |args: &[&str]| {
        let output = shop.ferro(args).stdin(Stdio::null()).output().unwrap();
        let said = [output.stdout, output.stderr].map(|said| String::from_utf8(said).unwrap());
        (output.status.success(), said)
    };
    let (good, said) = alone(&["install", "--yes", "mine", "tool", "suite"]);
    assert!(good, "{said:?}");
    let ran = shop.ran();
    for args in [
        &["uninstall", "--dry-run", "mine", "tool", "suite", "app"][..],
        &["uninstall", "--explain", "mine", "tool", "suite", "app"],
        &["brew", "uninstall", "-n", "tool", "suite", "app"],
    ] {
        let (good, said) = alone(args);
        let said = said.concat();
        assert!(good, "{args:?}: {said}");
        for name in [
            "  tool 1",
            "  suite 1 (homebrew cask)",
            "  app 1 (homebrew cask)",
        ] {
            assert!(said.contains(name), "{args:?}: {said}");
        }
        assert_eq!(said.contains("mine"), args[0] == "uninstall", "{said}");
        assert!(said.contains("Caskroom/app/1/setup.sh bye"), "{said}");
        assert!(said.contains("nothing was changed"), "{said}");
    }
    let (good, [said, _]) = alone(&["--json", "uninstall", "-n", "mine", "tool", "suite", "app"]);
    let said: serde_json::Value = serde_json::from_str(&said).unwrap();
    assert!(good, "{said}");
    assert_eq!(said["dry_run"], true, "{said}");
    let names = |plan: &serde_json::Value| {
        let plan = plan["plan"].as_array().unwrap().iter();
        plan.map(|p| p["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&said), ["mine"], "{said}");
    assert_eq!(names(&said["homebrew"]), ["suite", "app", "tool"], "{said}");
    assert_eq!(said["uninstalled"], serde_json::json!([]), "{said}");
    // Refused as the removal is.
    let (good, said) = alone(&["uninstall", "-n", "app"]);
    assert!(!good && said.concat().contains("suite"), "{said:?}");
    assert_eq!(shop.ran(), ran);
    assert!(shop.home.join("bin/mine").exists());
    assert!(shop.prefix.join("Cellar/tool").exists());
    assert!(shop.prefix.join("Caskroom/app/1").exists());
}

/// The catalog can change once it was accepted, and while other things are installed.
#[test]
fn what_is_run_is_what_was_accepted() {
    let runtime = || ferro_core::homebrew::runtime::missing_runtime().any();
    if cfg!(target_os = "linux") && runtime() {
        return;
    }
    let shop = Shop::open();
    let mut asked = 0;
    let args = ["install", "mine", "app"];
    let shown = on_a_terminal(shop.ferro(&args), |shown, keys| {
        let now = shown.matches("Go on? [y/N]").count();
        if now > asked {
            asked = now;
            shop.publish(0, "2");
            let answer = if now == 1 { "y\n" } else { "n\n" };
            keys.write_all(answer.as_bytes()).unwrap();
        }
    });
    assert_eq!(asked, 2, "{shown}");
    let last = shown.rsplit("To install app, FERRO runs:").next().unwrap();
    assert!(last.contains("Caskroom/app/2/setup.sh app"), "{shown}");
    assert!(last.contains("Nothing was changed."), "{shown}");
    assert_eq!(shop.ran(), "");
    assert!(!shop.prefix.join("Caskroom/app").exists());
}

/// A program of the vendor removes the application: it is accepted before, with what else
/// goes, and before anything does.
#[test]
fn what_a_removal_runs_is_accepted_too() {
    let shop = Shop::open();
    let alone = |args: &[&str]| {
        let output = shop.ferro(args).stdin(Stdio::null()).output().unwrap();
        let said = [output.stdout, output.stderr].map(|said| String::from_utf8(said).unwrap());
        (output.status.success(), said)
    };
    let install = || {
        let (good, said) = alone(&["brew", "install", "--yes", "--cask", "app"]);
        assert!(good, "{said:?}");
        std::fs::remove_file(shop.dir.path().join("setup.ran")).unwrap();
    };
    let there = || shop.prefix.join("Caskroom/app").exists();
    let asking = |args: &[&str], answer: &str| {
        let mut answer = Some(answer);
        on_a_terminal(shop.ferro(args), |shown, keys| {
            if shown.contains("Go on? [y/N]")
                && let Some(answer) = answer.take()
            {
                keys.write_all(answer.as_bytes()).unwrap();
            }
        })
    };
    install();
    let (good, said) = alone(&["install", "mine"]);
    assert!(good, "{said:?}");
    let mine = || shop.home.join("bin/mine").exists();
    for args in [
        &["uninstall", "mine", "app"][..],
        &["brew", "uninstall", "app"],
    ] {
        let shown = asking(args, "n\n");
        let before = shown.split("Go on?").next().unwrap();
        assert!(before.contains("To take app away, FERRO runs:"), "{shown}");
        assert!(before.contains("app/1/setup.sh bye"), "{shown}");
        assert!(shown.contains("Nothing was changed."), "{shown}");
        assert!(there() && mine() && shop.ran().is_empty(), "{shown}");
    }
    let shown = asking(&["uninstall", "mine", "app"], "y\n");
    assert_eq!(shown.matches("Go on?").count(), 1, "{shown}");
    assert!(!there() && !mine(), "{shown}");
    assert_eq!(shop.ran(), "bye\n");

    // Nobody can be asked: as before, unless `--yes` accepts.
    install();
    let (good, [_, said]) = alone(&["uninstall", "app"]);
    assert!(!good && said.contains("was not allowed to run"), "{said}");
    assert!(there() && shop.ran().is_empty());
    let (good, [said, _]) = alone(&["uninstall", "--yes", "app"]);
    assert!(good && said.contains("app/1/setup.sh bye"), "{said}");
    install();
    let (good, [said, _]) = alone(&["--json", "uninstall", "--yes", "app"]);
    let done: serde_json::Value = serde_json::from_str(&said).unwrap();
    let runs = done["uninstalled"][0]["runs"].to_string();
    assert!(good && runs.ends_with(r#"app/1/setup.sh bye"]"#), "{said}");
    assert!(!there());
}

/// Of a Brewfile too: each application is asked about, and each command, before the packages.
#[test]
fn a_brewfile_asks_all_before_it_installs() {
    let runtime = || ferro_core::homebrew::runtime::missing_runtime().any();
    if cfg!(target_os = "linux") && runtime() {
        return;
    }
    let shop = Shop::open();
    let there = || {
        [
            "Cellar/tool",
            "Caskroom/app",
            "Caskroom/link",
            "Caskroom/suite",
        ]
        .map(|p| shop.prefix.join(p).exists())
    };
    let brewfile = |lines: &str| {
        let file = shop.dir.path().join("Brewfile");
        std::fs::write(&file, lines).unwrap();
        file.display().to_string()
    };
    let ran = shop.dir.path().join("ran");
    let of_app = shop.dir.path().join("ran.app");

    // Nobody can answer: nothing is installed, not even the package that asks nothing.
    let file = brewfile("brew \"tool\"\ncask \"app\"\n");
    let args = ["brew", "bundle", "--file", &file];
    let refused = shop.ferro(&args).stdin(Stdio::null()).output().unwrap();
    assert!(!refused.status.success(), "{refused:?}");
    assert_eq!(there(), [false; 4], "{refused:?}");
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(said.contains(RUN), "{said}");

    // All the questions, then the work: what was refused is left out, with its command.
    let file = brewfile(&format!(
        "brew \"tool\", postinstall: \"touch {}\"\n\
         cask \"app\", postinstall: \"touch {}\"\n\
         cask \"link\"\ncask \"suite\"\n",
        ran.display(),
        of_app.display(),
    ));
    let args = ["brew", "bundle", "--file", &file];
    let mut answers = vec!["y\n", "n\n"];
    let mut asked = 0;
    let (shown, good) = ended_on_a_terminal(shop.ferro(&args), |shown, keys| {
        let now = shown.matches("[y/N]").count();
        if now > asked
            && let Some(answer) = answers.pop()
        {
            asked = now;
            keys.write_all(answer.as_bytes()).unwrap();
        }
    });
    let (before, after) = shown.rsplit_once("[y/N]").unwrap();
    assert_eq!(before.matches("[y/N]").count(), 1, "{shown}");
    assert!(!before.contains("tool 1"), "{shown}");
    // What is refused is told, and not asked about again for what needs it.
    assert!(before.contains(RUN) && !after.contains(RUN), "{shown}");
    assert!(after.contains("suite was not installed"), "{shown}");
    assert!(after.contains("app was not installed"), "{shown}");
    assert!(after.contains("app is not installed"), "{shown}");
    assert!(
        !good && !after.contains("everything the Brewfile lists"),
        "{shown}"
    );
    assert_eq!(there(), [true, false, true, false], "{shown}");
    assert_eq!(shop.ran(), "");
    assert!(ran.exists() && !of_app.exists(), "{shown}");

    // Accepted, what each one runs is told once, asked about once and done once, whichever
    // comes first.
    let both = Shop::open();
    for (shop, lines, questions) in [
        (&shop, "cask \"app\"\ncask \"suite\"\n", 2),
        (&both, "cask \"suite\"\ncask \"app\"\n", 1),
    ] {
        let file = brewfile(lines);
        let args = ["brew", "bundle", "--file", &file];
        let mut asked = 0;
        let shown = on_a_terminal(shop.ferro(&args), |shown, keys| {
            let now = shown.matches("[y/N]").count();
            if now > asked {
                asked = now;
                keys.write_all(b"y\n").unwrap();
            }
        });
        assert_eq!(shown.matches("[y/N]").count(), questions, "{shown}");
        for run in [RUN, "bin/true suite"] {
            assert_eq!(shown.matches(run).count(), 1, "{shown}");
        }
        let (_, after) = shown.rsplit_once("[y/N]").unwrap();
        assert!(!after.contains("FERRO runs"), "{shown}");
        assert_eq!(shop.ran(), "\napp $(id) b\n", "{shown}");
        for app in ["app", "suite"] {
            assert!(shop.prefix.join("Caskroom").join(app).exists(), "{shown}");
        }
    }
}

/// One application that cannot be installed does not keep back what comes after it.
#[test]
fn a_brewfile_goes_on_without_what_cannot_be_installed() {
    let shop = Shop::open();
    let mine = shop.dir.path().join("vendor/suite/x");
    std::fs::write(&mine, "mine").unwrap();
    let file = shop.dir.path().join("Brewfile");
    let ran = shop.dir.path().join("ran");
    let lines = format!(
        "cask \"link\", postinstall: \"touch {}\"\ncask \"app\"\n",
        ran.display()
    );
    std::fs::write(&file, lines).unwrap();
    let file = file.display().to_string();
    let args = ["brew", "bundle", "--yes", "--file", &file];
    let done = shop.ferro(&args).stdin(Stdio::null()).output().unwrap();
    let said = String::from_utf8_lossy(&done.stdout);
    assert!(!done.status.success(), "{done:?}");
    assert_eq!(
        said.matches("line 1: link is not installed: ").count(),
        1,
        "{said}"
    );
    assert!(!ran.exists() && std::fs::read(&mine).unwrap() == b"mine");
    assert!(shop.prefix.join("Caskroom/app").exists(), "{said}");
    assert!(!shop.prefix.join("Caskroom/link").exists(), "{said}");
}

/// The older version of an application has to delete what belongs to the administrator: with
/// nobody to allow it, that is said before the packages are installed.
#[test]
fn what_needs_the_administrator_is_refused_before() {
    let runtime = || ferro_core::homebrew::runtime::missing_runtime().any();
    if cfg!(target_os = "linux") && runtime() {
        return;
    }
    let shop = Shop::open();
    let quiet = |args: &[&str]| {
        let output = shop.ferro(args).stdin(Stdio::null()).output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.success(), said)
    };
    let (good, said) = quiet(&["install", "link"]);
    assert!(good, "{said}");
    // Nobody can put a file there, `root` neither.
    let closed = shop.dir.path().join("vendor/.ferro-write-test");
    std::fs::create_dir(&closed).unwrap();
    shop.publish(1, "2");
    let file = shop.dir.path().join("Brewfile");
    std::fs::write(&file, "brew \"tool\"\ncask \"link\"\n").unwrap();
    let file = file.display().to_string();
    let advice = "Type the command in a terminal, or add --yes";
    for args in [
        &["upgrade", "link"][..],
        &["brew", "bundle", "--file", &file],
    ] {
        let (good, said) = quiet(args);
        assert!(
            !good && said.contains("suite, which was not allowed"),
            "{args:?}: {said}"
        );
        assert!(said.contains(advice), "{args:?}: {said}");
        assert!(
            !shop.prefix.join("Cellar/tool").exists(),
            "{args:?}: {said}"
        );
    }
    // It keeps nothing else back.
    let (good, said) = quiet(&["install", "tool"]);
    assert!(good, "{said}");
    let (good, said) = quiet(&["upgrade"]);
    assert!(
        good && said.contains("suite, which was not allowed"),
        "{said}"
    );
    assert!(shop.prefix.join("Caskroom/link/1").exists(), "{said}");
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
