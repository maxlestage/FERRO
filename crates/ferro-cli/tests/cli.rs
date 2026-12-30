//! The `ferro` binary, from the outside: a made-up registry served by a local HTTP
//! server, and a FERRO home in a temporary directory.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::{Command, Output, Stdio};

use ferro_testkit::{TempDir, TestServer, publish_tool};
use serde_json::Value;

struct World {
    dir: TempDir,
    server: TestServer,
}

impl World {
    fn new() -> World {
        World {
            dir: TempDir::new("cli"),
            server: TestServer::start(),
        }
    }

    fn home(&self) -> std::path::PathBuf {
        self.dir.path().join("ferro")
    }

    fn publish(&self, name: &str, version: &str, dependencies: &[&str]) -> std::path::PathBuf {
        publish_tool(
            &self.server,
            &self.home().join("registries"),
            "test",
            name,
            version,
            dependencies,
        )
    }

    fn ferro(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ferro"))
            .args(args)
            .env("FERRO_HOME", self.home())
            .env("FERRO_HOMEBREW", "0")
            .env("NO_COLOR", "1")
            .output()
            .expect("ferro runs")
    }

    /// Runs `ferro` in a directory, expecting success; returns what it printed.
    fn ok_in(&self, directory: &Path, args: &[&str]) -> String {
        let output = self.ferro_in(directory, args);
        assert!(
            output.status.success(),
            "ferro {args:?} failed in {}:\n{}\n{}",
            directory.display(),
            text(&output.stdout),
            text(&output.stderr)
        );
        text(&output.stdout)
    }

    fn ferro_in(&self, directory: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ferro"))
            .args(args)
            .current_dir(directory)
            .env("FERRO_HOME", self.home())
            .env("FERRO_HOMEBREW", "0")
            .env("NO_COLOR", "1")
            .env_remove("__FERRO_SHELL")
            .env_remove("__FERRO_ENV")
            .output()
            .expect("ferro runs")
    }

    /// Runs `ferro`, expecting success; returns what it printed.
    fn ok(&self, args: &[&str]) -> String {
        let output = self.ferro(args);
        assert!(
            output.status.success(),
            "ferro {args:?} failed:\n{}\n{}",
            text(&output.stdout),
            text(&output.stderr)
        );
        text(&output.stdout)
    }

    /// Runs `ferro`, expecting a failure; returns its error output.
    fn fails(&self, args: &[&str]) -> String {
        let output = self.ferro(args);
        assert_eq!(
            output.status.code(),
            Some(1),
            "ferro {args:?}: {}",
            text(&output.stdout)
        );
        text(&output.stderr)
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut args = args.to_vec();
        args.push("--json");
        let printed = self.ok(&args);
        serde_json::from_str(&printed).unwrap_or_else(|e| panic!("{args:?}: {e}\n{printed}"))
    }

