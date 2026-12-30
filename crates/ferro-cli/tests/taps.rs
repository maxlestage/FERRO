//! The packages and the applications that Homebrew installed from another tap than its own,
//! as the `ferro` binary tells them: never mixed up with those of the same name in Homebrew's
//! own catalog, called by their full name, and never passed over in silence.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::Command;

use ferro_core::homebrew::cask::CaskEntry;
use ferro_core::homebrew::{Bottle, BrewFormula, Catalog, Index, Tag, store::Store};
use ferro_testkit::{TempDir, TestServer, output, publish_tool, sha256, tool_archive};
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
/// needs `base`; `newpanel`, another one, was called `panel`.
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
                source: "https://github.com/holed/holed/archive/v2.tar.gz".into(),
                ..formula("holed", &[])
            },
            BrewFormula {
                version: "1".into(),
                ..formula("small", &[])
            },
        ],
        casks: vec![
            cask("viewer", "2", &["base"]),
            cask("base", "1", &[]),
            CaskEntry {
                old_tokens: vec!["panel".into()],
                ..cask("newpanel", "2", &[])
            },
        ],
        aliases: [("application".to_owned(), "app".to_owned())].into(),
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
        world.taps_at("off");
        let store = Store::new(&world.home().join("homebrew"), &world.tag());
        let file = store.index_file();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        Index::write(&file, &catalog(), &world.tag()).unwrap();
        // On an Intel Mac, FERRO knows what Homebrew last compiled for them: not here.
        Index::write(&store.last_file(), &Catalog::default(), &world.tag()).unwrap();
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
        std::fs::create_dir_all(world.prefix().join("Library/Homebrew")).unwrap();
        world.tapped_from(Some("https://github.com/acme/homebrew-tools"));
        world
    }

    /// The copy of `acme/tools` that Homebrew has, and where it took it from.
    fn tapped_from(&self, address: Option<&str>) {
        let git = self.prefix().join("Library/Taps/acme/homebrew-tools/.git");
        std::fs::create_dir_all(&git).unwrap();
        let remote = address.map(|at| format!("[remote \"origin\"]\n\turl = {at}\n"));
        let text = format!("[core]\n\tbare = false\n{}", remote.unwrap_or_default());
        std::fs::write(git.join("config"), text).unwrap();
    }

    /// Puts Homebrew aside.
    fn retire(&self) {
        std::fs::create_dir_all(self.prefix().join("bin")).unwrap();
        std::fs::write(self.prefix().join("bin/brew"), "#!/bin/sh\n").unwrap();
        let said = self.ferro("brew retire --yes");
        assert_eq!(said.code, Some(0), "{said:?}");
        assert!(!self.prefix().join("Library").exists());
    }

    /// Where the files of the taps are, or `off`.
    fn taps_at(&self, taps: &str) {
        let config = format!(
            "[homebrew]\nprefix = \"{}\"\napi = \"{}\"\ntaps = \"{taps}\"\n\
             [download]\nretries = 0\n[security]\nadvisories = \"{}\"\n",
            self.prefix().display(),
            self.server.url(""),
            self.server.url("")
        );
        std::fs::write(self.home().join("config.toml"), config).unwrap();
    }

    /// Publishes a file of `acme/tools`; returns its path.
    fn in_tap(&self, file: &str, content: &str) -> String {
        let path = format!("/raw/acme/homebrew-tools/HEAD/{file}");
        self.server.serve(&path, content);
        path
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

const NAMESAKE: &str = "app stays as it is: it comes from acme/tools. The app of Homebrew's own catalog is another package";

#[test]
fn what_its_namesake_needs_is_not_planned() {
    let world = World::new();
    let commands = ["install", "upgrade", "brew install", "brew upgrade"];
    for (name, why) in [
        ("app", NAMESAKE),
        ("acme/tools/app", NAMESAKE),
        ("homebrew/app", NAMESAKE),
        ("only", "only stays as it is: it comes from acme/tools"),
    ] {
        for command in commands {
            let said = world.ferro(&format!("{command} {name} --dry-run"));
            let whole = format!("{}{}", said.out, said.err);
            assert_eq!(said.code, Some(0), "{said:?}");
            assert!(said.err.contains(why), "{said:?}");
            for needed in ["library", "deep", "up to date"] {
                assert!(!whole.contains(needed), "{command} {name}: {said:?}");
            }
        }
        let said = world.ferro(&format!("brew reinstall {name}"));
        assert_eq!(said.code, Some(1));
        assert!(said.err.contains("comes from acme/tools"), "{said:?}");
    }
    // How to have the one of Homebrew.
    let first = "another package: to have it, `ferro uninstall acme/tools/app` first\n";
    assert!(world.ferro("install app").err.contains(first));
    assert!(!world.ferro("upgrade app").err.contains("uninstall"));
    let first = "another package: to have it, `ferro uninstall acme/tools/viewer` first\n";
    assert!(world.ferro("install viewer").err.contains(first));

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

    // Neither is the other one when Homebrew's is of the other kind, or both are applications.
    world.keg(
        "base",
        &[],
        &json!({ "tap": "acme/tools", "spec": "stable" }),
    );
    for (name, first) in [
        ("homebrew/viewer", "viewer 2  (homebrew cask)\n"),
        (
            "homebrew/base",
            "base 1  (homebrew cask)\nThe base of Homebrew\n",
        ),
    ] {
        let said = world.ferro(&format!("info {name}"));
        assert!(said.out.starts_with(first), "{said:?}");
    }

    // What it needs is what its receipt says.
    assert_eq!(world.ferro("brew deps app").out, "small\n");
    assert_eq!(world.ferro("brew deps --tree app").out, "app\n└── small\n");
    assert_eq!(world.ferro("brew missing").out, "");
    let said = world.ferro("brew desc app");
    assert_eq!(said.out, "app: not known, it comes from acme/tools\n");
}

#[test]
fn a_package_is_told_with_where_it_comes_from() {
    let world = World::new();
    world.keg(
        "local",
        &[],
        &json!({ "tap": null, "path": "/tmp/local.rb" }),
    );
    let sources = [
        ("app", "acme/tools"),
        ("small", "homebrew"),
        ("made", "homebrew"),
        ("local", "a file"),
    ];
    let listed = world.ferro("list --versions");
    assert_eq!(listed.row("viewer"), "1  (acme/tools cask)");
    for (name, source) in sources {
        let row = listed.row(name);
        assert!(row.starts_with(&format!("1  ({source})")), "{listed:?}");
        let said = world.ferro(&format!("why {name}"));
        let first = format!("{name} 1  ({source})\n");
        assert!(said.out.starts_with(&first), "{said:?}");
        assert_eq!(world.ferro(&format!("brew pin {name}")).code, Some(0));
    }
    let pins = world.ferro("pins");
    for (name, source) in sources {
        assert!(pins.row(name).ends_with(&format!("({source})")), "{pins:?}");
    }
    // One of Homebrew's applications, without saying that it is one.
    for command in ["info", "brew info", "brew desc"] {
        let said = world.ferro(&format!("{command} homebrew/base"));
        assert_eq!(said.code, Some(0), "{said:?}");
        assert!(said.out.contains("The base of Homebrew"), "{said:?}");
    }
}

#[test]
fn an_application_that_had_the_name_of_theirs_is_not_theirs() {
    let world = World::new();
    world.cask("panel", "acme/tools");
    let said = world.ferro("info newpanel");
    let first = "newpanel 2  (homebrew cask)\nThe newpanel of Homebrew\n";
    assert!(said.out.starts_with(first), "{said:?}");
    assert!(!said.out.contains("acme/tools"), "{said:?}");
    let said = world.ferro("install newpanel --dry-run");
    assert!(said.out.contains("newpanel 2"), "{said:?}");
    assert!(!said.err.contains("acme/tools"), "{said:?}");
    for command in ["uninstall", "brew uninstall", "brew uninstall --cask --zap"] {
        let said = world.ferro(&format!("{command} newpanel"));
        assert_eq!(said.code, Some(1), "{said:?}");
        assert!(said.err.contains("newpanel"), "{said:?}");
    }
    assert!(world.prefix().join("Caskroom/panel/1").is_dir());

    // The same for another name of a package.
    let said = world.ferro("info application");
    assert!(said.out.starts_with("app 2  (homebrew)\n"), "{said:?}");
    assert_eq!(world.ferro("uninstall application").code, Some(1));
    assert!(world.there().contains(&"app".to_owned()));

    // The one of Homebrew is found under the name it had.
    world.cask("panel", "homebrew/cask");
    let said = world.ferro("uninstall newpanel");
    assert_eq!(said.code, Some(0), "{said:?}");
    assert!(!world.prefix().join("Caskroom/panel").exists());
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

    // For what is only about the others, it is told what it is.
    let application = "acme/tools/viewer is an application of Homebrew (a cask)";
    for (command, why) in [
        ("brew install --formula acme/tools/viewer", application),
        ("brew upgrade --formula acme/tools/viewer", application),
        (
            "brew install --cask acme/tools/app",
            "acme/tools/app is a package of Homebrew, not an application",
        ),
        (
            "conflict acme/tools/app",
            "acme/tools/app is a package of Homebrew: `ferro conflict` is only about FERRO's own",
        ),
    ] {
        let said = world.ferro(command);
        assert_eq!(said.code, Some(1), "{command}: {said:?}");
        assert!(said.err.contains(why), "{command}: {said:?}");
    }

    // From this tap, not from another one, and not one that is not there.
    for name in ["other/tools/app", "acme/tools/none"] {
        for (command, why) in [
            ("info", "`homebrew.taps` is off"),
            ("install", "`homebrew.taps` is off"),
            ("upgrade", "is not installed"),
            ("why", "is not installed"),
            ("uninstall", "is not installed"),
        ] {
            let said = world.ferro(&format!("{command} {name}"));
            assert_eq!(said.code, Some(1), "{said:?}");
            assert!(said.err.contains(name), "{said:?}");
            assert!(said.err.contains(why), "{said:?}");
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
fn the_name_of_homebrews_is_not_a_name_of_theirs() {
    let world = World::new();
    let refused = |command: &str, name: &str, theirs: &str| {
        let said = world.ferro(&command.replace('_', name));
        assert_eq!(said.code, Some(1), "{command} {name}: {said:?}");
        let why = format!("the one that is here comes from acme/tools, and its name is {theirs}");
        assert!(said.err.contains(&why), "{command} {name}: {said:?}");
    };
    for name in ["homebrew/app", "homebrew/core/app"] {
        for command in [
            "uninstall _",
            "pin _",
            "unpin _",
            "why _",
            "versions _",
            "switch _ 1",
            "verify _",
            "services start _",
            "services stop _",
            "services info _",
            "brew uninstall _",
            "brew uninstall --ignore-dependencies _",
            "brew pin _",
            "brew link _",
            "brew unlink _",
            "brew switch _ 1",
            "brew postinstall _",
            "brew services stop _",
        ] {
            refused(command, name, "acme/tools/app");
        }
    }
    for command in ["uninstall _", "brew uninstall _", "brew uninstall --zap _"] {
        refused(command, "homebrew/cask/viewer", "acme/tools/viewer");
    }
    refused("uninstall _", "homebrew/viewer", "acme/tools/viewer");
    assert_eq!(world.there(), ["app", "made", "only", "small", "viewer"]);
    assert_eq!(world.ferro("brew list --pinned").out, "");
    // Those of Homebrew have it.
    assert_eq!(world.ferro("pin homebrew/small").code, Some(0));
    assert_eq!(world.ferro("uninstall homebrew/core/made").code, Some(0));
}

#[test]
fn a_full_name_is_not_one_of_ferros_own() {
    let world = World::new();
    // FERRO's own `app`, from a registry of its own.
    let registries = world.home().join("registries");
    publish_tool(&world.server, &registries, "test", "app", "3.0", &[]);
    let said = world.ferro("install test/app");
    assert_eq!(said.code, Some(0), "{said:?}");
    let audited = |names: &str| {
        let said = world.ferro(&format!("audit --vulnerabilities --json {names}"));
        let packages = said.json()["packages"].clone();
        let packages = packages.as_array().unwrap().iter();
        let packages = packages.map(|p| [p["name"].clone(), p["version"].clone()]);
        packages.collect::<Vec<_>>()
    };
    let both = audited("app");
    assert!(both.contains(&[json!("app"), json!("1")]), "{both:?}");
    assert!(both.contains(&[json!("app"), json!("3.0")]), "{both:?}");
    let theirs = audited("acme/tools/app");
    assert!(theirs.contains(&[json!("app"), json!("1")]), "{theirs:?}");
    assert!(
        !theirs.contains(&[json!("app"), json!("3.0")]),
        "{theirs:?}"
    );
    assert_eq!(
        audited("acme/tools/viewer"),
        [[json!("viewer"), json!("1")]]
    );
    let said = world.ferro("audit --vulnerabilities acme/tools/none");
    assert!(
        said.err.contains("acme/tools/none is not installed"),
        "{said:?}"
    );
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
    let end = "from other sources than Homebrew's own.\n";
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
    // Once for the packages, once for the applications.
    let words = format!("{}{}", said.out, said.err);
    for nothing in ["Nothing to upgrade.", "No application to upgrade."] {
        assert_eq!(words.matches(nothing).count(), 1, "{said:?}");
    }

    let theirs = "it comes from acme/tools";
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

/// The formula of an archive that `world` serves, with a program that says its version.
fn recipe(world: &World, name: &str, version: &str, more: &str) -> String {
    let archive = tool_archive(name, version);
    let digest = sha256(&archive);
    let file = format!("{name}-{version}.tar.gz");
    let url = world.server.serve(&format!("/files/{file}"), archive);
    let class = name[..1].to_uppercase() + &name[1..];
    format!(
        "class {class} < Formula\n  desc \"The {name} of Acme\"\n  version \"{version}\"\n  \
         url \"{url}\"\n  sha256 \"{digest}\"\n{more}\n  def install\n    \
         bin.install \"bin/{name}\"\n  end\nend\n"
    )
}

/// The cask of the same archive.
fn cask_file(world: &World, name: &str, version: &str) -> String {
    let archive = tool_archive(name, version);
    let digest = sha256(&archive);
    let url = world
        .server
        .serve(&format!("/files/{name}-cask-{version}.tar.gz"), archive);
    format!(
        "cask \"{name}\" do\n  version \"{version}\"\n  sha256 \"{digest}\"\n  url \"{url}\"\n  \
         name \"Viewer\"\n  desc \"The {name} of Acme\"\n  \
         binary \"{name}-{version}/bin/{name}\"\nend\n"
    )
}

/// Where `app`, `only` and `viewer` are published: the last two have a newer version.
fn published(world: &World) -> [String; 3] {
    world.taps_at(&world.server.url("/raw"));
    [
        world.in_tap("Formula/app.rb", &recipe(world, "app", "1", "")),
        world.in_tap("Formula/only.rb", &recipe(world, "only", "2.2.2", "")),
        world.in_tap("Casks/viewer.rb", &cask_file(world, "viewer", "2,5")),
    ]
}

#[test]
fn a_newer_version_in_a_tap_is_told_then_installed() {
    let world = World::new();
    let [app, only, viewer] = published(&world);
    // Only what is asked about.
    let said = world.ferro("brew outdated acme/tools/app");
    assert_eq!((said.code, said.out.as_str()), (Some(0), ""), "{said:?}");
    assert_eq!(said.err, "Everything is up to date.\n");
    assert_eq!(world.server.asked(), [app.as_str()]);
    let said = world.ferro("brew outdated small");
    assert_eq!(said.err, "Everything is up to date.\n");
    assert_eq!(world.server.asked().len(), 1);

    let rows = "only           1 → 2.2.2  (acme/tools)\nviewer         1 → 2,5  (acme/tools)\n";
    let made = "Not compared: made (it was compiled from its development version).\n";
    for (command, err) in [("outdated", made), ("brew outdated", made)] {
        let said = world.ferro(command);
        assert_eq!(said.code, Some(0), "{said:?}");
        assert_eq!(
            (said.out.as_str(), said.err.as_str()),
            (rows, err),
            "{command}"
        );
    }
    let (package, application) = rows.split_at(rows.find("viewer").unwrap());
    for (command, code, out) in [
        ("brew outdated --formula", 0, package),
        ("brew outdated --cask", 0, application),
        ("brew outdated only", 1, package),
        ("brew outdated acme/tools/viewer", 1, application),
    ] {
        let said = world.ferro(command);
        assert_eq!(
            (said.code, said.out.as_str()),
            (Some(code), out),
            "{command}"
        );
    }
    let row = |name: &str, available: &str| {
        json!({
            "name": name, "installed": "1", "available": available, "pinned": false,
            "source": "homebrew", "tap": "acme/tools", "compared": true,
        })
    };
    let mut cask = row("viewer", "2,5");
    cask["kind"] = "cask".into();
    let made = json!({
        "name": "made", "installed": "1", "available": null, "pinned": false,
        "source": "homebrew", "compared": false,
        "because": "it was compiled from its development version",
    });
    let rows = json!([row("only", "2.2.2"), cask, made]);
    assert_eq!(world.ferro("outdated --json").json(), rows);
    assert_eq!(world.ferro("brew outdated --json").json(), rows);
    // In Homebrew's own form, with the names it gives them.
    assert_eq!(
        world.ferro("brew outdated --json=v2").json(),
        json!({
            "formulae": [{
                "name": "acme/tools/only", "installed_versions": ["1"],
                "current_version": "2.2.2", "pinned": false, "pinned_version": null,
            }],
            "casks": [{
                "name": "viewer", "installed_versions": ["1"], "current_version": "2,5",
            }],
            "not_compared": [made],
        })
    );
    let said = world.ferro("brew info --json=v2 app only viewer homebrew/small");
    let said = said.json();
    let outdated = |kind: &str| -> Vec<Value> {
        let rows = said[kind].as_array().unwrap().iter();
        rows.map(|row| row["outdated"].clone()).collect()
    };
    assert_eq!(outdated("formulae"), [false, true, false]);
    assert_eq!(outdated("casks"), [true]);

    // One file each, once: they were read today.
    let mut asked = world.server.asked();
    asked.sort();
    assert_eq!(asked, [viewer, app, only]);

    // With Homebrew or without it.
    world.retire();
    let said = world.ferro("upgrade --dry-run");
    assert_eq!(said.code, Some(0), "{said:?}");
    let plan = said.out + &said.err;
    for step in [
        "only 2.2.2 (acme/tools), replaces 1",
        "viewer 2,5 (acme/tools cask), replaces 1",
    ] {
        assert!(plan.contains(step), "{plan}");
    }
    let said = world.ferro("upgrade --yes");
    assert_eq!(said.code, Some(0), "{said:?}");
    // The one that was here was not linked: it stays so.
    let run = |program: &str| text(&output(&world.prefix().join(program)).stdout);
    let programs = ["Cellar/only/2.2.2/bin/only", "bin/viewer"];
    assert_eq!(programs.map(run), ["only 2.2.2\n", "viewer 2,5\n"]);
    let said = world.ferro("outdated");
    let made = "Not compared: made (it was compiled from its development version).\n";
    assert_eq!(said.err, format!("{made}Nothing to upgrade.\n"));
    let said = world.ferro("upgrade only viewer");
    assert!(said.out.contains("is already installed"), "{said:?}");
    assert!(!said.err.contains("stays as it is"), "{said:?}");
    let receipt = world
        .prefix()
        .join("Cellar/only/2.2.2/INSTALL_RECEIPT.json");
    let receipt: Value = serde_json::from_slice(&std::fs::read(receipt).unwrap()).unwrap();
    assert_eq!(receipt["source"]["tap"], "acme/tools");
    assert_eq!(receipt["poured_from_bottle"], false);

    // What was there before is back, from what was kept of it.
    let only = world
        .server
        .url("/raw/acme/homebrew-tools/HEAD/Formula/only.rb");
    let only = only.rsplit_once("/raw").unwrap().1.to_owned();
    world
        .server
        .serve(&format!("/raw{only}"), recipe(&world, "only", "3", ""));
    assert_eq!(world.ferro("uninstall only viewer --yes").code, Some(0));
    let said = world.ferro("rollback --yes");
    assert_eq!(said.code, Some(0), "{said:?}");
    assert_eq!(programs.map(run), ["only 2.2.2\n", "viewer 2,5\n"]);
    // What was here before that is not known, and its tap has another one.
    let said = world.ferro("rollback --yes");
    assert!(
        said.err
            .contains("it came from acme/tools, which only has 3 now"),
        "{said:?}"
    );
}

/// On a machine where nothing of `acme/tools` is known.
#[test]
fn a_package_of_another_tap_is_installed_by_its_full_name() {
    let world = World::new();
    published(&world);
    for name in ["app", "only", "viewer"] {
        assert_eq!(
            world.ferro(&format!("uninstall acme/tools/{name}")).code,
            Some(0)
        );
    }
    std::fs::remove_dir_all(world.prefix().join("Library/Taps")).unwrap();
    world.in_tap("Aliases/only%402", "../Formula/only.rb");
    world.in_tap(
        "Formula/needy.rb",
        &recipe(
            &world,
            "needy",
            "1",
            "  depends_on \"only\"\n  depends_on \"other/set/tool\"\n",
        ),
    );
    world.in_tap(
        "Formula/whole.rb",
        &recipe(
            &world,
            "whole",
            "1",
            "  depends_on \"only\"\n  service do\n    run [opt_bin/\"whole\", \"--serve\"]\n    \
             keep_alive true\n  end\n  def post_install\n    (var/\"whole\").mkpath\n  end\n",
        ),
    );
    let computed = "class Computed < Formula\n  version \"1\"\n  url `cat /etc/hosts`\nend\n";
    world.in_tap("Formula/computed.rb", computed);

    let fails = |args: &str, why: &str| {
        let said = world.ferro(args);
        assert_eq!(said.code, Some(1), "{args}: {said:?}");
        assert!(said.err.contains(why), "{args}: {said:?}");
    };
    let none = "github.com/acme/homebrew-tools has no public file of this name";
    fails("install acme/tools/none", none);
    // Names that lead to one another.
    world.in_tap("Aliases/here", "../Aliases/there.rb");
    world.in_tap("Aliases/there", "../Aliases/here.rb");
    assert_ne!(world.ferro("install acme/tools/here").code, Some(0));
    fails("info acme/tools/none", none);
    fails(
        "install acme/tools/computed",
        "it has a command, which is not read here",
    );
    fails(
        "install acme/tools/needy",
        "it needs other/set/tool, which is of another source: `ferro install other/set/tool` first",
    );
    // Its short name says nothing of where it is.
    assert_eq!(world.ferro("install only").code, Some(1));
    assert_eq!(world.there(), ["made", "small"]);

    let said = world.ferro("info acme/tools/only@2");
    assert_eq!(said.code, Some(0), "{said:?}");
    assert_eq!(
        [said.row("Comes from"), said.row("Installed")],
        ["acme/tools", "no"]
    );
    assert!(said.out.contains("The only of Acme"), "{said:?}");
    let said = world.ferro("--json install acme/tools/whole --yes").json();
    assert_eq!(said["plan"][0]["tap"], "acme/tools");
    assert_eq!(world.there(), ["made", "only", "small", "whole"]);
    // Its service and its steps are those of its formula.
    assert_eq!(
        world.ferro("brew services").out,
        "whole                not started\n"
    );
    assert!(world.prefix().join("var/whole").is_dir());
    std::fs::remove_dir(world.prefix().join("var/whole")).unwrap();
    assert_eq!(world.ferro("brew postinstall whole").code, Some(0));
    assert!(world.prefix().join("var/whole").is_dir());
    let graph = world.ferro("graph whole");
    assert!(graph.out.contains("whole 1  (acme/tools)"), "{graph:?}");
    let needs = world.ferro("brew deps whole --installed");
    assert!(needs.out.contains("only"), "{needs:?}");
    let said = world.ferro("uninstall only");
    assert!(said.err.contains("whole"), "{said:?}");

    // Homebrew has another one of this name.
    let said = world.ferro("install acme/tools/viewer --yes");
    assert_eq!(said.code, Some(0), "{said:?}");
    let said = world.ferro("info viewer");
    assert_eq!(said.row("Comes from"), "acme/tools", "{said:?}");
    assert!(said.out.contains("Not to mix up"), "{said:?}");
}

/// The condition is in another file of the tap, and asks for something of the machine.
#[test]
fn what_a_formula_asks_of_the_machine_is_looked_at() {
    let world = World::new();
    world.taps_at(&world.server.url("/raw"));
    let asked = world.home().join("fuse.h");
    let needs = "  depends_on FuseRequirement\n  service do\n    run opt_bin/\"mount\"\n  end\n";
    let formula = recipe(&world, "mount", "1", needs);
    let formula = format!("require_relative \"../require/fuse\"\n\n{formula}");
    world.in_tap("Formula/mount.rb", &formula);
    let said = world.ferro("install acme/tools/mount --yes");
    assert_eq!(said.code, Some(1), "{said:?}");
    assert!(
        said.err.contains("require/fuse.rb of its tap"),
        "{}",
        said.err
    );

    world.in_tap(
        "require/fuse.rb",
        &format!(
            "class FuseRequirement < Requirement\n  fatal true\n  satisfy(build_env: false) {{ \
             self.class.here? }}\n\n  def self.here?\n    File.exist?(\"{}\")\n  end\n\n  \
             def message\n    \"Install FUSE first.\"\n  end\nend\n",
            asked.display()
        ),
    );
    let said = world.ferro("install acme/tools/mount --yes");
    assert_eq!(said.code, Some(1), "{said:?}");
    assert!(said.err.contains("Install FUSE first."), "{said:?}");
    std::fs::write(&asked, "").unwrap();
    let said = world.ferro("install acme/tools/mount --yes");
    assert_eq!(said.code, Some(0), "{said:?}");
    // It was looked at then: what is installed is told all the same.
    std::fs::remove_file(&asked).unwrap();
    let said = world.ferro("brew services");
    assert!(said.out.contains("mount"), "{said:?}");
}

#[test]
fn what_a_tap_renamed_or_left_to_others_is_found() {
    let world = World::new();
    world.taps_at(&world.server.url("/raw"));
    world.in_tap(
        "formula_renames.json",
        r#"{ "former": "newer", "only": "newer", "lost": "nowhere" }"#,
    );
    world.in_tap(
        "tap_migrations.json",
        r#"{ "app": "homebrew/core", "viewer": "other/set/viewer", "window": "window" }"#,
    );
    world.in_tap("Formula/newer.rb", &recipe(&world, "newer", "3", ""));
    // What is here stays, and it is said how to follow it.
    let why = [
        "acme/tools left it to Homebrew: `ferro uninstall acme/tools/app`, then `ferro install \
         homebrew/app`",
        "acme/tools calls it newer now: `ferro uninstall acme/tools/only`, then `ferro install \
         acme/tools/newer`",
        "acme/tools left it to other/set: `ferro uninstall acme/tools/viewer`, then `ferro \
         install other/set/viewer`",
    ];
    let asked = world.server.asked().len();
    let said = world.ferro("outdated");
    assert_eq!((said.code, said.out.as_str()), (Some(0), ""), "{said:?}");
    for why in why {
        assert!(said.err.contains(why), "{why}: {said:?}");
    }
    let first = world.server.asked().len();
    assert!(first > asked);
    let again = world.ferro("outdated");
    assert!(again.err.contains(why[0]), "{again:?}");
    assert_eq!(world.server.asked().len(), first, "it is kept for a day");
    let said = world.ferro("upgrade acme/tools/app");
    assert!((said.out.clone() + &said.err).contains(why[0]), "{said:?}");
    assert_eq!(world.there(), ["app", "made", "only", "small", "viewer"]);

    for (command, code) in [
        ("uninstall acme/tools/only", Some(0)),
        ("uninstall acme/tools/app", Some(0)),
        // The other name of the same.
        ("install acme/tools/former --yes", Some(0)),
        ("install homebrew/app --dry-run", Some(0)),
    ] {
        let said = world.ferro(command);
        assert_eq!(said.code, code, "{command}: {said:?}");
    }
    assert_eq!(world.there(), ["made", "newer", "small", "viewer"]);
    for (name, why) in [
        (
            "app",
            "acme/tools left it to Homebrew: `ferro install homebrew/app`",
        ),
        (
            "window",
            "acme/tools has it as an application now: `ferro install --cask acme/tools/window`",
        ),
        ("lost", "has no public file of this name"),
    ] {
        let said = world.ferro(&format!("install acme/tools/{name}"));
        assert_eq!(said.code, Some(1), "{name}: {said:?}");
        assert!(said.err.contains(why), "{name}: {said:?}");
    }
}

/// `brew tap acme/tools`, then a name that only this source has.
#[test]
fn a_tap_that_is_added_is_looked_in() {
    let world = World::new();
    published(&world);
    for name in ["app", "only", "viewer"] {
        assert_eq!(
            world.ferro(&format!("uninstall acme/tools/{name}")).code,
            Some(0)
        );
    }
    std::fs::remove_dir_all(world.prefix().join("Library/Taps")).unwrap();
    let ok = |args: &str| {
        let said = world.ferro(args);
        assert_eq!(said.code, Some(0), "{args}: {said:?}");
        said
    };
    assert_eq!(ok("brew tap").out, "");
    assert_eq!(world.ferro("install only").code, Some(1));
    ok("brew tap acme/tools");
    ok("brew tap acme/tools");
    ok("brew trust acme/tools");
    assert_eq!(ok("brew tap").out, "acme/tools\n");
    let info = ok("brew tap-info --json=v1 acme/tools").json();
    assert_eq!(info[0]["installed"], true);
    assert_eq!(info[0]["remote"], "https://github.com/acme/homebrew-tools");

    // Homebrew's own first.
    let plan = ok("brew install --dry-run small only");
    assert!(plan.out.contains("only 2.2.2 (acme/tools)"), "{plan:?}");
    let plan = ok("--json brew install --dry-run user").json();
    assert_eq!(plan["plan"][0]["tap"], Value::Null);
    ok("install only --yes");
    assert_eq!(world.there(), ["made", "only", "small"]);
    let said = world.ferro("brew untap acme/tools");
    assert!(said.err.contains("only came from it"), "{said:?}");
    assert_eq!(world.there(), ["made", "only", "small"]);
    ok("brew untap --force acme/tools");
    assert_eq!(world.there(), ["made", "small"]);
    assert_eq!(ok("brew tap").out, "");
    assert_eq!(world.ferro("brew untap --force acme/tools").code, Some(1));
    ok("brew tap acme/tools");
    ok("install only --yes");

    // As a Brewfile asks for them.
    let brewfile = world.dir.path().join("Brewfile");
    let file = "tap \"acme/tools\"\nbrew \"only\"\nbrew \"acme/tools/app\"\n\
                cask \"acme/tools/viewer\"\nbrew \"acme/tools/none\"\n";
    std::fs::write(&brewfile, file).unwrap();
    let file = brewfile.display();
    let said = world.ferro(&format!("brew bundle check --file={file}"));
    assert_eq!(said.code, Some(1), "{said:?}");
    let all = said.out + &said.err;
    for gap in [
        "line 3: acme/tools/app is not installed",
        "line 4: acme/tools/viewer is not installed",
        "line 5: acme/tools/none: github.com/acme/homebrew-tools has no public file",
    ] {
        assert!(all.contains(gap), "{all}");
    }
    world.ferro(&format!("brew bundle --yes --file={file}"));
    assert_eq!(world.there(), ["app", "made", "only", "small", "viewer"]);
    let said = world.ferro("brew bundle dump --file=-");
    assert!(said.out.contains("brew \"acme/tools/only\""), "{said:?}");

    let said = world.ferro("brew tap acme/other https://git.example.com/acme/other");
    assert!(said.err.contains("is not on GitHub"), "{said:?}");
}

#[test]
fn a_tap_is_read_where_it_was_taken_from_or_nowhere() {
    let elsewhere = "acme/tools is not on GitHub, and FERRO only reads the public taps that are";
    let unknown = "nothing here says where acme/tools was taken from, and FERRO does not guess it";
    for (address, why) in [
        // As `brew tap-new` makes it.
        (None, unknown),
        (
            Some("https://git.example.com/acme/private-tools"),
            elsewhere,
        ),
    ] {
        let world = World::new();
        // The one of someone else, that has the usual name.
        published(&world);
        world.tapped_from(address);
        let nobody_is_asked = |when: &str| {
            let said = world.ferro("outdated");
            assert_eq!(
                (said.code, said.out.as_str()),
                (Some(0), ""),
                "{when}: {said:?}"
            );
            let names = "acme/tools/app, acme/tools/only, acme/tools/viewer";
            let told = said.err.replace("; ", "\n");
            assert!(
                told.contains(&format!("{names} ({why})")),
                "{when}: {said:?}"
            );
            assert_eq!(world.server.asked(), [""; 0], "{when}");
        };
        nobody_is_asked("there");
        world.retire();
        nobody_is_asked("aside");
    }

    // A tap of another name is read there too, before and after.
    let world = World::new();
    published(&world);
    world.tapped_from(Some("https://github.com/acme/brew-recipes.git"));
    let path = "/raw/acme/brew-recipes/HEAD/Formula/only.rb";
    let text = "class Only < Formula\n  version \"3\"\nend\n";
    world.server.serve(path, text);
    let row = "only           1 → 3  (acme/tools)\n";
    assert_eq!(world.ferro("brew outdated only").out, row);
    world.retire();
    std::fs::remove_file(world.home().join("homebrew/taps.json")).unwrap();
    assert_eq!(world.ferro("brew outdated only").out, row);
    assert_eq!(world.server.asked(), [path, path]);

    // Its copy is no longer there.
    let world = World::new();
    published(&world);
    std::fs::remove_dir_all(world.prefix().join("Library/Taps")).unwrap();
    let said = world.ferro("brew outdated only");
    assert!(said.err.contains(unknown), "{said:?}");
    assert_eq!(world.server.asked(), [""; 0]);
}

#[test]
fn a_tap_that_cannot_be_read_does_not_make_outdated_fail() {
    let world = World::new();
    let [app, only, _] = published(&world);
    world.server.refuse(&app, 500);
    // What it would do to a terminal is not shown.
    let hostile = "class Only < Formula\n  version \"2\u{1b}[2J\"\nend\n";
    world.server.serve(&only, hostile);
    let said = world.ferro("outdated");
    assert_eq!(said.code, Some(0), "{said:?}");
    assert_eq!(said.out, "viewer         1 → 2,5  (acme/tools)\n");
    let expected = "Not compared: acme/tools/app (acme/tools could not be read: the server \
                    answered 500); made (it was compiled from its development version); \
                    acme/tools/only (its version is computed, line 2 of its file).\n";
    assert!(said.err.contains(expected), "{said:?}");
    let rows = world.ferro("outdated --json").json();
    let app = &rows[1];
    assert_eq!(
        (&app["name"], &app["compared"]),
        (&json!("app"), &json!(false))
    );
}

#[test]
fn a_version_read_long_ago_is_told_with_its_day() {
    let world = World::new();
    let [_, only, _] = published(&world);
    for command in ["outdated --json", "brew outdated --json=v2"] {
        assert!(!world.ferro(command).out.contains("read_on"), "{command}");
    }
    // On the second of January 2026, all of it; since then, this one cannot be had.
    let file = world.home().join("homebrew/taps.json");
    let mut known: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    for one in known.as_object_mut().unwrap().values_mut() {
        one["at"] = 1_767_312_000.into();
    }
    std::fs::write(&file, known.to_string()).unwrap();
    world.server.refuse(&only, 500);
    let of = |rows: &Value| -> Vec<[Value; 2]> {
        let rows = rows.as_array().unwrap().iter();
        rows.map(|row| [row["name"].clone(), row["read_on"].clone()])
            .collect()
    };
    let day = json!("2026-01-02");
    let expected = [
        [json!("only"), day.clone()],
        [json!("viewer"), Value::Null],
        [json!("made"), Value::Null],
    ];
    assert_eq!(of(&world.ferro("outdated --json").json()), expected);
    assert_eq!(of(&world.ferro("brew outdated --json").json()), expected);
    let said = world.ferro("brew outdated --json=v2").json();
    assert_eq!(of(&said["formulae"]), [[json!("acme/tools/only"), day]]);
    assert_eq!(of(&said["casks"]), [expected[1].clone()]);
}

#[test]
fn what_nobody_updates_once_homebrew_is_aside_is_told() {
    let world = World::new();
    std::fs::create_dir_all(world.prefix().join("bin")).unwrap();
    std::fs::write(world.prefix().join("bin/brew"), "#!/bin/sh\n").unwrap();
    // Before it is asked for.
    let said = world.ferro("brew retire");
    assert!(said.out.contains("Nothing was changed"), "{said:?}");
    let expected = "nobody updates these any more, unless they do it themselves:\n\
        \x20   app 1: from acme/tools, which FERRO does not read\n\
        \x20   made 1: compiled from its development version\n\
        \x20   only 1: from acme/tools, which FERRO does not read\n\
        \x20   viewer 1: from acme/tools, which FERRO does not read\n";
    assert!(said.err.contains(expected), "{said:?}");
    let said = world.ferro("brew retire --json --yes").json();
    let left = &said["not_updated"];
    assert_eq!(left.as_array().map(Vec::len), Some(4));
    assert_eq!(
        left[3],
        json!({
            "name": "viewer", "version": "1", "kind": "cask",
            "because": "from acme/tools, which FERRO does not read",
        })
    );
}

/// Of those that have a newer version, those with a known vulnerability, or a version that is
/// too old.
#[test]
fn only_the_vulnerable_ones_are_upgraded() {
    let world = World::new();
    let core = json!({ "tap": "homebrew/core", "spec": "stable" });
    for name in ["holed", "deep"] {
        world.keg(name, &[], &core);
    }
    let hit = json!({ "vulns": [{ "id": "CVE-2026-1" }] });
    let batch = json!({ "results": [hit] });
    world.server.serve("/v1/querybatch", batch.to_string());
    let known = json!({ "vulns": [{
        "id": "CVE-2026-1", "summary": "A hole",
        "affected": [{ "ranges": [{ "type": "GIT", "repo": "https://github.com/holed/holed",
            "events": [{ "introduced": "0" }, { "fixed": "abc" }],
            "database_specific": { "versions": [{ "introduced": "0" }, { "fixed": "2" }] } }] }],
    }] });
    world.server.serve("/v1/query", known.to_string());

    let names = |args: &str| -> Vec<String> {
        let said = world.ferro(args);
        let lines = said.out.lines().map(str::trim);
        let names = lines.filter_map(|line| line.split(' ').next());
        let names = names.filter(|name| ["holed", "deep"].contains(name));
        names.map(str::to_owned).collect()
    };
    assert_eq!(names("brew outdated"), ["deep", "holed"]);
    let said = world.ferro("brew outdated --vulnerable");
    assert_eq!(names("brew outdated --vulnerable"), ["holed"], "{said:?}");
    assert_eq!(said.code, Some(0));
    assert!(said.err.contains("left out: deep"), "{said:?}");
    // Nobody rated it: it may be as severe as any.
    let severe = "brew outdated --vulnerable --severity critical";
    assert_eq!(names(severe), ["holed"]);
    assert_eq!(names("brew outdated --vulnerable deep"), [""; 0]);
    let said = world.ferro("brew outdated --vulnerable holed");
    assert_eq!(said.code, Some(1), "{said:?}");

    let said = world.ferro("--json brew upgrade --dry-run --vulnerable");
    let plan = said.json()["plan"].to_string();
    assert!(plan.contains("holed") && !plan.contains("deep"), "{said:?}");
    let said = world.ferro("--json brew upgrade --dry-run --vulnerable deep");
    assert_eq!(said.json()["plan"], json!([]), "{said:?}");
    world.ferro("brew pin holed");
    let said = world.ferro("brew upgrade --dry-run --vulnerable");
    let held = "vulnerable, and pinned at their version: holed";
    assert!(said.err.contains(held), "{said:?}");

    let minimum = |of: &str| world.ferro(&format!("brew outdated --minimum-version {of}"));
    assert_eq!(minimum("2 deep").code, Some(1));
    assert_eq!(minimum("1 deep").code, Some(0));
    let short = world.ferro("brew outdated --min-version 2 deep");
    assert_eq!(short.code, Some(1), "{short:?}");
    let said = minimum("3 deep");
    let never = "the newest version of deep is 2: 3 is not published";
    assert!(said.err.contains(never), "{said:?}");
    assert!(
        minimum("2 deep holed")
            .err
            .contains("name it, and no other")
    );
    for wrong in [
        "--severity high",
        "--minimum-version 2",
        "--vulnerable --severity bad",
    ] {
        let said = world.ferro(&format!("brew outdated {wrong}"));
        assert_eq!(said.code, Some(2), "{said:?}");
    }
    let said = world.ferro("brew outdated --vulnerable --cask");
    assert_eq!(said.code, Some(1), "{said:?}");
}

/// What the shell takes of Homebrew's own code is told before it is no longer there.
#[test]
fn a_file_of_the_shell_that_loads_homebrew_is_named() {
    let world = World::new();
    std::fs::create_dir_all(world.prefix().join("bin")).unwrap();
    std::fs::write(world.prefix().join("bin/brew"), "#!/bin/sh\n").unwrap();
    let home = |file: &str| world.dir.path().join(file);
    let handler = "$(brew --repository)/Library/Homebrew/command-not-found/handler.sh";
    std::fs::write(
        home(".zshrc"),
        format!("H=\"{handler}\"\n[ -f $H ] && . $H\n"),
    )
    .unwrap();
    std::fs::write(home(".bashrc"), format!("  # . {handler}\n")).unwrap();
    // Nobody accepts: nothing moves.
    let said = world.ferro("brew retire");
    assert_eq!(said.code, Some(1), "{said:?}");
    assert!(said.err.contains("command-not-found-init"), "{said:?}");
    assert!(said.err.contains(".zshrc"), "{said:?}");
    assert!(!said.err.contains(".bashrc"), "{said:?}");
    assert!(world.prefix().join("Library").exists());
}
