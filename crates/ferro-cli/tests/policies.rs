//! `policy.toml`, as the `ferro` binary follows it: a file that cannot be read stops only
//! what it is asked about, and every command that installs or starts something asks it.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use ferro_testkit::{
    Entry, TempDir, TestServer, publish_source_tool, publish_tool, sha256, tar_gz,
};
use serde_json::{Value, json};

struct World {
    dir: TempDir,
    server: TestServer,
    /// Whether the policy of the machine is that of the test, and not of the machine it is on.
    has_machine: bool,
}

/// `ferro` itself, with another file for the policy of the machine. The program always reads
/// the same one, and nothing tells it another: this is its library, that a test calls from a
/// program of its own.
#[test]
#[ignore = "run by the other tests, as if it was `ferro`"]
fn as_ferro() {
    let Ok(args) = std::env::var("FERRO_TEST_ARGS") else {
        return;
    };
    let mut args: Vec<std::ffi::OsString> = serde_json::from_str::<Vec<String>>(&args)
        .unwrap()
        .into_iter()
        .map(Into::into)
        .collect();
    args.insert(0, "ferro".into());
    let machine = PathBuf::from(std::env::var_os("FERRO_TEST_MACHINE").unwrap());
    println!("{BEGINS}");
    let code = ferro_cli::run(args, &machine);
    std::process::exit(i32::from(code != std::process::ExitCode::SUCCESS));
}

/// What `ferro` prints is after this line.
const BEGINS: &str = "=== ferro ===";

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl World {
    fn new() -> World {
        let world = World {
            dir: TempDir::new("cli-policies"),
            server: TestServer::start(),
            has_machine: false,
        };
        std::fs::create_dir_all(world.home()).unwrap();
        std::fs::create_dir_all(world.project()).unwrap();
        world
    }

    /// The policy of the machine, where `ferro` is given one.
    fn machine(&self) -> PathBuf {
        self.dir.path().join("etc/ferro/policy.toml")
    }

    /// From now on, the policy of the machine is there.
    fn give_machine(&mut self) {
        std::fs::create_dir_all(self.machine().parent().unwrap()).unwrap();
        self.has_machine = true;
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

    /// The policy of a registry, for every profile.
    fn followed(&self) -> PathBuf {
        self.home().join("policy/followed.json")
    }

    /// The registry whose policy is followed was signed long ago.
    fn expire(&self) {
        let kept = std::fs::read_to_string(self.followed()).unwrap();
        let mut kept: Value = serde_json::from_str(&kept).unwrap();
        kept["expires"] = "2026-01-31".into();
        std::fs::write(self.followed(), kept.to_string()).unwrap();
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
        let mut command = match self.has_machine {
            false => Command::new(env!("CARGO_BIN_EXE_ferro")),
            true => Command::new(std::env::current_exe().unwrap()),
        };
        match self.has_machine {
            false => command.args(args),
            true => command
                .args(["as_ferro", "--exact", "--ignored", "--nocapture"])
                .env("FERRO_TEST_ARGS", json!(args).to_string())
                .env("FERRO_TEST_MACHINE", self.machine())
                // As that of a program, and not of a test.
                .env("RUST_MIN_STACK", "8388608"),
        };
        command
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
        self.output(&mut self.command(args))
    }

    fn output(&self, command: &mut Command) -> Output {
        let mut output = command.output().unwrap();
        if self.has_machine {
            let printed = text(&output.stdout);
            let line = format!("{BEGINS}\n");
            let (_, printed) = printed.split_once(&line).unwrap();
            output.stdout = printed.as_bytes().to_vec();
        }
        output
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

/// Several homes can share one file, kept with the settings of their owner.
#[test]
fn a_policy_that_is_a_link_stays_one() {
    let world = World::new();
    let settings = world.dir.path().join("settings");
    std::fs::create_dir(&settings).unwrap();
    let shared = settings.join("team.toml");
    std::fs::write(&shared, "# old\n").unwrap();
    std::fs::write(settings.join("team.tmp"), "mine").unwrap();
    std::os::unix::fs::symlink("../settings/team.toml", world.policy()).unwrap();
    let rules = world.dir.path().join("rules.toml");
    std::fs::write(&rules, "[packages]\ndeny = [\"other\"]\n").unwrap();
    world.ok(&["policy", "apply", rules.to_str().unwrap()]);
    let link = std::fs::read_link(world.policy()).unwrap();
    assert_eq!(link, Path::new("../settings/team.toml"));
    let read = |file: &Path| std::fs::read_to_string(file).unwrap();
    assert_eq!(read(&shared), read(&rules));
    // Nothing of its owner's beside it is touched, nor anything left there.
    assert_eq!(read(&settings.join("team.tmp")), "mine");
    assert_eq!(std::fs::read_dir(&settings).unwrap().count(), 2);
}

/// What the policy keeps where it is does not stop the others, and is not up to date.
#[test]
fn an_upgrade_of_all_leaves_what_the_policy_refuses() {
    let world = World::new();
    for name in ["tool", "good"] {
        world.publish(name, "1.0.0");
        world.ok(&["install", name]);
        world.publish(name, "2.0.0");
    }
    std::fs::write(world.policy(), "[versions]\ndeny = [\"tool@2.0.0\"]\n").unwrap();
    let output = world.ferro(&["upgrade"]);
    assert_eq!(output.status.code(), Some(0));
    let said = text(&output.stdout) + &text(&output.stderr);
    let why = "tool stays as it is: tool 2.0.0 is denied by the policy";
    assert!(said.contains(why), "{said}");
    let list = world.ok(&["list", "--versions"]);
    assert_eq!(
        (list.matches("2.0.0").count(), list.matches("1.0.0").count()),
        (1, 1)
    );
    let output = world.ferro(&["upgrade"]);
    assert_eq!(output.status.code(), Some(0));
    let said = text(&output.stdout) + &text(&output.stderr);
    assert!(
        said.contains(why) && said.contains("Nothing to upgrade."),
        "{said}"
    );
    let named = world.ferro(&["upgrade", "tool"]);
    assert_eq!(named.status.code(), Some(1));
}

/// The file of a team is read, or written, by those its owner chose.
#[test]
fn a_policy_that_changes_keeps_who_can_read_it() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    let rules = world.dir.path().join("rules.toml");
    std::fs::write(&rules, "[packages]\ndeny = [\"other\"]\n").unwrap();
    let apply = || world.ok(&["policy", "apply", rules.to_str().unwrap()]);
    let mode = |file: &Path| std::fs::metadata(file).unwrap().permissions().mode() & 0o777;
    // A new one is as any new file.
    apply();
    assert_eq!(mode(&world.policy()), mode(&rules));
    let shared = world.dir.path().join("team.toml");
    std::fs::write(&shared, "# old\n").unwrap();
    for wanted in [0o600, 0o664] {
        for file in [&world.policy(), &shared] {
            std::fs::set_permissions(file, PermissionsExt::from_mode(wanted)).unwrap();
        }
        apply();
        assert_eq!(mode(&world.policy()), wanted);
        std::fs::remove_file(world.policy()).unwrap();
        std::os::unix::fs::symlink(&shared, world.policy()).unwrap();
        apply();
        assert_eq!(mode(&shared), wanted);
        std::fs::remove_file(world.policy()).unwrap();
        std::fs::write(world.policy(), "# old\n").unwrap();
    }
}

/// Nothing of a directory is removed: FERRO did not make it.
#[test]
fn a_directory_in_the_place_of_the_policy_is_told_of() {
    let world = World::new();
    world.publish("tool", "1.0.0");
    let rules = world.dir.path().join("rules.toml");
    std::fs::write(&rules, "[packages]\ndeny = [\"other\"]\n").unwrap();
    std::fs::create_dir(world.policy()).unwrap();
    let inside = world.policy().join("notes.txt");
    std::fs::write(&inside, "ours").unwrap();
    let place = world.policy().display().to_string();
    for args in [
        &["policy", "clear"][..],
        &["policy", "apply", rules.to_str().unwrap()],
        &["install", "tool"],
    ] {
        let said = world.fails(args);
        let told = "it is a directory, and not a file: move it away, or remove it if nothing in it is of use";
        assert!(
            said.contains(&place) && said.contains(told),
            "{args:?}: {said}"
        );
        assert!(!said.contains("ferro policy clear"), "{args:?}: {said}");
        assert_eq!(std::fs::read_to_string(&inside).unwrap(), "ours");
    }
    // A link to a directory is a link: it goes, and the directory stays.
    let aside = world.dir.path().join("aside");
    std::fs::rename(world.policy(), &aside).unwrap();
    std::os::unix::fs::symlink(&aside, world.policy()).unwrap();
    world.ok(&["policy", "clear"]);
    assert!(aside.join("notes.txt").exists());
    assert!(std::fs::symlink_metadata(world.policy()).is_err());
}

/// Whoever of a team applies the policy they share, it is replaced whole or not at all, and what
/// is no longer as it was is said.
#[test]
fn a_policy_that_is_shared_is_replaced_and_never_written_over() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
    use std::os::unix::process::CommandExt;
    let world = World::new();
    let root = world.dir.path();
    // Only root can make a file of somebody else; it then applies the policy as another user,
    // who may not reach where FERRO was built.
    let is_root = std::fs::metadata(root).unwrap().uid() == 0;
    let (owner, member, group, other) = (52_000, 52_001, 53_000, 53_001);
    let ferro = root.join("ferro-to-run");
    std::fs::copy(env!("CARGO_BIN_EXE_ferro"), &ferro).unwrap();
    let shared = root.join("shared");
    let team = shared.join("policy.toml");
    std::fs::create_dir(&shared).unwrap();
    std::os::unix::fs::symlink(&team, world.policy()).unwrap();
    let set = |path: &Path, mode: u32| {
        std::fs::set_permissions(path, PermissionsExt::from_mode(mode)).unwrap();
    };
    if is_root {
        for path in [&world.home(), &world.project()] {
            chown(path, Some(member), Some(group)).unwrap();
        }
        chown(&shared, Some(owner), Some(group)).unwrap();
    }
    let owner_lost = "its owner (user 52000)";
    let in_place = "never written over the one there is";
    // The directory, the file and its group, what is said, and whether it is only so when the
    // file is that of somebody else.
    for (at, (directory, mode, its_group, said, of_another)) in [
        (0o775, 0o660, group, owner_lost, true),
        (0o775, 0o664, group, owner_lost, true),
        (0o775, 0o666, other, "its group (group 53001)", true),
        (0o775, 0o644, group, "you may not write it", true),
        (0o555, 0o664, group, in_place, false),
    ]
    .into_iter()
    .enumerate()
    {
        if of_another && !is_root && mode != 0o660 {
            continue;
        }
        set(&shared, 0o755);
        let _ = std::fs::remove_file(&team);
        std::fs::write(&team, "# old\n").unwrap();
        if is_root {
            chown(&team, Some(owner), Some(its_group)).unwrap();
        }
        set(&team, mode);
        set(&shared, directory);
        let before = std::fs::metadata(&team).unwrap();
        let rules = root.join("rules.toml");
        let text = format!("# {at}\n[packages]\ndeny = [\"other\"]\n");
        std::fs::write(&rules, &text).unwrap();
        let mut command = Command::new(&ferro);
        command
            .args(["policy", "apply", rules.to_str().unwrap()])
            .current_dir(world.project())
            .env("HOME", world.home())
            .env("FERRO_HOME", world.home())
            .env("FERRO_HOMEBREW", "0");
        if is_root {
            command.uid(member).gid(group);
        }
        let output = ferro_testkit::output_of(&mut command);
        let told = self::text(&output.stderr);
        let after = std::fs::metadata(&team).unwrap();
        let now = std::fs::read_to_string(&team).unwrap();
        assert_eq!(told.contains(said), is_root || !of_another, "{at}: {told}");
        if [in_place, "you may not write it"].contains(&said) {
            assert!(!output.status.success());
            assert_eq!((now.as_str(), after.ino()), ("# old\n", before.ino()));
        } else {
            assert!(output.status.success(), "{told}");
            assert_eq!(now, text);
            assert_ne!(after.ino(), before.ino());
            assert_eq!(after.mode(), before.mode());
            assert_eq!(after.gid() == before.gid(), its_group == group || !is_root);
        }
        assert_eq!(std::fs::read_dir(&shared).unwrap().count(), 1);
    }
    // It goes with the rest.
    set(&shared, 0o755);
}

/// What only root can put on a file is lost when somebody else applies the policy: this is said,
/// and stops nothing. What would let more users write it does.
#[cfg(target_os = "linux")]
#[test]
fn a_policy_that_would_be_open_to_more_users_is_not_replaced() {
    use rustix::fs::{XattrFlags, setxattr};
    use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
    use std::os::unix::process::CommandExt;
    let world = World::new();
    let root = world.dir.path();
    if std::fs::metadata(root).unwrap().uid() != 0 {
        return;
    }
    let (member, group, other) = (52_001, 53_000, 53_001);
    let ferro = root.join("ferro-to-run");
    std::fs::copy(env!("CARGO_BIN_EXE_ferro"), &ferro).unwrap();
    std::fs::set_permissions(root, PermissionsExt::from_mode(0o755)).unwrap();
    for path in [&world.home(), &world.project()] {
        chown(path, Some(member), Some(group)).unwrap();
    }
    let (policy, rules) = (world.policy(), root.join("rules.toml"));
    std::fs::write(&rules, "# new\n").unwrap();
    let apply = || {
        let mut command = Command::new(&ferro);
        command
            .args(["policy", "apply", rules.to_str().unwrap()])
            .current_dir(world.project())
            .env("HOME", world.home())
            .env("FERRO_HOME", world.home())
            .env("FERRO_HOMEBREW", "0")
            .uid(member)
            .gid(group);
        let output = ferro_testkit::output_of(&mut command);
        (output.status.success(), text(&output.stderr))
    };
    std::fs::write(&policy, "# old\n").unwrap();
    chown(&policy, Some(member), Some(group)).unwrap();
    if setxattr(&policy, "security.ferro", b"1", XattrFlags::empty()).is_ok() {
        let (done, said) = apply();
        assert!(
            done && said.contains("its attribute security.ferro"),
            "{said}"
        );
        assert_eq!(std::fs::read_to_string(&policy).unwrap(), "# new\n");
    }
    // Its group may write it, and is not one of this user: another would in its place.
    std::fs::write(&policy, "# old\n").unwrap();
    chown(&policy, Some(member), Some(other)).unwrap();
    std::fs::set_permissions(&policy, PermissionsExt::from_mode(0o660)).unwrap();
    let (done, said) = apply();
    assert!(
        !done && said.contains("others could then write it"),
        "{said}"
    );
    assert_eq!(std::fs::read_to_string(&policy).unwrap(), "# old\n");
}

/// What an interruption left is neither used again nor followed, and is nobody's to remove.
#[test]
fn what_an_interruption_left_is_not_the_next_policy() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    world.ok(&["list"]);
    let rules = world.dir.path().join("rules.toml");
    std::fs::write(&rules, "[packages]\ndeny = [\"other\"]\n").unwrap();
    let left = world.policy().with_file_name(".policy.toml.ferro.tmp");
    let elsewhere = world.dir.path().join("elsewhere");
    std::fs::write(&elsewhere, "mine").unwrap();
    std::os::unix::fs::symlink(&elsewhere, &left).unwrap();
    world.ok(&["policy", "apply", rules.to_str().unwrap()]);
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "mine");
    assert!(
        !std::fs::symlink_metadata(world.policy())
            .unwrap()
            .is_symlink()
    );
    world.ok(&["policy", "clear"]);
    std::fs::remove_file(&left).unwrap();
    std::fs::write(&left, "").unwrap();
    std::fs::set_permissions(&left, PermissionsExt::from_mode(0o666)).unwrap();
    world.ok(&["policy", "apply", rules.to_str().unwrap()]);
    let mode = |file: &Path| std::fs::metadata(file).unwrap().permissions().mode();
    assert_eq!(mode(&world.policy()), mode(&rules));
}