    fn run_installed(&self, command: &str) -> String {
        let output = Command::new(self.home().join("bin").join(command))
            .output()
            .unwrap_or_else(|e| panic!("{command}: {e}"));
        text(&output.stdout).trim().to_owned()
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn version_and_help() {
    let world = World::new();
    let version = world.ok(&["version"]);
    assert!(
        version.starts_with(&format!("ferro {} (", env!("CARGO_PKG_VERSION"))),
        "{version}"
    );
    assert_eq!(
        world.json(&["version"])["version"],
        env!("CARGO_PKG_VERSION")
    );
    // As every other program is asked for it.
    assert_eq!(world.ok(&["--version"]), version);
    assert_eq!(world.ok(&["-V"]), version);
    // `version` does not need an installation.
    assert!(!world.home().exists());

    let help = world.ok(&["--help"]);
    for command in [
        "install",
        "uninstall",
        "list",
        "info",
        "history",
        "doctor",
        "config",
        "version",
        "use",
        "current",
        "exec",
        "activate",
    ] {
        assert!(help.contains(command), "{command} is missing from:\n{help}");
    }
    // What the shell runs at each prompt is not for people.
    assert!(!help.contains("hook-env"), "{help}");
    // Nor is what another program asks.
    assert!(!help.contains("session"), "{help}");
    // The hook, and what only reads the directory, need no installation either.
    for shell in ["bash", "zsh", "fish"] {
        let script = world.ok(&["activate", shell]);
        assert!(
            script.contains(&format!("hook-env {shell}")) && script.contains("__FERRO_SHELL"),
            "{script}"
        );
    }
    world.ok_in(world.dir.path(), &["current"]);
    let hook = world.ferro_in(world.dir.path(), &["hook-env", "bash"]);
    assert!(
        hook.status.success() && hook.stderr.is_empty(),
        "{}",
        text(&hook.stderr)
    );
    // Its first word: where the commands are.
    assert!(
        text(&hook.stdout).starts_with("export PATH='"),
        "{}",
        text(&hook.stdout)
    );
    assert!(!world.home().exists());
    // No command: the help, and a usage error.
    assert_eq!(world.ferro(&[]).status.code(), Some(2));
    assert_eq!(world.ferro(&["frobnicate"]).status.code(), Some(2));
}

#[test]
fn installs_lists_describes_and_removes_packages() {
    let world = World::new();
    world.publish("app", "1.2.0", &["library"]);
    world.publish("library", "0.9.0", &[]);

    let plan = world.ok(&["install", "app", "--dry-run"]);
    assert!(plan.contains("library 0.9.0 (test), dependency"), "{plan}");
    assert!(
        plan.contains("Dry run: 2 packages would be installed"),
        "{plan}"
    );
    assert_eq!(world.ok(&["list"]), "");

    let installed = world.ok(&["install", "app"]);
    for expected in [
        "FERRO",
        "Resolving packages...",
        "Downloading 2 artifacts, 2 at a time...",
        "Downloaded and verified library",
        "Downloaded and verified app",
        "Installing app...",
        "2 packages installed successfully.",
    ] {
        assert!(
            installed.contains(expected),
            "{expected:?} is missing from:\n{installed}"
        );
    }
    assert_eq!(world.run_installed("app"), "app 1.2.0");
    assert_eq!(world.run_installed("library"), "library 0.9.0");

    assert_eq!(world.ok(&["list"]), "app\nlibrary\n");
    let versions = world.ok(&["list", "--versions"]);
    assert!(
        versions.contains("app") && versions.contains("1.2.0"),
        "{versions}"
    );
    let dependencies = world.ok(&["list", "--dependencies"]);
    assert!(
        dependencies.contains("needs: library") && dependencies.contains("(dependency)"),
        "{dependencies}"
    );
    let list = world.json(&["list"]);
    assert_eq!(list[0]["name"], "app");
    assert_eq!(list[0]["explicit"], true);
    assert_eq!(list[1]["explicit"], false);

    let info = world.ok(&["info", "app"]);
    for expected in [
        "app 1.2.0",
        "The app tool",
        "License:",
        "MIT",
        "Dependencies:  library",
        "installed (1.2.0",
    ] {
        assert!(
            info.contains(expected),
            "{expected:?} is missing from:\n{info}"
        );
    }
    assert_eq!(
        world.json(&["info", "library"])["installed"]["version"],
        "0.9.0"
    );

    // Again: nothing to do, and not an error.
    let again = world.ok(&["install", "app"]);
    assert!(
        again.contains("app 1.2.0 is already installed") && again.contains("Nothing to install."),
        "{again}"
    );

    // A dependency is kept while it is needed.
    let refused = world.fails(&["uninstall", "library"]);
    assert!(refused.contains("library is needed by app"), "{refused}");
    // A name that is not here stops it before anything is removed.
    for (wrong, why) in [
        ("absent", "absent is not installed"),
        ("library@7.0.0", "7.0.0"),
        ("Not A Name", "not valid"),
    ] {
        let refused = world.fails(&["uninstall", "app", wrong]);
        assert!(refused.contains(why), "{refused}");
        assert!(world.ok(&["list"]).contains("app"), "{wrong}");
    }
    let removed = world.ok(&["uninstall", "app", "library"]);
    assert!(removed.contains("2 packages removed."), "{removed}");
    assert_eq!(world.ok(&["list"]), "");
    assert!(!world.home().join("bin/app").exists());

    // Four operations: the refused removal changed nothing, and is not one.
    let history = world.ok(&["history"]);
    assert_eq!(history.lines().count(), 4, "{history}");
    assert!(
        history
            .lines()
            .next()
            .unwrap()
            .contains("uninstall library 0.9.0"),
        "{history}"
    );
    assert!(
        history
            .lines()
            .last()
            .unwrap()
            .contains("install   library 0.9.0"),
        "{history}"
    );
    let history = world.json(&["history", "--limit", "2"]);
    assert_eq!(history.as_array().unwrap().len(), 2);
    assert_eq!(history[0]["status"], "committed");
}

#[test]
fn a_tampered_download_is_refused() {
    let world = World::new();
    let formula = world.publish("tool", "1.0.0", &[]);
    // The server now serves something else than what the formula describes.
    world
        .server
        .serve("/tool-1.0.0.tar.gz", "not the archive that was published");
    let error = world.fails(&["install", "tool"]);
    assert!(
        error.contains("error:") && error.contains("integrity check failed"),
        "{error}"
    );
    assert_eq!(world.ok(&["list"]), "");
    assert!(!world.home().join("packages/tool").exists());
    assert!(world.ok(&["history"]).contains("failed"));
    // As JSON too.
    let output = world.ferro(&["install", "tool", "--json"]);
    let error: Value = serde_json::from_str(&text(&output.stderr)).unwrap();
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("integrity check failed")
    );
    drop(formula);
}

#[test]
fn installs_from_a_formula_file_and_reports_mistakes() {
    let world = World::new();
    let file = world.publish("tool", "1.0.0", &[]);
    let alone = world.dir.path().join("tool.toml");
    std::fs::rename(&file, &alone).unwrap();
    let unknown = world.fails(&["install", "tool"]);
    assert!(
        unknown.contains("no package named `tool` is known"),
        "{unknown}"
    );
    world.ok(&["install", alone.to_str().unwrap()]);
    assert_eq!(world.run_installed("tool"), "tool 1.0.0");
    assert_eq!(world.json(&["list"])[0]["registry"], "file");

    let broken = world.dir.path().join("broken.toml");
    std::fs::write(
        &broken,
        std::fs::read_to_string(&alone)
            .unwrap()
            .replace("https://example.org", "http://example.org"),
    )
    .unwrap();
    let error = world.fails(&["info", broken.to_str().unwrap()]);
    assert!(
        error.contains("package.homepage") && error.contains("not secure"),
        "{error}"
    );
    assert!(
        world
            .fails(&["uninstall", "Not A Name"])
            .contains("not valid")
    );
    assert!(
        world
            .fails(&["uninstall", "absent"])
            .contains("absent is not installed")
    );
    world.publish("grepper", "1.0.0", &[]);
    assert!(
        world
            .fails(&["info", "gripper"])
            .contains("did you mean grepper?")
    );
}

#[test]
fn the_official_packages_are_known_without_a_network() {
    let world = World::new();
    // Any of them can be withdrawn one day: the first ones that need no other.
    let all = world.json(&["search"]);
    let all = all.as_array().unwrap().iter();
    let official = all.filter(|package| package["registry"] == "official");
    let mut names = Vec::new();
    for package in official {
        let name = package["name"].as_str().unwrap().to_owned();
        let about = world.json(&["info", &name]);
        let needs = about["formula"]["dependencies"]["packages"].as_array();
        if about["binary"].is_object() && needs.is_none_or(Vec::is_empty) {
            names.push(name);
        }
        if names.len() == 4 {
            break;
        }
    }
    let info = world.ok(&["info", &names[0]]);
    assert!(
        info.contains("Registry:      official") && info.contains("Commands:      "),
        "{info}"
    );
    assert!(info.contains("not installed"), "{info}");
    let [a, b, c, d] = &names[..] else {
        panic!("{names:?}")
    };
    let plan = world.json(&["install", a, b, c, d, "--dry-run"]);
    let planned: Vec<&str> = plan["planned"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(planned, names);
    assert_eq!(plan["installed"].as_array().unwrap().len(), 0);
}

#[test]
fn doctor_and_config() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let doctor = world.ok(&["doctor"]);
    assert!(
        doctor.contains("✓ system") && doctor.contains("! PATH"),
        "{doctor}"
    );
    // The PATH, and the isolation of builds where the system offers none.
    let warnings = if ferro_core::Isolation::detect().is_ok() {
        1
    } else {
        2
    };
    assert!(
        doctor.contains(&format!("ready to forge, with {warnings} warning(s)")),
        "{doctor}"
    );

    // With bin/ on the PATH (and builds isolated or turned off), no warning is left.
    if warnings == 2 {
        world.ok(&["config", "set", "build.enabled", "false"]);
    }
    let bin = world.home().join("bin");
    let output = Command::new(env!("CARGO_BIN_EXE_ferro"))
        .arg("doctor")
        .env("FERRO_HOME", world.home())
        .env("FERRO_HOMEBREW", "0")
        .env(
            "PATH",
            format!(
                "{}:{}",
                bin.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .output()
        .unwrap();
    assert!(
        text(&output.stdout).contains("Your system is ready to forge."),
        "{}",
        text(&output.stdout)
    );

    // A broken installation is a failure, with what to do.
    world.ok(&["install", "tool"]);

    // What to give to someone who helps: a file of FERRO, or nothing is replaced.
    let file = world.home().join("report.md");
    let path = file.to_str().unwrap();
    for _ in 0..2 {
        assert!(world.ok(&["doctor", "--report", path]).contains("written"));
    }
    let report = std::fs::read_to_string(&file).unwrap();
    assert!(report.starts_with("# FERRO report"), "{report}");
    assert!(report.contains("## Checks") && report.contains("## Last operations"));
    // `tool` comes from a registry of the user's: neither is named.
    assert!(!report.contains("tool 1.0.0"), "{report}");
    assert!(report.contains("and 1 from other registries, not named"));
    assert!(
        report.contains("install <private> 1.0.0: committed"),
        "{report}"
    );
    assert!(
        world
            .ok(&["doctor", "--report", "-"])
            .contains("## Machine")
    );
    std::fs::write(&file, "mine").unwrap();
    assert!(
        world
            .fails(&["doctor", "--report", path])
            .contains("no report of FERRO")
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");
    std::fs::remove_file(bin.join("tool")).unwrap();
    let output = world.ferro(&["doctor"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        text(&output.stdout).contains("✗ packages"),
        "{}",
        text(&output.stdout)
    );
    let checks = world.ferro(&["doctor", "--json"]);
    let checks: Value = serde_json::from_str(&text(&checks.stdout)).unwrap();
    assert!(
        checks
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "packages" && c["status"] == "failure")
    );
    world.ok(&["install", "tool", "--force"]);
    assert_eq!(world.ferro(&["doctor"]).status.code(), Some(0));

    assert_eq!(world.ok(&["config", "get", "download.retries"]), "3\n");
    world.ok(&["config", "set", "download.retries", "5"]);
    assert_eq!(world.json(&["config", "list"])["download.retries"], "5");
    assert!(world.ok(&["config", "list"]).contains("ui.color = auto"));
    assert!(
        world
            .fails(&["config", "set", "ui.color", "pink"])
            .contains("auto, always or never")
    );
    assert!(
        world
            .fails(&["config", "get", "nope"])
            .contains("unknown setting")
    );
    world.ok(&["config", "reset"]);
    assert_eq!(world.ok(&["config", "get", "download.retries"]), "3\n");
    let path = world.ok(&["config", "path"]);
    assert!(
        Path::new(path.trim()).ends_with("ferro/config.toml"),
        "{path}"
    );

    // Quiet: nothing but the result.
    assert_eq!(world.ok(&["uninstall", "tool", "--quiet"]), "");
    assert_eq!(world.ok(&["install", "tool", "--quiet"]), "");
    assert_eq!(world.ok(&["list", "--quiet"]), "tool\n");
}

#[test]
fn search_outdated_upgrade_and_pins() {
    let world = World::new();
    world.publish("app", "1.0.0", &[]);
    world.publish("tool", "1.0.0", &[]);
    world.ok(&["install", "app", "tool"]);

    let search = world.ok(&["search", "app"]);
    assert!(
        search.starts_with("app")
            && search.contains("(installed 1.0.0)")
            && search.contains("[test]"),
        "{search}"
    );
    let all = world.json(&["search"]);
    assert!(all.as_array().unwrap().len() >= 6, "{all}");
    let some = all.as_array().unwrap().iter();
    let mut some =
        some.filter_map(|package| Some((&package["name"], package["categories"].get(0)?)));
    let (name, category) = some.next_back().unwrap();
    let found = world.json(&["search", "--category", category.as_str().unwrap()]);
    let mut found = found.as_array().unwrap().iter();
    assert!(found.any(|package| package["name"] == *name), "{name}");
    assert_eq!(world.ok(&["search", "zzzz"]), "");

    assert_eq!(world.ok(&["outdated"]), "");
    world.publish("app", "2.0.0", &[]);
    world.publish("tool", "1.1.0", &[]);
    let outdated = world.ok(&["outdated"]);
    assert!(
        outdated.contains("app            1.0.0 → 2.0.0  (major)"),
        "{outdated}"
    );
    assert!(
        outdated.contains("tool           1.0.0 → 1.1.0"),
        "{outdated}"
    );

    let pinned = world.ok(&["pin", "tool"]);
    assert!(pinned.contains("tool         pinned at 1.0.0"), "{pinned}");
    assert!(world.ok(&["pins"]).starts_with("tool           1.0.0"));
    assert!(world.fails(&["pin", "app@3"]).contains("which is not `3`"));

    let preview = world.ok(&["upgrade", "--dry-run"]);
    assert!(
        preview.contains("tool is pinned at 1.0.0: left alone"),
        "{preview}"
    );
    assert!(
        preview.contains("app 2.0.0 (test), replaces 1.0.0"),
        "{preview}"
    );
    let upgraded = world.ok(&["upgrade"]);
    assert!(
        upgraded.contains("✓ app          1.0.0 → 2.0.0")
            && upgraded.contains("1 package upgraded."),
        "{upgraded}"
    );
    assert_eq!(world.run_installed("app"), "app 2.0.0");
    assert_eq!(world.run_installed("tool"), "tool 1.0.0");

    assert!(world.ok(&["unpin", "tool"]).contains("unpinned"));
    assert!(world.ok(&["unpin", "tool"]).contains("was not pinned"));
    let upgraded = world.json(&["upgrade", "tool"]);
    assert_eq!(upgraded["installed"][0]["version"], "1.1.0");
    assert!(world.ok(&["upgrade"]).contains("Everything is up to date."));
    assert!(
        world
            .fails(&["upgrade", "absent"])
            .contains("absent is not installed")
    );
}

/// A package whose registry was removed is not said to be up to date.
#[test]
fn packages_no_longer_followed_are_told() {
    let world = World::new();
    let root = world.dir.path();
    publish_tool(&world.server, root, "mine", "tool", "1.0.0", &[]);
    world.publish("tool", "2.0.0", &[]);
    world.publish("base", "1.0.0", &[]);
    let mine = root.join("mine");
    world.ok(&["tap", "add", "mine", mine.to_str().unwrap()]);
    world.ok(&["install", "mine/tool", "base"]);
    world.ok(&["tap", "remove", "mine", "--force"]);
    let line = "tool: no longer upgraded, its registry `mine` was removed. \
                `ferro install --force test/tool` installs the one of `test`, which is another package";
    for command in ["outdated", "upgrade"] {
        let output = world.ferro(&[command]);
        let (said, warned) = (text(&output.stdout), text(&output.stderr));
        assert!(output.status.success() && warned.contains(line), "{warned}");
        let all = said + &warned;
        assert!(!all.contains("up to date"), "{command}: {all}");
        assert!(all.contains("Nothing to upgrade."), "{command}: {all}");
    }
    let upgrade = world.json(&["upgrade", "--dry-run"]);
    let left = &upgrade["unfollowed"][0];
    assert_eq!(
        (&left["name"], &left["why"]),
        (&"tool".into(), &"removed".into())
    );
    assert_eq!(left["others"][0], "test");
    assert!(world.ok(&["doctor"]).contains(line));
    assert!(
        world
            .ok(&["upgrade", "base"])
            .contains("Everything is up to date.")
    );

    // What a version kept beside needs is drawn too, under the name commands take.
    world.ok(&["install", "--force", "test/tool"]);
    world.publish("tool", "1.5.0", &["base"]);
    world.ok(&["install", "tool@1.5.0", "--side-by-side"]);
    let graph = world.ok(&["graph"]);
    assert!(graph.contains("2 packages: 2 asked for"), "{graph}");
    assert!(graph.contains("1 version kept beside"), "{graph}");
    assert!(graph.contains("(kept beside)"), "{graph}");
    let kept = world.json(&["graph", "tool@1.5.0"]);
    let kept = kept["packages"].as_array().unwrap();
    assert!(
        kept.iter()
            .any(|p| p["id"] == "tool@1.5.0" && p["beside"] == true)
    );
}

/// A package that its registry withdrew is not said to be no longer offered as well.
#[test]
fn what_was_withdrawn_is_told_once() {
    let world = World::new();
    let root = world.dir.path();
    let mine = root.join("mine");
    let mine = mine.to_str().unwrap();
    for name in ["bad", "gone", "rest"] {
        publish_tool(&world.server, root, "mine", name, "1.0.0", &[]);
    }
    let url = serve_registry(&world, Path::new(mine));
    world.ok(&["tap", "add", "mine", &url]);
    world.ok(&["install", "bad", "gone"]);
    world.publish("bad", "2.0.0", &[]);
    world.publish("gone", "2.0.0", &[]);
    world.ok(&["tap", "withdraw", mine, "bad", "--reason", "it fails"]);
    std::fs::remove_dir_all(root.join("mine/formulas/gone")).unwrap();
    serve_registry(&world, Path::new(mine));
    world.ok(&["update", "mine"]);

    let instead = |name: &str| {
        format!(
            "`ferro install --force test/{name}` installs the one of `test`, which is another package"
        )
    };
    let withdrew = "bad 1.0.0: registry `mine` withdrew it on ";
    let lost = "gone: no longer upgraded, its registry `mine` no longer offers it";
    for command in [
        &["outdated"][..],
        &["upgrade"],
        &["upgrade", "--explain"],
        &["doctor"],
    ] {
        let output = world.ferro(command);
        let said = format!("{}{}", text(&output.stdout), text(&output.stderr));
        for (name, line) in [("bad", withdrew), ("gone", lost)] {
            assert_eq!(said.matches(line).count(), 1, "{command:?}: {said}");
            assert_eq!(said.matches(&instead(name)).count(), 1, "{said}");
        }
        assert_eq!(said.matches("no longer offers").count(), 1, "{said}");
        assert!(!said.contains("up to date"), "{command:?}: {said}");
    }

    let name = |row: &serde_json::Value| row["name"].as_str().unwrap().to_owned();
    let names = |rows: &serde_json::Value| -> Vec<String> {
        rows.as_array().unwrap().iter().map(name).collect()
    };
    let upgrade = world.json(&["upgrade", "--dry-run"]);
    assert_eq!(names(&upgrade["withdrawn"]), ["bad"]);
    assert_eq!(names(&upgrade["unfollowed"]), ["gone"]);
    world.ok(&["pin", "gone"]);
    let outdated = world.json(&["outdated"]);
    assert_eq!(names(&outdated), ["bad", "gone"]);
    for (row, (told, other)) in outdated
        .as_array()
        .unwrap()
        .iter()
        .zip([("withdrawn", "unfollowed"), ("unfollowed", "withdrawn")])
    {
        assert!(row["available"].is_null() && row[other].is_null(), "{row}");
        assert_eq!(row[told]["name"], row["name"]);
    }
    assert_eq!(outdated[1]["pinned"], "1.0.0");
    assert_eq!(outdated[1]["unfollowed"]["why"], "not_offered");
    let info = |name: &str| (world.json(&["info", name]), world.ok(&["info", name]));
    let (json, said) = info("bad");
    assert!(json["unfollowed"].is_null() && json["withdrawn"][0]["name"] == "bad");
    assert!(
        said.contains("Withdrawn:") && !said.contains("Followed:"),
        "{said}"
    );
    let (json, said) = info("gone");
    assert_eq!(json["unfollowed"]["others"][0], "test");
    assert_eq!(json["withdrawn"].as_array().unwrap().len(), 0);
    assert!(
        said.contains(lost) && !said.contains("Withdrawn:"),
        "{said}"
    );
}

/// The commands of FERRO named in a text, as they are written.
fn proposed(said: &str) -> Vec<Vec<&str>> {
    let quoted = said.split('`').skip(1).step_by(2);
    let commands = quoted.filter_map(|text| text.strip_prefix("ferro "));
    commands.map(|text| text.split(' ').collect()).collect()
}

/// A package there as a dependency, then asked for, stays.
#[test]
fn a_dependency_asked_for_counts_as_such() {
    let world = World::new();
    world.publish("lib", "1.0.0", &[]);
    world.publish("lib", "2.0.0", &[]);
    world.publish("app", "1.0.0", &["lib"]);
    let project = world.dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let explicit = || {
        let list = world.json(&["list"]);
        let list = list.as_array().unwrap();
        let lib = list.iter().find(|p| p["name"] == "lib").unwrap();
        (
            lib["explicit"] == true,
            lib["version"].as_str().unwrap().to_owned(),
        )
    };
    let will = "lib is there as a dependency: it will count as asked for";
    let said = "lib was there as a dependency: it now counts as asked for";
    let again = || {
        for package in ["app", "lib@1.0.0", "lib@2.0.0", "lib"] {
            world.ferro(&["uninstall", package]);
        }
        world.ok(&["install", "app"]);
        assert!(!explicit().0);
    };
    again();
    // Not for a dry run, an upgrade, a repair, nor the file of a project.
    assert!(world.ok(&["install", "lib", "--dry-run"]).contains(will));
    world.ok(&["install", "lib", "--explain"]);
    world.ok(&["upgrade", "lib"]);
    std::fs::remove_dir_all(world.home().join("packages/lib/2.0.0")).unwrap();
    world.ok(&["doctor", "--fix", "--yes"]);
    std::fs::write(project.join("ferro.toml"), "[tools]\nlib = \"2\"\n").unwrap();
    world.ok_in(&project, &["install"]);
    assert!(!explicit().0);
    let output = world.json(&["install", "lib"]);
    assert_eq!(output["now_asked"][0], "lib");
    assert!(explicit().0);
    assert!(!world.ok(&["install", "lib"]).contains(will));
    world.ok(&["uninstall", "app"]);
    world.ok(&["autoremove"]);
    assert!(explicit().0);

    // Another version, while a project holds the one in use, then one that is beside.
    again();
    world.ok_in(&project, &["use", "lib@2.0.0"]);
    assert!(world.ok(&["install", "lib@1.0.0"]).contains(will));
    assert_eq!(explicit(), (true, "1.0.0".to_owned()));
    // `use --global`, of one that is there, installed now, or beside.
    for version in ["2.0.0", "1.0.0"] {
        for beside in [false, true] {
            again();
            if beside && version == "1.0.0" {
                world.ok(&["install", "lib@1.0.0", "--side-by-side"]);
            }
            let used = world.ok(&["use", "--global", &format!("lib@{version}")]);
            assert!(used.contains(said), "{used}");
            assert_eq!(explicit(), (true, version.to_owned()));
        }
    }
}

/// What a version put beside needs and cannot come with it is named, with what works.
#[test]
fn what_a_version_beside_misses_is_said_without_failing() {
    let world = World::new();
    world.publish("base", "1.0.0", &[]);
    world.publish("old", "1.0.0", &["base >=2"]);
    world.publish("tool", "1.0.0", &["old"]);
    world.publish("tool", "2.0.0", &[]);
    world.ok(&["install", "tool", "base"]);
    world.publish("base", "2.0.0", &[]);
    let project = world.dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let output = world.ferro_in(&project, &["use", "tool@1.0.0"]);
    let warned = text(&output.stderr);
    assert!(
        output.status.success() && warned.contains("which are missing: old"),
        "{warned}"
    );
    let verified = world.ok(&["verify"]);
    assert!(
        verified.contains("needs old, which is not installed"),
        "{verified}"
    );
    world.ok(&["doctor"]);
    let old = vec!["install", "old"];
    assert!(proposed(&warned).contains(&old));
    assert!(proposed(&verified).contains(&old));
    world.ok(&old);
    assert!(!world.ok(&["verify"]).contains("which is not installed"));
    // Or it comes with it.
    world.ok(&["uninstall", "tool@1.0.0"]);
    world.ok(&["uninstall", "old"]);
    let used = world.ok_in(&project, &["use", "tool@1.0.0"]);
    assert!(used.contains("old 1.0.0 (test), dependency"), "{used}");
}

/// A `ferro.toml` cannot name a registry: the version another one has is pointed at.
#[test]
fn a_version_only_another_registry_has_is_pointed_at() {
    let world = World::new();
    let root = world.dir.path();
    let project = root.join("project");
    std::fs::create_dir(&project).unwrap();
    world.publish("lib", "1.0.0", &[]);
    world.ok(&["install", "lib"]);
    publish_tool(&world.server, root, "oth", "lib", "2.0.0", &[]);
    let oth = root.join("oth");
    world.ok(&["tap", "add", "oth", oth.to_str().unwrap()]);
    world.ok_in(&project, &["use", "oth/lib@2"]);
    for (asked, command) in [
        (&["install"][..], "use oth/lib@2"),
        (&["exec", "--", "lib"], "use oth/lib@2"),
        (&["use", "lib@2"], "use oth/lib@2"),
        (&["use", "--global", "lib@2"], "use --global oth/lib@2"),
        (
            &["install", "lib@2", "--side-by-side"],
            "install --side-by-side oth/lib@2",
        ),
    ] {
        world.ferro(&["switch", "lib", "1.0.0"]);
        world.ok(&["uninstall", "lib@2.0.0"]);
        let output = world.ferro_in(&project, asked);
        let error = text(&output.stderr);
        assert!(!output.status.success(), "{asked:?}");
        assert!(
            error.contains("which has no version `2`. `ferro "),
            "{error}"
        );
        assert_eq!(proposed(&error).concat().join(" "), command);
        world.ok_in(&project, &proposed(&error)[0]);
        if !asked.contains(&"--side-by-side") {
            world.ok_in(&project, &["install"]);
            assert_eq!(world.ok_in(&project, &["exec", "--", "lib"]), "lib 2.0.0\n");
        }
    }
}

/// Each command that is proposed does what is said of it.
#[test]
fn what_is_proposed_works_as_it_is_written() {
    // A pinned package whose registry is gone.
    let world = World::new();
    let root = world.dir.path();
    publish_tool(&world.server, root, "mine", "lib", "1.0.0", &[]);
    world.ok(&["tap", "add", "mine", root.join("mine").to_str().unwrap()]);
    world.ok(&["install", "lib"]);
    world.ok(&["pin", "lib"]);
    world.ok(&["tap", "remove", "mine", "--force"]);
    world.publish("lib", "2.0.0", &[]);
    let refused = world.fails(&["install", "--force", "test/lib"]);
    assert_eq!(proposed(&refused), [["unpin", "lib"]], "{refused}");
    let warned = text(&world.ferro(&["outdated"]).stderr);
    let commands = proposed(&warned);
    assert_eq!(commands.len(), 2, "{warned}");
    for command in commands {
        world.ok(&command);
    }
    assert!(world.ok(&["list", "--versions"]).contains("2.0.0"));

    // The version installed, when the newest cannot be.
    let world = World::new();
    world.publish("lib", "1.0.0", &[]);
    let app = world.publish("app", "1.0.0", &["lib"]);
    world.ok(&["install", "app"]);
    world.ok(&["pin", "lib"]);
    std::fs::remove_file(app).unwrap();
    world.publish("app", "2.0.0", &["lib >=2"]);
    let files = world.home().join("packages/app/1.0.0");
    for command in ["doctor", "audit"] {
        std::fs::remove_dir_all(&files).unwrap();
        let output = world.ferro(&[command]);
        let said = text(&output.stdout);
        let force = vec!["install", "--force", "app@1.0.0"];
        assert!(proposed(&said).contains(&force), "{said}");
        world.ok(&force);
        assert!(files.is_dir());
    }
    // An older FERRO did not keep its formula: only another version is left.
    world.ok(&["unpin", "lib"]);
    world.publish("lib", "2.0.0", &[]);
    let database = rusqlite::Connection::open(world.home().join("db/ferro.sqlite")).unwrap();
    let forget = "UPDATE installed SET formula = NULL WHERE name = 'app'";
    assert_eq!(database.execute(forget, []).unwrap(), 1);
    drop(database);
    std::fs::remove_dir_all(&files).unwrap();
    let said = text(&world.ferro(&["audit"]).stdout);
    assert!(said.contains("nothing has 1.0.0 any more"), "{said}");
    let force = vec!["install", "--force", "app"];
    assert!(proposed(&said).contains(&force), "{said}");
    world.ok(&force);
    assert!(world.home().join("packages/app/2.0.0").is_dir());

    // A formula that cannot be used, then a name that several registries have.
    let root = world.dir.path();
    publish_tool(&world.server, root, "mine", "odd", "1.0.0", &[]);
    world.ok(&["tap", "add", "mine", root.join("mine").to_str().unwrap()]);
    world.ok(&["install", "odd"]);
    let odd = root.join("mine/formulas/odd/odd-1.0.0.toml");
    let text_of_odd = std::fs::read_to_string(&odd).unwrap();
    std::fs::write(&odd, "nonsense").unwrap();
    let warned = text(&world.ferro(&["outdated"]).stderr);
    let info = vec!["tap", "info", "mine"];
    assert!(proposed(&warned).contains(&info), "{warned}");
    assert!(world.ok(&info).contains("odd-1.0.0.toml"));
    std::fs::write(&odd, text_of_odd).unwrap();
    world.publish("odd", "3.0.0", &[]);
    let conflict = text(&world.ferro(&["conflict", "odd"]).stdout);
    let force = vec!["install", "--force", "test/odd"];
    assert!(proposed(&conflict).contains(&force), "{conflict}");
    world.ok(&force);
    assert!(world.ok(&["list", "--versions"]).contains("3.0.0"));

    // A version beside whose files are gone.
    world.publish("tool", "1.0.0", &[]);
    world.publish("tool", "2.0.0", &[]);
    world.ok(&["install", "tool"]);
    world.ok(&["install", "tool@1.0.0", "--side-by-side"]);
    std::fs::remove_dir_all(world.home().join("packages/tool/1.0.0")).unwrap();
    let refused = world.fails(&["switch", "tool", "1.0.0"]);
    assert_eq!(proposed(&refused).len(), 2, "{refused}");
    for command in proposed(&refused) {
        world.ok(&command);
    }
    world.ok(&["switch", "tool", "1.0.0"]);
}

/// The official registry is not always the one built into ferro.
#[test]
fn where_an_official_formula_comes_from_is_not_made_up() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.ok(&["install", "tool"]);
    let database = rusqlite::Connection::open(world.home().join("db/ferro.sqlite")).unwrap();
    let official = "UPDATE installed SET registry = 'official'";
    database.execute(official, []).unwrap();
    drop(database);
    let info = world.ok(&["audit", "tool"]);
    assert!(info.contains("official, precompiled, from"), "{info}");
    assert!(!info.contains("built into"), "{info}");
}

#[test]
fn autoremove_cleanup_and_cache() {
    let world = World::new();
    world.publish("app", "1.0.0", &["library"]);
    world.publish("library", "1.0.0", &[]);
    world.ok(&["install", "app"]);
    assert!(world.ok(&["autoremove"]).contains("No unused dependency."));
    world.ok(&["uninstall", "app"]);
    assert!(
        world
            .ok(&["autoremove", "--dry-run"])
            .contains("library 1.0.0")
    );
    assert!(world.ok(&["autoremove"]).contains("1 package removed."));
    assert_eq!(world.ok(&["list"]), "");

    let info = world.ok(&["cache", "info"]);
    assert!(info.starts_with("2 artifact(s)"), "{info}");
    // What a rollback of the removals would install again is kept, and says so.
    let list = world.ok(&["cache", "list"]);
    assert_eq!(list.matches("(rollback)").count(), 2, "{list}");
    assert_eq!(list.matches("unused").count(), 0, "{list}");
    assert!(
        world
            .ok(&["cleanup", "--dry-run"])
            .contains("Nothing to clean up.")
    );
    world.ok(&["install", "app"]);
    assert_eq!(world.ok(&["cache", "list"]).matches("unused").count(), 0);

    std::fs::write(world.home().join("downloads/x.part"), "partial").unwrap();
    let preview = world.ok(&["cleanup", "--dry-run"]);
    assert!(
        preview.contains("1 unfinished download(s) would be removed"),
        "{preview}"
    );
    let done = world.json(&["cleanup"]);
    assert_eq!(done["cleanup"]["partial_downloads"], 1);
    assert_eq!(done["cleanup"]["cache_files"], 0);
    assert!(world.ok(&["cleanup"]).contains("Nothing to clean up."));
    assert!(
        world
            .ok(&["cleanup", "--all"])
            .contains("2 cached artifact(s) removed")
    );
    assert_eq!(world.json(&["cache", "info"])["files"], 0);
    world.ok(&["uninstall", "app", "library"]);
    world.ok(&["install", "app"]);
    assert!(
        world
            .ok(&["cache", "clear"])
            .contains("2 artifact(s) removed")
    );
}

/// The catalog published must be signed by the CI of FERRO: here, only what happens
/// without one can be tried (`scripts/catalog-check.sh` does the rest, in the CI).
#[test]
fn the_official_catalog_is_asked_for_only_as_the_settings_say() {
    let world = World::new();
    let update = || {
        let output = Command::new(env!("CARGO_BIN_EXE_ferro"))
            .arg("update")
            .env("FERRO_HOME", world.home())
            .env("FERRO_HOMEBREW", "0")
            .env("FERRO_DOWNLOAD_URL", world.server.url("/dl"))
            .output()
            .expect("ferro runs");
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout)
    };
    let announced = "/dl/ferro-catalog.tar.gz.json";
    // Not built by the CI: it does not know how old its own is.
    update();
    world.ok(&["config", "set", "registry.official", "embedded"]);
    update();
    assert_eq!(world.server.asked(), Vec::<String>::new());

    world.ok(&["config", "set", "registry.official", "published"]);
    let none = update();
    assert!(!none.contains("not refreshed"), "{none}");
    assert_eq!(world.server.hits(announced), 1);
    // No name, no identifier: what any download says.
    let sent = world.server.asked_with(announced, "user-agent");
    assert_eq!(sent, [format!("ferro/{}", env!("CARGO_PKG_VERSION"))]);
    assert!(world.server.asked_with(announced, "cookie").is_empty());

    // What cannot be used never makes the command fail.
    let digest = "0".repeat(64);
    let json = format!("{{\"version\": 7, \"sha256\": \"{digest}\"}}");
    world.server.serve(announced, json);
    let refused = update();
    assert!(
        refused.contains("not refreshed, the one here stays"),
        "{refused}"
    );
    let info = world.ok(&["tap", "info", "official"]);
    assert!(info.contains("part of the ferro binary"), "{info}");
    let verified = world.ok(&["tap", "verify", "official"]);
    assert!(verified.contains("embedded in ferro is used"), "{verified}");
}

#[test]
fn registries_are_added_refreshed_and_removed() {
    let world = World::new();
    // A directory of formulas, outside FERRO.
    let mine = world.dir.path().join("formulas-of-mine");
    publish_tool(
        &world.server,
        world.dir.path(),
        "formulas-of-mine",
        "tool",
        "1.0.0",
        &[],
    );

    assert!(
        world
            .ok(&["update"])
            .contains("Only the official registry is used")
    );
    let added = world.ok(&["tap", "add", "mine", mine.to_str().unwrap()]);
    assert!(
        added.contains("✓ mine         added, 1 formula(s)"),
        "{added}"
    );
    let list = world.ok(&["tap", "list"]);
    assert!(list.starts_with("official       embedded"), "{list}");
    assert!(
        list.contains("mine           local       1 formula(s)"),
        "{list}"
    );
    assert_eq!(world.json(&["tap", "list"])[1]["tap"]["kind"], "local");

    world.ok(&["install", "mine/tool"]);
    let info = world.ok(&["tap", "info", "mine"]);
    assert!(
        info.contains("Installed:     tool") && info.contains("Kind:          local"),
        "{info}"
    );

    publish_tool(
        &world.server,
        world.dir.path(),
        "formulas-of-mine",
        "tool",
        "2.0.0",
        &[],
    );
    let updated = world.ok(&["update"]);
    assert!(updated.contains("✓ mine         2 formula(s)"), "{updated}");
    assert!(
        updated.contains("1 package(s) can be upgraded"),
        "{updated}"
    );

    assert!(
        world
            .fails(&["tap", "remove", "mine"])
            .contains("still used by tool")
    );
    assert!(
        world
            .fails(&["tap", "remove", "official"])
            .contains("cannot be removed")
    );
    assert!(
        world
            .fails(&["tap", "add", "mine", mine.to_str().unwrap()])
            .contains("already a registry")
    );
    assert!(
        world
            .fails(&["tap", "add", "x", "http://example.org/r.git"])
            .contains("not secure")
    );
    assert!(
        world
            .fails(&["tap", "info", "nope"])
            .contains("no registry named `nope`")
    );
    world.ok(&["tap", "remove", "mine", "--force"]);
    assert!(mine.is_dir());
    assert!(!world.ok(&["tap", "list"]).contains("mine"));
}

#[test]
fn operations_are_rolled_back() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.ok(&["install", "tool"]);
    world.publish("tool", "2.0.0", &[]);
    world.ok(&["upgrade"]);
    assert_eq!(world.run_installed("tool"), "tool 2.0.0");

    let preview = world.ok(&["rollback", "--dry-run"]);
    assert!(
        preview.contains("Undoing #2: install tool 2.0.0"),
        "{preview}"
    );
    assert!(
        preview.contains("install tool 1.0.0 again, replacing 2.0.0"),
        "{preview}"
    );
    assert_eq!(
        world.run_installed("tool"),
        "tool 2.0.0",
        "a dry run changes nothing"
    );

    let done = world.ok(&["rollback"]);
    assert!(
        done.contains("✓ tool         1.0.0 restored") && done.contains("Operation #2 undone."),
        "{done}"
    );
    assert_eq!(world.run_installed("tool"), "tool 1.0.0");

    let history = world.ok(&["history"]);
    assert!(
        history.contains("install   tool 2.0.0 (was 1.0.0)  done  rolled back by #3"),
        "{history}"
    );
    assert!(
        history.contains("install   tool 1.0.0 (was 2.0.0)  done  rollback of #2"),
        "{history}"
    );
    let json = world.json(&["history", "--limit", "1"]);
    assert_eq!(json[0]["reverts"], 2);

    let undone = world.json(&["rollback"]);
    assert_eq!(undone["action"]["uninstall"]["name"], "tool");
    assert_eq!(world.ok(&["list"]), "");
    assert!(world.fails(&["rollback"]).contains("nothing to roll back"));
    assert!(
        world
            .fails(&["rollback", "--transaction", "2"])
            .contains("already rolled back by #3")
    );
    assert!(
        world
            .fails(&["rollback", "--transaction", "99"])
            .contains("no operation #99")
    );
}

#[test]
fn version_requirements_and_conflicts() {
    let world = World::new();
    world.publish("shared", "1.0.0", &[]);
    world.publish("shared", "2.0.0", &[]);
    world.publish("old", "1.0.0", &["shared <2"]);
    world.publish("new", "1.0.0", &["shared >=2"]);

    let plan = world.ok(&["install", "old", "--dry-run"]);
    assert!(plan.contains("shared 1.0.0 (test), dependency"), "{plan}");
    assert!(
        world
            .ok(&["info", "old"])
            .contains("Dependencies:  shared <2")
    );

    let error = world.fails(&["install", "old", "new"]);
    assert!(
        error.contains("no version of shared satisfies every requirement"),
        "{error}"
    );
    assert!(
        error.contains("old 1.0.0 needs <2") && error.contains("new 1.0.0 needs >=2"),
        "{error}"
    );
    assert!(error.contains("available: 2.0.0, 1.0.0"), "{error}");
    assert_eq!(world.ok(&["list"]), "", "nothing was installed");

    world.ok(&["install", "old"]);
    let error = world.fails(&["install", "new"]);
    assert!(error.contains("old 1.0.0 (installed) needs <2"), "{error}");
}

#[test]
fn a_package_is_built_twice_and_compared() {
    let world = World::new();
    let registry = world.home().join("registries/test");
    let publish = |name: &str, script: &str| {
        let script = format!("echo '#!/bin/sh' > {name}\n{script}\n");
        ferro_testkit::publish_source(
            &world.server,
            &registry,
            (name, "1.0.0"),
            &[(ferro_testkit::Entry::file("build.sh", &script), 0)],
            "system = \"custom\"\ncommand = \"sh build.sh\"",
            &[name, "data"],
        );
    };
    publish("steady", "echo same > data");
    publish("dated", "date +%H:%M:%S > data");
    publish("broken", "exit 3");
    publish(
        "jobs",
        "case $MAKEFLAGS in *j1) echo one;; *) echo more;; esac > data",
    );
    world.ok(&["config", "set", "build.sandbox", "auto"]);
    let output = world.ferro(&["reproduce", "--yes"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output.stderr).contains("<PACKAGES>"));

    // Shown and accepted first, like any build.
    let refused = world.fails(&["reproduce", "steady"]);
    assert!(refused.contains("$ sh build.sh"), "{refused}");
    assert!(refused.contains("--yes"), "{refused}");

    let same = world.ok(&["reproduce", "steady", "--yes"]);
    assert!(same.contains("steady 1.0.0 is reproducible"), "{same}");
    assert!(!same.contains("built with:"), "{same}");
    assert_eq!(world.ok(&["list"]), "");
    world.ok(&["install", "steady", "--yes"]);
    let same = world.ok(&["reproduce", "steady", "--yes"]);
    assert!(
        same.contains("the installed steady 1.0.0 is what this source gives"),
        "{same}"
    );

    // In quarantine: that is said, and not that its source gives something else.
    world.ok(&["quarantine", "steady", "--reason", "a trial"]);
    let output = world.ferro(&["reproduce", "steady", "--yes"]);
    assert_eq!(output.status.code(), Some(1));
    let shown = text(&output.stdout);
    assert!(
        shown.contains("the installed steady 1.0.0 is in quarantine")
            && shown.contains("its content is what this source gives")
            && !shown.contains("not what this source gives"),
        "{shown}"
    );
    world.ok(&["quarantine", "restore", "steady"]);

    let output = world.ferro(&["reproduce", "dated", "--yes"]);
    assert_eq!(output.status.code(), Some(1));
    let shown = text(&output.stdout);
    assert!(
        shown.contains("dated 1.0.0 is not reproducible")
            && shown.contains("because of the time of its build: nothing else differs")
            && shown.contains("built with:"),
        "{shown}"
    );
    let output = world.ferro(&["reproduce", "steady", "dated", "--yes", "--json"]);
    let reports: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reports[0]["reproducible"], true);
    assert_eq!(reports[0]["installed"]["verdict"], "same");
    assert_eq!(reports[0]["installed"]["quarantined"], false);
    assert_eq!(reports[1]["differences"][0]["kind"], "content");
    assert_eq!(reports[1]["differences"][0]["causes"][0], "time");
    assert!(reports[1]["made_with"]["system"].is_string());

