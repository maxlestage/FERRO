//! What a cleaning, a link and a snapshot take away, and what they leave.

use ferro_brew::fs::Journal;
use serde_json::json;

use super::*;

fn cellar(world: &World, keg: &str) -> PathBuf {
    world.root().join("Cellar").join(keg)
}

/// A version that Homebrew compiled here from the newest sources.
fn head(world: &World, keg: &str) -> PathBuf {
    let path = cellar(world, keg);
    std::fs::create_dir_all(path.join("bin")).unwrap();
    std::fs::write(path.join("bin/app"), "compiled here").unwrap();
    let receipt = json!({
        "poured_from_bottle": false,
        "built_as_bottle": false,
        "installed_on_request": true,
        "source": {"tap": "homebrew/core", "spec": "head", "versions": {"stable": "1.0", "head": "HEAD"}},
    });
    std::fs::write(path.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
    path
}

fn older(world: &World, keg: &str) -> PathBuf {
    let path = cellar(world, keg);
    std::fs::create_dir_all(&path).unwrap();
    let receipt = json!({
        "poured_from_bottle": true,
        "source": {"tap": "homebrew/core", "spec": "stable"},
    });
    std::fs::write(path.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
    path
}

#[test]
fn cleanup_keeps_the_version_compiled_from_the_newest_sources() {
    assert!(ready());
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    let old = older(&world, "app/0.9");
    let head = head(&world, "app/HEAD-abc1234");
    let removed = ferro.brew_cleanup_of(&[], false).unwrap();
    // Control: an older one goes.
    assert!(removed.contains(&("app".into(), "0.9".into())) && !old.exists());
    assert!(head.exists(), "{removed:?}");
}

#[test]
fn an_upgrade_keeps_the_version_compiled_from_the_newest_sources() {
    assert!(ready());
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    let old = older(&world, "app/0.9");
    let head = head(&world, "app/HEAD-abc1234");
    drop(ferro);
    world.publish("app", "1.1", &[]);
    let mut ferro = world.ferro();
    assert_eq!(install(&mut ferro, &[], Mode::Upgrade).unwrap(), ["app"]);
    // Controls: the one before the last goes, the last one stays.
    assert!(!old.exists() && cellar(&world, "app/1.0").exists());
    assert!(head.exists());
}

#[test]
fn cleanup_keeps_what_a_keepme_says_is_needed() {
    assert!(ready());
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    let needing = world.dir.path().join("venv");
    std::fs::write(&needing, "").unwrap();
    let kept = older(&world, "app/0.9");
    std::fs::write(kept.join(".keepme"), format!("{}\n", needing.display())).unwrap();
    // Control: what needed it is gone.
    let free = older(&world, "app/0.8");
    std::fs::write(free.join(".keepme"), "/nowhere/at/all\n").unwrap();
    let removed = ferro.brew_cleanup_of(&[], false).unwrap();
    assert!(!free.exists());
    assert!(kept.exists(), "{removed:?}");
}

#[test]
fn what_was_put_aside_stays_when_the_version_in_its_place_goes() {
    assert!(ready());
    for interrupted in [false, true] {
        let mut world = World::new();
        world.publish("other", "1.0", &[]);
        let mut ferro = world.ferro();
        install(&mut ferro, &["other"], Mode::Install).unwrap();
        let aside = older(&world, "app/1.0.reinstall");
        let now = cellar(&world, "app/1.0");
        if interrupted {
            let prefix = ferro.brew_place().unwrap().prefix;
            let directory = prefix.staging().join("app-1-0");
            let mut journal = Journal::open(&directory, "app").unwrap();
            let new = directory.join("new");
            std::fs::rename(older(&world, "app/1.0"), &new).unwrap();
            journal.rename(&new, &now).unwrap();
        } else {
            older(&world, "app/1.0");
        }
        ferro.brew_clear(false).unwrap();
        assert_eq!(now.exists(), !interrupted);
        assert!(now.exists() || aside.exists(), "nothing is left of app");
    }
}

fn holds(directory: &Path, content: &str) -> bool {
    std::fs::read_dir(directory).unwrap().flatten().any(|e| {
        let path = e.path();
        let kind = e.file_type().unwrap();
        kind.is_dir() && holds(&path, content)
            || kind.is_file() && std::fs::read(&path).is_ok_and(|c| c == content.as_bytes())
    })
}

/// "Replace the files in the way (they are kept aside)", says `ferro brew link --help`.
#[test]
fn the_files_in_the_way_of_a_link_are_kept_aside() {
    assert!(ready());
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    ferro.brew_link("app", false, false).unwrap();
    std::fs::write(world.root().join("bin/app"), "written by hand").unwrap();
    // Controls: it is in the way, and is found when it is there.
    ferro.brew_link("app", true, false).unwrap_err();
    assert!(holds(&world.root(), "written by hand"));
    ferro.brew_link("app", true, true).unwrap();
    assert!(world.root().join("bin/app").is_symlink());
    assert!(holds(&world.root(), "written by hand"), "it is lost");
}

fn font(world: &World, token: &str, version: &str) -> CaskEntry {
    let archive = tar_gz(&[Entry::file("Test.ttf", &format!("{token} {version}"))]);
    CaskEntry {
        token: token.into(),
        version: version.into(),
        sha256: Some(sha256(&archive)),
        urls: vec![world.server.serve(
            &format!("/{token}-{}.tar.gz", version.replace(' ', "-")),
            archive,
        )],
        artifacts: vec![json!({ "font": ["Test.ttf"] })],
        ..CaskEntry::default()
    }
}

fn put(ferro: &mut Ferro, world: &World, names: &[&str], mode: Mode) {
    let options = CaskOptions {
        places: vec![(
            "fontdir".to_owned(),
            world.dir.path().join("fonts").display().to_string(),
        )],
        ..CaskOptions::default()
    };
    let names: Vec<String> = names.iter().map(|&n| n.to_owned()).collect();
    let plan = ferro.cask_plan(&names, mode, &options).unwrap();
    ferro.cask_install(&plan, &options, &mut Silent).unwrap();
}

/// The version of the snapshot cannot come back: the application stays as it is, whether
/// Homebrew renamed it since or not.
#[test]
fn an_application_renamed_since_a_snapshot_is_not_removed_by_it() {
    assert!(ready());
    for renamed in [false, true] {
        for updates in [false, true] {
            let mut world = World::new();
            let mut first = font(&world, "font-old", "1");
            first.auto_updates = updates;
            world.catalog.casks = vec![first];
            let mut ferro = world.ferro();
            put(&mut ferro, &world, &["font-old"], Mode::Install);
            let part = ferro.snapshot_create(None).unwrap().2.homebrew.unwrap();
            drop(ferro);
            let token = if renamed { "font-new" } else { "font-old" };
            let mut newer = font(&world, token, "2");
            if renamed {
                newer.old_tokens = vec!["font-old".into()];
                world.catalog.cask_renames = [("font-old".into(), "font-new".into())].into();
            }
            world.catalog.casks = vec![newer];
            world.catalog.generated_at += 1;
            let mut ferro = world.ferro();
            put(&mut ferro, &world, &[], Mode::Upgrade);
            let back = ferro.brew_plan_restore(&part, false).unwrap();
            ferro.brew_go_back(&back, &mut Silent).unwrap();
            let here = ferro.cask_list().unwrap().into_iter();
            let here: Vec<_> = here.map(|c| (c.token, c.version.unwrap())).collect();
            assert_eq!(here.len(), 1, "renamed {renamed}, updates {updates}");
        }
    }
}

/// `cask/dsl/version.rb` accepts a space, and so does the `Caskroom` here.
#[test]
fn a_snapshot_can_be_read_whatever_the_version_of_an_application() {
    assert!(ready());
    for version in ["1.0,5", "1.0 b5"] {
        let mut world = World::new();
        world.catalog.casks = vec![font(&world, "font-a", version)];
        let mut ferro = world.ferro();
        put(&mut ferro, &world, &["font-a"], Mode::Install);
        assert_eq!(ferro.cask_list().unwrap().len(), 1);
        ferro.snapshot_create(Some("mine")).unwrap();
        let read = ferro.snapshots();
        assert!(read.is_ok(), "{version}: {read:?}");
    }
}

/// The same version under its new name, as Homebrew's own `brew update` leaves it.
#[test]
fn a_snapshot_changes_nothing_when_only_the_name_changed() {
    assert!(ready());
    for renamed in [false, true] {
        let mut world = World::new();
        world.catalog.casks = vec![font(&world, "font-old", "1")];
        let mut ferro = world.ferro();
        put(&mut ferro, &world, &["font-old"], Mode::Install);
        let part = ferro.snapshot_create(None).unwrap().2.homebrew.unwrap();
        if renamed {
            let prefix = ferro.brew_place().unwrap().prefix;
            ferro_brew::caskroom::rename(&prefix, "font-old", "font-new").unwrap();
        }
        let back = ferro.brew_plan_restore(&part, false).unwrap();
        let steps: Vec<_> = back.steps.iter().map(|s| (&s.name, &s.then)).collect();
        assert!(steps.is_empty(), "renamed {renamed}: {steps:?}");
    }
}

/// One that cannot be read says so, and the others are listed.
#[test]
fn a_snapshot_that_is_damaged_does_not_hide_the_others() {
    let world = World::new();
    let ferro = world.ferro();
    ferro.snapshot_create(Some("mine")).unwrap();
    let directory = ferro.snapshots().unwrap()[0]
        .path
        .parent()
        .unwrap()
        .to_path_buf();
    std::fs::write(directory.join("other.toml"), "[").unwrap();
    let there = ferro.snapshots().unwrap();
    assert_eq!(there.len(), 1);
    assert_eq!(there[0].name, "mine");
}

/// Beside one compiled from the newest sources that is in use, the last one published stays.
#[test]
fn the_last_one_published_stays_beside_the_newest_sources() {
    let left = |now: &str, other: &str| {
        crate::brew::is_left(now, &["0.9", "1.0", "HEAD-1", "HEAD-2"], other)
    };
    assert!(left("HEAD-2", "1.0") && !left("HEAD-2", "0.9") && !left("HEAD-2", "HEAD-1"));
    assert!(left("1.1", "HEAD-1") && !left("1.1", "1.0"));
}

/// What macOS has already, or what is not linked by default, stays out of the prefix.
#[test]
fn what_is_not_linked_by_default_says_why() {
    assert!(ready());
    let mut world = World::new();
    let reasons = [
        ("app", None),
        (
            "other@1",
            Some("it is an alternate version of another formula"),
        ),
        ("tool", Some("it conflicts with something")),
        ("system", Some("macOS provides it already")),
    ];
    for (name, why) in reasons {
        world.publish(name, "1.0", &[]);
        let formula = world.catalog.formulas.iter_mut().find(|f| f.name == name);
        formula.unwrap().keg_only = why.map(str::to_owned);
    }
    let mut ferro = world.ferro();
    let names = reasons.map(|(name, _)| name);
    install(&mut ferro, &names, Mode::Install).unwrap();
    for name in names {
        ferro.brew_link(name, false, false).unwrap();
    }
    let said = |name: &str, force| ferro.brew_not_linked(name, force).unwrap();
    assert_eq!([said("app", false), said("other@1", false)], [None, None]);
    let why = said("tool", false).unwrap();
    assert!(
        why.contains("conflicts with something") && why.contains("--force tool"),
        "{why}"
    );
    assert_eq!(said("tool", true), None);
    // This is not where Homebrew is by default: nothing there hides what macOS has.
    assert!(said("system", false).is_some());
    assert_eq!(said("system", true), None);
}
