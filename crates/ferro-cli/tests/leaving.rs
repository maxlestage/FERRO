//! What Homebrew deprecates, disables or no longer publishes, as the `ferro` binary tells it,
//! and its silence when there is nothing to say.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::Command;

use ferro_core::homebrew::api::Retired;
use ferro_core::homebrew::cask::CaskEntry;
use ferro_core::homebrew::{Bottle, BrewFormula, Catalog, Index, Tag, store::Store};
use ferro_testkit::{TempDir, TestServer, publish_tool};
use serde_json::{Value, json};

/// The catalog is of 2026-12-24, and what is installed is older.
const MADE: i64 = 1_798_070_400;
const INSTALLED: i64 = 1_700_000_000;

struct World {
    dir: TempDir,
    server: TestServer,
}

/// What a command answered.
#[derive(PartialEq, Debug)]
struct Said {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Said {
    fn json(&self) -> Value {
        serde_json::from_str(&self.out).unwrap_or_else(|e| panic!("{e}: {self:?}"))
    }
}

fn retired(date: &str, because: &str, other: Option<&str>) -> Option<Retired> {
    Some(Retired {
        date: date.into(),
        because: because.into(),
        replacement: other.map(Into::into),
    })
}

fn formula(name: &str, version: &str) -> BrewFormula {
    BrewFormula {
        name: name.into(),
        version: version.into(),
        description: format!("The program {name}"),
        bottle: Some(Bottle {
            sha256: "0".repeat(64),
            cellar: ":any".into(),
            tag: None,
        }),
        ..BrewFormula::default()
    }
}

fn font(token: &str, version: &str) -> CaskEntry {
    CaskEntry {
        token: token.into(),
        version: version.into(),
        urls: vec!["https://example.com/font.zip".into()],
        sha256: Some("0".repeat(64)),
        artifacts: vec![json!({ "font": ["Test.ttf"] })],
        ..CaskEntry::default()
    }
}

/// `healthy`, `aging` (deprecated), `last` (deprecated, with a last day and a replacement
/// that is deprecated too), `over` (disabled), `behind` (disabled, with a newer version) and
/// `font-over`, a disabled application. `vanished` is not in it.
fn catalog() -> Catalog {
    let old = "is no longer maintained";
    Catalog {
        generated_at: MADE,
        formulas: vec![
            formula("healthy", "1"),
            BrewFormula {
                deprecated: retired("2026-01-05", old, None),
                ..formula("aging", "1")
            },
            BrewFormula {
                deprecated: retired("2026-01-05", old, Some("aging")),
                disabled: retired("2999-01-05", old, Some("aging")),
                ..formula("last", "1")
            },
            BrewFormula {
                deprecated: retired("2025-01-05", old, None),
                disabled: retired("2026-01-05", old, Some("healthy")),
                ..formula("over", "1")
            },
            BrewFormula {
                disabled: retired("2026-01-05", old, None),
                ..formula("behind", "2")
            },
            BrewFormula {
                dependencies: vec!["last".into()],
                ..formula("user", "1")
            },
        ],
        casks: vec![
            font("font-good", "1"),
            CaskEntry {
                deprecated: retired("2026-01-05", "is discontinued", Some("font-good")),
                ..font("font-aging", "1")
            },
            CaskEntry {
                disabled: retired("2026-01-05", "is discontinued", Some("font-good")),
                ..font("font-over", "1")
            },
        ],
        ..Catalog::default()
    }
}

impl World {
    fn new() -> World {
        let world = World {
            dir: TempDir::new("cli-retired"),
            server: TestServer::start(),
        };
        std::fs::create_dir_all(world.home()).unwrap();
        let config = format!(
            "[homebrew]\nprefix = \"{}\"\napi = \"{}\"\ntaps = \"off\"\n[download]\nretries = 0\n",
            world.prefix().display(),
            world.server.url("")
        );
        std::fs::write(world.home().join("config.toml"), config).unwrap();
        world
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("ferro")
    }

    fn prefix(&self) -> PathBuf {
        self.dir.path().join("prefix")
    }

