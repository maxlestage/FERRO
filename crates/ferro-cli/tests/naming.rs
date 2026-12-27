//! A package and an application of Homebrew that have the same name, and applications
//! beside FERRO's own packages: each command is about the one that was named.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::Command;

use ferro_core::homebrew::cask::CaskEntry;
use ferro_core::homebrew::{Catalog, Index, Tag, store::Store};
use ferro_testkit::{TempDir, TestServer, publish_tool};
use serde_json::json;

struct World {
    dir: TempDir,
    server: TestServer,
}

impl World {
    /// `mine`, of FERRO, then `docker`, a package and an application, and `font-one`, an
    /// application.
    fn new() -> World {
        let world = World {
            dir: TempDir::new("cli-naming"),
            server: TestServer::start(),
        };
        let home = world.home();
        std::fs::create_dir_all(&home).unwrap();
        let config = format!(
            "[homebrew]\nprefix = \"{}\"\napi = \"{}\"\n[download]\nretries = 0\n",
            world.prefix().display(),
            world.server.url("")
        );
        std::fs::write(home.join("config.toml"), config).unwrap();
        world.publish("1");
        world.ferro("install --yes mine", 0);
        world.keg("docker");
        world.cask("docker");
        world.cask("font-one");
        world
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("ferro")
    }

    fn prefix(&self) -> PathBuf {
        self.dir.path().join("prefix")
    }

    fn publish(&self, version: &str) {
        let registries = self.home().join("registries");
        publish_tool(&self.server, &registries, "test", "mine", version, &[]);
    }

    fn keg(&self, name: &str) {
        let keg = self.prefix().join("Cellar").join(name).join("1");
        std::fs::create_dir_all(keg.join("bin")).unwrap();
        std::fs::write(keg.join("bin").join(name), "").unwrap();
        let receipt = json!({
            "installed_on_request": true,
            "poured_from_bottle": true,
            "source": { "tap": "homebrew/core", "spec": "stable" },
        });
        std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
    }

    fn cask(&self, token: &str) {
        let room = self.prefix().join("Caskroom").join(token);
        std::fs::create_dir_all(room.join("3")).unwrap();
        let casks = room.join(".metadata/3/20260101000000.000/Casks");
        std::fs::create_dir_all(&casks).unwrap();
        let entry = json!({ "token": token, "version": "3" });
        std::fs::write(casks.join(format!("{token}.json")), entry.to_string()).unwrap();
        let receipt = json!({
            "source": { "version": "3", "tap": "homebrew/cask" },
            "installed_on_request": true,
            "uninstall_artifacts": [],
        });
        let file = room.join(".metadata/INSTALL_RECEIPT.json");
        std::fs::write(file, receipt.to_string()).unwrap();
    }

    /// The catalog of Homebrew, where the applications have a newer version.
    fn catalog(&self) {
        let newer = |token: &str| CaskEntry {
            token: token.into(),
            version: "4".into(),
            urls: vec!["https://example.com/font.zip".into()],
            sha256: Some("0".repeat(64)),
            artifacts: vec![json!({ "font": ["Test.ttf"] })],
            ..CaskEntry::default()
        };
        let catalog = Catalog {
            generated_at: 1_798_070_400,
            casks: vec![newer("docker"), newer("font-one")],
            ..Catalog::default()
        };
        let ferro = ferro_core::Ferro::open(ferro_config::Paths::at(self.home())).unwrap();
        let macos = Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
        let tag = Tag::of(ferro.platform(), macos.ok().as_deref()).unwrap();
        let file = Store::new(&self.home().join("homebrew"), &tag).index_file();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        Index::write(&file, &catalog, &tag).unwrap();
        // On an Intel Mac, FERRO knows what Homebrew last compiled for them: not here.
        let last = Store::new(&self.home().join("homebrew"), &tag).last_file();
        Index::write(&last, &Catalog::default(), &tag).unwrap();
        std::fs::write(file.with_extension("etag"), "\"one\"").unwrap();
    }

    /// All it said, when it ended with `code`.
    fn ferro(&self, args: &str, code: i32) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_ferro"))
            .args(args.split_whitespace())
            .env("FERRO_HOME", self.home())
            .env("HOME", self.dir.path())
            .env("NO_COLOR", "1")
            .env_remove("FERRO_HOMEBREW")
            .env_remove("HOMEBREW_PREFIX")
            .output()
            .unwrap();
        let mut said = String::from_utf8_lossy(&output.stdout).into_owned();
        said.push_str(&String::from_utf8_lossy(&output.stderr));
        assert_eq!(output.status.code(), Some(code), "{args}: {said}");
        said
    }

    /// What is installed: of FERRO, the packages of Homebrew, and its applications.
    fn there(&self) -> (bool, bool, bool, bool) {
        let mine = self.ferro("list", 0).contains("mine");
        let at = |path: &str| self.prefix().join(path).exists();
        (
            mine,
            at("Cellar/docker"),
            at("Caskroom/docker"),
            at("Caskroom/font-one"),
        )
    }
}

#[test]
fn the_application_that_is_named_is_the_one_that_goes() {
    let world = World::new();
    let said = world.ferro("uninstall --yes homebrew/cask/docker", 0);
    assert!(said.contains("docker       3 uninstalled"), "{said}");
    assert_eq!(world.there(), (true, true, false, true));

    // It is not there any more: the package is still not the one that was named.
    let said = world.ferro("uninstall --yes homebrew/cask/docker", 1);
    assert_eq!(said, "error: homebrew/cask/docker is not installed\n");
    assert_eq!(world.there(), (true, true, false, true));

    world.cask("docker");
    world.ferro("uninstall --yes homebrew/docker", 0);
    assert_eq!(world.there(), (true, false, true, true));

    // Alone with this name, the short one is enough.
    world.ferro("uninstall --yes docker", 0);
    assert_eq!(world.there(), (true, false, false, true));
}

