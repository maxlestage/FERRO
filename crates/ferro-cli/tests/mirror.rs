//! `ferro mirror`, as it is typed: what is told, asked, printed as JSON, and the exit codes.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use ferro_testkit::{TempDir, TestServer, publish_tool};
use serde_json::{Value, json};

struct World {
    dir: TempDir,
    server: TestServer,
}

impl World {
    fn new() -> World {
        let world = World {
            dir: TempDir::new("cli-mirror"),
            server: TestServer::start(),
        };
        let registries = world.dir.path().join("shared");
        for (name, needs) in [("library", &[][..]), ("tool", &["library"])] {
            publish_tool(&world.server, &registries, "test", name, "1.0.0", needs);
        }
        world
    }

    fn mirror(&self) -> PathBuf {
        self.dir.path().join("my disk/mirror")
    }

    /// `ferro` on one of the machines, without a terminal.
    fn ferro(&self, machine: &str, args: &[&str]) -> Output {
        let home = self.dir.path().join(machine);
        std::fs::create_dir_all(&home).unwrap();
        Command::new(env!("CARGO_BIN_EXE_ferro"))
            .args(args)
            .current_dir(self.dir.path())
            .env("HOME", &home)
            .env_remove("XDG_CONFIG_HOME")
            .env("FERRO_HOME", home.join("ferro"))
            .env("FERRO_HOMEBREW", "0")
            .env("FERRO_DOWNLOAD_URL", self.server.url("/dl"))
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// The exit code, and all that was said.
    fn said(&self, machine: &str, args: &[&str]) -> (i32, String) {
        let output = self.ferro(machine, args);
        let text = [output.stdout, output.stderr].concat();
        let code = output.status.code().unwrap();
        (code, String::from_utf8_lossy(&text).into_owned())
    }

    fn ok(&self, machine: &str, args: &[&str]) -> String {
        let (code, text) = self.said(machine, args);
        assert_eq!(code, 0, "{args:?}: {text}");
        text
    }

    fn json(&self, machine: &str, args: &[&str]) -> (i32, Value) {
        let output = self.ferro(machine, &[args, &["--json"]].concat());
        let read = serde_json::from_slice(&output.stdout);
        let read = read.unwrap_or_else(|e| panic!("{args:?}: {e}: {output:?}"));
        (output.status.code().unwrap(), read)
    }

    /// A machine that has the registry, and retries nothing.
    fn machine(&self, name: &str) {
        let registry = self.dir.path().join("shared/test").display().to_string();
        self.ok(name, &["tap", "add", "test", &registry]);
        self.ok(name, &["config", "set", "download.retries", "0"]);
    }
}

#[test]
fn a_mirror_is_made_asked_for_and_used() {
    let world = World::new();
    let place = world.mirror().display().to_string();
    world.machine("keeper");
    let create = ["mirror", "create", &place, "tool"];
    let dry = world.ok("keeper", &[&create[..], &["--dry-run"]].concat());
    assert!(
        dry.contains("test/tool 1.0.0") && dry.contains("To download: 2 files"),
        "{dry}"
    );
    assert!(dry.contains("nothing was changed"), "{dry}");
    // Nobody is there to agree.
    let (code, said) = world.said("keeper", &create);
    assert_eq!(code, 1, "{said}");
    assert!(!world.mirror().exists() && world.server.hits("/tool-1.0.0.tar.gz") > 0);
    let made = world.ok("keeper", &[&create[..], &["--yes"]].concat());
    // As it is to be typed: there is a space in it.
    let way = format!("ferro config set download.mirror '{place}'");
    assert!(made.contains(&way), "{made}");

    let (code, info) = world.json("keeper", &["mirror", "show", &place]);
    assert_eq!((code, &info["files"]["files"]), (0, &json!(2)), "{info}");
    assert_eq!(info["systems"][0]["packages"][0]["name"], "test/tool");
    // Behind a server of one's own too.
    let address = world.server.serve_tree("/mine", &world.mirror());
    let (_, from_there) = world.json("keeper", &["mirror", "show", &address]);
    assert_eq!(from_there["systems"], info["systems"]);

    world.machine("new");
    world.ok("new", &["config", "set", "download.mirror", &place]);
    world.ok("new", &["config", "set", "download.mirror_only", "true"]);
    let asked = world.server.asked().len();
    world.ok("new", &["install", "tool"]);
    assert_eq!(world.server.asked().len(), asked, "somebody was asked");
    let command = world.dir.path().join("new/ferro/bin/tool");
    assert_eq!(ferro_testkit::output(&command).stdout, b"tool 1.0.0\n");

    // From the server, where the first is no longer.
    world.machine("another");
    world.ok("another", &["config", "set", "download.mirror", &address]);
    world.server.refuse("/tool-1.0.0.tar.gz", 404);
    world.ok("another", &["install", "tool"]);
}

#[test]
fn exit_codes_say_what_a_mirror_lacks() {
    let world = World::new();
    let place = world.mirror().display().to_string();
    world.machine("keeper");
    world.server.refuse("/tool-1.0.0.tar.gz", 404);
    let create = ["mirror", "create", &place, "tool", "library", "--yes"];
    let (code, done) = world.json("keeper", &create);
    assert_eq!(code, 1, "{done}");
    assert_eq!(done["missed"][0]["name"], "test/tool", "{done}");
    let (code, said) = world.said("keeper", &["mirror", "update", &place, "--yes"]);
    assert!(code == 1 && said.contains("tries again"), "{said}");
    world.server.refuse("/tool-1.0.0.tar.gz", 200);
    world.ok("keeper", &["mirror", "update", &place, "--yes"]);
    world.ok("keeper", &["mirror", "verify", &place]);

    let sha256 = world.mirror().join("sha256");
    let above = std::fs::read_dir(&sha256).unwrap().next().unwrap().unwrap();
    std::fs::remove_dir_all(above.path()).unwrap();
    let (code, said) = world.said("keeper", &["mirror", "verify", &place]);
    assert!(code == 1 && said.contains("missing"), "{said}");
    let (code, check) = world.json("keeper", &["mirror", "verify", &place]);
    assert_eq!((code, &check["good"]), (1, &json!(false)), "{check}");
}

#[test]
fn nothing_is_removed_without_a_word() {
    let world = World::new();
    let place = world.mirror().display().to_string();
    world.machine("keeper");
    world.ok("keeper", &["mirror", "create", &place, "tool", "--yes"]);
    let registries = world.dir.path().join("shared");
    publish_tool(
        &world.server,
        &registries,
        "test",
        "tool",
        "2.0.0",
        &["library"],
    );
    let said = world.ok("keeper", &["mirror", "update", &place, "--yes"]);
    assert!(said.contains("No longer needed: 1 file,"), "{said}");
    let count = || {
        let above = std::fs::read_dir(world.mirror().join("sha256")).unwrap();
        above
            .flat_map(|above| std::fs::read_dir(above.unwrap().path()).unwrap())
            .count()
    };
    assert_eq!(count(), 3);

    // The registry is not here for a while: what the mirror has of it may be the last.
    world.ok("keeper", &["tap", "remove", "test"]);
    let prune = ["mirror", "update", &place, "--prune"];
    let said = world.ok("keeper", &[&prune[..], &["--yes"]].concat());
    assert!(
        said.contains("They stay") && said.contains("nothing was removed"),
        "{said}"
    );
    assert_eq!(count(), 3);

    // Nothing to download, and nobody to agree.
    world.machine("keeper");
    let (code, said) = world.said("keeper", &prune);
    assert_eq!((code, count()), (1, 3), "{said}");
    let said = world.ok("keeper", &[&prune[..], &["--yes"]].concat());
    assert!(said.contains("To remove: 1 file,"), "{said}");
    assert_eq!(count(), 2);
}

/// Addresses with a password, and settings an older FERRO would refuse for nothing.
#[test]
fn the_settings_of_a_mirror_are_written_only_when_they_are_used() {
    let world = World::new();
    let set = |value: &str| world.said("one", &["config", "set", "download.mirror", value]);
    for value in [
        "https://me:secret@example.org/mirror",
        "relative",
        "http://example.org",
    ] {
        let (code, said) = set(value);
        assert!(
            code != 0 && said.contains("without login"),
            "{value}: {said}"
        );
    }
    let file = world.dir.path().join("one/ferro/config.toml");
    world.ok("one", &["config", "set", "download.retries", "1"]);
    assert!(!std::fs::read_to_string(&file).unwrap().contains("mirror"));
    assert_eq!(set("https://example.org/mirror").0, 0);
    assert!(std::fs::read_to_string(&file).unwrap().contains("mirror"));
    assert_eq!(set("").0, 0);
    assert!(!std::fs::read_to_string(&file).unwrap().contains("mirror"));
}

#[test]
fn a_system_is_taken_away_once_it_is_agreed_to() {
    let world = World::new();
    let place = world.mirror().display().to_string();
    world.machine("keeper");
    let two = ["--system", "arm64_tahoe", "--system", "x86_64_linux"];
    let create = ["mirror", "create", &place, "tool", "--yes"];
    world.ok("keeper", &[&create[..], &two].concat());
    // The only file here that is for one of them alone.
    let catalogs = world.mirror().join("homebrew/internal");
    let its = catalogs.join("packages.arm64_tahoe.jws.json");
    std::fs::create_dir_all(&catalogs).unwrap();
    std::fs::write(&its, "{}").unwrap();

    let update = ["mirror", "update", &place, "--without-system"];
    let (code, said) = world.said("keeper", &[&update[..], &["arm64_sonoma"]].concat());
    assert!(
        code == 1 && said.contains("arm64_tahoe, x86_64_linux"),
        "{said}"
    );
    let without = [&update[..], &["arm64_tahoe"]].concat();
    let dry = world.ok("keeper", &[&without[..], &["--dry-run"]].concat());
    assert!(
        dry.contains("No longer for arm64_tahoe. To remove, as nothing else needs it: 1 file,"),
        "{dry}"
    );
    // Nobody is there to agree.
    assert_eq!(world.said("keeper", &without).0, 1);
    assert!(its.exists());
    let done = world.ok("keeper", &[&without[..], &["--yes"]].concat());
    assert!(done.contains("removed      1 file"), "{done}");
    assert!(!its.exists());
    let (_, info) = world.json("keeper", &["mirror", "show", &place]);
    assert_eq!(info["systems"].as_array().unwrap().len(), 1, "{info}");
    assert_eq!(info["files"]["files"], 2, "{info}");
    world.ok("keeper", &["mirror", "verify", &place]);
}
