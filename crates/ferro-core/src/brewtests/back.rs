//! Coming back: `ferro rollback` and `ferro snapshot restore`, for the packages of Homebrew.

use super::*;
use crate::brewback::Before;
use crate::tests::stopping::StopAt;

/// `name version`, one for each package that is installed.
fn there(ferro: &Ferro) -> Vec<String> {
    let all = ferro.brew_list().unwrap().into_iter();
    all.map(|p| format!("{} {}", p.keg.name, p.keg.version))
        .collect()
}

fn undo(ferro: &mut Ferro, which: &BrewUndo) -> Result<BrewBack, Error> {
    let back = ferro.brew_plan_rollback(which)?;
    ferro.brew_go_back(&back, &mut Silent)?;
    Ok(back)
}

/// Each change is a command.
fn command(ferro: &Ferro) {
    ferro.db.end_batch();
    ferro.db.start_batch();
}

/// The server is out of reach from now on.
fn offline(ferro: &mut Ferro) {
    ferro
        .set_config("homebrew.bottles", "http://127.0.0.1:9/none")
        .unwrap();
    ferro.set_config("download.retries", "0").unwrap();
}

fn why(back: &BrewBack) -> Vec<(&str, &str)> {
    let left = back.left.iter();
    left.map(|left| (left.name.as_str(), left.why.as_str()))
        .collect()
}

#[test]
fn an_upgrade_is_undone_with_what_came_with_it() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("app", "1.0", &["base"]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    drop(ferro);
    world.publish("new", "1.0", &[]);
    world.publish("base", "1.1", &[]);
    world.publish("app", "1.1", &["base", "new"]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &[], Mode::Upgrade).unwrap();
    assert_eq!(there(&ferro), ["app 1.1", "base 1.1", "new 1.0"]);
    offline(&mut ferro);

    // Nothing is needed of anyone: the version before is still here.
    command(&ferro);
    let back = undo(&mut ferro, &BrewUndo::Last).unwrap();
    assert_eq!(there(&ferro), ["app 1.0", "base 1.0"]);
    assert_eq!(back.undoes.len(), 3);
    assert!(back.left.is_empty() && back.warnings.is_empty(), "{back:?}");
    assert!(run(&world.root(), "app").starts_with("app 1.0 "));
    let app = ferro.brew_installed("app").unwrap().unwrap();
    let base = ferro.brew_installed("base").unwrap().unwrap();
    assert!(app.receipt.on_request() && app.linked);
    assert!(!base.receipt.on_request() && base.linked);
    let history = ferro.history(10).unwrap();
    assert!(history[..3].iter().all(|r| r.reverts.is_some()));
    let undone = &history[3..6];
    assert!(
        undone.iter().all(|r| r.reverted_by.is_some()),
        "{history:#?}"
    );

    // Again: the command before that one.
    command(&ferro);
    undo(&mut ferro, &BrewUndo::Last).unwrap();
    assert!(there(&ferro).is_empty());
    assert!(!world.root().join("bin/app").exists());
    command(&ferro);
    let nothing = undo(&mut ferro, &BrewUndo::Last).unwrap_err();
    assert!(matches!(nothing, Error::NothingToRollBack), "{nothing}");
}