#[test]
fn a_package_of_ferro_and_an_application_go_together() {
    let world = World::new();
    let said = world.ferro("uninstall --yes mine font-one", 0);
    assert!(said.contains("font-one     3 uninstalled"), "{said}");
    assert_eq!(world.there(), (false, true, true, false));
}

#[test]
fn a_package_of_ferro_and_an_application_are_upgraded_together() {
    let world = World::new();
    world.catalog();
    world.publish("2");
    let said = world.ferro("upgrade --dry-run mine font-one homebrew/cask/docker", 0);
    for line in [
        "  mine 2 (test), replaces 1",
        "  font-one 4 (homebrew cask), replaces 3",
        "  docker 4 (homebrew cask), replaces 3",
    ] {
        assert!(said.lines().any(|l| l == line), "{line}: {said}");
    }
}

#[test]
fn what_cannot_be_done_of_an_application_is_said_before_anything_is() {
    let world = World::new();
    world.catalog();
    world.publish("2");
    let all = world.there();
    for command in ["upgrade", "install --force", "uninstall"] {
        let said = world.ferro(&format!("{command} --yes mine homebrew/cask/nothere"), 1);
        assert!(
            said.contains("error:") && said.contains("nothere"),
            "{said}"
        );
        assert_eq!(world.there(), all, "{command}: {said}");
        let list = world.ferro("list --versions", 0);
        let mine = list.lines().find(|line| line.starts_with("mine")).unwrap();
        assert!(!mine.contains('2'), "{command}: {mine}: {said}");
    }
}

#[test]
fn what_is_only_for_packages_says_so_of_an_application() {
    let world = World::new();
    for command in ["why", "pin", "unpin", "verify", "versions"] {
        for name in ["font-one", "homebrew/cask/font-one"] {
            let said = world.ferro(&format!("{command} {name}"), 1);
            let expected = format!(
                "error: font-one is an application of Homebrew (a cask): `ferro {command}` is \
                 only for packages\n"
            );
            assert_eq!(said, expected);
        }
    }
    let said = world.ferro("why homebrew/cask/docker", 1);
    assert!(
        said.contains("docker is an application of Homebrew"),
        "{said}"
    );
}

/// `python@3.14` is the one of Homebrew when it is there, and FERRO's own `python3.14` when it
/// is not: neither is taken for the other.
#[test]
fn a_package_of_a_line_is_the_one_that_has_this_name() {
    let world = World::new();
    let registries = world.home().join("registries");
    for name in ["python3.14", "node24", "node"] {
        publish_tool(&world.server, &registries, "test", name, "24.1.0", &[]);
    }
    let of_test = "test/python3.14 test/node24 test/node";
    world.ferro(&format!("install --yes {of_test}"), 0);
    let database = rusqlite::Connection::open(world.home().join("db/ferro.sqlite")).unwrap();
    for table in ["installed", "transactions"] {
        let official = format!("UPDATE {table} SET registry = 'official'");
        database.execute(&official, []).unwrap();
    }
    drop(database);
    let ours = |name: &str| world.home().join("packages").join(name).exists();
    let theirs = |name: &str| world.prefix().join("Cellar").join(name).exists();

    world.keg("python@3.14");
    world.keg("node@24");
    for command in ["why", "versions"] {
        let said = world.ferro(&format!("{command} python@3.14"), 0);
        assert!(!said.contains("24.1.0"), "{command}: {said}");
        let said = world.ferro(&format!("{command} python3.14"), 0);
        assert!(said.contains("24.1.0"), "{command}: {said}");
    }
    // It is looked for at Homebrew, whose catalog is not here.
    let said = world.ferro("info python@3.14", 1);
    assert!(said.contains("the catalog of Homebrew"), "{said}");
    world.ferro("uninstall --yes python@3.14 node@24", 0);
    assert!(!theirs("python@3.14") && !theirs("node@24"));
    assert!(ours("python3.14") && ours("node24") && ours("node"));

    let said = world.ferro("why python@3.14", 0);
    assert!(said.contains("python3.14 24.1.0"), "{said}");
    world.ferro("uninstall --yes python@3.14 node@24", 0);
    assert!(!ours("python3.14") && !ours("node24"));
    // One of a Homebrew that FERRO does not take care of has no name of FERRO's.
    world.keg("python@3.14");
    std::fs::create_dir_all(world.prefix().join("Library/Homebrew")).unwrap();
    let undone = world.ferro("rollback --yes python3.14", 0);
    assert!(ours("python3.14"), "{undone}");
    let config = world.home().join("config.toml");
    let followed = std::fs::read_to_string(&config).unwrap();
    let api = format!("[homebrew]\napi = \"{}\"\n", world.server.url(""));
    std::fs::write(&config, api).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ferro"))
        .args(["uninstall", "--yes", "python@3.14"])
        .env("FERRO_HOME", world.home())
        .env("HOME", world.dir.path())
        .env("HOMEBREW_PREFIX", world.prefix())
        .env_remove("FERRO_HOMEBREW")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(!ours("python3.14") && theirs("python@3.14"));
    std::fs::write(&config, followed).unwrap();

    // One that goes from line to line is not the package of a line.
    world.ferro("uninstall --yes node@24", 1);
    assert!(ours("node"));
}
