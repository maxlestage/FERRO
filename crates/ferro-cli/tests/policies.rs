//! `policy.toml`, as the `ferro` binary follows it: a file that cannot be read stops only
//! what it is asked about, and every command that installs or starts something asks it.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::{Command, Output};

use ferro_testkit::{
    Entry, TempDir, TestServer, publish_source_tool, publish_tool, sha256, tar_gz,
};
use serde_json::{Value, json};

struct World {
    dir: TempDir,
    server: TestServer,
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl World {
    fn new() -> World {
        let world = World {
            dir: TempDir::new("cli-policies"),
            server: TestServer::start(),
        };
        std::fs::create_dir_all(world.home()).unwrap();
        std::fs::create_dir_all(world.project()).unwrap();
        world
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("ferro")
    }

    /// The directory where the commands run.
    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn policy(&self) -> PathBuf {
        self.home().join("policy.toml")
    }

    fn publish(&self, name: &str, version: &str) -> PathBuf {
        let registries = self.home().join("registries");
        publish_tool(&self.server, &registries, "test", name, version, &[])
    }

    /// The same, for a package that runs in the background.
    fn publish_service(&self, name: &str, version: &str) {
        let file = self.publish(name, version);
        let mut formula = std::fs::read_to_string(&file).unwrap();
        formula.push_str(&format!("\n[service]\ncommand = [\"{name}\"]\n"));
        std::fs::write(&file, formula).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(args)
            .current_dir(self.project())
            // Where services are written.
            .env("HOME", self.dir.path())
            .env_remove("XDG_CONFIG_HOME")
            .env("FERRO_HOME", self.home())
            .env("FERRO_HOMEBREW", "0")
            .env("NO_COLOR", "1");
        command
    }

    fn ferro(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.ferro(args);
        let (printed, said) = (text(&output.stdout), text(&output.stderr));
        assert!(output.status.success(), "{args:?}: {printed}\n{said}");
        printed
    }

    fn fails(&self, args: &[&str]) -> String {
        let output = self.ferro(args);
        let printed = text(&output.stdout);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {printed}");
        text(&output.stderr)
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ok(&[args, &["--json"]].concat())).unwrap()
    }

    /// The packages installed, with their versions.
    fn installed(&self) -> Vec<String> {
        let list = self.json(&["list"]);
        let told = |p: &Value| format!("{} {}", p["name"], p["version"]).replace('"', "");
        list.as_array().unwrap().iter().map(told).collect()
    }
}

/// Files that are no policy, and what is said of each.
const BROKEN: [(&str, &str); 5] = [
    ("", "it is empty"),
    (" \n\n", "it is empty"),
    // A rule of a newer FERRO.
    ("# why\n[future]\n", "line 2: unknown field `future`"),
    // Cut in the middle of a line.
    ("[packages]\ndeny = [\"ot", "line 2: "),
    (
        "[versions]\n\ndeny = [\"one two\"]\n",
        "line 3: versions.deny: `one two` is not",
    ),
];

