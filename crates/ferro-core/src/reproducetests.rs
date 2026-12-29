//! `ferro reproduce`: made-up sources, built twice for real.

use std::os::unix::fs::PermissionsExt;

use ferro_build::{Cause, Tool};
use ferro_testkit::{Entry, TempDir, TestServer, publish_source};

use super::*;

struct World {
    dir: TempDir,
    server: TestServer,
}

impl World {
    fn new() -> World {
        World {
            dir: TempDir::new("reproduce"),
            server: TestServer::start(),
        }
    }

    /// A package whose build runs `script`, which makes its command and `data`.
    fn publish(&self, name: &str, script: &str) {
        let script = format!("printf '#!/bin/sh\\necho {name}\\n' > {name}\n{script}\n");
        publish_source(
            &self.server,
            &self.paths().registries().join("test"),
            (name, "1.0.0"),
            &[(Entry::file("build.sh", &script), 1_600_000_000)],
            "system = \"custom\"\ncommand = \"sh build.sh\"",
            &[name, "data"],
        );
    }

    fn paths(&self) -> Paths {
        Paths::at(self.dir.path().join("ferro"))
    }

    /// With two jobs for the first build, so one for the second. `sandbox`: `off`,
    /// where a build must see its real directory.
    fn ferro(&self, sandbox: &str) -> Ferro {
        let mut ferro = Ferro::open(self.paths()).unwrap();
        ferro.set_config("build.jobs", "2").unwrap();
        ferro.set_config("build.sandbox", sandbox).unwrap();
        ferro
    }
}

fn reproduce(ferro: &mut Ferro, name: &str) -> Reproduction {
    let subject = ferro.subject(&Target::parse(name).unwrap()).unwrap();
    let report = ferro.reproduce(&subject, &mut Silent).unwrap();
    // Nothing is left behind.
    let left = std::fs::read_dir(ferro.paths().tmp()).unwrap().count();
    assert_eq!(left, 0);
    report
}

fn build(ferro: &mut Ferro, name: &str) {
    let targets = [Target::parse(name).unwrap()];
    let plan = ferro
        .plan_install(&targets, InstallOptions::default())
        .unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
}

