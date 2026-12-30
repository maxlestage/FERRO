//! What GitHub runs to publish FERRO: the scripts and the steps of its workflows, as they are
//! written, with a `gh` and a `curl` that ask nobody anything.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ferro_testkit::TempDir;

/// Says what it was asked for in `gh.log`. The runs of the CI are those of `runs`, their
/// archives those of `runs/<number>`, and a signature is good when it says so.
const GH: &str = r#"#!/bin/sh
echo "gh $*" >> "$WORLD/gh.log"
case "$1 $2" in
"api "*)
    while [ $# -gt 1 ]; do [ "$1" != --jq ] || filter=$2; shift; done
    jq -r "$filter" "$WORLD/runs.json" ;;
"run download")
    run=$3
    while [ $# -gt 1 ]; do shift; done
    [ -d "$WORLD/runs/$run" ] && mkdir -p "$1" && cp -r "$WORLD/runs/$run" "$1/" ;;
"attestation verify")
    grep -q "signed by ci.yml on refs/heads/dev" "$3.sigstore.json" ;;
esac
"#;

/// The site is the folder `site`; `offline` is there when it does not answer.
const CURL: &str = r#"#!/bin/sh
to=/dev/stdout fails= code=
while [ $# -gt 0 ]; do
    case "$1" in
    -o) to=$2; shift ;;
    -w) code=yes; shift ;;
    -f*) fails=yes ;;
    http*) file="$WORLD/site/${1##*/dl/}" ;;
    esac
    shift
done
if [ -e "$WORLD/offline" ]; then exit 6; fi
if [ -f "$file" ]; then
    cat "$file" > "$to"
    [ -z "$code" ] || printf 200
else
    [ -z "$fails" ] || exit 22
    echo "not found" > "$to"
    [ -z "$code" ] || printf 404
fi
"#;

const PLATFORMS: [&str; 4] = [
    "linux-x86_64",
    "linux-aarch64",
    "macos-aarch64",
    "macos-x86_64",
];

struct World {
    dir: TempDir,
}