#[test]
fn a_policy_that_cannot_be_read_stops_only_what_installs() {
    let world = World::new();
    world.publish("tool", "1.0.0");
    world.publish("gone", "1.0.0");
    world.ok(&["install", "tool"]);
    world.ok(&["install", "gone"]);
    world.ok(&["uninstall", "gone"]);
    world.publish("tool", "2.0.0");
    world.publish("other", "1.0.0");

    let check = |why: &str| {
        for command in [
            &["install", "other"][..],
            &["install", "other", "--dry-run"],
            &["install", "other@1.0.0", "--side-by-side"],
            &["upgrade"],
            &["use", "other"],
            &["exec", "other", "--", "other"],
            &["rollback"],
            &["policy", "show"],
            &["policy", "test"],
        ] {
            let refused = world.fails(command);
            let file = world.policy().display().to_string();
            for expected in [&*file, why, "`ferro policy clear` removes it"] {
                assert!(refused.contains(expected), "{command:?}: {refused}");
            }
        }
        // All the rest works, and says it where that is what is asked.
        assert_eq!(world.installed(), ["tool 1.0.0"]);
        for command in [
            &["outdated"][..],
            &["info", "tool"],
            &["history"],
            &["search", "tool"],
            &["exec", "tool", "--", "tool"],
            &["tap", "list"],
            &["pin", "tool"],
            &["unpin", "tool"],
        ] {
            let output = world.ferro(command);
            let said = text(&output.stderr);
            assert!(!said.contains("policy"), "{command:?}: {said}");
        }
        for command in ["doctor", "audit"] {
            let said = text(&world.ferro(&[command]).stdout);
            assert!(said.contains(why), "{command}: {said}");
        }
    };
    for (broken, why) in BROKEN {
        std::fs::write(world.policy(), broken).unwrap();
        check(why);
        assert!(world.ok(&["policy", "clear"]).contains("removed"));
    }
    std::fs::write(world.policy(), [0x23, 0xff, 0x0a]).unwrap();
    check("it cannot be read");
    // A link to a file that is gone is not the absence of a policy.
    std::fs::remove_file(world.policy()).unwrap();
    std::os::unix::fs::symlink(world.dir.path().join("team.toml"), world.policy()).unwrap();
    check("it cannot be read");

    // The other way to put it right.
    let rules = world.dir.path().join("rules.toml");
    std::fs::write(&rules, "[packages]\ndeny = [\"other\"]\n").unwrap();
    world.ok(&["policy", "apply", rules.to_str().unwrap()]);
    assert!(!world.dir.path().join("team.toml").exists());
    let refused = world.fails(&["install", "other"]);
    let named = format!("denied by the policy {}", world.policy().display());
    assert!(refused.contains(&named), "{refused}");
    world.ok(&["policy", "clear"]);
    world.ok(&["install", "other"]);
}

#[test]
fn a_file_to_check_must_be_a_policy() {
    let world = World::new();
    let file = world.dir.path().join("team.toml");
    let named = file.to_str().unwrap();
    for (broken, why) in [None].into_iter().chain(BROKEN.map(Some)).map(|broken| {
        // A name with a typing error is no policy either.
        broken.map_or((None, "it cannot be read"), |(text, why)| (Some(text), why))
    }) {
        if let Some(broken) = broken {
            std::fs::write(&file, broken).unwrap();
        }
        for command in [&["policy", "test", "--file"][..], &["policy", "apply"]] {
            let refused = world.fails(&[command, &[named]].concat());
            assert!(
                refused.contains(why) && refused.contains(named),
                "{command:?}: {refused}"
            );
        }
        assert!(!world.policy().exists());
    }
    // One that holds only a comment has no rule, and says so.
    std::fs::write(&file, "# Nothing is refused any more.\n").unwrap();
    world.ok(&["policy", "test", "--file", named]);
}

#[test]
fn a_policy_is_kept_as_it_was_written() {
    let world = World::new();
    let file = world.dir.path().join("team.toml");
    let named = file.to_str().unwrap();
    let rules = "# Its last version removes files (ticket 12).\n[packages]\ndeny = [\"tool\"]\n";
    std::fs::write(&file, rules).unwrap();
    world.ok(&["policy", "apply", named]);
    assert_eq!(std::fs::read_to_string(world.policy()).unwrap(), rules);

    // What cannot be written whole leaves the one that is there.
    let other = world.dir.path().join("other.toml");
    std::fs::write(&other, "# None.\n").unwrap();
    let aside = world.policy().with_extension("tmp");
    std::fs::create_dir(&aside).unwrap();
    world.fails(&["policy", "apply", other.to_str().unwrap()]);
    assert_eq!(std::fs::read_to_string(world.policy()).unwrap(), rules);
    std::fs::remove_dir(&aside).unwrap();

    // Not while another FERRO changes the installation.
    let lock = std::fs::File::create(ferro_config::Paths::at(world.home()).lock_file()).unwrap();
    lock.lock().unwrap();
    let held: [&[&str]; 2] = [
        &["policy", "clear"],
        &["policy", "apply", other.to_str().unwrap()],
    ];
    for command in held {
        world.fails(command);
        assert_eq!(std::fs::read_to_string(world.policy()).unwrap(), rules);
    }
    drop(lock);

    world.ok(&["policy", "clear"]);
    assert!(!world.policy().exists());
    let history = world.json(&["history"]);
    let told = |at: usize| (&history[at]["action"], &history[at]["detail"]);
    assert_eq!(told(0).0, "policy-clear");
    assert_eq!(told(1).0, "policy-apply");
    assert_eq!(told(1).1.as_str().unwrap(), format!("from {named}"));
    // Which is nothing to undo.
    assert!(world.fails(&["rollback"]).contains("nothing to roll back"));
}

