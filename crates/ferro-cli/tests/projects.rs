//! What a registry says of the projects of its packages, as the `ferro` binary tells it, and
//! its silence when a registry says nothing.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use ferro_testkit::{TempDir, TestServer, tool_formula};
use serde_json::{Value, json};

/// The file of a directory that was cloned is quoted, and says nothing to the terminal.
#[test]
fn a_file_of_others_does_not_write_to_the_terminal() {
    let world = World::new();
    let project = world.dir.path().join("cloned");
    std::fs::create_dir_all(&project).unwrap();
    let text = "[tools]\n\"\\u001b]0;x\\u0007\\u001b[2Jevil\" = 1\n";
    std::fs::write(project.join("ferro.toml"), text).unwrap();
    for args in [["hook-env", "bash"].as_slice(), &["install"], &["current"]] {
        let (_, out, err) = said(world.command(args).current_dir(&project));
        assert!(err.contains("evil"), "{args:?}: {err}");
        assert!(
            !format!("{out}{err}").contains(['\u{1b}', '\u{7}']),
            "{args:?}"
        );
    }
}

const FACTS: &str = r#"schema = 1
checked = "2026-12-28"

[packages]
"behind" = { repository = "https://github.com/acme/behind", latest = "1.5.0", released = "2026-12-20" }
"former" = { repository = "https://github.com/acme/renamed", latest = "1.4.4", released = "2022-04-26" }
"go" = { repository = "https://go.googlesource.com/go", latest = "1.4.4", released = "2026-12-08", by = "file" }
"gone" = { repository = "https://github.com/acme/gone", archived = ["2026-12-01", "2026-12-08", "2026-12-15"], missing = ["2026-12-01", "2026-12-08", "2026-12-15"] }
"node" = { repository = "https://github.com/acme/node", latest = "1.4.4", released = "2026-12-10" }
"late" = { repository = "https://github.com/acme/late.git", latest = "1.4.4", released = "2022-04-26", checked = "2026-12-21" }
"#;

struct World {
    dir: TempDir,
    server: TestServer,
}

impl World {
    /// A registry `acme`, a directory of this machine, whose packages are at 1.4.4.
    fn new() -> World {
        let world = World {
            dir: TempDir::new("cli-projects"),
            server: TestServer::start(),
        };
        let github = |name: &str| format!("https://github.com/acme/{name}");
        for (name, repository) in [
            ("behind", github("behind")),
            ("former", github("former")),
            ("go", "https://go.googlesource.com/go".to_owned()),
            ("gone", github("gone")),
            ("late", github("late.git")),
            ("node", github("node")),
        ] {
            let url = match name {
                "go" => "https://go.dev/dl/go1.4.4.tar.gz".to_owned(),
                "node" => "https://nodejs.org/dist/v1.4.4/node.tar.gz".to_owned(),
                _ => format!("{repository}/releases/{name}.tar.gz"),
            };
            for version in ["1.4.4", "1.3.0"] {
                let text = tool_formula(name, version, &url, &"0".repeat(64), &[]).replace(
                    "license =",
                    &format!("repository = \"{repository}\"\nlicense ="),
                );
                let directory = world.registry().join("formulas").join(name);
                std::fs::create_dir_all(&directory).unwrap();
                std::fs::write(directory.join(format!("{name}-{version}.toml")), text).unwrap();
            }
        }
        world.ok(&["tap", "add", "acme", path(&world.registry())]);
        world
    }

    fn registry(&self) -> PathBuf {
        self.dir.path().join("acme")
    }

    fn say(&self, text: &str) {
        std::fs::write(self.registry().join("formulas/PROJECTS.health"), text).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(args)
            .env("FERRO_HOME", self.dir.path().join("ferro"))
            .env("FERRO_HOMEBREW", "0")
            .env("NO_COLOR", "1")
            .env_remove("GITHUB_TOKEN");
        // What would be asked of others is asked here, and refused.
        for name in ["HTTPS_PROXY", "https_proxy"] {
            command.env(name, self.server.url(""));
        }
        for name in ["NO_PROXY", "no_proxy", "ALL_PROXY", "all_proxy"] {
            command.env_remove(name);
        }
        command
    }

    /// Its exit code, what it printed, and what it said beside.
    fn ferro(&self, args: &[&str]) -> (i32, String, String) {
        said(&mut self.command(args))
    }

    fn ok(&self, args: &[&str]) -> String {
        let (code, out, err) = self.ferro(args);
        assert_eq!(code, 0, "{args:?}: {out}{err}");
        out
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ok(&[args, &["--json"]].concat())).unwrap()
    }
}