impl World {
    fn new(label: &str) -> World {
        let world = World {
            dir: TempDir::new(label),
        };
        for folder in ["bin", "site", "runs", "tmp"] {
            fs::create_dir_all(world.at(folder)).expect("a folder");
        }
        for (name, text) in [("gh", GH), ("curl", CURL)] {
            let file = world.at("bin").join(name);
            fs::write(&file, text).expect("a program");
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).expect("its mode");
        }
        world.write("runs.json", r#"{"workflow_runs":[]}"#);
        world
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.at(path);
        fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        fs::write(file, text).expect("a file");
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.at(path)).unwrap_or_default()
    }

    /// An archive as the CI keeps it, `signed` or not.
    fn archive(&self, folder: &str, name: &str, version: &str, signed: bool) {
        let text = format!("{name} {version}\n");
        let file = format!("{folder}/{name}");
        self.write(&file, &text);
        let digest = ferro_testkit::sha256(text.as_bytes());
        self.write(&format!("{file}.sha256"), &format!("{digest}  {name}\n"));
        self.write(
            &format!("{file}.json"),
            &format!("{{\"version\": \"{version}\"}}\n"),
        );
        if signed {
            self.write(
                &format!("{file}.sigstore.json"),
                "signed by ci.yml on refs/heads/dev\n",
            );
        }
    }

    /// What the CI run `run` kept: FERRO `version`, and the catalog `catalog`.
    fn run_of(&self, run: u32, version: &str, catalog: Option<&str>) {
        for platform in PLATFORMS {
            let name = format!("ferro-{platform}.tar.gz");
            self.archive(
                &format!("runs/{run}/ferro-{platform}"),
                &name,
                version,
                true,
            );
        }
        if let Some(number) = catalog {
            let folder = format!("runs/{run}/ferro-catalog");
            self.archive(&folder, "ferro-catalog.tar.gz", number, true);
        }
    }

    /// What the site has.
    fn site(&self, version: &str, catalog: Option<&str>) {
        self.archive("site", "ferro-linux-x86_64.tar.gz", version, true);
        if let Some(number) = catalog {
            self.archive("site", "ferro-catalog.tar.gz", number, true);
        }
    }

    fn command(&self, program: &str) -> Command {
        let mut path = vec![self.at("bin")];
        path.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let mut command = Command::new(program);
        command
            .current_dir(self.dir.path())
            .env("PATH", std::env::join_paths(path).expect("a path"))
            .env("WORLD", self.dir.path())
            .env("TMPDIR", self.at("tmp"))
            .env("RUNNER_TEMP", self.at("tmp"))
            .env("GITHUB_REPOSITORY", "owner/FERRO")
            .env("GITHUB_REPOSITORY_OWNER", "owner")
            .env("GITHUB_RUN_ID", "77")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        for who in ["AUTHOR", "COMMITTER"] {
            command
                .env(format!("GIT_{who}_NAME"), "Test")
                .env(format!("GIT_{who}_EMAIL"), "test@example.org");
        }
        command
    }

    fn publish(&self, run: &str) -> Output {
        let _ = fs::remove_dir_all(self.at("dl"));
        let mut command = self.command("sh");
        command.arg(root().join("scripts/binaries.sh"));
        command.arg("dl").arg(run);
        ferro_testkit::output_of(&mut command)
    }

    fn sh(&self, folder: &str, script: &str) -> Output {
        let mut command = self.command("bash");
        command.current_dir(self.at(folder)).args(["-ec", script]);
        ferro_testkit::output_of(&mut command)
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn said(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The commands of the step `name` of a workflow.
fn step(workflow: &str, name: &str) -> String {
    let file = root().join(".github/workflows").join(workflow);
    let text = fs::read_to_string(file).expect("the workflow");
    let from = text.find(&format!("- name: {name}\n")).expect("the step");
    let mut lines = text[from..].lines();
    let run = lines.find(|line| line.trim() == "run: |").expect("its run");
    let deep = run.len() - run.trim_start().len();
    lines
        .take_while(|line| line.is_empty() || line.len() - line.trim_start().len() > deep)
        .map(|line| format!("{}\n", line.trim_start_matches(' ')))
        .collect()
}

#[test]
fn what_the_ci_signed_is_published() {
    let world = World::new("publish");
    world.site("0.9.0", Some("100"));
    world.run_of(5, "0.10.0", Some("200"));
    let output = world.publish("5");
    assert!(output.status.success(), "{}", said(&output));
    assert_eq!(
        world.read("dl/ferro-macos-aarch64.tar.gz"),
        "ferro-macos-aarch64.tar.gz 0.10.0\n"
    );
    assert!(world.read("dl/ferro-catalog.tar.gz.json").contains("200"));
    // The same once more: a deployment started again.
    world.site("0.10.0", Some("200"));
    assert!(world.publish("5").status.success());
}

/// The branch of a pull request of somebody else can be named `dev` too, and its CI succeeds.
#[test]
fn the_run_of_a_fork_is_not_taken() {
    let world = World::new("publish-fork");
    world.write(
        "runs.json",
        r#"{"workflow_runs":[
            {"id": 9, "event": "pull_request", "head_repository": {"full_name": "other/FERRO"}},
            {"id": 8, "event": "push", "head_repository": {"full_name": "other/FERRO"}},
            {"id": 5, "event": "push", "head_repository": {"full_name": "owner/FERRO"}}]}"#,
    );
    world.run_of(9, "9.9.9", Some("900"));
    world.run_of(8, "8.8.8", Some("800"));
    world.run_of(5, "0.10.0", Some("200"));
    let output = world.publish("");
    assert!(output.status.success(), "{}", said(&output));
    assert!(
        world
            .read("dl/ferro-linux-x86_64.tar.gz")
            .contains("0.10.0")
    );
}

#[test]
fn nothing_unsigned_changed_or_missing_is_published() {
    let world = World::new("publish-unsigned");
    world.site("0.9.0", None);
    let refused = |what: &str, why: &str| {
        let output = world.publish("5");
        assert!(!output.status.success(), "{what}: {}", said(&output));
        assert!(said(&output).contains(why), "{what}: {}", said(&output));
    };
    let binary = "runs/5/ferro-macos-aarch64/ferro-macos-aarch64.tar.gz";
    world.run_of(5, "0.10.0", Some("200"));
    fs::remove_file(world.at(&format!("{binary}.sigstore.json"))).unwrap();
    refused("without a signature", "is not signed");
    world.write(
        &format!("{binary}.sigstore.json"),
        "signed by other.yml on refs/heads/dev\n",
    );
    refused(
        "signed by another workflow",
        "was not signed by the CI of dev",
    );
    world.run_of(5, "0.10.0", Some("200"));
    world.write(binary, "something else\n");
    refused("changed", "is not the one that was built");
    fs::remove_dir_all(world.at("runs/5/ferro-macos-aarch64")).unwrap();
    refused("without a platform", "no binary for macos-aarch64");
    fs::remove_dir_all(world.at("runs/5")).unwrap();
    refused("without a run", "could not be read");
    world.write("offline", "");
    refused("without an answer of the site", "could not be read");
}

/// The first deployment of all: nothing is taken away from anyone.
#[test]
fn a_site_that_has_nothing_yet_can_be_without_binaries() {
    let world = World::new("publish-first");
    let output = world.publish("");
    assert!(output.status.success(), "{}", said(&output));
    assert!(
        said(&output).contains("::warning::"),
        "{}",
        said(&output)
    );
}