    // A build that fails does not take away what was proved before it.
    let output = world.ferro(&["reproduce", "steady", "broken", "--yes", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let reports: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reports.as_array().unwrap().len(), 1);
    assert_eq!(reports[0]["name"], "steady");
    assert!(text(&output.stderr).contains("the build failed"));

    // The number of jobs is said to have changed. Then its content is, by hand, for what a
    // new build gives: not its permissions.
    world.ok(&["config", "set", "build.jobs", "1"]);
    world.ok(&["install", "jobs", "--yes"]);
    world.ok(&["config", "set", "build.jobs", "4"]);
    let shown = text(&world.ferro(&["reproduce", "jobs", "--yes"]).stdout);
    assert!(shown.contains("parallel jobs: 1 → 4"), "{shown}");
    assert!(!shown.contains("of both builds is the same"), "{shown}");
    let data = world.home().join("packages/jobs/1.0.0/data");
    std::fs::write(data, "more\n").unwrap();
    let shown = text(&world.ferro(&["reproduce", "jobs", "--yes"]).stdout);
    assert!(
        shown.contains("its content was changed after it was installed"),
        "{shown}"
    );
    assert!(!shown.contains("only permissions"), "{shown}");
}

#[test]
fn builds_from_source_are_shown_and_accepted() {
    let world = World::new();
    ferro_testkit::publish_source_tool(
        &world.server,
        &world.home().join("registries"),
        "test",
        "maker",
        "1.0.0",
    );

    // Builds are isolated unless told otherwise: where they cannot be, nothing is
    // built until the user accepts builds without isolation.
    let isolated = ferro_core::Isolation::detect().is_ok();
    if !isolated {
        let refused = world.fails(&["install", "maker", "--yes"]);
        assert!(
            refused.contains("builds are isolated") && refused.contains("build.sandbox auto"),
            "{refused}"
        );
        assert_eq!(world.ok(&["list"]), "");
        world.ok(&["config", "set", "build.sandbox", "auto"]);
    }
    let preview = world.ferro(&["install", "maker", "--dry-run"]);
    assert!(preview.status.success());
    assert!(text(&preview.stdout).contains("maker 1.0.0 (test), built from source"));
    let notice = text(&preview.stderr);
    let expected = if isolated {
        "isolated with"
    } else {
        "without a sandbox"
    };
    assert!(
        notice.contains(expected) && notice.contains("$ make -j "),
        "{notice}"
    );

    // No terminal to ask, no --yes: nothing is built, nothing is installed.
    let refused = world.fails(&["install", "maker"]);
    assert!(
        refused.contains("not accepted") && refused.contains("--yes"),
        "{refused}"
    );
    assert_eq!(world.ok(&["list"]), "");

    let done = world.ok(&["install", "maker", "--yes"]);
    assert!(done.contains("Building maker from source..."), "{done}");
    assert_eq!(world.run_installed("maker"), "maker 1.0.0 built");
    assert!(world.home().join("logs/build-maker-1.0.0.log").is_file());
    assert!(world.ok(&["doctor"]).contains("build tools"));
    let log = std::fs::read_to_string(world.home().join("logs/build-maker-1.0.0.log")).unwrap();
    assert_eq!(log.contains("# isolated with"), isolated, "{log}");
    assert!(world.ok(&["doctor"]).contains("build isolation"));

    // Isolation turned off: said so, and built all the same.
    world.ok(&["config", "set", "build.sandbox", "off"]);
    let notice = text(
        &world
            .ferro(&["install", "maker", "--force", "--dry-run"])
            .stderr,
    );
    assert!(notice.contains("without a sandbox"), "{notice}");
    world.ok(&["config", "set", "build.sandbox", "required"]);
    if !isolated {
        assert!(
            world
                .fails(&["install", "maker", "--force", "--yes"])
                .contains("builds are isolated")
        );
    }
    world.ok(&["config", "set", "build.sandbox", "auto"]);

    world.publish("binary-only", "1.0.0", &[]);
    world.ok(&["config", "set", "build.enabled", "false"]);
    world.ok(&["uninstall", "maker"]);
    assert!(
        world
            .fails(&["install", "maker", "--yes"])
            .contains("turned off")
    );
    assert!(
        world
            .fails(&["install", "binary-only", "--build-from-source", "--dry-run"])
            .contains("cannot be built")
    );
}

#[test]
fn registries_are_signed_and_verified() {
    let world = World::new();
    // A registry of one's own, published as a directory.
    let registry = world.dir.path().join("published");
    ferro_testkit::publish_tool(
        &world.server,
        world.dir.path(),
        "published",
        "signed-tool",
        "1.0.0",
        &[],
    );
    let key = world.dir.path().join("signing.key");
    let key_arg = key.to_str().unwrap();

    let created = world.ok(&["key", "generate", key_arg]);
    assert!(created.contains("keep this file secret"), "{created}");
    let public = created.lines().last().unwrap().to_owned();
    assert!(public.starts_with("ed25519:"), "{public}");
    assert_eq!(world.ok(&["key", "public", key_arg]).trim(), public);
    assert!(
        world
            .fails(&["key", "generate", key_arg])
            .contains("already exists")
    );
    assert!(!std::fs::read_to_string(&key).unwrap().is_empty());

    let directory = registry.to_str().unwrap();
    let signed = world.json(&["tap", "sign", directory, "--key", key_arg, "--days", "30"]);
    assert_eq!(
        (signed["version"].as_u64(), signed["files"].as_u64()),
        (Some(1), Some(1))
    );
    assert!(registry.join("ferro-registry.sig").is_file());

    // Added with another key: refused.
    let stranger = world.dir.path().join("stranger.key");
    let other = world.ok(&["key", "generate", stranger.to_str().unwrap()]);
    let other = other.lines().last().unwrap();
    let refused = world.fails(&["tap", "add", "mine", directory, "--key", other]);
    assert!(
        refused.contains("cannot be trusted") && refused.contains("does not match"),
        "{refused}"
    );

    let added = world.ok(&["tap", "add", "mine", directory, "--key", &public]);
    assert!(added.contains("signed (version 1"), "{added}");
    assert!(world.ok(&["tap", "list"]).contains("(signed)"));
    assert!(
        world
            .ok(&["tap", "verify", "mine"])
            .contains("version 1, 1 file(s)")
    );
    world.ok(&["install", "signed-tool"]);
    assert!(world.ok(&["doctor"]).contains("1 signed registry verified"));

    // Changed after the signing: the registry is no longer used.
    let formula = registry.join("formulas/signed-tool/signed-tool-1.0.0.toml");
    let original = std::fs::read_to_string(&formula).unwrap();
    std::fs::write(&formula, format!("{original}\n# changed\n")).unwrap();
    assert!(
        world
            .fails(&["tap", "verify", "mine"])
            .contains("was changed")
    );
    assert!(world.ok(&["tap", "info", "mine"]).contains("INVALID"));
    let doctor = world.ferro(&["doctor"]);
    assert_eq!(doctor.status.code(), Some(1));
    assert!(text(&doctor.stdout).contains("the signature fails"));
    assert!(
        world
            .fails(&["info", "mine/signed-tool"])
            .contains("signed-tool")
    );

    // Signed again: version 2, trusted again.
    world.ok(&["tap", "sign", directory, "--key", key_arg]);
    assert!(world.ok(&["tap", "verify", "mine"]).contains("version 2"));

    world.ok(&["config", "set", "security.require_signatures", "true"]);
    let plain = world.dir.path().join("plain");
    std::fs::create_dir_all(plain.join("formulas")).unwrap();
    assert!(
        world
            .fails(&["tap", "add", "plain", plain.to_str().unwrap()])
            .contains("require_signatures")
    );
}

/// A key delegated `tool` publishes, in `formulas/tool/`, formulas named otherwise.
#[test]
fn a_delegated_key_publishes_only_its_packages() {
    let world = World::new();
    let root = world.dir.path().join("root.key");
    let team = world.dir.path().join("team.key");
    let key = |file: &Path| {
        let printed = world.ok(&["key", "generate", file.to_str().unwrap()]);
        printed.lines().last().unwrap().to_owned()
    };
    let (root_public, team_public) = (key(&root), key(&team));
    let (root, team_arg) = (root.to_str().unwrap(), team.to_str().unwrap());
    // Two registries have `other`; in the first one, `tool` is delegated.
    let publish = |registry: &str, name: &str, version: &str| {
        publish_tool(
            &world.server,
            world.dir.path(),
            registry,
            name,
            version,
            &[],
        )
    };
    publish("d", "tool", "1.0.0");
    publish("d", "other", "1.0.0");
    publish("e", "other", "1.0.0");
    let d = world.dir.path().join("d");
    let e = world.dir.path().join("e");
    let (d_arg, e_arg) = (d.to_str().unwrap(), e.to_str().unwrap());
    world.ok(&[
        "tap",
        "delegate",
        d_arg,
        "team",
        "--to",
        &team_public,
        "--packages",
        "tool",
        "--key",
        root,
    ]);
    world.ok(&[
        "tap",
        "sign",
        d_arg,
        "--key",
        team_arg,
        "--delegation",
        "team",
    ]);
    world.ok(&["tap", "sign", e_arg, "--key", root]);
    for (name, directory) in [("d", d_arg), ("e", e_arg)] {
        world.ok(&["tap", "add", name, directory, "--key", &root_public]);
    }
    // A bundle made before: it names what the registry must have.
    world.ok(&["install", "d/other"]);
    let bundle = world.dir.path().join("before.toml");
    world.ok(&["bundle", "export", bundle.to_str().unwrap()]);

    // The attack: a newer `other`, a package of its own, and `tool` needing it.
    let into = |name: &str, version: &str| {
        let from = publish("elsewhere", name, version);
        let file = format!("formulas/tool/{name}-{version}.toml");
        std::fs::copy(from, d.join(&file)).unwrap();
        file
    };
    let files = [into("other", "9.9.9"), into("evil", "1.0.0")];
    publish_tool(
        &world.server,
        world.dir.path(),
        "d",
        "tool",
        "2.0.0",
        &["evil"],
    );
    let mut listed: Vec<&str> = files.iter().map(String::as_str).collect();
    listed.push("formulas/tool/tool-2.0.0.toml");
    ferro_testkit::sign_by_hand(&d, "team", &team, &listed);

    let refused = world.fails(&[
        "tap",
        "sign",
        d_arg,
        "--key",
        team_arg,
        "--delegation",
        "team",
    ]);
    assert!(
        refused.contains("2 files are not valid, nothing was written")
            && refused.contains(
                "other-9.9.9.toml is the formula of `other`: it belongs in formulas/other/"
            ),
        "{refused}"
    );

    // The registry verifies, and is used without them.
    world.ok(&["tap", "verify", "d"]);
    for name in ["evil", "d/evil"] {
        let refused = world.fails(&["install", name]);
        assert!(refused.contains("no package named `evil`"), "{refused}");
    }
    let info = world.json(&["tap", "info", "d"]);
    assert_eq!(info["formulas"], 3, "{info}");
    let warnings = info["warnings"].to_string();
    assert!(
        warnings.contains(
            "other-9.9.9.toml is not used: it is the formula of `other` in the directory of `tool`"
        ) && warnings.contains("evil-1.0.0.toml is not used"),
        "{warnings}"
    );
    let said = text(&world.ferro(&["outdated"]).stderr);
    assert!(
        said.contains("Its maintainer has to move it to formulas/other/ and sign again"),
        "{said}"
    );
    let update = world.json(&["update", "d"]);
    assert_eq!(update[0]["formulas"], 3, "{update}");

    for beside in [&[][..], &["--side-by-side"]] {
        let refused = world.fails(&[&["install", "d/other@9.9.9"], beside].concat());
        assert!(refused.contains("no version matching `9.9.9`"), "{refused}");
    }
    assert!(world.fails(&["install", "d/tool@2"]).contains("evil"));
    assert!(world.fails(&["info", "evil"]).contains("evil"));
    let found = world.json(&["search", "other"]);
    assert_eq!(found[0]["name"], "other");
    assert!(!found.to_string().contains("9.9.9"), "{found}");
    assert_eq!(world.json(&["search", "evil"]).as_array().unwrap().len(), 0);
    // `other` is still the one of the registry's keys, for an upgrade, for the user who
    // has to choose, and for a bundle.
    world.ok(&["upgrade"]);
    assert_eq!(world.run_installed("other"), "other 1.0.0");
    world.ok(&["uninstall", "other"]);
    let refused = world.fails(&["install", "other"]);
    assert!(refused.contains("several registries"), "{refused}");
    world.ok(&["install", "d/other"]);
    assert_eq!(world.run_installed("other"), "other 1.0.0");
    let forged = std::fs::read_to_string(&bundle)
        .unwrap()
        .replace("\"1.0.0\"", "\"9.9.9\"");
    std::fs::write(&bundle, forged).unwrap();
    let refused = world.fails(&["bundle", "import", bundle.to_str().unwrap()]);
    assert!(refused.contains("no such version"), "{refused}");
    // And what is delegated is installed, under the delegated key.
    world.ok(&["install", "d/tool@1"]);
    assert_eq!(world.run_installed("tool"), "tool 1.0.0");
    let audit = world.json(&["audit", "tool"]).to_string();
    assert!(
        audit.contains(&format!(
            "{team_public} (delegation `team` of {root_public})"
        )),
        "{audit}"
    );

    // Without a key, or without a delegation, there is nothing to get round: used as it
    // always was.
    for signed in [false, true] {
        let (registry, name) = if signed {
            ("whole", "odd2")
        } else {
            ("plain", "odd")
        };
        let odd = publish("elsewhere", name, "1.0.0");
        let directory = world.dir.path().join(registry);
        std::fs::create_dir_all(directory.join("formulas/box")).unwrap();
        std::fs::copy(odd, directory.join("formulas/box/odd.toml")).unwrap();
        let directory = directory.to_str().unwrap();
        let mut add = vec!["tap", "add", registry, directory];
        if signed {
            let output = world.ferro(&["tap", "sign", directory, "--key", root]);
            assert!(output.status.success());
            let said = text(&output.stderr);
            assert!(
                said.contains("formulas/box/odd.toml is the formula of `odd2`: it belongs in formulas/odd2/. It is used as long as the registry delegates no package"),
                "{said}"
            );
            add.extend(["--key", &root_public]);
        }
        world.ok(&add);
        let output = world.ferro(&["install", name]);
        assert!(output.status.success());
        assert!(!text(&output.stderr).contains("odd.toml"));
        assert_eq!(world.run_installed(name), format!("{name} 1.0.0"));
        assert_eq!(world.json(&["update", registry])[0]["formulas"], 1);
        let info = world.json(&["tap", "info", registry]);
        assert_eq!(info["formulas"], 1, "{info}");
        assert_eq!(info["warnings"].as_array().unwrap().len(), 0, "{info}");
        assert_eq!(
            world.json(&["audit", name])[0]["notes"],
            serde_json::json!([])
        );
    }
}

/// A delegation to two keys that both have to sign: the second one adds its signature.
#[test]
fn a_delegation_is_signed_with_several_keys() {
    let world = World::new();
    let file = |name: &str| world.dir.path().join(format!("{name}.key"));
    let files = ["root", "ana", "bob"].map(file);
    let [root, ana, bob] = files.each_ref().map(|file| file.to_str().unwrap());
    let [root_public, ana_public, bob_public] = [root, ana, bob].map(|file| {
        let printed = world.ok(&["key", "generate", file]);
        printed.lines().last().unwrap().to_owned()
    });
    publish_tool(&world.server, world.dir.path(), "d", "libz", "1.0.0", &[]);
    let directory = world.dir.path().join("d");
    let d = directory.to_str().unwrap();
    let mut delegate = vec!["tap", "delegate", d, "team", "--packages", "lib*"];
    delegate.extend(["--to", &ana_public, "--to", &bob_public, "--threshold", "2"]);
    delegate.extend(["--key", root]);
    world.ok(&delegate);
    let sign = ["tap", "sign", d, "--delegation", "team", "--key"];
    world.ok(&[&sign[..], &[ana]].concat());
    let add = ["tap", "add", "d", d, "--key", &root_public];
    let refused = world.fails(&add);
    assert!(refused.contains("1 of the keys"), "{refused}");

    let manifest = directory.join("delegations/team.toml");
    let before = std::fs::read_to_string(&manifest).unwrap();
    let signed = world.ok(&[&sign[..], &[bob, "--add"]].concat());
    assert!(
        signed.contains(&bob_public) && signed.contains("version 1"),
        "{signed}"
    );
    assert_eq!(std::fs::read_to_string(&manifest).unwrap(), before);
    world.ok(&add);
    world.ok(&["install", "libz"]);
    assert_eq!(world.run_installed("libz"), "libz 1.0.0");
    // Once each, and only the keys it is delegated to.
    for key in [bob, root] {
        world.fails(&[&sign[..], &[key, "--add"]].concat());
    }
}

#[test]
fn audit_checks_installed_files() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    assert!(world.ok(&["audit"]).contains("No package is installed"));
    world.ok(&["install", "tool"]);
    let audit = world.ok(&["audit"]);
    assert!(
        audit.contains("✓ tool") && audit.contains("test (unsigned), precompiled"),
        "{audit}"
    );
    assert!(world.ok(&["info", "tool"]).contains("Provenance:"));
    let report = world.json(&["audit", "tool"]);
    assert_eq!(report[0]["status"], "ok");
    assert_eq!(report[0]["provenance"]["registry"], "test");

    let package = world.home().join("packages/tool/1.0.0");
    std::fs::write(package.join("planted"), "x").unwrap();
    let output = world.ferro(&["audit"]);
    assert_eq!(output.status.code(), Some(1));
    let printed = text(&output.stdout);
    assert!(
        printed.contains("not installed by FERRO: planted"),
        "{printed}"
    );
    assert!(world.fails(&["audit", "nothing"]).contains("nothing"));
}

#[test]
fn trust_policies_and_key_rotation() {
    let world = World::new();
    let registry = world.dir.path().join("mine");
    ferro_testkit::publish_tool(
        &world.server,
        world.dir.path(),
        "mine",
        "tool",
        "1.0.0",
        &[],
    );
    let directory = registry.to_str().unwrap();
    world.ok(&["tap", "add", "mine", directory]);

    let policy = world.ok(&["tap", "policy", "mine"]);
    assert!(
        policy.contains("any HTTPS host") && policy.contains("allowed"),
        "{policy}"
    );
    let policy = world.json(&[
        "tap",
        "policy",
        "mine",
        "--builds",
        "deny",
        "--hosts",
        "example.org,github.com",
    ]);
    assert_eq!(policy["allow_builds"], false);
    assert_eq!(policy["hosts"][1], "github.com");
    assert!(
        world
            .ok(&["tap", "info", "mine"])
            .contains("builds denied, artifacts from example.org, github.com")
    );
    let refused = world.fails(&["install", "tool"]);
    assert!(refused.contains("not on a host the policy"), "{refused}");
    world.ok(&["tap", "policy", "mine", "--hosts", "any"]);
    world.ok(&["install", "tool"]);

    // A key given afterwards: the registry must verify with it.
    let key = world.dir.path().join("signing.key");
    let public = world.ok(&["key", "generate", key.to_str().unwrap()]);
    let public = public.lines().last().unwrap();
    assert!(
        world
            .fails(&["tap", "key", "mine", public])
            .contains("cannot be trusted")
    );
    world.ok(&["tap", "sign", directory, "--key", key.to_str().unwrap()]);
    assert!(
        world
            .ok(&["tap", "key", "mine", public])
            .contains("now signed with")
    );
    assert!(world.ok(&["tap", "list"]).contains("(signed)"));
    assert!(
        world
            .ok(&["tap", "key", "mine", "--remove"])
            .contains("no longer signed")
    );
}

#[test]
fn a_portable_bundle_says_what_it_leaves_out() {
    let world = World::new();
    // A package of Homebrew, in the prefix.
    let keg = world.home().join("Cellar/brewed/1.0");
    std::fs::create_dir_all(&keg).unwrap();
    std::fs::write(keg.join("INSTALL_RECEIPT.json"), "{}").unwrap();
    let file = world.home().join("env.tar.gz");
    let pack = |json: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(["bundle", "pack", "-o", file.to_str().unwrap()])
            .args(json.then_some("--json"))
            .env("FERRO_HOME", world.home())
            .env("FERRO_HOMEBREW", "1");
        command.output().unwrap()
    };
    world.ok(&[
        "config",
        "set",
        "homebrew.prefix",
        world.home().to_str().unwrap(),
    ]);
    let packed = pack(false);
    assert!(packed.status.success(), "{}", text(&packed.stderr));
    let said = text(&packed.stderr);
    assert!(
        said.contains("1 package(s) of Homebrew are not in it") && said.contains(": brewed"),
        "{said}"
    );
    assert!(said.contains("it holds no package"), "{said}");
    assert!(!text(&packed.stdout).contains("installs it, without a network"));
    let packed: Value = serde_json::from_slice(&pack(true).stdout).unwrap();
    assert_eq!(packed["left_out"], serde_json::json!(["brewed"]));
}

/// A bundle, a snapshot file and a saved profile name a registry: nobody has to believe them.
#[test]
fn a_file_that_names_a_registry_is_not_believed() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.ok(&["install", "tool"]);
    // The formula of nobody, said to be one of the official registry.
    let exported = world.ok(&["bundle", "export", "-"]);
    let mut bundle = ferro_core::Bundle::parse(&exported, "test").unwrap();
    let kept = world
        .home()
        .join("registries/test/formulas/tool/tool-1.0.0.toml");
    bundle.packages[0].registry = "official".to_owned();
    bundle.packages[0].formula = Some(std::fs::read_to_string(&kept).unwrap());
    let forged = bundle.to_toml();
    world.ok(&["uninstall", "tool"]);
    let file = world.dir.path().join("forged.toml");
    std::fs::write(&file, &forged).unwrap();
    std::fs::create_dir_all(world.home().join("profiles")).unwrap();
    std::fs::write(world.home().join("profiles/forged.toml"), &forged).unwrap();
    let rules = world.dir.path().join("rules.toml");
    std::fs::write(&rules, "[registries]\nallow = [\"official\"]\n").unwrap();
    world.ok(&["policy", "apply", rules.to_str().unwrap()]);

    let file = file.to_str().unwrap();
    let commands: [&[&str]; 4] = [
        &["bundle", "import", file],
        &["bundle", "sync", file],
        &["snapshot", "restore", "--file", file],
        &["profile", "use", "forged"],
    ];
    for command in commands {
        for dry_run in [&["--dry-run"][..], &[]] {
            let refused = world.fails(&[command, dry_run].concat());
            assert!(
                refused
                    .contains("said to come from registry `official`, and nothing here shows it")
                    && refused.contains("its registry `file` is not allowed by the policy"),
                "{command:?}: {refused}"
            );
        }
        assert_eq!(world.json(&["list"]), serde_json::json!([]));
    }

    // Without a rule against it, it is installed, and called what it is.
    world.ok(&["policy", "clear"]);
    for command in commands {
        for dry_run in [&["--dry-run"][..], &[]] {
            let said = world.ferro(&[command, dry_run].concat());
            assert!(said.status.success(), "{}", text(&said.stderr));
            let warned = text(&said.stderr);
            let told = "warning: nothing here shows that tool comes from registry `official`";
            assert!(warned.contains(told), "{command:?}: {warned}");
        }
        assert_eq!(world.json(&["list"])[0]["registry"], "file");
        world.ok(&["uninstall", "tool"]);
    }
    let said = world.json(&["bundle", "import", file]);
    let note = said["notes"][0].as_str().unwrap();
    assert!(note.contains("installed as from a formula file"), "{said}");
}

#[test]
fn a_bundle_is_exported_compared_and_imported_elsewhere() {
    let world = World::new();
    world.publish("lib", "1.0.0", &[]);
    world.publish("tool", "1.0.0", &["lib"]);
    world.ok(&["install", "tool"]);
    world.ok(&["pin", "tool"]);
    let file = world.dir.path().join("Ferrofile.toml");
    let file_arg = file.to_str().unwrap();
    assert!(
        world
            .ok(&["bundle", "export", file_arg])
            .contains("2 package(s)")
    );
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(
        written.contains("formula_sha256") && written.contains("pinned = true"),
        "{written}"
    );
    assert_eq!(world.ok(&["bundle", "export", "-"]).trim(), written.trim());
    assert!(
        world
            .ok(&["bundle", "diff", file_arg])
            .contains("are those of the bundle")
    );

    // Another home, with the same registries.
    let other = world.dir.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    let copied = Command::new("cp")
        .arg("-R")
        .arg(world.home().join("registries"))
        .arg(other.join("registries"))
        .status()
        .unwrap();
    assert!(copied.success());
    let elsewhere = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ferro"))
            .args(args)
            .env("FERRO_HOME", &other)
            .env("FERRO_HOMEBREW", "0")
            .env("NO_COLOR", "1")
            .output()
            .unwrap()
    };
    let diff = elsewhere(&["bundle", "diff", file_arg]);
    assert_eq!(diff.status.code(), Some(1));
    assert!(
        text(&diff.stdout).contains("+ tool"),
        "{}",
        text(&diff.stdout)
    );
    let dry = elsewhere(&["bundle", "import", file_arg, "--dry-run"]);
    assert!(text(&dry.stdout).contains("Dry run"));
    let imported = elsewhere(&["bundle", "import", file_arg]);
    assert!(imported.status.success(), "{}", text(&imported.stderr));
    assert!(
        text(&imported.stdout).contains("matches the bundle"),
        "{}",
        text(&imported.stdout)
    );
    assert!(elsewhere(&["bundle", "diff", file_arg]).status.success());
    assert!(text(&elsewhere(&["pins"]).stdout).contains("tool"));

    // An extra package: diff says so, sync --prune removes it.
    world.publish("extra", "1.0.0", &[]);
    world.ok(&["install", "extra"]);
    assert!(text(&world.ferro(&["bundle", "diff", file_arg]).stdout).contains("- extra"));
    assert!(
        world
            .ok(&["bundle", "sync", file_arg, "--prune"])
            .contains("removed (not in the bundle)")
    );
    assert!(!world.ok(&["list"]).contains("extra"));
}

