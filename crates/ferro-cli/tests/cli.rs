//! The `ferro` binary, from the outside: a made-up registry served by a local HTTP
//! server, and a FERRO home in a temporary directory.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::{Command, Output};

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
    assert!(
        world
            .fails(&["info", "ripgrap"])
            .contains("did you mean ripgrep?")
    );
}

#[test]
fn the_official_packages_are_known_without_a_network() {
    let world = World::new();
    let info = world.ok(&["info", "ripgrep"]);
    assert!(
        info.contains("Registry:      official") && info.contains("Commands:      rg"),
        "{info}"
    );
    assert!(info.contains("not installed"), "{info}");
    let plan = world.json(&["install", "ripgrep", "fd", "bat", "jq", "--dry-run"]);
    let planned: Vec<&str> = plan["planned"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(planned, ["ripgrep", "fd", "bat", "jq"]);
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
    assert_eq!(
        world.json(&["search", "--category", "json"])[0]["name"],
        "jq"
    );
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

    world.ok(&["config", "set", "build.enabled", "false"]);
    world.ok(&["uninstall", "maker"]);
    assert!(
        world
            .fails(&["install", "maker", "--yes"])
            .contains("turned off")
    );
    assert!(
        world
            .fails(&["install", "jq", "--build-from-source", "--dry-run"])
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
        refused.contains("2 formulas are not valid, nothing was written")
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
        assert!(
            script.contains("bundle") && script.contains("rollback"),
            "{shell}"
        );
    }
    let output = world.ferro(&["completions", "tcsh"]);
    assert_eq!(output.status.code(), Some(2));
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
    // It has to be once the registry delegates packages, and is said before.
    let output = world.ferro_in(&formulas, &["formula", "check", "other/tool.toml"]);
    assert!(output.status.success());
    assert!(text(&output.stdout).contains("tool 1.2.0 is valid"));
    let said = text(&output.stderr);
    assert!(
        said.contains(
            "it belongs in formulas/tool/. It is used as long as the registry delegates no package"
        ),
        "{said}"
    );
    std::fs::write(
        world.dir.path().join("ferro-registry.toml"),
        "schema = 1\nversion = 1\nsigned_at = \"\"\nexpires = \"\"\n[[delegation]]\nname = \"team\"\nkey = \"\"\npackages = [\"lib*\"]\n",
    )
    .unwrap();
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
    // A version for one run, installed on the way; the directory keeps its own.
    let once = world.ok_in(&inside, &["x", "tool@1.0.0", "--", "tool"]);
    assert!(once.ends_with("tool 1.0.0\n"), "{once}");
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
        "brew unpin tool",
        "brew unlink tool other",
        "brew link tool other",
        "brew shellenv bash",
        "brew autoremove --dry-run",
        "autoremove --dry-run",
        "list",
        "pins",
        "why library",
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