#[test]
fn what_was_removed_comes_back_as_it_was_without_a_network() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("app", "1.0", &["base"]);
    world.publish("held", "1.0", &[]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["app", "held"], Mode::Install).unwrap();
    ferro.brew_pin("held", true).unwrap();
    ferro.brew_link("app", false, false).unwrap();
    let was = ferro.brew_installed("app").unwrap().unwrap();
    command(&ferro);
    let names = ["app", "base", "held"].map(str::to_owned);
    ferro.brew_uninstall(&names, false).unwrap();
    assert!(there(&ferro).is_empty());
    drop(ferro);
    // The catalog of the day after has others, and cleaning up does not take the files.
    for (name, needs) in [("base", &[][..]), ("app", &["base"]), ("held", &[])] {
        world.publish(name, "2.0", needs);
    }
    let mut ferro = world.ferro();
    offline(&mut ferro);
    assert_eq!(ferro.cleanup(false, false).unwrap().cache_files, 0);

    command(&ferro);
    let back = undo(&mut ferro, &BrewUndo::Last).unwrap();
    assert!(
        back.steps.iter().all(|step| matches!(
            &step.by,
            BackBy::Installing {
                cached: true,
                day: Some(_)
            }
        )),
        "{back:?}"
    );
    assert_eq!(there(&ferro), ["app 1.0", "base 1.0", "held 1.0"]);
    let here = |name: &str| ferro.brew_installed(name).unwrap().unwrap();
    assert_eq!(here("held").pinned.as_deref(), Some("1.0"));
    assert!(here("app").receipt.on_request() && !here("app").linked);
    assert!(!here("base").receipt.on_request() && here("base").linked);
    // As Homebrew reads it.
    assert_eq!(here("app").receipt.needs(), was.receipt.needs());

    // Whatever came after, as long as nothing newer of Homebrew's is to undo.
    ferro.brew_uninstall(&names, false).unwrap();
    let after = |ferro: &mut Ferro, action: &str| {
        command(ferro);
        let id = ferro.db.begin(action, "x", "1").unwrap();
        let done = TransactionStatus::Committed;
        ferro.db.finish(id, done, None).unwrap();
    };
    for _ in 0..21 {
        after(&mut ferro, "install");
    }
    assert_eq!(ferro.cleanup(false, false).unwrap().cache_files, 0);
    // Then nothing of it stays.
    after(&mut ferro, "brew-install");
    assert_eq!(ferro.cleanup(false, false).unwrap().cache_files, 3);
    assert!(ferro.brew_kept::<BrewFormula>("app", "1.0").is_some());
    ferro.brew_sweep(&ferro.brew_place().unwrap());
    assert!(ferro.brew_kept::<BrewFormula>("app", "1.0").is_none());
}

#[test]
fn what_changed_since_is_left_alone() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    for name in ["again", "asked", "gone", "held", "other", "plain"] {
        world.publish(name, "1.0", &[]);
    }
    world.publish("app", "1.0", &["asked"]);
    let mut ferro = world.ferro();
    command(&ferro);
    let names = ["again", "app", "gone", "held", "other", "plain"];
    install(&mut ferro, &names, Mode::Install).unwrap();
    // `brew reinstall`, `brew install asked`, `brew upgrade` and `brew uninstall`.
    let prefix = ferro.brew_place().unwrap().prefix;
    let receipt = |name: &str, version: &str, change: &dyn Fn(&mut serde_json::Value)| {
        let path = prefix.keg(name, version).path.join("INSTALL_RECEIPT.json");
        let text = std::fs::read_to_string(&path).unwrap();
        let mut value = serde_json::from_str(&text).unwrap();
        change(&mut value);
        std::fs::write(path, value.to_string()).unwrap();
    };
    let later = ferro_db::now() + 100;
    receipt("again", "1.0", &|r| r["time"] = later.into());
    receipt("asked", "1.0", &|r| r["installed_on_request"] = true.into());
    std::fs::rename(
        prefix.keg("other", "1.0").path,
        prefix.keg("other", "1.1").path,
    )
    .unwrap();
    std::fs::remove_dir_all(prefix.rack("gone")).unwrap();
    ferro.brew_pin("held", true).unwrap();

    command(&ferro);
    let back = undo(&mut ferro, &BrewUndo::Last).unwrap();
    let left = why(&back);
    let of = |name: &str| left.iter().find(|(n, _)| *n == name).unwrap().1;
    assert_eq!(left.len(), 4, "{left:?}");
    assert!(of("again").contains("another program"), "{left:?}");
    assert!(of("asked").contains("asked for since"), "{left:?}");
    assert!(of("held").contains("pinned at 1.0"), "{left:?}");
    assert!(of("other").contains("1.1 is installed now"), "{left:?}");
    let stay = ["again 1.0", "asked 1.0", "held 1.0", "other 1.1"];
    assert_eq!(there(&ferro), stay);
    // Asking for one by its name says the same, and a wrong number nothing else.
    let back = ferro.brew_plan_rollback(&BrewUndo::Package("held".to_owned()));
    assert!(back.unwrap().is_empty());
    let unknown = ferro.brew_plan_rollback(&BrewUndo::Operation(999));
    assert!(matches!(unknown, Err(Error::UnknownTransaction(999))));
}