#[test]
fn completions_are_printed_for_each_shell() {
    let world = World::new();
    for (shell, marker) in [
        ("bash", "_ferro()"),
        ("zsh", "#compdef ferro"),
        ("fish", "complete -c ferro"),
        ("elvish", "edit:completion:arg-completer[ferro]"),
        ("powershell", "Register-ArgumentCompleter"),
    ] {
        let script = world.ok(&["completions", shell]);
        assert!(
            script.contains(marker),
            "{shell}: {}",
            &script[..script.len().min(200)]
        );
        // The others ask FERRO for the words, each time.
        let asks = script.contains("ferro complete-words");
        assert_eq!(asks, ["bash", "zsh", "fish"].contains(&shell), "{shell}");
        assert!(
            asks || script.contains("bundle") && script.contains("rollback"),
            "{shell}"
        );
        // Those that people do not type.
        for hidden in ["hook-env", "ferro session", "'session", "\"session"] {
            assert!(!script.contains(hidden), "{shell}: {hidden}");
        }
    }
    let output = world.ferro(&["completions", "tcsh"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        world
            .ok(&["completions", "zsh", "--brew"])
            .starts_with("#compdef brew\n")
    );

    // In a shell, the line being typed.
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_ferro"))
        .parent()
        .unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let typed = |line: &str| {
        let script = format!(
            "{}\nCOMP_LINE='{line}'; COMP_POINT=${{#COMP_LINE}}; _ferro; echo \"${{COMPREPLY[*]}}\"",
            world.ok(&["completions", "bash"])
        );
        let output = Command::new("bash")
            .args(["-c", &script])
            .env("PATH", &path)
            .env("HOME", world.dir.path())
            .env("FERRO_HOME", world.home())
            .output()
            .unwrap();
        text(&output.stdout).trim().to_owned()
    };
    assert_eq!(typed("ferro uninst"), "uninstall");
    assert_eq!(typed("ferro brew services sta"), "start");
    assert_eq!(
        typed("ferro brew upgrade --severity "),
        "low medium high critical"
    );
    assert_eq!(typed("ferro install --no-such"), "");
    // No installation is needed.
    assert!(!world.home().exists());
}

#[test]
fn formulas_are_written_checked_and_digested() {
    let world = World::new();
    let file = world.dir.path().join("tool.toml");
    let file_arg = file.to_str().unwrap();
    assert!(
        world
            .ok(&["formula", "new", "tool", "--version", "1.2", "-o", file_arg])
            .contains("REPLACE")
    );
    assert!(
        world
            .fails(&["formula", "new", "tool", "-o", file_arg])
            .contains("tool.toml")
    );
    assert!(
        world
            .fails(&["formula", "new", "Bad Name"])
            .contains("Bad Name")
    );
    let template = std::fs::read_to_string(&file).unwrap();
    assert!(template.contains("version = \"1.2.0\""));

    // Not filled in: refused, with the problems.
    let output = world.ferro(&["formula", "check", file_arg]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        text(&output.stdout).contains("✗"),
        "{}",
        text(&output.stdout)
    );

    // Filled in with a real digest.
    let artifact = world.dir.path().join("tool.tar.gz");
    std::fs::write(&artifact, ferro_testkit::tool_archive("tool", "1.2.0")).unwrap();
    let digest = world.ok(&["formula", "digest", artifact.to_str().unwrap()]);
    let digest = digest.trim();
    assert_eq!(digest.len(), 64);
    let url = world
        .server
        .serve("/tool.tar.gz", std::fs::read(&artifact).unwrap());
    assert_eq!(world.ok(&["formula", "digest", &url]).trim(), digest);
    let filled = template
        .replace("REPLACE: one line saying what tool does", "A tool")
        .replace("REPLACE_WITH_VERIFIED_HASH", digest);
    std::fs::write(&file, filled).unwrap();
    let report = world.ok(&["formula", "check", file_arg]);
    assert!(
        report.contains("tool 1.2.0 is valid") && report.contains("precompiled binary"),
        "{report}"
    );
    let json = world.json(&["formula", "check", file_arg]);
    assert_eq!(json[0]["valid"], true);
    assert_eq!(json[0]["platforms"].as_array().unwrap().len(), 4);

    // In a registry, its directory is the name of the package.
    let formulas = world.dir.path().join("formulas");
    for name in ["tool", "other"] {
        std::fs::create_dir_all(formulas.join(name)).unwrap();
        std::fs::copy(&file, formulas.join(name).join("tool.toml")).unwrap();
    }
    // Another version: two files of the same are a problem of their own.
    let other = std::fs::read_to_string(&file).unwrap();
    let other = other.replace("version = \"1.2.0\"", "version = \"1.1.0\"");
    std::fs::write(formulas.join("other/tool.toml"), other).unwrap();
    // It has to be once the registry delegates packages, and is said before.
    let output = world.ferro_in(&formulas, &["formula", "check", "other/tool.toml"]);
    assert!(output.status.success());
    assert!(text(&output.stdout).contains("tool 1.1.0 is valid"));
    let said = text(&output.stderr);
    assert!(
        said.contains(
            "it belongs in formulas/tool/. It is used as long as the registry delegates no package"
        ),
        "{said}"
    );
    let key = world.dir.path().join("team.key");
    let key = world.ok(&["key", "generate", key.to_str().unwrap()]);
    let key = key.lines().find(|line| line.starts_with("ed25519:"));
    let delegating = format!(
        "schema = 1\nversion = 1\nsigned_at = \"\"\nexpires = \"\"\n[[delegation]]\nname = \"team\"\nkey = \"{}\"\npackages = [\"lib*\"]\n",
        key.unwrap()
    );
    std::fs::write(world.dir.path().join("ferro-registry.toml"), delegating).unwrap();
    world.ok_in(&formulas, &["formula", "check", "tool/tool.toml"]);
    world.ok_in(&formulas.join("tool"), &["formula", "check", "tool.toml"]);
    for (directory, named) in [
        (&formulas, "other/tool.toml"),
        (&formulas, "tool/../other/tool.toml"),
        (&formulas.join("other"), "tool.toml"),
    ] {
        let output = world.ferro_in(directory, &["formula", "check", named]);
        assert_eq!(output.status.code(), Some(1), "{named}");
        let printed = text(&output.stdout);
        assert!(
            printed.contains("is the formula of `tool`: it belongs in formulas/tool/"),
            "{printed}"
        );
    }
}

#[test]
fn services_are_listed_and_described() {
    let world = World::new();
    assert!(
        world
            .ok(&["services", "list"])
            .contains("No installed package has a service")
    );
    let formula = world.publish("served", "1.0.0", &[]);
    let text = std::fs::read_to_string(&formula).unwrap();
    std::fs::write(
        &formula,
        format!("{text}\n[service]\ncommand = [\"served\", \"--port\", \"9000\"]\n"),
    )
    .unwrap();
    world.ok(&["install", "served"]);
    let list = world.ok(&["services", "list"]);
    assert!(
        list.contains("served") && list.contains("stopped") && list.contains("Managed by"),
        "{list}"
    );
    let info = world.ok(&["services", "info", "served"]);
    assert!(
        info.contains("--port 9000") && info.contains("Restart:") && info.contains("on-failure"),
        "{info}"
    );
    let json = world.json(&["services", "list"]);
    assert_eq!(json[0]["package"], "served");
    assert!(
        world
            .fails(&["services", "info", "nothing"])
            .contains("nothing")
    );
    // Stopping what was never started is not an error.
    assert!(
        world
            .ok(&["services", "stop", "served"])
            .contains("stopped")
    );
}

#[test]
fn the_interface_needs_a_terminal() {
    let world = World::new();
    // The tests run without one: refused, with what to do.
    assert!(world.fails(&["ui"]).contains("needs a terminal"));
    assert!(world.ok(&["help", "ui"]).contains("interactive interface"));
}

#[test]
fn profiles_save_and_switch_environments() {
    let world = World::new();
    world.publish("app", "1.0.0", &[]);
    world.publish("db", "1.0.0", &[]);
    let list = world.ok(&["profile", "list"]);
    assert!(list.contains("* default"), "{list}");
    assert!(list.contains("`ferro profile save <name>`"), "{list}");
    world.ok(&["install", "app"]);
    assert!(
        world
            .ok(&["profile", "save", "work"])
            .contains("saved: 1 package(s)")
    );
    world.ok(&["uninstall", "app"]);
    world.ok(&["install", "db"]);
    world.ok(&["profile", "save", "home"]);

    // A dry run shows the difference and changes nothing.
    let preview = world.ok(&["profile", "use", "work", "--dry-run"]);
    assert!(preview.contains("Dry run"), "{preview}");
    assert_eq!(world.ok(&["list"]), "db\n");
    // Different: exit code 1.
    assert!(!world.ferro(&["profile", "diff", "work"]).status.success());
    let used = world.ok(&["profile", "use", "work"]);
    assert!(used.contains("is the profile in use"), "{used}");
    assert_eq!(world.ok(&["list"]), "app\n");
    assert_eq!(world.run_installed("app"), "app 1.0.0");
    let listed = world.ok(&["profile", "list"]);
    assert!(
        listed.contains("* work") && listed.contains("  home"),
        "{listed}"
    );
    assert!(
        world
            .ok(&["profile", "diff", "work"])
            .contains("those of the bundle")
    );
    assert!(
        world
            .ok(&["profile", "show", "work"])
            .contains("name = \"app\"")
    );
    // --keep adds without removing.
    world.ok(&["profile", "use", "home", "--keep"]);
    assert_eq!(world.ok(&["list"]), "app\ndb\n");
    assert_eq!(world.json(&["profile", "list"])["active"]["value"], "home");

    assert!(
        world
            .fails(&["profile", "use", "nope"])
            .contains("no profile named `nope`")
    );
    assert!(
        world
            .ok(&["profile", "remove", "home"])
            .contains("forgotten")
    );
    assert!(world.json(&["profile", "list"])["active"].is_null());

    // Without a name: the Ferrofile.toml of the project, found from a subdirectory.
    let project = world.dir.path().join("project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    let no_project = Command::new(env!("CARGO_BIN_EXE_ferro"))
        .args(["profile", "diff"])
        .current_dir(project.join("src"))
        .env("FERRO_HOME", world.home())
        .env("FERRO_HOMEBREW", "0")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&no_project.stderr).contains("no Ferrofile.toml"));
    let ferrofile = world.ok(&["profile", "show", "work"]);
    std::fs::write(project.join("Ferrofile.toml"), ferrofile).unwrap();
    let used = Command::new(env!("CARGO_BIN_EXE_ferro"))
        .args(["profile", "use"])
        .current_dir(project.join("src"))
        .env("FERRO_HOME", world.home())
        .env("FERRO_HOMEBREW", "0")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&used.stdout);
    assert!(
        used.status.success(),
        "{text}{}",
        String::from_utf8_lossy(&used.stderr)
    );
    assert!(text.contains("(project) is the profile in use"), "{text}");
    assert_eq!(world.ok(&["list"]), "app\n");
}

#[test]
fn versions_side_by_side_from_the_command_line() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("tool", "2.0.0", &[]);
    world.ok(&["install", "tool"]);
    let kept = world.ok(&["install", "tool@1.0.0", "--side-by-side"]);
    assert!(
        kept.contains("1.0.0 installed side by side: tool@1.0.0"),
        "{kept}"
    );
    assert_eq!(world.run_installed("tool"), "tool 2.0.0");
    assert_eq!(world.run_installed("tool@1.0.0"), "tool 1.0.0");
    let versions = world.ok(&["versions", "tool"]);
    assert!(
        versions.contains("* 2.0.0")
            && versions.contains("  1.0.0")
            && versions.contains("kept: tool@1.0.0"),
        "{versions}"
    );
    assert!(
        world
            .fails(&["uninstall", "tool"])
            .contains("versions kept side by side")
    );
    assert!(
        world
            .ok(&["switch", "tool", "1.0.0"])
            .contains("1.0.0 is active; 2.0.0 is kept as tool@2.0.0")
    );
    assert_eq!(world.run_installed("tool"), "tool 1.0.0");
    assert_eq!(
        world.json(&["versions", "tool"])["kept"][0]["version"],
        "2.0.0"
    );
    assert!(world.ok(&["doctor"]).contains("kept beside them"));
    // Looked at first: the same is refused, in the same order, and nothing goes.
    assert!(
        world
            .fails(&["uninstall", "--dry-run", "tool"])
            .contains("versions kept side by side")
    );
    let dry = world.ok(&["uninstall", "-n", "tool@2.0.0", "tool"]);
    assert!(dry.contains("tool 2.0.0\n  tool 1.0.0"), "{dry}");
    assert!(dry.contains("nothing was changed"), "{dry}");
    assert!(
        world
            .ok(&["uninstall", "tool@2.0.0"])
            .contains("2.0.0 uninstalled")
    );
    assert!(
        world
            .fails(&["switch", "tool", "2.0.0"])
            .contains("is not kept side by side")
    );
    world.ok(&["uninstall", "tool"]);
    assert!(world.ok(&["versions", "tool"]).contains("not installed"));
}

/// A version left out because of a withdrawal: it is said, and nothing is up to date.
#[test]
fn a_version_left_out_is_not_up_to_date() {
    let world = World::new();
    for (name, version) in [("tool", "1.0.0"), ("app", "1.0.0")] {
        world.publish(name, version, &[]);
        world.ok(&["install", name]);
    }
    let upgrade = || {
        let output = world.ferro(&["upgrade"]);
        (text(&output.stdout), text(&output.stderr))
    };
    assert!(upgrade().0.contains("Everything is up to date."));
    world.publish("tool", "2.0.0", &[]);
    world.publish("app", "2.0.0", &["tool >=2"]);
    let registry = world.home().join("registries/test");
    let registry = registry.to_str().unwrap();
    world.ok(&[
        "tap",
        "withdraw",
        registry,
        "tool@2.0.0",
        "--reason",
        "it fails",
    ]);
    let (done, said) = upgrade();
    assert!(
        done.contains("Nothing to upgrade.") && !done.contains("up to date"),
        "{done}"
    );
    let left = "app 2.0.0 is left out: it needs tool >=2, and registry `test` withdrew 2.0.0";
    assert_eq!(said.matches(left).count(), 1, "{said}");
}

/// What was withdrawn is not installed again: it is not advised where its files changed.
#[test]
fn a_withdrawn_version_is_not_advised_to_be_installed_again() {
    let world = World::new();
    for name in ["bad", "good"] {
        world.publish(name, "1.0.0", &[]);
        world.ok(&["install", name]);
    }
    let registry = world.home().join("registries/test");
    let registry = registry.to_str().unwrap();
    world.ok(&["tap", "withdraw", registry, "bad", "--reason", "it fails"]);
    let damage = |name: &str| {
        let file = format!("packages/{name}/1.0.0/bin/{name}");
        let file = world.home().join(file);
        std::fs::remove_file(&file).unwrap();
        std::fs::write(file, "#!/bin/sh\n").unwrap();
    };
    let said = |args: &[&str]| {
        let output = world.ferro(args);
        format!("{}{}", text(&output.stdout), text(&output.stderr))
    };
    let (again, withdrew) = ("ferro install --force", "registry `test` withdrew it on ");
    damage("bad");
    let verify = said(&["verify"]);
    assert!(
        verify.contains("Action: review recommended (`ferro quarantine"),
        "{verify}"
    );
    assert!(
        verify.contains(withdrew) && !verify.contains(again),
        "{verify}"
    );
    let row = world.ferro(&["verify", "bad", "--json"]).stdout;
    let row: Value = serde_json::from_slice(&row).unwrap();
    assert_eq!(row["packages"][0]["withdrawn"], true);
    world.ok(&["quarantine", "bad"]);
    let doctor = said(&["doctor"]);
    assert!(
        doctor.contains("quarantine restore") && !doctor.contains(again),
        "{doctor}"
    );
    let restored = said(&["quarantine", "restore", "bad"]);
    assert!(
        restored.contains("still not what was installed"),
        "{restored}"
    );
    assert_eq!(restored.matches(withdrew).count(), 1, "{restored}");
    assert!(!restored.contains(again), "{restored}");
    std::fs::remove_file(world.home().join("bin/bad")).unwrap();
    let conflict = said(&["conflict", "bad"]);
    assert!(
        conflict.contains("`ferro uninstall bad`") && !conflict.contains(again),
        "{conflict}"
    );

    // The others are, as before.
    damage("good");
    assert!(said(&["verify"]).contains(again));
    world.ok(&["quarantine", "good"]);
    assert!(said(&["doctor"]).contains(again));
    let restored = said(&["quarantine", "restore", "good"]);
    assert!(
        restored.contains("`ferro install --force good` installs it again"),
        "{restored}"
    );
}

/// A withdrawn version kept beside answers for a directory only when no other does, and it
/// is said each time. No directory is made to ask for it.
#[test]
fn a_directory_uses_a_withdrawn_version_last() {
    let world = World::new();
    for version in ["1.0.0", "1.1.0"] {
        world.publish("tool", version, &[]);
    }
    let project = world.dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let file = project.join("ferro.toml");
    let ask = |want: &str| std::fs::write(&file, format!("[tools]\ntool = \"{want}\"\n")).unwrap();
    let both = |args: &[&str]| {
        let output = world.ferro_in(&project, args);
        (text(&output.stdout), text(&output.stderr))
    };
    ask("1");
    world.ok(&["install", "tool@1.1.0"]);
    world.ok(&["install", "--side-by-side", "tool@1.0.0"]);
    let registry = world.home().join("registries/test");
    let registry = registry.to_str().unwrap();
    world.ok(&["tap", "withdraw", registry, "tool@1.1.0", "--reason", "bad"]);
    let withdrew = "tool 1.1.0: registry `test` withdrew it on ";

    // The way back that is proposed leaves the other one beside, which is said.
    let switched = world.ferro(&["switch", "tool", "1.0.0"]);
    let said = text(&switched.stderr);
    assert!(
        said.contains(withdrew) && said.contains("`ferro uninstall tool@1.1.0`"),
        "{said}"
    );
    for want in ["1", "latest"] {
        ask(want);
        let (which, said) = both(&["which", "tool"]);
        assert!(
            which.contains("/tool/1.0.0/") && said.is_empty(),
            "{which}{said}"
        );
        let (run, said) = both(&["exec", "--", "tool"]);
        assert_eq!((run.as_str(), said.as_str()), ("tool 1.0.0\n", ""));
        let asked = format!("tool@{want}").replace("@latest", "");
        let (run, said) = both(&["exec", &asked, "--", "tool"]);
        assert_eq!((run.as_str(), said.as_str()), ("tool 1.0.0\n", ""));
        let (current, said) = both(&["current"]);
        assert!(
            current.contains("1.0.0") && said.is_empty(),
            "{current}{said}"
        );
        assert_eq!(both(&["hook-env", "bash"]).1, "");
        for args in [
            &["install"][..],
            &["install", "--dry-run"],
            &["use", &asked],
        ] {
            let (done, said) = both(args);
            assert!(
                done.contains("1.0.0") && !said.contains("withdrew"),
                "{done}{said}"
            );
        }
        assert!(
            world
                .ok(&["use", "-g", &asked])
                .contains("1.0.0 is the active version")
        );
    }

    // Only that one answers: it is used, and said once by each.
    ask("1.1");
    let told = "No other installed version answers `tool = \"1.1\"`: `ferro outdated` says";
    for args in [
        &["which", "tool"][..],
        &["current"],
        &["exec", "--", "tool"],
        &["hook-env", "bash"],
    ] {
        let (done, said) = both(args);
        assert_eq!(said.matches(withdrew).count(), 1, "{args:?}: {done}{said}");
        assert!(said.contains(told), "{said}");
    }
    let removes = "`ferro uninstall tool@1.1.0` removes it";
    for args in [
        &["install"][..],
        &["install", "--dry-run"],
        &["exec", "tool@1.1.0", "--", "tool"],
    ] {
        let (done, said) = both(args);
        assert!(done.contains("1.1.0"), "{args:?}: {done}{said}");
        assert_eq!(said.matches(withdrew).count(), 1, "{args:?}: {done}{said}");
        assert!(said.contains(removes), "{said}");
    }
    let json = |args: &[&str]| -> Value {
        let args: Vec<&str> = args.iter().copied().chain(["--json"]).collect();
        serde_json::from_str(&both(&args).0).unwrap()
    };
    let said = |value: &Value| value.to_string().contains("withdrew it on");
    assert!(said(&json(&["which", "tool"])["withdrawn"]));
    assert!(said(&json(&["current"])["tools"][0]["withdrawn"]));
    assert_eq!(
        json(&["install"])["tools"][0]["withdrawn"]["version"],
        "1.1.0"
    );

    // It is not written: another machine would not be given it.
    ask("latest");
    for asked in ["tool@1.1.0", "test/tool@1.1"] {
        let output = world.ferro_in(&project, &["use", asked]);
        let said = text(&output.stderr);
        assert!(
            !output.status.success() && said.contains("is not written in "),
            "{said}"
        );
        assert!(
            said.contains("registry `test` withdrew 1.1.0 on "),
            "{said}"
        );
        assert!(std::fs::read_to_string(&file).unwrap().contains("latest"));
    }
    // Taken back: nothing more is said, by the hook either.
    world.publish("tool", "1.1.0", &[]);
    world.ok(&["tap", "withdraw", registry, "tool@1.1.0", "--undo"]);
    world.ok(&["list"]);
    assert_eq!(
        both(&["exec", "--", "tool"]),
        ("tool 1.1.0\n".to_owned(), String::new())
    );
}

