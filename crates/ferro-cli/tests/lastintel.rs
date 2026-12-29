//! What Homebrew last compiled for Intel Macs, as the `ferro` binary installs it and tells of
//! it. These tests run anywhere: a catalog that is beside the one of today makes any machine
//! one of these Macs, but for what Homebrew itself is said not to compile.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::Command;

use ferro_core::homebrew::{Bottle, BrewFormula, Catalog, Index, Tag, store::Store};
use ferro_testkit::{Entry, TempDir, TestServer, publish_tool, sha256, tar_gz};
use serde_json::{Value, json};

/// The last catalog is of 2026-08-27, and that of today of 2026-12-24.
const LAST: i64 = 1_787_864_664;
const MADE: i64 = 1_798_070_400;

struct World {
    dir: TempDir,
    server: TestServer,
}

#[derive(Debug)]
struct Said {
    code: Option<i32>,
    out: String,
    err: String,
}

impl World {
    /// `player` needs `codec` and `data`; Homebrew only compiles `data` now.
    fn new() -> World {
        let world = World {
            dir: TempDir::new("cli-last-intel"),
            server: TestServer::start(),
        };
        std::fs::create_dir_all(world.home().join("homebrew")).unwrap();
        let url = world.server.url("");
        let config = format!(
            "[homebrew]\nprefix = \"{}\"\napi = \"{url}\"\nbottles = \"{url}/bottles\"\n\
             taps = \"off\"\n[download]\nretries = 0\n[security]\nadvisories = \"{url}\"\n",
            world.prefix().display(),
        );
        std::fs::write(world.home().join("config.toml"), config).unwrap();
        let then = vec![
            world.formula("player", "1.0", &["codec", "data"]),
            world.formula("codec", "1.0", &[]),
            world.formula("data", "1.0", &[]),
        ];
        let last = |formula| BrewFormula {
            last: Some("2026-08-27".into()),
            ..formula
        };
        let gone = |name: &str, needs: &[&str]| BrewFormula {
            bottle: None,
            ..world.formula(name, "2.0", needs)
        };
        let now = vec![
            gone("player", &["codec", "data"]),
            gone("codec", &[]),
            world.formula("data", "2.0", &[]),
        ];
        let tag = world.tag();
        let store = Store::new(&world.home().join("homebrew"), &tag);
        let write = |file: PathBuf, generated_at, formulas| {
            let catalog = Catalog {
                generated_at,
                homebrew_version: "7.0.0".into(),
                formulas,
                ..Catalog::default()
            };
            Index::write(&file, &catalog, &tag).unwrap();
        };
        write(store.index_file(), MADE, now);
        write(
            store.last_file(),
            LAST,
            then.into_iter().map(last).collect(),
        );
        std::fs::write(store.index_file().with_extension("etag"), "").unwrap();
        world
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("ferro")
    }

    fn prefix(&self) -> PathBuf {
        self.dir.path().join("prefix")
    }

    fn tag(&self) -> Tag {
        let ferro = ferro_core::Ferro::open(ferro_config::Paths::at(self.home())).unwrap();
        let macos = Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
        Tag::of(ferro.platform(), macos.ok().as_deref()).unwrap()
    }

    fn formula(&self, name: &str, version: &str, needs: &[&str]) -> BrewFormula {
        let command = Entry::bin(&format!("{name}/{version}/bin/{name}"), "#!/bin/sh\n");
        let bottle = tar_gz(&[command]);
        let sha256 = sha256(&bottle);
        let path = format!("/bottles/{name}/blobs/sha256:{sha256}");
        self.server.serve(&path, bottle);
        BrewFormula {
            name: name.into(),
            version: version.into(),
            description: format!("The program {name}"),
            source: format!("https://github.com/{name}/{name}/archive/v{version}.tar.gz"),
            dependencies: needs.iter().map(|need| (*need).to_owned()).collect(),
            bottle: Some(Bottle {
                sha256,
                cellar: ":any".into(),
                tag: None,
            }),
            ..BrewFormula::default()
        }
    }

    fn ferro(&self, args: &str) -> Said {
        let output = Command::new(env!("CARGO_BIN_EXE_ferro"))
            .args(args.split_whitespace())
            .env_clear()
            .env("HOME", self.dir.path())
            .env("PATH", "/usr/bin:/bin")
            .env("FERRO_HOME", self.home())
            .env("NO_COLOR", "1")
            .env("LC_ALL", "C.UTF-8")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        Said {
            code: output.status.code(),
            out: String::from_utf8(output.stdout).unwrap(),
            err: String::from_utf8(output.stderr).unwrap(),
        }
    }