/// The only difference of a report: the content of `data`.
fn content(report: &Reproduction) -> ferro_build::Explanation {
    assert!(!report.reproducible && !report.proved());
    match &report.differences[..] {
        [Difference::Content { path, explanation }] if path == "data" => explanation.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_source_gives_the_same_package_and_the_installed_one_is_it() {
    let world = World::new();
    // What a build would take from the user, the machine and the moment.
    world.publish(
        "steady",
        "{ date; echo $SOURCE_DATE_EPOCH $LC_ALL $USER; umask; } > data; test \"$(cat data | head -n 1)\" || exit 1; sed 1d data > d; mv d data",
    );
    let mut ferro = world.ferro("auto");
    let report = reproduce(&mut ferro, "steady");
    assert!(report.reproducible && report.proved(), "{report:?}");
    assert_eq!((report.files, &report.differences[..]), (2, &[][..]));
    assert!(report.installed.is_none());
    let varied: Vec<&str> = report.conditions.iter().map(|c| c.what).collect();
    assert_eq!(varied[..3], ["directory", "time", "parallel jobs"]);
    assert!(report.conditions.iter().all(|c| c.first != c.second));
    assert!(report.made_with.tools.iter().any(|t| t.name == "make"));
    assert_eq!(report.made_with.source_date, 1_600_000_000);
    assert!(report.logs.iter().all(|log| log.is_file()), "{report:?}");
    // Nothing was installed.
    assert!(ferro.list().unwrap().is_empty());

    build(&mut ferro, "steady");
    let mut package = ferro.installed("steady").unwrap().unwrap();
    let mut record: Record = serde_json::from_str(package.made_with.as_deref().unwrap()).unwrap();
    assert_eq!((record.jobs, record.builder.as_str()), (2, "custom"));
    let report = reproduce(&mut ferro, "steady");
    let installed = report.installed.as_ref().unwrap();
    assert_eq!((installed.verdict, installed.changes.len()), ("same", 0));
    assert!(report.proved());

    // Changed since: that is what is said, and not that its build is another one.
    let file = ferro.paths().package_dir("steady", "1.0.0").join("data");
    std::fs::write(&file, "changed").unwrap();
    let report = reproduce(&mut ferro, "steady");
    let installed = report.installed.as_ref().unwrap();
    assert_eq!(installed.verdict, "modified");
    assert_eq!(installed.modified, ["data"]);
    assert!(report.reproducible && !report.proved());

    // Installed like that, from other tools: the ones that changed are named.
    package.files = ferro.db.files("steady").unwrap();
    let digest = ferro_security::hash_file(&file).unwrap().to_string();
    for file in package.files.iter_mut().filter(|f| f.path == "data") {
        file.digest.clone_from(&digest);
    }
    ferro.db.record_installed(&package).unwrap();
    let installed = reproduce(&mut ferro, "steady").installed.unwrap();
    assert_eq!(installed.verdict, "different");
    record.tools.push(Tool {
        name: "yacc".to_owned(),
        version: "1.9".to_owned(),
    });
    package.made_with = serde_json::to_string(&record).ok();
    ferro.db.record_installed(&package).unwrap();
    let installed = reproduce(&mut ferro, "steady").installed.unwrap();
    assert_eq!(installed.verdict, "toolchain");
    assert_eq!(installed.changes.len(), 1);
    assert_eq!(installed.changes[0].what, "yacc");
}

#[test]
fn a_build_that_writes_its_path_is_found_and_isolated_ones_are_all_alike() {
    let world = World::new();
    world.publish("placed", "pwd > data");
    let mut ferro = world.ferro("off");
    let explanation = content(&reproduce(&mut ferro, "placed"));
    assert_eq!(explanation.causes, [Cause::Path]);
    assert!(explanation.complete && explanation.place.is_none());

    // On Linux, isolated builds all see the same path: no difference, and it is said.
    if !matches!(Isolation::detect(), Ok(Isolation::Bubblewrap { .. })) {
        return;
    }
    ferro.set_config("build.sandbox", "required").unwrap();
    let report = reproduce(&mut ferro, "placed");
    assert!(report.reproducible, "{report:?}");
    assert!(
        report.notes.iter().any(|n| n.contains("/ferro/build")),
        "{report:?}"
    );
}

#[test]
fn a_build_that_writes_the_time_is_found_and_the_installed_one_cannot_be_proved() {
    let world = World::new();
    world.publish("dated", "date +%H:%M:%S > data");
    let mut ferro = world.ferro("auto");
    build(&mut ferro, "dated");
    // The new builds are of another second.
    std::thread::sleep(std::time::Duration::from_millis(1_100));
    let report = reproduce(&mut ferro, "dated");
    let explanation = content(&report);
    assert_eq!(explanation.causes, [Cause::Time]);
    assert!(explanation.complete);
    assert_eq!(report.installed.unwrap().verdict, "unstable");
}

#[test]
fn permissions_are_compared_and_what_has_no_known_cause_is_only_shown() {
    let world = World::new();
    // The number of jobs, which should change nothing, does here.
    world.publish(
        "moded",
        "echo x > data; case \"$MAKEFLAGS\" in -j1) chmod +x data ;; esac",
    );
    world.publish("odd", "echo \"with $MAKEFLAGS\" > data");
    let mut ferro = world.ferro("auto");
    assert_eq!(
        reproduce(&mut ferro, "moded").differences,
        [Difference::Mode {
            path: "data".to_owned(),
            first: "0644".to_owned(),
            second: "0755".to_owned(),
        }]
    );
    let explanation = content(&reproduce(&mut ferro, "odd"));
    assert!(!explanation.complete && explanation.causes.is_empty());
    let place = explanation.place.unwrap();
    assert_eq!(
        (
            place.at.as_str(),
            place.first.as_str(),
            place.second.as_str()
        ),
        ("line 1", "with -j2", "with -j1")
    );
}

#[test]
fn what_cannot_be_built_again_is_refused_before_anything_runs() {
    let world = World::new();
    world.publish("steady", "echo x > data");
    ferro_testkit::publish_tool(
        &world.server,
        &world.paths().registries(),
        "test",
        "ready",
        "1.0.0",
        &[],
    );
    let mut ferro = world.ferro("auto");
    let subject = |ferro: &Ferro, name| ferro.subject(&Target::parse(name).unwrap());
    assert!(matches!(
        subject(&ferro, "ready"),
        Err(Error::NotBuildable { .. })
    ));
    ferro.set_config("build.enabled", "false").unwrap();
    assert!(matches!(
        subject(&ferro, "steady"),
        Err(Error::CannotReproduce { .. })
    ));
}

/// One installed package, and what a new report says of it.
fn verdict(ferro: &mut Ferro, name: &str) -> InstalledCheck {
    reproduce(ferro, name).installed.unwrap()
}

/// A cache is not shared: a build that keeps there what it took at random is not
/// compared with itself.
#[test]
fn what_a_build_left_is_not_found_by_the_next_one() {
    let world = World::new();
    world.publish(
        "cached",
        "for d in $CARGO_HOME $HOME; do f=$d/kept; [ -f $f ] || od -An -N8 -tx1 /dev/urandom > $f; cat $f; done > data",
    );
    let mut ferro = world.ferro("auto");
    let explanation = content(&reproduce(&mut ferro, "cached"));
    assert!(!explanation.complete, "{explanation:?}");
    // Nor by the installation, nor by the builds that follow it.
    build(&mut ferro, "cached");
    let left = ferro.paths().root.join("build-cache");
    assert!(!left.exists(), "nothing was downloaded, nothing is kept");
}

#[test]
fn a_part_that_is_not_steady_does_not_hide_the_rest() {
    let world = World::new();
    world.publish("mixed", "{ date +%H:%M:%S; echo same; } > data");
    world.publish(
        "random",
        "od -An -N8 -tx1 /dev/urandom > data; echo same >> data",
    );
    let mut ferro = world.ferro("auto");
    // Installed with another second line, that both new builds agree on.
    for (name, line) in [("mixed", "another"), ("random", "another")] {
        build(&mut ferro, name);
        let file = ferro.paths().package_dir(name, "1.0.0").join("data");
        let text = std::fs::read_to_string(&file).unwrap();
        let first = text.lines().next().unwrap();
        std::fs::write(&file, format!("{first}\n{line}\n")).unwrap();
        let mut package = ferro.installed(name).unwrap().unwrap();
        package.files = ferro.db.files(name).unwrap();
        let digest = ferro_security::hash_file(&file).unwrap().to_string();
        for file in package.files.iter_mut().filter(|f| f.path == "data") {
            file.digest.clone_from(&digest);
        }
        ferro.db.record_installed(&package).unwrap();
        assert_eq!(verdict(&mut ferro, name).verdict, "undecided", "{name}");
        // What is known to have changed is said rather than that.
        let mut record: Record =
            serde_json::from_str(package.made_with.as_deref().unwrap()).unwrap();
        record.variables.insert("CC".to_owned(), "other".to_owned());
        package.made_with = serde_json::to_string(&record).ok();
        ferro.db.record_installed(&package).unwrap();
        assert_eq!(verdict(&mut ferro, name).verdict, "toolchain", "{name}");
    }
}

#[test]
fn the_packages_a_build_uses_are_written_down() {
    let world = World::new();
    world.publish("gen", "echo one > data");
    let packages = world.paths().packages();
    world.publish(
        "uses",
        &format!("cat {}/gen/1.0.0/data > data", packages.display()),
    );
    let formula = world
        .paths()
        .registries()
        .join("test/formulas/uses/uses-1.0.0.toml");
    let text = std::fs::read_to_string(&formula).unwrap();
    let needs = "[dependencies]\npackages = [\"gen\"]\n\n[build]";
    std::fs::write(&formula, text.replace("[build]", needs)).unwrap();
    let mut ferro = world.ferro("auto");
    build(&mut ferro, "uses");
    let same = verdict(&mut ferro, "uses");
    assert_eq!(same.verdict, "same");
    let used = same.made_with.unwrap().packages;
    assert_eq!((used.len(), used[0].name.as_str()), (1, "gen"));
    // The same version, with other files.
    std::fs::write(packages.join("gen/1.0.0/data"), "two\n").unwrap();
    let other = verdict(&mut ferro, "uses");
    assert_eq!(other.verdict, "toolchain");
    assert_eq!(other.changes[0].what, "package gen");
}

#[test]
fn a_package_changed_since_its_installation_is_said_to_be_changed() {
    let world = World::new();
    world.publish("steady", "chmod +x steady; echo x > data");
    let mut ferro = world.ferro("auto");
    build(&mut ferro, "steady");
    let file = ferro.paths().package_dir("steady", "1.0.0").join("data");
    let mode = |mode| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode));
    for changed in [0o600, 0o755] {
        mode(changed).unwrap();
        let found = verdict(&mut ferro, "steady");
        assert_eq!(found.verdict, "modified");
        assert_eq!(found.modified, ["data (permissions)"]);
    }
    mode(0o644).unwrap();
    assert_eq!(verdict(&mut ferro, "steady").verdict, "same");
    let inspected = ferro.quarantine_inspect("steady", &mut Silent).unwrap();
    ferro.quarantine("steady", "a trial", &inspected).unwrap();
    let found = verdict(&mut ferro, "steady");
    assert_eq!((found.verdict, found.quarantined), ("modified", true));
    assert_eq!(found.modified, ["steady (permissions)"]);
}