impl World {
    fn prefix(&self) -> PathBuf {
        self.dir.path().join("prefix")
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join(name), text).unwrap();
    }

    /// `ferro`, with the packages of a made-up Homebrew and a manager of services that
    /// notes what it is asked.
    fn whole_ferro(&self, args: &[&str]) -> Output {
        let bin = self.dir.path().join("bin");
        let path = std::env::var("PATH").unwrap_or_default();
        self.command(args)
            .env_remove("FERRO_HOMEBREW")
            .env("PATH", format!("{}:{path}", bin.display()))
            .output()
            .unwrap()
    }

    fn whole_ok(&self, args: &[&str]) -> String {
        let output = self.whole_ferro(args);
        let (printed, said) = (text(&output.stdout), text(&output.stderr));
        assert!(output.status.success(), "{args:?}: {printed}\n{said}");
        format!("{printed}{said}")
    }

    /// One of each: what each command would install, put back or start.
    fn whole() -> World {
        use ferro_core::homebrew::{Bottle, BrewFormula, Catalog, Index, Tag, store::Store};
        let world = World::new();
        let config = format!(
            "[homebrew]\nprefix = \"{0}\"\napi = \"{1}\"\nbottles = \"{1}\"\n[download]\nretries = 0\n\
             [security]\nattestations = \"off\"\n",
            world.prefix().display(),
            world.server.url("/nothing"),
        );
        std::fs::write(world.home().join("config.toml"), config).unwrap();

        // A manager of services: one runs once it was started, until it is disabled. Where
        // `bare` is, it gives them no namespace.
        let bin = world.dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = r#"#!/bin/sh
at="$(dirname "$0")"
units="$HOME/.config/systemd/user"
for arg in "$@"; do case "$arg" in *.service) unit=$arg ;; esac; done
case "$2" in
  is-system-running) echo running ;;
  restart | start)
    if [ -e "$at/bare" ] && grep -q ProtectSystem "$units/$unit"; then exit 1; fi
    : > "$at/on-$unit" ;;
  disable | stop) rm -f "$at/on-$unit" ;;
  is-active) [ -e "$at/on-$unit" ] && echo active ;;
  show)
    if [ "$3" = --property=ExecMainStatus ]; then echo 226
    elif [ -e "$at/on-$unit" ]; then echo ActiveState=active; echo MainPID=42
    else echo ActiveState=inactive; fi ;;
