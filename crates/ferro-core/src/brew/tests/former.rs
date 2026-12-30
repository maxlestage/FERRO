//! Packages that were renamed, compiled here, or installed by an old Homebrew.

use ferro_brew::cask::CaskEntry;
use serde_json::{Value, json};

use super::*;

fn receipt(world: &World, keg: &str) -> PathBuf {
    let cellar = world.prefix().join("Cellar");
    cellar.join(keg).join("INSTALL_RECEIPT.json")
}

/// The package takes its new name at the same version: nothing is outdated, and what is
/// installed next looks for it under the new name.
#[test]
fn a_package_installed_after_a_rename_finds_what_it_needs() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish(&ferro, vec![world.formula("former", "1", &[])], &[]);
    install(&mut ferro, &["former"], Mode::Install).unwrap();
    publish(
        &ferro,
        vec![
            world.formula("current", "1", &[]),
            world.formula("tool", "1", &["current"]),
        ],
        &[("former", "current")],
    );
    install(&mut ferro, &["tool"], Mode::Install).unwrap();
    // Control: the package itself is there.
    assert!(world.prefix().join("opt/tool/bin/tool").is_file());
    // A library of `current` is looked for there.
    let used = world.prefix().join("opt/current/bin/current");
    let former = world.prefix().join("opt/former/bin/former");
    assert!(former.is_file());
    assert!(
        used.parent().unwrap().is_dir(),
        "opt/current is not there; installed: {:?}",
        listed(&ferro)
    );
}

/// An old receipt does not say what the package needs: the catalog does.
#[test]
fn what_a_package_with_an_old_receipt_needs_is_not_uninstalled() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let all = vec![
        world.formula("base", "1", &[]),
        world.formula("tool", "1", &["base"]),
    ];
    publish(&ferro, all, &[]);
    install(&mut ferro, &["tool"], Mode::Install).unwrap();
    let file = receipt(&world, "tool/1");
    let mut said: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    said.as_object_mut().unwrap().remove("runtime_dependencies");
    fs::write(&file, said.to_string()).unwrap();
    // Control: `autoremove` knows it.
    assert!(ferro.brew_orphans().unwrap().is_empty());
    let removed = ferro.brew_uninstall(&owned(&["base"]), false);
    assert!(
        matches!(removed, Err(Error::BrewNeeded { .. })),
        "{:?}; left: {:?}",
        removed.map(|r| r.len()),
        listed(&ferro)
    );
}

/// The same for an application that a Homebrew without receipts for them installed.
#[test]
fn what_an_application_without_a_receipt_needs_is_not_uninstalled() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let archive = tar_gz(&[Entry::file("Test.ttf", "1")]);
    let mut font = CaskEntry {
        token: "font-test".into(),
        version: "1".into(),
        sha256: Some(sha256(&archive)),
        urls: vec![world.server.serve("/font.tar.gz", archive)],
        artifacts: vec![json!({ "font": ["Test.ttf"] })],
        ..CaskEntry::default()
    };
    font.depends_on.formulas = owned(&["base"]);
    let catalog = Catalog {
        formulas: vec![world.formula("base", "1", &[])],
        casks: vec![font],
        homebrew_version: "7.0.0".into(),
        ..Catalog::default()
    };
    let tag = ferro.brew_tag().unwrap();
    let index = ferro.brew_store(&tag).index_file();
    Index::write(&index, &catalog, &tag).unwrap();
    fs::write(index.with_extension("etag"), "").unwrap();
    install(&mut ferro, &["base"], Mode::Install).unwrap();
    // As Homebrew before 4.4: the definition, and no receipt.
    let fonts = world.dir.path().join("fonts");
    fs::create_dir_all(&fonts).unwrap();
    fs::write(fonts.join("Test.ttf"), "1").unwrap();
    let room = world.prefix().join("Caskroom/font-test");
    let saved = room.join(".metadata/1/20240101000000.000/Casks");
    fs::create_dir_all(&saved).unwrap();
    fs::create_dir_all(room.join("1")).unwrap();
    let definition = json!({
        "token": "font-test", "version": "1",
        "depends_on": { "formula": ["base"] },
        "artifacts": [{ "font": ["Test.ttf"] }],
    });
    fs::write(saved.join("font-test.json"), definition.to_string()).unwrap();
    let casks = ferro.cask_list().unwrap();
    assert_eq!((casks.len(), casks[0].needed.is_none()), (1, true));
    // Control: the application holds it for `autoremove`, once nobody asked for it.
    let file = receipt(&world, "base/1");
    let mut said: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    said["installed_on_request"] = json!(false);
    said["installed_as_dependency"] = json!(true);
    fs::write(&file, said.to_string()).unwrap();
    assert!(ferro.brew_orphans().unwrap().is_empty());
    let removed = ferro.brew_uninstall(&owned(&["base"]), false);
    assert!(
        matches!(removed, Err(Error::BrewNeeded { .. })),
        "{:?}; left: {:?}",
        removed.map(|r| r.len()),
        listed(&ferro)
    );
}