#[test]
fn an_older_ferro_or_catalog_does_not_come_back() {
    let world = World::new("publish-older");
    world.site("0.10.0", Some("1000"));
    world.run_of(5, "0.9.0", Some("1100"));
    let output = world.publish("5");
    assert!(!output.status.success(), "{}", said(&output));
    assert!(
        said(&output).contains("FERRO 0.10.0 is published"),
        "{}",
        said(&output)
    );
    // The same version, built from an older commit.
    world.run_of(5, "0.10.0", Some("900"));
    let output = world.publish("5");
    assert!(!output.status.success(), "{}", said(&output));
    assert!(
        said(&output).contains("Catalog 1000 is published"),
        "{}",
        said(&output)
    );
}

#[test]
fn the_catalog_that_is_published_stays_when_the_run_has_none() {
    let world = World::new("publish-catalog");
    world.site("0.9.0", Some("100"));
    world.run_of(5, "0.10.0", None);
    let output = world.publish("5");
    assert!(output.status.success(), "{}", said(&output));
    for file in ["", ".sha256", ".json", ".sigstore.json"] {
        let name = format!("ferro-catalog.tar.gz{file}");
        assert_eq!(
            world.read(&format!("dl/{name}")),
            world.read(&format!("site/{name}"))
        );
    }
    // Not one that nobody signed.
    world.write("site/ferro-catalog.tar.gz.sigstore.json", "nobody\n");
    assert!(!world.publish("5").status.success());
}

/// Two pushes to dev; the CI of the first one ends last.
#[test]
fn the_slower_ci_does_not_publish_again() {
    let world = World::new("publish-slower");
    let output = world.sh(
        ".",
        "git init -q --bare origin.git; git init -q -b master work; cd work
         git remote add origin ../origin.git
         for text in 0 A B; do
             echo $text > file; git add file; git commit -qm $text
             [ $text != 0 ] || { git push -q origin master; git checkout -qb dev; }
             git rev-parse HEAD > ../$text
         done
         git push -q origin dev",
    );
    assert!(output.status.success(), "{}", said(&output));
    let merge = step("ci.yml", "Merge ${{ github.ref_name }}");
    for (commit, deployed) in [("B", true), ("A", false), ("B", true)] {
        let sha = world.read(commit);
        let output = world.sh(
            "work",
            &format!(
                "export BRANCH=dev SHA={} GITHUB_OUTPUT=../output
                 : > ../output
                 git fetch -q origin; git checkout -qB master origin/master\n{merge}",
                sha.trim()
            ),
        );
        assert!(output.status.success(), "{}", said(&output));
        assert_eq!(
            world.read("output").contains("deploy=yes"),
            deployed,
            "{commit}: {}",
            said(&output)
        );
    }
}

/// Mondays without a change of any formula.
#[test]
fn a_catalog_that_is_missing_or_about_to_expire_is_made_again() {
    let commit = step("catalog.yml", "Commit to dev");
    for (expires, again) in [
        (None, true),
        (Some("null"), true),
        (Some("2020-01-01"), true),
        (Some("2199-01-01"), false),
    ] {
        let world = World::new("publish-monday");
        if let Some(day) = expires {
            world.write(
                "site/ferro-catalog.tar.gz.json",
                &format!("{{\"expires\": \"{day}\"}}"),
            );
        }
        world.write("work/registry/file", "x");
        let output = world.sh("work", "git init -q; git add .; git commit -qm 0");
        assert!(output.status.success(), "{}", said(&output));
        // `date` of macOS reads days in another way: these steps run on Linux.
        if cfg!(target_os = "linux") {
            let output = world.sh("work", &commit);
            assert!(output.status.success(), "{}", said(&output));
            let asked = world.read("gh.log").contains("workflow run ci.yml");
            assert_eq!(asked, again, "{expires:?}: {}", said(&output));
        }
    }
}

/// A formula that was changed on dev while its source was compiled.
#[test]
fn what_was_changed_while_it_was_compiled_is_left() {
    let world = World::new("publish-made");
    for name in ["tree", "other"] {
        let formula = format!("formulas/{name}/{name}.toml");
        world.write(&format!("plan/before/{formula}"), "version = 1\n");
        world.write(&format!("plan/registry/{formula}"), "version = 2\n");
        world.write(&format!("registry/{formula}"), "version = 1\n");
    }
    world.write(
        "plan/list",
        "other 2 linux x86_64\ntree 2 linux x86_64\ntree 2 linux aarch64\n",
    );
    world.write("registry/formulas/tree/tree.toml", "corrected\n");
    let mut command = world.command("sh");
    command
        .arg(root().join("scripts/made.sh"))
        .args(["take", "registry", "plan"]);
    let output = ferro_testkit::output_of(&mut command);
    assert!(output.status.success(), "{}", said(&output));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "other 2 linux x86_64\n"
    );
    assert!(said(&output).contains("::warning::tree was changed on dev"));
    assert_eq!(
        world.read("registry/formulas/tree/tree.toml"),
        "corrected\n"
    );
    assert_eq!(
        world.read("registry/formulas/other/other.toml"),
        "version = 2\n"
    );
}