esac
"#;
        for name in ["systemctl", "launchctl"] {
            let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
            std::fs::write(bin.join(name), script).unwrap();
            std::fs::set_permissions(bin.join(name), mode).unwrap();
        }

        // FERRO's packages. `gone` was there when the environment was written down.
        world.publish("tool", "1.0.0");
        world.publish("tool", "2.0.0");
        world.publish("old", "1.0.0");
        world.publish("gone", "1.0.0");
        world.publish("broken", "1.0.0");
        world.publish_service("daemon", "1.0.0");
        for name in ["tool@1.0.0", "old", "gone", "broken", "daemon"] {
            world.ok(&["install", name]);
        }
        world.ok(&["install", "tool@2.0.0", "--side-by-side"]);
        let path = |name: &str| world.dir.path().join(name).display().to_string();
        world.ok(&["bundle", "export", &path("before.toml")]);
        world.ok(&["snapshot", "create", "before"]);
        world.ok(&["profile", "save", "before"]);
        world.ok(&["uninstall", "gone"]);
        std::fs::remove_file(world.home().join("packages/broken/1.0.0/bin/broken")).unwrap();
        world.publish("old", "2.0.0");
        let new = world.publish("new", "1.0.0");
        std::fs::copy(new, world.dir.path().join("file.toml")).unwrap();
        let registries = world.home().join("registries");
        publish_source_tool(&world.server, &registries, "test", "built", "1.0.0");
        std::fs::write(world.project().join("ferro.toml"), "[tools]\nnew = \"1\"\n").unwrap();
        // Another registry, and a bundle that brings it.
        publish_tool(
            &world.server,
            world.dir.path(),
            "other",
            "extra",
            "1.0.0",
            &[],
        );
        let taps = format!(
            "schema = 1\ncreated = \"2026-12-24\"\n[[tap]]\nname = \"other\"\nsource = \"{}\"\n",
            path("other")
        );
        world.write("taps.toml", &taps);

        // Homebrew's.
        world.write("Brewfile", "brew \"brewed\"\n");
        for version in ["1.0", "2.0"] {
            let keg = world.prefix().join("Cellar/wget").join(version);
            std::fs::create_dir_all(keg.join("bin")).unwrap();
            std::fs::write(keg.join("bin/wget"), "").unwrap();
            let receipt = json!({
                "installed_on_request": true, "poured_from_bottle": true,
                "source": { "tap": "homebrew/core" },
            });
            std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
        }
        std::fs::create_dir_all(world.prefix().join("opt")).unwrap();
        let opt = world.prefix().join("opt/wget");
        std::os::unix::fs::symlink("../Cellar/wget/2.0", opt).unwrap();
        let formula = |name: &str, version: &str| {
            let command = Entry::bin(&format!("{name}/{version}/bin/{name}"), "#!/bin/sh\n");
            let bottle = tar_gz(&[command]);
            let sha256 = sha256(&bottle);
            let path = format!("/nothing/{name}/blobs/sha256:{sha256}");
            world.server.serve(&path, bottle);
            BrewFormula {
                name: name.into(),
                version: version.into(),
                bottle: Some(Bottle {
                    sha256,
                    cellar: ":any".into(),
                    tag: None,
                }),
                service: Some(
                    json!({ "service_run_args": [["$HOMEBREW_PREFIX/opt/wget/bin/wget"]] }),
                ),
                ..BrewFormula::default()
            }
        };
        let font = ferro_core::homebrew::cask::CaskEntry {
            token: "font-test".into(),
            version: "1.0".into(),
            urls: vec!["https://127.0.0.1:1/font.zip".into()],
            sha256: Some("0".repeat(64)),
            artifacts: vec![json!({ "font": ["Test.ttf"] })],
            ..Default::default()
        };
        let catalog = Catalog {
            generated_at: 4_000_000_000,
            formulas: vec![formula("brewed", "1.0"), formula("wget", "3.0")],
            casks: vec![font],
            ..Catalog::default()
        };
        let ferro = ferro_core::Ferro::open(ferro_config::Paths::at(world.home())).unwrap();
        let system = Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .map(|output| text(&output.stdout).trim().to_owned());
        let tag = Tag::of(ferro.platform(), system.ok().as_deref()).unwrap();
        let file = Store::new(&world.home().join("homebrew"), &tag).index_file();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        Index::write(&file, &catalog, &tag).unwrap();
        std::fs::write(file.with_extension("etag"), "").unwrap();
        world
    }
}

#[test]
fn a_service_that_runs_already_goes_on_and_is_reported() {
    let world = World::whole();
    let runs = |unit: &str| {
        world
            .dir
            .path()
            .join("bin")
            .join(format!("on-{unit}"))
            .exists()
    };
    world.whole_ok(&["services", "start", "daemon"]);
    assert!(runs("ferro-daemon.service"));
    std::fs::write(world.policy(), "[services]\nallow = false\n").unwrap();
    let named = world.policy().display().to_string();
    let reported = |said: &str, name: &str| {
        let reason = format!("the policy {named} does not allow services");
        let stop = format!("`ferro services stop {name}` stops it");
        assert!(said.contains(&reason) && said.contains(&stop), "{said}");
    };

    // An upgrade, then the version before.
    world.publish_service("daemon", "2.0.0");
    reported(&world.whole_ok(&["upgrade", "daemon"]), "daemon");
    assert!(runs("ferro-daemon.service"));
    world.whole_ok(&["install", "daemon@1.0.0", "--side-by-side"]);
    reported(&world.whole_ok(&["switch", "daemon", "1.0.0"]), "daemon");
    assert!(runs("ferro-daemon.service"));
    // As said. It is not to start again.
    world.whole_ok(&["services", "stop", "daemon"]);
    assert!(!runs("ferro-daemon.service"));
    let refused = text(&world.whole_ferro(&["services", "start", "daemon"]).stderr);
    assert!(refused.contains(&named), "{refused}");
    // Nothing is said of one that does not run.
    let said = world.whole_ok(&["switch", "daemon", "2.0.0"]);
    assert!(!said.contains("does not allow services"), "{said}");

    // The same of Homebrew's.
    if cfg!(target_os = "macos") || ferro_core::homebrew::runtime::missing_runtime().any() {
        return;
    }
    world.whole_ok(&["policy", "clear"]);
    world.whole_ok(&["services", "start", "wget"]);
    assert!(runs("sh.brew.wget.service"));
    std::fs::write(world.policy(), "[services]\nallow = false\n").unwrap();
    reported(&world.whole_ok(&["brew", "upgrade", "wget"]), "wget");
    assert!(runs("sh.brew.wget.service"));
}