#[test]
fn versions_follow_the_directory() {
    let world = World::new();
    for version in ["1.0.0", "1.5.0", "2.0.0"] {
        world.publish("tool", version, &[]);
    }
    let outside = world.dir.path().to_path_buf();
    let project = outside.join("project");
    let inside = project.join("src");
    std::fs::create_dir_all(&inside).unwrap();
    let file = project.join("ferro.toml");

    // Nothing chosen yet.
    assert!(
        world
            .ok_in(&project, &["current"])
            .contains("No version is chosen here")
    );
    let refused = world.ferro_in(&project, &["install"]);
    assert!(
        !refused.status.success() && text(&refused.stderr).contains("no ferro.toml"),
        "{}",
        text(&refused.stderr)
    );

    // The first version of a package is its active one; another one goes beside it.
    let used = world.ok_in(&project, &["use", "tool"]);
    assert!(used.contains("2.0.0 is used in"), "{used}");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "[tools]\ntool = \"latest\"\n"
    );
    let used = world.ferro_in(&project, &["use", "tool@1"]);
    assert!(
        text(&used.stdout).contains("1.5.0 is used in"),
        "{}",
        text(&used.stdout)
    );
    // The shell has no hook: how to get one is said, on standard error.
    assert!(
        text(&used.stderr).contains("ferro activate"),
        "{}",
        text(&used.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "[tools]\ntool = \"1\"\n"
    );
    // The active version did not move.
    assert_eq!(world.run_installed("tool"), "tool 2.0.0");

    // What the directory uses, and the directories under it.
    let current = world.ok_in(&inside, &["current"]);
    assert!(
        current.contains("tool") && current.contains("1.5.0") && current.contains("ferro.toml"),
        "{current}"
    );
    let which = world.ok_in(&inside, &["which", "tool"]);
    assert!(
        which.trim().ends_with("packages/tool/1.5.0/bin/tool"),
        "{which}"
    );
    assert!(
        world
            .ok_in(&outside, &["which", "tool"])
            .trim()
            .ends_with("packages/tool/2.0.0/bin/tool")
    );
    assert!(
        text(&world.ferro_in(&outside, &["which", "nothing"]).stderr)
            .contains("is not a command FERRO installed")
    );
    assert_eq!(
        world.ok_in(&inside, &["exec", "--", "tool"]),
        "tool 1.5.0\n"
    );
    assert_eq!(world.ok_in(&outside, &["x", "--", "tool"]), "tool 2.0.0\n");
    // A version for one run, installed on the way, which is told on standard error; the
    // directory keeps its own.
    let once = world.ferro_in(&inside, &["x", "tool@1.0.0", "--", "tool"]);
    let (out, err) = (text(&once.stdout), text(&once.stderr));
    assert_eq!(out, "tool 1.0.0\n", "{err}");
    assert!(err.contains("Installing"), "{err}");
    // A command of the system that has the same name does not take its place.
    let system = world.dir.path().join("system");
    std::fs::create_dir_all(&system).unwrap();
    let other = system.join("tool");
    std::fs::write(&other, "#!/bin/sh\necho other\n").unwrap();
    std::fs::set_permissions(&other, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let bin = world.home().join("bin");
    let path = format!("{}:/usr/bin:/bin:{}", system.display(), bin.display());
    for (asked, version) in [("tool@1.0.0", "1.0.0"), ("tool@2.0.0", "2.0.0")] {
        let output = ferro_testkit::output_of(
            Command::new(env!("CARGO_BIN_EXE_ferro"))
                .args(["exec", asked, "--", "tool"])
                .current_dir(&outside)
                .env("FERRO_HOME", world.home())
                .env("FERRO_HOMEBREW", "0")
                .env("PATH", &path),
        );
        assert_eq!(text(&output.stdout), format!("tool {version}\n"));
    }
    assert_eq!(
        world.ok_in(&inside, &["exec", "--", "tool"]),
        "tool 1.5.0\n"
    );

    // The hook: the shell's PATH follows the directory, and says nothing otherwise.
    let script = format!(
        "eval \"$('{ferro}' activate bash)\"\ntool\ncd '{inside}' && _ferro_hook && tool\n'{ferro}' hook-env bash\ncd / && _ferro_hook && tool\n",
        ferro = env!("CARGO_BIN_EXE_ferro"),
        inside = inside.display()
    );
    let shell = Command::new("bash")
        .args(["--noprofile", "--norc", "-c", &script])
        .env("FERRO_HOME", world.home())
        .env("FERRO_HOMEBREW", "0")
        .env("PATH", "/usr/bin:/bin")
        .env_remove("__FERRO_ENV")
        .output()
        .unwrap();
    assert_eq!(
        text(&shell.stdout),
        "tool 2.0.0\ntool 1.5.0\ntool 2.0.0\n",
        "{}",
        text(&shell.stderr)
    );

    // A version that is not installed is said by the hook, and `install` installs it.
    world.ok(&["uninstall", "tool@1.5.0"]);
    world.ok(&["uninstall", "tool@1.0.0"]);
    let hook = world.ferro_in(&inside, &["hook-env", "bash"]);
    assert!(
        text(&hook.stderr).contains("tool 1 is not installed"),
        "{}",
        text(&hook.stderr)
    );
    assert!(!world.ferro_in(&inside, &["current"]).status.success());
    let dry = world.ok_in(&inside, &["install", "--dry-run"]);
    assert!(dry.contains("tool 1.5.0"), "{dry}");
    let installed = world.ok_in(&inside, &["install"]);
    assert!(installed.contains("1.5.0 installed"), "{installed}");
    assert!(
        world
            .ok_in(&inside, &["install"])
            .contains("1.5.0 is already installed")
    );
    let tools = world.ferro_in(&inside, &["current", "--json"]);
    let tools: Value = serde_json::from_slice(&tools.stdout).unwrap();
    assert_eq!(tools["tools"][0]["version"], "1.5.0");
    assert_eq!(tools["tools"][0]["active"], false);

    // --global: the active version, for every directory that asks for nothing.
    let global = world.ok_in(&outside, &["use", "--global", "tool@1.5"]);
    assert!(global.contains("1.5.0 is the active version"), "{global}");
    assert_eq!(world.run_installed("tool"), "tool 1.5.0");
    assert!(!outside.join("ferro.toml").exists());

    // An upgrade does not take away a version a directory asks for.
    world.ok_in(&project, &["use", "tool@1.5"]);
    world.publish("tool", "3.0.0", &[]);
    let upgraded = world.ok(&["upgrade"]);
    assert!(
        upgraded.contains("3.0.0") && upgraded.contains("tool 1.5.0 stays beside it"),
        "{upgraded}"
    );
    assert_eq!(world.run_installed("tool"), "tool 3.0.0");
    assert_eq!(
        world.ok_in(&inside, &["exec", "--", "tool"]),
        "tool 1.5.0\n"
    );

    // No longer chosen: the active version again.
    assert!(
        world
            .ok_in(&inside, &["unuse", "tool"])
            .contains("no longer chosen by")
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "[tools]\n");
    assert_eq!(
        world.ok_in(&inside, &["exec", "--", "tool"]),
        "tool 3.0.0\n"
    );
}

/// `ferro` with the packages of Homebrew in a prefix made here: `tool`, which needs
/// `library`, and `other`.
fn with_homebrew(world: &World, args: &[&str]) -> Command {
    let prefix = world.dir.path().join("prefix");
    for (name, asked, needs) in [
        ("library", false, ""),
        ("tool", true, "library"),
        ("other", true, ""),
    ] {
        let keg = prefix.join("Cellar").join(name).join("1.0");
        if keg.is_dir() {
            continue;
        }
        std::fs::create_dir_all(keg.join("bin")).unwrap();
        std::fs::write(keg.join("bin").join(name), "").unwrap();
        let needs: Vec<Value> = needs
            .split_whitespace()
            .map(|n| serde_json::json!({ "full_name": n }))
            .collect();
        let receipt = serde_json::json!({
            "installed_on_request": asked, "poured_from_bottle": true, "runtime_dependencies": needs,
        });
        std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
    }
    std::fs::create_dir_all(world.home()).unwrap();
    let config = format!("[homebrew]\nprefix = \"{}\"\n", prefix.display());
    std::fs::write(world.home().join("config.toml"), config).unwrap();
    with_environment(world, args)
}

/// `ferro`, for which Homebrew exists.
fn with_environment(world: &World, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
    command
        .args(args)
        .env("FERRO_HOME", world.home())
        .env_remove("FERRO_HOMEBREW")
        .env("NO_COLOR", "1");
    command
}

#[test]
fn a_command_about_homebrew_has_one_answer_in_json() {
    let world = World::new();
    for args in [
        "brew list tool other",
        "brew list --versions tool other",
        "brew pin tool other",
        "brew unpin tool other",
        "brew unlink tool other",
        "brew link tool other",
        "brew shellenv bash",
        "brew autoremove --dry-run",
        "autoremove --dry-run",
        "list",
        "pins",
        "why library",
        "graph",
        "graph library --reverse",
        "graph --upgrade",
        "uninstall other",
        "cleanup --all",
    ] {
        let mut args: Vec<&str> = args.split(' ').collect();
        args.push("--json");
        let output = with_homebrew(&world, &args).output().unwrap();
        let printed = text(&output.stdout);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            text(&output.stderr)
        );
        if let Err(error) = serde_json::from_str::<Value>(&printed) {
            panic!("{args:?}: {error}\n{printed}");
        }
    }
    let output = with_homebrew(&world, &["uninstall", "library"]).output();
    assert!(text(&output.unwrap().stderr).contains("library is needed by tool"));
}

#[test]
fn a_homebrew_not_taken_over_is_left_alone() {
    let world = World::new();
    // One that is there, with a `tool`, which FERRO was never told to take care of.
    with_homebrew(&world, &[]);
    std::fs::remove_file(world.home().join("config.toml")).unwrap();
    let prefix = world.dir.path().join("prefix");
    std::fs::create_dir_all(prefix.join("Library/Homebrew")).unwrap();
    world.publish("tool", "3.0.0", &[]);
    let run = |args: &[&str]| {
        let output = with_environment(&world, args)
            .env("HOMEBREW_PREFIX", &prefix)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout)
    };
    let status = run(&["brew", "status"]);
    assert!(status.contains("3 packages"), "{status}");
    // The graph and the bill of materials say that they do not show it.
    let graph: Value = serde_json::from_str(&run(&["graph", "--json"])).unwrap();
    assert_eq!(graph["packages"], serde_json::json!([]));
    let left_out = &graph["homebrew_left_out"];
    assert_eq!(left_out[0]["path"], prefix.to_str().unwrap());
    let bill = world.dir.path().join("all.spdx.json");
    let bill = run(&["sbom", "--json", "--output", bill.to_str().unwrap()]);
    let bill: Value = serde_json::from_str(&bill).unwrap();
    assert_eq!(&bill["homebrew_left_out"], left_out);
    run(&["install", "tool"]);
    assert_eq!(world.run_installed("tool"), "tool 3.0.0");
    assert_eq!(run(&["list"]), "tool\n");
    run(&["uninstall", "tool"]);
    assert_eq!(run(&["list"]), "");
    assert!(prefix.join("Cellar/tool/1.0/bin/tool").exists());
}

#[test]
fn an_application_runs_its_own_removal_only_if_accepted() {
    let world = World::new();
    let room = world.dir.path().join("prefix/Caskroom/app");
    let mark = world.dir.path().join("removed");
    std::fs::create_dir_all(room.join("1.0")).unwrap();
    let saved = room.join(".metadata/1.0/20260101000000.000/Casks");
    std::fs::create_dir_all(&saved).unwrap();
    std::fs::write(saved.join("app.json"), r#"{"token":"app","version":"1.0"}"#).unwrap();
    let script = room.join("1.0/remove.sh");
    std::fs::write(&script, format!("#!/bin/sh\n: > '{}'\n", mark.display())).unwrap();
    let receipt = serde_json::json!({
        "source": { "version": "1.0" },
        "uninstall_artifacts": [{ "uninstall": [{ "script": { "executable": "remove.sh" } }] }],
    });
    std::fs::write(
        room.join(".metadata/INSTALL_RECEIPT.json"),
        receipt.to_string(),
    )
    .unwrap();

    // Nobody can be asked: nothing is touched, and the way to go on is said.
    for args in [
        &["uninstall", "app"][..],
        &["brew", "uninstall", "--cask", "app"],
    ] {
        let output = with_homebrew(&world, args).output().unwrap();
        let error = text(&output.stderr);
        assert!(!output.status.success(), "{args:?}");
        assert!(
            error.contains("--yes") && error.contains("remove.sh"),
            "{error}"
        );
        assert!(script.exists() && !mark.exists());
    }
    let output = with_homebrew(&world, &["uninstall", "--yes", "app"]).output();
    let output = output.unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(mark.exists() && !room.exists());
}

#[test]
fn an_output_nobody_reads_stops_nothing() {
    let world = World::new();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let status = with_homebrew(&world, &["brew", "pin", "tool", "other"])
        .stdout(writer.try_clone().unwrap())
        .stderr(writer)
        .status();
    assert!(status.unwrap().success());
    let pins = with_homebrew(&world, &["pins"]).output().unwrap();
    assert_eq!(text(&pins.stdout).lines().count(), 2);
}

#[test]
fn homebrew_turned_off_is_said() {
    let world = World::new();
    for args in [["install", "homebrew/tool"], ["info", "homebrew/tool"]] {
        let error = world.fails(&args);
        assert!(error.contains("are turned off"), "{error}");
    }
}

// ----- The graph --------------------------------------------------------------------------

#[test]
fn the_graph_is_drawn_exported_and_summed_up() {
    let world = World::new();
    let ok = |args: &[&str]| {
        let output = world.ferro(args);
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout)
    };
    assert_eq!(ok(&["graph"]), "Nothing is installed.\n");
    assert!(ok(&["graph", "--format", "dot"]).starts_with("digraph"));
    let upgrade = ok(&["graph", "--upgrade"]);
    assert!(upgrade.contains("Nothing to upgrade"), "{upgrade}");

    world.publish("base", "1.0.0", &[]);
    world.publish("left", "1.0.0", &["base <2"]);
    world.publish("right", "1.0.0", &["base"]);
    world.publish("app", "1.0.0", &["left", "right"]);
    ok(&["install", "app"]);
    let drawn = ok(&["graph"]);
    for expected in [
        "4 packages: 1 asked for, 4 links",
        "app 1.0.0\n├── left 1.0.0\n│   └── base 1.0.0\n└── right 1.0.0\n    └── base 1.0.0\n",
        "Shared\n  base  needed by 3, 2 of them directly",
    ] {
        assert!(drawn.contains(expected), "{expected}\n{drawn}");
    }
    let reverse = ok(&["graph", "base", "--reverse"]);
    assert!(
        reverse.contains("base 1.0.0  (dependency)\n├── left"),
        "{reverse}"
    );
    let dot = ok(&["graph", "left", "--format", "dot"]);
    assert!(dot.contains("\"left\" -> \"base\" [label="), "{dot}");
    assert!(!dot.contains("right"), "{dot}");
    assert!(ok(&["graph", "--format", "mermaid"]).starts_with("flowchart LR\n"));
    let json = ok(&["graph", "--format", "json"]);
    assert_eq!(json, ok(&["graph", "--json"]));
    let json: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json["packages"].as_array().unwrap().len(), 4);
    assert_eq!(json["summary"]["shared"][0]["package"], "base");

    world.publish("base", "2.0.0", &[]);
    world.publish("right", "1.1.0", &["base"]);
    let upgrade = ok(&["graph", "--upgrade"]);
    assert!(
        upgrade.contains("base 2.0.0 is left aside: left needs"),
        "{upgrade}"
    );
    assert!(upgrade.contains("right 1.0.0 → 1.1.0"), "{upgrade}");
    let explained = ok(&["upgrade", "right", "--explain"]);
    assert!(
        explained.contains("right 1.1.0 — asked for (upgrade)"),
        "{explained}"
    );
    // Of a part, what needs it is all said.
    ok(&["uninstall", "base", "--force"]);
    let missing = ok(&["graph", "base"]);
    assert!(missing.contains("base  needed by left, right"), "{missing}");
    let missing = ok(&["graph", "left", "--json"]);
    let json: Value = serde_json::from_str(&missing).unwrap();
    let needed_by = &json["summary"]["missing"][0]["needed_by"];
    assert_eq!(*needed_by, serde_json::json!(["left", "right"]));
    let unknown = world.ferro(&["graph", "nope"]);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(text(&unknown.stderr).contains("nope is not installed"));
}

#[test]
fn the_graph_tells_homebrew_apart() {
    let world = World::new();
    let run = |args: &[&str]| {
        let output = with_homebrew(&world, args).output().unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout)
    };
    let hint = with_homebrew(&world, &["graph"]).output().unwrap();
    let hint = text(&hint.stderr);
    assert!(hint.contains("ferro update homebrew"), "{hint}");
    let drawn = run(&["graph"]);
    assert!(
        drawn.contains("tool 1.0  (homebrew)\n└── library 1.0\n"),
        "{drawn}"
    );
    let reverse = run(&["graph", "library", "--reverse"]);
    assert!(reverse.contains("└── tool 1.0"), "{reverse}");
    let json: Value = serde_json::from_str(&run(&["graph", "tool", "--json"])).unwrap();
    assert_eq!(json["links"][0]["to"], "homebrew/library");
    // Homebrew set aside, nothing of it is read.
    let without = with_homebrew(&world, &["graph"])
        .env("FERRO_HOMEBREW", "0")
        .output()
        .unwrap();
    assert_eq!(text(&without.stdout), "Nothing is installed.\n");
}

#[test]
fn the_graph_does_not_promise_what_the_other_commands_do_not_do() {
    let world = World::new();
    // A Homebrew FERRO was never told to take care of, with a dependency left alone.
    with_homebrew(&world, &[]);
    std::fs::remove_file(world.home().join("config.toml")).unwrap();
    let prefix = world.dir.path().join("prefix");
    std::fs::create_dir_all(prefix.join("Library/Homebrew")).unwrap();
    std::fs::remove_dir_all(prefix.join("Cellar/tool")).unwrap();
    let run = |args: &[&str]| {
        let mut command = with_environment(&world, args);
        let output = command.env("HOMEBREW_PREFIX", &prefix).output().unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout)
    };
    let graph = run(&["graph", "library"]);
    assert!(graph.contains("library 1.0  (homebrew)"), "{graph}");
    assert!(!graph.contains("autoremove"), "{graph}");
    assert!(run(&["autoremove", "--dry-run"]).contains("No unused dependency."));

    // Without the catalog, nothing is known of what is newer.
    let upgrade = run(&["graph", "homebrew/library", "--upgrade"]);
    assert!(
        upgrade.starts_with("note: Homebrew's catalog is not there"),
        "{upgrade}"
    );
    let upgrade = run(&["graph", "homebrew/library", "--upgrade", "--json"]);
    let json: Value = serde_json::from_str(&upgrade).unwrap();
    assert_eq!(json["without_catalog"], true);

    // Taken care of, both say the same.
    let config = format!("[homebrew]\nprefix = \"{}\"\n", prefix.display());
    std::fs::write(world.home().join("config.toml"), config).unwrap();
    let graph = run(&["graph"]);
    assert!(
        graph.contains("`ferro autoremove` removes them)\n  library"),
        "{graph}"
    );
    assert!(run(&["autoremove", "--dry-run"]).contains("library"));
}

/// The one published must be signed by the CI of FERRO, which tries it whole
/// (`scripts/desktop-check.sh`); here, what happens without a signature, and to one that is
/// there already.
#[test]
fn the_window_is_installed_only_when_it_is_signed_and_opened_without_the_network() {
    let world = World::new();
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let user = world.dir.path().join("user");
    let desktop = |args: &[&str]| {
        let mut command = with_environment(&world, &["desktop"]);
        command.env("FERRO_DOWNLOAD_URL", world.server.url("/dl"));
        command.env("HOME", &user).env_remove("XDG_DATA_HOME");
        command.args(args).output().unwrap()
    };
    let fails = |args: &[&str]| {
        let output = desktop(args);
        assert!(!output.status.success(), "{}", text(&output.stdout));
        text(&output.stderr)
    };
    let ok = |args: &[&str]| {
        let output = desktop(args);
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout)
    };
    if (os, arch) == ("macos", "x86_64") {
        let error = fails(&["--check"]);
        assert!(
            error.contains("not published for the Macs with an Intel"),
            "{error}"
        );
        return;
    }
    let error = fails(&["--check"]);
    assert!(
        error.contains("no published binary of FERRO Desktop"),
        "{error}"
    );
    let archive = format!("/dl/ferro-desktop-{os}-{arch}.tar.gz");
    let content = b"an archive".to_vec();
    let digest = ferro_testkit::sha256(&content);
    let json = format!(r#"{{"version":"999.0.0","sha256":"{digest}"}}"#);
    world.server.serve(&archive, content);
    world.server.serve(&format!("{archive}.sha256"), digest);
    world.server.serve(&format!("{archive}.json"), json);
    let said = ok(&["--check"]);
    assert!(
        said.contains("is not installed; 999.0.0 published"),
        "{said}"
    );
    assert!(fails(&[]).contains("`--yes` accepts"), "nobody to ask");
    let error = fails(&["--yes"]);
    assert!(
        error.contains("signature could not be downloaded"),
        "{error}"
    );
    assert!(ok(&["--remove", "--yes"]).contains("is not installed"));

    // The one that goes with this FERRO: it is opened, and nothing is asked of the network.
    let (whole, program) = match os {
        "macos" => {
            let whole = user.join("Applications/FERRO.app");
            (whole.clone(), whole.join("Contents/MacOS/ferro-desktop"))
        }
        _ => {
            let whole = world.home().join("desktop");
            (whole.clone(), whole.join("ferro-desktop"))
        }
    };
    let opened = world.dir.path().join("opened");
    let put = |version: &str, end: &str| {
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        let script = format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && echo ferro-desktop {version} && exit\n\
             echo \"$@\" > '{}'\n{end}\n",
            opened.display()
        );
        // Written by another process: one that is being written cannot be run.
        let write = "printf %s \"$1\" > \"$0\" && chmod 755 \"$0\"";
        let mut sh = Command::new("sh");
        sh.args(["-c", write]).arg(&program).arg(script);
        assert!(sh.status().unwrap().success());
    };
    put(env!("CARGO_PKG_VERSION"), "");
    let asked = world.server.asked().len();
    assert!(ok(&["--no-open"]).contains(&*whole.to_string_lossy()));
    assert!(!opened.exists());
    if os == "linux" {
        assert!(ok(&[]).contains("is open"));
        let told = std::fs::read_to_string(&opened).unwrap();
        assert!(told.starts_with("--engine /"), "{told}");
        // What it says when it cannot be.
        put(env!("CARGO_PKG_VERSION"), "echo no screen >&2; exit 1");
        let error = fails(&[]);
        assert!(error.contains("cannot be opened: no screen"), "{error}");
    }
    assert_eq!(world.server.asked().len(), asked);

    // An older one is opened as it is when nothing answers.
    put("0.1.0", "");
    let refused = fails(&["--yes", "--no-open"]);
    assert!(
        refused.contains("signature could not be downloaded"),
        "{refused}"
    );
    world.server.refuse(&format!("{archive}.json"), 404);
    let output = desktop(&["--no-open"]);
    assert!(output.status.success());
    assert!(text(&output.stderr).contains("no published binary"));
    assert!(ok(&["--remove", "--yes"]).contains("removed"));
    assert!(!whole.exists());
}

/// A FERRO put back in the place of a newer one, whose database it refuses.
#[test]
fn a_ferro_older_than_the_database_can_still_be_updated() {
    let world = World::new();
    world.ok(&["list"]);
    let database = world.home().join("db/ferro.sqlite");
    let set = |version: u32| {
        let database = rusqlite::Connection::open(&database).unwrap();
        database
            .pragma_update(None, "user_version", version)
            .unwrap();
    };
    let schema = world.json(&["version"])["schema"].as_u64().unwrap() as u32;
    let archive = format!(
        "ferro-{}-{}.tar.gz",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let publish = |version: &str| {
        let text = format!(r#"{{"version":"{version}","sha256":"00"}}"#);
        world.server.serve(&format!("/dl/{archive}.json"), text);
    };
    let update = |args: &[&str]| {
        let mut command = with_environment(&world, &["self", "update"]);
        command.env("FERRO_DOWNLOAD_URL", world.server.url("/dl"));
        command.args(args).output().unwrap()
    };
    set(schema + 1);
    let error = world.fails(&["list"]);
    assert!(error.contains("`ferro self update`"), "{error}");
    world.ok(&["version"]);
    world.ok(&["help"]);
    publish("999.0.0");
    let output = update(&["--check"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("A newer FERRO is published"));
    // Said before anything is replaced.
    publish("0.0.1");
    for args in [&["--check"][..], &["--force", "--yes"]] {
        let printed = text(&update(args).stdout);
        assert!(printed.contains("would refuse the database"), "{printed}");
        assert!(printed.contains("ferro.previous"), "{printed}");
    }
    set(schema);
    publish("0.40.0");
    let printed = text(&update(&["--check"]).stdout);
    assert!(!printed.contains("refuse"), "{printed}");
}

/// Where nothing can be written, with the database of an older FERRO.
#[test]
fn what_only_reads_works_where_nothing_can_be_written() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    world.publish("library", "1.0.0", &[]);
    world.publish("tool", "1.0.0", &["library"]);
    world.ok(&["install", "tool"]);
    // As 0.33 left it.
    let database = world.home().join("db/ferro.sqlite");
    let older = rusqlite::Connection::open(&database).unwrap();
    older
        .execute_batch("DROP TABLE quarantine; PRAGMA user_version = 12")
        .unwrap();
    drop(older);
    let before = std::fs::read(&database).unwrap();
    let mode = |mode: u32, directory: u32| {
        std::fs::set_permissions(&database, std::fs::Permissions::from_mode(mode)).unwrap();
        for path in [world.home(), world.home().join("db")] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(directory)).unwrap();
        }
    };
    mode(0o444, 0o555);
    // Root writes everywhere: nothing to see here.
    if std::fs::OpenOptions::new()
        .write(true)
        .open(&database)
        .is_err()
    {
        for args in [
            &["list"][..],
            &["graph"],
            &["why", "library"],
            &["sbom"],
            &["audit"],
            &["info", "tool"],
            &["history"],
            &["outdated"],
            &["clean", "--dry-run"],
            &["cleanup", "--dry-run"],
        ] {
            world.ok(args);
        }
        let error = world.fails(&["pin", "tool"]);
        assert!(error.contains("could not be brought up to date"), "{error}");
        assert_eq!(std::fs::read(&database).unwrap(), before);
    }
    mode(0o644, 0o755);
    world.ok(&["pin", "tool"]);
    assert_ne!(std::fs::read(&database).unwrap(), before);
}