    fn json(&self, args: &str) -> Value {
        let said = self.ferro(args);
        serde_json::from_str(&said.out).unwrap_or_else(|e| panic!("{e}: {said:?}"))
    }

    fn installed(&self) -> Vec<String> {
        let entries = std::fs::read_dir(self.prefix().join("Cellar"));
        let entries = entries.into_iter().flatten().flatten();
        let names = entries.map(|entry| entry.file_name().into_string().unwrap());
        let mut names: Vec<_> = names.filter(|name| !name.starts_with('.')).collect();
        names.sort();
        names
    }
}

/// This machine has the libraries packages expect of the system.
fn ready() -> bool {
    !cfg!(target_os = "linux") || !ferro_core::homebrew::runtime::missing_runtime().any()
}

const HOW: &str = "The last one it compiled for Intel Macs, 1.0 of 2026-08-27, is still there: \
                   neither it nor the other package it needs gets corrections any more. To have \
                   it all the same: `ferro brew install --last-intel player`";

#[test]
fn it_is_refused_unless_it_is_asked_for_and_accepted() {
    if !ready() {
        return;
    }
    let world = World::new();
    for args in [
        "install player",
        "install player --yes",
        "brew install player --yes",
        "install homebrew/player data --yes",
    ] {
        let told = world.ferro(args);
        assert_eq!(told.code, Some(1), "{args}: {told:?}");
        let how = HOW.replace(
            "--last-intel player",
            match args.contains("data") {
                true => "--last-intel player data",
                false => "--last-intel player",
            },
        );
        assert!(told.err.contains(&how), "{args}: {told:?}");
    }
    // Nobody can be asked here.
    for args in [
        "install --last-intel player",
        "brew install --last-intel player",
    ] {
        let told = world.ferro(args);
        assert_eq!(told.code, Some(1), "{args}: {told:?}");
        assert!(told.err.contains("nothing was installed"), "{told:?}");
        assert!(told.err.contains("(`--yes` accepts)"), "{told:?}");
    }
    let told = world.ferro("brew install --last-intel player --dry-run");
    assert_eq!(told.code, Some(0), "{told:?}");
    let all = format!("{}{}", told.out, told.err);
    for line in [
        "codec 1.0 (homebrew, the last one for Intel Macs), dependency",
        "data 2.0 (homebrew), dependency",
        "player 1.0 (homebrew, the last one for Intel Macs)",
        "2 of these 3 packages are the last ones Homebrew compiled for Intel Macs, as of \
         2026-08-27: they get no corrections any more, not even of security. Once installed, \
         `ferro audit --vulnerabilities` says what is known against them",
        "it is not signed by Homebrew",
    ] {
        assert!(all.contains(line), "{line}: {all}");
    }
    assert!(world.installed().is_empty());
}

#[test]
fn once_installed_it_is_never_said_to_be_up_to_date() {
    if !ready() {
        return;
    }
    let world = World::new();
    let told = world.ferro("install --last-intel player --yes");
    assert_eq!(told.code, Some(0), "{told:?}");
    assert_eq!(world.installed(), ["codec", "data", "player"]);

    let last = "2 packages are the last ones Homebrew compiled for Intel Macs (2026-08-27), \
                without any corrections since: codec, player. `ferro audit --vulnerabilities` \
                says what is known against them";
    for args in ["outdated", "brew outdated"] {
        let told = world.ferro(args);
        assert_eq!(told.code, Some(0), "{told:?}");
        assert!(told.err.contains(last), "{args}: {told:?}");
        let row = "player         1.0 → 2.0  (not compiled for Intel Macs)";
        assert!(told.out.contains(row), "{args}: {told:?}");
        assert!(!told.out.contains("up to date"), "{args}: {told:?}");
    }
    let rows = world.json("brew outdated --json");
    assert_eq!(rows[1]["last_intel"], json!(true), "{rows}");
    let told = world.ferro("upgrade");
    assert_eq!(told.code, Some(0), "{told:?}");
    assert!(told.err.contains("player stays as it is"), "{told:?}");
    assert!(told.err.contains(last), "{told:?}");
    assert!(!format!("{told:?}").contains("up to date"), "{told:?}");

    let told = world.ferro("info player");
    let row = "Intel Macs    1.0 is the last one compiled for them (2026-08-27): it is the one \
               here, and gets no corrections any more";
    assert!(told.out.contains(row), "{told:?}");
    let told = world.ferro("search player");
    let row = "The program player  (homebrew, the last one for Intel Macs)";
    assert!(told.out.contains(row), "{told:?}");
    let told = world.ferro("doctor");
    assert!(
        told.out
            .contains("last ones Homebrew compiled for Intel Macs"),
        "{told:?}"
    );

    // To install it again is to install it.
    let told = world.ferro("brew reinstall player --yes");
    assert_eq!(told.code, Some(1), "{told:?}");
    assert!(
        told.err
            .contains("`ferro brew reinstall --last-intel player`")
    );
    let told = world.ferro("brew reinstall --last-intel player --yes");
    assert_eq!(told.code, Some(0), "{told:?}");
}