    /// A package of Homebrew, as it writes it.
    fn keg(&self, name: &str, version: &str, needs: &[&str], more: Value) {
        let needs = needs
            .iter()
            .map(|n| json!({ "full_name": n, "version": "1", "declared_directly": true }));
        let mut receipt = json!({
            "installed_on_request": true,
            "poured_from_bottle": true,
            "time": INSTALLED,
            "runtime_dependencies": needs.collect::<Vec<_>>(),
            "source": { "tap": "homebrew/core", "spec": "stable" },
        });
        for (key, value) in more.as_object().into_iter().flatten() {
            receipt[key] = value.clone();
        }
        let keg = self.prefix().join("Cellar").join(name).join(version);
        std::fs::create_dir_all(keg.join("bin")).unwrap();
        std::fs::write(keg.join("bin").join(name), "").unwrap();
        std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
        let opt = self.prefix().join("opt");
        std::fs::create_dir_all(&opt).unwrap();
        let _ = std::fs::remove_file(opt.join(name));
        std::os::unix::fs::symlink(&keg, opt.join(name)).unwrap();
    }

    fn cask(&self, token: &str, version: &str) {
        let room = self.prefix().join("Caskroom").join(token);
        std::fs::create_dir_all(room.join(version)).unwrap();
        let metadata = room.join(".metadata");
        let casks = metadata.join(version).join("20260101000000.000/Casks");
        std::fs::create_dir_all(&casks).unwrap();
        let entry = json!({ "token": token, "version": version });
        std::fs::write(casks.join(format!("{token}.json")), entry.to_string()).unwrap();
        let receipt = json!({
            "source": { "version": version, "tap": "homebrew/cask" },
            "time": INSTALLED,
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

    fn index(&self) -> PathBuf {
        Store::new(&self.home().join("homebrew"), &self.tag()).index_file()
    }

    /// The catalog of Homebrew, just downloaded.
    fn publish(&self, catalog: &Catalog) {
        let file = self.index();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        Index::write(&file, catalog, &self.tag()).unwrap();
        // On an Intel Mac, FERRO knows what Homebrew last compiled for them: not here.
        let last = Store::new(&self.home().join("homebrew"), &self.tag()).last_file();
        Index::write(&last, &Catalog::default(), &self.tag()).unwrap();
        std::fs::write(file.with_extension("etag"), "\"one\"").unwrap();
    }

    /// Everything the catalog knows, one that vanished, and one of another source that has
    /// the name of a disabled one elsewhere.
    fn full(&self) {
        self.publish(&catalog());
        self.keg("healthy", "1", &[], json!({}));
        self.keg("aging", "1", &[], json!({}));
        self.keg("last", "1", &[], json!({ "installed_on_request": false }));
        self.keg("user", "1", &["last"], json!({}));
        self.keg("over", "1", &[], json!({}));
        self.keg("behind", "1", &[], json!({}));
        self.keg("vanished", "1", &[], json!({}));
        let elsewhere = json!({ "source": { "tap": "someone/tap", "spec": "stable" } });
        self.keg("private", "1", &[], elsewhere);
        self.cask("font-over", "1");
        self.cask("font-aging", "1");
    }

    fn command(&self, args: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(args.split_whitespace())
            .env("FERRO_HOME", self.home())
            .env("HOME", self.dir.path())
            .env("NO_COLOR", "1")
            .env_remove("FERRO_HOMEBREW")
            .env_remove("HOMEBREW_PREFIX");
        command
    }

    fn ferro(&self, args: &str) -> Said {
        said(&mut self.command(args))
    }

    /// The files of the prefix of Homebrew, with what they hold.
    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut found = Vec::new();
        let mut left = vec![self.prefix()];
        while let Some(directory) = left.pop() {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                match path.is_dir() && !path.is_symlink() {
                    true => left.push(path),
                    false => found.push((path.clone(), std::fs::read(path).unwrap_or_default())),
                }
            }
        }
        found.sort();
        found
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn said(command: &mut Command) -> Said {
    let output = command.output().unwrap();
    Said {
        code: output.status.code(),
        out: text(&output.stdout),
        err: text(&output.stderr),
    }
}

/// The check `leaving` of a report in JSON.
fn check(report: &Said) -> Option<Value> {
    let checks = report.json();
    let mut checks = checks.as_array().unwrap().iter();
    checks.find(|c| c["name"] == "leaving").cloned()
}

#[test]
fn outdated_says_what_is_on_its_way_out() {
    let world = World::new();
    world.full();
    let told = world.ferro("outdated");
    assert_eq!(told.code, Some(0), "{told:?}");
    let section = "\nOn their way out\n\
        \x20 aging       deprecated since 2026-01-05: it is no longer maintained\n\
        \x20 behind      disabled since 2026-01-05: it is no longer maintained\n\
        \x20 font-aging  deprecated since 2026-01-05: it is discontinued; font-good replaces it\n\
        \x20 font-over   disabled since 2026-01-05: it is discontinued; font-good replaces it\n\
        \x20 last        deprecated since 2026-01-05: it is no longer maintained; it will no \
        longer install from 2999-01-05; aging replaces it, but is deprecated too (needed by \
        user)\n\
        \x20 over        disabled since 2026-01-05: it is no longer maintained; healthy \
        replaces it\n\
        \x20 vanished    no longer published: it is not in Homebrew's catalog any more\n";
    assert_eq!(
        (told.out.as_str(), told.err.as_str()),
        (
            section,
            "Not compared: someone/tap/private, from other sources than Homebrew's own. Only Homebrew follows them.\nNothing to upgrade.\n"
        )
    );

    // Those that get nothing newer have a row, the deprecated ones do not.
    let why = json!({
        "state": "disabled", "since": "2026-01-05", "because": "is no longer maintained",
    });
    let mut over = why.clone();
    over["replacement"] = "healthy".into();
    let gone = json!({ "state": "gone", "because": "is not in Homebrew's catalog any more" });
    let font = json!({
        "state": "disabled", "since": "2026-01-05", "because": "is discontinued",
        "replacement": "font-good",
    });
    let row = |name: &str, retired: Value| {
        json!({
            "name": name, "installed": "1", "available": null, "pinned": false,
            "source": "homebrew", "retired": retired,
        })
    };
    let mut application = row("font-over", font);
    application["kind"] = "cask".into();
    // Neither does it say nothing of the one that nobody compared.
    let private = json!({
        "name": "private", "installed": "1", "available": null, "pinned": false,
        "source": "homebrew", "tap": "someone/tap", "compared": false,
        "because": "it comes from someone/tap, which only Homebrew can install from",
    });
    assert_eq!(
        world.ferro("outdated --json").json(),
        json!([
            row("behind", why),
            application,
            row("over", over),
            row("vanished", gone),
            private
        ])
    );
}

#[test]
fn only_what_is_deprecated_is_not_an_upgrade() {
    let world = World::new();
    world.publish(&catalog());
    world.keg("aging", "1", &[], json!({}));
    let told = world.ferro("outdated");
    let expected = "\nOn their way out\n\
        \x20 aging  deprecated since 2026-01-05: it is no longer maintained\n";
    assert_eq!((told.code, told.out.as_str()), (Some(0), expected));
    assert_eq!(told.err, "Everything is up to date.\n");
    let json = world.ferro("outdated --json");
    assert_eq!((json.code, json.out.as_str()), (Some(0), "[]\n"));
    // Nothing of it in an upgrade.
    let upgrade = world.ferro("upgrade --dry-run");
    assert!(!format!("{upgrade:?}").contains("aging"), "{upgrade:?}");
    assert!(!format!("{upgrade:?}").contains("newer"), "{upgrade:?}");

    let doctor = world.ferro("doctor --json");
    let expected = json!({
        "name": "leaving", "status": "warning",
        "detail": "on their way out: aging (deprecated), says Homebrew's catalog of \
            2026-12-24: `ferro outdated` says why and until when",
    });
    assert_eq!(check(&doctor), Some(expected));
    // The same code as without it, and nothing to put right.
    let before = world.files();
    let fixed = world.ferro("doctor --fix --json");
    std::fs::remove_dir_all(world.prefix().join("Cellar/aging")).unwrap();
    std::fs::remove_file(world.prefix().join("opt/aging")).unwrap();
    world.keg("healthy", "1", &[], json!({}));
    let calm = world.ferro("doctor --json");
    assert_eq!(check(&calm), None);
    assert_eq!((doctor.code, fixed.code), (calm.code, calm.code));
    assert_eq!(before.len(), world.files().len());
}

#[test]
fn what_an_upgrade_leaves_as_it_is_is_not_up_to_date() {
    let world = World::new();
    world.publish(&catalog());
    world.keg("healthy", "0", &[], json!({}));
    assert_eq!(world.ferro("brew pin healthy").code, Some(0));
    for command in ["brew upgrade", "upgrade"] {
        let said = world.ferro(command);
        assert_eq!(said.code, Some(0), "{said:?}");
        let left = "healthy is pinned at 0: left alone";
        assert!(said.err.contains(left), "{said:?}");
        assert!(said.out.contains("Nothing to upgrade."), "{said:?}");
        assert!(!format!("{said:?}").contains("up to date"), "{said:?}");
    }
}

#[test]
fn an_upgrade_says_once_what_gets_nothing_newer() {
    let world = World::new();
    world.full();
    let before = world.files();
    let told = world.ferro("upgrade");
    assert_eq!(told.code, Some(0), "{told:?}");
    assert!(
        told.err.contains(
            "3 packages get nothing newer from Homebrew any more: font-over, over, vanished. \
             `ferro outdated` says why.\n"
        ),
        "{told:?}"
    );
    // In the words of `ferro outdated`, applications included.
    let words = format!("{}{}", told.out, told.err);
    assert_eq!(words.matches("Nothing to upgrade.").count(), 1, "{words}");
    assert!(!words.contains("up to date"), "{words}");
    // What has a newer version keeps its own line, and no package is told twice.
    let all = format!("{}{}", told.out, told.err);
    for name in ["behind", "font-over", " over,", "vanished"] {
        assert_eq!(all.matches(name).count(), 1, "{name}: {all}");
    }
    assert!(
        all.contains("behind stays as it is: disabled by Homebrew"),
        "{all}"
    );
    for name in ["aging", "last"] {
        assert!(!all.contains(name), "{name}: {all}");
    }
    let quiet = world.ferro("upgrade --quiet");
    assert!(!quiet.err.contains("nothing newer"), "{quiet:?}");
    let json = world.ferro("upgrade --json");
    assert!(!json.err.contains("nothing newer"), "{json:?}");

    let named = world.ferro("upgrade homebrew/over");
    let expected = "over stays as it is: disabled by Homebrew: is no longer maintained; \
                    replaced by `healthy`";
    assert!(named.err.contains(expected), "{named:?}");
    for word in ["already installed", "up to date"] {
        assert!(!format!("{named:?}").contains(word), "{named:?}");
    }
    assert!(named.out.contains("Nothing to upgrade."), "{named:?}");
    // The same for an application.
    let named = world.ferro("upgrade homebrew/cask/font-over");
    let expected = "font-over stays as it is: disabled by Homebrew: is discontinued; replaced \
                    by `font-good`";
    assert_eq!(named.code, Some(0), "{named:?}");
    assert!(named.err.contains(expected), "{named:?}");
    assert!(!named.out.contains("already installed"), "{named:?}");
    let named = world.ferro("upgrade homebrew/healthy homebrew/cask/font-over");
    assert!(named.out.contains("Nothing to upgrade."), "{named:?}");
    assert!(!named.out.contains("up to date"), "{named:?}");
    assert!(
        world
            .ferro("upgrade homebrew/healthy")
            .out
            .contains("already installed")
    );

    // Nothing was removed, replaced nor pinned.
    assert_eq!(world.files(), before);
}

#[test]
fn an_upgrade_has_the_words_of_outdated() {
    let world = World::new();
    world.publish(&catalog());
    world.keg("healthy", "1", &[], json!({}));
    world.keg("aging", "1", &[], json!({}));
    world.cask("font-aging", "1");
    // What is only deprecated goes on being upgraded.
    let told = world.ferro("upgrade");
    let expected = "Everything is up to date.\nThe applications are up to date.\n";
    assert_eq!((told.out.as_str(), told.err.as_str()), (expected, ""));
    // Only an application gets nothing newer.
    world.cask("font-over", "1");
    let told = world.ferro("upgrade");
    assert_eq!(told.out, "Nothing to upgrade.\n");
    assert!(
        told.err
            .contains("nothing newer from Homebrew any more: font-over.")
    );
    assert_eq!(
        world.ferro("brew upgrade --cask").out,
        "Nothing to upgrade.\n"
    );
    // Only a package.
    std::fs::remove_dir_all(world.prefix().join("Caskroom/font-over")).unwrap();
    world.keg("over", "1", &[], json!({}));
    let told = world.ferro("upgrade");
    let expected = "Nothing to upgrade.\nThe applications are up to date.\n";
    assert_eq!(told.out, expected);
    // An application has a newer version (that is not served here).
    let mut catalog = catalog();
    let newer = font("font-newer", "2");
    let urls = vec![world.server.url("/font.zip")];
    catalog.casks.push(CaskEntry { urls, ..newer });
    world.publish(&catalog);
    world.cask("font-newer", "1");
    for args in ["upgrade", "upgrade homebrew/over homebrew/cask/font-newer"] {
        let told = world.ferro(args);
        assert!(told.out.contains("font-newer 2"), "{args}: {told:?}");
        assert!(
            !told.out.contains("Nothing to upgrade."),
            "{args}: {told:?}"
        );
    }
}

#[test]
fn a_damaged_catalog_does_not_stop_what_is_only_told() {
    let world = World::new();
    world.publish(&catalog());
    world.keg("over", "1", &[], json!({}));
    world.keg("last", "1", &[], json!({}));
    world.cask("font-over", "1");
    let db = rusqlite::Connection::open(world.index()).unwrap();
    // What replaces them cannot be read.
    db.execute_batch(
        "UPDATE formula SET data = '{' WHERE name IN ('healthy', 'aging');
         UPDATE cask SET data = '{' WHERE token = 'font-good';",
    )
    .unwrap();
    for args in [
        "outdated",
        "outdated --json",
        "info homebrew/last",
        "info homebrew/cask/font-over",
        "upgrade --dry-run",
        "upgrade",
        "search last",
    ] {
        let told = world.ferro(args);
        assert_eq!(told.code, Some(0), "{args}: {told:?}");
    }
    let told = world.ferro("outdated");
    assert!(told.out.contains("aging replaces it\n"), "{told:?}");

    // Nor the list of all the names, which only tells who needs them.
    db.execute_batch("INSERT INTO formula VALUES (x'ff', '1', '', 0, NULL, '{}')")
        .unwrap();
    assert_eq!(world.ferro("outdated").code, Some(0));
    let index = world.index();
    let tag = index.file_stem().unwrap().to_str().unwrap();
    let path = format!("/internal/packages.{tag}.jws.json");
    world.server.serve(&path, "not signed");
    world.server.answer_with(&path, "etag", "\"one\"");
    let told = world.ferro("update homebrew");
    assert_eq!(told.code, Some(0), "{told:?}");
    assert!(
        told.out
            .contains("3 installed package(s) are on their way out"),
        "{told:?}"
    );
}

#[test]
fn info_tells_the_package_of_homebrew_from_the_one_that_is_installed() {
    let world = World::new();
    world.publish(&catalog());
    let state = |args: &str| {
        let told = world.ferro(args).out;
        let mut rows = told.lines().filter_map(|l| l.strip_prefix("  State  "));
        rows.next().map(|row| row.trim().to_owned())
    };
    let aging = "deprecated since 2026-01-05: it is no longer maintained";
    let sold = "deprecated since 2026-01-05: it is discontinued; font-good replaces it";
    assert_eq!(state("info homebrew/aging").as_deref(), Some(aging));
    assert_eq!(
        state("info homebrew/cask/font-aging").as_deref(),
        Some(sold)
    );
    let before = world.ferro("info homebrew/aging --json").json()["retired"].clone();

    let elsewhere = json!({ "source": { "tap": "someone/tap", "spec": "stable" } });
    world.keg("aging", "1", &[], elsewhere);
    world.cask("font-aging", "1");
    let receipt = world
        .prefix()
        .join("Caskroom/font-aging/.metadata/INSTALL_RECEIPT.json");
    let text = std::fs::read_to_string(&receipt).unwrap();
    std::fs::write(&receipt, text.replace("homebrew/cask", "someone/tap")).unwrap();
    let own = |name: &str, said: &str| Some(format!("Homebrew's own {name}: {said}"));
    assert_eq!(state("info homebrew/aging"), own("aging", aging));
    assert_eq!(
        state("info homebrew/cask/font-aging"),
        own("font-aging", sold)
    );
    // The JSON says apart what is installed and what Homebrew has.
    let json = world.ferro("info homebrew/aging --json").json();
    assert_eq!(json["retired"], before);
}

#[test]
fn doctor_names_them_by_state() {
    let world = World::new();
    world.full();
    let told = check(&world.ferro("doctor --json")).unwrap();
    assert_eq!(told["status"], "warning");
    assert_eq!(
        told["detail"],
        "on their way out: behind, font-over, over (disabled), vanished (no longer published), \
         aging, font-aging, last (deprecated), says Homebrew's catalog of 2026-12-24: `ferro \
         outdated` says why and until when"
    );
}

#[test]
fn each_update_counts_them() {
    let world = World::new();
    world.full();
    let index = world.index();
    let tag = index.file_stem().unwrap().to_str().unwrap();
    let path = format!("/internal/packages.{tag}.jws.json");
    world.server.serve(&path, "not signed");
    world.server.answer_with(&path, "etag", "\"one\"");
    let line = "7 installed package(s) are on their way out: `ferro outdated` says why and until \
                when.\n";
    let told = world.ferro("update homebrew");
    assert_eq!(told.code, Some(0), "{told:?} {:?}", world.server.asked());
    assert!(told.out.ends_with(line), "{told:?}");
    assert_eq!(world.server.asked(), [path.as_str()]);
    let json = world.ferro("update homebrew --json");
    assert!(!json.out.contains("way out"), "{json:?}");

    // A Homebrew that FERRO does not take care of.
    let config = world.home().join("config.toml");
    let adopted = std::fs::read(&config).unwrap();
    let api = format!("[homebrew]\napi = \"{}\"\n", world.server.url(""));
    std::fs::write(&config, api).unwrap();
    std::fs::create_dir_all(world.prefix().join("Library/Homebrew")).unwrap();
    let mut command = world.command("update homebrew");
    let other = said(command.env("HOMEBREW_PREFIX", world.prefix()));
    assert_eq!(other.code, Some(0), "{other:?}");
    assert!(!other.out.contains("way out"), "{other:?}");
    std::fs::write(&config, adopted).unwrap();

    // Nothing to say, nothing more.
    std::fs::remove_dir_all(world.prefix()).unwrap();
    world.keg("healthy", "1", &[], json!({}));
    let calm = world.ferro("update homebrew");
    assert!(!calm.out.contains("way out"), "{calm:?}");
}

#[test]
fn info_says_it_before_an_installation_and_after() {
    let world = World::new();
    world.full();
    let state = |args: &str| {
        let told = world.ferro(args);
        assert_eq!(told.code, Some(0), "{told:?}");
        let rows = told.out.lines().filter_map(|l| l.strip_prefix("  State  "));
        (rows.map(|r| r.trim().to_owned()).collect::<Vec<_>>(), told)
    };
    for command in ["info homebrew/last", "brew info last"] {
        let (rows, _) = state(command);
        let expected = "deprecated since 2026-01-05: it is no longer maintained; it will no \
            longer install from 2999-01-05; aging replaces it, but is deprecated too";
        assert_eq!(rows, [expected], "{command}");
    }
    for command in [
        "info homebrew/cask/font-aging",
        "brew info --cask font-aging",
    ] {
        let (rows, _) = state(command);
        let expected = "deprecated since 2026-01-05: it is discontinued; font-good replaces it";
        assert_eq!(rows, [expected], "{command}");
    }
    // The refusal says it already.
    let (rows, told) = state("info homebrew/over");
    assert!(rows.is_empty(), "{rows:?}");
    let expected = "over cannot be installed: Homebrew disabled it on 2026-01-05 because it is \
                    no longer maintained; use healthy instead";
    assert!(told.err.contains(expected), "{told:?}");
    for calm in ["info homebrew/healthy", "info homebrew/cask/font-good"] {
        assert!(state(calm).0.is_empty(), "{calm}");
        let json = world.ferro(&format!("{calm} --json")).json();
        assert!(json.get("retired").is_none() && json.get("catalog").is_none());
    }

    let json = world.ferro("info homebrew/last --json").json();
    let expected = json!({
        "state": "deprecated", "since": "2026-01-05", "disabled_on": "2999-01-05",
        "because": "is no longer maintained", "replacement": "aging",
        "replacement_state": "deprecated",
    });
    assert_eq!(json["retired"], expected);
    assert_eq!(json["catalog"], "2026-12-24");
    let json = world.ferro("info homebrew/cask/font-over --json").json();
    assert_eq!(json["retired"]["state"], "disabled");
    // What Homebrew's own command answers is as it was.
    let json = world.ferro("brew info --json=v2 last").json();
    assert!(!json.to_string().contains("retired"), "{json}");
}

#[test]
fn a_search_marks_them_and_says_why_one_is_not_there() {
    let world = World::new();
    // The official registry is searched too, descriptions included: no description will ever
    // have this name.
    let mut catalog = catalog();
    let over = catalog.formulas.iter().find(|f| f.name == "over").cloned();
    catalog.formulas.push(BrewFormula {
        name: "zzover".into(),
        ..over.unwrap()
    });
    world.publish(&catalog);
    let found = world.ferro("search aging");
    let row =
        |name: &str, about: &str, from: &str| format!("{name:<20} {:<12} {about}  ({from})", "1");
    let package = row("aging", "The program aging", "homebrew, deprecated");
    assert!(found.out.lines().any(|l| l == package), "{found:?}");
    assert!(
        found.out.contains("(homebrew cask, deprecated)\n"),
        "{found:?}"
    );
    let found = world.ferro("brew search aging");
    let package = row("aging", "The program aging", "deprecated");
    assert!(found.out.lines().any(|l| l == package), "{found:?}");
    let rows = world.ferro("search aging --json").json();
    let rows = rows.as_array().unwrap().iter();
    let rows: Vec<&Value> = rows.filter(|r| r["source"] == "homebrew").collect();
    assert!(!rows.is_empty() && rows.iter().all(|r| r["retired"]["state"] == "deprecated"));

    let healthy = world.ferro("search healthy");
    assert!(healthy.out.contains("(homebrew)\n"), "{healthy:?}");
    let rows = world.ferro("search healthy --json").json();
    let rows = rows.as_array().unwrap().iter();
    let ours: Vec<&Value> = rows.filter(|r| r["source"] == "homebrew").collect();
    assert_eq!(ours.len(), 1, "{ours:?}");
    assert!(ours[0].get("retired").is_none(), "{ours:?}");

    let because = |name: &str, why: &str| Said {
        code: Some(0),
        out: String::new(),
        err: format!(
            "warning: {name} is not offered: Homebrew disabled it on 2026-01-05 because it {why}\n"
        ),
    };
    let over = because("zzover", "is no longer maintained; use healthy instead");
    assert_eq!(world.ferro("search zzover"), over);
    assert_eq!(world.ferro("brew search zzover"), over);
    let font = because("font-over", "is discontinued; use font-good instead");
    assert_eq!(world.ferro("search font-over"), font);
    assert_eq!(world.ferro("search zzover --json").out, "[]\n");
    // What is nowhere, or what is only a part of a name.
    for name in ["zznowhere", "zzove"] {
        let told = world.ferro(&format!("search {name}"));
        let expected = ("", "No package matches.\n");
        assert_eq!((told.out.as_str(), told.err.as_str()), expected, "{name}");
    }
}

#[test]
fn a_package_of_ferro_is_not_said_not_to_be_offered() {
    let world = World::new();
    world.publish(&catalog());
    let registries = world.home().join("registries");
    publish_tool(&world.server, &registries, "test", "over", "3", &[]);
    let told = world.ferro("search over");
    assert!(told.out.starts_with("over "), "{told:?}");
    assert!(!told.err.contains("not offered"), "{told:?}");
}

/// Everything a script or a person may run, for a comparison.
const READING: [&str; 16] = [
    "outdated",
    "outdated --json",
    "upgrade",
    "upgrade --json",
    "upgrade --dry-run",
    "doctor",
    "doctor --json",
    "search healthy",
    "search healthy --json",
    "list",
    "list --json",
    "info homebrew/healthy",
    "graph",
    "graph --json",
    "brew outdated --json=v2",
    "sbom",
];

#[test]
fn nothing_is_said_when_there_is_nothing_to_say() {
    let world = World::new();
    world.publish(&catalog());
    world.keg("healthy", "1", &[], json!({}));
    let told = world.ferro("outdated");
    assert_eq!(
        (told.out.as_str(), told.err.as_str()),
        ("", "Everything is up to date.\n")
    );
    assert_eq!(world.ferro("outdated --json").out, "[]\n");
    // Another package that has the name of one Homebrew retires, and one that nothing says
    // the origin of.
    let elsewhere = json!({ "source": { "tap": "someone/tap", "spec": "stable" } });
    world.keg("over", "1", &[], elsewhere.clone());
    world.keg("vanished", "1", &[], elsewhere);
    world.keg("unknown", "1", &[], json!({ "source": {} }));
    // Installed after the catalog was made: too new for it, maybe.
    world.keg("recent", "1", &[], json!({ "time": MADE + 1 }));
    // Neither does the graph, which has its own rule for the last one.
    for args in READING.iter().filter(|a| !a.starts_with("graph")) {
        let told = world.ferro(args);
        for word in ["way out", "\"retired\"", "leaving", "nothing newer"] {
            assert!(
                !told.out.contains(word) && !told.err.contains(word),
                "{args}: {told:?}"
            );
        }
    }
    // None of it asked for anything.
    assert_eq!(world.server.asked(), Vec::<String>::new());
}

#[test]
fn what_is_told_takes_no_request_more() {
    let world = World::new();
    world.full();
    for args in READING {
        world.ferro(args);
    }
    assert_eq!(world.server.asked(), Vec::<String>::new());

    // An old catalog is asked for again by the commands that did it, once each, and by none
    // of the others.
    let record = world.index().with_extension("etag");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 24 * 3600);
    let file = std::fs::File::options().write(true).open(&record).unwrap();
    file.set_modified(old).unwrap();
    let tag = world.tag();
    let path = format!("/internal/packages.{tag}.jws.json");
    world.server.refuse(&path, 403);
    for (args, requests) in [
        ("doctor", 0),
        ("graph", 0),
        ("list", 0),
        ("search over", 1),
        ("outdated", 1),
        ("info homebrew/last", 1),
        ("upgrade --dry-run", 1),
    ] {
        let before = world.server.asked().len();
        world.ferro(args);
        let asked = world.server.asked();
        assert_eq!(asked.len() - before, requests, "{args}: {asked:?}");
    }
}

#[test]
fn without_a_catalog_or_without_homebrew_nothing_is_made_up() {
    let world = World::new();
    world.full();
    let calm = |command: &mut Command| {
        let told = said(command);
        for word in ["way out", "\"retired\"", "nothing newer"] {
            assert!(
                !format!("{}{}", told.out, told.err).contains(word),
                "{told:?}"
            );
        }
        told
    };
    let commands = [
        "outdated",
        "outdated --json",
        "upgrade --dry-run",
        "doctor --json",
    ];
    for args in commands {
        let told = calm(world.command(args).env("FERRO_HOMEBREW", "0"));
        assert!(!told.out.contains("leaving"), "{told:?}");
    }

    // A Homebrew that FERRO does not take care of.
    let config = std::fs::read(world.home().join("config.toml")).unwrap();
    std::fs::remove_file(world.home().join("config.toml")).unwrap();
    std::fs::create_dir_all(world.prefix().join("Library/Homebrew")).unwrap();
    for args in commands {
        let told = calm(world.command(args).env("HOMEBREW_PREFIX", world.prefix()));
        assert!(!told.out.contains("leaving"), "{told:?}");
    }
    std::fs::write(world.home().join("config.toml"), config).unwrap();

    // Its catalog is not there.
    let index = world.index();
    let whole = std::fs::read(&index).unwrap();
    std::fs::remove_file(&index).unwrap();
    let told = check(&calm(&mut world.command("doctor --json"))).unwrap();
    assert_eq!(told["status"], "warning");
    assert_eq!(
        told["detail"],
        "what Homebrew retires is not known, its catalog is not here: `ferro update homebrew` \
         downloads it"
    );
    // It is damaged: said as such by those that need it, and nothing is said of the packages.
    std::fs::write(&index, &whole[..whole.len() / 3]).unwrap();
    calm(&mut world.command("doctor --json"));
    calm(&mut world.command("outdated"));
    // Only what comes from elsewhere is there: the catalog would not say anything of it.
    std::fs::remove_file(&index).unwrap();
    std::fs::remove_dir_all(world.prefix()).unwrap();
    let elsewhere = json!({ "source": { "tap": "someone/tap", "spec": "stable" } });
    world.keg("private", "1", &[], elsewhere);
    assert_eq!(check(&world.ferro("doctor --json")), None);
}

#[test]
fn the_packages_of_ferro_and_those_of_homebrew_together() {
    let world = World::new();
    let registries = world.home().join("registries");
    publish_tool(&world.server, &registries, "test", "own", "1.0.0", &[]);
    let installed = world.ferro("install own");
    assert_eq!(installed.code, Some(0), "{installed:?}");
    publish_tool(&world.server, &registries, "test", "own", "2.0.0", &[]);
    // Only FERRO's.
    let own = world
        .command("outdated")
        .env("FERRO_HOMEBREW", "0")
        .output();
    let own = text(&own.unwrap().stdout);
    assert!(own.contains("own") && own.contains("2.0.0"), "{own}");

    world.publish(&catalog());
    world.keg("over", "1", &[], json!({}));
    let both = world.ferro("outdated");
    let section = "\nOn their way out\n  over  disabled since 2026-01-05: it is no longer \
                   maintained; healthy replaces it\n";
    assert_eq!(both.out, format!("{own}{section}"));
    let rows = world.ferro("outdated --json").json();
    let names: Vec<&str> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["name"])
        .map(|n| n.as_str().unwrap())
        .collect();
    assert_eq!(names, ["own", "over"]);
    assert!(rows[0].get("retired").is_none(), "{rows}");

    // Neither part says that everything is up to date.
    assert_eq!(world.ferro("pin own").code, Some(0));
    let told = world.ferro("upgrade");
    let words = format!("{}{}", told.out, told.err);
    assert!(words.contains("Nothing to upgrade.\n"), "{words}");
    assert!(!words.contains("Everything is up to date"), "{words}");
}
