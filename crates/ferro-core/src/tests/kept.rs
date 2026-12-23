//! The versions kept beside the one in use: what they need, and what becomes of them.

use super::*;

/// `tool` 2.0.0 is in use, 1.0.0 beside it, which alone needs `old`.
fn with_a_need(world: &World) -> Ferro {
    world.publish("old", "1.0.0", &[]);
    world.publish("tool", "1.0.0", &["old"]);
    world.publish("tool", "2.0.0", &[]);
    let mut ferro = world.ferro();
    ferro.set_config("homebrew.enabled", "false").unwrap();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    install(&mut ferro, &["old"], InstallOptions::default()).unwrap();
    beside(&mut ferro, "tool@1.0.0");
    ferro
}

#[test]
fn what_a_version_kept_beside_needs_is_said_everywhere() {
    let world = World::new();
    let mut ferro = with_a_need(&world);
    let id = "tool@1.0.0";
    let graph = ferro.graph(&[]).unwrap();
    assert!(graph.package(id).unwrap().beside);
    let links: Vec<_> = graph.links.iter().map(|l| (&*l.from, &*l.to)).collect();
    assert_eq!(links, [(id, "old")]);
    // One that needs nothing is not drawn.
    let mut other = ferro.db.kept("tool", "1.0.0").unwrap().unwrap();
    (other.version, other.dependencies) = ("0.9.0".into(), Vec::new());
    ferro.db.record_kept(&other).unwrap();
    assert_eq!(ferro.graph(&[]).unwrap(), graph);
    ferro.db.forget_kept("tool", "0.9.0").unwrap();

    let why = ferro.why("old").unwrap();
    assert_eq!(
        (why.needed_by, why.impacted),
        (vec![id.into()], vec![id.into()])
    );
    assert_eq!(
        (why.chains, why.roots),
        (vec![vec![id.into(), "old".into()]], vec![id.into()])
    );
    let tree = ferro.why_tree("old", true).unwrap();
    assert_eq!(tree.children[0].version.as_deref(), Some("1.0.0"));

    let error = ferro.uninstall("old", false).unwrap_err().to_string();
    assert!(
        error.contains("needed by tool@1.0.0 (kept beside)"),
        "{error}"
    );
    let explained = ferro.explain_uninstall(&["old".into()], false).unwrap();
    assert!(explained.steps[0].actions[0].starts_with("refused: needed by tool@1.0.0"));

    // Missing all the same, it is found, and comes back as a dependency.
    ferro.uninstall("old", true).unwrap();
    let report = ferro.verify(&["tool".into()], false, &mut Silent).unwrap();
    let issue = &report.packages[0].issues[0];
    assert_eq!(issue.path, "old (of tool@1.0.0, kept beside)");
    let mut checks = ferro.doctor().into_iter();
    let check = checks.find(|c| c.name == "dependencies").unwrap();
    assert_eq!(
        check.detail,
        "missing: old (needed by tool@1.0.0 (kept beside))"
    );
    ferro
        .apply_fix(&check.action.unwrap(), false, &mut Silent)
        .unwrap();
    assert!(!ferro.installed("old").unwrap().unwrap().explicit);
    ferro.remove_kept("tool", "1.0.0").unwrap();
    ferro.uninstall("old", false).unwrap();
}

/// `tool` 1.0.0, in use, with 2.0.0 published.
fn upgraded(world: &World) -> Ferro {
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    drop(ferro);
    world.publish("tool", "2.0.0", &[]);
    let mut ferro = world.ferro();
    let plan = ferro.plan_upgrade(&[]).unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    beside(&mut ferro, "tool@1.0.0");
    ferro
}

#[test]
fn a_version_beside_that_is_used_again_is_no_longer_beside() {
    let world = World::new();
    let mut ferro = upgraded(&world);
    let link = ferro.paths().bin().join("tool@1.0.0");
    assert!(link.exists());
    // 1.0.0 comes back in the place of 2.0.0.
    let rollback = ferro.plan_rollback(Some(2)).unwrap();
    ferro.rollback(&rollback, &mut Silent).unwrap();
    let (active, kept) = ferro.versions("tool").unwrap();
    assert_eq!((active.unwrap().version.as_str(), kept.len()), ("1.0.0", 0));
    assert!(std::fs::symlink_metadata(&link).is_err());
    assert!(ferro.paths().bin().join("tool").exists());

    // So it is with a snapshot, or a profile.
    let snapshot = ferro.snapshot_take().unwrap();
    let plan = ferro.plan_upgrade(&[]).unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    beside(&mut ferro, "tool@1.0.0");
    ferro.snapshot_restore(&snapshot, &mut Silent).unwrap();
    let (active, kept) = ferro.versions("tool").unwrap();
    assert_eq!((active.unwrap().version.as_str(), kept.len()), ("1.0.0", 0));
}

/// An older FERRO left a version both in use and beside.
#[test]
fn a_version_recorded_twice_keeps_its_files() {
    for remove in [false, true] {
        let world = World::new();
        world.publish("tool", "1.0.0", &[]);
        let mut ferro = world.ferro();
        install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
        let mut twice = ferro.installed("tool").unwrap().unwrap();
        twice.bins = vec!["tool@1.0.0".into()];
        ferro.db.record_kept(&twice).unwrap();
        let files = ferro.paths().package_dir("tool", "1.0.0");
        if remove {
            ferro.remove_kept("tool", "1.0.0").unwrap();
            assert!(files.is_dir());
            continue;
        }
        drop(ferro);
        world.publish("tool", "2.0.0", &[]);
        let mut ferro = world.ferro();
        let plan = ferro.plan_upgrade(&[]).unwrap();
        ferro.install(&plan, &mut Silent).unwrap();
        assert!(files.is_dir());
        ferro.switch("tool", "1.0.0").unwrap();
        assert!(ferro.paths().bin().join("tool").exists());
    }
}

#[test]
fn a_version_whose_files_are_gone_is_not_switched_to() {
    let world = World::new();
    let mut ferro = upgraded(&world);
    std::fs::remove_dir_all(ferro.paths().package_dir("tool", "1.0.0")).unwrap();
    let error = ferro.switch("tool", "1.0.0").unwrap_err().to_string();
    assert!(error.contains("its files are missing"), "{error}");
    assert_eq!(version_of(&ferro, "tool").as_deref(), Some("2.0.0"));
    // The doctor does not say that installing the one in use again is the way.
    let mut checks = ferro.doctor().into_iter();
    let check = checks.find(|c| c.name == "packages").unwrap();
    assert!(check.action.is_none());
    assert!(check.detail.contains("`ferro uninstall tool@1.0.0`"));
    ferro.remove_kept("tool", "1.0.0").unwrap();
    beside(&mut ferro, "tool@1.0.0");
    ferro.switch("tool", "1.0.0").unwrap();
}
