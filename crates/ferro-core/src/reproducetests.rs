//! `ferro reproduce`: made-up sources, built twice for real.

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