#[test]
fn what_is_known_against_it_is_said_with_no_version_to_go_to() {
    if !ready() {
        return;
    }
    let world = World::new();
    world.ferro("install --last-intel codec --yes");
    let hit = json!({ "results": [{ "vulns": [{ "id": "CVE-2026-1" }] }] });
    world.server.serve("/v1/querybatch", hit.to_string());
    let known = json!({ "vulns": [{
        "id": "CVE-2026-1", "summary": "A hole",
        "affected": [{ "ranges": [{ "type": "GIT", "repo": "https://github.com/codec/codec",
            "events": [{ "introduced": "0" }, { "fixed": "abc" }],
            "database_specific": { "versions": [{ "introduced": "0" }, { "fixed": "2.0" }] } }] }],
    }] });
    world.server.serve("/v1/query", known.to_string());
    let told = world.ferro("audit --vulnerabilities");
    assert!(told.out.contains("CVE-2026-1"), "{told:?}");
    let held = "it stays at this version: it is the last one Homebrew compiled for Intel Macs, \
                and 2.0 is not compiled for them";
    assert!(told.out.contains(held), "{told:?}");
}

#[test]
fn nothing_else_brings_it() {
    if !ready() {
        return;
    }
    let world = World::new();
    let file = world.dir.path().join("Brewfile");
    std::fs::write(&file, "brew \"player\"\n").unwrap();
    let told = world.ferro(&format!("brew bundle --yes --file {}", file.display()));
    assert_ne!(told.code, Some(0), "{told:?}");
    assert!(
        format!("{told:?}").contains("--last-intel player"),
        "{told:?}"
    );
    for args in [
        "upgrade --last-intel",
        "brew upgrade --last-intel",
        "brew bundle --last-intel",
    ] {
        assert_eq!(world.ferro(args).code, Some(2), "{args}");
    }
    assert!(world.installed().is_empty());

    // The option means nothing elsewhere than on these Macs, and is not passed over.
    let store = Store::new(&world.home().join("homebrew"), &world.tag());
    let other = Catalog {
        generated_at: 5,
        ..Catalog::default()
    };
    Index::write(&store.index_file(), &other, &world.tag()).unwrap();
    let told = world.ferro("brew install --last-intel player");
    assert_eq!(told.code, Some(1), "{told:?}");
    // On one of them, that catalog is of the time when Homebrew still compiled for it.
    let why = if world.tag().is_intel_mac() {
        "when it still did"
    } else {
        "this machine is not one of them"
    };
    assert!(told.err.contains(why), "{told:?}");
    assert_eq!(world.ferro("install --last-intel player").code, Some(1));
}

/// Nothing newer came since: it has no corrections either.
#[test]
fn the_version_of_today_is_not_up_to_date_when_it_is_the_last_one() {
    if !ready() {
        return;
    }
    let world = World::new();
    let store = Store::new(&world.home().join("homebrew"), &world.tag());
    let today = Catalog {
        generated_at: MADE,
        formulas: vec![BrewFormula {
            bottle: None,
            ..world.formula("codec", "1.0", &[])
        }],
        ..Catalog::default()
    };
    Index::write(&store.index_file(), &today, &world.tag()).unwrap();
    world.ferro("install --last-intel codec --yes");
    assert_eq!(world.installed(), ["codec"]);
    for args in [
        "outdated",
        "brew outdated",
        "upgrade",
        "brew upgrade",
        "brew upgrade codec",
        "upgrade codec",
    ] {
        let told = world.ferro(args);
        assert_eq!(told.code, Some(0), "{args}: {told:?}");
        assert!(
            !format!("{told:?}").contains("up to date"),
            "{args}: {told:?}"
        );
    }
}