#[test]
fn what_a_later_program_was_made_with_does_not_go_back_under_it() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("other", "1.0", &[]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["base", "other"], Mode::Install).unwrap();
    drop(ferro);
    world.publish("base", "1.1", &[]);
    world.publish("other", "1.1", &[]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &[], Mode::Upgrade).unwrap();
    let upgraded = ferro.history(2).unwrap();
    drop(ferro);
    world.publish("late", "1.0", &["base"]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["late"], Mode::Install).unwrap();

    let id = upgraded.iter().find(|r| r.package == "base").unwrap().id;
    let back = ferro.brew_plan_rollback(&BrewUndo::Operation(id)).unwrap();
    let said = "late, which stays, was put in place with its 1.1";
    assert_eq!(why(&back), [("base", said)]);
    command(&ferro);
    undo(&mut ferro, &BrewUndo::Package("other".to_owned())).unwrap();
    assert_eq!(there(&ferro), ["base 1.1", "late 1.0", "other 1.0"]);
    // Together, they do.
    undo(&mut ferro, &BrewUndo::Package("late".to_owned())).unwrap();
    undo(&mut ferro, &BrewUndo::Package("base".to_owned())).unwrap();
    assert_eq!(there(&ferro), ["base 1.0", "other 1.0"]);
}

#[test]
fn one_that_comes_back_alone_brings_what_it_needs() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("app", "1.0", &["base"]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    command(&ferro);
    ferro.brew_uninstall(&["app".to_owned()], false).unwrap();
    command(&ferro);
    ferro.brew_autoremove().unwrap();
    drop(ferro);
    world.publish("base", "1.1", &[]);
    let mut ferro = world.ferro();
    command(&ferro);
    let back = undo(&mut ferro, &BrewUndo::Package("app".to_owned())).unwrap();
    assert_eq!(there(&ferro), ["app 1.0", "base 1.1"]);
    let said = "app needs base, which is not here: 1.1 comes with it";
    assert_eq!(back.warnings, [said]);
    let needs = ferro.brew_installed("app").unwrap().unwrap();
    assert_eq!(needs.receipt.needs()[0].version, "1.1");
    // That one was a part of it: what is undone next is what came before.
    command(&ferro);
    let back = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
    assert_eq!(back.undoes[0].action, "brew-uninstall");
}

#[test]
fn what_one_that_stays_needs_does_not_go() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("app", "1.0", &["base"]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["base"], Mode::Install).unwrap();
    command(&ferro);
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    let base = BrewUndo::Package("base".to_owned());
    let back = ferro.brew_plan_rollback(&base).unwrap();
    assert!(back.is_empty());
    assert_eq!(why(&back), [("base", "app needs it, and stays")]);
}

#[test]
fn what_an_older_ferro_did_is_undone_when_its_history_tells_how() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    install(&mut world.ferro(), &["app"], Mode::Install).unwrap();
    world.publish("app", "1.1", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &[], Mode::Upgrade).unwrap();
    // As it wrote them.
    let connection = rusqlite::Connection::open(ferro.paths.db_file()).unwrap();
    connection
        .execute_batch("DROP TABLE homebrew_before")
        .unwrap();
    undo(&mut ferro, &BrewUndo::Last).unwrap();
    assert_eq!(there(&ferro), ["app 1.0"]);
    let back = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
    assert!(back.is_empty() && why(&back)[0].1.contains("an older FERRO"));
}

