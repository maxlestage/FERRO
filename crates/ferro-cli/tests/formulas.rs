//! `ferro formula check`, `ferro formula bump` and `ferro verify --run`, as someone who
//! looks after a registry calls them.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ferro_core::Isolation;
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
        World {
            dir: TempDir::new("formulas"),
            server: TestServer::start(),
        }
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("ferro")
    }

    /// The registry `test` of this home: a directory like any other for `formula check`.
    fn registry(&self) -> PathBuf {
        self.home().join("registries/test")
    }

    /// A tool that prints its name and its version, with these test commands.
    fn publish(&self, name: &str, commands: &[&str]) -> PathBuf {
        let registries = self.home().join("registries");
        let file = publish_tool(&self.server, &registries, "test", name, "1.0.0", &[]);
        let mut formula = std::fs::read_to_string(&file).unwrap();
        formula.push_str(&format!("\n[test]\ncommands = {commands:?}\n"));
        std::fs::write(&file, formula).unwrap();
        file
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(args)
            .env("FERRO_HOME", self.home())
            .env("FERRO_HOMEBREW", "0")
            .env("NO_COLOR", "1");
        command
    }

    /// Its exit code, what it printed, and what it said beside.
    fn ferro(&self, args: &[&str]) -> (i32, String, String) {
        let output: Output = self.command(args).output().unwrap();
        let code = output.status.code().unwrap();
        (code, text(&output.stdout), text(&output.stderr))
    }

    /// The same, for what runs programs: accepted without isolation where there is none.
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let mut args = args.to_vec();
        if Isolation::detect().is_err() {
            args.push("--allow-no-isolation");
        }
        self.ferro(&args)
    }
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn one_command_says_whether_a_registry_can_be_published() {
    let world = World::new();
    world.publish("good", &["good --version"]);
    let registry = world.registry();
    let (code, said, beside) = world.ferro(&["formula", "check", path(&registry)]);
    assert!(
        code == 0 && said.contains("1 formula: this can be published."),
        "{said}"
    );
    // What was not looked at is said.
    assert!(beside.contains("Only the text was read"), "{beside}");

    let (code, said, beside) = world.run(&["formula", "check", "--run", path(&registry)]);
    assert!(
        code == 0 && said.contains("`good --version`: good 1.0.0"),
        "{said}"
    );
    assert!(!beside.contains("Only the text was read"), "{beside}");
    if Isolation::detect().is_ok() {
        let isolated = beside.contains("Test commands run isolated with");
        assert!(isolated, "{beside}");
    }

    // Every problem, then how many: `other` has two.
    world.publish("other", &["ls", "other", "absent"]);
    world.publish("another", &["ls"]);
    let (code, said, _) = world.run(&["formula", "check", "--run", path(&registry)]);
    assert_eq!(code, 1, "{said}");
    assert!(said.contains("`ls` is not a command of the package"));
    let last = said.trim_end().lines().last().unwrap();
    assert_eq!(
        last,
        "3 formulas: 3 problems in 2 files, to correct before this is published."
    );
    let (code, said, _) = world.run(&["formula", "check", "--run", path(&registry), "--json"]);
    let json: Value = serde_json::from_str(&said).unwrap_or_else(|e| panic!("{e}: {said}"));
    assert_eq!((code, json.as_array().unwrap().len()), (1, 3));
    let good = &json.as_array().unwrap()[1];
    assert_eq!(good["tests"]["tests"][0]["command"], "good --version");
    assert_eq!(good["tests"]["tests"][0]["said"], "good 1.0.0");
}

/// What is asked of nothing is a usage error, and says so.
#[test]
fn options_that_would_do_nothing_are_refused() {
    let world = World::new();
    let file = world.publish("good", &["good"]);
    for args in [
        &["--against", "."][..],
        &["--build"],
        &["--allow-no-isolation"],
    ] {
        let args = [&["formula", "check", path(&file)], args].concat();
        assert_eq!(world.ferro(&args).0, 2, "{args:?}");
    }
    assert_eq!(world.ferro(&["verify", "--allow-no-isolation"]).0, 2);
    let args = ["formula", "bump", path(&file), "--check", "--run"];
    assert_eq!(world.ferro(&args).0, 2);
    let registry = world.registry();
    let args = ["formula", "bump", "--version", "2.0.0", path(&registry)];
    let (code, _, said) = world.ferro(&args);
    assert!(
        code == 1 && said.contains("one formula at a time"),
        "{said}"
    );
}