/// The day Homebrew stops publishing a catalog for these Macs.
#[test]
fn it_goes_on_without_any_catalog_of_homebrew() {
    if !ready() {
        return;
    }
    let world = World::new();
    let store = Store::new(&world.home().join("homebrew"), &world.tag());
    std::fs::remove_file(store.index_file()).unwrap();
    std::fs::remove_file(store.index_file().with_extension("etag")).unwrap();
    let path = format!("/internal/packages.{}.jws.json", world.tag());
    world.server.refuse(&path, 404);
    let told = world.ferro("install --last-intel player --yes");
    assert_eq!(told.code, Some(0), "{told:?}");
    assert_eq!(world.installed(), ["codec", "data", "player"]);
    assert_eq!(world.server.hits(&path), 1);
    // It is not looked for at each command, nor complained of.
    let told = world.ferro("outdated");
    assert!(
        told.err.contains("3 packages are the last ones"),
        "{told:?}"
    );
    assert!(!told.err.contains("could not be refreshed"), "{told:?}");
    let told = world.ferro("update homebrew");
    assert_eq!(told.code, Some(0), "{told:?}");
    let said = "the ones here: no catalog is published for Intel Macs";
    assert!(told.out.contains(said), "{told:?}");
    assert_eq!(world.server.hits(&path), 2);
}

/// An empty catalog says nothing of what is there.
#[test]
fn nothing_is_up_to_date_without_a_catalog_of_homebrew() {
    let world = World::new();
    let store = Store::new(&world.home().join("homebrew"), &world.tag());
    std::fs::remove_file(store.index_file()).unwrap();
    std::fs::remove_file(store.index_file().with_extension("etag")).unwrap();
    let path = format!("/internal/packages.{}.jws.json", world.tag());
    world.server.refuse(&path, 404);
    // Which another program put there, and the last catalog does not have.
    let keg = world.prefix().join("Cellar/other/1");
    std::fs::create_dir_all(&keg).unwrap();
    let receipt = json!({
        "poured_from_bottle": true, "installed_on_request": true,
        "source": { "tap": "homebrew/core", "spec": "stable" },
    });
    std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
    std::fs::create_dir_all(world.prefix().join("opt")).unwrap();
    std::os::unix::fs::symlink(&keg, world.prefix().join("opt/other")).unwrap();
    let casks = "Caskroom/font-one/.metadata/3/20260101000000.000/Casks";
    let casks = world.prefix().join(casks);
    std::fs::create_dir_all(&casks).unwrap();
    std::fs::create_dir_all(world.prefix().join("Caskroom/font-one/3")).unwrap();
    let entry = json!({ "token": "font-one", "version": "3" });
    std::fs::write(casks.join("font-one.json"), entry.to_string()).unwrap();
    let none = "Homebrew publishes no catalog for Intel Macs any more, or did not give it just now";
    for args in [
        "outdated",
        "brew outdated",
        "upgrade",
        "brew upgrade",
        "upgrade other",
        "brew upgrade other",
        "brew upgrade --cask",
        "brew outdated --cask",
        "brew install --cask nothing",
        "brew install nothing",
        "install homebrew/nothing",
        "info homebrew/nothing",
        "doctor",
    ] {
        let told = world.ferro(args);
        let all = format!("{}{}", told.out, told.err);
        assert!(all.contains(none), "{args}: {told:?}");
        assert!(!all.contains("up to date"), "{args}: {told:?}");
    }
}

/// What has to be accepted is before anything is there, FERRO's own packages included.
#[test]
fn nothing_is_installed_before_it_is_accepted() {
    if !ready() {
        return;
    }
    let world = World::new();
    let registries = world.home().join("registries");
    publish_tool(&world.server, &registries, "test", "mine", "1.0.0", &[]);
    let mine = || world.ferro("list").out.contains("mine");
    let told = world.ferro("install --last-intel mine player");
    assert_eq!(told.code, Some(1), "{told:?}");
    assert!(told.err.contains("nothing was installed"), "{told:?}");
    assert!(!mine() && world.installed().is_empty(), "{told:?}");
    let told = world.ferro("install --last-intel mine player --yes");
    assert_eq!(told.code, Some(0), "{told:?}");
    assert!(mine(), "{told:?}");
    assert_eq!(world.installed(), ["codec", "data", "player"]);
    let warned = told.err.matches("are the last ones Homebrew compiled");
    assert_eq!(warned.count(), 1, "{told:?}");
}
