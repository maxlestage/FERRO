//! What an interruption leaves, and what a rollback puts back.

use super::*;

fn registry_archive(formulas: &[(&str, String)]) -> Vec<u8> {
    let entries: Vec<ferro_testkit::Entry> = formulas
        .iter()
        .map(|(path, text)| {
            ferro_testkit::Entry::file(&format!("registry-main/formulas/{path}"), text)
        })
        .collect();
    ferro_testkit::tar_gz(&entries)
}

/// `ferro update` cut in the middle, then the registry publishes: the next one takes what is
/// published, not the start of the old archive and the end of the new one.
#[test]
fn a_registry_cut_in_the_middle_is_refreshed_once_it_changed() {
    let world = World::new();
    let formula = |version| served_formula(&world, "tool", version);
    let first = registry_archive(&[("tool/tool-1.0.0.toml", formula("1.0.0"))]);
    let url = world.server.serve("/registry.tar.gz", first.clone());
    let mut ferro = world.ferro();
    ferro.tap_add("community", &url, None).unwrap();
    ferro.set_config("download.retries", "0").unwrap();

    world
        .server
        .cut_once_after("/registry.tar.gz", first.len() / 2);
    let report = ferro.update(Some("community")).unwrap();
    assert!(report[0].error.is_some(), "it was cut: {report:?}");

    let second = registry_archive(&[
        (
            "fresh/fresh-1.0.0.toml",
            served_formula(&world, "fresh", "1.0.0"),
        ),
        ("tool/tool-1.0.0.toml", formula("1.0.0")),
    ]);
    assert!(second.len() > first.len() / 2);
    world.server.serve("/registry.tar.gz", second);
    let report = ferro.update(Some("community")).unwrap();
    assert_eq!(
        (report[0].formulas, report[0].error.as_deref()),
        (Some(2), None)
    );
}

/// `ferro quarantine` killed once it is recorded, before the commands and permissions are
/// taken away: asked again, it is done.
#[test]
fn a_quarantine_that_was_interrupted_can_be_finished() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let link = ferro.paths().bin().join("tool");
    let target = std::fs::read_link(&link).unwrap();
    let report = ferro.verify(&[], false, &mut Silent).unwrap();
    let intact = std::fs::canonicalize(&link).unwrap();
    let mode = std::fs::metadata(&intact).unwrap().permissions();

    ferro.quarantine("tool", "suspicious", &report).unwrap();
    // As the disk is when it was killed right after `quarantine_add`.
    std::fs::set_permissions(&intact, mode).unwrap();
    ferro_platform::symlink(&target, &link).unwrap();
    drop(ferro);

    let mut ferro = world.ferro();
    let said = ferro.quarantine("tool", "suspicious", &report);
    assert!(
        !ferro_platform::is_executable(&link),
        "`ferro quarantine tool` says {:?}, and the command still runs",
        said.map_err(|e| e.to_string())
    );
}

/// Nothing says that a package "in quarantine" still runs.
#[test]
fn a_quarantine_that_does_not_hold_is_told() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let link = ferro.paths().bin().join("tool");
    let target = std::fs::read_link(&link).unwrap();
    let intact = std::fs::canonicalize(&link).unwrap();
    let mode = std::fs::metadata(&intact).unwrap().permissions();
    let report = ferro.verify(&[], false, &mut Silent).unwrap();
    ferro.quarantine("tool", "suspicious", &report).unwrap();
    let held = ferro.verify(&[], false, &mut Silent).unwrap();
    let check = |ferro: &Ferro| {
        let mut all = ferro.doctor().into_iter();
        all.find(|c| c.name == "quarantine").unwrap().detail
    };
    let held_said = check(&ferro);
    std::fs::set_permissions(&intact, mode).unwrap();
    ferro_platform::symlink(&target, &link).unwrap();
    let still = ferro.verify(&[], false, &mut Silent).unwrap();
    assert!(
        format!("{:?}", held.packages) != format!("{:?}", still.packages)
            || held_said != check(&ferro),
        "the same is said whether it is held or runs: {held_said}"
    );
}

/// The rollback of a removal puts the package back with what it needs, or says that it is not
/// there.
#[test]
fn a_package_put_back_has_what_it_needs() {
    let world = World::new();
    world.publish("app", "1.0.0", &["library"]);
    world.publish("library", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    ferro.uninstall("app", false).unwrap();
    ferro.uninstall("library", false).unwrap();
    let back = ferro.plan_rollback_package("app").unwrap();
    let done = ferro.rollback(&back, &mut Silent);
    let here = ferro.list().unwrap();
    let has = |name: &str| here.iter().any(|p| p.name == name);
    assert!(
        !has("app") || has("library"),
        "doctor: {:?}; `app` is back, {:?}, without `library`, which it needs",
        ferro
            .doctor()
            .iter()
            .filter(|c| c.name == "dependencies")
            .collect::<Vec<_>>(),
        done.map(|_| ())
    );
}