#[test]
fn a_package_built_by_another_formula_is_not_compared() {
    let world = World::new();
    world.publish("steady", "echo x > data");
    let mut ferro = world.ferro("auto");
    build(&mut ferro, "steady");
    let formula = world
        .paths()
        .registries()
        .join("test/formulas/steady/steady-1.0.0.toml");
    let text = std::fs::read_to_string(&formula).unwrap();
    let file = world.dir.path().join("steady.toml");
    let subject = |ferro: &Ferro, text: &str| {
        std::fs::write(&file, text).unwrap();
        let target = Target::parse(file.to_str().unwrap()).unwrap();
        ferro.subject(&target).unwrap()
    };
    // A file, the same or not: the installed one came from a registry.
    let changed = text.replace("sh build.sh", "sh build.sh; echo more >> data");
    for text in [&text, &changed] {
        let subject = subject(&ferro, text);
        assert!(subject.installed.is_none());
        assert!(
            subject
                .apart
                .unwrap()
                .contains("built by the formula of test")
        );
    }
    // Installed from this file, then the file changed.
    let targets = [Target::parse(file.to_str().unwrap()).unwrap()];
    let options = InstallOptions {
        force: true,
        ..InstallOptions::default()
    };
    let plan = ferro.plan_install(&targets, options).unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    assert!(subject(&ferro, &changed).installed.is_some());
    let other = subject(&ferro, &text);
    assert!(other.installed.is_none());
    assert!(other.apart.unwrap().contains("not built by this formula"));
}