#[test]
fn a_snapshot_brings_the_packages_of_homebrew_back() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("app", "1.0", &["base"]);
    world.publish("lost", "1.0", &[]);
    world.publish("same", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app", "lost", "same"], Mode::Install).unwrap();
    ferro.brew_pin("app", true).unwrap();
    let (_, file, taken) = ferro.snapshot_create(Some("before")).unwrap();
    assert!(ferro.snapshot_doubts(&taken).is_empty());
    assert_eq!(ferro.snapshots().unwrap()[0].homebrew, Some(4));

    // An older FERRO reads the same file, for its own packages.
    let text = std::fs::read_to_string(&file).unwrap();
    let ours = text.lines().filter(|line| !line.starts_with('#'));
    assert!(
        !ours.clone().any(|line| line.contains("homebrew")),
        "{text}"
    );
    let (_, read) = ferro.snapshot("before").unwrap();
    assert_eq!(read, taken);
    // One that is written elsewhere says it plainly.
    let plain = Bundle::parse(&taken.to_toml(), "x").unwrap();
    assert_eq!(plain, taken);
    assert!(taken.to_toml().contains("\n[homebrew]\n"));

    // The day after: nothing of it is in the catalog, nor in the cache.
    ferro.brew_pin("app", false).unwrap();
    drop(ferro);
    world.publish("base", "2.0", &[]);
    world.publish("app", "2.0", &["base"]);
    world.publish("lost", "2.0", &[]);
    world.publish("extra", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &[], Mode::Upgrade).unwrap();
    install(&mut ferro, &["extra"], Mode::Install).unwrap();
    ferro.brew_cleanup(false).unwrap();
    ferro.cleanup(true, false).unwrap();
    // Long after: no operation of the history asks for it any more, the snapshot does.
    let connection = rusqlite::Connection::open(ferro.paths.db_file()).unwrap();
    connection.execute("DELETE FROM transactions", []).unwrap();
    ferro.brew_sweep(&ferro.brew_place().unwrap());
    let after = there(&ferro);

    let part = read.homebrew.unwrap();
    let back = ferro.brew_plan_restore(&part).unwrap();
    assert!(back.left.is_empty(), "{back:?}");
    // One file is no longer served: nothing changes, and it is said.
    let kept = ferro.brew_kept::<BrewFormula>("lost", "1.0").unwrap();
    let digest = kept.entry.bottle.unwrap().sha256;
    world
        .server
        .refuse(&format!("/bottles/lost/blobs/sha256:{digest}"), 404);
    let missing = match ferro.brew_go_back(&back, &mut Silent) {
        Err(Error::BrewNotHad { missing }) => missing,
        other => panic!("{other:?}"),
    };
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].0, "lost");
    assert_eq!(there(&ferro), after);

    // Without it, the rest comes back, and it stays.
    let back = ferro.brew_plan_without(&back, &missing).unwrap();
    assert_eq!(why(&back)[0].0, "lost");
    ferro.brew_go_back(&back, &mut Silent).unwrap();
    assert_eq!(
        there(&ferro),
        ["app 1.0", "base 1.0", "lost 2.0", "same 1.0"]
    );
    let app = ferro.brew_installed("app").unwrap().unwrap();
    assert_eq!(app.pinned.as_deref(), Some("1.0"));
    assert_eq!(app.receipt.needs()[0].version, "1.0");
    assert!(run(&world.root(), "app").starts_with("app 1.0 "));
    // Nothing else is left to do.
    let back = ferro.brew_plan_restore(&part).unwrap();
    let left: Vec<&str> = back.steps.iter().map(|step| step.name.as_str()).collect();
    assert_eq!(left, ["lost"]);
}

#[test]
fn an_application_comes_back_where_it_was() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    font(&mut world, "1.0", true);
    let fonts = world.dir.path().join("fonts");
    let options = CaskOptions {
        places: vec![("fontdir".to_owned(), fonts.display().to_string())],
        ..CaskOptions::default()
    };
    let read = || std::fs::read_to_string(fonts.join("Test.ttf")).ok();
    let mut ferro = world.ferro();
    command(&ferro);
    cask(&mut ferro, Mode::Install, &options).unwrap();
    let (_, _, before) = ferro.snapshot_create(Some("before")).unwrap();
    drop(ferro);
    font(&mut world, "2.0", true);
    let mut ferro = world.ferro();
    command(&ferro);
    cask(&mut ferro, Mode::Upgrade, &options).unwrap();
    offline(&mut ferro);
    // The file of the one in use goes, as before; not that of the one to come back to.
    assert_eq!(ferro.cleanup(false, false).unwrap().cache_files, 1);
    assert_eq!(read().as_deref(), Some("2.0"));

    command(&ferro);
    let back = undo(&mut ferro, &BrewUndo::Last).unwrap();
    assert!(
        back.steps[0].application && back.left.is_empty(),
        "{back:?}"
    );
    assert_eq!(read().as_deref(), Some("1.0"));
    let history = ferro.history(2).unwrap();
    assert_eq!(history[0].reverts, Some(history[1].id));

    // Removed, then back in the directory that was chosen for it.
    let names = ["font-test".to_owned()];
    command(&ferro);
    ferro
        .cask_uninstall(&names, false, false, &options)
        .unwrap();
    assert_eq!(read(), None);
    let back = ferro.brew_plan_restore(&before.homebrew.unwrap()).unwrap();
    assert_eq!(back.steps.len(), 1, "{back:?}");
    command(&ferro);
    undo(&mut ferro, &BrewUndo::Last).unwrap();
    assert_eq!(read().as_deref(), Some("1.0"));
    // The first command: it goes.
    command(&ferro);
    undo(&mut ferro, &BrewUndo::Last).unwrap();
    assert_eq!(read(), None);
    assert!(ferro.cask_list().unwrap().is_empty());
}

