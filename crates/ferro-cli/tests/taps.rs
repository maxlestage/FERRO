//! The packages and the applications that Homebrew installed from another tap than its own,
//! as the `ferro` binary tells them: never mixed up with those of the same name in Homebrew's
//! own catalog, called by their full name, and never passed over in silence.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::Command;

use ferro_core::homebrew::cask::CaskEntry;
use ferro_core::homebrew::{Bottle, BrewFormula, Catalog, Index, Tag, store::Store};
use ferro_testkit::{TempDir, TestServer};
use serde_json::{Value, json};

struct World {
    dir: TempDir,
    server: TestServer,
}

/// What a command answered.
#[derive(Debug)]
struct Said {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Said {
    fn json(&self) -> Value {
        serde_json::from_str(&self.out).unwrap_or_else(|e| panic!("{e}: {self:?}"))
    }

    /// The row of a table.
    fn row(&self, name: &str) -> String {
        let mut lines = self.out.lines().map(str::trim);
        let line = lines.find_map(|line| line.strip_prefix(name));
        let line = line.unwrap_or_else(|| panic!("no {name}: {self:?}"));
        line.trim().to_owned()
    }
}

fn formula(name: &str, needs: &[&str]) -> BrewFormula {
    BrewFormula {
        name: name.into(),
        version: "2".into(),
        description: format!("The {name} of Homebrew"),
        homepage: format!("https://example.com/{name}"),
        dependencies: needs.iter().map(|&n| n.into()).collect(),
        bottle: Some(Bottle {
            sha256: "0".repeat(64),
            cellar: ":any".into(),
            tag: None,
        }),
        ..BrewFormula::default()
    }
}

fn cask(token: &str, version: &str, needs: &[&str]) -> CaskEntry {
    let mut cask = CaskEntry {
        token: token.into(),
        version: version.into(),
        description: format!("The {token} of Homebrew"),
        urls: vec!["https://example.com/font.zip".into()],
        sha256: Some("0".repeat(64)),
        artifacts: vec![json!({ "font": ["Test.ttf"] })],
        ..CaskEntry::default()
    };
    cask.depends_on.casks = needs.iter().map(|&n| n.into()).collect();
    cask
}

/// `app` needs `library`, which needs `deep`; `viewer` is an application, which
/// needs `base`.
fn catalog() -> Catalog {
    Catalog {
        generated_at: 4_000_000_000,
        formulas: vec![
            BrewFormula {
                service: Some(json!({ "service_run_args": [["/bin/true"]] })),
                steps: vec![json!({
                    "type": "symlink",
                    "source": { "path": "/nowhere", "base": "absolute" },
                    "target": { "path": "of-homebrew", "base": "var" },
                    "uninstall": true,
                })],
                ..formula("app", &["library"])
            },
            formula("library", &["deep"]),
            formula("deep", &[]),
            formula("user", &["app"]),
            formula("made", &[]),
            BrewFormula {
                version: "1".into(),
                ..formula("small", &[])
            },
        ],
        casks: vec![cask("viewer", "2", &["base"]), cask("base", "1", &[])],
        ..Catalog::default()
    }
}

impl World {
    /// `app` and `only`, packages, and `viewer`, an application, from `acme/tools`; `made`,
    /// compiled from its development version. `only` has no namesake.
    fn new() -> World {
        let world = World {
            dir: TempDir::new("cli-taps"),
            server: TestServer::start(),
        };
        std::fs::create_dir_all(world.home()).unwrap();
        let config = format!(
            "[homebrew]\nprefix = \"{}\"\napi = \"{}\"\n[download]\nretries = 0\n\
             [security]\nadvisories = \"{}\"\n",
            world.prefix().display(),
            world.server.url(""),
            world.server.url("")
        );
        std::fs::write(world.home().join("config.toml"), config).unwrap();
        let store = Store::new(&world.home().join("homebrew"), &world.tag());
        let file = store.index_file();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        Index::write(&file, &catalog(), &world.tag()).unwrap();
        std::fs::write(file.with_extension("etag"), "\"one\"").unwrap();

        let theirs = json!({ "tap": "acme/tools", "spec": "stable" });
        world.keg("app", &["small"], &theirs);
        world.keg(
            "small",
            &[],
            &json!({ "tap": "homebrew/core", "spec": "stable" }),
        );
        world.keg("only", &[], &theirs);
        world.keg(
            "made",
            &[],
            &json!({ "tap": "homebrew/core", "spec": "head" }),
        );
        world.cask("viewer", "acme/tools");
        world
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("ferro")
    }