#[test]
fn what_another_moment_or_another_user_would_change_is_noted() {
    let world = World::new();
    world.publish("minute", "date '+%b %d %H:%M' > data");
    world.publish("homed", "echo $HOME > data");
    let mut ferro = world.ferro("auto");
    let mut report = reproduce(&mut ferro, "minute");
    if !report.reproducible {
        // The two builds were on each side of a minute.
        report = reproduce(&mut ferro, "minute");
    }
    let noted = |report: &Reproduction, text: &str| report.notes.iter().any(|n| n.contains(text));
    assert!(
        noted(&report, "the hour and minute of its build"),
        "{report:?}"
    );
    // The home of a build is its own: another one for each, or the same for all.
    let report = reproduce(&mut ferro, "homed");
    let home = std::env::var("HOME").unwrap_or_default();
    assert!(!report.made_with.paths.contains(&home));
    match report.reproducible {
        true => assert!(noted(&report, "/ferro/home"), "{report:?}"),
        false => assert_eq!(content(&report).causes, [Cause::Path]),
    }
    ferro.set_config("build.sandbox", "off").unwrap();
    let report = reproduce(&mut ferro, "homed");
    assert_eq!(content(&report).causes, [Cause::Path]);
    assert!(noted(&report, "they were not isolated"));
}