#[test]
fn a_database_of_a_later_version_is_not_given_to_an_older_one() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    let mut publish = |version: &str| {
        world.publish("data", version, &[]);
        let place = |path: &str| serde_json::json!({ "base": "var", "path": path });
        world.catalog.formulas[0].steps = vec![serde_json::json!({
            "type": "init_data_dir", "path": place("data"), "database": "postgresql",
        })];
        world.ferro()
    };
    let made_by = |ferro: &Ferro, version: &str| {
        let directory = ferro.brew_place().unwrap().prefix.root().join("var/data");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("PG_VERSION"), version).unwrap();
    };
    let mut ferro = publish("17.1");
    made_by(&ferro, "17");
    command(&ferro);
    install(&mut ferro, &["data"], Mode::Install).unwrap();
    drop(ferro);
    let mut ferro = publish("17.2");
    command(&ferro);
    install(&mut ferro, &[], Mode::Upgrade).unwrap();
    // Of the same major version: told.
    let back = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
    assert!(back.warnings[0].contains("may refuse it"), "{back:?}");
    assert_eq!(back.steps.len(), 1);
    made_by(&ferro, "18");
    let back = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
    assert!(
        why(&back)[0].1.contains("was made by version 18"),
        "{back:?}"
    );
    assert!(back.is_empty());
}

#[test]
fn two_that_take_the_same_place_change_it() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    // Both have the command `tool`.
    let tool = |world: &mut World, name: &str, other: &str| {
        world.publish(name, "1.0", &[]);
        let bin = format!("{name}/1.0/bin/tool");
        let bottle = tar_gz(&[Entry::bin(&bin, &format!("#!/bin/sh\necho {name}\n"))]);
        let digest = sha256(&bottle);
        world
            .server
            .serve(&format!("/bottles/{name}/blobs/sha256:{digest}"), bottle);
        let formula = world.catalog.formulas.iter_mut().find(|f| f.name == name);
        let formula = formula.unwrap();
        formula.conflicts = vec![(other.to_owned(), "both have `tool`".to_owned())];
        formula.bottle.as_mut().unwrap().sha256 = digest;
    };
    tool(&mut world, "one", "two");
    tool(&mut world, "two", "one");
    let mut ferro = world.ferro();
    install(&mut ferro, &["one"], Mode::Install).unwrap();
    let (_, _, before) = ferro.snapshot_create(Some("before")).unwrap();
    ferro.brew_uninstall(&["one".to_owned()], false).unwrap();
    install(&mut ferro, &["two"], Mode::Install).unwrap();
    let back = ferro.brew_plan_restore(&before.homebrew.unwrap()).unwrap();
    let done = ferro.brew_go_back(&back, &mut Silent).unwrap();
    // The other one gave its place first: there is nothing to say of it.
    assert!(done.notes.is_empty(), "{:?}", done.notes);
    assert_eq!(there(&ferro), ["one 1.0"]);
    assert_eq!(run(&world.root(), "tool"), "one\n");
}