/// No program of others with the rights of the user, unless they accept it.
#[cfg(target_os = "linux")]
#[test]
fn without_isolation_it_is_said_and_nothing_runs() {
    let world = World::new();
    world.publish("good", &["good"]);
    let registry = world.registry();
    assert_eq!(world.ferro(&["install", "--yes", "good"]).0, 0);
    let asked = world.server.hits("/good-1.0.0.tar.gz");
    let nowhere = world.dir.path().join("nowhere");
    let without = |args: &[&str]| {
        let output = world.command(args).env("PATH", &nowhere).output().unwrap();
        let all = format!("{}{}", text(&output.stdout), text(&output.stderr));
        (output.status.code().unwrap(), all)
    };
    for args in [
        &["formula", "check", "--run", path(&registry)][..],
        &["formula", "bump", "--run", path(&registry)],
        &["verify", "--run"],
    ] {
        let (code, said) = without(args);
        assert_eq!(code, 1, "{args:?}: {said}");
        assert!(
            said.contains("bubblewrap (bwrap) is not installed")
                && said.contains("--allow-no-isolation"),
            "{args:?}: {said}"
        );
        assert!(!said.contains("`good`"), "{args:?}: {said}");
    }
    assert_eq!(world.server.hits("/good-1.0.0.tar.gz"), asked);
    for args in [
        &["formula", "check", "--run", path(&registry)][..],
        &["verify", "--run"],
    ] {
        let (code, said) = without(&[args, &["--allow-no-isolation"]].concat());
        assert_eq!(code, 0, "{said}");
        let warned = said.contains("test commands run with your rights");
        assert!(warned && said.contains("`good`: good 1.0.0"), "{said}");
    }
}

#[test]
fn verify_run_says_what_each_installed_command_answered() {
    let world = World::new();
    world.publish("good", &["good a,b", "good"]);
    world.publish("none", &[]);
    assert_eq!(world.ferro(&["install", "--yes", "good", "none"]).0, 0);
    let (code, said, _) = world.run(&["verify", "--run"]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("`good a,b`: good 1.0.0"), "{said}");
    assert!(said.contains("2 test commands run"), "{said}");
    let (code, said, _) = world.run(&["verify", "--run", "--json"]);
    let json: Value = serde_json::from_str(&said).unwrap_or_else(|e| panic!("{e}: {said}"));
    assert_eq!(code, 0);
    assert_eq!(json["modified"], 0);
    assert_eq!(json["tests"][0]["tests"][1]["command"], "good");
    // Without `--run`, nothing runs, and the answer is what it was.
    let (_, said, _) = world.ferro(&["verify", "--json"]);
    let json: Value = serde_json::from_str(&said).unwrap();
    assert!(json.get("tests").is_none());

    world.publish("bad", &["ls"]);
    assert_eq!(world.ferro(&["install", "--yes", "bad"]).0, 0);
    let (code, said, _) = world.run(&["verify", "--run"]);
    assert!(code == 1 && said.contains("1 package to look at"), "{said}");
}

/// One file that cannot be read stops none of the others, and is not forgotten.
#[test]
fn bump_goes_on_after_a_file_it_cannot_read() {
    let world = World::new();
    world.publish("first", &["first"]);
    let last = world.publish("last", &["last"]);
    let broken = world.registry().join("formulas/good/good.toml");
    std::fs::create_dir_all(broken.parent().unwrap()).unwrap();
    std::fs::write(&broken, "schema = 1\n[package\n").unwrap();
    let registry = world.registry();
    let (code, said, beside) = world.ferro(&["formula", "bump", path(&registry)]);
    let all = format!("{said}{beside}");
    assert_eq!(code, 1, "{all}");
    // Neither has a repository to ask.
    for name in ["first", "last"] {
        let mut lines = said.lines();
        let left = lines.any(|line| line.contains(name) && line.contains("left as it is"));
        assert!(left, "{all}");
    }
    assert!(all.contains("good.toml"), "{all}");
    assert_eq!(world.ferro(&["formula", "bump", path(&last)]).0, 0);
    let args = ["formula", "bump", path(&last), "--version", "1.0.0"];
    let (code, said, _) = world.ferro(&args);
    assert!(code == 0 && said.contains("1.0.0 already"), "{said}");
}

