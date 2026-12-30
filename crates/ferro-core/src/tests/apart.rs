//! What another command does at the same time, and what is left halfway or apart.

use super::*;

/// Another FERRO holds the installation: what it puts there is not a leftover.
#[test]
fn a_repair_removes_nothing_while_another_installs() {
    let _services = no_service_written();
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut first = world.ferro();
    let mut second = world.ferro();
    // Its files are there, and the database does not know them yet.
    first.lock().unwrap();
    let placed = world.paths().package_dir("tool", "1.0.0");
    std::fs::create_dir_all(placed.join("bin")).unwrap();
    std::fs::write(placed.join("bin/tool"), "#!/bin/sh\n").unwrap();
    let check = second
        .doctor()
        .into_iter()
        .find(|c| c.name == "leftovers")
        .unwrap();
    let done = second.apply_fix(&check.action.unwrap(), true, &mut Silent);
    assert!(placed.join("bin/tool").exists(), "{done:?}");
    assert!(matches!(done, Err(Error::Busy)), "{done:?}");
}

/// The profile that was switched to stays, whatever the one of the command.
#[test]
fn the_profile_in_use_is_not_deleted_from_another() {
    let world = World::new();
    let default = world.ferro();
    let root = default.environment_create("research", "").unwrap();
    default.environment_switch("research").unwrap();
    // `ferro --profile default profile delete research`
    let done = default.environment_delete("research");
    assert!(
        root.is_dir(),
        "{done:?}, active -> {:?}, there: {}",
        std::fs::read_link(world.paths().base.join("active")),
        world.paths().active_bin().exists()
    );
}

/// What a snapshot does not have goes with the versions kept beside it.
#[test]
fn a_snapshot_takes_away_the_versions_beside_too() {
    let world = World::new();
    world.publish("base", "1.0.0", &[]);
    world.publish("alpha", "1.0.0", &[]);
    world.publish("tool", "1.0.0", &[]);
    world.publish("tool", "2.0.0", &[]);
    world.publish("zeta", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["base"], InstallOptions::default()).unwrap();
    let snapshot = ferro.snapshot_take().unwrap();
    install(
        &mut ferro,
        &["alpha", "tool", "zeta"],
        InstallOptions::default(),
    )
    .unwrap();
    beside(&mut ferro, "tool@1.0.0");
    let done = ferro.snapshot_restore(&snapshot, &mut Silent);
    let here: Vec<String> = ferro.list().unwrap().into_iter().map(|p| p.name).collect();
    assert!(done.is_ok(), "{}\nleft: {here:?}", done.err().unwrap());
    assert_eq!(here, ["base"]);
}

/// The latest release of the repository is of another of its products.
#[test]
fn a_bump_does_not_take_the_version_of_another_product() {
    let world = World::new();
    let ferro = world.ferro();
    let file = world.dir.path().join("tool.toml");
    let text = bare_formula(
        "https://github.com/someone/tool",
        "https://github.com/someone/tool/releases/download/tool/v{v}/tool-{os}-{arch}",
    );
    std::fs::write(&file, text).unwrap();
    let mirror = world.server.url("");
    let mut said = Vec::new();
    for version in ["0.22.0", "7.0.0"] {
        let page = format!("/github.com/someone/tool/releases/tag/library/v{version}");
        world.server.serve(&page, "release page");
        world.server.redirect(
            "/github.com/someone/tool/releases/latest",
            &world.server.url(&page),
        );
        let bump = ferro
            .formula_bump(&file, None, true, Some(&mirror))
            .unwrap();
        said.push((bump.status, bump.to, bump.reason));
    }
    assert!(
        said.iter().all(|(status, ..)| *status == "skipped"),
        "{said:?}"
    );
}

/// A profile that cannot be read does not hide the others.
#[test]
fn a_profile_that_cannot_be_read_does_not_hide_the_others() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    ferro.profile_save("good").unwrap();
    std::fs::write(world.paths().profiles().join("broken.toml"), "schema = \n").unwrap();
    let listed = ferro.profiles();
    assert!(
        listed
            .as_ref()
            .is_ok_and(|all| all.iter().any(|p| p.name == "good")),
        "{}",
        listed.err().unwrap()
    );
}