#[test]
fn what_was_interrupted_while_it_was_undone_goes_on() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    world.publish("other", "1.0", &[]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["app", "other"], Mode::Install).unwrap();
    drop(ferro);
    world.publish("app", "1.1", &[]);
    world.publish("other", "1.1", &[]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &[], Mode::Upgrade).unwrap();
    // The power goes once the links of the first one are changed.
    command(&ferro);
    let prefix = ferro.brew_place().unwrap().prefix;
    let before = Before::of(&prefix, "app").undoing(true);
    ferro
        .brew_begin("brew-switch", ("app", "1.0"), &before)
        .unwrap();
    ferro_brew::pour::switch(&prefix, "app", "1.0").unwrap();
    drop(ferro);
    let mut ferro = world.ferro();
    ferro.brew_put_right().unwrap();
    ferro.cleanup(false, false).unwrap();
    let cut = &ferro.history(1).unwrap()[0];
    assert_eq!(cut.status, TransactionStatus::Failed);

    // The other one is what is left to undo, and the first one does not go forward again.
    command(&ferro);
    let back = undo(&mut ferro, &BrewUndo::Last).unwrap();
    assert_eq!(back.steps.len(), 1, "{back:?}");
    assert_eq!(there(&ferro), ["app 1.0", "other 1.0"]);
}

#[test]
fn a_snapshot_says_what_it_does_not_know() {
    let old = "schema = 1\ncreated = \"2026-12-01\"\n";
    assert_eq!(Bundle::parse(old, "x").unwrap().homebrew, None);
    let part = |lines: &str| Bundle::parse(&format!("{old}\n#| [homebrew]\n{lines}"), "x");
    assert!(part("#| prefix = \"/p\"\n").unwrap().homebrew.is_some());
    for wrong in [
        "#| prefix = \"/p\"\n#| [[homebrew.package]]\n#| name = \"../x\"\n#| version = \"1\"\n",
        "#| prefix = \"/p\"\n#| [[homebrew.package]]\n#| name = \"x\"\n#| version = \"../1\"\n",
        "#| prefix = \"/p\"\n#| services = [\"/x\"]\n",
        "#| prefix = \"/p\"\n#| later = 1\n",
        "#| prefix =\n",
    ] {
        assert!(part(wrong).is_err(), "{wrong}");
    }
}

/// More packages than what the history is looked at for the last operations.
#[test]
fn a_long_rollback_that_was_stopped_goes_on() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    let names: Vec<String> = (10..36).map(|i| format!("p{i}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    for name in &names {
        world.publish(name, "1.0", &[]);
    }
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["p10"], Mode::Install).unwrap();
    command(&ferro);
    install(&mut ferro, &refs[1..], Mode::Install).unwrap();
    command(&ferro);
    ferro.brew_uninstall(&names, false).unwrap();
    drop(ferro);
    for name in &names {
        world.publish(name, "2.0", &[]);
    }
    let mut ferro = world.ferro();
    command(&ferro);
    let back = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
    assert_eq!(back.steps.len(), 26);
    let stop = Stop::default();
    ferro.set_stop(stop.clone());
    let mut progress = StopAt {
        stop,
        name: "p33",
        steps: Vec::new(),
    };
    let stopped = ferro.brew_go_back(&back, &mut progress).unwrap_err();
    assert!(matches!(stopped, Error::Stopped { .. }), "{stopped}");
    ferro.set_stop(Stop::default());
    let done = there(&ferro).len();
    assert!((21..26).contains(&done), "{done}");

    // Nothing of the others was forgotten, and the same command goes on.
    assert_eq!(ferro.cleanup(false, false).unwrap().cache_files, 0);
    ferro.brew_sweep(&ferro.brew_place().unwrap());
    offline(&mut ferro);
    command(&ferro);
    let back = undo(&mut ferro, &BrewUndo::Last).unwrap();
    assert!(back.left.is_empty(), "{:?}", back.left);
    assert_eq!(back.steps.len(), 26 - done);
    assert_eq!(there(&ferro).len(), 26);
}

#[test]
fn a_dependency_that_has_another_name_now_is_said() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("app", "1.0", &["base"]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    command(&ferro);
    ferro.brew_uninstall(&["app".to_owned()], false).unwrap();
    command(&ferro);
    ferro.brew_autoremove().unwrap();
    drop(ferro);
    world.catalog.formulas.retain(|f| f.name != "base");
    world.publish("newbase", "1.1", &[]);
    world.publish("app", "1.1", &["newbase"]);
    let renames = &mut world.catalog.renames;
    renames.insert("base".into(), "newbase".into());
    let ferro = world.ferro();
    let back = ferro.brew_plan_rollback(&BrewUndo::Package("app".to_owned()));
    let back = back.unwrap();
    assert!(back.is_empty());
    let said = "it needs base, which is not here: Homebrew calls it newbase now";
    assert_eq!(why(&back), [("app", said)]);
}