/// Only for a user who is not root, whom permissions do not stop.
#[test]
fn directories_a_build_made_read_only_are_removed() {
    let world = World::new();
    world.publish(
        "closed",
        "for d in $HOME $TMPDIR $PWD; do mkdir -p $d/go/mod/x; echo x > $d/go/mod/x/a; chmod -R a-w $d/go; done; echo x > data",
    );
    let mut ferro = world.ferro("auto");
    build(&mut ferro, "closed");
    // It says itself that nothing is left.
    assert!(reproduce(&mut ferro, "closed").reproducible);

    // One that was killed: the next command that removes what is left can.
    let tmp = ferro.paths().tmp();
    let mut closed = Vec::new();
    for name in ["reproduce-1", "txn-99-build-tmp"] {
        let directory = tmp.join(name).join("home/go/x");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("a"), "x").unwrap();
        closed.push(directory);
    }
    // The logs of the trials go with those of the installations.
    let logs = ferro.paths().logs();
    assert!(logs.join("reproduce-1-closed-1.0.0.log").exists());
    drop(ferro);
    for directory in &closed {
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o555)).unwrap();
    }
    let mut ferro = world.ferro("auto");
    let plan = ferro.plan_clean(true).unwrap();
    let counted = plan.items.iter().find(|i| i.kind == "logs").unwrap().count;
    assert_eq!(counted, 3, "one installation, two trials");
    ferro.clean(&plan).unwrap();
    assert_eq!(std::fs::read_dir(tmp).unwrap().count(), 0);
    assert!(!logs.join("reproduce-1-closed-1.0.0.log").exists());
}

/// The dates of a `.zip` are of two seconds: quick builds must not share one.
#[test]
fn an_archive_that_holds_the_time_is_never_the_same() {
    let world = World::new();
    // The header of a file in a `.zip`, with the date and time of now.
    world.publish(
        "zipped",
        "set -- $(date '+%Y %m %d %H %M %S' | sed 's/ 0/ /g'); t=$(($4*2048+$5*32+$6/2)); d=$((($1-1980)*512+$2*32+$3)); o() { printf \"\\\\$(printf %03o $1)\"; }; { printf 'PK\\003\\004\\024\\000\\000\\000\\000\\000'; o $((t%256)); o $((t/256)); o $((d%256)); o $((d/256)); } > data",
    );
    let mut ferro = world.ferro("auto");
    for _ in 0..3 {
        let report = reproduce(&mut ferro, "zipped");
        let explanation = content(&report);
        assert_eq!(explanation.causes, [Cause::Time], "{report:?}");
        assert!(explanation.complete);
        assert!(report.notes.iter().any(|n| n.contains("in an archive")));
    }
}

/// Neither when both are in the same slot, nor only on one parity of the clock.
#[test]
fn the_second_build_starts_at_another_kind_of_moment() {
    let mut record: Record = serde_json::from_str(
        r#"{"ferro":"","system":"","builder":"","tools":[],"variables":{},"jobs":1,"source_date":0,"paths":[],"started_at":100,"finished_at":100}"#,
    )
    .unwrap();
    let mut start = |started: u64, finished: u64| {
        (record.started_at, record.finished_at) = (started, finished);
        (finished..)
            .find(|now| crate::reproduce::apart(&record, *now))
            .unwrap()
    };
    assert_eq!((start(100, 100), start(101, 101)), (103, 104));
    assert_eq!((start(100, 101), start(100, 102)), (103, 105));
    for (started, finished) in [(100, 100), (101, 107), (7, 90)] {
        let next = start(started, finished);
        assert!(next / 2 > finished / 2 && next % 2 != started % 2);
        assert!(next <= finished + 3, "nobody waits for long");
    }
}

