//! `policy.toml`, as the `ferro` binary follows it: a file that cannot be read stops only
//! what it is asked about, and every command that installs or starts something asks it.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::{Command, Output};

use ferro_testkit::{TempDir, TestServer, publish_tool};
use serde_json::Value;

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
