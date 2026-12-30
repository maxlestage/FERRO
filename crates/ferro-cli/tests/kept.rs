//! The commands about a package of Homebrew that Homebrew's catalog no longer describes as
//! it is installed, or at all.

#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use ferro_core::homebrew::{Bottle, BrewFormula, Catalog, Index, Tag, store::Store};
use ferro_testkit::{Entry, TempDir, TestServer, publish_tool, sha256, tar_gz};
use serde_json::{Value, json};

#[path = "support/pty.rs"]
#[allow(dead_code)]
mod pty;

struct World {
    dir: TempDir,
    server: TestServer,
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn bottle(name: &str, version: &str) -> Vec<u8> {
    let command = Entry::bin(&format!("{name}/{version}/bin/{name}"), "#!/bin/sh\n");
    tar_gz(&[command])
}

/// Where the server has it.
fn path(name: &str, version: &str) -> String {
    let digest = sha256(&bottle(name, version));
    // As the registry of Homebrew has `node@24`.
    let name = name.replace('@', "/");
    format!("/{name}/blobs/sha256:{digest}")
}

/// The managers of services, systemd's and launchd's: a service runs once it was started.
const SYSTEMD: &str = r#"#!/bin/sh
on="$(dirname "$0")/on"
case "$2" in
  is-system-running) echo running ;;
  restart | start) : > "$on" ;;
  disable | stop) rm -f "$on" ;;
  is-active) [ -e "$on" ] && echo active ;;
  show) if [ -e "$on" ]; then echo ActiveState=active; echo MainPID=42
        else echo ActiveState=inactive; fi ;;