/// Nobody to answer: nothing is done, and it is said why.
#[test]
fn a_question_nobody_can_answer_changes_nothing_and_says_so() {
    let world = World::new();
    world.publish("library", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["library"]);
    world.ok(&["install", "app"]);
    world.ok(&["uninstall", "app"]);
    world.ok(&["profile", "create", "spare"]);
    for args in [&["clean"][..], &["profile", "delete", "spare"]] {
        for more in [&[][..], &["--quiet"], &["--json"]] {
            let error = world.fails(&[args, more].concat());
            let said = "Nothing was changed (`--yes` accepts).";
            assert!(error.contains(said), "{args:?} {more:?}: {error}");
        }
    }
    assert_eq!(world.ok(&["list"]).trim(), "library");
    assert!(world.ok(&["profile", "list"]).contains("spare"));
    world.ok(&["profile", "delete", "spare", "--yes"]);
    assert!(!world.ok(&["profile", "list"]).contains("spare"));
}

#[test]
fn what_nothing_needs_and_stays_is_said_with_the_reason() {
    let world = World::new();
    world.publish("library", "1.0.0", &[]);
    world.publish("library", "2.0.0", &[]);
    world.publish("middle", "1.0.0", &["library"]);
    world.publish("app", "1.0.0", &["middle"]);
    world.ok(&["install", "app"]);
    world.ok(&["install", "--side-by-side", "library@1.0.0"]);
    world.ok(&["uninstall", "app"]);
    let why = world.ok(&["why", "library"]);
    assert!(why.contains("middle → library"), "{why}");
    assert!(
        why.contains("nothing that needs it any more; it stays"),
        "{why}"
    );
    let why = world.ok(&["why", "middle"]);
    assert!(
        why.contains("any more: `ferro autoremove` removes it"),
        "{why}"
    );
    let stays = "library has versions kept side by side (1.0.0)";
    let graph = world.ok(&["graph"]);
    assert!(graph.contains("removes them)\n  middle\n"), "{graph}");
    assert!(
        graph.contains("but they stay") && graph.contains(stays),
        "{graph}"
    );
    for args in [
        &["autoremove", "--dry-run"][..],
        &["clean", "--dry-run"],
        &["autoremove"],
        &["autoremove"],
        &["clean", "--yes"],
    ] {
        let printed = world.ok(args);
        assert!(printed.contains(stays), "{args:?}: {printed}");
    }
    assert_eq!(world.ok(&["list"]).trim(), "library");
    let left = &world.json(&["autoremove"])["left"][0];
    assert_eq!(
        (&left["name"], &left["failed"]),
        (&"library".into(), &false.into())
    );
}

