//! Versions that differ by what comes after their three numbers only: a day, a build, a fourth
//! number. A version that is named, or written in a file, is that one.

use super::*;

const OLD: &str = "1.0.0+20260101";
const NEW: &str = "1.0.0+20260201";

fn with_builds() -> World {
    let world = World::new();
    for version in [OLD, NEW, "1.0.0.1+2", "1.0.0.1+3"] {
        world.publish("tool", version, &[]);
    }
    world
}

/// What installing `what` puts there, or why it does not.
fn planned(ferro: &Ferro, what: &str, force: bool) -> Result<Vec<String>, String> {
    let options = InstallOptions {
        force,
        ..InstallOptions::default()
    };
    let plan = ferro.plan_install(&targets(&[what]), options);
    let versions = |plan: Plan| {
        let steps = plan.steps.into_iter();
        steps.map(|step| step.formula.package.version).collect()
    };
    plan.map(versions).map_err(|error| error.to_string())
}

#[test]
fn a_build_that_is_asked_for_is_the_one_installed() {
    let world = with_builds();
    let mut ferro = world.ferro();
    let one = |version: &str| Ok(vec![version.to_owned()]);
    for version in [OLD, NEW, "1.0.0.1+2"] {
        let what = format!("tool@{version}");
        assert_eq!(planned(&ferro, &what, false), one(version));
        assert_eq!(planned(&ferro, &what, true), one(version));
    }
    // Without a build, the newest one.
    assert_eq!(planned(&ferro, "tool@1.0.0", false), one("1.0.0.1+3"));
    assert_eq!(planned(&ferro, "tool@1.0.0.1", false), one("1.0.0.1+3"));
    let refused = |ferro: &Ferro, force: bool| {
        let error = planned(ferro, "tool@1.0.0.1+9", force).unwrap_err();
        assert!(
            error.contains("1.0.0.1+9") && error.contains("1.0.0.1+3, 1.0.0.1+2, 1.0.0+20260201"),
            "{error}"
        );
    };
    refused(&ferro, false);

    install(
        &mut ferro,
        &[&format!("tool@{OLD}")],
        InstallOptions::default(),
    )
    .unwrap();
    assert_eq!(version_of(&ferro, "tool").as_deref(), Some(OLD));
    // It is one of 1.0.0, and not another build.
    assert_eq!(planned(&ferro, "tool@1.0.0", false), Ok(Vec::new()));
    assert_eq!(planned(&ferro, &format!("tool@{NEW}"), false), one(NEW));
    assert_eq!(planned(&ferro, &format!("tool@{OLD}"), true), one(OLD));
    refused(&ferro, false);
    refused(&ferro, true);

    // The pin is written as the project writes its versions.
    install(&mut ferro, &["tool@1.0.0.1+2"], InstallOptions::default()).unwrap();
    ferro.pin("tool").unwrap();
    let error = planned(&ferro, "tool@1.0.0.1+3", false).unwrap_err();
    assert!(error.contains("pinned at 1.0.0.1+2"), "{error}");
}

#[test]
fn a_directory_gets_the_build_it_asks_for() {
    let world = with_builds();
    let ferro = world.ferro();
    let want = |text: &str| ferro_project::Want::parse(text).unwrap();
    let provision = ferro.plan_tool(None, "tool", &want(OLD)).unwrap();
    let Provision::Install(plan) = provision else {
        panic!("{provision:?}");
    };
    assert_eq!(plan.steps[0].formula.package.version, OLD);
    let error = ferro.plan_tool(None, "tool", &want("1.0.0+3")).unwrap_err();
    assert!(error.to_string().contains(NEW), "{error}");
}

#[test]
fn a_bundle_and_a_snapshot_bring_back_their_build() {
    let world = with_builds();
    let mut ferro = world.ferro();
    let to = |ferro: &mut Ferro, version: &str| {
        let what = format!("tool@{version}");
        install(ferro, &[&what], InstallOptions::default()).unwrap();
        assert_eq!(version_of(ferro, "tool").as_deref(), Some(version));
    };
    to(&mut ferro, NEW);
    let newer = ferro.bundle_export().unwrap();
    to(&mut ferro, OLD);
    let older = ferro.snapshot_take().unwrap();
    // Towards the one that was corrected, then back.
    let synced = ferro.bundle_sync(&newer, false, &mut Silent).unwrap();
    assert_eq!(synced.installed.len(), 1);
    assert_eq!(version_of(&ferro, "tool").as_deref(), Some(NEW));
    assert!(ferro.bundle_diff(&newer).unwrap().is_empty());
    let restored = ferro.snapshot_restore(&older, &mut Silent).unwrap();
    assert_eq!(restored.synced.installed.len(), 1);
    assert_eq!(version_of(&ferro, "tool").as_deref(), Some(OLD));
    // Nothing to do when it is there.
    assert!(ferro.plan_bundle(&older).unwrap().steps.is_empty());
}

#[test]
fn the_name_of_a_line_is_its_package() {
    let world = World::new();
    let ferro = world.ferro();
    // Those there are, whichever they are this year.
    let line = ferro
        .registries()
        .formulas()
        .find_map(|(_, f)| f.package.name.strip_prefix("python3."))
        .unwrap()
        .to_owned();
    let (asked, package) = (format!("python@3.{line}"), format!("python3.{line}"));
    for asked in [asked.clone(), format!("official/{asked}")] {
        let plan = ferro
            .plan_install(&targets(&[&asked]), InstallOptions::default())
            .unwrap();
        assert_eq!(names(&plan), [(&*package, true)]);
        let info = ferro.info(&Target::parse(&asked).unwrap()).unwrap();
        assert_eq!(info.formula.package.name, package);
    }
    // Another registry, that is named or has the version asked for, is the one that is meant.
    let version = format!("3.{line}.0");
    world.publish("python", "3.0.1", &[]);
    let with = world.ferro();
    let error = planned(&with, &format!("test/{asked}"), false).unwrap_err();
    assert!(error.contains("3.0.1"), "{error}");
    world.publish("python", &version, &[]);
    let with = world.ferro();
    let info = with.info(&Target::parse(&asked).unwrap()).unwrap();
    assert_eq!(
        (info.registry.as_str(), info.formula.package.version),
        ("test", version)
    );
    // A directory runs `python3`, which the package of a line has not: it is only named.
    let want = ferro_project::Want::parse(&format!("3.{line}.99")).unwrap();
    let error = ferro.plan_tool(None, "python", &want).unwrap_err();
    let error = error.to_string();
    assert!(
        error.contains(&format!("`{package}` is the package of that line")),
        "{error}"
    );
}