/// Each home has its own lock, and they share one policy.
#[test]
fn two_homes_can_apply_the_policy_they_share_at_once() {
    let world = World::new();
    let team = world.dir.path().join("team.toml");
    std::fs::write(&team, "# old\n").unwrap();
    std::thread::scope(|scope| {
        for who in 0..4 {
            let (world, team) = (&world, &team);
            scope.spawn(move || {
                let home = world.dir.path().join(format!("home-{who}"));
                std::fs::create_dir_all(&home).unwrap();
                std::os::unix::fs::symlink(team, home.join("policy.toml")).unwrap();
                let rules = world.dir.path().join(format!("rules-{who}.toml"));
                std::fs::write(&rules, format!("# {who}\n")).unwrap();
                for _ in 0..15 {
                    let output = Command::new(env!("CARGO_BIN_EXE_ferro"))
                        .args(["policy", "apply", rules.to_str().unwrap()])
                        .current_dir(world.project())
                        .env("HOME", &home)
                        .env("FERRO_HOME", &home)
                        .env("FERRO_HOMEBREW", "0")
                        .output()
                        .unwrap();
                    assert!(output.status.success(), "{}", text(&output.stderr));
                }
            });
        }
    });
    let left = std::fs::read_dir(world.dir.path()).unwrap().flatten();
    let left = left.filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"));
    assert_eq!(left.count(), 0);
}