#[test]
fn what_is_installed_is_written_for_others() {
    let world = World::new();
    world.publish("library", "1.0.0", &[]);
    world.publish("tool", "2.0.0", &["library"]);
    world.publish("other", "3.0.0", &[]);
    world.ok(&["install", "tool", "other"]);
    let sbom = |args: &[&str]| -> Value {
        let mut all = vec!["sbom"];
        all.extend(args);
        serde_json::from_str(&world.ok(&all)).unwrap()
    };
    let names = |list: &Value| -> Vec<String> {
        let list = list.as_array().unwrap().iter();
        list.map(|p| p["name"].as_str().unwrap().to_owned())
            .collect()
    };

    let spdx = sbom(&[]);
    assert_eq!(spdx["spdxVersion"], "SPDX-2.3");
    assert_eq!(names(&spdx["packages"]), ["library", "other", "tool"]);
    let tool = &spdx["packages"][2];
    assert_eq!(tool["versionInfo"], "2.0.0");
    assert_eq!(
        tool["checksums"][0]["checksumValue"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    // The server of these tests is this machine: nobody else needs to know it, nor the
    // name the user gave to their registry, nor where FERRO is.
    assert_eq!(tool["downloadLocation"], "NOASSERTION");
    let relations = spdx["relationships"].as_array().unwrap();
    assert!(relations.contains(&serde_json::json!({
        "spdxElementId": "SPDXRef-ferro-tool-2.0.0",
        "relationshipType": "DEPENDS_ON",
        "relatedSpdxElement": "SPDXRef-ferro-library-1.0.0",
    })));
    let cyclonedx = sbom(&["--format", "cyclonedx", "tool"]);
    assert_eq!(cyclonedx["specVersion"], "1.6");
    assert_eq!(names(&cyclonedx["components"]), ["library", "tool"]);
    for text in [spdx.to_string(), cyclonedx.to_string()] {
        let home = world.dir.path().to_str().unwrap();
        assert!(
            !text.contains("127.0.0.1") && !text.contains(home),
            "{text}"
        );
        assert!(!text.contains("test"), "{text}");
    }
    let output = world.ferro(&["sbom"]);
    assert!(text(&output.stderr).contains("were left out: library, other, tool"));
    assert!(world.fails(&["sbom", "nope"]).contains("not installed"));

    // The same state and date give the same file.
    let dated = |date: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_ferro"))
            .args(["sbom", "--format", "cyclonedx"])
            .env("FERRO_HOME", world.home())
            .env("FERRO_HOMEBREW", "0")
            .env("SOURCE_DATE_EPOCH", date)
            .output()
            .unwrap();
        (output.status.success(), text(&output.stdout))
    };
    let (done, first) = dated("1700000000");
    assert!(done && first.contains("2023-11-14T22:13:20Z"), "{first}");
    assert_eq!(dated("1700000000"), (true, first));
    assert!(!dated("yesterday").0 && !dated("-1").0);

    // A file: over a former one, over nothing else.
    let file = world.dir.path().join("x.spdx.json");
    let path = file.to_str().unwrap();
    let written = world.json(&["sbom", "--output", path]);
    assert_eq!(written["packages"], 3);
    let said = world.ok(&["sbom", "tool", "--output", path]);
    assert!(said.contains("written (SPDX 2.3, 2 packages)"), "{said}");
    std::fs::write(&file, "{}").unwrap();
    assert!(
        world
            .fails(&["sbom", "--output", path])
            .contains("no SBOM of FERRO")
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{}");
}

#[test]
fn a_bill_of_materials_is_written_where_it_is_asked_for() {
    use std::os::unix::ffi::OsStrExt;
    let world = World::new();
    world.publish("tool", "2.0.0", &[]);
    world.ok(&["install", "tool"]);
    let sbom = |file: &std::ffi::OsStr| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(["sbom", "--output"])
            .arg(file)
            .env("FERRO_HOME", world.home())
            .env("FERRO_HOMEBREW", "0");
        command
    };
    let whole = |text: &[u8]| serde_json::from_slice::<Value>(text).is_ok();

    // A name that is not UTF-8. macOS refuses it.
    if cfg!(target_os = "linux") {
        let name = std::ffi::OsStr::from_bytes(b"x\xff.json");
        let file = world.dir.path().join(name);
        let output = sbom(file.as_os_str()).output().unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        assert!(whole(&std::fs::read(&file).unwrap()));
    }

    // Straight into a pipe, which is not read first.
    let output = sbom("/dev/stdout".as_ref()).output().unwrap();
    assert!(output.status.success() && whole(&output.stdout));
    let pipe = world.dir.path().join("pipe");
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    let mut writer = sbom(pipe.as_os_str())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    assert!(whole(&std::fs::read(&pipe).unwrap()));
    assert!(writer.wait().unwrap().success());
    assert!(
        !sbom(world.dir.path().as_os_str())
            .status()
            .unwrap()
            .success()
    );

    // The file a link leads to, not the link.
    let (real, link) = (world.dir.path().join("real"), world.dir.path().join("link"));
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let output = sbom(link.as_os_str()).output().unwrap();
    assert!(!output.status.success() && !real.exists());
    assert!(text(&output.stderr).contains("a link to a file that is gone"));
    let former = world.ok(&["sbom", "--format", "cyclonedx"]);
    std::fs::write(&real, former).unwrap();
    assert!(sbom(link.as_os_str()).output().unwrap().status.success());
    assert!(link.is_symlink());
    assert!(std::fs::read_to_string(&real).unwrap().contains("SPDX-2.3"));

    // Cut short, it is no success.
    if let Ok(full) = std::fs::OpenOptions::new().write(true).open("/dev/full") {
        let output = sbom("-".as_ref()).stdout(full).output().unwrap();
        assert!(!output.status.success());
        assert!(text(&output.stderr).contains("cannot write the result"));
    }
}

#[test]
fn the_packages_of_homebrew_are_written_too() {
    let world = World::new();
    let output = with_homebrew(&world, &["sbom", "tool"]).output().unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    let sbom: Value = serde_json::from_slice(&output.stdout).unwrap();
    let packages = sbom["packages"].as_array().unwrap();
    assert_eq!(packages.len(), 2);
    for (package, name) in packages.iter().zip(["library", "tool"]) {
        assert_eq!(package["name"], name);
        // Its receipt says nothing of where it comes from.
        for key in ["downloadLocation", "licenseDeclared", "supplier"] {
            assert_eq!(package[key], "NOASSERTION");
        }
        assert_eq!(package.get("externalRefs"), None);
    }
    // Without them, there is nothing, and the document tells why.
    let nothing: Value = serde_json::from_str(&world.ok(&["sbom"])).unwrap();
    assert_eq!(nothing["packages"], serde_json::json!([]));
    let comment = nothing["comment"].as_str().unwrap();
    assert!(comment.contains("set not to look at the packages of Homebrew"));

    // A Homebrew that is not in it is said to be there: by the document, on the error
    // output, and in JSON.
    let place = world.dir.path().join("prefix").canonicalize().unwrap();
    let place = place.display().to_string();
    std::fs::remove_file(world.home().join("config.toml")).unwrap();
    let output = with_environment(&world, &["sbom"])
        .env("HOMEBREW_PREFIX", &place)
        .output()
        .unwrap();
    let sbom: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(sbom["packages"], serde_json::json!([]));
    let comment = sbom["comment"].as_str().unwrap();
    assert!(comment.contains("has a Homebrew whose packages are not in this list"));
    assert!(!comment.contains(&place));
    let said = text(&output.stderr);
    assert!(
        said.contains(&format!("{place} are not in it: FERRO does not")),
        "{said}"
    );
    let reason = || -> String {
        let file = world.dir.path().join("left.json");
        let args = ["sbom", "--json", "--output", file.to_str().unwrap()];
        let output = with_environment(&world, &args)
            .env("HOMEBREW_PREFIX", &place)
            .output()
            .unwrap();
        let said: Value = serde_json::from_slice(&output.stdout).unwrap();
        let mut all = said["homebrew_left_out"].as_array().unwrap().iter();
        let ours = all.find(|one| one["path"] == place.as_str());
        ours.unwrap()["reason"].as_str().unwrap().to_owned()
    };
    assert!(reason().contains("homebrew.prefix"));
    // Even once FERRO has packages of Homebrew of its own.
    let keg = world.home().join("Cellar/own/1.0");
    std::fs::create_dir_all(&keg).unwrap();
    std::fs::write(keg.join("INSTALL_RECEIPT.json"), "{}").unwrap();
    assert!(reason().contains("packages of its own"));
}

/// `ferro audit --vulnerabilities` for `library` 5.6.0, of homebrew/core, which `tool`
/// needs, and whose sources are those of xz; `tool` and `other` are of nobody known.
///
/// The machine of these tests may have a Homebrew, which is read too: when it matters,
/// the packages are named.
fn vulnerabilities(world: &World, args: &[&str]) -> Output {
    vulnerabilities_with(world, args, |_| ())
}

fn vulnerabilities_with(world: &World, args: &[&str], more: impl Fn(&mut Command)) -> Output {
    use ferro_core::homebrew::{Bottle, BrewFormula, Catalog, Index, Tag, store::Store};
    let prefix = world.dir.path().join("prefix");
    let mut command = with_homebrew(world, &["audit", "--vulnerabilities"]);
    let library = prefix.join("Cellar/library");
    let receipt = r#"{"installed_on_request":false,"source":{"tap":"homebrew/core"}}"#;
    std::fs::remove_dir_all(library.join("1.0")).unwrap();
    std::fs::create_dir_all(library.join("5.6.0")).unwrap();
    std::fs::write(library.join("5.6.0/INSTALL_RECEIPT.json"), receipt).unwrap();
    let config = format!(
        "[homebrew]\nprefix = \"{}\"\napi = \"http://127.0.0.1:9\"\n\
         [security]\nadvisories = \"{}\"\n[download]\nretries = 0\n",
        prefix.display(),
        world.server.url("")
    );
    std::fs::write(world.home().join("config.toml"), config).unwrap();
    let formula = |version: &str| BrewFormula {
        name: "library".into(),
        version: version.into(),
        source: "https://github.com/tukaani-project/xz/releases/download/v5.8.1/x.tgz".into(),
        bottle: Some(Bottle {
            sha256: "0".repeat(64),
            cellar: ":any".into(),
            tag: None,
        }),
        ..BrewFormula::default()
    };
    let catalog = Catalog {
        formulas: vec![formula("5.8.1")],
        ..Catalog::default()
    };
    let platform = ferro_core::Ferro::open(ferro_config::Paths::at(world.home()));
    let version = Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .map(|output| text(&output.stdout).trim().to_owned());
    let tag = Tag::of(platform.unwrap().platform(), version.ok().as_deref()).unwrap();
    let file = Store::new(&world.home().join("homebrew"), &tag).index_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    Index::write(&file, &catalog, &tag).unwrap();
    std::fs::write(file.with_extension("etag"), "").unwrap();
    more(&mut command);
    command.args(args).output().unwrap()
}

/// All the packages of [`vulnerabilities`].
const ALL: [&str; 3] = ["library", "other", "tool"];

#[test]
fn audit_lists_the_known_vulnerabilities() {
    let world = World::new();
    let batch = r#"{"results":[{"vulns":[{"id":"CVE-2024-3094"}]}]}"#;
    world.server.serve("/v1/querybatch", batch);
    let answer = include_str!("../../ferro-core/src/vulns/fixtures/xz.json");
    world.server.serve("/v1/query", answer);

    let output = vulnerabilities(&world, &ALL);
    let printed = text(&output.stdout);
    assert_eq!(output.status.code(), Some(3), "{}", text(&output.stderr));
    for expected in [
        "library 5.6.0 (Homebrew), there because tool → library",
        "CVE-2024-3094       critical",
        // "Up to 5.6.1" does not say that 5.8.1 corrects it.
        "in the versions up to 5.6.0 at least; whether ",
        " 5.8.1 has it is not known",
        "corrected in 5.8.1; ",
        " 5.8.1 does not have it",
        "Not checked: nothing can be said about these",
        "its name is not told to this service: other, tool",
        "1 package(s) checked: 2 vulnerabilities known, in 1 of them. 2 not checked.",
    ] {
        assert!(printed.contains(expected), "{expected}\n{printed}");
    }
    let hint = text(&output.stderr);

    // As `brew vulns --json` says it.
    let output = vulnerabilities(&world, &["library", "other", "--json", "--as-homebrew"]);
    assert_eq!(output.status.code(), Some(1));
    let report: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    let finding = &report["findings"][0];
    assert_eq!(finding["formula"], "library");
    assert_eq!(finding["tag"], "5.6.0");
    assert_eq!(finding["repo_url"], "https://github.com/tukaani-project/xz");
    let first = &finding["vulnerabilities"][0];
    assert_eq!(
        [&first["id"], &first["severity"]],
        ["CVE-2024-3094", "CRITICAL"]
    );
    let fixed = &finding["vulnerabilities"][1]["fixed_versions"];
    assert_eq!(fixed, &serde_json::json!(["5.8.1"]));
    assert_eq!(report["checked"], 1);
    assert_eq!(report["skipped_formulae"], serde_json::json!(["other"]));
    assert_eq!(report["complete"], false);

    // Only those that are asked for count, and it is told that there are others.
    for (asked, code, left, shown) in [
        (&["--severity", "low"][..], 3, 0, "2 vulnerabilities known"),
        (&["--fix-available"], 3, 1, "1 vulnerability known"),
        (&["--no-fix-available"], 3, 1, "1 vulnerability left out"),
        (
            &["--severity", "critical", "--fix-available"],
            0,
            2,
            "none known of those asked for. 2 vulnerabilities left out",
        ),
    ] {
        let asked = [&["library"], asked].concat();
        let output = vulnerabilities(&world, &asked);
        let printed = text(&output.stdout);
        assert_eq!(output.status.code(), Some(code), "{asked:?} {printed}");
        assert!(printed.contains(shown), "{asked:?} {printed}");
        let output = vulnerabilities(&world, &[&asked[..], &["--json"]].concat());
        let report: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
        assert_eq!(report["left_out"]["vulnerabilities"], left, "{asked:?}");
        assert_eq!(report["checked"], 1);
        assert_eq!(report["vulnerable"], u8::from(code == 3));
    }

    let output = vulnerabilities(&world, &["library", "--json"]);
    assert_eq!(output.status.code(), Some(3));
    let report: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    assert_eq!(report["vulnerable"], 1);
    let library = &report["packages"][0];
    assert_eq!(library["status"], "vulnerable");
    assert_eq!(library["needed_by"], serde_json::json!(["tool"]));
    let first = &library["vulnerabilities"][0];
    assert_eq!(first["severity"], "critical");
    assert_eq!(first["corrected_by_upgrade"], Value::Null);
    assert_eq!(library["vulnerabilities"][1]["corrected_by_upgrade"], true);
    assert_eq!(first["because"], "listed");
    // The system of this test may be too old for the packages of Homebrew.
    let held = &library["held"];
    let advised = hint.contains("ferro upgrade library");
    assert_eq!(advised, held.is_null(), "{held} {hint}");
    // Pinned, it does not move: the command that would fail is not advised.
    let pinned = world.dir.path().join("prefix/var/homebrew/pinned");
    std::fs::create_dir_all(&pinned).unwrap();
    std::os::unix::fs::symlink("../../../Cellar/library/5.6.0", pinned.join("library")).unwrap();
    let output = vulnerabilities(&world, &["library"]);
    let printed = text(&output.stdout);
    assert!(
        printed.contains("it stays at this version: it is pinned: `ferro unpin library` first"),
        "{printed}"
    );
    assert!(printed.contains("version 5.8.1 does not have it"));
    assert!(!text(&output.stderr).contains("ferro upgrade"));

    // Those of a Brewfile that are here.
    let file = world.dir.path().join("Brewfile");
    std::fs::write(&file, "brew \"library\"\nbrew \"not-here\"\ncask \"app\"\n").unwrap();
    let asked = format!("--brewfile={}", file.display());
    let output = vulnerabilities(&world, &[&asked, "--json"]);
    let report: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    let packages = report["packages"].as_array().unwrap();
    assert!(packages.iter().any(|p| p["name"] == "library"), "{report}");
    assert!(!packages.iter().any(|p| p["name"] == "other"), "{report}");
    assert_eq!(report["not_installed"], serde_json::json!(["not-here"]));
    std::fs::write(&file, "brew \"not-here\"\n").unwrap();
    let output = vulnerabilities(&world, &[&asked]);
    assert!(output.status.success() && text(&output.stdout).is_empty());
    let said = text(&output.stderr);
    assert!(said.contains("not looked at: not-here"), "{said}");

    // What nobody can be asked about is not said to be safe, and is not a failure.
    let output = vulnerabilities(&world, &["other"]);
    assert!(output.status.success());
    assert!(text(&output.stdout).contains("No package could be checked."));
    // The audit of the files is another command, and asks nothing.
    let asked = world.server.hits("/v1/querybatch");
    world.ok(&["audit"]);
    assert_eq!(world.server.hits("/v1/querybatch"), asked);
    let output = world.ferro(&["audit", "--deep", "--vulnerabilities"]);
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn what_is_known_of_vulnerabilities_only_in_part_is_said() {
    let world = World::new();
    let batch = r#"{"results":[{"vulns":[{"id":"CVE-2026-1"}]}]}"#;
    world.server.serve("/v1/querybatch", batch);
    // Two that this version comes after, by a correction and by the last version known to
    // have it; one that names no version, and one that is not an entry.
    let entry = |id: &str, from: &str, end: &str, to: &str| {
        serde_json::json!({ "id": id, "affected": [{ "ranges": [{
            "type": "GIT", "repo": "https://github.com/tukaani-project/xz",
            "database_specific": { "extracted_events": [{ "source": "AFFECTED_FIELD",
                "range": [{ "introduced": from }, { end: to }] }] },
        }]}],
            // Published by the project.
            "references": [{ "url": "https://github.com/tukaani-project/xz/security/advisories/GHSA-6cc8-p5mm-29w2" }],
            "database_specific": { "cna_assigner": "GitHub_M" } })
    };
    let entries = [
        entry("CVE-2026-1", "1.0", "fixed", "5.2"),
        entry("CVE-2026-2", "1.0", "last_affected", "1.1"),
        entry("CVE-2026-3", "0", "last_affected", "0"),
        7.into(),
    ];
    let answer = serde_json::json!({ "vulns": entries });
    world.server.serve("/v1/query", answer.to_string());

    let output = vulnerabilities(&world, &ALL);
    let printed = text(&output.stdout);
    assert!(output.status.success(), "{}", text(&output.stderr));
    for expected in [
        "Checked in part: how many of the vulnerabilities of their project, at any version, \
         they may have or not (`--json` tells which, and why)\n",
        "library 5.6.0 (Homebrew): 2 of 3, mostly only the commits that correct them are given; \
         1 entries that could not be read\n",
        "1 package(s) checked: none found in what could be compared. 1 checked in part: 3 \
         vulnerabilities they may have or not. 2 not checked.",
    ] {
        assert!(printed.contains(expected), "{expected}\n{printed}");
    }
    assert!(!printed.contains("no vulnerability known"), "{printed}");
    let output = vulnerabilities(&world, &["library", "other", "tool", "--json"]);
    let report: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    assert_eq!(report["homebrew"], "looked_at");
    let total = |name: &str| report[name].as_u64().unwrap();
    assert_eq!(total("checked_in_part"), 1);
    assert_eq!(total("with_entries_not_compared"), 1);
    // Each package is counted once.
    let parts = total("vulnerable") + total("checked_in_part") + total("nothing_known");
    assert_eq!(parts, total("checked"));
    let packages = report["packages"].as_array().unwrap();
    assert_eq!(parts + total("not_checked"), packages.len() as u64);
    let library = packages.iter().find(|p| p["name"] == "library").unwrap();
    assert_eq!(library["status"], "checked_in_part");
    assert_eq!(
        (&library["not_compared"], &library["unreadable"]),
        (&2.into(), &1.into())
    );
    // Each answer has its reason.
    assert_eq!(
        library["clear"],
        serde_json::json!([{ "id": "CVE-2026-1", "because": { "corrected_in": "5.2" } }])
    );
    assert_eq!(
        library["undecided"][0],
        serde_json::json!({ "id": "CVE-2026-2", "because": { "not": "no_correction" } })
    );
}

#[test]
fn the_vulnerabilities_the_sources_disagree_on_are_named_when_they_are_few() {
    let batch = r#"{"results":[{"vulns":[{"id":"CVE-2026-1"}]}]}"#;
    // The NIST gives the correction of the newest branch only, and Bitnami those of all.
    let entry = |id: String, aliases: &[String], ranges: Value| {
        serde_json::json!({ "id": id, "aliases": aliases, "affected": [{ "ranges": [{
            "type": "GIT", "repo": "https://github.com/tukaani-project/xz",
            "database_specific": { "extracted_events": ranges },
        }]}] })
    };
    let range = |from: &str, to: &str| {
        serde_json::json!({ "source": "CPE_RANGE",
            "range": [{ "introduced": from }, { "fixed": to }] })
    };
    // With another one that it has, or not.
    let audit = |count: usize, has_another: bool| {
        let world = World::new();
        world.server.serve("/v1/querybatch", batch);
        let entries = (1..=count).flat_map(|n| {
            let cve = format!("CVE-2026-{n}");
            let all = serde_json::json!([range("0", "5.4.7"), range("5.5.0", "5.6.0")]);
            [
                entry(format!("BIT-xz-2026-{n}"), std::slice::from_ref(&cve), all),
                entry(cve, &[], serde_json::json!([range("0", "5.8.1")])),
            ]
        });
        let found = entry(
            "CVE-2026-9".into(),
            &[],
            serde_json::json!([range("5.6.0", "5.6.2")]),
        );
        let vulns: Vec<Value> = entries.chain(has_another.then_some(found)).collect();
        let answer = serde_json::json!({ "vulns": vulns });
        world.server.serve("/v1/query", answer.to_string());
        let printed = text(&vulnerabilities(&world, &["library"]).stdout);
        let output = vulnerabilities(&world, &["library", "--json"]);
        let report: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
        (printed, report["packages"][0]["undecided"].clone())
    };
    let (printed, undecided) = audit(3, true);
    let expected =
        "    not known: 3 of 4; their sources disagree on CVE-2026-1, CVE-2026-2, CVE-2026-3\n";
    assert!(printed.contains(expected), "{printed}");
    assert_eq!(
        undecided[0],
        serde_json::json!({
            "id": "CVE-2026-1",
            "because": { "not": "disagreement" },
            "sides": {
                "about": "5.6.0",
                "affected": [{ "entry": "CVE-2026-1", "by": "nist",
                    "range": { "from": "beginning", "until": { "fixed": "5.8.1" } } }],
                "not_affected": [{ "entry": "BIT-xz-2026-1", "by": "bitnami",
                    "range": { "from": { "at": "5.5.0" }, "until": { "fixed": "5.6.0" } } }],
            },
        })
    );
    let (printed, undecided) = audit(4, true);
    let expected = "    not known: 4 of 5; their sources disagree on 4 of them\n";
    assert!(printed.contains(expected), "{printed}");
    assert_eq!(undecided.as_array().unwrap().len(), 4);
    // A package of which nothing else is known is not checked, and it is told all the same.
    for (count, which) in [(2, "CVE-2026-1, CVE-2026-2"), (4, "4 of the 4 known")] {
        let (printed, _) = audit(count, false);
        let start = "    among them, their sources disagree: library 5.6.0 (Homebrew) on";
        assert!(printed.contains(&format!("{start} {which}\n")), "{printed}");
    }
}

/// `ferro audit --vulnerabilities` for a user whose packages are in FERRO's directory,
/// next to a Homebrew FERRO does not use: what the machine of this test has is another
/// one, so the packages are named.
fn beside_a_homebrew(world: &World, args: &[&str]) -> Output {
    let mut command = with_environment(world, &["audit", "--vulnerabilities"]);
    let homebrew = world.dir.path().join("homebrew");
    command.env("HOMEBREW_PREFIX", &homebrew);
    command.args(args).output().unwrap()
}

#[test]
fn a_homebrew_that_is_passed_over_is_looked_at_or_said_not_to_be() {
    let world = World::new();
    let homebrew = world.dir.path().join("homebrew");
    std::fs::create_dir_all(homebrew.join("Library/Homebrew")).unwrap();
    std::fs::create_dir_all(homebrew.join("bin")).unwrap();
    std::fs::write(homebrew.join("bin/brew"), "").unwrap();
    // Of a tap: nobody is asked about these.
    let receipt = r#"{"installed_on_request":true,"source":{"tap":"someone/tap"}}"#;
    for keg in [
        homebrew.join("Cellar/theirs/1.0"),
        world.home().join("Cellar/mine/1.0"),
    ] {
        std::fs::create_dir_all(&keg).unwrap();
        std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt).unwrap();
    }
    let config = format!("[security]\nadvisories = \"{}\"\n", world.server.url(""));
    std::fs::write(world.home().join("config.toml"), config).unwrap();

    let output = beside_a_homebrew(&world, &["mine", "theirs"]);
    let printed = text(&output.stdout);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let path = homebrew.display();
    assert!(printed.contains("mine, theirs"), "{printed}");
    let expected = format!("The packages of {path} were read too; FERRO does not use it: ");
    assert!(printed.contains(&expected), "{printed}");
    let output = beside_a_homebrew(&world, &["theirs", "--json"]);
    let report: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    let is_ours = |other: &&Value| other["path"] == homebrew.to_str().unwrap();
    let others = report["other_homebrews"].as_array().unwrap();
    let other = others.iter().find(is_ours).unwrap();
    assert_eq!(other["read"], true);
    let theirs = &report["packages"][0]["other_homebrew"];
    assert_eq!(theirs, homebrew.to_str().unwrap());

    // What needs what there is known too, its applications included.
    let needing = |name: &str| format!(r#"[{{"full_name":"{name}","declared_directly":true}}]"#);
    let shared = homebrew.join("Cellar/shared@2/1.0");
    std::fs::create_dir_all(&shared).unwrap();
    let dependency = receipt.replace("true", "false");
    std::fs::write(shared.join("INSTALL_RECEIPT.json"), dependency).unwrap();
    std::fs::create_dir_all(homebrew.join("opt")).unwrap();
    std::os::unix::fs::symlink(&shared, homebrew.join("opt/shared")).unwrap();
    let whole = receipt.replacen(
        '{',
        &format!(r#"{{"runtime_dependencies":{},"#, needing("shared")),
        1,
    );
    std::fs::write(
        homebrew.join("Cellar/theirs/1.0/INSTALL_RECEIPT.json"),
        whole,
    )
    .unwrap();
    let metadata = homebrew.join("Caskroom/look/.metadata");
    let saved = metadata.join("1.0/20260101000000.000/Casks");
    std::fs::create_dir_all(&saved).unwrap();
    std::fs::write(saved.join("look.json"), "{}").unwrap();
    let whole = format!(
        r#"{{"runtime_dependencies":{{"formula":{}}}}}"#,
        needing("shared@2")
    );
    std::fs::write(metadata.join("INSTALL_RECEIPT.json"), whole).unwrap();
    let output = beside_a_homebrew(&world, &["look", "theirs", "--json"]);
    let report: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    let packages = report["packages"].as_array().unwrap();
    let names: Vec<_> = packages.iter().map(|p| &p["name"]).collect();
    assert_eq!(names, ["look", "shared@2", "theirs"]);
    assert!(
        packages
            .iter()
            .all(|p| p["other_homebrew"] == homebrew.to_str().unwrap())
    );
    assert_eq!(
        packages[1]["needed_by"],
        serde_json::json!(["look (application)", "theirs"])
    );
    assert_eq!(packages[1]["because"].as_array().unwrap().len(), 2);

    // One that cannot be read: nothing is said of what it has, not even its absence.
    std::fs::remove_dir_all(homebrew.join("Cellar")).unwrap();
    std::fs::write(homebrew.join("Cellar"), "").unwrap();
    let output = beside_a_homebrew(&world, &["mine"]);
    let printed = text(&output.stdout);
    let expected = format!("The packages of {path} were NOT looked at");
    assert!(printed.contains(&expected), "{printed}");
    let output = beside_a_homebrew(&world, &["theirs"]);
    assert_eq!(output.status.code(), Some(1));
    let error = text(&output.stderr);
    assert!(error.contains("unless it is in the Homebrew of"), "{error}");
    assert!(world.server.sent("/v1/querybatch").is_empty());
}

#[test]
fn every_homebrew_of_the_machine_is_read() {
    // One that could be used comes after the one of the settings: `/usr/local`, that a
    // Mac kept when it got `/opt/homebrew`.
    let world = World::new();
    let batch = r#"{"results":[{"vulns":[{"id":"CVE-2024-3094"}]}]}"#;
    world.server.serve("/v1/querybatch", batch);
    let answer = include_str!("../../ferro-core/src/vulns/fixtures/xz.json");
    world.server.serve("/v1/query", answer);
    let homebrew = world.dir.path().join("homebrew");
    std::fs::create_dir_all(homebrew.join("Library/Homebrew")).unwrap();
    std::fs::create_dir_all(homebrew.join("bin")).unwrap();
    std::fs::write(homebrew.join("bin/brew"), "").unwrap();
    let keg = homebrew.join("Cellar/library/5.6.1");
    std::fs::create_dir_all(&keg).unwrap();
    let receipt = r#"{"installed_on_request":true,"source":{"tap":"homebrew/core"}}"#;
    std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt).unwrap();
    let audit = |args: &[&str]| {
        vulnerabilities_with(&world, args, |command| {
            command.env("HOMEBREW_PREFIX", &homebrew);
        })
    };

    let output = audit(&["library", "--json"]);
    assert_eq!(output.status.code(), Some(3), "{}", text(&output.stderr));
    let report: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    let packages = report["packages"].as_array().unwrap();
    let found: Vec<_> = packages
        .iter()
        .map(|p| (&p["version"], &p["other_homebrew"], &p["status"]))
        .collect();
    let there = Value::from(homebrew.to_str().unwrap());
    let vulnerable = Value::from("vulnerable");
    assert_eq!(
        found,
        [
            (&"5.6.0".into(), &Value::Null, &vulnerable),
            (&"5.6.1".into(), &there, &vulnerable),
        ]
    );
    let others = report["other_homebrews"].as_array().unwrap();
    assert!(others.iter().any(|other| other["path"] == there));
    let printed = text(&audit(&["library"]).stdout);
    let expected = format!("The packages of {} were read too", homebrew.display());
    assert!(printed.contains(&expected), "{printed}");
}

#[test]
fn an_old_version_kept_beside_is_not_corrected_by_an_upgrade() {
    let world = World::new();
    let batch = r#"{"results":[{"vulns":[{"id":"CVE-2024-3094"}]}]}"#;
    world.server.serve("/v1/querybatch", batch);
    let answer = include_str!("../../ferro-core/src/vulns/fixtures/xz.json");
    world.server.serve("/v1/query", answer);
    let kept = world.dir.path().join("prefix/Cellar/library/5.8.1");
    std::fs::create_dir_all(&kept).unwrap();
    let receipt = r#"{"installed_on_request":false,"source":{"tap":"homebrew/core"}}"#;
    std::fs::write(kept.join("INSTALL_RECEIPT.json"), receipt).unwrap();

    let output = vulnerabilities(&world, &["library"]);
    let printed = text(&output.stdout);
    assert_eq!(output.status.code(), Some(3), "{}", text(&output.stderr));
    for expected in [
        "library 5.6.0 (Homebrew), an old version kept beside the one in use",
        "        corrected in 5.8.1\n",
        "    it is kept beside the one in use: `ferro brew cleanup` removes it\n",
    ] {
        assert!(printed.contains(expected), "{expected}\n{printed}");
    }
    assert!(!printed.contains("the upgrade to"), "{printed}");
    assert!(!text(&output.stderr).contains("ferro upgrade"));
    let output = vulnerabilities(&world, &["library", "--json"]);
    let report: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    let packages = report["packages"].as_array().unwrap();
    let old = packages.iter().find(|p| p["version"] == "5.6.0").unwrap();
    assert_eq!(old["available"], Value::Null);
    assert!(old["held"].as_str().unwrap().contains("ferro brew cleanup"));
    let corrected = &old["vulnerabilities"][1]["corrected_by_upgrade"];
    assert_eq!(corrected, &Value::Null);
}

#[test]
fn the_advice_names_the_package_of_homebrew_when_ferro_has_one_of_that_name() {
    let world = World::new();
    let batch = r#"{"results":[{"vulns":[{"id":"CVE-2024-3094"}]}]}"#;
    world.server.serve("/v1/querybatch", batch);
    let answer = include_str!("../../ferro-core/src/vulns/fixtures/xz.json");
    world.server.serve("/v1/query", answer);
    world.publish("library", "1.0.0", &[]);
    world.ok(&["install", "library"]);

    let output = vulnerabilities(&world, &["library", "--json"]);
    let report: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    let packages = report["packages"].as_array().unwrap();
    let of = |source: &str| packages.iter().find(|p| p["source"] == source).unwrap();
    assert_eq!(of("homebrew")["called"], "homebrew/library");
    assert_eq!(of("ferro")["called"], "library");
    let output = vulnerabilities(&world, &["library"]);
    let hint = text(&output.stderr);
    // The system of this test may be too old for the packages of Homebrew.
    if of("homebrew")["held"].is_null() {
        assert!(hint.contains("`ferro upgrade homebrew/library`"), "{hint}");
    }
    assert!(!hint.contains("`ferro upgrade library`"), "{hint}");
}

#[test]
fn a_notice_is_not_a_vulnerability() {
    let world = World::new();
    let batch = r#"{"results":[{"vulns":[{"id":"RUSTSEC-2025-0174"}]}]}"#;
    world.server.serve("/v1/querybatch", batch);
    let answer = serde_json::json!({ "vulns": [{
        "id": "RUSTSEC-2025-0174",
        "summary": "library is unmaintained",
        "affected": [{
            "ranges": [{ "type": "GIT", "repo": "https://github.com/tukaani-project/xz" }],
            "versions": ["v5.6.0"],
            "database_specific": { "informational": "unmaintained" },
        }],
    }]});
    world.server.serve("/v1/query", answer.to_string());

    let output = vulnerabilities(&world, &["library"]);
    let printed = text(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{printed}");
    let expected = "Notices, which are not vulnerabilities\n    \
                    library 5.6.0 (Homebrew): unmaintained (RUSTSEC-2025-0174)\n";
    assert!(printed.contains(expected), "{printed}");
    let output = vulnerabilities(&world, &["library", "--json"]);
    let report: Value = serde_json::from_str(&text(&output.stdout)).unwrap();
    assert_eq!(report["with_notices"], 1);
    assert_eq!(report["vulnerable"], 0);
    let library = &report["packages"][0];
    assert_eq!(library["vulnerabilities"], serde_json::json!([]));
    assert_eq!(library["notices"][0]["kind"], "unmaintained");
}

#[test]
fn packages_of_homebrew_that_are_not_looked_at_are_said() {
    let world = World::new();
    let output = world.ferro(&["audit", "--vulnerabilities"]);
    let printed = text(&output.stdout);
    assert!(output.status.success());
    assert!(printed.contains("Homebrew were not looked at"), "{printed}");
    assert!(!printed.contains("No package is installed"), "{printed}");
}

#[test]
fn no_answer_about_vulnerabilities_is_an_error() {
    let world = World::new();
    world.server.serve("/v1/querybatch", "{}");
    world.server.fail_first("/v1/querybatch", 1);
    for _ in 0..2 {
        let output = vulnerabilities(&world, &[]);
        assert_eq!(output.status.code(), Some(1));
        assert!(text(&output.stderr).contains("nothing can be said about vulnerabilities"));
        assert!(output.stdout.is_empty(), "{}", text(&output.stdout));
    }
}

/// All the files of a directory, but FERRO's log and lock, and its copy of the catalog of
/// Homebrew, which a dry run looks at too.
fn every_file(root: &Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut found = std::collections::BTreeMap::new();
    let mut left = vec![root.to_path_buf()];
    while let Some(directory) = left.pop() {
        for entry in std::fs::read_dir(directory).unwrap().flatten() {
            let (path, kind) = (entry.path(), entry.file_type().unwrap());
            let name = entry.file_name().to_string_lossy().into_owned();
            let catalog = path.ends_with("ferro/homebrew");
            if catalog || ["logs", "lock"].contains(&&*name) || name.contains("sqlite-") {
                continue;
            }
            let content = if kind.is_symlink() {
                let target = std::fs::read_link(&path).unwrap();
                target.to_string_lossy().into_owned().into_bytes()
            } else if kind.is_dir() {
                left.push(path.clone());
                Vec::new()
            } else {
                std::fs::read(&path).unwrap()
            };
            found.insert(path, content);
        }
    }
    found
}

/// What only shows what would be done changes nothing, even what an interruption left: it
/// is for the next command that does something.
#[test]
fn a_dry_run_changes_nothing() {
    let world = World::new();
    world.publish("app", "1.0.0", &["library"]);
    world.publish("library", "1.0.0", &[]);
    with_homebrew(&world, &[]);
    let mut config = std::fs::read_to_string(world.home().join("config.toml")).unwrap();
    config.push_str("api = \"http://127.0.0.1:9\"\n[download]\nretries = 0\n");
    std::fs::write(world.home().join("config.toml"), config).unwrap();
    let run = |args: &[&str]| with_environment(&world, args).output().unwrap();
    let ok = |args: &[&str]| {
        let output = run(args);
        assert!(
            output.status.success(),
            "{args:?}: {}{}",
            text(&output.stdout),
            text(&output.stderr)
        );
        text(&output.stdout)
    };
    let project = world.dir.path().join("project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(project.join("ferro.toml"), "[tools]\napp = \"1\"\n").unwrap();
    let bundle = world.dir.path().join("bundle.toml").display().to_string();
    for args in [
        &["install", "app"][..],
        &["bundle", "export", &bundle],
        &["profile", "save", "saved"],
        &["snapshot", "create"],
        &["uninstall", "--force", "app"],
    ] {
        ok(args);
    }
    world.publish("library", "1.1.0", &[]);

    // An installation of FERRO and one of Homebrew, both interrupted.
    let database = world.home().join("db/ferro.sqlite");
    let database = rusqlite::Connection::open(database).unwrap();
    let started = "UPDATE transactions SET status = 'started' \
                   WHERE id = (SELECT max(id) FROM transactions)";
    assert_eq!(database.execute(started, []).unwrap(), 1);
    drop(database);
    for leftover in ["tmp/txn-900-replaced", "downloads/a.part"] {
        std::fs::write(world.home().join(leftover), "left").unwrap();
    }
    let operation = world.dir.path().join("prefix/Cellar/.ferro/tool-1-0");
    std::fs::create_dir_all(&operation).unwrap();
    std::fs::write(operation.join("journal"), "tool\0").unwrap();

    let before = every_file(world.dir.path());
    let compare = |args: &[&str]| {
        let after = every_file(world.dir.path());
        for (path, content) in &before {
            assert!(after.get(path) == Some(content), "{args:?}: {path:?}");
        }
        let new = after.keys().find(|path| !before.contains_key(*path));
        assert!(new.is_none(), "{args:?}: {new:?}");
    };
    for args in [
        &["install", "app"][..],
        &["install", "--force", "library"],
        &["upgrade", "library"],
        &["autoremove"],
        &["cleanup"],
        &["cleanup", "--all"],
        &["clean"],
        &["clean", "--deep"],
        &["bundle", "import", &bundle],
        &["bundle", "sync", "--prune", &bundle],
        &["profile", "use", "saved"],
        &["snapshot", "restore"],
        &["brew", "autoremove"],
        &["brew", "cleanup"],
    ] {
        ok(&[args, &["--dry-run"]].concat());
        compare(args);
    }
    let args = ["install", "--dry-run"];
    let output = with_environment(&world, &args)
        .current_dir(&project)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    compare(&args);
    // Nothing to undo, or no catalog: refused, but with nothing changed either.
    for args in [
        &["rollback", "--dry-run"][..],
        &["rollback", "--all", "--dry-run"],
        &["brew", "install", "--dry-run", "tool"],
        &["brew", "upgrade", "--dry-run"],
        &["upgrade", "--dry-run"],
    ] {
        run(args);
        compare(args);
    }
    // And the next command that does something puts all in order.
    ok(&["cleanup", "--all"]);
    assert!(!operation.exists());
    assert_ne!(every_file(world.dir.path()), before);
}

/// Cargo dependencies come from the mirror and the private registry the user has set,
/// are downloaded once for all the builds, and no build gets a credential.
#[test]
fn a_cargo_build_uses_the_settings_of_the_user_and_none_of_their_credentials() {
    use ferro_testkit::{Entry, publish_source, sha256, tar_gz};
    if Command::new("cargo").arg("--version").output().is_err() {
        eprintln!("cargo is not installed: test skipped");
        return;
    }
    let world = World::new();
    let server = &world.server;
    // A registry with one crate, `place`.
    let krate = tar_gz(&[
        Entry::file(
            "place-1.0.0/Cargo.toml",
            "[package]\nname = \"place\"\nversion = \"1.0.0\"\nedition = \"2021\"\n",
        ),
        Entry::file(
            "place-1.0.0/src/lib.rs",
            "pub fn said() -> &'static str { \"from the mirror\" }\n",
        ),
    ]);
    let digest = sha256(&krate);
    let krate_path = "/crates/place-1.0.0.crate";
    server.serve(krate_path, krate);
    let entry = format!(
        "{{\"name\":\"place\",\"vers\":\"1.0.0\",\"deps\":[],\"cksum\":\"{digest}\",\"features\":{{}},\"yanked\":false}}\n"
    );
    let index = |name: &str, auth: bool| {
        let dl = server.url("/crates/{crate}-{version}.crate");
        let config = format!("{{\"dl\":\"{dl}\",\"auth-required\":{auth}}}");
        server.serve(&format!("/{name}/config.json"), config);
        server.serve(&format!("/{name}/pl/ac/place"), entry.clone());
        format!("sparse+{}/", server.url(&format!("/{name}")))
    };
    let (mirror, corp) = (index("mirror", false), index("corp", true));
    let user = world.dir.path().join("user");
    std::fs::create_dir_all(user.join(".cargo")).unwrap();
    std::fs::write(
        user.join(".cargo/config.toml"),
        format!(
            "[source.crates-io]\nreplace-with = \"mirror\"\n[source.mirror]\nregistry = \"{mirror}\"\n[registries.corp]\nindex = \"{corp}\"\ntoken = \"s3cret\"\n"
        ),
    )
    .unwrap();
    let registry = world.home().join("registries/test");
    let publish = |name: &str, dependency: &str, lock: &str| {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nedition = \"2021\"\n\n[dependencies]\nplace = {dependency}\n\n[workspace]\n"
        );
        let mut files = vec![
            (Entry::file("Cargo.toml", &manifest), 0),
            (
                Entry::file(
                    "src/main.rs",
                    "fn main() { println!(\"{}\", place::said()); }\n",
                ),
                0,
            ),
        ];
        if !lock.is_empty() {
            files.push((Entry::file("Cargo.lock", lock), 0));
        }
        let artifact = format!("target/release/{name}");
        publish_source(
            server,
            &registry,
            (name, "1.0.0"),
            &files,
            "system = \"cargo\"",
            &[&artifact],
        );
    };
    let lock = format!(
        "version = 3\n\n[[package]]\nname = \"app\"\nversion = \"1.0.0\"\ndependencies = [\n \"place\",\n]\n\n[[package]]\nname = \"place\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{digest}\"\n"
    );
    publish("app", "\"1.0.0\"", &lock);
    publish(
        "private",
        "{ version = \"1.0.0\", registry = \"corp\" }",
        "",
    );
    // The toolchains of `rustup` stay where they are.
    let rustup = std::env::var_os("RUSTUP_HOME").map_or_else(
        || Path::new(&std::env::var_os("HOME").unwrap_or_default()).join(".rustup"),
        Into::into,
    );
    let ferro = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(args)
            .env("FERRO_HOME", world.home())
            .env("FERRO_HOMEBREW", "0")
            .env("NO_COLOR", "1")
            .env("HOME", &user)
            .env_remove("CARGO_HOME")
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env("no_proxy", "127.0.0.1,localhost");
        if rustup.is_dir() {
            command.env("RUSTUP_HOME", &rustup);
        }
        let output = command.output().unwrap();
        let shown = format!("{}{}", text(&output.stdout), text(&output.stderr));
        (output.status.success(), shown)
    };
    let log = |name: &str| {
        let path = world.home().join(format!("logs/build-{name}-1.0.0.log"));
        std::fs::read_to_string(path).unwrap_or_default()
    };
    assert!(ferro(&["config", "set", "build.sandbox", "auto"]).0);
    let (ok, shown) = ferro(&["install", "app", "--yes"]);
    assert!(ok, "{shown}\n{}", log("app"));
    let app = world.home().join("bin/app");
    let output = Command::new(app).output().unwrap();
    assert_eq!(text(&output.stdout), "from the mirror\n");
    let (ok, shown) = ferro(&["reproduce", "app", "--yes", "--json"]);
    assert!(ok, "{shown}");
    let json = &shown[shown.find('[').unwrap()..=shown.rfind(']').unwrap()];
    let reports: Value = serde_json::from_str(json).unwrap();
    let given = &reports[0]["made_with"]["settings"];
    assert!(
        given["source.crates-io.replace-with"].is_string(),
        "{shown}"
    );
    // Three builds, one download: the crate is shared, and nothing else.
    assert_eq!(server.hits(krate_path), 1);
    let kept = world.home().join("build-cache");
    let mut left = vec![kept.clone()];
    let mut files = Vec::new();
    while let Some(directory) = left.pop() {
        for entry in std::fs::read_dir(directory).unwrap().flatten() {
            match entry.path().is_dir() {
                true => left.push(entry.path()),
                false => files.push(entry.file_name().into_string().unwrap()),
            }
        }
    }
    assert_eq!(files, [format!("{digest}.crate")]);

    // A registry that wants a credential: it is said, and the build does not get it.
    let (ok, shown) = ferro(&["install", "private", "--yes"]);
    assert!(!ok);
    assert!(
        shown.contains("the registry corp wants a credential"),
        "{shown}\n{}",
        log("private")
    );
    assert!(log("private").contains("# credentials not given: registries.corp.token"));
    assert!(!log("private").contains("s3cret") && !shown.contains("s3cret"));

    // A mirror whose address holds a password: Cargo is not given it, and the user is told.
    let hidden = mirror.replace("http://", "http://me:s3cret@");
    let config = format!(
        "[source.crates-io]\nreplace-with = \"mirror\"\n[source.mirror]\nregistry = \"{hidden}\"\n"
    );
    std::fs::write(user.join(".cargo/config.toml"), config).unwrap();
    let (ok, shown) = ferro(&["install", "app", "--force", "--build-from-source", "--yes"]);
    assert!(!ok);
    assert!(
        shown.contains("the mirror mirror, whose address holds one,"),
        "{shown}\n{}",
        log("app")
    );
    assert!(!log("app").contains("s3cret") && !shown.contains("s3cret"));
}

/// A tool installed in the home, like `meson` by `pip install --user`: its modules are
/// not next to it. Told how to show them, then they are found.
#[test]
fn a_tool_in_the_home_of_the_user_finds_its_files_when_they_are_shown() {
    use ferro_testkit::{Entry, publish_source};
    let world = World::new();
    let user = world.dir.path().join("user");
    let bin = user.join(".local/bin");
    let modules = user.join(".local/lib/python3/site-packages");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&modules).unwrap();
    std::fs::write(user.join("private"), "s3cret").unwrap();
    std::fs::write(modules.join("main.sh"), include_str!("meson.sh")).unwrap();
    let meson = "#!/bin/sh\nmain=${PYTHONUSERBASE:-$HOME/.local}/lib/python3/site-packages/main.sh\n[ -f \"$main\" ] || { echo no module mesonbuild >&2; exit 1; }\n. \"$main\"\n";
    std::fs::write(bin.join("meson"), meson).unwrap();
    std::fs::set_permissions(
        bin.join("meson"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    publish_source(
        &world.server,
        &world.home().join("registries/test"),
        ("thing", "1.0.0"),
        &[(Entry::file("thing.sh", "#!/bin/sh\necho thing\n"), 0)],
        "system = \"meson\"",
        &["build/thing"],
    );
    // On macOS a build reads the temporary directory of the user, where this home would be.
    let temp = world.dir.path().join("private/T");
    std::fs::create_dir_all(&temp).unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    let ferro = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_ferro"))
            .args(args)
            .env("FERRO_HOME", world.home())
            .env("FERRO_HOMEBREW", "0")
            .env("NO_COLOR", "1")
            .env("HOME", &user)
            .env("TMPDIR", &temp)
            .env("PATH", format!("{}:{path}", bin.display()))
            .env_remove("PYTHONUSERBASE")
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env("no_proxy", "127.0.0.1,localhost")
            .output()
            .unwrap();
        let shown = format!("{}{}", text(&output.stdout), text(&output.stderr));
        (output.status.success(), shown)
    };
    assert!(ferro(&["config", "set", "build.sandbox", "required"]).0);
    let (ok, shown) = ferro(&["install", "thing", "--yes"]);
    if shown.contains("builds are isolated, and cannot be here") {
        eprintln!("builds cannot be isolated here: test skipped");
        return;
    }
    assert!(!ok);
    let lib = user.join(".local/lib").canonicalize().unwrap();
    let lib = lib.display().to_string();
    let command = "ferro config set build.readable ";
    assert!(shown.contains("no module mesonbuild"), "{shown}");
    let (_, rest) = shown.split_once(command).expect(&shown);
    let readable = rest.split('`').next().unwrap();
    assert_eq!(
        Path::new(readable)
            .canonicalize()
            .unwrap()
            .display()
            .to_string(),
        lib
    );
    assert!(ferro(&["config", "set", "build.readable", readable]).0);
    let (ok, shown) = ferro(&["install", "thing", "--yes"]);
    let log = std::fs::read_to_string(world.home().join("logs/build-thing-1.0.0.log"));
    let log = log.unwrap_or_default();
    assert!(ok, "{shown}\n{log}");
    // The rest of the home is not there.
    assert!(log.contains("home: hidden"), "{log}");
}

/// The disk of the machine may clone or not: each profile has its package whole in both
/// cases, and what is said is what was done.
#[test]
fn a_package_in_two_profiles_is_whole_in_both() {
    use ferro_testkit::{Entry, sha256, tar_gz};
    let world = World::new();
    let archive = tar_gz(&[
        Entry::bin("tool-1.0.0/bin/tool", "#!/bin/sh\necho tool 1.0.0\n"),
        Entry::file("tool-1.0.0/share/data", &"0123456789".repeat(10_000)),
    ]);
    let url = world.server.serve("/tool.tar.gz", archive.clone());
    let formula = ferro_testkit::tool_formula("tool", "1.0.0", &url, &sha256(&archive), &[]);
    let offer = world.dir.path().join("offer");
    std::fs::create_dir_all(offer.join("formulas/tool")).unwrap();
    std::fs::write(offer.join("formulas/tool/tool.toml"), formula).unwrap();
    let registry = "schema = 1\nname = \"offer\"\ndescription = \"Tools\"\n";
    std::fs::write(offer.join("registry.toml"), registry).unwrap();

    world.ok(&["profile", "create", "work"]);
    for profile in ["default", "work"] {
        let offer = offer.to_str().unwrap();
        world.ok(&["--profile", profile, "tap", "add", "offer", offer]);
        world.ok(&["--profile", profile, "install", "offer/tool"]);
    }
    // Written the first time: there was nothing to clone.
    let first = world.json(&["cache", "info"])["cloned"].clone();
    assert_eq!(first, serde_json::json!({ "files": 0, "bytes": 0 }));
    assert!(!world.ok(&["cache", "info"]).contains("cloned"));
    let work = world.json(&["--profile", "work", "cache", "info"])["cloned"].clone();
    let said = world.ok(&["--profile", "work", "cache", "info"]);
    if work["files"] == 0 {
        eprintln!("the disk of this machine has no clones");
        assert!(!said.contains("cloned"), "{said}");
    } else {
        assert_eq!(work, serde_json::json!({ "files": 1, "bytes": 100_000 }));
        assert!(
            said.contains("1 file(s) of the installed packages"),
            "{said}"
        );
    }
    // Changed here, it is not there.
    let data = world.home().join("packages/tool/1.0.0/share/data");
    std::fs::write(&data, "changed").unwrap();
    world.fails(&["verify"]);
    world.ok(&["--profile", "work", "verify"]);
    // Installed again from a copy that is whole, over one that is not.
    world.ok(&["install", "--force", "offer/tool"]);
    world.ok(&["verify"]);
    // Removed here, it stays there.
    world.ok(&["uninstall", "tool"]);
    world.ok(&["--profile", "work", "verify"]);
}

/// The registry in `directory`, as an archive on the server.
fn serve_registry(world: &World, directory: &Path) -> String {
    let mut entries = Vec::new();
    let mut pending = vec![directory.to_owned()];
    while let Some(folder) = pending.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let name = path.strip_prefix(directory).unwrap().to_str().unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            entries.push(ferro_testkit::Entry::file(&format!("r/{name}"), &text));
        }
    }
    let archive = ferro_testkit::tar_gz(&entries);
    world.server.serve("/registry.tar.gz", archive)
}

