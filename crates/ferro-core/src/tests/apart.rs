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

/// Whoever holds a key that was taken away serves the registry without the rotation that took
/// it away: the one before it, that the key still trusted signed too, does not bring it back.
#[test]
fn a_key_that_was_taken_away_is_not_trusted_again() {
    let world = World::new();
    let (first, second) = (
        world.dir.path().join("1.key"),
        world.dir.path().join("2.key"),
    );
    let first_public = generate_key(&first).unwrap().to_string();
    let second_public = generate_key(&second).unwrap().to_string();
    let directory = world.dir.path().join("mine");
    let publish = |version: &str| {
        let (server, root) = (&world.server, world.dir.path());
        ferro_testkit::publish_tool(server, root, "mine", "tool", version, &[]);
    };
    publish("1.0.0");
    let either = format!("1 of {first_public}, {second_public}");
    crate::rotate_registry(&directory, &first, &either).unwrap();
    crate::cosign_rotation(&directory, &second).unwrap();
    crate::rotate_registry(&directory, &second, &second_public).unwrap();
    sign_registry(&directory, &second, 30).unwrap();
    let mut ferro = world.ferro();
    let source = directory.to_str().unwrap();
    ferro.tap_add("mine", source, Some(&first_public)).unwrap();
    let key = |ferro: &Ferro| ferro.db.tap("mine").unwrap().unwrap().key;
    assert_eq!(key(&ferro).as_ref(), Some(&second_public));

    for file in ["2.toml", "2.sig"] {
        std::fs::remove_file(directory.join("rotations").join(file)).unwrap();
    }
    publish("2.0.0");
    sign_registry(&directory, &first, 30).unwrap();
    drop(ferro);
    let ferro = world.ferro();
    assert!(ferro.tap_verify("mine").is_err());
    assert_eq!(key(&ferro).as_ref(), Some(&second_public));
    assert_eq!(package_names(&ferro, "mine"), [""; 0]);
}