/// Someone let another user read it, or marked it for a tool of theirs: neither is lost, and a
/// new file does not get what its directory gives.
#[test]
fn a_policy_that_is_replaced_keeps_its_access_list_and_its_attributes() {
    use rustix::fs::{XattrFlags, getxattr, setxattr};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let world = World::new();
    world.ok(&["list"]);
    let (policy, rules) = (world.policy(), world.dir.path().join("rules.toml"));
    let apply = |at: usize| {
        let text = format!("# {at}\n[packages]\ndeny = [\"other\"]\n");
        std::fs::write(&rules, &text).unwrap();
        world.ok(&["policy", "apply", rules.to_str().unwrap()]);
        assert_eq!(std::fs::read_to_string(&policy).unwrap(), text);
    };
    std::fs::write(&policy, "# old\n").unwrap();
    std::fs::set_permissions(&policy, PermissionsExt::from_mode(0o640)).unwrap();
    #[cfg(target_os = "linux")]
    let list = {
        let entry = |tag: u16, may: u16, who: u32| {
            [
                &tag.to_le_bytes()[..],
                &may.to_le_bytes(),
                &who.to_le_bytes(),
            ]
            .concat()
        };
        let nobody = u32::MAX;
        let mut list = 2u32.to_le_bytes().to_vec();
        for (tag, may, who) in [
            (1, 6, nobody),
            (2, 4, 52_001),
            (4, 0, nobody),
            (16, 4, nobody),
            (32, 0, nobody),
        ] {
            list.extend(entry(tag, may, who));
        }
        list
    };
    #[cfg(target_os = "linux")]
    let (name, listed) = {
        let given = "system.posix_acl_default";
        let listed = setxattr(world.home(), given, &list, XattrFlags::empty()).is_ok();
        // Without a list, it does not get one.
        apply(0);
        let name = "system.posix_acl_access";
        assert!(getxattr(&policy, name, &mut [0; 256][..]).is_err());
        (
            name,
            listed && setxattr(&policy, name, &list, XattrFlags::empty()).is_ok(),
        )
    };
    #[cfg(target_os = "macos")]
    let listed = {
        let chmod = Command::new("/bin/chmod")
            .args(["+a", "everyone deny execute"])
            .arg(&policy)
            .status();
        chmod.unwrap().success()
    };
    let marked = setxattr(&policy, "user.team", b"blue", XattrFlags::empty()).is_ok();
    let has = |name: &str| {
        let mut value = [0; 256];
        let size = getxattr(&policy, name, &mut value[..]).unwrap();
        value[..size].to_vec()
    };
    #[cfg(target_os = "linux")]
    let lists = || has(name);
    #[cfg(target_os = "macos")]
    let lists = || {
        let shown = Command::new("/bin/ls").arg("-le").arg(&policy).output();
        let shown = text(&shown.unwrap().stdout);
        assert!(shown.contains("everyone deny execute"), "{shown}");
        shown.lines().skip(1).map(str::to_owned).collect::<Vec<_>>()
    };
    for (at, mode) in [(1, 0o640), (2, 0o440)] {
        std::fs::set_permissions(&policy, PermissionsExt::from_mode(mode)).unwrap();
        let before = std::fs::metadata(&policy).unwrap();
        let list = listed.then(lists);
        apply(at);
        if marked {
            assert_eq!(has("user.team"), b"blue");
        }
        assert_eq!(listed.then(lists), list);
        let after = std::fs::metadata(&policy).unwrap();
        assert_eq!(after.mode(), before.mode());
        // Another file in its place, and not that one cut short for a while.
        assert_ne!(after.ino(), before.ino());
    }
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
    let long = world.dir.path().join("long.toml");
    std::fs::write(&long, "# None.\n".repeat(100_000)).unwrap();
    let output = Command::new("/bin/sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 512; exec \"$@\"", "sh"])
        .arg(env!("CARGO_BIN_EXE_ferro"))
        .args(["policy", "apply", long.to_str().unwrap()])
        .current_dir(world.project())
        .env("HOME", world.home())
        .env("FERRO_HOME", world.home())
        .env("FERRO_HOMEBREW", "0")
        .output()
        .unwrap();
    let said = text(&output.stderr);
    assert!(
        !output.status.success() && said.contains("cannot write"),
        "{said}"
    );
    assert_eq!(std::fs::read_to_string(world.policy()).unwrap(), rules);
    let beside = std::fs::read_dir(world.home()).unwrap().flatten();
    let mut beside = beside.map(|entry| entry.file_name().to_string_lossy().into_owned());
    assert!(!beside.any(|name| name.ends_with(".tmp")));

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

// ----- What asks the policy ------------------------------------------------------------------

/// What a command does with a policy.
enum Asks {
    /// These, run where the policy refuses all, are refused: in the directory `project` of
    /// [`World::whole`]. `DIR` is the directory of the world.
    Refused(&'static [&'static str]),
    /// These do what else they do, say what the policy keeps back, and succeed.
    Said(&'static [&'static str]),
    /// So are these changes, asked of `ferro session` and agreed to.
    Asked(&'static [&'static str]),
    /// It installs and starts nothing.
    Nothing,
    /// It could seem to, and why the policy is not asked, or is and cannot be seen here.
    Not(&'static str),
}
use Asks::{Asked, Not, Nothing, Refused, Said};

/// Every command of FERRO. A new one does not pass the test until it is here: does it install,
/// put back, switch or start something? Then it must ask the policy, and is run here.
const COMMANDS: &[(&str, Asks)] = &[
    (
        "install",
        Refused(&[
            "install new",
            "install new --dry-run",
            "install new@1.0.0 --side-by-side",
            "install --force tool",
            "install DIR/file.toml",
            "install built --yes",
            // What the directory asks for.
            "install",
            "install homebrew/brewed",
            "install homebrew/cask/font-test",
            "install new homebrew/brewed",
            "install homebrew/last --last-intel --yes",
        ]),
    ),
    (
        "use",
        Refused(&["use new", "use --global new", "use --global tool@2.0.0"]),
    ),
    ("unuse", Nothing),
    ("current", Nothing),
    ("which", Nothing),
    ("exec", Refused(&["exec new -- new", "exec -- new"])),
    ("activate", Nothing),
    ("uninstall", Nothing),
    ("list", Nothing),
    ("info", Nothing),
    ("search", Nothing),
    ("outdated", Nothing),
    ("upgrade", Said(&["upgrade"])),
    (
        "upgrade",
        Refused(&["upgrade old", "upgrade homebrew/wget"]),
    ),
    (
        "brew bundle install",
        Refused(&["brew bundle install --file DIR/Brewfile"]),
    ),
    (
        "brew bundle upgrade",
        Refused(&["brew bundle upgrade --file DIR/Brewfile"]),
    ),
    ("brew bundle cleanup", Nothing),
    ("brew bundle add", Nothing),
    ("brew bundle remove", Nothing),
    ("brew bundle edit", Nothing),
    ("brew bundle exec", Nothing),
    ("brew bundle sh", Nothing),
    ("brew bundle env", Nothing),
    ("brew bundle check", Nothing),
    ("brew bundle dump", Nothing),
    ("brew bundle list", Nothing),
    ("brew status", Nothing),
    (
        "brew install",
        Refused(&[
            "brew install brewed",
            "brew install --cask font-test",
            "brew install last --last-intel --yes",
        ]),
    ),
    (
        "brew reinstall",
        Refused(&["brew reinstall wget", "brew reinstall wget --last-intel"]),
    ),
    ("brew uninstall", Nothing),
    ("brew upgrade", Said(&["brew upgrade"])),
    ("brew migrate", Said(&["brew upgrade"])),
    ("brew update", Nothing),
    ("brew list", Nothing),
    ("brew leaves", Nothing),
    ("brew info", Nothing),
    ("brew desc", Nothing),
    ("brew home", Nothing),
    ("brew source", Nothing),
    ("brew docs", Nothing),
    ("brew options", Nothing),
    ("brew command", Nothing),
    ("brew search", Nothing),
    ("brew outdated", Nothing),
    ("brew deps", Nothing),
    (
        "brew fetch",
        Refused(&["brew fetch brewed", "brew fetch --cask font-test"]),
    ),
    ("brew verify", Refused(&["brew verify brewed"])),
    ("brew formulae", Nothing),
    ("brew casks", Nothing),
    ("brew which-formula", Nothing),
    ("brew commands", Nothing),
    ("brew alias", Nothing),
    ("brew unalias", Nothing),
    ("brew own", Nothing),
    ("brew command-not-found-init", Nothing),
    ("brew tab", Nothing),
    ("brew pyenv-sync", Nothing),
    ("brew nodenv-sync", Nothing),
    ("brew rbenv-sync", Nothing),
    (
        "brew exec",
        Not("its packages are installed by `brew install`"),
    ),
    ("brew not-here", Nothing),
    ("brew missing", Nothing),
    ("brew linkage", Nothing),
    ("brew uses", Nothing),
    ("brew autoremove", Nothing),
    ("brew cleanup", Nothing),
    ("brew switch", Refused(&["brew switch wget 1.0"])),
    ("brew pin", Nothing),
    ("brew unpin", Nothing),
    ("brew link", Not("what is installed already")),
    ("brew unlink", Nothing),
    ("brew postinstall", Not("what is installed already")),
    ("brew services list", Nothing),
    ("brew services info", Nothing),
    ("brew services run", Refused(&["brew services run wget"])),
    ("brew services kill", Nothing),
    ("brew services cleanup", Nothing),
    (
        "brew services start",
        Refused(&["brew services start wget"]),
    ),
    ("brew services stop", Nothing),
    (
        "brew services restart",
        Refused(&["brew services restart wget"]),
    ),
    ("brew prefix", Nothing),
    ("brew cellar", Nothing),
    ("brew caskroom", Nothing),
    ("brew cache", Nothing),
    ("brew analytics", Nothing),
    ("brew repository", Nothing),
    ("brew version", Nothing),
    ("brew untap", Nothing),
    ("brew tap", Nothing),
    ("brew tap-info", Nothing),
    ("brew trust", Nothing),
    ("brew untrust", Nothing),
    ("brew shellenv", Nothing),
    (
        "brew setup",
        Not("its packages are installed again by `brew install`; it writes outside of the test"),
    ),
    ("brew retire", Nothing),
    ("brew restore", Not("it is Homebrew that is put back")),
    ("pin", Nothing),
    ("unpin", Nothing),
    ("pins", Nothing),
    ("autoremove", Nothing),
    ("cleanup", Nothing),
    ("cache info", Nothing),
    ("cache list", Nothing),
    ("cache clean", Nothing),
    ("cache clear", Nothing),
    ("update", Not("a registry that is here already")),
    ("bundle export", Nothing),
    (
        "bundle import",
        Refused(&[
            "bundle import DIR/before.toml",
            "bundle import DIR/before.toml --dry-run",
            "bundle import DIR/taps.toml",
            "bundle import DIR/taps.toml --dry-run",
        ]),
    ),
    ("bundle diff", Nothing),
    ("bundle pack", Nothing),
    ("bundle sync", Refused(&["bundle sync DIR/before.toml"])),
    ("mirror create", Nothing),
    ("mirror update", Nothing),
    ("mirror show", Nothing),
    ("mirror verify", Nothing),
    ("versions", Nothing),
    ("switch", Refused(&["switch tool 2.0.0", "switch wget 1.0"])),
    ("profile list", Nothing),
    ("profile create", Nothing),
    ("profile switch", Nothing),
    ("profile current", Nothing),
    ("profile delete", Nothing),
    ("profile save", Nothing),
    ("profile use", Refused(&["profile use before"])),
    ("profile diff", Nothing),
    ("profile show", Nothing),
    ("profile remove", Nothing),
    ("services list", Nothing),
    ("services info", Nothing),
    (
        "services start",
        Refused(&["services start daemon", "services start wget"]),
    ),
    ("services stop", Nothing),
    (
        "services restart",
        Refused(&["services restart daemon", "services restart wget"]),
    ),
    (
        "formula check",
        Not("a formula is tried in a home made for it, which goes afterwards"),
    ),
    ("formula new", Nothing),
    ("formula digest", Nothing),
    ("formula binaries", Nothing),
    ("formula bump", Nothing),
    ("key generate", Nothing),
    ("key public", Nothing),
    ("tap list", Nothing),
    ("tap add", Refused(&["tap add other DIR/other"])),
    ("tap verify", Nothing),
    ("tap policy", Nothing),
    ("tap key", Nothing),
    ("tap sign", Nothing),
    ("tap withdraw", Nothing),
    ("tap delegate", Nothing),
    ("tap rotate", Nothing),
    ("tap remove", Nothing),
    ("tap info", Nothing),
    ("tap update", Not("a registry that is here already")),
    (
        "rollback",
        Refused(&["rollback", "rollback gone", "rollback --all"]),
    ),
    ("verify", Nothing),
    ("reproduce", Refused(&["reproduce built --yes"])),
    ("quarantine inspect", Nothing),
    (
        "quarantine restore",
        Not("what is installed already gets its commands back"),
    ),
    ("quarantine list", Nothing),
    ("policy show", Nothing),
    ("policy test", Nothing),
    ("policy apply", Nothing),
    ("policy clear", Nothing),
    ("policy follow", Nothing),
    ("policy unfollow", Nothing),
    ("snapshot create", Nothing),
    ("snapshot list", Nothing),
    ("snapshot show", Nothing),
    (
        "snapshot restore",
        Refused(&[
            "snapshot restore before",
            "snapshot restore --file DIR/before.toml",
        ]),
    ),
    ("snapshot export", Nothing),
    ("snapshot remove", Nothing),
    ("clean", Nothing),
    ("history", Nothing),
    ("doctor", Refused(&["doctor --fix --yes"])),
    ("why", Nothing),
    ("graph", Nothing),
    ("audit", Nothing),
    ("sbom", Nothing),
    ("watch", Nothing),
    ("env show", Nothing),
    ("env export", Nothing),
    ("env diff", Nothing),
    ("conflict", Nothing),
    ("config list", Nothing),
    ("config get", Nothing),
    ("config set", Nothing),
    ("config reset", Nothing),
    ("config path", Nothing),
    (
        "ui",
        Not("it asks for the plans of `install`, `upgrade` and `services`"),
    ),
    (
        "session",
        Asked(&[
            r#"{"install": {"name": "new", "source": "ferro", "kind": "package"}}"#,
            r#"{"install": {"name": "built", "source": "ferro", "kind": "package"}}"#,
            r#"{"install": {"name": "brewed", "source": "homebrew", "kind": "package"}}"#,
            r#"{"install": {"name": "font-test", "source": "homebrew", "kind": "application"}}"#,
            r#"{"upgrade": {"name": "old", "source": "ferro", "kind": "package"}}"#,
            r#"{"upgrade": {"name": "wget", "source": "homebrew", "kind": "package"}}"#,
            r#""upgrade_all""#,
            r#"{"start": {"name": "daemon", "source": "ferro", "kind": "package"}}"#,
            r#"{"start": {"name": "wget", "source": "homebrew", "kind": "package"}}"#,
        ]),
    ),
    ("self update", Not("FERRO itself, which no rule is about")),
    (
        "desktop",
        Not("FERRO itself, which no rule is about: its window asks `ferro session`"),
    ),
    ("version", Nothing),
    ("completions", Nothing),
];