#[test]
fn a_version_kept_side_by_side_is_compared_like_the_one_in_use() {
    let world = World::new();
    world.publish("steady", "echo one > data");
    let tests = world.paths().registries().join("test/formulas/steady");
    let formula = std::fs::read_to_string(tests.join("steady-1.0.0.toml")).unwrap();
    let newer = tests.join("steady-2.0.0.toml");
    let write = |command: &str| {
        let text = formula.replacen("version = \"1.0.0\"", "version = \"2.0.0\"", 1);
        std::fs::write(&newer, text.replace("sh build.sh", command)).unwrap();
    };
    write("sh build.sh; echo two > data");
    let mut ferro = world.ferro("auto");
    build(&mut ferro, "steady@1.0.0");
    let plan = ferro.plan_side_by_side("steady@2.0.0").unwrap();
    ferro.install_side_by_side(&plan, &mut Silent).unwrap();
    // The formula it was built with, and not the one that took its place.
    write("sh build.sh; echo three > data");
    drop(ferro);
    let mut ferro = world.ferro("auto");
    let target = Target::parse("steady@2.0.0").unwrap();
    let subject = ferro.subject(&target).unwrap();
    assert_eq!(subject.installed.unwrap().version, "2.0.0");
    assert_eq!(subject.apart, None);
    let found = verdict(&mut ferro, "steady@2.0.0");
    assert_eq!(found.verdict, "same", "{found:?}");
    assert_eq!(verdict(&mut ferro, "steady").verdict, "same");
    let file = ferro.paths().package_dir("steady", "2.0.0").join("data");
    std::fs::write(file, "tampered").unwrap();
    let found = verdict(&mut ferro, "steady@2.0.0");
    assert_eq!(
        (found.verdict, &found.modified[..]),
        ("modified", &["data".to_owned()][..])
    );
    assert_eq!(verdict(&mut ferro, "steady@1.0.0").verdict, "same");
    // The quarantine of the one in use is not its own.
    let inspected = ferro.quarantine_inspect("steady", &mut Silent).unwrap();
    ferro.quarantine("steady", "a trial", &inspected).unwrap();
    assert!(!verdict(&mut ferro, "steady@2.0.0").quarantined);
}

#[test]
fn a_build_that_is_not_the_one_installed_is_not_taken_for_it() {
    let world = World::new();
    world.publish("steady", "echo one > data");
    let directory = world.paths().registries().join("test/formulas/steady");
    let first = directory.join("steady-1.0.0.toml");
    let formula = std::fs::read_to_string(&first).unwrap();
    for build in ["1", "2"] {
        let version = format!("version = \"1.0.0+{build}\"");
        let text = formula.replacen("version = \"1.0.0\"", &version, 1);
        std::fs::write(directory.join(format!("steady-{build}.toml")), text).unwrap();
    }
    std::fs::remove_file(first).unwrap();
    let mut ferro = world.ferro("auto");
    build(&mut ferro, "steady@1.0.0+1");
    let subject = |what: &str| ferro.subject(&Target::parse(what).unwrap()).unwrap();
    assert!(subject("steady@1.0.0+1").installed.is_some());
    let other = subject("steady@1.0.0+2");
    assert_eq!(other.formula.package.version, "1.0.0+2");
}

/// Installed with a number of jobs, then tried with others.
#[test]
fn the_number_of_jobs_is_among_what_changed() {
    let world = World::new();
    let mut ferro = world.ferro("auto");
    let mut installed = |name: &str, script: &str, jobs: [&str; 2]| {
        world.publish(name, script);
        drop(std::mem::replace(&mut ferro, world.ferro("auto")));
        ferro.set_config("build.jobs", jobs[0]).unwrap();
        build(&mut ferro, name);
        ferro.set_config("build.jobs", jobs[1]).unwrap();
        verdict(&mut ferro, name)
    };
    // One job then four and two, which agree: what changed is said.
    let serial = "case $MAKEFLAGS in *j1) echo serial;; *) echo parallel;; esac > data";
    let found = installed("serial", serial, ["1", "4"]);
    assert_eq!(found.verdict, "toolchain");
    let changes = &found.changes;
    assert_eq!(
        (changes.len(), changes[0].what.as_str()),
        (1, ferro_build::JOBS)
    );
    assert_eq!(
        (changes[0].first.as_str(), changes[0].second.as_str()),
        ("1", "4")
    );
    // What the second build gives, to the byte, or to the permissions.
    let found = installed("uneven", serial, ["1", "2"]);
    assert_eq!(found.verdict, "unstable");
    let moded = "echo x > data; case $MAKEFLAGS in *j1) chmod +x data;; esac";
    assert_eq!(installed("moded", moded, ["1", "2"]).verdict, "unstable");
}

#[test]
fn a_directory_added_to_a_package_is_a_change_of_it() {
    let world = World::new();
    world.publish("steady", "echo x > data");
    let mut ferro = world.ferro("auto");
    build(&mut ferro, "steady");
    let package = ferro.paths().package_dir("steady", "1.0.0");
    std::fs::create_dir_all(package.join("cache/empty")).unwrap();
    let found = verdict(&mut ferro, "steady");
    assert_eq!(
        (found.verdict, &found.modified[..]),
        ("modified", &["cache/".to_owned()][..])
    );
}

