//! The packages and the applications that Homebrew installed from another tap than its own,
//! as the `ferro` binary tells them: never mixed up with those of the same name in Homebrew's
//! own catalog.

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
        let said = world.ferro(&format!("{command} homebrew/cask/viewer"));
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