/// Those that no help lists, and that are in the table all the same.
const HIDDEN: [&str; 3] = ["session", "brew own", "brew not-here"];

/// The commands that `ferro <of> --help` lists, those of each in turn.
fn commands(world: &World, of: &str) -> Vec<String> {
    let mut args: Vec<&str> = of.split_whitespace().collect();
    args.push("--help");
    let help = world.ok(&args);
    let lines = help.lines().skip_while(|line| *line != "Commands:").skip(1);
    // The rest of a long description is further to the right.
    let names = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.strip_prefix("  "))
        .filter(|line| !line.starts_with(' '))
        .filter_map(|line| line.split_whitespace().next());
    let mut all = Vec::new();
    for name in names.filter(|name| *name != "help") {
        let whole = format!("{of} {name}").trim().to_owned();
        match commands(world, &whole) {
            inside if inside.is_empty() => all.push(whole),
            inside => all.extend(inside),
        }
    }
    all
}

/// Every file and link under `directory`, but for what a refusal may write: the logs, the
/// locks, what is downloaded, and the database, which `ferro list` and `ferro history` tell.
fn tree(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if ["logs", "cache", "tmp", "state", "lock"]
            .iter()
            .any(|n| name == *n)
        {
            continue;
        }
        if entry.file_type().unwrap().is_dir() {
            tree(&path, found);
        } else {
            let target = std::fs::read_link(&path).unwrap_or_default();
            found.push(path.join(target));
        }
    }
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
    fn whole_command(&self, args: &[&str]) -> Command {
        let bin = self.dir.path().join("bin");
        let path = std::env::var("PATH").unwrap_or_default();
        let mut command = self.command(args);
        command
            .env_remove("FERRO_HOMEBREW")
            .env("PATH", format!("{}:{path}", bin.display()));
        command
    }

    fn whole_ferro(&self, args: &[&str]) -> Output {
        self.output(&mut self.whole_command(args))
    }

    /// Has `ferro session` do this change; returns whether it did something of it, and all it
    /// told.
    fn whole_session(&self, want: &str) -> (bool, String) {
        let mut command = self.whole_command(&["session"]);
        let command = command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut session = command.spawn().unwrap();
        let mut asks = session.stdin.take().unwrap();
        let told = BufReader::new(session.stdout.take().unwrap());
        let mut told = told.lines().map(Result::unwrap);
        if self.has_machine {
            told.find(|line| line == BEGINS).unwrap();
        }
        writeln!(asks, "{{\"plan\": {want}}}").unwrap();
        let mut said = String::new();
        let did = loop {
            let line = told.next().unwrap();
            said.push_str(&line);
            let tell: Value = serde_json::from_str(&line).unwrap();
            let some = |list: &Value| !list.as_array().unwrap().is_empty();
            if let Some(plan) = tell.get("plan") {
                if !some(&plan["card"]["changes"]) {
                    break false;
                }
                let go = json!({ "go": { "plan": plan["number"] } });
                writeln!(asks, "{go}").unwrap();
            } else if let Some(end) = tell.get("end") {
                break some(&end["done"]);
            } else if tell.get("trouble").is_some() {
                break false;
            }
        };
        drop(asks);
        assert!(session.wait().unwrap().success(), "{said}");
        (did, said)
    }

    fn whole_ok(&self, args: &[&str]) -> String {
        let output = self.whole_ferro(args);
        let (printed, said) = (text(&output.stdout), text(&output.stderr));
        assert!(output.status.success(), "{args:?}: {printed}\n{said}");
        format!("{printed}{said}")
    }

    /// One of each: what each command of [`COMMANDS`] would install, put back or start.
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

        // The managers of services, systemd's and launchd's: one runs once it was started,
        // until it is stopped. Where `bare` is, systemd gives them no namespace.
        let bin = world.dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let systemd = r#"#!/bin/sh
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
        let launchd = r#"#!/bin/sh
at="$(dirname "$0")"
case "$1 $2" in
  "bootstrap "*) : > "$at/on-$(basename "$3" .plist)" ;;
  "bootout "*) rm "$at/on-${2##*/}" ;;
  "print gui/"*/*) [ -e "$at/on-${2##*/}" ] && echo "	state = running" ;;