esac
"#;
const LAUNCHD: &str = r#"#!/bin/sh
on="$(dirname "$0")/on"
case "$1 $2" in
  "bootstrap "*) : > "$on" ;;
  "bootout "*) rm "$on" ;;
  "print gui/"*/*) [ -e "$on" ] || exit 113
                   printf '\tstate = running\n\tpid = 42\n' ;;
esac
"#;

impl World {
    /// `server`, which needs `library`, installed at their first version. `None` on a system
    /// whose C library is too old for the packages of Homebrew.
    fn new() -> Option<World> {
        if cfg!(target_os = "linux") && ferro_core::homebrew::runtime::missing_runtime().any() {
            return None;
        }
        let world = World {
            dir: TempDir::new("cli-kept"),
            server: TestServer::start(),
        };
        let bin = world.dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for (name, script) in [("systemctl", SYSTEMD), ("launchctl", LAUNCHD)] {
            std::fs::write(bin.join(name), script).unwrap();
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(bin.join(name), mode).unwrap();
        }
        std::fs::create_dir_all(world.home()).unwrap();
        let config = format!(
            "[homebrew]\nprefix = \"{}\"\napi = \"http://127.0.0.1:9\"\nbottles = \"{}\"\n\
             [download]\nretries = 0\n",
            world.dir.path().join("prefix").display(),
            world.server.url(""),
        );
        std::fs::write(world.home().join("config.toml"), config).unwrap();
        world.publish(1, &["1"]);
        world.ok("brew install server");
        Some(world)
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("ferro")
    }

    fn index(&self) -> (PathBuf, Tag) {
        let ferro = ferro_core::Ferro::open(ferro_config::Paths::at(self.home())).unwrap();
        let macos = Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .map(|output| text(&output.stdout).trim().to_owned());
        let tag = Tag::of(ferro.platform(), macos.ok().as_deref()).unwrap();
        let store = Store::new(&self.home().join("homebrew"), &tag);
        (store.index_file(), tag)
    }

    /// The catalog of this day of December 2026: both packages at the version there is, if
    /// there is one. Those of the second version need one more.
    fn publish(&self, day: i64, versions: &[&str]) {
        let mut formulas = Vec::new();
        for version in versions {
            let needs: &[&str] = match *version {
                "1" => &["library"],
                _ => &["library", "more"],
            };
            formulas.push(BrewFormula {
                service: Some(
                    json!({ "service_run_args": [["$HOMEBREW_PREFIX/opt/server/bin/server"]] }),
                ),
                ..self.formula("server", version, needs)
            });
            formulas.push(self.formula("library", version, &[]));
            formulas.push(self.formula("more", version, &[]));
        }
        self.write(day, formulas);
    }

    /// A package of one command, which the server has.
    fn formula(&self, name: &str, version: &str, needs: &[&str]) -> BrewFormula {
        let bottle = bottle(name, version);
        let sha256 = sha256(&bottle);
        self.server.serve(&path(name, version), bottle);
        BrewFormula {
            name: name.into(),
            version: version.into(),
            dependencies: needs.iter().map(|&need| need.into()).collect(),
            bottle: Some(Bottle {
                sha256,
                cellar: ":any".into(),
                tag: None,
            }),
            ..BrewFormula::default()
        }
    }

    fn write(&self, day: i64, formulas: Vec<BrewFormula>) {
        self.write_renamed(day, formulas, &[]);
    }

    /// The same, where some have another name than before.
    fn write_renamed(&self, day: i64, formulas: Vec<BrewFormula>, renames: &[(&str, &str)]) {
        let renames = renames.iter().copied();
        let renames = renames.map(|(old, new)| (old.to_owned(), new.to_owned()));
        let catalog = Catalog {
            generated_at: 1_796_083_200 + (day - 1) * 24 * 3600,
            homebrew_version: "7.0.0".into(),
            formulas,
            renames: renames.collect(),
            ..Catalog::default()
        };
        let (file, tag) = self.index();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        Index::write(&file, &catalog, &tag).unwrap();
        // On an Intel Mac, FERRO knows what Homebrew last compiled for them: not here.
        let last = Store::new(&self.home().join("homebrew"), &tag).last_file();
        Index::write(&last, &Catalog::default(), &tag).unwrap();
        std::fs::write(file.with_extension("etag"), "").unwrap();
    }

    fn no_catalog(&self) {
        let (file, _) = self.index();
        std::fs::remove_file(file.with_extension("etag")).unwrap();
        std::fs::remove_file(file).unwrap();
    }

    /// Whether it went well, what it answered and what it said.
    fn ferro(&self, args: &str) -> (bool, String, String) {
        self.run(args, &[])
    }

    /// The same under the name `brew`, once Homebrew is put aside.
    fn brew(&self, args: &str) -> (bool, String, String) {
        self.run(&format!("brew {args}"), &[("FERRO_AS_BREW", "1")])
    }

    fn run(&self, args: &str, more: &[(&str, &str)]) -> (bool, String, String) {
        let mut command = self.command(env!("CARGO_BIN_EXE_ferro"));
        command.args(args.split_whitespace());
        let output = command.envs(more.iter().copied()).output().unwrap();
        (
            output.status.success(),
            text(&output.stdout),
            text(&output.stderr),
        )
    }

    /// A program that is about this world.
    fn command(&self, program: &str) -> Command {
        let path = std::env::var("PATH").unwrap_or_default();
        let bin = self.dir.path().join("bin");
        let mut command = Command::new(program);
        command
            .env_remove("FERRO_AS_BREW")
            .env_remove("XDG_CONFIG_HOME")
            .env("FERRO_HOME", self.home())
            .env("HOME", self.dir.path())
            .env("PATH", format!("{}:{path}", bin.display()))
            .env("NO_COLOR", "1")
            .env_remove("FERRO_HOMEBREW")
            .env("HOMEBREW_PREFIX", self.dir.path().join("prefix"));
        command
    }

    fn ok(&self, args: &str) -> String {
        let (good, out, err) = self.ferro(args);
        assert!(good, "ferro {args}: {out}{err}");
        out
    }

    fn json(&self, args: &str) -> Value {
        serde_json::from_str(&self.ok(args)).unwrap()
    }
}

#[test]
fn every_command_knows_the_version_that_is_installed() {
    let Some(world) = World::new() else { return };
    let days: [fn(&World); 3] = [
        |world| world.publish(2, &["2"]),
        |world| world.publish(3, &[]),
        World::no_catalog,
    ];
    for (at, day) in days.iter().enumerate() {
        day(&world);
        let from = "1, as Homebrew's catalog of 2026-12-01 described it";
        // What each needs is what it was installed with.
        assert_eq!(
            world.json("brew deps --installed --json"),
            json!({ "server": ["library"], "library": [] }),
            "{at}"
        );
        assert_eq!(world.json("brew missing --json"), json!({}), "{at}");

        let said = world.ok("brew postinstall server");
        assert!(said.contains(from), "{at}: {said}");
        assert!(world.ok("brew services").contains("server"), "{at}");
        for command in ["start", "restart", "stop"] {
            let said = world.ok(&format!("services {command} server"));
            assert_eq!(said.contains(from), command != "stop", "{at}: {said}");
        }

        // The two ways to install it again that FERRO advises.
        let program = world.dir.path().join("prefix/Cellar/server/1/bin/server");
        for again in ["brew reinstall server", "install --force homebrew/server"] {
            std::fs::write(&program, "damaged").unwrap();
            let (good, out, err) = world.ferro(again);
            assert!(good, "{at}, {again}: {out}{err}");
            assert!(err.contains(&format!("put back at {from}")), "{err}");
            assert_eq!(std::fs::read_to_string(&program).unwrap(), "#!/bin/sh\n");
        }
        let done = world.json("brew reinstall server --json");
        assert_eq!(done["plan"][0]["version"], "1", "{done}");
        assert_eq!(done["plan"][0]["described_on"], "2026-12-01", "{done}");
        // For scripts, what is known is said too, without a catalog as well.
        let said = world.json("brew info server library --json=v2");
        let server = &said["formulae"][0];
        assert_eq!(server["installed"][0]["version"], "1", "{at}: {said}");
        assert_eq!(server["outdated"], json!(at == 0), "{at}: {said}");
        assert_eq!(
            world.json("brew info --installed --json=v1")[0]["name"],
            "library"
        );
        assert_eq!(world.ok("brew missing"), "", "{at}");

        if at == 0 {
            // As with Homebrew, these are about what an upgrade would bring.
            let info = world.json("brew info server --json");
            assert_eq!(info["package"]["version"], "2", "{info}");
            assert_eq!(info["installed"]["version"], "1", "{info}");
            assert_eq!(info["described_on"], Value::Null, "{info}");
            assert_eq!(world.ok("brew deps server"), "library\nmore\n");
            continue;
        }

        // No longer in the catalog: described as it was.
        let info = world.ok("info server");
        assert!(info.contains("catalog of 2026-12-01"), "{at}: {info}");
        let info = world.json("brew info server --json");
        assert_eq!(info["described_on"], "2026-12-01", "{at}: {info}");
        assert_eq!(world.ok("brew deps server"), "library\n", "{at}");
        let tree = world.json("brew deps --tree server --json");
        assert_eq!(tree["dependencies"][0]["name"], "library", "{at}: {tree}");
    }
    world.ok("brew uninstall server");
    let entries = world.home().join("homebrew/entries/formula");
    let left = std::fs::read_dir(entries).unwrap().flatten();
    let mut left: Vec<_> = left.map(|entry| entry.file_name()).collect();
    left.sort();
    // `ferro rollback` puts the server back.
    assert_eq!(left, ["library", "server"]);
    let said = world.ok("rollback --yes");
    assert!(
        said.contains("server 1 (homebrew), installed again"),
        "{said}"
    );
    assert!(world.ok("brew list --versions").contains("server 1"));
}

/// What is installed, `name version` each, but for the versions that are kept.
fn installed(world: &World) -> Vec<String> {
    let said = world.ok("brew list --versions");
    let words = said.lines().map(|line| line.split(' ').take(2));
    words
        .map(|words| words.collect::<Vec<_>>().join(" "))
        .collect()
}

#[test]
fn an_upgrade_is_undone_once_it_is_accepted() {
    let Some(world) = World::new() else { return };
    let on = world.dir.path().join("bin/on");
    world.ok("services start server");
    world.publish(2, &["2"]);
    world.ok("upgrade --yes");
    let after = ["library 2", "more 2", "server 2"];
    assert_eq!(installed(&world), after);
    assert!(on.exists());

    // Shown, and nobody answers.
    let said = world.ok("rollback --dry-run");
    for line in [
        "server 2 → 1 (homebrew), which is still here",
        "library 2 → 1 (homebrew), which is still here",
        "more 2 (homebrew), removed",
        "Dry run: nothing was changed.",
    ] {
        assert!(said.contains(line), "{said}");
    }
    let (good, _, err) = world.ferro("rollback");
    assert!(!good && err.contains("Nothing was changed"), "{err}");
    assert_eq!(installed(&world), after);

    let done = world.json("rollback --yes --json");
    assert_eq!(done["undoes"].as_array().unwrap().len(), 3, "{done}");
    assert_eq!(done["left"], json!([]), "{done}");
    assert_eq!(done["source"], "homebrew");
    assert_eq!(installed(&world), ["library 1", "server 1"]);
    let told = json!([["server", "its service was restarted"]]);
    assert_eq!(done["notes"], told, "{done}");
    let history = world.json("history --json");
    assert!(history[0]["reverts"].is_i64(), "{history}");

    // What was left alone fails the command, and says why.
    world.ok("upgrade --yes");
    world.ok("brew pin library");
    let (good, _, err) = world.ferro("rollback --yes");
    assert!(!good, "{err}");
    assert!(err.contains("library stays at 2: it is pinned"), "{err}");
    assert!(err.contains("`ferro pin server` keeps this one"), "{err}");
    assert_eq!(installed(&world), ["library 2", "server 1"]);
}

#[test]
fn a_policy_is_asked_about_what_comes_back() {
    let Some(world) = World::new() else { return };
    world.publish(2, &["2"]);
    world.ok("upgrade --yes");
    world.ok("snapshot create now");
    world.ok("brew uninstall server more");
    let policy = world.home().join("policy.toml");
    std::fs::write(&policy, "[packages]\ndeny = [\"server\"]\n").unwrap();
    for command in ["rollback --yes", "snapshot restore now --yes"] {
        let (good, out, err) = world.ferro(command);
        assert!(
            !good && err.contains("server 2 does not come back"),
            "{out}{err}"
        );
        assert!(err.contains(&policy.display().to_string()), "{err}");
        assert_eq!(installed(&world), ["library 2", "more 2"]);
    }
}

#[test]
fn a_snapshot_is_restored_whole_or_says_what_is_not() {
    let Some(world) = World::new() else { return };
    let said = world.ok("snapshot create before");
    assert!(said.contains("0 package(s) and 2 of Homebrew"), "{said}");
    assert!(world.ok("snapshot list").contains("and 2 of Homebrew"));
    world.publish(2, &["2"]);
    world.ok("upgrade --yes");
    world.ok("brew uninstall server");
    world.no_catalog();
    let there = installed(&world);
    assert_eq!(there, ["library 2", "more 2"]);

    let plan = world.json("snapshot restore before --dry-run --json");
    let steps = plan["homebrew"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3, "{plan}");
    let (good, _, err) = world.ferro("snapshot restore before");
    assert!(!good && err.contains("Nothing was changed"), "{err}");
    assert_eq!(installed(&world), there);
    let done = world.json("snapshot restore before --yes --json");
    assert_eq!(done["homebrew"]["dry_run"], false, "{done}");
    assert_eq!(installed(&world), ["library 1", "server 1"]);
    let same = world.ok("snapshot restore before --dry-run");
    assert!(same.contains("are those of the snapshot"), "{same}");

    // One of an older FERRO says nothing of them: they stay.
    let file = world.home().join("snapshots/before.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let old = text.lines().filter(|line| !line.starts_with("#|"));
    let old: String = old.map(|line| format!("{line}\n")).collect();
    std::fs::write(&file, old).unwrap();
    let (good, _, err) = world.ferro("snapshot restore before --yes");
    assert!(good && err.contains("Homebrew stay as they are"), "{err}");
    assert_eq!(installed(&world), ["library 1", "server 1"]);
    // To a script too.
    for how in ["--dry-run", "--yes"] {
        let said = world.json(&format!("snapshot restore before {how} --json"));
        let why = "this snapshot says nothing of them";
        assert_eq!(said["homebrew"]["stays"], why, "{said}");
    }
}

/// What is said at the end holds for the packages of Homebrew too.
#[test]
fn what_does_not_come_back_is_not_said_to_match() {
    let Some(world) = World::new() else { return };
    world.ok("snapshot create before");
    let same = world.ok("snapshot restore before --yes");
    let end = "Nothing to install: the environment already matches the snapshot.";
    assert!(same.contains(end), "{same}");
    world.ok("brew uninstall server");
    // As when Homebrew itself had installed it.
    let kept = world.home().join("homebrew/entries/formula/server");
    std::fs::remove_dir_all(kept).unwrap();
    world.publish(2, &["2"]);
    let (good, out, err) = world.ferro("snapshot restore before --yes");
    assert!(!good && err.contains("nothing is kept of 1"), "{err}");
    let end = "Nothing to install: but for what stays or does not come back, \
               the environment matches the snapshot.";
    assert!(out.contains(end), "{out}");
}

#[test]
fn a_service_is_started_again_once_it_is_accepted() {
    let Some(world) = World::new() else { return };
    let on = world.dir.path().join("bin/on");
    world.ok("services start server");
    world.ok("snapshot create before");
    world.ok("services stop server");
    assert!(!on.exists());
    let line = "server (homebrew), its service started again";
    let said = world.ok("snapshot restore before --dry-run");
    assert!(said.contains(line), "{said}");
    assert!(!said.contains("are those of the snapshot"), "{said}");
    let plan = world.json("snapshot restore before --dry-run --json");
    assert_eq!(plan["homebrew"]["services"], json!(["server"]), "{plan}");
    // Nothing else changes, and it is asked all the same.
    let (good, _, err) = world.ferro("snapshot restore before");
    assert!(!good && err.contains("Nothing was changed"), "{err}");
    assert!(!on.exists());
    // From a file that someone gave too.
    let given = world.dir.path().join("given.toml").display().to_string();
    std::fs::copy(world.home().join("snapshots/before.toml"), &given).unwrap();
    let said = world.ok(&format!("snapshot restore --file {given} --dry-run"));
    assert!(said.contains(line), "{said}");
    let done = world.json("snapshot restore before --yes --json");
    assert_eq!(done["services_started"], json!(["server"]), "{done}");
    assert!(on.exists());
    let same = world.ok("snapshot restore before --dry-run");
    assert!(same.contains("are those of the snapshot"), "{same}");
}

#[test]
fn without_a_network_nothing_changes_even_with_yes() {
    let Some(world) = World::new() else { return };
    world.ok("snapshot create before");
    world.ok("brew uninstall server library");
    world.publish(2, &["2"]);
    world.ok("brew install more");
    world.ok("cleanup --all");
    let file = world.home().join("config.toml");
    let config = std::fs::read_to_string(&file).unwrap();
    let config = config.replace(&world.server.url(""), "http://127.0.0.1:9");
    std::fs::write(&file, config).unwrap();
    let (good, _, err) = world.ferro("snapshot restore before --yes");
    assert!(!good && err.contains("nothing was changed"), "{err}");
    assert_eq!(installed(&world), ["more 2"]);
}

/// The server refuses one file for ever.
#[test]
fn what_cannot_be_had_is_left_out_once_it_is_named() {
    let Some(world) = World::new() else { return };
    let registries = world.home().join("registries");
    publish_tool(&world.server, &registries, "test", "own", "1.0.0", &[]);
    world.ok("install test/own");
    world.publish(1, &["1"]);
    world.ok("brew install more");
    world.ok("snapshot create before");
    world.ok("uninstall own");
    world.ok("brew uninstall server library more");
    world.ok("cleanup --all");
    world.server.refuse(&path("library", "1"), 403);
    let nothing: [&str; 0] = [];
    for asked in ["snapshot restore before --yes", "rollback --yes"] {
        let (good, _, err) = world.ferro(asked);
        assert!(
            !good && err.contains("nothing was changed: library"),
            "{err}"
        );
        assert!(err.contains("`--without library` leaves it out"), "{err}");
        assert_eq!(installed(&world), nothing);
        assert!(!world.ok("list").contains("own"));
        let (good, _, err) = world.ferro(&format!("{asked} --without other"));
        assert!(!good && err.contains("`other` is not one of"), "{err}");
    }

    // Whoever is there is asked, once it is shown.
    let on_a_terminal = |asked: &str, answers: &[&str]| {
        let mut command = world.command(env!("CARGO_BIN_EXE_ferro"));
        command.args(asked.split_whitespace());
        let mut given = 0;
        pty::run(command, |shown, keys| {
            if shown.matches("Do this? [y/N]").count() > given {
                let answer = answers.get(given).unwrap_or(&"n");
                writeln!(keys, "{answer}").unwrap();
                given += 1;
            }
        })
    };
    let (good, shown) = on_a_terminal("snapshot restore before", &["y", "n"]);
    assert!(!good, "{shown}");
    let after = shown.split("Do this?").nth(1).unwrap();
    for line in [
        "library cannot come back",
        "answered 403",
        "server 1 does not come back",
    ] {
        assert!(after.contains(line), "{line}: {shown}");
    }
    assert_eq!(installed(&world), nothing);
    let (good, shown) = on_a_terminal("rollback", &["y", "y"]);
    assert!(!good, "{shown}");
    assert_eq!(installed(&world), ["more 1"]);

    // What is named does not fail the command, what needs it does. The rest goes on.
    let (good, out, err) = world.ferro("snapshot restore before --yes --without library");
    assert!(
        !good && err.contains("server 1 does not come back"),
        "{err}"
    );
    let end = "But for what stays or does not come back, the environment matches the snapshot.";
    assert!(
        out.contains("own") && !out.contains("Nothing to install"),
        "{out}"
    );
    assert!(
        out.contains("1 package(s) installed, 0 removed: but for what stays"),
        "{out}"
    );
    assert!(world.ok("list").contains("own"));
    let both = "snapshot restore before --yes --without library --without homebrew/server";
    let said = world.ok(both);
    assert!(
        said.contains("Nothing to install: but for what stays"),
        "{said}"
    );
    world.ok("brew uninstall more");
    let said = world.ok(both);
    assert!(
        said.contains(end) && !said.contains("Nothing to install"),
        "{said}"
    );
    let said = world.json(&format!("{both} --json"));
    assert_eq!(said["homebrew"]["left"][0]["asked"], true, "{said}");
    let alone = world.ferro("rollback own --yes --without library");
    assert!(
        !alone.0 && alone.2.contains("none of Homebrew's"),
        "{}",
        alone.2
    );

    // All of it is there again.
    world.server.refuse(&path("library", "1"), 200);
    let said = world.ok("snapshot restore before --yes");
    assert!(
        said.contains("\nThe environment matches the snapshot."),
        "{said}"
    );
    let said = world.ok("snapshot restore before --yes");
    let end = "Nothing to install: the environment already matches the snapshot.";
    assert!(said.contains(end), "{said}");
}

/// Each package is held by an open file, as Homebrew holds it, and a terminal of macOS allows
/// 256 to a program.
#[test]
fn more_packages_than_open_files_come_back_at_once() {
    let Some(world) = World::new() else { return };
    let names: Vec<String> = (10..80).map(|i| format!("p{i}")).collect();
    let formulas = names.iter().map(|name| world.formula(name, "1", &[]));
    world.write(2, formulas.collect());
    world.ok("brew uninstall server library");
    let before = installed(&world);
    let with = |limit: &str, args: &str| {
        let mut command = world.command("/bin/sh");
        let script = format!("ulimit {limit} 64 && exec \"$0\" {args}");
        let ferro = env!("CARGO_BIN_EXE_ferro");
        command.args(["-c", &script, ferro]).output().unwrap()
    };
    let names = names.join(" ");
    let install = format!("brew install {names}");
    // Nobody may have more: it is said before anything changes.
    let went = with("-n", &install);
    let err = text(&went.stderr);
    assert!(!went.status.success(), "{err}");
    assert!(
        err.contains("allows 64 to a program (`ulimit -Hn`)"),
        "{err}"
    );
    assert_eq!(installed(&world), before);
    for args in [
        &install,
        &format!("brew uninstall {names}"),
        "rollback --yes",
    ] {
        let went = with("-S -n", args);
        assert!(went.status.success(), "{args}: {}", text(&went.stderr));
    }
    assert_eq!(installed(&world).len(), 70);
}

#[test]
fn nothing_older_is_undone_unless_it_is_named() {
    let Some(world) = World::new() else { return };
    world.publish(2, &["2"]);
    world.ok("brew uninstall server library");
    world.ok("brew install more");
    // `brew upgrade more`.
    let rack = world.dir.path().join("prefix/Cellar/more");
    std::fs::rename(rack.join("2"), rack.join("3")).unwrap();
    let mut hint = String::new();
    for _ in 0..2 {
        let (good, _, err) = world.ferro("rollback --yes");
        assert!(
            !good && err.contains("more stays at 3: it changed"),
            "{err}"
        );
        let of = |line: &str| line.split('`').nth(1).map(str::to_owned);
        let found = err.lines().find(|line| line.contains("--transaction"));
        hint = found.and_then(of).unwrap();
        assert_eq!(installed(&world), ["more 3"]);
    }
    let said = world.json("rollback --dry-run --json");
    let id = said["further"]["operation"]["id"].as_i64().unwrap();
    assert_eq!(hint, format!("ferro rollback --transaction {id} --all"));
    world.ok(&format!("rollback --transaction {id} --all --yes"));
    assert_eq!(installed(&world), ["library 1", "more 3", "server 1"]);
}

#[test]
fn a_snapshot_does_not_change_what_ferro_does_not_take_care_of() {
    let Some(world) = World::new() else { return };
    world.ok("snapshot create before");
    world.ok("brew pin server");
    // As if FERRO had not been asked to.
    let config = "[homebrew]\napi = \"http://127.0.0.1:9\"\n[download]\nretries = 0\n";
    std::fs::write(world.home().join("config.toml"), config).unwrap();
    let (good, _, err) = world.ferro("snapshot restore before --yes");
    assert!(good && err.contains("FERRO does not take care of"), "{err}");
    let (_, _, err) = world.ferro("snapshot create after");
    assert!(err.contains("Homebrew are not in it"), "{err}");
    let pinned = world.dir.path().join("prefix/var/homebrew/pinned/server");
    assert!(pinned.is_symlink());
}

#[test]
fn what_is_only_about_the_packages_of_ferro_says_so() {
    let Some(world) = World::new() else { return };
    for (command, instead) in [
        ("audit server", "`ferro verify --deep server`"),
        ("watch --once server", "`ferro verify server`"),
        ("quarantine server", "`ferro brew unlink server`"),
        ("conflict server", "over the file of another"),
    ] {
        let (good, _, err) = world.ferro(command);
        assert!(!good && err.contains(instead), "{command}: {err}");
        assert!(err.contains("server is a package of Homebrew"), "{err}");
    }
    let said = world.ok("audit");
    assert!(!said.contains("No package is installed"), "{said}");
    assert!(said.contains("`ferro verify --deep`"), "{said}");
    let said = world.ok("conflict");
    assert!(
        said.contains("Those of Homebrew are not compared"),
        "{said}"
    );
}

#[test]
fn what_homebrew_installed_is_kept_once_it_is_aside() {
    let Some(world) = World::new() else { return };
    let prefix = world.dir.path().join("prefix");
    std::fs::create_dir_all(prefix.join("Library/Homebrew")).unwrap();
    std::fs::write(prefix.join("bin/brew"), "#!/bin/sh\n").unwrap();
    // As if Homebrew had installed them: FERRO was not asked to take care of them.
    std::fs::remove_dir_all(world.home().join("homebrew")).unwrap();
    let config = "[homebrew]\napi = \"http://127.0.0.1:9\"\n[download]\nretries = 0\n";
    std::fs::write(world.home().join("config.toml"), config).unwrap();
    world.publish(1, &["1"]);
    let entries = world.home().join("homebrew/entries/formula");
    world.ok("brew info server");
    assert!(!entries.exists());
    world.ok("brew retire --yes");
    for name in ["server", "library"] {
        assert!(entries.join(name).join("1").is_file(), "{name}");
    }
}

#[test]
fn as_brew_a_package_is_installed_again_as_homebrew_does() {
    let Some(world) = World::new() else { return };
    world.publish(2, &["2"]);
    world.ok("brew pin library");
    // A pinned one stays, and does not keep the others from it.
    let (good, out, err) = world.brew("reinstall library");
    assert!(!good && err.contains("library is pinned"), "{out}{err}");
    world.ok("brew unpin library");
    world.ok("brew pin server");
    let (good, out, err) = world.brew("reinstall server library");
    assert!(!good && err.contains("server is pinned"), "{out}{err}");
    assert!(!err.contains("put back"), "{err}");
    let versions = world.ok("brew list --versions");
    assert!(versions.contains("library 2"), "{versions}");
    assert!(versions.contains("server 1"), "{versions}");
    world.ok("brew unpin server");

    // Under its own name, FERRO keeps the version.
    let (good, _, err) = world.ferro("brew reinstall server");
    assert!(good && err.contains("server is put back at 1"), "{err}");
    let (good, out, err) = world.brew("reinstall server");
    assert!(good && !err.contains("warning"), "{out}{err}");
    assert!(world.ok("brew list --versions").contains("server 2"));
    // Without one that can be installed, the one that is there comes back.
    world.publish(3, &[]);
    let (good, out, err) = world.brew("reinstall server");
    assert!(
        good && err.contains("server is put back at 2"),
        "{out}{err}"
    );
}

#[test]
fn as_brew_those_that_are_there_are_upgraded_before_the_others_are_refused() {
    let Some(world) = World::new() else { return };
    world.publish(2, &["2"]);
    let before = installed(&world);
    // Under its own name, FERRO does all of it or nothing.
    for name in ["nosuchthing", "more"] {
        let (good, out, err) = world.ferro(&format!("brew upgrade library {name}"));
        assert!(!good && err.contains(name), "{out}{err}");
        assert_eq!(installed(&world), before);
    }
    let (good, out, err) = world.brew("upgrade more library nosuchthing");
    assert!(
        !good && installed(&world).contains(&"library 2".to_owned()),
        "{out}{err}"
    );
    for name in ["more", "nosuchthing"] {
        assert!(
            err.contains(&format!("{name} is not installed")),
            "{out}{err}"
        );
    }
}

#[test]
fn install_leaves_what_is_there_at_its_version_when_it_is_told_to() {
    let Some(world) = World::new() else { return };
    world.publish(2, &["2"]);
    let before = installed(&world);
    let told = [("HOMEBREW_NO_INSTALL_UPGRADE", "1")];
    let on_request = || world.json("brew info library --json")["installed"]["on_request"].clone();
    let was = on_request();
    let (good, out, err) = world.run("brew install library --dry-run", &told);
    assert!(
        good && out.contains("library 1 is already installed"),
        "{out}{err}"
    );
    assert_eq!(on_request(), was);
    let (good, out, err) = world.run("brew install library", &told);
    assert!(
        good && out.contains("library 1 is already installed"),
        "{out}{err}"
    );
    assert!(
        format!("{out}{err}").contains("brew upgrade library"),
        "{out}{err}"
    );
    assert_eq!(installed(&world), before);
    let leaves = world.ok("brew leaves --installed-on-request");
    let list = world.ok("brew list --installed-on-request");
    assert!(list.contains("library"), "{leaves}{list}");
    let (good, out, err) = world.run("brew install library --json", &told);
    assert!(
        good && serde_json::from_str::<Value>(&out).is_ok(),
        "{out}{err}"
    );
    // What is not there comes, and an upgrade is one.
    let (good, out, err) = world.run("brew install library more", &told);
    assert!(
        good && installed(&world).contains(&"more 2".to_owned()),
        "{out}{err}"
    );
    assert!(installed(&world).contains(&"library 1".to_owned()));
    let (good, out, err) = world.run("brew upgrade library", &told);
    assert!(
        good && installed(&world).contains(&"library 2".to_owned()),
        "{out}{err}"
    );
}

#[test]
fn skip_link_leaves_the_commands_of_a_package_out_of_the_prefix() {
    let Some(world) = World::new() else { return };
    let prefix = world.dir.path().join("prefix");
    let there = |path: &str| prefix.join(path).symlink_metadata().is_ok();
    let publish = |version: &str| {
        world.write(
            2,
            vec![
                world.formula("server", version, &["library"]),
                world.formula("library", version, &[]),
                world.formula("more", version, &[]),
                BrewFormula {
                    conflicts: vec![("server".into(), "both have a server".into())],
                    ..world.formula("rival", version, &["more"])
                },
            ],
        );
    };
    publish("1");
    let (good, _, err) = world.ferro("brew install rival");
    assert!(!good && err.contains("it conflicts with server"), "{err}");
    world.ok("brew install --skip-link rival");
    assert!(there("opt/rival") && !there("bin/rival"));
    // What it needs has its own.
    assert!(there("bin/more"));
    assert!(there("bin/server"));

    // One that had its links loses them with the version they were of.
    publish("2");
    world.ok("brew install --skip-link server");
    assert!(installed(&world).contains(&"server 2".to_owned()));
    assert!(there("opt/server") && !there("bin/server") && there("bin/library"));
    world.ok("brew link server");
    assert!(there("bin/server"));
}

#[test]
fn skip_post_install_leaves_the_last_steps_for_later() {
    let Some(world) = World::new() else { return };
    let made = |name: &str| {
        let directory = json!({ "path": name, "base": "var" });
        json!({ "type": "mkdir_p", "path": directory })
    };
    let with = |name: &str, needs: &[&str]| BrewFormula {
        steps: vec![made(name)],
        ..world.formula(name, "1", needs)
    };
    world.write(
        2,
        vec![
            with("half", &["whole"]),
            with("whole", &[]),
            world.formula("bare", "1", &[]),
        ],
    );
    let there = |name: &str| world.dir.path().join("prefix/var").join(name).is_dir();
    let (good, out, err) = world.ferro("brew install --skip-post-install half bare");
    let all = out + &err;
    assert!(good, "{all}");
    // What it needs is finished.
    assert!(there("whole") && !there("half"), "{all}");
    assert!(all.contains("`ferro brew postinstall half`"), "{all}");
    // Nothing takes it for one that was interrupted.
    world.ok("brew uninstall bare");
    assert!(!there("half"));
    world.ok("brew postinstall half");
    assert!(there("half"));
}

#[test]
fn deps_says_what_needs_what_as_graphviz_reads_it() {
    let Some(world) = World::new() else { return };
    let formula = |name: &str, needs: &[&str]| world.formula(name, "1", needs);
    world.write(
        2,
        vec![
            formula("server", &["library", "more"]),
            formula("library", &["base"]),
            formula("more", &["base", "library"]),
            formula("base", &[]),
        ],
    );
    let all = [
        "digraph {",
        "  \"server\" -> \"library\"",
        "  \"server\" -> \"more\"",
        "  \"library\" -> \"base\"",
        "  \"more\" -> \"base\"",
        "  \"more\" -> \"library\"",
        "}",
        "",
    ];
    for asked in ["--graph", "--graph --dot", "--dot"] {
        let said = world.ok(&format!("brew deps {asked} server"));
        assert_eq!(said, all.join("\n"), "{asked}");
    }
    let said = world.ok("brew deps --graph --direct server");
    assert_eq!(said, [&all[..3], &all[6..]].concat().join("\n"));
    let said = world.json("brew deps --graph more library --json");
    assert_eq!(
        said,
        json!({ "more": ["base", "library"], "base": [], "library": ["base"] })
    );
    assert!(!world.ferro("brew deps --graph --tree server").0);
}

#[test]
fn a_pinned_package_is_not_uninstalled() {
    let Some(world) = World::new() else { return };
    world.ok("brew pin server");
    for asked in ["", " --dry-run"] {
        let (good, out, err) = world.ferro(&format!("brew uninstall server library{asked}"));
        let told = err.contains("server is kept at version 1: `ferro unpin server` first");
        assert!(!good && told, "{out}{err}");
    }
    assert!(!world.ferro("uninstall server").0);
    let (good, out, err) = world.brew("uninstall server");
    let told = err.contains("server is pinned. You must unpin it to uninstall.");
    assert!(!good && told, "{out}{err}");
    // Nothing went, the one that is not pinned included.
    let there = "library 1\nserver 1\n";
    assert!(
        world
            .ok("brew list --versions --formula")
            .starts_with(there)
    );
    world.ok("brew uninstall --force server");
    assert_eq!(world.ok("brew list --pinned"), "");
}

#[test]
fn as_brew_what_nothing_needs_any_more_goes_too() {
    let Some(world) = World::new() else { return };
    let library = || {
        world
            .ok("brew list --versions --formula")
            .contains("library")
    };
    world.ok("brew uninstall server library");
    world.ok("brew install server");
    // FERRO tells it, and leaves it.
    let (good, _, err) = world.ferro("brew uninstall server");
    let told = "1 package is needed by nothing any more: `ferro autoremove` removes it.";
    assert!(good && err.contains(told) && library(), "{err}");

    let settings = world.dir.path().join(".homebrew");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(settings.join("brew.env"), "HOMEBREW_NO_AUTOREMOVE=1\n").unwrap();
    world.ok("brew install server");
    let (good, out, err) = world.brew("uninstall server");
    assert!(good && library(), "{out}{err}");
    std::fs::remove_file(settings.join("brew.env")).unwrap();
    world.ok("brew install server");
    let (good, out, err) = world.brew("uninstall server");
    assert!(good && !library(), "{out}{err}");
    let told = "==> Autoremoving 1 unneeded formula:\nlibrary\n";
    assert!(out.contains(told), "{out}");
}

/// A Homebrew that is killed leaves the files of a package and its receipt, and nothing that
/// leads to them.
#[test]
fn what_a_stopped_homebrew_left_halfway_is_installed_again() {
    let Some(world) = World::new() else { return };
    let prefix = world.dir.path().join("prefix");
    let stopped = |name: &str| {
        world.ok(&format!("brew unlink {name}"));
        std::fs::remove_file(prefix.join("opt").join(name)).unwrap();
        std::fs::write(prefix.join(format!("Cellar/{name}/1/bin/{name}")), "half").unwrap();
    };
    let is_whole = |name: &str| {
        let command = prefix.join("bin").join(name);
        prefix.join("opt").join(name).is_dir()
            && std::fs::read_to_string(command).is_ok_and(|read| read != "half")
    };
    assert!(is_whole("server") && is_whole("library"));
    stopped("server");
    stopped("library");
    let doctor = world.ferro("doctor --json").1;
    assert!(
        doctor.contains("`ferro brew reinstall library server`"),
        "{doctor}"
    );
    assert!(!doctor.contains("ferro brew link"), "{doctor}");
    let (good, _, err) = world.ferro("brew link server");
    assert!(!good && err.contains("server was left halfway"), "{err}");
    let (good, out, err) = world.brew("install server");
    let told = "library was left halfway by an installation that was stopped";
    assert!(good && format!("{out}{err}").contains(told), "{out}{err}");
    assert!(is_whole("server") && is_whole("library"), "{out}{err}");
    assert_eq!(world.ok("brew leaves"), "server\n");

    for words in ["brew reinstall library", "upgrade library"] {
        stopped("library");
        world.ok(words);
        assert!(is_whole("library"), "{words}");
    }
    // Stopped while it was linking.
    let record = prefix.join("var/homebrew/linked/library");
    std::fs::remove_file(&record).unwrap();
    let doctor = world.ferro("doctor --json").1;
    assert!(
        doctor.contains("`ferro brew reinstall library`"),
        "{doctor}"
    );
    world.ok("brew install library");
    assert!(record.is_dir() && is_whole("library"));
    // Unlinked on purpose, it is whole.
    world.ok("brew unlink library");
    let (_, out, err) = world.ferro("brew install library");
    assert!(out.contains("already installed"), "{out}{err}");
    assert!(!prefix.join("bin/library").exists());
}

/// Homebrew puts its copy inside the one that came while it was downloading its own.
#[test]
fn what_homebrew_left_halfway_goes_and_what_it_remembers_too() {
    let Some(world) = World::new() else { return };
    let shown = world.ok("brew --cellar server");
    let keg = PathBuf::from(shown.trim()).join("1");
    let twice = keg.join("1");
    std::fs::create_dir_all(twice.join(".brew")).unwrap();
    std::fs::write(twice.join(".brew/server.rb"), "class").unwrap();
    let path = twice.display().to_string();
    let left = world.json("brew cleanup --dry-run --json");
    assert_eq!(left["left_halfway"], json!([path]));
    let (good, out, err) = world.brew("cleanup --dry-run");
    let told = format!("Would remove: {path} (");
    assert!(good && out.contains(&told) && twice.is_dir(), "{out}{err}");
    let out = world.ok("brew cleanup");
    let told = format!("{path}  removed: Homebrew left it halfway");
    assert!(out.contains(&told) && !twice.exists(), "{out}");
    assert!(keg.join("bin/server").is_file());

    let cache = world.dir.path().join("theirs");
    std::fs::create_dir_all(&cache).unwrap();
    let known = cache.join("linkage.json");
    let library = keg.display().to_string().replace("server", "library");
    let all = json!({ keg.display().to_string(): {}, library.as_str(): {} });
    std::fs::write(&known, all.to_string()).unwrap();
    let place = cache.display().to_string();
    let (good, out, err) = world.run("brew uninstall server", &[("HOMEBREW_CACHE", &place)]);
    assert!(good, "{out}{err}");
    let read = std::fs::read_to_string(&known).unwrap();
    assert_eq!(read, json!({ library: {} }).to_string());
}

/// What Homebrew downloaded goes by its rules, and what is not there stops nothing.
#[test]
fn scripts_clean_and_remove_as_with_homebrew() {
    let Some(world) = World::new() else { return };
    let cache = world.dir.path().join("theirs");
    std::fs::create_dir_all(cache.join("downloads")).unwrap();
    let place = cache.display().to_string();
    let add = |digit: &str, name: &str| {
        let file = format!("downloads/{}--{name}.tar.gz", digit.repeat(64));
        std::fs::write(cache.join(&file), "0123456789").unwrap();
        std::os::unix::fs::symlink(&file, cache.join(name)).unwrap();
    };
    add("a", "server--0.9");
    add("b", "server--1");
    let run = |brew: bool, args: &str| {
        let called = if brew { "1" } else { "" };
        let told = [("HOMEBREW_CACHE", &*place), ("FERRO_AS_BREW", called)];
        world.run(&format!("brew {args}"), &told[..1 + usize::from(brew)])
    };
    let is_there = |name: &str| cache.join(name).exists();

    let old = cache.join("server--0.9").display().to_string();
    let (good, out, err) = run(false, "cleanup -n --json");
    let said: Value = serde_json::from_str(&out).unwrap();
    assert!(good && said["own_cache"].is_null(), "{out}{err}");
    assert_eq!(said["downloads"], json!([{ "path": old, "bytes": 10 }]));
    let (good, out, _) = run(true, "cleanup library");
    assert!(good && is_there("server--0.9"), "{out}");
    let (good, out, err) = run(true, "cleanup");
    assert!(
        good && out.contains(&format!("Removing: {old}... (10B)")),
        "{out}{err}"
    );
    assert!(!is_there("server--0.9") && is_there("server--1"));
    assert_eq!(
        std::fs::read_dir(cache.join("downloads")).unwrap().count(),
        1
    );
    assert!(run(true, "cleanup -s --prune 30").0 && is_there("server--1"));
    assert!(!run(true, "cleanup --prune=some").0);
    let (good, out, _) = run(false, "cleanup --prune=all");
    let told = "Homebrew's cache: 1 download removed, 10 B";
    assert!(
        good && out.contains(told) && !is_there("server--1"),
        "{out}"
    );
    // Homebrew has nothing to say of one that is not there.
    assert!(run(true, "cleanup nothing-of-it").0 && !run(false, "cleanup nothing-of-it").0);

    let here = || world.ok("brew list").contains("server");
    let (good, _, err) = run(false, "uninstall server nothing-of-it");
    assert!(!good && here(), "{err}");
    let (good, _, err) = run(true, "uninstall server nothing-of-it");
    assert!(
        !good && err.contains("nothing-of-it is not installed"),
        "{err}"
    );
    assert!(!here());
}

/// The service of a package that was removed by hand goes on: it can be stopped by its name.
#[test]
fn a_service_whose_package_is_gone_can_be_stopped() {
    let Some(world) = World::new() else { return };
    let (good, out, err) = world.brew("services start server");
    assert!(good, "{out}{err}");
    let cellar = std::path::PathBuf::from(world.ok("brew --cellar").trim());
    std::fs::remove_dir_all(cellar.join("server")).unwrap();
    let (good, out, err) = world.brew("services stop server");
    assert!(
        good && out.contains("Successfully stopped `server`"),
        "{out}{err}"
    );
    let (good, _, err) = world.brew("services stop server");
    assert!(!good && err.contains("not installed"), "{err}");
}

/// Its files are there; whoever installs it in a script must know that it may not work.
#[test]
fn an_installation_whose_last_step_fails_says_so_by_its_code() {
    let Some(world) = World::new() else { return };
    let run = json!({ "type": "run", "command": { "base": "libexec", "path": "absent" } });
    let half = BrewFormula {
        steps: vec![run],
        ..world.formula("half", "1", &[])
    };
    world.write(2, vec![half]);
    let (good, out, err) = world.ferro("brew install half");
    assert!(
        !good && err.contains("what comes after its installation failed"),
        "{out}{err}"
    );
    assert!(
        out.contains("`ferro brew postinstall half` does it again"),
        "{out}{err}"
    );
    assert!(world.ok("brew list --formula").contains("half"));
    let (_, out, _) = world.ferro("brew reinstall half --json");
    assert!(out.contains("\"unfinished\": true"), "{out}");
}

/// The lines by which programs follow an installation, and a service.
#[test]
fn as_brew_what_is_done_is_said_as_homebrew_does() {
    let Some(world) = World::new() else { return };
    let (good, out, err) = world.brew("services start server");
    let label = out.split("(label: ").nth(1).unwrap_or_default();
    let label = label.trim_end().trim_end_matches(')');
    assert!(good && label.ends_with("server"), "{out}{err}");
    let started = format!("==> Successfully started `server` (label: {label})\n");
    assert!(out.ends_with(&started), "{out}");
    let (good, out, err) = world.brew("services stop server");
    let stopped = format!(
        "Stopping `server`... (might take a while)\n==> Successfully stopped `server` \
         (label: {label})\n"
    );
    assert!(good && out == stopped, "{out}{err}");

    let (good, out, err) = world.brew("services stop server");
    let told = err.contains("Service `server` is not started.");
    assert!(good && out.is_empty() && told, "{out}{err}");

    world.ok("brew uninstall server library");
    // What was downloaded serves again.
    let (good, out, err) = world.brew("install server");
    assert!(good, "{out}{err}");
    let expected = "==> Would install 1 dependency for server:\nlibrary 1\n\
                    ==> Fetching downloads for: library and server\n";
    assert!(out.starts_with(expected), "{out}");
    for line in [
        "Already downloaded: server",
        "==> Pouring library",
        "==> Pouring server",
    ] {
        assert!(out.lines().any(|one| one == line), "{line}: {out}");
    }
    // Under its own name, FERRO has its own words.
    world.ok("brew uninstall server");
    let said = world.ok("brew install server");
    assert!(
        said.contains("Installing server...") && !said.contains("==>"),
        "{said}"
    );
}

#[test]
fn the_full_name_of_a_package_that_homebrew_dropped_is_known() {
    let Some(world) = World::new() else { return };
    world.publish(2, &[]);
    for name in ["homebrew/server", "homebrew/core/server"] {
        world.ok(&format!("brew postinstall {name}"));
        world.ok(&format!("services start {name}"));
        world.ok(&format!("services stop {name}"));
        assert!(world.ok(&format!("info {name}")).contains("2026-12-01"));
        let done = world.json(&format!("brew reinstall {name} --json"));
        assert_eq!(done["plan"][0]["version"], "1", "{done}");
    }
    world.ok("uninstall homebrew/server");
    world.ok("brew uninstall homebrew/core/library");
    assert_eq!(world.ok("brew list"), "");
}

#[test]
fn a_dependency_with_another_name_now_is_not_missing() {
    let Some(world) = World::new() else { return };
    let prefix = world.dir.path().join("prefix");
    // As Homebrew does: the former name leads to the package.
    let cellar = prefix.join("Cellar");
    std::fs::rename(cellar.join("library"), cellar.join("renamed")).unwrap();
    std::os::unix::fs::symlink("renamed", cellar.join("library")).unwrap();
    std::fs::remove_file(prefix.join("opt/library")).unwrap();
    for name in ["library", "renamed"] {
        let link = prefix.join("opt").join(name);
        std::os::unix::fs::symlink("../Cellar/renamed/1", link).unwrap();
    }
    world.publish(2, &["2"]);
    assert_eq!(world.json("brew missing --json"), json!({}));
    let deps = world.json("brew deps --installed --json");
    assert_eq!(deps["server"], json!(["renamed"]), "{deps}");
    let listed = world.json("brew list --json");
    let server = listed.as_array().unwrap().iter();
    let server = server.clone().find(|p| p["name"] == "server").unwrap();
    assert_eq!(server["dependencies"], json!(["renamed"]), "{listed}");
    assert!(world.ok("list --dependencies").contains("needs: renamed"));
}

#[test]
fn what_cannot_be_kept_is_said_once() {
    let Some(world) = World::new() else { return };
    // A user who is root can write everywhere: a file is in the place of the directory.
    let entries = world.home().join("homebrew/entries");
    std::fs::remove_dir_all(&entries).unwrap();
    std::fs::write(&entries, "").unwrap();
    let (good, out, err) = world.ferro("brew reinstall server library");
    assert!(good, "{out}{err}");
    assert_eq!(err.matches("is not kept").count(), 1, "{err}");
}

/// A program that would not start is told as soon as it is installed, or as the library it
/// loads goes with an upgrade; `brew linkage` and the doctor say the same afterwards.
#[test]
fn a_program_without_one_of_its_libraries_is_told() {
    let Some(world) = World::new() else { return };
    let there = Command::new("cc").arg("--version").output();
    if !there.is_ok_and(|output| output.status.success()) {
        return;
    }
    let directory = world.dir.path().join("built");
    std::fs::create_dir_all(&directory).unwrap();
    let file = if cfg!(target_os = "macos") {
        "libluv.1.dylib"
    } else {
        "libluv.so.1"
    };
    std::fs::write(directory.join("lib.c"), "int luv(void) { return 0; }").unwrap();
    let main = "int luv(void);\nint main(void) { return luv(); }";
    std::fs::write(directory.join("main.c"), main).unwrap();
    let place = world.dir.path().join("prefix/opt/luv/lib");
    let own = match cfg!(target_os = "macos") {
        true => format!("-Wl,-install_name,{}", place.join(file).display()),
        false => format!("-Wl,-soname,{file}"),
    };
    let paths = format!("-Wl,-rpath,{}", place.display());
    for arguments in [
        &["-shared", "-fPIC", "-o", file, "lib.c", &own][..],
        &["main.c", "-o", "editor", file, &paths],
    ] {
        let mut cc = Command::new("cc");
        let status = cc.current_dir(&directory).args(arguments).status();
        assert!(status.unwrap().success(), "{arguments:?}");
    }
    let bottled = |name: &str, version: &str, built: &str, to: &str, needs: &[&str]| {
        let archive = tar_gz(&[Entry::File {
            path: format!("{name}/{version}/{to}/{built}"),
            data: std::fs::read(directory.join(built)).unwrap(),
            mode: 0o755,
        }]);
        let sha256 = sha256(&archive);
        let place = format!("/{name}/blobs/sha256:{sha256}");
        world.server.serve(&place, archive);
        let bottle = Bottle {
            sha256,
            cellar: ":any".into(),
            tag: None,
        };
        BrewFormula {
            bottle: Some(bottle),
            ..world.formula(name, version, needs)
        }
    };
    let editor = || bottled("editor", "1", "editor", "bin", &["luv"]);

    world.write(2, vec![editor(), world.formula("luv", "1", &[])]);
    let (good, out, err) = world.ferro("brew install editor");
    let told = "a library that its programs load is not here: ";
    assert!(good && format!("{out}{err}").contains(told), "{out}{err}");
    let (good, out, err) = world.brew("linkage --test editor");
    assert!(!good && out.contains(file), "{out}{err}");
    let (_, out, _) = world.brew("linkage --reverse editor");
    assert!(out.contains("\n  bin/editor\n"), "{out}");
    let (_, out, _) = world.ferro("doctor");
    let checked = "programs without a library they load may not start: editor (";
    assert!(out.contains(checked), "{out}");

    world.write(3, vec![editor(), bottled("luv", "2", file, "lib", &[])]);
    let (good, out, err) = world.ferro("brew upgrade luv");
    assert!(
        good && !format!("{out}{err}").contains("start"),
        "{out}{err}"
    );
    let (good, out, err) = world.brew("linkage --test editor");
    assert!(good && out.is_empty(), "{out}{err}");
    assert!(!world.ferro("doctor").1.contains(checked));

    world.write(4, vec![editor(), world.formula("luv", "3", &[])]);
    let (good, out, err) = world.ferro("brew upgrade luv");
    let told = "editor 1 stays, and does not find ";
    assert!(good && format!("{out}{err}").contains(told), "{out}{err}");
    let (good, out, err) = world.ferro("--json brew linkage editor");
    let said: Value = serde_json::from_str(&out).unwrap();
    assert!(good && said[0]["broken"] == true, "{out}{err}");
}

#[test]
fn a_part_of_a_tree_is_shown_once_when_it_is_asked() {
    let Some(world) = World::new() else { return };
    let formulas = [
        ("app", &["lib", "base"][..]),
        ("lib", &["base"]),
        ("base", &[]),
    ];
    let formulas = formulas.map(|(name, needs)| world.formula(name, "1", needs));
    world.write(2, formulas.to_vec());
    let whole = "app\n├── lib\n│   └── base\n└── base";
    assert_eq!(world.ok("brew deps --tree app"), format!("{whole}\n"));
    let once = world.ok("brew deps --tree --prune app");
    assert_eq!(once, format!("{whole} (PRUNED)\n"));
}

#[test]
fn the_doctor_looks_at_what_that_of_homebrew_does() {
    let Some(world) = World::new() else { return };
    let formulas = [("app", &["lib"][..]), ("lib", &[])];
    let formulas = formulas.map(|(name, needs)| world.formula(name, "1", needs));
    world.write(2, formulas.to_vec());
    world.ok("brew install app");
    let checks = "check_missing_deps check_for_broken_symlinks check_for_unlinked_but_not_keg_only";
    let ready = "Your system is ready to brew.\n";
    assert_eq!(world.brew(&format!("doctor {checks}")).1, ready);

    world.ok("brew uninstall --ignore-dependencies lib");
    let (good, _, err) = world.brew(&format!("doctor {checks}"));
    let told = "missing: what these need is not installed: app (lib)\n  `ferro brew install lib`";
    assert!(!good && err.contains(told), "{err}");
    // `ferro doctor` says it, and does not fail for a warning.
    let (good, out, _) = world.ferro("doctor missing links");
    assert!(good && out.contains("app (lib)"), "{out}");
    assert!(!out.contains("database"), "{out}");
    world.ok("brew install lib");
    assert_eq!(world.brew(&format!("doctor {checks}")).1, ready);
}

#[test]
fn a_package_takes_its_new_name_when_it_is_asked() {
    let Some(world) = World::new() else { return };
    let [app, other] = ["app", "other"].map(|name| world.formula(name, "1", &[]));
    world.write(2, vec![app, other]);
    world.ok("brew install app other");
    let next = vec![
        world.formula("player", "1", &[]),
        world.formula("other", "2", &[]),
    ];
    world.write_renamed(3, next, &[("app", "player")]);

    assert!(world.ok("brew migrate -n app other").contains("player"));
    assert_eq!(
        world.brew("list --versions").1,
        "app 1\nlibrary 1\nother 1\nserver 1\n"
    );
    world.ok("brew migrate app other");
    // The other one, which only has a newer version, is left as it is.
    assert_eq!(
        world.brew("list --versions").1,
        "library 1\nother 1\nplayer 1\nserver 1\n"
    );
    let (good, _, _) = world.brew("migrate player");
    assert!(good);
}

/// The commands of a tool are those of one version at a time, which `link` chooses.
#[test]
fn a_version_that_is_linked_takes_the_place_of_the_other() {
    let Some(world) = World::new() else {
        return;
    };
    // Another version of `server`, with the same command.
    let command = Entry::bin("server@0/1/bin/server", "#!/bin/sh\necho 0\n");
    let bottle = tar_gz(&[command]);
    let digest = sha256(&bottle);
    let old = BrewFormula {
        keg_only: Some("it is an alternate version of another formula".into()),
        ..world.formula("server@0", "1", &[])
    };
    let old = BrewFormula {
        bottle: Some(Bottle {
            sha256: digest.clone(),
            ..old.bottle.clone().unwrap()
        }),
        ..old
    };
    for place in ["server@0", "server/0"] {
        let place = format!("/{place}/blobs/sha256:{digest}");
        world.server.serve(&place, bottle.clone());
    }
    let server = world.formula("server", "1", &["library"]);
    world.write(2, vec![server, world.formula("library", "1", &[]), old]);
    let linked = || {
        let link = world.dir.path().join("prefix/bin/server");
        let place = std::fs::read_link(link).unwrap().display().to_string();
        place.contains("server@0")
    };
    world.ok("brew install --yes server@0");
    assert!(!linked());

    let shown = world.ok("brew link --dry-run server@0");
    assert!(
        shown.starts_with("Would link:") && !shown.contains("way"),
        "{shown}"
    );
    let said = world.ok("brew link server@0");
    assert!(said.contains("unlinked") && linked(), "{said}");
    world.ok("brew link server");
    assert!(!linked());
    // What is of no package stays where it is, and the version that was linked too.
    world.ok("brew unlink server");
    std::fs::write(world.dir.path().join("prefix/bin/server"), "mine").unwrap();
    let (good, _, said) = world.ferro("brew link server@0");
    let advice = "`ferro brew link --overwrite server@0`";
    assert!(!good && said.contains(advice), "{said}");
    world.ok("brew link --overwrite server@0");
    assert!(linked());
}

/// A server that takes what it is asked and says nothing holds nobody back for long when there
/// is a catalog here, and the next command not at all.
#[test]
fn a_server_that_says_nothing_is_not_waited_for_when_there_is_a_catalog() {
    let Some(world) = World::new() else { return };
    // The system accepts for it.
    let mute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let config = world.home().join("config.toml");
    let settings = std::fs::read_to_string(&config).unwrap();
    let address = mute.local_addr().unwrap().to_string();
    let settings = settings.replace("127.0.0.1:9\"", &format!("{address}\""));
    std::fs::write(&config, settings.replace("retries = 0", "retries = 3")).unwrap();
    let old = SystemTime::now() - Duration::from_secs(2 * 24 * 3600);
    let checked = world.index().0.with_extension("etag");
    let checked = std::fs::File::options().write(true).open(checked);
    checked.unwrap().set_modified(old).unwrap();

    let waited = |most: u64| {
        let begun = Instant::now();
        let (good, out, err) = world.brew("info server");
        assert!(good && out.contains("server 1"), "{out}{err}");
        assert!(err.contains("could not be refreshed"), "{err}");
        let took = begun.elapsed();
        assert!(took < Duration::from_secs(most), "{took:?}: {err}");
        took
    };
    assert!(waited(30) >= Duration::from_secs(4));
    assert!(waited(4) < Duration::from_secs(4));
}

#[test]
fn commands_that_others_come_before_are_told() {
    let Some(world) = World::new() else { return };
    let formula = |name: &str| world.formula(name, "1", &[]);
    let old = BrewFormula {
        keg_only: Some("versioned_formula".into()),
        ..formula("tool@1")
    };
    world.write(2, vec![formula("tool"), formula("other"), old]);
    let root = world.dir.path();
    let (prefix, other) = (root.join("prefix"), root.join("other"));
    std::fs::create_dir(&other).unwrap();
    let program = |name: &str| {
        std::fs::copy("/bin/sh", other.join(name)).unwrap();
    };
    program("tool");
    let usual = std::env::var("PATH").unwrap();
    let path =
        |first: &Path, second: &Path| format!("{}:{}:{usual}", first.display(), second.display());
    let bin = prefix.join("bin");
    let after = path(&other, &bin);
    let hidden = [("PATH", after.as_str())];
    let (good, _, err) = world.run("brew install tool other", &hidden);
    let said = format!(
        "`tool` runs the one in {}, not of tool. For the shell to find these first, put {} \
         ahead of {} on the PATH.",
        other.display(),
        bin.display(),
        other.display()
    );
    assert!(good && err.contains(&said), "{err}");
    assert!(!err.contains("not of other"), "{err}");
    // It is still so afterwards.
    let (_, out, _) = world.run("brew info tool", &hidden);
    assert!(
        out.contains("On the PATH") && out.contains("not of tool"),
        "{out}"
    );
    let (_, out, _) = world.run("brew info tool --json", &hidden);
    let out: Value = serde_json::from_str(&out).unwrap();
    let shadowed = out
        .pointer("/shadowed")
        .or_else(|| out.pointer("/0/shadowed"));
    assert_eq!(shadowed.unwrap()[0]["commands"], json!(["tool"]), "{out}");
    // Another version of the same program has its links there.
    world.ok("brew install tool@1");
    let of = prefix.join("Cellar/tool@1/1/bin/tool");
    std::fs::copy("/bin/sh", of).unwrap();
    let first = path(&bin, &other);
    let (_, out, _) = world.run("brew info tool@1", &[("PATH", &first)]);
    let said = format!(
        "`tool` runs the one of tool, in {}, not of tool@1. To switch: `ferro brew link \
         tool@1`",
        bin.display()
    );
    assert!(out.contains(&said), "{out}");
    // Homebrew was told not to look, or there is nothing to say.
    for quiet in [
        &[hidden[0], ("HOMEBREW_NO_PATH_SHADOW_CHECK", "1")][..],
        &[("PATH", first.as_str())],
        &[("PATH", usual.as_str())],
    ] {
        let (good, out, _) = world.run("brew info tool", quiet);
        assert!(good && !out.contains("On the PATH"), "{out}");
    }
}