/// What is said of a file that is not a formula names it, and it is not counted as one.
#[test]
fn problems_say_which_file_or_directory_they_are_about() {
    let world = World::new();
    world.publish("good", &["good"]);
    let registry = world.registry();
    let settings = registry.join("registry.toml");
    let empty = world.dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    std::fs::write(&settings, "name = \"mine\"\nrules = 3\n").unwrap();
    let (code, said, _) = world.ferro(&["formula", "check", path(&registry), path(&empty)]);
    assert_eq!(code, 1, "{said}");
    for expected in [
        format!("{}: line 2: ", settings.display()),
        format!("{}: there is no formula in it", empty.display()),
        "1 formula: 2 problems in 2 files".to_owned(),
    ] {
        assert!(said.contains(&expected), "{expected}\n{said}");
    }
}

/// What is not a problem yet: for a person and for a script, whatever else is wrong.
#[test]
fn a_formula_out_of_its_place_is_told_in_every_answer() {
    let world = World::new();
    let file = world.publish("good", &["good"]);
    let elsewhere = world.registry().join("formulas/other");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::rename(&file, elsewhere.join("good.toml")).unwrap();
    let registry = world.registry();
    let place = "it belongs in formulas/good/";
    for strict in [&[][..], &["--strict"]] {
        let args = [&["formula", "check", path(&registry)], strict].concat();
        let (code, _, beside) = world.ferro(&args);
        assert_eq!(code, i32::from(!strict.is_empty()));
        assert!(beside.contains(place), "{beside}");
        let (_, said, _) = world.ferro(&[&args[..], &["--json"]].concat());
        let json: Value = serde_json::from_str(&said).unwrap();
        assert!(
            json[0]["notes"][0].as_str().unwrap().contains(place),
            "{said}"
        );
    }
}

#[test]
fn verify_run_does_not_say_all_is_well_of_what_it_did_not_run() {
    let world = World::new();
    world.publish("good", &["good"]);
    world.publish("changed", &["changed"]);
    assert_eq!(world.ferro(&["install", "--yes", "good", "changed"]).0, 0);
    let program = world.home().join("packages/changed/1.0.0/bin/changed");
    std::fs::write(&program, "#!/bin/sh\necho something else\n").unwrap();
    let (code, said, _) = world.run(&["verify", "--run"]);
    assert_eq!(code, 1, "{said}");
    assert!(
        said.contains("✗ changed 1.0.0\n    not run: it is no longer"),
        "{said}"
    );
    let last = said.trim_end().lines().last().unwrap();
    assert!(last.ends_with("1 package to look at."), "{last}");
}