esac
"#;
        for (name, script) in [("systemctl", systemd), ("launchctl", launchd)] {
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
        // This machine is an Intel Mac too, and `last` one of those compiled for them.
        let mut last = formula("last", "1.0");
        last.last = Some("2026-08-27".into());
        let last = Catalog {
            formulas: vec![last],
            ..Catalog::default()
        };
        let store = Store::new(&world.home().join("homebrew"), &tag);
        Index::write(&store.last_file(), &last, &tag).unwrap();
        std::fs::write(file.with_extension("etag"), "").unwrap();
        world
    }

    /// All that is installed, running or added.
    fn state(&self) -> (Vec<PathBuf>, String, String) {
        let mut files = Vec::new();
        tree(self.dir.path(), &mut files);
        files.sort();
        let kept = self.ok(&["versions", "tool"]);
        (files, self.ok(&["list", "--versions"]), kept)
    }
}

#[test]
fn every_command_that_installs_or_starts_something_asks_the_policy() {
    let mut world = World::whole();
    let known: Vec<&str> = COMMANDS.iter().map(|(name, _)| *name).collect();
    let mut all = commands(&world, "");
    // The one that the shell runs at each prompt is not told of here.
    let hidden = include_str!("../src/args.rs")
        .matches("hide = true")
        .count();
    assert_eq!(hidden, HIDDEN.len() + 1, "is one of them not in the table?");
    for name in HIDDEN {
        assert!(!all.iter().any(|n| n == name), "`{name}` is not hidden");
        let words = name.split(' ').chain(["--help"]);
        world.ok(&words.collect::<Vec<_>>());
        all.push(name.to_owned());
    }
    for name in &all {
        assert!(known.contains(&&**name), "`{name}` is not in the table");
    }
    for name in &known {
        assert!(all.iter().any(|n| n == name), "`{name}` does not exist");
    }

    // Without any policy either, a session installs no file: there is nothing to ask one about.
    let file = format!("{}/file.toml", world.dir.path().display());
    let want = json!({ "install": { "name": file, "source": "ferro", "kind": "package" } });
    let before = world.state();
    let (did, said) = world.whole_session(&want.to_string());
    assert!(!did && said.contains("is a file"), "{said}");
    assert_eq!(world.state(), before);

    let refusing = "[packages]\ndeny = [\"*\"]\n[registries]\ndeny = [\"other\"]\n\
                    [services]\nallow = false\n";
    // One that nobody can read refuses as much, and so does that of the machine: read, never
    // read, and once it cannot be read any more. So does the one that is followed.
    world.give_machine();
    let (own, machine) = (world.policy(), world.machine());
    let followed = world.followed();
    std::fs::create_dir_all(followed.parent().unwrap()).unwrap();
    let key = world.dir.path().join("company.key");
    let carried = json!({
        "schema": 1, "name": "company", "source": "https://acme.example/registry.git",
        "keys": ferro_core::generate_key(&key).unwrap().to_string(), "version": 12,
        "signed_at": "2026-12-24", "expires": "2027-03-24", "looked_at": 1, "policy": refusing,
    });
    let carried = carried.to_string();
    for (file, policy, knows) in [
        (&own, refusing, true),
        (&own, "[future]\n", false),
        (&followed, &*carried, true),
        (&followed, "[future]\n", false),
        (&machine, "[future]\n", false),
        (&machine, refusing, true),
        (&machine, "[future]\n", true),
    ] {
        for file in [&own, &followed] {
            let _ = std::fs::remove_file(file);
        }
        std::fs::write(file, policy).unwrap();
        // Its first command keeps a copy of that of the machine.
        world.ok(&["list"]);
        let mut before = world.state();
        let named = match *file == followed && knows {
            true => "the policy of company".to_owned(),
            false => file.display().to_string(),
        };
        let mut wrong = Vec::new();
        for (name, asks) in COMMANDS {
            let (lines, refused) = match asks {
                Refused(lines) | Asked(lines) => (*lines, true),
                // Nothing at all is upgraded when the policy cannot be read.
                Said(lines) => (*lines, !knows),
                Nothing => continue,
                Not(why) => {
                    assert!(!why.is_empty(), "{name}");
                    continue;
                }
            };
            for line in lines {
                let line = line.replace("DIR", &world.dir.path().display().to_string());
                let (did, said) = if let Asked(_) = asks {
                    world.whole_session(&line)
                } else {
                    let args: Vec<&str> = line.split_whitespace().collect();
                    let output = world.whole_ferro(&args);
                    let said = format!("{}{}", text(&output.stdout), text(&output.stderr));
                    (output.status.success(), said)
                };
                if did == refused || !said.contains(&named) {
                    wrong.push(format!("`{line}`: {said}"));
                }
                let after = world.state();
                if after != before {
                    let new = after.0.iter().filter(|file| !before.0.contains(file));
                    let new: Vec<_> = new.collect();
                    let (list, kept) = (&after.1, &after.2);
                    wrong.push(format!("`{line}` changed something: {new:?}\n{list}{kept}"));
                    before = after;
                }
            }
        }
        assert!(wrong.is_empty(), "{policy}\n{}", wrong.join("\n"));
    }
}