    fn prefix(&self) -> PathBuf {
        self.dir.path().join("prefix")
    }

    fn keg(&self, name: &str, needs: &[&str], source: &Value) {
        let needs = needs
            .iter()
            .map(|n| json!({ "full_name": n, "version": "1", "declared_directly": true }));
        let receipt = json!({
            "installed_on_request": true,
            "poured_from_bottle": true,
            "time": 1_700_000_000,
            "runtime_dependencies": needs.collect::<Vec<_>>(),
            "source": source,
        });
        let keg = self.prefix().join("Cellar").join(name).join("1");
        std::fs::create_dir_all(keg.join("bin")).unwrap();
        std::fs::write(keg.join("bin").join(name), "").unwrap();
        std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
    }

    fn cask(&self, token: &str, tap: &str) {
        let room = self.prefix().join("Caskroom").join(token);
        std::fs::create_dir_all(room.join("1")).unwrap();
        let metadata = room.join(".metadata");
        let casks = metadata.join("1/20260101000000.000/Casks");
        std::fs::create_dir_all(&casks).unwrap();
        std::fs::write(casks.join(format!("{token}.json")), "{}").unwrap();
        let receipt = json!({
            "source": { "version": "1", "tap": tap },
            "time": 1_700_000_000,
            "installed_on_request": true,
            "uninstall_artifacts": [],
        });
        std::fs::write(metadata.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
    }

    fn tag(&self) -> Tag {
        let ferro = ferro_core::Ferro::open(ferro_config::Paths::at(self.home())).unwrap();
        let macos = Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .map(|output| text(&output.stdout).trim().to_owned());
        Tag::of(ferro.platform(), macos.ok().as_deref()).unwrap()
    }

    fn ferro(&self, args: &str) -> Said {
        let output = Command::new(env!("CARGO_BIN_EXE_ferro"))
            .args(args.split_whitespace())
            .env("FERRO_HOME", self.home())
            .env("HOME", self.dir.path())
            .env("NO_COLOR", "1")
            .env_remove("FERRO_HOMEBREW")
            .env_remove("HOMEBREW_PREFIX")
            .output()
            .unwrap();
        Said {
            code: output.status.code(),
            out: text(&output.stdout),
            err: text(&output.stderr),
        }
    }

    /// Those that are installed.
    fn there(&self) -> Vec<String> {
        let list = self.ferro("brew list").out;
        list.lines().map(str::to_owned).collect()
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

const NAMESAKE: &str = "app stays as it is: it comes from acme/tools, which only Homebrew \
                        follows. The app of Homebrew's own catalog is another package";

#[test]
fn what_its_namesake_needs_is_not_planned() {
    let world = World::new();
    let commands = ["install", "upgrade", "brew install", "brew upgrade"];
    for (name, why) in [
        ("app", NAMESAKE),
        ("acme/tools/app", NAMESAKE),
        ("homebrew/app", NAMESAKE),
        (
            "only",
            "only stays as it is: it comes from acme/tools, which only Homebrew follows",
        ),
    ] {
        for command in commands {
            let said = world.ferro(&format!("{command} {name} --dry-run"));
            let whole = format!("{}{}", said.out, said.err);
            assert_eq!(said.code, Some(0), "{said:?}");
            assert!(said.err.contains(&format!("{why}\n")), "{said:?}");
            for needed in ["library", "deep", "up to date"] {
                assert!(!whole.contains(needed), "{command} {name}: {said:?}");
            }
        }
        let said = world.ferro(&format!("brew reinstall {name}"));
        assert_eq!(said.code, Some(1));
        assert!(said.err.contains("comes from acme/tools"), "{said:?}");
    }
    // Neither for what needs the one of Homebrew.
    let said = world.ferro("install user --dry-run");
    let whole = format!("{}{}", said.out, said.err);
    assert!(!whole.contains("library"), "{said:?}");

    // The same for an application, which would have been replaced.
    for command in commands {
        let said = world.ferro(&format!("{command} acme/tools/viewer"));
        assert_eq!(said.code, Some(0), "{said:?}");
        let why = "viewer stays as it is: it comes from acme/tools";
        assert!(said.err.contains(why), "{said:?}");
    }
    let said = world.ferro("brew reinstall --cask viewer");
    assert!(said.err.contains("comes from acme/tools"), "{said:?}");
    let room = world.prefix().join("Caskroom/viewer");
    assert!(room.join("1").is_dir() && !room.join("2").exists());
    assert_eq!(world.server.asked(), Vec::<String>::new());
}

#[test]
fn info_describes_the_one_that_is_installed() {
    let world = World::new();
    for name in ["app", "acme/tools/app"] {
        for command in ["info", "brew info"] {
            let said = world.ferro(&format!("{command} {name}"));
            assert_eq!(said.code, Some(0), "{said:?}");
            assert!(said.out.starts_with("app 1  (acme/tools)\n"), "{said:?}");
            assert_eq!(said.row("Needs"), "small");
            assert_eq!(said.row("Installed"), "1");
            assert!(said.row("Comes from").starts_with("acme/tools"));
            assert!(
                said.row("Not to mix up")
                    .ends_with("`ferro info homebrew/app`")
            );
            assert!(!said.out.contains("of Homebrew\n"), "{said:?}");
        }
    }
    let said = world.ferro("info --json app").json();
    assert_eq!(said["tap"], "acme/tools");
    assert_eq!(said["package"]["version"], "1");
    assert_eq!(said["package"]["dependencies"], json!(["small"]));
    assert_eq!(said["installed"]["tap"], "acme/tools");
    // It has no namesake.
    for name in ["only", "acme/tools/only"] {
        let said = world.ferro(&format!("info {name}"));
        assert!(said.out.starts_with("only 1  (acme/tools)\n"), "{said:?}");
        assert!(!said.out.contains("Not to mix up"), "{said:?}");
    }
    // The one of Homebrew can still be looked at.
    for command in ["info", "brew info"] {
        let said = world.ferro(&format!("{command} homebrew/app"));
        assert!(
            said.out
                .starts_with("app 2  (homebrew)\nThe app of Homebrew\n")
        );
        let here = "no: the one that is here, 1, comes from acme/tools";
        assert_eq!(said.row("Installed"), here);
    }
    // Homebrew's own form.
    let said = world.ferro("brew info --json=v2 app viewer").json();
    let app = &said["formulae"][0];
    assert_eq!(app["full_name"], "acme/tools/app");
    assert_eq!(
        (&app["versions"]["stable"], &app["desc"]),
        (&json!("1"), &json!(""))
    );
    assert_eq!(app["dependencies"], json!(["small"]));
    let viewer = &said["casks"][0];
    assert_eq!(viewer["full_token"], "acme/tools/viewer");
    assert_eq!(
        (&viewer["tap"], &viewer["version"]),
        (&json!("acme/tools"), &json!("1"))
    );
    let said = world.ferro("brew info --json=v2 homebrew/app").json();
    let app = &said["formulae"][0];
    assert_eq!(
        (&app["tap"], &app["installed"]),
        (&json!("homebrew/core"), &json!([]))
    );

    for name in ["viewer", "acme/tools/viewer"] {
        let said = world.ferro(&format!("info {name}"));
        assert!(
            said.out.starts_with("viewer 1  (acme/tools cask)\n"),
            "{said:?}"
        );
        assert!(
            said.row("Not to mix up")
                .ends_with("`ferro info homebrew/cask/viewer`")
        );
    }
    let said = world.ferro("info homebrew/cask/viewer");
    assert!(
        said.out
            .starts_with("viewer 2  (homebrew cask)\nThe viewer of Homebrew\n")
    );
    assert!(said.row("Installed").contains("1, comes from acme/tools"));

    // What it needs is what its receipt says.
    assert_eq!(world.ferro("brew deps app").out, "small\n");
    assert_eq!(world.ferro("brew deps --tree app").out, "app\n└── small\n");
    assert_eq!(world.ferro("brew missing").out, "");
    let said = world.ferro("brew desc app");
    assert_eq!(said.out, "app: not known, it comes from acme/tools\n");
}

#[test]
fn a_full_name_is_a_name() {
    let world = World::new();
    let done = |args: &str, out: &str| {
        let said = world.ferro(args);
        assert_eq!(said.code, Some(0), "{args}: {said:?}");
        assert!(said.out.contains(out), "{args}: {said:?}");
    };
    done("pin acme/tools/app", "app");
    done("brew list --pinned", "app\n");
    done("unpin acme/tools/app", "app");
    done("brew pin acme/tools/app", "app");
    done("brew unpin acme/tools/app", "app");
    done("why acme/tools/app", "app 1");
    done("versions acme/tools/app", "1");
    done("verify acme/tools/app", "1 package checked");
    done("graph acme/tools/app", "app 1");
    // To install it again would be to have the other one.
    assert!(
        !world
            .ferro("verify acme/tools/app")
            .out
            .contains("reinstall")
    );
    let said = world.ferro("reproduce acme/tools/app");
    assert!(said.err.contains("compiled by Homebrew"), "{said:?}");
    done("audit --vulnerabilities acme/tools/app", "app");
    done("brew list acme/tools/app", "Cellar/app/1/bin/app");
    done("brew prefix acme/tools/app", "opt/app\n");
    done("brew cellar acme/tools/app", "Cellar/app\n");
    done("brew caskroom acme/tools/viewer", "Caskroom/viewer\n");
    done("brew uses acme/tools/app", "");
    done("brew missing acme/tools/app", "");

    // From this tap, not from another one, and not one that is not there.
    for name in ["other/tools/app", "acme/tools/none"] {
        for command in ["info", "install", "upgrade", "why", "uninstall"] {
            let said = world.ferro(&format!("{command} {name}"));
            assert_eq!(said.code, Some(1), "{said:?}");
            assert!(
                said.err.contains(&format!("{name} is not installed")),
                "{said:?}"
            );
        }
    }
    assert!(world.there().contains(&"app".to_owned()));
    done("brew uninstall acme/tools/app", "app");
    done("uninstall acme/tools/only", "only");
    done("uninstall acme/tools/viewer", "viewer");
    assert_eq!(world.there(), ["made", "small"]);

    let off = "[homebrew]\nenabled = false\n";
    std::fs::write(world.home().join("config.toml"), off).unwrap();
    let said = world.ferro("install acme/tools/app");
    assert!(said.err.contains("homebrew.enabled"), "{said:?}");
}

#[test]
fn what_its_namesake_does_is_not_done_for_it() {
    let world = World::new();
    let said = world.ferro("brew services");
    assert!(!said.out.contains("app"), "{said:?}");
    let said = world.ferro("brew services start app");
    assert!(
        said.err.contains("FERRO does not know its service"),
        "{said:?}"
    );
    let said = world.ferro("brew postinstall app");
    assert!(said.err.contains("it comes from acme/tools"), "{said:?}");

    // The link the one of Homebrew takes away with it.
    let link = world.prefix().join("var/of-homebrew");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("/nowhere", &link).unwrap();
    assert_eq!(world.ferro("uninstall app").code, Some(0));
    assert!(link.is_symlink());

    // What the other viewer needs can go.
    world.cask("base", "homebrew/cask");
    let said = world.ferro("uninstall homebrew/cask/base");
    assert_eq!(said.code, Some(0), "{said:?}");
}

#[test]
fn what_is_not_compared_is_told() {
    let world = World::new();
    let end = "from other sources than Homebrew's own. Only Homebrew follows them.\n";
    let made = "Not compared: made (it was compiled from its development version).\n";
    let packages = "acme/tools/app, acme/tools/only";
    let none = "Nothing to upgrade.\n";
    let all = format!("Not compared: {packages}, acme/tools/viewer, {end}{made}");
    for (command, expected) in [
        ("outdated", format!("{all}{none}")),
        ("brew outdated", format!("{none}{all}")),
        (
            "brew outdated --formula",
            format!("{none}Not compared: {packages}, {end}{made}"),
        ),
        (
            "brew outdated --cask",
            format!("{none}Not compared: acme/tools/viewer, {end}"),
        ),
        (
            "brew outdated only",
            format!("{none}Not compared: acme/tools/only, {end}"),
        ),
        (
            "brew outdated acme/tools/viewer",
            format!("{none}Not compared: acme/tools/viewer, {end}"),
        ),
        (
            "brew outdated small",
            "Everything is up to date.\n".to_owned(),
        ),
    ] {
        let said = world.ferro(command);
        assert_eq!(
            (said.code, said.err.as_str()),
            (Some(0), expected.as_str()),
            "{command}"
        );
    }
    let said = world.ferro("upgrade");
    assert!(said.err.contains("acme/tools/viewer") && !said.err.contains("Everything is"));

    let theirs = "it comes from acme/tools, which only Homebrew follows";
    let row = |name: &str, why: &str| {
        json!({
            "name": name, "installed": "1", "available": null, "pinned": false,
            "source": "homebrew", "compared": false, "because": why,
        })
    };
    let of_tap = |name: &str| {
        let mut row = row(name, theirs);
        row["tap"] = "acme/tools".into();
        row
    };
    let mut viewer = of_tap("viewer");
    viewer["kind"] = "cask".into();
    let made = row("made", "it was compiled from its development version");
    let rows = json!([of_tap("app"), made, of_tap("only"), viewer]);
    assert_eq!(world.ferro("outdated --json").json(), rows);
    assert_eq!(world.ferro("brew outdated --json").json(), rows);
    let said = world.ferro("brew outdated --json --cask").json();
    assert_eq!(said, json!([rows[3]]));
    let said = world.ferro("brew outdated --json=v2").json();
    let expected = json!({ "formulae": [], "casks": [], "not_compared": rows });
    assert_eq!(said, expected);
    let said = world.ferro("brew outdated --json=v2 small").json();
    assert_eq!(said, json!({ "formulae": [], "casks": [] }));
}

#[test]
fn what_nobody_updates_once_homebrew_is_aside_is_told() {
    let world = World::new();
    let code = world.prefix().join("Library/Homebrew");
    std::fs::create_dir_all(&code).unwrap();
    std::fs::create_dir_all(world.prefix().join("bin")).unwrap();
    std::fs::write(world.prefix().join("bin/brew"), "#!/bin/sh\n").unwrap();
    // Before it is asked for.
    let said = world.ferro("brew retire");
    assert!(said.out.contains("Nothing was changed"), "{said:?}");
    let expected = "nobody updates these any more, unless they do it themselves:\n\
        \x20   app 1: from acme/tools, whose formulas are in Ruby\n\
        \x20   made 1: compiled from its development version\n\
        \x20   only 1: from acme/tools, whose formulas are in Ruby\n\
        \x20   viewer 1: from acme/tools, whose casks are in Ruby\n";
    assert!(said.err.contains(expected), "{said:?}");
    let said = world.ferro("brew retire --json --yes").json();
    let left = &said["not_updated"];
    assert_eq!(left.as_array().map(Vec::len), Some(4));
    assert_eq!(
        left[3],
        json!({
            "name": "viewer", "version": "1", "kind": "cask",
            "because": "from acme/tools, whose casks are in Ruby",
        })
    );
}