/// The commands of the guide, one after the other, with a package that is really installed
/// and run; then those who add the registry.
#[test]
fn a_new_maintainer_publishes_a_registry_from_nothing() {
    let world = World::new();
    let work = world.dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let ferro = |args: &[&str]| {
        let output = world.command(args).current_dir(&work).output().unwrap();
        let all = format!("{}{}", text(&output.stdout), text(&output.stderr));
        (output.status.code().unwrap(), all)
    };
    let ok = |args: &[&str]| {
        let (code, said) = ferro(args);
        assert_eq!(code, 0, "{args:?}: {said}");
        said
    };
    let isolated: &[&str] = match Isolation::detect() {
        Ok(_) => &[],
        Err(_) => &["--allow-no-isolation"],
    };
    let serve = |version: &str| {
        let archive = ferro_testkit::tool_archive("tool", version);
        let at = format!("/tool-{version}.tar.gz");
        (
            world.server.serve(&at, archive.clone()),
            ferro_testkit::sha256(&archive),
        )
    };

    // Its directories are made; nothing is written over what is there.
    let formula = "my-registry/formulas/tool/tool.toml";
    let new = [
        "formula",
        "new",
        "tool",
        "--version",
        "1.1.0",
        "--output",
        formula,
    ];
    ok(&new);
    assert_eq!(ferro(&new).0, 1);
    let check = [&["formula", "check", "my-registry", "--run"], isolated].concat();
    let (code, said) = ferro(&check);
    assert!(code == 1 && said.contains("tool.toml"), "{said}");

    // Filled in: the same address for every platform here, as its program is a script.
    let (url, sha256) = serve("1.1.0");
    let file = work.join(formula);
    let template = std::fs::read_to_string(&file).unwrap();
    let filled: Vec<String> = template
        .lines()
        .map(|line| match line.split(" = ").next().unwrap() {
            "url" => format!("url = \"{url}\""),
            "sha256" => format!("sha256 = \"{sha256}\""),
            "description" => "description = \"A tool\"".to_owned(),
            "bin" => "bin = [\"bin/tool\"]".to_owned(),
            _ => line.to_owned(),
        })
        .collect();
    std::fs::write(&file, filled.join("\n")).unwrap();
    let said = ok(&check);
    assert!(said.contains("`tool --version`: tool 1.1.0"), "{said}");
    assert!(said.contains("1 formula: this can be published."), "{said}");

    // Without a repository, no one says what the latest release is: it is asked by its number.
    let bump = [&["formula", "bump", "my-registry", "--run"], isolated].concat();
    let said = ok(&bump);
    assert!(said.contains("1.1.0 left as it is"), "{said}");
    serve("1.1.1");
    let bump = ["formula", "bump", formula, "--version", "1.1.1", "--run"];
    let said = ok(&[&bump, isolated].concat());
    assert!(said.contains("1.1.0 → 1.1.1"), "{said}");

    let said = ok(&["key", "generate", "signing.key"]);
    let key = said
        .split_whitespace()
        .find(|word| word.starts_with("ed25519:"))
        .unwrap();
    let key = key.trim_end_matches(['.', ',', ')']);
    let sign = ["tap", "sign", "my-registry", "--key", "signing.key"];
    ok(&sign);
    let said = ok(&check);
    assert!(said.contains("this can be published."), "{said}");
    ok(&["tap", "add", "mine", "my-registry", "--key", key]);
    ok(&["install", "--yes", "tool"]);
    let installed = world.home().join("bin/tool");
    let output = Command::new(installed).output().unwrap();
    assert_eq!(text(&output.stdout).trim(), "tool 1.1.1");

    // Withdrawn after it was signed: to sign again, which the check says too.
    ok(&[
        "tap",
        "withdraw",
        "my-registry",
        "tool@1.1.0",
        "--severity",
        "dangerous",
        "--instead",
        "1.1.1",
        "--reason",
        "it sends the environment to its author",
    ]);
    let said = ok(&check);
    assert!(
        said.contains("1 formula and 1 withdrawal: this can be published once it is signed again."),
        "{said}"
    );
    assert!(
        said.contains("1.1.0.withdrawn was added since the registry was signed"),
        "{said}"
    );
    ok(&sign);
    let said = ok(&check);
    assert!(
        said.contains("1 withdrawal: this can be published."),
        "{said}"
    );
    ok(&["update"]);
    let (code, said) = ferro(&["install", "--yes", "tool@1.1.0"]);
    assert!(
        code == 1 && said.contains("it sends the environment"),
        "{said}"
    );
}

/// A version that was withdrawn as dangerous is neither run nor installed aside, and both
/// answers say so with the reason.
#[test]
fn a_withdrawn_version_is_never_tried_without_a_word() {
    let world = World::new();
    world.publish("base", &["base"]);
    world.publish("good", &["good"]);
    let install = ["install", "--yes", "base", "good"];
    assert_eq!(world.ferro(&install).0, 0);
    let registry = world.registry();
    let withdraw = ["tap", "withdraw", path(&registry), "base@1.0.0"];
    let why = ["--severity", "dangerous", "--reason", "it opens a door"];
    assert_eq!(world.ferro(&[&withdraw[..], &why].concat()).0, 0);

    let (code, said, _) = world.run(&["verify", "--run"]);
    let why = "withdrew 1.0.0 on ";
    let line = said.lines().find(|line| line.contains("    not run: "));
    let line = line.unwrap_or_else(|| panic!("{said}"));
    assert!(code == 1 && line.contains(why) && line.contains("it opens a door"));
    assert!(
        said.contains("`good`: good 1.0.0") && !said.contains("`base`"),
        "{said}"
    );
    assert!(said.contains("1 package to look at"), "{said}");
    let (code, said, _) = world.run(&["verify", "--run", "base", "--json"]);
    let json: Value = serde_json::from_str(&said).unwrap();
    let tests = &json["tests"][0];
    assert!(code == 1 && tests["withdrawn"] == true, "{said}");
    assert!(tests["not_run"].as_str().unwrap().contains(why));

    // A formula of another registry that needs it.
    let mine = world.dir.path().join("mine");
    let file = publish_tool(&world.server, &mine, "mine", "needs", "1.0.0", &["base"]);
    let formula = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        format!("{formula}\n[test]\ncommands = [\"needs\"]\n"),
    )
    .unwrap();
    for with in [&["--with", "test"][..], &[]] {
        let args = [&["formula", "check", "--run", path(&file)][..], with].concat();
        let (code, said, beside) = world.run(&args);
        assert!(code == 1 && !said.contains("--with"), "{said}{beside}");
        let once = said.matches("cannot be installed").count() == 1;
        assert!(once, "{said}{beside}");
        // Told whether the registry that withdrew it is named or not.
        assert!(said.contains("it opens a door"), "{said}{beside}");
    }
}