/// A source made today: whose date a file holds cannot be told, and that is said.
#[test]
fn the_date_of_today_is_noted_even_when_it_is_that_of_the_source() {
    let world = World::new();
    let now = ferro_db::now();
    publish_source(
        &world.server,
        &world.paths().registries().join("test"),
        ("fresh", "1.0.0"),
        &[(
            Entry::file("build.sh", "echo x > fresh; date +%F > data"),
            now.unsigned_abs(),
        )],
        "system = \"custom\"\ncommand = \"sh build.sh\"",
        &["fresh", "data"],
    );
    let report = reproduce(&mut world.ferro("auto"), "fresh");
    let doubt = "which is also that of its source";
    assert!(report.notes.iter().any(|n| n.contains(doubt)), "{report:?}");
}

#[test]
fn what_two_builds_agree_on_is_packed_to_be_published() {
    let world = World::new();
    world.publish("tool", "echo a > data; echo MIT > LICENSE");
    world.publish("moves", "date +%N > data");
    let mut ferro = world.ferro("off");
    let out = world.dir.path().join("out");
    let mut pack = |name: &str| {
        let subject = ferro.subject(&Target::parse(name).unwrap()).unwrap();
        let report = ferro.reproduce_packed(&subject, Some(&out), &mut Silent);
        report.unwrap().packed
    };
    assert_eq!(pack("moves"), None);
    let first = pack("tool").unwrap();
    let bytes = std::fs::read(&first.file).unwrap();
    // Another time, the same bytes.
    let again = pack("tool").unwrap();
    assert_eq!(again, first);
    assert_eq!(std::fs::read(&again.file).unwrap(), bytes);

    let platform = first.platform;
    let name = format!("tool-1.0.0-{}-{}.tar.gz", platform.os, platform.arch);
    assert_eq!(first.file, out.join(&name));
    let unpacked = world.dir.path().join("unpacked");
    ferro_archive::extract(
        &first.file,
        ferro_model::ArchiveFormat::TarGz,
        &unpacked,
        &ferro_archive::Options::default(),
    )
    .unwrap();
    let read = |name: &str| std::fs::read_to_string(unpacked.join(name)).unwrap();
    assert_eq!([read("LICENSE"), read("data")], ["MIT\n", "a\n"]);
    let source = read("SOURCE.txt");
    assert!(
        source.starts_with("tool 1.0.0, compiled by FERRO from this source:\nhttp"),
        "{source}"
    );
    let mode = |name: &str| {
        let known = std::fs::metadata(unpacked.join(name)).unwrap();
        known.permissions().mode() & 0o777
    };
    assert_eq!([mode("tool"), mode("data")], [0o755, 0o644]);

    // Its place in the formula.
    let formula = world
        .paths()
        .registries()
        .join("test/formulas/tool/tool-1.0.0.toml");
    let text = || std::fs::read_to_string(&formula).unwrap();
    let before = text();
    let at = "https://example.org/made";
    let archives = std::slice::from_ref(&first.file);
    let written = ferro.formula_binaries(&formula, archives, at).unwrap();
    assert_eq!(
        written,
        archives.iter().map(|_| first.clone()).collect::<Vec<_>>()
    );
    let read = ferro_formula::parse(&text(), "tool").unwrap();
    let binary = read.binary_for(platform).unwrap();
    assert_eq!(binary.url, format!("{at}/{name}"));
    assert_eq!(binary.sha256, first.sha256);
    let subject = ferro.subject(&Target::parse("tool").unwrap()).unwrap();
    assert!(subject.formula.source.is_some());

    let other = out.join("tool-0.9.0-linux-x86_64.tar.gz");
    std::fs::copy(&first.file, &other).unwrap();
    for (archives, at, why) in [
        (vec![other], at, "is not an archive of tool 1.0.0"),
        (vec![], "http://example.org/", "is not an HTTPS address"),
    ] {
        let error = ferro.formula_binaries(&formula, &archives, at).unwrap_err();
        assert!(error.to_string().contains(why), "{error}");
    }
    ferro.formula_binaries(&formula, &[], at).unwrap();
    assert_eq!(text(), before);
}
