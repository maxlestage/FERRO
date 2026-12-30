//! Ctrl+C during an installation, as the `ferro` binary answers it: the first one asks it
//! to stop, the second one ends it.

#![allow(clippy::unwrap_used)]

use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use ferro_core::homebrew::{Bottle, BrewFormula, Catalog, Index, Tag, store::Store};
use ferro_testkit::{Entry, TempDir, TestServer, publish_source, publish_tool};
use serde_json::{Value, json};

const SIGINT: i32 = 2;
const TOLD: &str = "Stopping after this package. Press Ctrl+C again to stop at once.\n";

struct World {
    dir: TempDir,
    server: TestServer,
}

/// What a command answered.
#[derive(Debug)]
struct Said {
    code: Option<i32>,
    signal: Option<i32>,
    out: String,
    err: String,
}

impl From<Output> for Said {
    fn from(output: Output) -> Said {
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        Said {
            code: output.status.code(),
            signal: output.status.signal(),
            out: text(&output.stdout),
            err: text(&output.stderr),
        }
    }
}

/// Waits for something that is about to happen.
#[track_caller]
fn wait(what: &str, mut happened: impl FnMut() -> bool) {
    let start = Instant::now();
    while !happened() {
        assert!(start.elapsed() < Duration::from_secs(60), "{what}: never");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Ctrl+C for one program, or, as a terminal sends it, for all those of its group.
fn press(child: &Child, group: bool) {
    let sign = if group { "-" } else { "" };
    let target = format!("{sign}{}", child.id());
    let mut kill = Command::new("kill");
    let sent = kill.args(["-s", "INT", "--", &target]).status().unwrap();
    assert!(sent.success());
}

impl World {
    fn new() -> World {
        ferro_testkit::hear_ctrl_c();
        let world = World {
            dir: TempDir::new("cli-interrupt"),
            server: TestServer::start(),
        };
        std::fs::create_dir_all(world.home()).unwrap();
        world
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("ferro")
    }

    fn registries(&self) -> PathBuf {
        self.home().join("registries")
    }

    fn publish(&self, name: &str) {
        self.publish_version(name, "1.0.0");
    }

    fn publish_version(&self, name: &str, version: &str) {
        let registries = self.registries();
        publish_tool(&self.server, &registries, "test", name, version, &[]);
    }

    /// A package whose build says that it has begun, and waits for [`go_on`](Self::go_on).
    fn publish_slow(&self, name: &str) {
        std::fs::write(
            self.home().join("config.toml"),
            "[build]\nsandbox = \"off\"\n",
        )
        .unwrap();
        let (begun, go) = (self.begun(), self.dir.path().join("go"));
        let makefile = format!(
            "all:\n\techo begun >> '{}'\n\tfor i in $$(seq 600); do [ -e '{}' ] || sleep 0.1; done\n\t\
             mkdir -p out\n\tprintf '#!/bin/sh\\necho {name}\\n' > out/{name}\n\t\
             chmod +x out/{name}\n",
            begun.display(),
            go.display()
        );
        publish_source(
            &self.server,
            &self.registries().join("test"),
            (name, "1.0.0"),
            &[(Entry::file("Makefile", &makefile), 0)],
            "system = \"make\"",
            &[&format!("out/{name}")],
        );
    }

    fn begun(&self) -> PathBuf {
        self.dir.path().join("begun")
    }

    fn go_on(&self) {
        std::fs::write(self.dir.path().join("go"), "").unwrap();
    }

    fn command(&self, args: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(args.split_whitespace())
            .env("FERRO_HOME", self.home())
            .env("HOME", self.dir.path())
            .env("FERRO_HOMEBREW", "0")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        command
    }

    fn start(&self, args: &str) -> Child {
        self.command(args).spawn().unwrap()
    }

    fn ferro(&self, args: &str) -> Said {
        self.command(args).output().unwrap().into()
    }

    fn installed(&self) -> Vec<String> {
        let list: Value = serde_json::from_str(&self.ferro("list --json").out).unwrap();
        let list = list.as_array().unwrap().iter();
        list.map(|p| p["name"].as_str().unwrap().to_owned())
            .collect()
    }
}

fn end(mut child: Child) -> Said {
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(120) {
            // With what it started, which may hold what is read here.
            let group = format!("-{}", child.id());
            let _ = Command::new("kill")
                .args(["-s", "KILL", "--", &group])
                .status();
            let said = Said::from(child.wait_with_output().unwrap());
            panic!("it did not end: {said:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    child.wait_with_output().unwrap().into()
}

/// What a command says up to this line, before it ended.
fn until(child: &mut Child, line: &str) {
    let mut said = Vec::new();
    let mut byte = [0];
    while !said.ends_with(line.as_bytes()) {
        std::io::Read::read_exact(child.stderr.as_mut().unwrap(), &mut byte).unwrap();
        said.push(byte[0]);
    }
}

#[test]
fn the_first_one_lets_the_package_that_is_being_installed_be_finished() {
    let world = World::new();
    world.publish("a");
    world.publish_slow("b");
    world.publish("c");
    world.publish("d");
    let mut child = world.start("install --yes a b c d");
    wait("the build", || world.begun().exists());
    press(&child, false);
    until(&mut child, TOLD);
    world.go_on();
    let said = end(child);
    assert_eq!(said.signal, Some(SIGINT), "{said:?}");
    assert_eq!(
        said.err,
        "Stopped, as asked.\n  done:     a 1.0.0, b 1.0.0\n  not done: c 1.0.0, d 1.0.0\n"
    );
    assert_eq!(world.installed(), ["a", "b"]);
    assert_eq!(world.ferro("verify").code, Some(0));
    // They can be undone, as those of any command.
    assert_eq!(world.ferro("rollback --all").code, Some(0));
    assert!(world.installed().is_empty());
}

#[test]
fn a_terminal_ends_the_build_too() {
    let world = World::new();
    world.publish("a");
    world.publish_slow("b");
    world.publish("c");
    for (option, told) in [("", true), (" --quiet", true), (" --json", false)] {
        let _ = std::fs::remove_file(world.begun());
        let child = world.start(&format!("install --yes --force a b c{option}"));
        wait("the build", || world.begun().exists());
        press(&child, true);
        let said = end(child);
        assert_eq!(said.signal, Some(SIGINT), "{said:?}");
        assert_eq!(world.installed(), ["a"]);
        assert_eq!(said.err.contains(TOLD), told, "{said:?}");
        if option == " --json" {
            assert_eq!(said.out, "");
            let error: Value = serde_json::from_str(&said.err).unwrap();
            assert_eq!(
                error,
                json!({
                    "error": "stopped, as asked",
                    "causes": [],
                    "done": ["a 1.0.0"],
                    "not_done": ["b 1.0.0", "c 1.0.0"],
                })
            );
        } else {
            let end = "Stopped, as asked.\n  done:     a 1.0.0\n  not done: b 1.0.0, c 1.0.0\n";
            assert!(said.err.ends_with(end), "{said:?}");
        }
    }
}

#[test]
fn the_second_one_ends_it_at_once() {
    let world = World::new();
    world.publish_slow("b");
    let mut child = world.start("install --yes b");
    wait("the build", || world.begun().exists());
    press(&child, false);
    until(&mut child, TOLD);
    press(&child, true);
    let said = end(child);
    assert_eq!((said.code, said.signal), (None, Some(SIGINT)), "{said:?}");
    assert_eq!(said.err, "");
    // The next command closes what it left.
    assert!(world.installed().is_empty());
    world.go_on();
    assert_eq!(world.ferro("install --yes b").code, Some(0));
}

/// The first program of a container, that the system lets no signal end: its exit code says it.
#[test]
#[cfg(target_os = "linux")]
fn the_first_program_of_a_container_ends_by_its_exit_code() {
    let alone = |world: &World| {
        let ferro = world.command("install --yes b");
        let mut unshare = Command::new("unshare");
        unshare.args(["--user", "--map-root-user", "--pid", "--fork"]);
        unshare.arg(ferro.get_program()).args(ferro.get_args());
        let variables = ferro.get_envs();
        unshare.envs(variables.filter_map(|(name, value)| Some((name, value?))));
        unshare.stdin(Stdio::null()).stdout(Stdio::piped());
        unshare.stderr(Stdio::piped()).process_group(0);
        unshare
    };
    let mut can = Command::new("unshare");
    can.args(["--user", "--map-root-user", "--pid", "--fork", "true"]);
    if !can.output().is_ok_and(|output| output.status.success()) {
        eprintln!("skipped: no container can be made here");
        return;
    }
    for twice in [false, true] {
        let world = World::new();
        world.publish_slow("b");
        let mut child = alone(&world).spawn().unwrap();
        wait("the build", || world.begun().exists());
        // `unshare` leaves it to the program it started.
        press(&child, true);
        if twice {
            until(&mut child, TOLD);
            press(&child, true);
        }
        let said = end(child);
        assert_eq!((said.code, said.signal), (Some(130), None), "{said:?}");
    }
}

#[test]
fn a_download_is_stopped_at_once_and_is_continued() {
    let world = World::new();
    for name in ["a", "b", "c"] {
        world.publish(name);
    }
    let path = "/b-1.0.0.tar.gz";
    world.server.hold_after(path, 100);
    let child = world.start("install a b c");
    let part = || {
        let parts = std::fs::read_dir(world.home().join("downloads"));
        let mut parts = parts.into_iter().flatten().flatten();
        parts.any(|part| part.metadata().is_ok_and(|m| m.len() == 100))
    };
    wait("the download", part);
    press(&child, true);
    let said = end(child);
    assert_eq!(said.signal, Some(SIGINT));
    assert_eq!(
        said.err,
        format!(
            "{TOLD}Stopped, as asked.\n  done:     nothing\n  not done: a 1.0.0, b 1.0.0, c 1.0.0\n"
        )
    );
    assert!(part());
    world.server.release(path);
    assert_eq!(world.ferro("install a b c").code, Some(0));
    assert_eq!(world.server.ranges(path), ["bytes=100-"]);
}

/// A script for bash that installs `first`, then `two`.
fn script(world: &World, first: &str) -> Child {
    let command = world.command("");
    let mut shell = Command::new("bash");
    shell
        .args(["-c", &format!("\"$0\" install {first}; \"$0\" install two")])
        .arg(command.get_program())
        .envs(command.get_envs().filter_map(|(k, v)| Some((k, v?))))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    shell.spawn().unwrap()
}

/// A shell only stops a script if what it was running ended by the signal.
#[test]
fn a_script_does_not_go_on_with_its_next_command() {
    let world = World::new();
    for name in ["one", "two"] {
        world.publish(name);
    }
    let path = "/one-1.0.0.tar.gz";
    world.server.hold(path);
    let child = script(&world, "one");
    wait("the download", || world.server.hits(path) > 0);
    press(&child, true);
    let said = end(child);
    assert_eq!(said.signal, Some(SIGINT), "{said:?}");
    assert!(world.installed().is_empty());

    // The last package is finished, and the next command is not begun either. The build
    // does not get the signal: it would end.
    world.publish_slow("slow");
    let mut child = script(&world, "--yes slow");
    wait("the build", || world.begun().exists());
    let shell = child.id().to_string();
    let below = Command::new("pgrep").args(["-P", &shell]).output().unwrap();
    let ferro = String::from_utf8(below.stdout).unwrap();
    let mut kill = Command::new("kill");
    let sent = kill.args(["-s", "INT", ferro.trim(), &shell]).status();
    assert!(sent.unwrap().success());
    until(&mut child, TOLD);
    world.go_on();
    let said = end(child);
    assert_eq!(said.signal, Some(SIGINT), "{said:?}");
    assert_eq!(world.installed(), ["slow"]);
}

#[test]
fn elsewhere_the_first_one_ends_it() {
    let world = World::new();
    world.publish("a");
    world.server.hold("/a-1.0.0.tar.gz");
    // What comes after the installation is what the command is for: there is no middle.
    let child = world.start("exec a -- a");
    wait("the download", || world.server.hits("/a-1.0.0.tar.gz") > 0);
    press(&child, true);
    let said = end(child);
    assert_eq!((said.code, said.signal), (None, Some(SIGINT)), "{said:?}");
    // Its own words are there, apart from those of the command: nothing about the interruption.
    assert!(said.err.ends_with("Downloading a...\n"), "{said:?}");
}

/// As a shell starts what a script leaves in the background.
#[cfg(target_os = "linux")]
#[test]
fn a_command_that_ignores_it_goes_on_ignoring_it() {
    let world = World::new();
    world.publish_slow("b");
    let command = world.command("");
    let mut shell = Command::new("/bin/sh");
    shell
        .args(["-c", "trap '' INT; exec \"$0\" install --yes b"])
        .arg(command.get_program())
        .envs(command.get_envs().filter_map(|(k, v)| Some((k, v?))))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let child = shell.spawn().unwrap();
    wait("the build", || world.begun().exists());
    press(&child, true);
    press(&child, true);
    world.go_on();
    let said = end(child);
    assert_eq!(said.code, Some(0), "{said:?}");
    assert!(!said.err.contains("Stop"), "{said:?}");
}

#[test]
fn the_versions_kept_beside_the_active_one_are_installed_one_after_the_other() {
    let world = World::new();
    for name in ["b", "c"] {
        world.publish_version(name, "0.9.0");
    }
    assert_eq!(world.ferro("install b c").code, Some(0));
    world.publish_slow("b");
    world.publish("c");
    let child = world.start("install --yes --side-by-side b@1.0.0 c@1.0.0");
    wait("the build", || world.begun().exists());
    press(&child, false);
    world.go_on();
    let said = end(child);
    assert_eq!(said.signal, Some(SIGINT), "{said:?}");
    let end_of = "  done:     b 1.0.0\n  not done: c@1.0.0\n";
    assert!(said.err.ends_with(end_of), "{said:?}");
}

#[test]
fn so_is_what_a_directory_asks_for() {
    let world = World::new();
    world.publish("a");
    world.publish_slow("b");
    world.publish("c");
    let project = world.dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let asked = "[tools]\na = \"1.0.0\"\nb = \"1.0.0\"\nc = \"1.0.0\"\n";
    std::fs::write(project.join("ferro.toml"), asked).unwrap();
    let mut command = world.command("install --yes");
    let child = command.current_dir(&project).spawn().unwrap();
    wait("the build", || world.begun().exists());
    press(&child, false);
    world.go_on();
    let said = end(child);
    assert_eq!(said.signal, Some(SIGINT), "{said:?}");
    let end_of = "  done:     a 1.0.0, b 1.0.0\n  not done: c\n";
    assert!(said.err.ends_with(end_of), "{said:?}");
}

/// The catalog of Homebrew, with a package `theirs` whose bottle is never sent.
fn homebrew(world: &World) {
    let prefix = world.dir.path().join("prefix");
    let config = format!(
        "[homebrew]\nprefix = \"{}\"\napi = \"{}\"\nbottles = \"{}\"\n[build]\nsandbox = \"off\"\n",
        prefix.display(),
        world.server.url(""),
        world.server.url("/bottles"),
    );
    std::fs::create_dir_all(&prefix).unwrap();
    std::fs::write(world.home().join("config.toml"), config).unwrap();
    let ferro = ferro_core::Ferro::open(ferro_config::Paths::at(world.home())).unwrap();
    let macos = Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
    let tag = Tag::of(ferro.platform(), macos.ok().as_deref()).unwrap();
    let theirs = |name: &str| BrewFormula {
        name: name.into(),
        version: "2.0".into(),
        bottle: Some(Bottle {
            sha256: "0".repeat(64),
            cellar: ":any".into(),
            tag: None,
        }),
        ..BrewFormula::default()
    };
    let catalog = Catalog {
        generated_at: i64::MAX / 2,
        formulas: vec![theirs("theirs")],
        ..Catalog::default()
    };
    let file = Store::new(&world.home().join("homebrew"), &tag).index_file();
    std::fs::create_dir_all(Path::new(&file).parent().unwrap()).unwrap();
    Index::write(&file, &catalog, &tag).unwrap();
    // On an Intel Mac, FERRO knows what Homebrew last compiled for them: not here.
    let last = Store::new(&world.home().join("homebrew"), &tag).last_file();
    Index::write(&last, &Catalog::default(), &tag).unwrap();
    std::fs::write(file.with_extension("etag"), "\"one\"").unwrap();
}

#[test]
fn the_packages_of_homebrew_come_after_those_of_the_registries() {
    let world = World::new();
    world.publish_slow("b");
    homebrew(&world);
    let run = |args: &str| world.command(args).env_remove("FERRO_HOMEBREW").spawn();
    let child = run("install --yes b theirs").unwrap();
    wait("the build", || world.begun().exists());
    press(&child, false);
    world.go_on();
    let said = end(child);
    assert_eq!(said.signal, Some(SIGINT), "{said:?}");
    let end_of = "  done:     b 1.0.0\n  not done: theirs\n";
    assert!(said.err.ends_with(end_of), "{said:?}");

    // Alone, while its bottle is awaited.
    let path = format!("/bottles/theirs/blobs/sha256:{}", "0".repeat(64));
    world.server.serve(&path, "");
    world.server.hold(&path);
    for args in ["install theirs", "brew install theirs"] {
        let hits = world.server.hits(&path);
        let child = run(args).unwrap();
        wait("the download", || world.server.hits(&path) > hits);
        press(&child, true);
        let said = end(child);
        assert_eq!(said.signal, Some(SIGINT), "{said:?}");
        let end_of = "  done:     nothing\n  not done: theirs 2.0\n";
        assert!(said.err.ends_with(end_of), "{said:?}");
    }

    // The next one would not run the command of a package that is there: it is told.
    let ran = world.dir.path().join("ran");
    let file = world.dir.path().join("Brewfile");
    let asks = format!("touch {}", ran.display());
    let text = format!("brew \"theirs\", postinstall: \"{asks}\"\n");
    std::fs::write(&file, text).unwrap();
    let hits = world.server.hits(&path);
    let child = run(&format!("brew bundle --yes --file {}", file.display())).unwrap();
    wait("the download", || world.server.hits(&path) > hits);
    press(&child, true);
    let said = end(child);
    let end_of = format!("  not done: theirs 2.0, the command for theirs: {asks}\n");
    assert!(said.err.ends_with(&end_of), "{said:?}");
    assert!(!ran.exists());
}