fn said(command: &mut Command) -> (i32, String, String) {
    let output = command.output().unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let code = output.status.code().unwrap();
    (code, text(&output.stdout), text(&output.stderr))
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn info_says_the_day_of_the_latest_release() {
    let world = World::new();
    world.say(FACTS);
    let row = |name: &str| {
        let info = world.ok(&["info", name]);
        let mut lines = info.lines().skip_while(|line| !line.starts_with("Status:"));
        lines.next().unwrap();
        lines.next().map(str::to_owned)
    };
    for (name, expected) in [
        (
            "late",
            "Last release:  1.4.4 on 2022-04-26, the latest of github.com/acme/late on 2026-12-21",
        ),
        (
            "behind",
            "Last release:  1.5.0 on 2026-12-20, the latest of github.com/acme/behind on 2026-12-28; the registry has 1.4.4",
        ),
        (
            "acme/go",
            "Last release:  1.4.4 on 2026-12-08 (the day of its file), the latest of go.dev on 2026-12-28",
        ),
        // It may have published a newer one since that is not followed.
        (
            "acme/node",
            "Last release:  1.4.4 on 2026-12-10, the latest with long-term support of nodejs.org on 2026-12-28",
        ),
        // The registry has the latest, whatever version is asked for.
        (
            "late@1.3.0",
            "Last release:  1.4.4 on 2022-04-26, the latest of github.com/acme/late on 2026-12-21",
        ),
    ] {
        assert_eq!(row(name).as_deref(), Some(expected), "{name}");
    }
    // About another repository.
    assert_eq!(row("former"), None);
    assert!(!world.ok(&["info", "former"]).contains("archived"));
    // Archived: that is what is said, and no day.
    let archived = "Project:       archived since 2026-12-01: it comes from \
                    github.com/acme/gone, which its authors closed to any change";
    assert_eq!(row("gone").as_deref(), Some(archived));
    for name in ["former", "gone"] {
        assert_eq!(world.json(&["info", name]).get("release"), None);
        assert!(!world.ok(&["info", name]).contains("Last release:"));
    }
    assert_eq!(
        world.json(&["info", "acme/go"])["release"],
        json!({
            "version": "1.4.4",
            "on": "2026-12-08",
            "by": "file",
            "from": "go.dev",
            "checked": "2026-12-28",
        })
    );
    assert_eq!(
        world.json(&["info", "behind"])["release"]["by"],
        json!("release")
    );
    let node = world.json(&["info", "acme/node"]);
    assert_eq!(node["release"]["from"], json!("nodejs.org"));
    assert_eq!(node["release"].as_object().unwrap().len(), 5);
    // The formula of a file is of no registry.
    let file = world.registry().join("formulas/late/late-1.4.4.toml");
    assert!(!world.ok(&["info", path(&file)]).contains("Last release:"));
    assert_eq!(world.server.asked(), [""; 0], "nobody is asked");
}

#[test]
fn tap_info_says_when_the_projects_were_looked_at() {
    let world = World::new();
    world.say(FACTS);
    let row = || {
        let info = world.ok(&["tap", "info", "acme"]);
        let mut lines = info.lines().filter(|line| line.starts_with("Projects:"));
        lines.next().map(str::to_owned)
    };
    assert_eq!(
        row().as_deref(),
        Some("Projects:      looked at on 2026-12-28 (6 packages)")
    );
    let info = world.json(&["tap", "info", "acme"]);
    let known = json!({ "checked": "2026-12-28", "packages": 6 });
    assert_eq!(info["projects"], known);
    world.say("schema = 2\n");
    assert_eq!(
        row().as_deref(),
        Some("Projects:      cannot be read: schema 2 needs a newer ferro")
    );
    let info = world.json(&["tap", "info", "acme"]);
    let problem = json!({ "problem": "schema 2 needs a newer ferro" });
    assert_eq!(
        (&info["projects"], &info["formulas"]),
        (&problem, &json!(12))
    );

    // It keeps the registry from being published, not from being used.
    let registry = world.registry();
    let (code, out, _) = world.ferro(&["formula", "check", path(&registry)]);
    assert!(
        code == 1 && out.contains("formulas/PROJECTS.health: schema 2 needs a newer ferro"),
        "{out}"
    );
    let (_, out, err) = world.ferro(&["info", "late"]);
    assert!(out.contains("Status:") && err.is_empty(), "{out}{err}");
    // A package it does not have is pointed out, and that is not a signature to renew.
    let strange = FACTS.replace("\"gone\"", "\"absent\"");
    world.say(&strange);
    let (code, out, err) = world.ferro(&["formula", "check", path(&registry)]);
    assert!(
        code == 0 && out.ends_with("12 formulas: this can be published.\n"),
        "{out}"
    );
    assert!(
        err.contains("is about `absent`, which this registry does not have"),
        "{err}"
    );
}

/// Named itself, or by `formulas/*`.
#[test]
fn the_file_is_not_a_formula_that_is_not_valid() {
    let world = World::new();
    world.say(FACTS);
    let formulas = world.registry().join("formulas");
    let file = formulas.join("PROJECTS.health");
    let said = world.ok(&["formula", "check", path(&file)]);
    assert_eq!(
        said,
        format!("✓ {} what the projects say can be read\n", file.display())
    );
    let all: Vec<PathBuf> = (formulas.read_dir().unwrap())
        .map(|entry| entry.unwrap().path())
        .collect();
    let named: Vec<&str> = all.iter().map(|file| path(file)).collect();
    let said = world.ok(&[&["formula", "check"], &named[..]].concat());
    assert!(
        said.ends_with("12 formulas: this can be published.\n"),
        "{said}"
    );
    // Of many files, only what matters.
    assert!(!said.contains("what the projects say"), "{said}");
    assert_eq!(world.ok(&["formula", "bump", "--check", path(&file)]), "");
    // Nothing is said to be right of what is not there.
    std::fs::remove_file(&file).unwrap();
    for command in [&["formula", "check"][..], &["formula", "bump", "--check"]] {
        let (code, out, err) = world.ferro(&[command, &[path(&file)]].concat());
        assert_eq!(code, 1, "{command:?}: {out}{err}");
        assert!(format!("{out}{err}").contains("cannot read"), "{out}{err}");
    }
}

/// The tests that matter most: a registry without the file, or whose file cannot be read,
/// answers as it always did.
#[test]
fn without_the_file_nothing_is_said() {
    let world = World::new();
    let commands: [&[&str]; 9] = [
        &["info", "late"],
        &["info", "late", "--json"],
        &["search", "late"],
        &["search", "late", "--json"],
        &["list"],
        &["outdated", "--json"],
        &["tap", "list", "--json"],
        &["install", "late", "--dry-run", "--json"],
        &["install", "late", "--explain"],
    ];
    let all = || commands.map(|args| world.ferro(args));
    let before = all();
    assert!(!before[0].1.contains("Last release:"), "{}", before[0].1);
    assert!(!before[1].1.contains("\"release\""), "{}", before[1].1);
    // FERRO's own registry has it or not.
    let taps: Value = serde_json::from_str(&before[6].1).unwrap();
    let of = |tap: &&Value| tap["tap"]["name"] == "acme";
    let ours = taps.as_array().unwrap().iter().find(of).unwrap();
    assert_eq!(ours.get("projects"), None, "{ours}");
    let about = world.ok(&["tap", "info", "acme"]);
    assert!(!about.contains("Projects:"), "{about}");
    world.say("schema = 2\n");
    let after = all();
    for (place, args) in commands.iter().enumerate() {
        if args[0] != "tap" {
            assert_eq!(after[place], before[place], "{args:?}");
        }
    }
}

#[test]
fn asking_the_projects_goes_with_none_of_the_other_options() {
    let world = World::new();
    let registry = world.registry();
    let registry = path(&registry);
    let bump = ["formula", "bump", registry, "--health"];
    for more in [
        &["--version", "2.0.0"][..],
        &["--check"],
        &["--run"],
        &["--run", "--build"],
        &["--run", "--with", "acme"],
        &["--run", "--allow-no-isolation"],
    ] {
        assert_eq!(world.ferro(&[&bump, more].concat()).0, 2, "{more:?}");
    }
    let (code, _, err) = world.ferro(&[&bump[..], &[registry]].concat());
    assert!(code == 1 && err.contains("one registry at a time"), "{err}");
    let formula = world.registry().join("formulas/late/late-1.4.4.toml");
    let (code, _, err) = world.ferro(&["formula", "bump", "--health", path(&formula)]);
    assert!(
        code == 1 && err.contains("is not a FERRO registry"),
        "{err}"
    );
    assert_eq!(world.server.asked(), [""; 0]);
}

/// Nobody answers here: it is said, nothing is lost, and the token is nowhere.
#[test]
fn what_is_not_known_is_said_without_the_token() {
    const SECRET: &str = "ghs_not-to-be-seen";
    let world = World::new();
    world.say(FACTS);
    world.ok(&["config", "set", "download.retries", "0"]);
    let registry = world.registry();
    let bump = ["formula", "bump", "--health", path(&registry), "--verbose"];
    let (code, out, err) = said(world.command(&bump).env("GITHUB_TOKEN", SECRET));
    assert_eq!(code, 0, "{out}{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 8, "{out}");
    assert!(
        lines[0].starts_with(
            "· behind       not known this time: cannot download https://api.github.com/repos/acme/behind: "
        ),
        "{out}"
    );
    // What was seen before stays, and is said to whoever looks after the registry.
    let gone = out.lines().find(|line| line.contains("archived"));
    assert_eq!(
        gone,
        Some("! gone         its repository is archived (since 2026-12-01)")
    );
    assert!(
        out.ends_with("\n0 projects answered of 6: nothing is written\n"),
        "{out}"
    );
    let now = std::fs::read_to_string(registry.join("formulas/PROJECTS.health"));
    assert_eq!(now.unwrap(), FACTS);

    assert!(
        world
            .server
            .asked()
            .contains(&"api.github.com:443".to_owned())
    );
    let log = world.dir.path().join("ferro/logs/ferro.log");
    let log = std::fs::read_to_string(log).unwrap();
    assert!(!log.is_empty());
    for text in [&out, &err, &log] {
        assert!(!text.contains(SECRET), "{text}");
    }
    let looks = said(
        world
            .command(&bump)
            .arg("--json")
            .env("GITHUB_TOKEN", SECRET),
    );
    let json: Value = serde_json::from_str(&looks.1).unwrap();
    assert_eq!(
        (&json["written"], &json["answered"]),
        (&json!(false), &json!(0))
    );
    assert!(!looks.1.contains(SECRET) && !looks.2.contains(SECRET));
}