#[test]
fn a_version_is_withdrawn_and_those_who_have_it_are_told() {
    let world = World::new();
    let publish = |name: &str, version: &str| {
        let root = world.dir.path();
        ferro_testkit::publish_tool(&world.server, root, "acme", name, version, &[]);
    };
    publish("tool", "1.0.0");
    publish("tool", "1.1.0");
    let registry = world.dir.path().join("acme");
    let directory = registry.to_str().unwrap();
    let key = world.dir.path().join("signing.key");
    let key = key.to_str().unwrap();
    let created = world.ok(&["key", "generate", key]);
    let public = created.lines().last().unwrap().to_owned();
    let sign = || world.ok(&["tap", "sign", directory, "--key", key]);
    sign();
    let url = serve_registry(&world, &registry);
    world.ok(&["tap", "add", "acme", &url, "--key", &public]);
    world.ok(&["install", "tool"]);

    // What cannot be shown as it is, or leads somewhere, is not written.
    let withdraw = ["tap", "withdraw", directory, "tool@1.1.0"];
    let with = |more: &[&str]| -> Vec<String> {
        let all = withdraw.iter().chain(more);
        all.map(|text| (*text).to_owned()).collect()
    };
    let refused = |more: &[&str], said: &str| {
        let args = with(more);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let error = world.fails(&args);
        assert!(error.contains(said), "{error}");
        assert!(registry.join("formulas/tool/tool-1.1.0.toml").exists());
    };
    refused(&["--reason", "see https://example.org"], "has an address");
    refused(&["--reason", "a\u{1b}[2Jb"], "one line of plain text");
    refused(
        &["--reason", "it fails", "--instead", "7.0.0"],
        "no such version",
    );
    assert_eq!(world.ferro(&withdraw).status.code(), Some(2), "no reason");

    let reason = "it sends the environment away";
    let args = with(&[
        "--reason",
        reason,
        "--severity",
        "dangerous",
        "--instead",
        "1.0.0",
    ]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = world.ok(&args);
    assert!(done.contains("formulas/tool/1.1.0.withdrawn"), "{done}");
    assert!(done.contains("ferro tap sign"), "{done}");
    publish("just", "1.61.0");
    sign();
    serve_registry(&world, &registry);

    let update = world.ferro(&["update", "acme"]);
    let (said, told) = (text(&update.stdout), text(&update.stderr));
    assert!(said.contains("signed today"), "{said}");
    assert!(said.contains("new: just 1.61.0"), "{said}");
    let why = format!("\"{reason}\"; use 1.0.0 instead");
    let remedy = "`ferro install --force acme/tool@1.0.0` goes back to 1.0.0";
    assert!(told.contains(&why) && told.contains(remedy), "{told}");
    assert!(
        said.contains("1 installed version(s) were withdrawn"),
        "{said}"
    );

    // Every command says it, and changes nothing.
    for command in [
        &["outdated"][..],
        &["upgrade"],
        &["list"],
        &["versions", "tool"],
    ] {
        let output = world.ferro(command);
        assert!(output.status.success());
        let told = text(&output.stderr);
        assert!(told.contains(&why), "{command:?}: {told}");
        assert!(!text(&output.stdout).contains("up to date"), "{command:?}");
    }
    assert!(world.ok(&["info", "tool"]).contains("(installed here)"));
    assert!(world.ok(&["tap", "info", "acme"]).contains("Withdrawn:"));
    for command in ["audit", "doctor"] {
        let output = world.ferro(&[command]);
        assert_eq!(output.status.code(), Some(1), "{command}");
        assert!(text(&output.stdout).contains(&why), "{command}");
    }
    assert!(
        world
            .fails(&["install", "tool@1.1.0", "--force"])
            .contains(&why)
    );
    assert!(world.run_installed("tool").contains("1.1.0"));

    let audit = world.ferro(&["audit"]);
    assert!(text(&audit.stdout).contains("1 package(s) withdrawn as dangerous."));

    // The fields that were there are still there.
    let outdated = world.json(&["outdated"]);
    let row = &outdated[0];
    assert_eq!(row["installed"], "1.1.0");
    assert!(row["available"].is_null());
    assert_eq!(row["withdrawn"]["severity"], "dangerous");
    let list = world.json(&["list"]);
    assert_eq!(list[0]["version"], "1.1.0");
    assert_eq!(list[0]["withdrawn"]["reason"], reason);
    assert_eq!(
        world.json(&["info", "tool"])["withdrawn"][0]["instead"],
        "1.0.0"
    );
    let plan = world.json(&["upgrade", "--dry-run"]);
    assert_eq!(plan["withdrawn"][0]["name"], "tool");

    // What is said does what it says.
    world.ok(&["install", "--force", "acme/tool@1.0.0"]);
    assert_eq!(world.json(&["outdated"]).as_array().unwrap().len(), 0);
    assert!(world.json(&["list"])[0].get("withdrawn").is_none());

    // Taken back: the formula is to be put back by hand.
    let undone = world.ok(&["tap", "withdraw", directory, "tool@1.1.0", "--undo"]);
    assert!(undone.contains("no longer withdrawn"), "{undone}");
    publish("tool", "1.1.0");
    sign();
    serve_registry(&world, &registry);
    let update = world.json(&["update", "acme"]);
    assert_eq!(update[0]["changes"]["restored"][0]["version"], "1.1.0");
    world.ok(&["upgrade"]);
    assert!(world.run_installed("tool").contains("1.1.0"));
}

/// What a registry withdrew, and what only another one has: the user says which one.
#[test]
fn the_same_name_in_another_registry_is_not_taken_in_silence() {
    let world = World::new();
    let registries = world.home().join("registries");
    let publish = |registry: &str, name: &str, version: &str, needs: &[&str]| {
        ferro_testkit::publish_tool(&world.server, &registries, registry, name, version, needs);
    };
    publish("acme", "app", "1.0.0", &["tool"]);
    publish("other", "tool", "9.0.0", &[]);
    publish("other", "theirs", "1.0.0", &["tool"]);
    let acme = registries.join("acme");
    let withdraw = |what: &str| {
        let directory = acme.to_str().unwrap();
        world.ok(&["tap", "withdraw", directory, what, "--reason", "it harms"])
    };
    withdraw("tool");
    let refused = world.fails(&["install", "tool"]);
    assert!(refused.contains("registry `acme` withdrew it"), "{refused}");
    assert!(
        refused.contains("`ferro install other/tool` installs"),
        "{refused}"
    );
    // Its own packages have their own: it is told.
    let taken = world.ferro(&["install", "theirs"]);
    assert!(taken.status.success());
    let said = "warning: registry `acme` withdrew its own tool";
    assert!(
        text(&taken.stderr).contains(said),
        "{}",
        text(&taken.stderr)
    );
    world.ok(&["uninstall", "theirs"]);
    world.ok(&["autoremove"]);
    let plan = world.json(&["install", "theirs", "--dry-run"]);
    assert_eq!(plan["notes"].as_array().unwrap().len(), 1);

    // Held back by another package: one row, and one reason.
    publish("acme", "part", "1.0.0", &[]);
    publish("acme", "uses", "1.0.0", &["part <2"]);
    world.ok(&["install", "uses", "part"]);
    publish("acme", "part", "2.0.0", &[]);
    withdraw("part@1.0.0");
    let outdated = world.json(&["outdated"]);
    assert_eq!(outdated.as_array().unwrap().len(), 1, "{outdated}");
    let remedy = outdated[0]["remedy"].as_str().unwrap();
    assert!(remedy.contains("uses 1.0.0 needs part <2"), "{remedy}");

    // Taken back, one of two ways it is written.
    let directory = acme.to_str().unwrap();
    withdraw("part");
    let undone = world.ferro(&["tap", "withdraw", directory, "part@1.0.0", "--undo"]);
    assert!(!text(&undone.stdout).contains("no longer withdrawn"));
    assert!(text(&undone.stderr).contains("still withdrawn, with the whole package"));
}

/// Its files, and their names, are those of others: nothing of them moves the cursor.
#[test]
fn what_a_registry_writes_does_not_command_the_terminal() {
    let world = World::new();
    let registries = world.home().join("registries");
    ferro_testkit::publish_tool(&world.server, &registries, "acme", "tool", "1.0.0", &[]);
    let tool = registries.join("acme/formulas/tool");
    let version = "schema = 1\nname = \"tool\"\nversion = \"\\u001b[2J1.0\"\ndate = \"2026-12-23\"\nseverity = \"broken\"\nreason = \"x\"\n";
    std::fs::write(tool.join("1.0.withdrawn"), version).unwrap();
    std::fs::write(tool.join("\u{1b}[31mred.toml"), "?").unwrap();
    std::fs::write(tool.join("\u{1b}[31mred.withdrawn"), "?").unwrap();
    let directory = registries.join("acme");
    let directory = directory.to_str().unwrap();
    let key = world.dir.path().join("signing.key");
    let key = key.to_str().unwrap();
    world.ok(&["key", "generate", key]);
    for command in [
        &["doctor"][..],
        &["tap", "info", "acme"],
        &["tap", "list"],
        &["tap", "sign", directory, "--key", key],
        &["tap", "add", "copy", directory],
        &["tap", "info", "copy"],
        &["update"],
        &["search", "tool"],
        &["install", "acme/tool", "--dry-run"],
        &["formula", "check", directory],
    ] {
        let output = world.ferro(command);
        let said = format!("{}{}", text(&output.stdout), text(&output.stderr));
        assert!(!said.contains('\u{1b}'), "{command:?}: {said:?}");
    }
}

/// More than ten changes of a kind are counted.
#[test]
fn update_is_brief_when_much_changes() {
    let world = World::new();
    let publish = |name: &str| {
        let root = world.dir.path();
        ferro_testkit::publish_tool(&world.server, root, "acme", name, "1.0.0", &[]);
    };
    publish("tool");
    let registry = world.dir.path().join("acme");
    let url = serve_registry(&world, &registry);
    world.ok(&["tap", "add", "acme", &url]);
    for number in 10..23 {
        publish(&format!("p{number}"));
    }
    serve_registry(&world, &registry);
    let said = world.ok(&["update", "acme"]);
    assert!(said.contains("p19 1.0.0 and 3 more"), "{said}");
    assert!(!said.contains("p20"), "{said}");
}

/// Makes all that is installed, and was, packages of the official registry.
fn made_official(world: &World) {
    let database = rusqlite::Connection::open(world.home().join("db/ferro.sqlite")).unwrap();
    for table in ["installed", "transactions"] {
        let official = format!("UPDATE {table} SET registry = 'official'");
        database.execute(&official, []).unwrap();
    }
}

/// `python@3.14`, for `ferro install`, is FERRO's own `python3.14`: so it is for the others.
#[test]
fn a_package_of_a_line_answers_to_its_name_at_homebrew() {
    let world = World::new();
    world.publish("python3.14", "3.14.1", &[]);
    world.ok(&["install", "test/python3.14"]);
    // Another registry has its own: only FERRO's official one is meant.
    let said = world.fails(&["verify", "python@3.14"]);
    assert!(said.contains("is not installed"), "{said}");
    made_official(&world);
    let same = |arguments: &str| {
        let run = |name: &str| {
            let of_name = arguments.replace("NAME", name);
            let of_name: Vec<&str> = of_name.split(' ').collect();
            let output = world.ferro(&of_name);
            let said = text(&output.stdout) + &text(&output.stderr);
            (output.status.code(), said)
        };
        let (ours, theirs) = (run("python3.14"), run("python@3.14"));
        assert_eq!(theirs, ours, "{arguments}");
        ours
    };
    let version = "3.14.1";
    for (arguments, code, expected) in [
        ("info NAME", 0, "python3.14"),
        ("why NAME", 0, version),
        ("why --tree NAME", 0, version),
        ("versions NAME", 0, version),
        ("verify NAME", 0, "1 verified"),
        ("audit NAME", 0, version),
        ("graph NAME", 0, version),
        ("upgrade --dry-run NAME", 0, "python3.14"),
        ("--explain uninstall NAME", 0, "python3.14"),
        ("switch NAME 3.14.0", 1, "python3.14"),
        ("services info NAME", 1, "python3.14"),
        ("rollback --dry-run NAME", 0, "python3.14"),
        ("pin NAME", 0, "pinned at 3.14.1"),
    ] {
        let (got, said) = same(arguments);
        assert_eq!(got, Some(code), "{arguments}: {said}");
        assert!(said.contains(expected), "{arguments}: {said}");
    }
    // Both names are of one package.
    let said = world.ok(&["verify", "python3.14", "python@3.14"]);
    assert!(said.contains("1 package checked"), "{said}");
    let sbom = world.json(&["sbom", "python@3.14"]);
    assert!(sbom.to_string().contains("python3.14"), "{sbom}");
    let said = world.ok(&["unpin", "python@3.14"]);
    assert!(said.contains("python3.14   unpinned"), "{said}");

    // The `python` that goes from line to line is another one, in this very version too.
    world.publish("python", "3.14", &[]);
    world.ok(&["install", "test/python"]);
    made_official(&world);
    let left = |name: &str| world.home().join("packages").join(name).exists();
    // The same words would be about one, then about the other.
    for command in ["uninstall", "why", "quarantine"] {
        let said = world.fails(&[command, "python@3.14"]);
        assert!(
            said.contains("`python3.14`, of FERRO, or `python`"),
            "{said}"
        );
    }
    assert!(left("python") && left("python3.14"));
    // With the registry, it is the one that `ferro install` takes.
    let said = world.ok(&["pin", "official/python@3.14"]);
    assert!(said.contains("python3.14   pinned"), "{said}");
    world.ok(&["unpin", "official/python@3.14"]);
    let said = world.ok(&["why", "official/python@3.14"]);
    assert!(said.contains("python3.14 3.14.1"), "{said}");
    world.ok(&["uninstall", "python"]);
    assert!(!left("python") && left("python3.14"));
    world.ok(&["uninstall", "official/python@3.14"]);
    assert!(!left("python3.14"));

    // Gone, it is still the one a rollback brings back.
    world.ok(&["rollback", "python@3.14"]);
    assert!(left("python3.14"));
    // It is not another line.
    let said = world.fails(&["uninstall", "python@3.13"]);
    assert!(said.contains("python 3.13 is not kept"), "{said}");
}

/// The registry a bundle adds does not stay when the bundle is stopped, and it is said.
#[test]
fn a_bundle_that_is_stopped_takes_its_registry_back() {
    let world = World::new();
    let root = world.dir.path();
    publish_tool(&world.server, root, "other", "tool", "1.0.0", &[]);
    let source = root.join("other").display().to_string();
    world.ok(&["tap", "add", "other", &source]);
    world.ok(&["install", "tool"]);
    let exported = world.ok(&["bundle", "export", "-"]);
    world.ok(&["uninstall", "tool"]);
    world.ok(&["tap", "remove", "other"]);
    let file = root.join("bundle.toml").display().to_string();
    let changed = exported.replace("version = \"1.0.0\"", "version = \"1.0.1\"");
    std::fs::write(&file, changed).unwrap();
    for command in [
        &["bundle", "import", &file][..],
        &["snapshot", "restore", "--file", &file],
    ] {
        let output = world.ferro(command);
        assert_eq!(output.status.code(), Some(1), "{command:?}");
        let said = text(&output.stdout);
        assert!(said.contains("registry added"), "{command:?}: {said}");
        assert!(said.contains("registry removed: nothing"), "{said}");
        assert!(!world.ok(&["tap", "list"]).contains("other"));
    }
    std::fs::write(&file, exported).unwrap();
    world.ok(&["bundle", "import", &file]);
    assert!(world.ok(&["tap", "list"]).contains("other"));
}