#[test]
#[cfg(target_os = "linux")]
fn a_service_does_not_start_with_less_than_the_required_hardening() {
    let world = World::whole();
    let bin = world.dir.path().join("bin");
    let file = |name: &str| {
        let units = world.dir.path().join(".config/systemd/user");
        std::fs::read_to_string(units.join(name)).ok()
    };
    // Where the system gives less, and nobody asks for more.
    std::fs::write(bin.join("bare"), "").unwrap();
    world.whole_ok(&["services", "start", "daemon"]);
    let unit = file("ferro-daemon.service").unwrap();
    assert!(!unit.contains("ProtectSystem"), "{unit}");

    std::fs::write(world.policy(), "[services]\nhardening = \"full\"\n").unwrap();
    let output = world.whole_ferro(&["services", "restart", "daemon"]);
    let said = text(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{said}");
    let named = format!("the policy {}", world.policy().display());
    let expected = format!(
        "the service of daemon cannot start: {named} requires the full hardening of services, \
         which this system does not give"
    );
    assert!(said.contains(&expected), "{said}");
    // Neither now nor at the next login.
    assert!(!bin.join("on-ferro-daemon.service").exists());
    assert_eq!(file("ferro-daemon.service"), None);

    // Those of Homebrew have none, whatever the system gives.
    std::fs::remove_file(bin.join("bare")).unwrap();
    world.whole_ok(&["services", "start", "daemon"]);
    let said = text(&world.whole_ferro(&["services", "start", "wget"]).stderr);
    let expected = "FERRO does not harden those of Homebrew";
    assert!(said.contains(&named) && said.contains(expected), "{said}");
}

#[test]
fn a_registry_the_policy_refuses_is_not_added() {
    let world = World::new();
    for (registry, package) in [("one", "first"), ("two", "second")] {
        publish_tool(
            &world.server,
            world.dir.path(),
            registry,
            package,
            "1.0.0",
            &[],
        );
    }
    let path = |name: &str| world.dir.path().join(name).display().to_string();
    let bundle = path("bundle.toml");
    for name in ["one", "two"] {
        world.ok(&["tap", "add", name, &path(name)]);
    }
    world.ok(&["install", "second"]);
    world.ok(&["bundle", "export", &bundle]);
    world.ok(&["uninstall", "second"]);
    for name in ["one", "two"] {
        world.ok(&["tap", "remove", name]);
    }
    let named = format!("the policy {}", world.policy().display());
    let policy = |text: &str| std::fs::write(world.policy(), text).unwrap();
    // But for the registry inside of FERRO.
    let none = || {
        let list = world.json(&["tap", "list"]);
        assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
    };

    // By its name, or for a key it does not have.
    policy("[registries]\nallow = [\"one\"]\n");
    let said = world.fails(&["tap", "add", "two", &path("two")]);
    let expected = format!("registry `two` cannot be added: it is not allowed by {named}");
    assert!(said.contains(&expected), "{said}");
    // The first of the bundle is not added before the second is refused.
    let said = world.fails(&["bundle", "import", &bundle]);
    assert!(said.contains(&expected), "{said}");
    none();
    policy("[security]\nrequire_signed_registry = true\n");
    let said = world.fails(&["tap", "add", "one", &path("one")]);
    assert!(
        said.contains(&format!("{named} requires signed registries")),
        "{said}"
    );
    none();
    // Nor is one for a package that is refused.
    policy("[packages]\ndeny = [\"second\"]\n");
    assert!(world.fails(&["bundle", "import", &bundle]).contains(&named));
    none();
    world.ok(&["policy", "clear"]);
    world.ok(&["bundle", "import", &bundle]);
    assert_eq!(world.installed(), ["second 1.0.0"]);
}
