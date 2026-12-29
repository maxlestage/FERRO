//! `ferro list --released`, as the `ferro` binary tells it: the day of each installed
//! version, or that it is not known.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::Command;

use ferro_testkit::{TempDir, TestServer, publish_tool};
use serde_json::{Value, json};

/// 2023-11-14.
const INSTALLED: i64 = 1_700_000_000;
const KNOWN: &str = "A day says when, not whether a project is looked after: a finished tool has no reason to change.\n";

struct World {
    dir: TempDir,
    server: TestServer,
}

/// What a command answered: its exit code, what it printed, and what it said beside.
type Said = (Option<i32>, String, String);

impl World {
    fn new() -> World {
        let world = World {
            dir: TempDir::new("cli-released"),
            server: TestServer::start(),
        };
        std::fs::create_dir_all(world.home()).unwrap();
        let config = format!(
            "[homebrew]\nprefix = \"{}\"\napi = \"{}\"\n[download]\nretries = 0\n",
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

    /// Packages of the registry `test`, whose repository is `https://github.com/acme/<name>`.
    fn publish(&self, name: &str, version: &str, needs: &[&str]) {
        let registries = self.home().join("registries");
        let file = publish_tool(&self.server, &registries, "test", name, version, needs);
        let repository = format!("repository = \"https://github.com/acme/{name}\"\nlicense =");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace("license =", &repository)).unwrap();
    }

    /// What that registry knows of their projects: a line for each.
    fn know(&self, projects: &[(&str, &str)]) {
        let mut text = "schema = 1\nchecked = \"2026-12-28\"\n[packages]\n".to_owned();
        for (name, known) in projects {
            text.push_str(&format!(
                "{name} = {{ repository = \"https://github.com/acme/{name}\", {known} }}\n"
            ));
        }
        let formulas = self.home().join("registries/test/formulas");
        std::fs::write(formulas.join("PROJECTS.health"), text).unwrap();
    }

    /// A package of Homebrew, as it writes it.
    fn keg(&self, name: &str, version: &str, more: Value) -> PathBuf {
        let mut receipt = json!({
            "installed_on_request": true,
            "poured_from_bottle": true,
            "time": INSTALLED,
            "source": { "tap": "homebrew/core", "spec": "stable" },
        });
        for (key, value) in more.as_object().into_iter().flatten() {
            receipt[key] = value.clone();
        }
        let keg = self.prefix().join("Cellar").join(name).join(version);
        std::fs::create_dir_all(keg.join("bin")).unwrap();
        std::fs::write(keg.join("bin").join(name), "").unwrap();
        std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
        keg
    }

    fn cask(&self, token: &str) {
        let metadata = self.prefix().join("Caskroom").join(token).join(".metadata");
        let casks = metadata.join("1/20260101000000.000/Casks");
        std::fs::create_dir_all(&casks).unwrap();
        std::fs::create_dir_all(self.prefix().join("Caskroom").join(token).join("1")).unwrap();
        let entry = json!({ "token": token, "version": "1" });
        std::fs::write(casks.join(format!("{token}.json")), entry.to_string()).unwrap();
        let receipt = json!({
            "source": { "version": "1", "tap": "homebrew/cask" },
            "time": INSTALLED,
            "installed_on_request": true,
            "uninstall_artifacts": [],
        });
        std::fs::write(metadata.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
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

    /// The same, where there is no Homebrew.
    fn alone(&self, args: &str) -> Said {
        said(self.command(args).env("FERRO_HOMEBREW", "0"))
    }

    fn json(&self, args: &str) -> Value {
        let (code, out, err) = self.ferro(args);
        assert_eq!((code, err.as_str()), (Some(0), ""), "{args}: {out}");
        serde_json::from_str(&out).unwrap()
    }
}

fn said(command: &mut Command) -> Said {
    let output = command.output().unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let code = output.status.code();
    (code, text(&output.stdout), text(&output.stderr))
}

fn row(name: &str, version: &str, source: &str, day: Option<(&str, &str)>) -> Value {
    json!({
        "name": name, "version": version, "source": source,
        "released": day.map(|(day, _)| day), "by": day.map(|(_, by)| by),
    })
}

/// `old`, `new` and `filed`, at the latest version of their projects; `behind`, that has a
/// newer one; `silent`, of which nothing is known; and `needed`, a dependency.
fn world() -> World {
    let world = World::new();
    world.publish("needed", "3.0.0", &[]);
    world.publish("behind", "1.0.0", &["needed"]);
    for name in ["filed", "new", "old", "silent"] {
        world.publish(name, "1.0.0", &[]);
    }
    let (code, out, err) = world.ferro("install behind filed new old silent");
    assert_eq!(code, Some(0), "{out}{err}");
    // Known since: what is installed is as it was.
    world.publish("behind", "2.0.0", &[]);
    // Of another project, with the same name.
    let registries = world.home().join("registries");
    publish_tool(&world.server, &registries, "another", "old", "1.0.0", &[]);
    world.know(&[
        ("behind", "latest = \"2.0.0\", released = \"2026-11-02\""),
        (
            "filed",
            "latest = \"1.0.0\", released = \"2021-01-04\", by = \"file\"",
        ),
        ("needed", "latest = \"3.0.0\", released = \"2018-05-06\""),
        ("new", "latest = \"1.0.0\", released = \"2026-12-01\""),
        ("old", "latest = \"1.0.0\", released = \"2019-07-13\""),
    ]);
    world
}

#[test]
fn the_oldest_day_is_first_and_what_is_not_known_last() {
    let world = world();
    let asked = world.server.asked().len();
    let text = "2019-07-13    old 1.0.0\n\
                2021-01-04    filed 1.0.0 (the day of its file)\n\
                2026-12-01    new 1.0.0\n\
                not known     behind 1.0.0\n\
                not known     silent 1.0.0\n";
    let expected = (Some(0), text.to_owned(), KNOWN.to_owned());
    assert_eq!(world.ferro("list --released"), expected);
    // The versions are there already.
    assert_eq!(world.ferro("list --released --versions"), expected);
    assert_eq!(
        world.ferro("--quiet list --released"),
        (Some(0), text.to_owned(), String::new())
    );
    let mut rows = vec![
        row("old", "1.0.0", "test", Some(("2019-07-13", "release"))),
        row("filed", "1.0.0", "test", Some(("2021-01-04", "file"))),
        row("new", "1.0.0", "test", Some(("2026-12-01", "release"))),
        row("behind", "1.0.0", "test", None),
        row("silent", "1.0.0", "test", None),
    ];
    assert_eq!(world.json("list --released --json"), json!(rows));

    // Those only others need are there when they are asked for.
    let (_, out, _) = world.ferro("list --released --dependencies");
    assert_eq!(out, format!("2018-05-06    needed 3.0.0\n{text}"));
    let needed = row("needed", "3.0.0", "test", Some(("2018-05-06", "release")));
    rows.insert(0, needed);
    let all = world.json("list --released --dependencies --json");
    assert_eq!(all, json!(rows));
    assert_eq!(world.server.asked().len(), asked, "nobody is asked");
}

/// Without what the projects say, a day is not known, and the rest of FERRO is as before.
#[test]
fn without_the_file_no_day_is_known() {
    let world = world();
    let list = world.ferro("list --versions --dependencies");
    for text in ["schema = 2\n", ""] {
        let file = world
            .home()
            .join("registries/test/formulas/PROJECTS.health");
        match text.is_empty() {
            true => std::fs::remove_file(file).unwrap(),
            false => std::fs::write(file, text).unwrap(),
        }
        let (code, out, err) = world.ferro("list --released");
        let none = "No day is known: a registry has only that of the latest release of a project, once it asked for it.\n";
        assert_eq!((code, err.as_str()), (Some(0), none), "{out}");
        assert_eq!(out.lines().count(), 5, "{out}");
        assert!(out.lines().all(|l| l.starts_with("not known   ")), "{out}");
        assert_eq!(world.ferro("list --versions --dependencies"), list);
    }
}

#[test]
fn nothing_to_date() {
    let world = World::new();
    let none = "No package is installed yet: try `ferro install ripgrep`.\n";
    let expected = (Some(0), String::new(), none.to_owned());
    assert_eq!(world.ferro("list --released"), expected);
    assert_eq!(world.json("list --released --json"), json!([]));
    world.cask("font-test");
    let (_, out, err) = world.ferro("list --released");
    let left = "1 package(s) of Homebrew left out: it publishes no day of release.\n";
    assert_eq!((out.as_str(), err.as_str()), ("", left));
}

#[test]
fn only_what_another_package_needs() {
    let world = World::new();
    world.publish("needed", "3.0.0", &[]);
    world.publish("asked", "1.0.0", &["needed"]);
    for args in ["install asked", "uninstall asked"] {
        let (code, out, err) = world.ferro(args);
        assert_eq!(code, Some(0), "{args}: {out}{err}");
    }
    let (_, out, err) = world.ferro("list --released");
    let others = "No package was asked for by name: `--dependencies` shows the others.\n";
    assert_eq!((out.as_str(), err.as_str()), ("", others));
}

#[test]
fn the_packages_of_homebrew_are_only_counted() {
    let world = world();
    let before = world.ferro("list --released").1;
    world.keg("jq", "1.7.1_2", json!({}));
    world.keg("oniguruma", "6.9", json!({ "installed_on_request": false }));
    world.cask("font-test");
    let (code, out, err) = world.ferro("list --released");
    assert_eq!((code, out), (Some(0), before));
    let left = "3 package(s) of Homebrew left out: it publishes no day of release.\n";
    assert_eq!(err, format!("{KNOWN}{left}"));
    let rows = world.json("list --released --json");
    assert_eq!(rows.as_array().unwrap().len(), 5);

    // FERRO does not take care of Homebrew's packages.
    let mut alone = world.command("list --released");
    let (_, _, err) = said(alone.env("FERRO_HOMEBREW", "0"));
    assert_eq!(err, KNOWN);
}

/// The registry gives another file under the same name and version: its day is not that of the
/// one installed.
#[test]
fn a_replaced_formula_does_not_date_what_is_installed() {
    let world = world();
    let file = "registries/test/formulas/old/old-1.0.0.toml";
    let file = world.home().join(file);
    let text = std::fs::read_to_string(&file).unwrap();
    let start = text.find("sha256 = \"").unwrap() + "sha256 = \"".len();
    let sum = &text[start..start + 64];
    let other = "a".repeat(64);
    std::fs::write(&file, text.replace(sum, &other)).unwrap();
    let (code, out, err) = world.ferro("list --released");
    assert_eq!((code, err.as_str()), (Some(0), KNOWN));
    assert!(out.contains("not known     old 1.0.0\n"), "{out}");
    assert!(out.contains("2026-12-01    new 1.0.0\n"), "{out}");
}

/// A withdrawn version is to be left, whatever its day, which its registry does not know any
/// more.
#[test]
fn what_was_withdrawn_is_told_here_too() {
    let world = world();
    world.publish("old", "0.9.0", &[]);
    let registry = world.home().join("registries/test");
    let withdrawn = world
        .command("tap withdraw")
        .arg(registry)
        .args(["old@1.0.0", "--reason", "it loses files"])
        .output()
        .unwrap();
    assert!(withdrawn.status.success(), "{withdrawn:?}");
    let (code, out, err) = world.ferro("list --released");
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("not known     old 1.0.0\n"), "{out}");
    assert!(err.contains("it loses files"), "{err}");
    let rows = world.json("list --released --json");
    let of = |name: &str| {
        let mut rows = rows.as_array().unwrap().iter();
        rows.find(|row| row["name"] == name).unwrap().clone()
    };
    assert_eq!(of("old")["withdrawn"]["reason"], "it loses files", "{rows}");
    assert!(of("old")["remedy"].is_string(), "{rows}");
    assert!(of("new").get("withdrawn").is_none(), "{rows}");
}

/// `finished` is archived, `lost` is not found any more, `perhaps` was only seen archived
/// twice; `behind` is archived too, and still has a newer version in its registry.
fn ended() -> World {
    let world = World::new();
    world.publish("lost", "2.0.0", &[]);
    world.publish("behind", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    world.publish("perhaps", "1.0.0", &[]);
    world.publish("finished", "1.0.0", &["lost"]);
    let (code, out, err) = world.alone("install behind finished perhaps");
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(!format!("{out}{err}").contains("archived"), "{out}{err}");
    world.publish("behind", "1.1.0", &[]);
    let today = ferro_core::today();
    let archived = "archived = [\"2026-12-01\", \"2026-12-08\", \"2026-12-15\"]";
    world.know(&[
        ("behind", archived),
        ("finished", &format!("{archived}, instead = \"other\"")),
        (
            "lost",
            &format!(
                "missing = [\"2026-11-01\", \"2026-11-08\", \"2026-11-15\"], checked = \"{today}\", instead = \"absent\""
            ),
        ),
        ("perhaps", "archived = [\"2026-12-01\", \"2026-12-08\"]"),
    ]);
    world
}

fn json(world: &World, args: &str) -> Value {
    let (code, out, err) = world.alone(args);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{args}: {out}");
    serde_json::from_str(&out).unwrap()
}

const ARCHIVED: &str = "archived since 2026-12-01: it comes from github.com/acme/finished, which its authors closed to any change; other replaces it";
const LOST: &str = "without its project since 2026-11-01: it comes from github.com/acme/lost, which is not found any more";

/// What became of a project is said wherever its package is shown, once it is sure, and
/// nothing is refused because of it.
#[test]
fn a_project_that_is_archived_or_gone_is_told() {
    let world = ended();
    let asked = world.server.asked().len();

    let (_, out, _) = world.alone("outdated");
    let section = format!(
        "\nOn their way out\n  behind    archived since 2026-12-01: it comes from github.com/acme/behind, which its authors closed to any change\n  finished  {ARCHIVED}\n  lost      {LOST} (needed by finished)\n"
    );
    assert_eq!(out, format!("behind         1.0.0 → 1.1.0\n{section}"));
    let rows = json(&world, "outdated --json");
    let rows = rows.as_array().unwrap();
    let names: Vec<_> = rows.iter().map(|row| row["name"].as_str()).collect();
    assert_eq!(names, [Some("behind"), Some("finished"), Some("lost")]);
    assert_eq!(rows[0]["available"], "1.1.0");
    assert_eq!(rows[0]["retired"]["state"], "archived");
    let expected = json!({
        "name": "finished", "installed": "1.0.0", "available": null, "registry": "test",
        "pinned": null, "major": false,
        "retired": {
            "state": "archived", "since": "2026-12-01", "replacement": "other",
            "because": "comes from github.com/acme/finished, which its authors closed to any change",
        },
    });
    assert_eq!(rows[1], expected);
    // What the registry does not have replaces nothing.
    assert!(rows[2]["retired"].get("replacement").is_none(), "{rows:?}");

    let (_, info, _) = world.alone("info finished");
    assert!(
        info.contains(&format!("\nProject:       {ARCHIVED}\n")),
        "{info}"
    );
    let info = json(&world, "info lost --json");
    assert_eq!(info["retired"]["state"], "missing");
    let (_, info, _) = world.alone("info perhaps");
    assert!(!info.contains("Project:"), "{info}");

    let (_, found, _) = world.alone("search");
    let line = |name: &str| found.lines().find(|line| line.starts_with(name)).unwrap();
    assert!(
        line("finished").contains("(its project is archived)"),
        "{found}"
    );
    assert!(
        line("lost").contains("(its project is not found any more)"),
        "{found}"
    );
    assert!(!line("perhaps").contains("project"), "{found}");
    let found = json(&world, "search finished --json");
    assert_eq!(found[0]["retired"]["state"], "archived");

    let doctor: Value = serde_json::from_str(&world.alone("doctor --json").1).unwrap();
    let mut checks = doctor.as_array().unwrap().iter();
    let check = checks.find(|check| check["name"] == "projects").unwrap();
    assert_eq!(check["status"], "warning");
    assert_eq!(
        check["detail"],
        "nothing new comes from their projects: behind, finished (archived), lost (not found any more); `ferro outdated` says since when, and what replaces them"
    );
    let (_, graph, _) = world.alone("graph");
    assert!(
        graph.contains(&format!("finished  {ARCHIVED}\n")),
        "{graph}"
    );
    let (_, updated, _) = world.alone("update");
    let told = "3 installed package(s) come from a project that is archived or gone: `ferro outdated` says which.\n";
    assert!(updated.contains(told), "{updated}");
    assert_eq!(world.server.asked().len(), asked, "nobody is asked");
}

#[test]
fn installing_from_a_project_that_is_over_says_so_and_goes_on() {
    let world = ended();
    assert_eq!(world.alone("uninstall finished").0, Some(0));
    let (code, out, err) = world.alone("install finished");
    assert_eq!(code, Some(0), "{out}{err}");
    let told = format!("finished is {ARCHIVED}");
    assert!(format!("{out}{err}").contains(&told), "{out}{err}");
    // It is there: `lost`, which it needs, is not installed again.
    assert!(
        !format!("{out}{err}").contains("lost is without"),
        "{out}{err}"
    );
    // An upgrade does not repeat it.
    let (code, out, err) = world.alone("upgrade");
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains("1.0.0 → 1.1.0"), "{out}");
    assert!(!format!("{out}{err}").contains("archived"), "{out}{err}");
    let (code, out, err) = world.alone("upgrade");
    assert_eq!(code, Some(0), "{out}{err}");
}

/// What was withdrawn is to be left: that is what is said of it.
#[test]
fn a_withdrawal_comes_before_what_became_of_the_project() {
    let world = ended();
    let withdrawn = world
        .command("tap withdraw")
        .arg(world.home().join("registries/test"))
        .args(["finished@1.0.0", "--reason", "it loses files"])
        .output()
        .unwrap();
    assert!(withdrawn.status.success(), "{withdrawn:?}");
    let (_, out, err) = world.alone("outdated");
    assert!(err.contains("it loses files"), "{err}");
    assert!(!out.contains(ARCHIVED), "{out}");
    assert!(out.contains(LOST), "{out}");
}