#[test]
fn a_service_that_runs_already_goes_on_and_is_reported() {
    let world = World::whole();
    let runs = |unit: &str| {
        let on = format!("on-{unit}");
        world.dir.path().join("bin").join(on).exists()
    };
    let daemon = match cfg!(target_os = "macos") {
        true => "ferro.daemon",
        false => "ferro-daemon.service",
    };
    world.whole_ok(&["services", "start", "daemon"]);
    assert!(runs(daemon));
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
    assert!(runs(daemon));
    world.whole_ok(&["install", "daemon@1.0.0", "--side-by-side"]);
    reported(&world.whole_ok(&["switch", "daemon", "1.0.0"]), "daemon");
    assert!(runs(daemon));
    // As said. It is not to start again.
    world.whole_ok(&["services", "stop", "daemon"]);
    assert!(!runs(daemon));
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

#[test]
fn a_check_says_all_that_breaks_the_policy() {
    let world = World::whole();
    let file = world.dir.path().join("team.toml");
    let named = file.to_str().unwrap();
    let report = |args: &[&str], code: i32| -> Value {
        let output = world.whole_ferro(&[args, &["--json"]].concat());
        assert_eq!(output.status.code(), Some(code), "{args:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let found = |report: &Value| -> Vec<String> {
        let all = report["violations"].as_array().unwrap().iter();
        let told = |v: &Value| {
            let of = |key: &str| v[key].as_str().unwrap().to_owned();
            format!("{} {} {}", of("registry"), of("package"), of("version"))
        };
        all.map(told).collect()
    };

    // A package of Homebrew, which another program installed, and its version before.
    world.write("team.toml", "[packages]\ndeny = [\"wget\"]\n");
    let wget = ["homebrew wget 2.0", "homebrew wget 1.0"];
    let test = report(&["policy", "test", "--file", named], 1);
    assert_eq!(found(&test), wget);
    assert_eq!(test["valid"], true);
    assert_eq!(test["not_judged"], json!([]));
    assert_eq!(test["policies"], json!([{ "from": named }]));
    assert_eq!(test["ferro"], env!("CARGO_PKG_VERSION"));
    let refused = world.whole_ferro(&["policy", "apply", named]);
    let said = text(&refused.stderr);
    assert!(said.contains("1 installed package(s) break it"), "{said}");
    assert!(!world.policy().exists());
    let said = world.whole_ok(&["policy", "apply", named, "--force"]);
    assert!(
        said.contains("\n  wget 2.0: wget is denied by the policy"),
        "{said}"
    );

    let in_force = report(&["policy", "test"], 1);
    assert_eq!(found(&in_force), wget);
    let from = world.policy().display().to_string();
    assert_eq!(in_force["policies"], json!([{ "from": from }]));
    // `audit` is about FERRO's packages: it ends with the others.
    let said = text(&world.whole_ferro(&["audit"]).stdout);
    let end = "Of Homebrew's packages, not audited here, these break the policy:\n  wget 2.0: ";
    assert!(said.contains(end), "{said}");
    assert!(!text(&world.whole_ferro(&["audit", "tool"]).stdout).contains("Homebrew's"));
    let doctor = text(&world.whole_ferro(&["doctor"]).stdout);
    assert!(
        doctor.contains("what is installed breaks it: wget ("),
        "{doctor}"
    );
    // Without a policy, nothing is asked.
    world.whole_ok(&["policy", "clear"]);
    let none = report(&["policy", "test"], 0);
    assert_eq!((found(&none).len(), &none["policies"]), (0, &json!([])));

    // The services that were started.
    world.write("team.toml", "[services]\nallow = false\n");
    assert!(found(&report(&["policy", "test", "--file", named], 0)).is_empty());
    world.whole_ok(&["services", "start", "daemon"]);
    let mut started = vec!["test daemon 1.0.0"];
    if cfg!(target_os = "linux") && !ferro_core::homebrew::runtime::missing_runtime().any() {
        world.whole_ok(&["services", "start", "wget"]);
        started.push("homebrew wget 2.0");
    }
    let test = report(&["policy", "test", "--file", named], 1);
    assert_eq!(found(&test), started);
    let reason = test["violations"][0]["reason"].as_str().unwrap();
    let expected = "does not allow services. `ferro services stop daemon` stops it";
    assert!(reason.contains(expected), "{reason}");
}

#[test]
fn a_dependency_does_not_become_one_asked_for_against_the_list() {
    let world = World::new();
    let registries = world.home().join("registries");
    let publish = |name: &str, version: &str, needs: &[&str]| {
        publish_tool(&world.server, &registries, "test", name, version, needs);
    };
    publish("lib9", "1.0.0", &[]);
    publish("lib9", "2.0.0", &[]);
    publish("app", "1.0.0", &["lib9"]);
    world.ok(&["install", "app"]);
    world.ok(&["install", "lib9@1.0.0", "--side-by-side"]);
    let rules = "[packages]\nallow = [\"app\"]\nallow_needed = true\n";
    std::fs::write(world.policy(), rules).unwrap();
    let expected = "it is here because others need it, and it is not in `packages.allow`";
    for args in [
        &["install", "lib9"][..],
        &["use", "--global", "lib9"],
        &["use", "--global", "lib9@1.0.0"],
    ] {
        let said = world.fails(args);
        assert!(said.contains(expected), "{args:?}: {said}");
        let list = world.ok(&["list", "--versions"]);
        assert!(list.trim_end().ends_with(" 2.0.0"), "{args:?}: {list}");
    }
    // The version kept beside is one that somebody asked for; what `app` needs is not.
    let output = world.ferro(&["policy", "test"]);
    let said = text(&output.stdout);
    assert_eq!(output.status.code(), Some(1));
    let one = "1 installed package(s) break it:\n  lib9 1.0.0: kept beside ";
    assert!(said.contains(one), "{said}");
}

// ----- The policy of the machine --------------------------------------------------------------

#[test]
fn the_policy_of_the_machine_is_shown_and_stays() {
    let mut world = World::new();
    world.publish("tool", "1.0.0");
    world.publish("other", "1.0.0");
    world.ok(&["install", "tool"]);
    world.give_machine();
    let (own, machine) = (world.policy(), world.machine());
    let [own, machine] = [&own, &machine].map(|file| file.display().to_string());
    let rules = world.dir.path().join("rules.toml");
    let rules = rules.to_str().unwrap();
    std::fs::write(rules, "[packages]\nallow = [\"tool\"]\n").unwrap();

    // Without one, nothing is said of it.
    let applied = world.json(&["policy", "apply", rules]);
    assert_eq!(applied["machine"], Value::Null);
    assert!(
        world
            .ok(&["policy", "clear"])
            .contains("removed: the default rules apply")
    );
    assert_eq!(world.json(&["policy", "show"])["machine"], Value::Null);
    assert!(
        world
            .ok(&["policy", "show"])
            .contains("No policy: the default rules apply")
    );

    let text = "# why\ncontact = \"it@acme.example\"\n[packages]\ndeny = [\"other\"]\n";
    std::fs::write(world.machine(), text).unwrap();
    let refused = |world: &World| {
        let said = world.fails(&["install", "other"]);
        let expected =
            format!("other is denied by the policy {machine} (`other`). Ask it@acme.example");
        assert!(said.contains(&expected), "{said}");
    };
    refused(&world);
    let shown = world.ok(&["policy", "show"]);
    for expected in [
        &format!("# {machine}, of this machine: it holds for every account"),
        "contact = \"it@acme.example\"",
        &format!("No other policy in this environment ({own} would hold it"),
    ] {
        assert!(shown.contains(expected), "{shown}");
    }

    // Neither command touches it, and each says so.
    let said = world.ok(&["policy", "apply", rules]);
    let holds = format!("The policy of this machine, {machine}, holds too");
    assert!(said.contains(&holds), "{said}");
    refused(&world);
    let shown = world.ok(&["policy", "show"]);
    let first = shown.find(&format!("# {machine}")).unwrap();
    assert!(first < shown.find(&format!("# {own}")).unwrap(), "{shown}");
    let shown = world.json(&["policy", "show"]);
    assert_eq!(shown["file"], own.as_str());
    assert_eq!(shown["policy"]["packages"]["allow"], json!(["tool"]));
    assert_eq!(shown["machine"]["file"], machine.as_str());
    assert_eq!(shown["machine"]["policy"]["contact"], "it@acme.example");
    assert_eq!(shown["machine"]["problem"], Value::Null);
    let test = world.json(&["policy", "test"]);
    assert_eq!(
        test["policies"],
        json!([{ "from": machine }, { "from": own }])
    );
    let said = world.ok(&["policy", "test"]);
    assert!(
        said.contains("every installed package follows them"),
        "{said}"
    );
    let said = world.ok(&["policy", "clear"]);
    let stays = format!("The policy of this machine, {machine}, stays");
    assert!(
        said.contains(&stays) && !said.contains("default rules"),
        "{said}"
    );
    assert_eq!(
        world.json(&["policy", "clear"])["machine"],
        machine.as_str()
    );
    assert_eq!(std::fs::read_to_string(world.machine()).unwrap(), text);
    refused(&world);

    // The report says which of them refuses.
    std::fs::write(world.machine(), "[packages]\ndeny = [\"tool\"]\n").unwrap();
    let output = world.ferro(&["policy", "test", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let test: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(test["violations"][0]["policy"], machine.as_str());
    // Two lists with nothing in common are told of.
    std::fs::write(world.machine(), "[packages]\nallow = [\"other\"]\n").unwrap();
    let output = world.ferro(&["policy", "apply", rules]);
    let said = text_of(&output);
    assert!(said.contains("nothing passes both"), "{said}");
    assert!(text_of(&world.ferro(&["policy", "show"])).contains("nothing passes both"));
}

fn text_of(output: &Output) -> String {
    format!("{}{}", text(&output.stdout), text(&output.stderr))
}

/// Those who cannot read it may be other than root: this one only stands where the test is run
/// by root, who can make a file for itself alone.
#[test]
fn a_policy_of_the_machine_that_cannot_be_read_is_said_loudly() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
    use std::os::unix::process::CommandExt;
    let mut world = World::new();
    world.publish("tool", "1.0.0");
    world.publish("other", "1.0.0");
    world.give_machine();
    let machine = world.machine().display().to_string();
    std::fs::write(world.machine(), "[packages]\ndeny = [\"tool\"]\n").unwrap();
    assert!(!text_of(&world.ferro(&["list"])).contains(&machine));
    std::fs::write(world.machine(), "[future]\n").unwrap();
    // At each command, whatever it does, and the rules of before hold.
    let warned = format!("the policy of this machine, {machine}, cannot be used: line 1: ");
    for args in [&["list"][..], &["policy", "show"], &["install", "other"]] {
        let output = world.ferro(args);
        let said = text(&output.stderr);
        assert!(output.status.success(), "{args:?}: {said}");
        for expected in [&*warned, "`ferro self update`", "ask the administrator"] {
            assert!(said.contains(expected), "{args:?}: {said}");
        }
    }
    let said = world.fails(&["install", "tool"]);
    assert!(said.contains("tool is denied by the policy"), "{said}");
    let shown = world.json(&["policy", "show"]);
    let problem = shown["machine"]["problem"].as_str().unwrap();
    assert!(problem.contains("unknown field `future`"), "{problem}");
    let test = world.json(&["policy", "test"]);
    assert_eq!(test["policies"][0]["problem"], problem);

    // Where it was never read, nothing is installed, and the commands of the environment say
    // that they do not change it.
    std::fs::remove_dir_all(world.home().join("policy")).unwrap();
    let said = world.fails(&["install", "other", "--force"]);
    assert!(
        said.contains("none that could be read is kept here"),
        "{said}"
    );
    world.ok(&["exec", "other", "--", "other"]);
    let rules = world.dir.path().join("rules.toml");
    std::fs::write(&rules, "# all\n").unwrap();
    for args in [
        &["policy", "apply", rules.to_str().unwrap()][..],
        &["policy", "clear"],
    ] {
        let output = world.ferro(args);
        assert!(output.status.success(), "{args:?}");
        let said = text(&output.stderr);
        assert!(
            said.contains("none that could be read is kept here"),
            "{said}"
        );
    }
    world.fails(&["install", "tool"]);

    // For root alone.
    if !std::fs::metadata("/proc/self").is_ok_and(|meta| meta.uid() == 0) {
        return;
    }
    std::fs::write(world.machine(), "# all is allowed\n").unwrap();
    std::fs::set_permissions(world.machine(), PermissionsExt::from_mode(0o600)).unwrap();
    let copy = world.dir.path().join("to-run");
    std::fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
    let home = world.dir.path().join("another");
    std::fs::create_dir(&home).unwrap();
    chown(&home, Some(52_001), Some(53_000)).unwrap();
    let made = world.command(&["install", "tool"]);
    let mut command = Command::new(&copy);
    command.args(made.get_args()).current_dir(&home);
    for (name, value) in made.get_envs() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    command.env("FERRO_HOME", &home).env("HOME", &home);
    let output = ferro_testkit::output_of(command.uid(52_001).gid(53_000));
    let said = text(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{said}");
    let expected = format!("the policy {machine} cannot be used: it cannot be read (Permission");
    assert!(said.contains(&expected), "{said}");
}

/// The program as it is published, in a system whose `/etc` is that of the test: it reads
/// `/etc/ferro/policy.toml`, and nothing that a user can set leads it elsewhere.
#[test]
#[cfg(target_os = "linux")]
fn the_program_reads_the_policy_in_etc() {
    let world = World::new();
    let formula = world.publish("tool", "1.0.0");
    let etc = world.dir.path().join("system");
    std::fs::create_dir_all(etc.join("ferro")).unwrap();
    // The `/etc` of this machine is hidden, never changed.
    let run = |args: &[&str], more: &[(&str, &str)]| {
        let made = world.command(args);
        let mut command = Command::new("bwrap");
        command
            .args(["--die-with-parent", "--bind", "/", "/", "--dev", "/dev"])
            .arg("--bind")
            .args([etc.as_path(), Path::new("/etc")]);
        // The certificates of this system: no download starts without them.
        for place in ["/etc/ssl", "/etc/pki", "/etc/ca-certificates"] {
            command.args(["--ro-bind-try", place, place]);
        }
        command
            .arg(made.get_program())
            .args(args)
            .current_dir(world.project());
        for (name, value) in made.get_envs() {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        command.envs(more.iter().copied()).output()
    };
    // A system that cannot hide it: the other tests give the file to the library.
    if !run(&["version"], &[]).is_ok_and(|output| output.status.success()) {
        eprintln!("not checked: bubblewrap does not work here");
        return;
    }
    let file = etc.join("ferro/policy.toml");
    std::fs::write(&file, "[packages]\ndeny = [\"tool\"]\n").unwrap();
    let elsewhere = world.dir.path().join("elsewhere");
    let elsewhere = elsewhere.to_str().unwrap();
    for more in [
        &[][..],
        &[("FERRO_PROFILE", "default")],
        &[
            ("FERRO_TEST_MACHINE", "/nowhere"),
            ("FERRO_MACHINE_POLICY", "/nowhere"),
            ("FERRO_POLICY", "/nowhere"),
            ("XDG_CONFIG_HOME", elsewhere),
            ("HOME", elsewhere),
        ],
    ] {
        let output = run(&["install", "tool"], more).unwrap();
        let said = text(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{more:?}: {said}");
        let expected = "tool is denied by the policy /etc/ferro/policy.toml (`tool`)";
        assert!(said.contains(expected), "{more:?}: {said}");
    }
    // Another home, which has the registry by itself.
    let formula = formula.to_str().unwrap();
    let output = run(&["install", formula], &[("FERRO_HOME", elsewhere)]).unwrap();
    let said = text(&output.stderr);
    assert!(said.contains("the policy /etc/ferro/policy.toml"), "{said}");
    std::fs::remove_file(&file).unwrap();
    let output = run(&["install", "tool"], &[]).unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
}

// ----- The policy that is followed ------------------------------------------------------------

/// The registry of a company, with its policy: a directory of this machine, and its key.
struct Company {
    directory: PathBuf,
    key: PathBuf,
}

impl Company {
    fn new(world: &World, rules: &str) -> Company {
        let company = Company {
            directory: world.dir.path().join("company"),
            key: world.dir.path().join("company.key"),
        };
        std::fs::create_dir_all(company.directory.join("formulas")).unwrap();
        ferro_core::generate_key(&company.key).unwrap();
        company.sign(world, rules);
        let public = ferro_core::public_key(&company.key).unwrap().to_string();
        let directory = company.directory.to_str().unwrap();
        world.ok(&["tap", "add", "company", directory, "--key", &public]);
        company
    }

    fn sign(&self, world: &World, rules: &str) {
        std::fs::write(self.directory.join("formulas/RULES.policy"), rules).unwrap();
        let (directory, key) = (self.directory.to_str().unwrap(), self.key.to_str().unwrap());
        world.ok(&["tap", "sign", directory, "--key", key]);
    }
}

const NO_OTHER: &str = "# why\ncontact = \"it@acme.example\"\n[packages]\ndeny = [\"other\"]\n";

#[test]
fn a_policy_is_followed_once_it_is_shown_and_accepted() {
    let world = World::new();
    world.publish("tool", "1.0.0");
    world.publish("other", "1.0.0");
    world.ok(&["install", "other"]);
    let company = Company::new(&world, NO_OTHER);
    let added = world.ok(&["tap", "info", "company"]);
    assert!(added.contains("ferro policy follow company"), "{added}");
    assert_eq!(world.json(&["policy", "show"])["followed"], Value::Null);

    // Nobody to ask: it is shown, and nothing changes.
    let output = world.ferro(&["policy", "follow", "company"]);
    assert_eq!(output.status.code(), Some(1));
    let said = text_of(&output);
    let public = ferro_core::public_key(&company.key).unwrap().to_string();
    for expected in [
        &*public,
        company.directory.to_str().unwrap(),
        "version 1, signed on ",
        "contact = \"it@acme.example\"",
        "other 1.0.0: other is denied by the policy of company (`other`)",
        "Whoever owns these files can leave it",
        "`--yes` accepts",
    ] {
        assert!(said.contains(expected), "{expected}: {said}");
    }
    let output = world.ferro(&["policy", "follow", "company", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(!world.followed().exists());

    let told = world.json(&["policy", "follow", "company", "--yes"]);
    assert_eq!(told["followed"]["version"], 1);
    assert_eq!(told["followed"]["keys"], public.as_str());
    assert_eq!(told["violations"][0]["policy"], "company");
    assert_eq!(told["before"], Value::Null);
    let refused = world.fails(&["install", "other", "--force"]);
    let expected = "other is denied by the policy of company (`other`). Ask it@acme.example";
    assert!(refused.contains(expected), "{refused}");
    world.ok(&["install", "tool"]);
    // In a profile made afterwards too.
    world.ok(&["profile", "create", "work"]);
    let shown = world.json(&["--profile", "work", "policy", "show"]);
    assert_eq!(
        shown["followed"]["policy"]["packages"]["deny"],
        json!(["other"])
    );
    assert_eq!(shown["followed"]["name"], "company");
    assert_eq!(shown["exists"], false);

    // Again, for the same: what it takes the place of is shown.
    let again = world.ok(&["policy", "follow", "company", "--yes"]);
    assert!(
        again.contains("It takes the place of that of company"),
        "{again}"
    );
    assert!(again.contains("No rule changes."), "{again}");
}

#[test]
fn the_commands_of_the_environment_say_that_the_followed_policy_stays() {
    let world = World::new();
    Company::new(&world, NO_OTHER);
    world.ok(&["policy", "follow", "company", "--yes"]);
    let shown = world.ok(&["policy", "show"]);
    for expected in [
        "# company, version 1, signed on ",
        "looked at just now: it holds for every profile",
        "No other policy in this environment",
    ] {
        assert!(shown.contains(expected), "{shown}");
    }
    let rules = world.dir.path().join("rules.toml");
    std::fs::write(&rules, "[packages]\nallow = [\"tool\"]\n").unwrap();
    let rules = rules.to_str().unwrap();
    let holds = "The policy of company, followed by every profile, holds too";
    assert!(world.ok(&["policy", "apply", rules]).contains(holds));
    let applied = world.json(&["policy", "apply", rules]);
    assert_eq!(applied["followed"], "company");
    let test = world.json(&["policy", "test"]);
    let own = world.policy().display().to_string();
    assert_eq!(
        test["policies"],
        json!([{ "from": "company" }, { "from": own }])
    );
    let doctor = text_of(&world.ferro(&["doctor"]));
    assert!(doctor.contains("the policy of company and "), "{doctor}");
    let cleared = world.ok(&["policy", "clear"]);
    assert!(
        cleared.contains("stays: `ferro policy unfollow`"),
        "{cleared}"
    );
    assert_eq!(world.json(&["policy", "clear"])["followed"], "company");
    let removed = world.ok(&["tap", "remove", "company"]);
    assert!(
        removed.contains("Its policy is still followed"),
        "{removed}"
    );

    // It asks as well.
    world.fails(&["policy", "unfollow"]);
    assert!(world.followed().exists());
    let left = world.json(&["policy", "unfollow", "--yes"]);
    assert_eq!(left, json!({ "unfollowed": true, "name": "company" }));
    assert!(!world.followed().exists());
    let none = world.ok(&["policy", "unfollow"]);
    assert!(
        none.contains("No policy of a registry is followed."),
        "{none}"
    );
    let history = world.json(&["history"]);
    assert_eq!(history[0]["action"], "policy-unfollow");
    assert_eq!(history[0]["detail"], "company");
    assert!(world.fails(&["rollback"]).contains("nothing to roll back"));
}

#[test]
fn an_update_says_what_the_policy_became() {
    let world = World::new();
    world.publish("tool", "1.0.0");
    let company = Company::new(&world, NO_OTHER);
    world.ok(&["policy", "follow", "company", "--yes"]);
    company.sign(&world, "[packages]\ndeny = [\"other\", \"tool\"]\n");
    // From a profile that does not have this registry.
    world.ok(&["profile", "create", "work"]);
    let said = world.ok(&["--profile", "work", "update", "company"]);
    for expected in [
        "of company: version 2, ",
        "  + packages.deny: tool",
        "  - contact = ",
    ] {
        assert!(said.contains(expected), "{said}");
    }
    // Nothing of it is taken once its file is changed: exit code 1, and the reason.
    let file = company.directory.join("formulas/RULES.policy");
    std::fs::write(file, "# all is allowed\n").unwrap();
    let output = world.ferro(&["--profile", "work", "update", "company"]);
    assert_eq!(output.status.code(), Some(1));
    let said = text_of(&output);
    assert!(said.contains("was changed"), "{said}");
    assert!(
        said.contains("The one that is here stays: version 2"),
        "{said}"
    );
    // What failed is what is said last.
    let policy = "the policy of company could not be renewed (the one that is here stays)";
    assert!(said.contains(&format!("error: {policy}")), "{said}");
    let both = world.fails(&["update", "company"]);
    let registry = "error: 1 registry could not be refreshed (they keep their previous formulas)";
    assert!(both.contains(&format!("{registry}; {policy}")), "{both}");
    let output = world.ferro(&["--profile", "work", "update", "company", "--json"]);
    let told: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(told[0]["policy"]["version"], 2);
    assert!(told[0]["policy"]["error"].is_string(), "{told}");
    world.fails(&["install", "tool"]);
}

/// Its file, for all the accounts that use this home: whoever could read the rest of it could
/// not install anything otherwise.
#[test]
fn a_policy_that_is_followed_can_be_read_by_who_reads_the_rest() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |file: PathBuf| {
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        format!("{:o}", mode & 0o777)
    };
    for (umask, has_machine) in [("002", false), ("022", true), ("027", true), ("002", true)] {
        let mut world = World::new();
        let run = |world: &World, args: &[&str]| {
            let command = world.command(args);
            let mut with = Command::new("sh");
            with.args(["-c", "umask $0 && exec \"$@\"", umask])
                .arg(command.get_program())
                .args(command.get_args())
                .current_dir(command.get_current_dir().unwrap());
            for (name, value) in command.get_envs() {
                match value {
                    Some(value) => with.env(name, value),
                    None => with.env_remove(name),
                };
            }
            let output = world.output(&mut with);
            assert!(output.status.success(), "{}", text_of(&output));
        };
        run(&world, &["list"]);
        if has_machine {
            world.give_machine();
            std::fs::write(world.machine(), "# all is allowed\n").unwrap();
            run(&world, &["list"]);
            assert_eq!(mode(world.home().join("policy/machine.toml")), "600");
        }
        Company::new(&world, NO_OTHER);
        run(&world, &["policy", "follow", "company", "--yes"]);
        let rest = [
            world.home().join("db/ferro.sqlite"),
            world.home().join("db"),
        ];
        let its = [world.followed(), world.home().join("policy")];
        assert_eq!(its.map(mode), rest.map(mode), "{umask} {has_machine}");
    }
}

/// Nobody knows which registry it is of: the update says that it was not renewed all the same.
#[test]
fn an_update_fails_when_the_followed_policy_cannot_be_read() {
    let world = World::new();
    Company::new(&world, NO_OTHER);
    world.ok(&["policy", "follow", "company", "--yes"]);
    std::fs::write(world.followed(), "{").unwrap();
    for args in [
        &["update"][..],
        &["update", "company"],
        &["--quiet", "update"],
    ] {
        let said = world.fails(args);
        assert!(
            said.contains("the policy that is followed cannot be used"),
            "{said}"
        );
        assert!(!said.contains("could not be refreshed"), "{said}");
    }
    let said = text_of(&world.ferro(&["update"]));
    assert!(said.contains("✗ policy       the policy "), "{said}");
    assert!(!said.contains("The one that is here stays"), "{said}");
    let output = world.ferro(&["update", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let told: Value = serde_json::from_slice(&output.stdout).unwrap();
    let policies = told
        .as_array()
        .unwrap()
        .iter()
        .filter(|u| !u["policy"].is_null());
    let policies: Vec<_> = policies.collect();
    assert_eq!(policies.len(), 1, "{told}");
    assert_eq!(policies[0]["error"], Value::Null);
    assert_eq!(policies[0]["policy"]["version"], Value::Null);
    assert!(policies[0]["policy"]["error"].is_string(), "{told}");
}

/// FERRO's packages and Homebrew's have each their gate.
#[test]
fn what_is_said_of_the_policy_is_said_once_for_both_kinds_of_packages() {
    let world = World::whole();
    Company::new(&world, "# all is allowed\n");
    world.ok(&["policy", "follow", "company", "--yes"]);
    world.expire();
    let output = world.whole_ferro(&["install", "new", "homebrew/brewed"]);
    let said = text_of(&output);
    assert_eq!(said.matches("expired on 2026-01-31").count(), 1, "{said}");
    assert!(
        world.installed().contains(&"new 1.0.0".to_owned()),
        "{said}"
    );
    if !cfg!(target_os = "macos") && !ferro_core::homebrew::runtime::missing_runtime().any() {
        assert!(output.status.success(), "{said}");
        assert!(world.prefix().join("Cellar/brewed/1.0").is_dir(), "{said}");
    }
}

/// Said by what installs, once, and not by the others.
#[test]
fn a_policy_that_nobody_renews_is_told_of_at_each_installation() {
    let world = World::new();
    world.publish("tool", "1.0.0");
    world.publish("more", "1.0.0");
    Company::new(&world, NO_OTHER);
    world.ok(&["policy", "follow", "company", "--yes"]);
    world.expire();
    let output = world.ferro(&["install", "tool", "more"]);
    assert!(output.status.success());
    let said = text(&output.stderr);
    assert_eq!(said.matches("expired on 2026-01-31").count(), 1, "{said}");
    assert!(said.contains("Ask it@acme.example"), "{said}");
    let said = text(&world.ferro(&["list"]).stderr);
    assert!(!said.contains("expired"), "{said}");
    let shown = world.ok(&["policy", "show"]);
    assert!(shown.contains("it has expired, and still holds"), "{shown}");
}

/// `sudo ferro` uses the home of somebody else: what it wrote there, its owner could not
/// replace. Only root can be another account here.
#[test]
fn another_account_leaves_the_followed_policy_as_it_is() {
    use std::os::unix::fs::{MetadataExt, chown};
    if !std::fs::metadata("/proc/self").is_ok_and(|meta| meta.uid() == 0) {
        return;
    }
    let world = World::new();
    let company = Company::new(&world, NO_OTHER);
    chown(world.home(), Some(52_001), Some(53_000)).unwrap();
    let said = world.fails(&["policy", "follow", "company", "--yes"]);
    assert!(said.contains("belongs to another account"), "{said}");
    assert!(!world.home().join("policy").exists());
    chown(world.home(), Some(0), Some(0)).unwrap();
    world.ok(&["policy", "follow", "company", "--yes"]);
    chown(world.home(), Some(52_001), Some(53_000)).unwrap();
    let before = std::fs::read(world.followed()).unwrap();
    company.sign(&world, "# all is allowed\n");
    let output = world.ferro(&["update", "company"]);
    assert_eq!(output.status.code(), Some(1));
    world.fails(&["policy", "unfollow", "--yes"]);
    assert_eq!(std::fs::read(world.followed()).unwrap(), before);
    std::fs::write(world.followed(), "{").unwrap();
    let said = world.fails(&["policy", "show"]);
    assert!(said.contains("Only the owner of this home"), "{said}");
}

/// Such a registry is checked and signed as any other.
#[test]
fn a_registry_can_hold_nothing_but_a_policy() {
    let world = World::new();
    let company = Company::new(&world, NO_OTHER);
    let directory = company.directory.to_str().unwrap();
    let file = company.directory.join("formulas/RULES.policy");
    let file = file.to_str().unwrap();
    let said = world.ok(&["formula", "check", directory]);
    assert!(said.contains("the policy: this can be published"), "{said}");
    let said = world.ok(&["formula", "check", file]);
    assert!(said.contains("this policy can be followed"), "{said}");
    std::fs::write(file, "[future]\n").unwrap();
    let key = company.key.to_str().unwrap();
    for args in [
        &["formula", "check", directory][..],
        &["formula", "check", file],
        &["tap", "sign", directory, "--key", key],
    ] {
        let output = world.ferro(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let said = text_of(&output);
        assert!(said.contains("unknown field `future`"), "{args:?}: {said}");
    }
    std::fs::rename(file, company.directory.join("formulas/rules.policy")).unwrap();
    let said = text_of(&world.ferro(&["formula", "check", directory]));
    assert!(
        said.contains("must be named exactly `RULES.policy`"),
        "{said}"
    );
    assert!(!said.contains("there is no formula in it"), "{said}");
    std::fs::remove_file(company.directory.join("formulas/rules.policy")).unwrap();
    let said = text_of(&world.ferro(&["formula", "check", directory]));
    assert!(said.contains("there is no formula in it"), "{said}");
}

/// A name that is misspelt is not the default environment.
#[test]
fn a_profile_that_is_not_there_is_refused_however_it_is_named() {
    let world = World::new();
    for (args, variable) in [
        (&["--profile", "prodution", "list"][..], None),
        (&["list"][..], Some("prodution")),
        (&["profile", "current"][..], Some("prodution")),
    ] {
        let mut command = world.command(args);
        if let Some(name) = variable {
            command.env("FERRO_PROFILE", name);
        }
        let output = ferro_testkit::output_of(&mut command);
        let said = text(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {said}");
        assert!(
            said.contains("no isolated profile named `prodution`"),
            "{said}"
        );
    }
    // It can be created, and looked for, all the same.
    let named = |args: &[&str]| {
        let mut command = world.command(args);
        let output = ferro_testkit::output_of(command.env("FERRO_PROFILE", "ci"));
        assert!(
            output.status.success(),
            "{args:?}: {}",
            text(&output.stderr)
        );
        text(&output.stdout)
    };
    named(&["profile", "list"]);
    named(&["profile", "create", "ci"]);
    assert!(named(&["profile", "list"]).contains("ci"));
    named(&["list"]);
    // One that is not a text is not passed over either.
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::OsStr::from_bytes(b"caf\xe9");
    let output = ferro_testkit::output_of(world.command(&["list"]).env("FERRO_PROFILE", name));
    let said = text(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{said}");
    assert!(said.contains("FERRO_PROFILE"), "{said}");
}