/// A preview says what the command would refuse, and that a registry is to be added first.
#[test]
fn a_dry_run_of_a_bundle_refuses_what_the_command_would() {
    let world = World::new();
    world.publish("tool", &["tool"]);
    let bundle = world.dir.path().join("Ferrofile.toml");
    let bundle = bundle.to_str().unwrap();
    for step in [
        &["install", "tool"][..],
        &["bundle", "export", bundle],
        &["snapshot", "create", "before"],
        &["uninstall", "tool"],
    ] {
        let (code, _, said) = world.ferro(step);
        assert_eq!(code, 0, "{step:?}: {said}");
    }
    let preview = ["bundle", "sync", bundle, "--dry-run"];
    let (code, printed, said) = world.ferro(&preview);
    assert!(code == 0 && printed.contains("tool"), "{printed}{said}");

    let registry = world.registry();
    let withdraw = [
        "tap",
        "withdraw",
        registry.to_str().unwrap(),
        "tool@1.0.0",
        "--severity",
        "dangerous",
        "--reason",
        "it sends the environment away",
    ];
    assert_eq!(world.ferro(&withdraw).0, 0);
    let restore = ["snapshot", "restore", "before", "--dry-run"];
    for args in [&preview[..], &preview[..3], &restore, &restore[..3]] {
        let (code, printed, said) = world.ferro(args);
        assert!(
            code == 1 && said.contains("registry `test` withdrew"),
            "{args:?}: {printed}{said}"
        );
    }

    // Another registry has the name of one of the bundle.
    let text = std::fs::read_to_string(bundle).unwrap();
    let other = "[[tap]]\nname = \"mine\"\nsource = \"https://example.org/other\"\n";
    std::fs::write(bundle, format!("{text}\n{other}")).unwrap();
    let (code, printed, said) = world.ferro(&preview);
    assert!(
        code == 0 && said.contains("mine would be added first"),
        "{printed}{said}"
    );
    let here = world.dir.path().join("mine");
    std::fs::create_dir_all(here.join("formulas")).unwrap();
    let added = world.ferro(&["tap", "add", "mine", here.to_str().unwrap()]);
    assert_eq!(added.0, 0, "{added:?}");
    let (code, _, said) = world.ferro(&preview);
    assert!(
        code == 1 && said.contains("another source or key"),
        "{said}"
    );
}

#[test]
fn what_a_formula_writes_itself_is_said_wherever_it_is_shown() {
    let world = World::new();
    let file = world.publish("tool", &["tool"]);
    let formula = std::fs::read_to_string(&file).unwrap();
    let added = "[[install.file]]\npath = \"bin/NOTE\"\ntext = \"for you\"\n\n[test]";
    std::fs::write(&file, formula.replace("[test]", added)).unwrap();
    // Away from this home, to be added to it.
    let mine = world.dir.path().join("mine");
    std::fs::rename(world.registry(), &mine).unwrap();
    let said = "`bin/NOTE` (7 bytes), written by";
    let shown = |args: &[&str]| {
        let (code, out, told) = world.ferro(args);
        let all = format!("{out}{told}");
        assert!(code == 0 && all.contains(said), "{args:?}: {all}");
    };
    shown(&["formula", "check", path(&mine)]);
    shown(&["tap", "add", "mine", path(&mine)]);
    shown(&["tap", "info", "mine"]);
    shown(&["info", "tool"]);
    shown(&["install", "--explain", "tool"]);
    shown(&["install", "--dry-run", "tool"]);
    shown(&["install", "tool"]);
    let (code, audit, _) = world.ferro(&["audit"]);
    let said = "written by its formula: `bin/NOTE` (7 bytes)";
    assert!(code == 0 && audit.contains(said), "{audit}");
}