/// The project went from 2026.01 to 1.0, with a higher `version_scheme`: 1.0 is the newest.
#[test]
fn beside_a_head_the_newest_by_scheme_stays() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish(&ferro, vec![world.formula("app", "1.0", &[])], &[]);
    let kegs = [
        ("2026.01", 0, true),
        ("1.0", 1, true),
        ("HEAD-abc1234", 1, false),
    ];
    for (version, scheme, bottled) in kegs {
        let file = receipt(&world, &format!("app/{version}"));
        fs::create_dir_all(file.parent().unwrap().join("bin")).unwrap();
        let spec = if bottled { "stable" } else { "head" };
        let said = json!({
            "poured_from_bottle": bottled, "built_as_bottle": bottled,
            "installed_on_request": true, "runtime_dependencies": [],
            "source": { "tap": "homebrew/core", "spec": spec,
                "versions": { "stable": "1.0", "head": "HEAD", "version_scheme": scheme } },
        });
        fs::write(file, said.to_string()).unwrap();
    }
    let opt = world.prefix().join("opt");
    fs::create_dir_all(&opt).unwrap();
    std::os::unix::fs::symlink("../Cellar/app/HEAD-abc1234", opt.join("app")).unwrap();
    let removed = ferro.brew_cleanup(false).unwrap();
    assert_eq!(removed, [("app".to_owned(), "2026.01".to_owned())]);
}

/// The same when everything is upgraded: one such package keeps all of them back.
#[test]
fn a_rename_at_the_same_version_does_not_stop_the_upgrades() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let before = vec![
        world.formula("former", "1", &[]),
        world.formula("tool", "1", &["former"]),
        world.formula("free", "1", &[]),
    ];
    publish(&ferro, before, &[]);
    install(&mut ferro, &["tool", "free"], Mode::Install).unwrap();
    let after = vec![
        world.formula("current", "1", &[]),
        world.formula("tool", "2", &["current"]),
        world.formula("free", "2", &[]),
    ];
    publish(&ferro, after, &[("former", "current")]);
    let first = install(&mut ferro, &[], Mode::Upgrade).map_err(|e| e.to_string());
    let again = install(&mut ferro, &[], Mode::Upgrade).map_err(|e| e.to_string());
    let mut done = first.clone().unwrap_or_default();
    done.sort();
    assert_eq!(done, ["free 2", "tool 2"], "{first:?}, then {again:?}");
    assert!(world.prefix().join("opt/current/bin").is_dir());
}

/// Homebrew compiled `tool` here: what it is compiled with is kept, as its next upgrade may
/// have to be compiled too. Its definition, which is in the package, names it.
#[test]
fn what_a_package_was_compiled_with_is_not_an_orphan() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let all = ["cmake", "left", "tool"].map(|name| world.formula(name, "1", &[]));
    publish(&ferro, all.to_vec(), &[]);
    install(&mut ferro, &["cmake", "left", "tool"], Mode::Install).unwrap();
    let change = |keg: &str, key: &str| {
        let file = receipt(&world, keg);
        let mut said: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        said[key] = json!(false);
        fs::write(&file, said.to_string()).unwrap();
    };
    change("cmake/1", "installed_on_request");
    change("left/1", "installed_on_request");
    change("tool/1", "poured_from_bottle");
    let definition = world.prefix().join("Cellar/tool/1/.brew");
    fs::create_dir_all(&definition).unwrap();
    let text = "class Tool < Formula\n  depends_on \"cmake\" => :build\nend\n";
    fs::write(definition.join("tool.rb"), text).unwrap();
    let orphans = ferro.brew_orphans().unwrap().into_iter();
    let orphans: Vec<String> = orphans.map(|p| p.keg.name).collect();
    assert_eq!(orphans, ["left"]);
}
