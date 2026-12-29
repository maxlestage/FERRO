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

/// How each package that is installed is held.
fn held(ferro: &Ferro) -> Vec<String> {
    let all = ferro.brew_list().unwrap().into_iter();
    all.map(|p| {
        let pinned = if p.pinned.is_some() { " pinned" } else { "" };
        let linked = if p.linked { "" } else { " unlinked" };
        let asked = if p.receipt.on_request() { " asked" } else { "" };
        format!("{} {}{pinned}{linked}{asked}", p.keg.name, p.keg.version)
    })
    .collect()
}

/// The same for the applications.
fn applications(ferro: &Ferro) -> Vec<String> {
    let all = ferro.cask_list().unwrap().into_iter();
    all.map(|c| {
        let pinned = if c.pinned.is_some() { " pinned" } else { "" };
        let asked = if c.on_request { " asked" } else { "" };
        format!("{} {}{pinned}{asked}", c.token, c.version.unwrap())
    })
    .collect()
}

/// A package that has these commands.
fn with_commands(world: &mut World, name: &str, version: &str, commands: &[&str]) {
    world.publish(name, version, &[]);
    let command = |command: &&str| {
        let path = format!("{name}/{version}/bin/{command}");
        Entry::bin(&path, &format!("#!/bin/sh\necho {name} {version}\n"))
    };
    let bottle = tar_gz(&commands.iter().map(command).collect::<Vec<_>>());
    let digest = sha256(&bottle);
    let path = format!("/bottles/{name}/blobs/sha256:{digest}");
    world.server.serve(&path, bottle);
    let formula = world.catalog.formulas.iter_mut().find(|f| f.name == name);
    formula.unwrap().bottle.as_mut().unwrap().sha256 = digest;
}

/// Fonts go in a directory of the test.
fn in_fonts(world: &World) -> CaskOptions {
    let fonts = world.dir.path().join("fonts").display().to_string();
    CaskOptions {
        places: vec![("fontdir".to_owned(), fonts)],
        ..CaskOptions::default()
    }
}

/// Another program, which works on the prefix when a step of FERRO begins.
struct Meanwhile<'a> {
    name: &'a str,
    step: Step,
    does: Box<dyn FnMut() + 'a>,
}

impl Progress for Meanwhile<'_> {
    fn step(&mut self, name: &str, step: Step) {
        if name == self.name && step == self.step {
            (self.does)();
        }
    }
    fn downloading(&mut self, _: &str, _: u64, _: Option<u64>) {}
}

/// As `brew install late` leaves it: it needs `lib`.
fn brew_installs_late(prefix: &ferro_brew::Prefix) {
    let keg = prefix.keg("late", "1.0");
    std::fs::create_dir_all(&keg.path).unwrap();
    let receipt = serde_json::json!({
        "source": { "tap": "homebrew/core" },
        "poured_from_bottle": true,
        "installed_on_request": true,
        "runtime_dependencies": [{
            "full_name": "lib", "version": "1.0", "pkg_version": "1.0", "declared_directly": true,
        }],
    });
    std::fs::write(keg.path.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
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
    let back = ferro.brew_plan_restore(&part, false).unwrap();
    assert!(back.left.is_empty(), "{back:?}");
    // One file is no longer served: nothing changes, and it is said.
    let kept = ferro.brew_kept::<BrewFormula>("lost", "1.0").unwrap();
    let digest = kept.entry.bottle.unwrap().sha256;
    world
        .server
        .refuse(&format!("/bottles/lost/blobs/sha256:{digest}"), 404);
    let missing = match ferro.brew_go_back(&back, &mut Silent) {
        Err(Error::BrewNotHad { missing, .. }) => missing,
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
    let back = ferro.brew_plan_restore(&part, false).unwrap();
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
    let back = ferro
        .brew_plan_restore(&before.homebrew.unwrap(), false)
        .unwrap();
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
    let back = ferro
        .brew_plan_restore(&before.homebrew.unwrap(), false)
        .unwrap();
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

#[test]
fn nothing_changes_when_the_network_is_down() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    font(&mut world, "1.0", true);
    world.publish("tool", "1.0", &[]);
    let options = in_fonts(&world);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], Mode::Install).unwrap();
    cask(&mut ferro, Mode::Install, &options).unwrap();
    let (_, _, taken) = ferro.snapshot_create(None).unwrap();
    let part = taken.homebrew.unwrap();
    ferro.brew_uninstall(&["tool".to_owned()], false).unwrap();
    drop(ferro);
    world.publish("newer", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["newer"], Mode::Install).unwrap();
    ferro.cleanup(true, false).unwrap();
    let kept = ferro.brew_kept::<BrewFormula>("tool", "1.0").unwrap();
    let digest = kept.entry.bottle.unwrap().sha256;
    let path = format!("/bottles/tool/blobs/sha256:{digest}");
    let back = ferro.brew_plan_restore(&part, false).unwrap();
    assert_eq!(back.steps.len(), 2, "{back:?}");
    ferro.set_config("download.retries", "0").unwrap();
    // It may be there again in a moment, or for someone else.
    for status in [401, 403, 429, 500, 503] {
        world.server.refuse(&path, status);
        let error = ferro.brew_go_back(&back, &mut Silent).unwrap_err();
        let again = matches!(error, Error::BrewNotHad { gone: false, .. });
        assert!(again, "{status} {error}");
        assert_eq!(there(&ferro), ["newer 1.0"]);
    }
    world.server.refuse(&path, 410);
    let error = ferro.brew_go_back(&back, &mut Silent).unwrap_err();
    assert!(matches!(error, Error::BrewNotHad { .. }), "{error}");
    // Another file in its place.
    world.server.serve(&path, b"other".to_vec());
    let error = ferro.brew_go_back(&back, &mut Silent).unwrap_err();
    assert!(matches!(error, Error::BrewNotHad { .. }), "{error}");
    offline(&mut ferro);
    let error = ferro.brew_go_back(&back, &mut Silent).unwrap_err();
    assert!(
        matches!(error, Error::BrewNotHad { gone: false, .. }),
        "{error}"
    );
    let said = error.to_string();
    assert!(said.starts_with("nothing was changed: "), "{said}");
    assert!(said.ends_with(". `--without tool` leaves it out"), "{said}");
    assert_eq!(there(&ferro), ["newer 1.0"]);
}

#[test]
fn the_directories_of_a_file_that_was_given_are_not_used() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    font(&mut world, "1.0", true);
    let options = in_fonts(&world);
    let chosen = &options.places[0].1;
    let mut ferro = world.ferro();
    cask(&mut ferro, Mode::Install, &options).unwrap();
    let (_, file, taken) = ferro.snapshot_create(None).unwrap();
    assert!(ferro.is_saved_snapshot(&file));
    let given = world.dir.path().join("given.toml");
    std::fs::write(&given, taken.to_toml()).unwrap();
    assert!(!ferro.is_saved_snapshot(&given));
    let part = taken.homebrew.unwrap();
    let names = ["font-test".to_owned()];
    ferro
        .cask_uninstall(&names, false, false, &options)
        .unwrap();

    // One's own: it is shown.
    let back = ferro.brew_plan_restore(&part, false).unwrap();
    assert_eq!(back.steps[0].places["fontdir"], *chosen);
    assert!(back.warnings.is_empty(), "{back:?}");
    let back = ferro.brew_plan_restore(&part, true).unwrap();
    assert!(back.steps[0].places.is_empty(), "{back:?}");
    assert!(
        back.warnings[0].contains("font-test: the directories"),
        "{back:?}"
    );
    let json = serde_json::to_string(&back.steps).unwrap();
    assert!(!json.contains(chosen.as_str()), "{json}");
}

#[test]
fn what_would_lose_its_commands_stays() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    with_commands(&mut world, "app", "1.0", &["app", "tool"]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    let (_, _, taken) = ferro.snapshot_create(None).unwrap();
    let mut part = taken.homebrew.unwrap();
    drop(ferro);
    with_commands(&mut world, "app", "1.1", &["app"]);
    with_commands(&mut world, "other", "1.0", &["tool"]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &[], Mode::Upgrade).unwrap();
    let upgrade = BrewUndo::Operation(ferro.history(1).unwrap()[0].id);
    command(&ferro);
    install(&mut ferro, &["other"], Mode::Install).unwrap();
    // Its version is still here, then it is to be put in place again.
    for cleaned in [false, true] {
        if cleaned {
            ferro.brew_cleanup(false).unwrap();
        }
        let mut back = ferro.brew_plan_rollback(&upgrade).unwrap();
        if cleaned {
            let missing = match ferro.brew_go_back(&back, &mut Silent) {
                Err(Error::BrewNotHad { missing, .. }) => missing,
                other => panic!("{other:?}"),
            };
            back = ferro.brew_plan_without(&back, &missing).unwrap();
        }
        assert!(back.is_empty(), "{back:?}");
        let said = why(&back)[0].1.to_owned();
        assert!(said.contains("belongs to other, which stays"), "{said}");
        assert_eq!(run(&world.root(), "app"), "app 1.1\n");
        assert_eq!(run(&world.root(), "tool"), "other 1.0\n");
    }
    // When the other one goes, it has its place, from the cache as from the `Cellar`.
    for by_switching in [false, true] {
        let back = ferro.brew_plan_restore(&part, false).unwrap();
        assert!(back.left.is_empty(), "{back:?}");
        assert_eq!(back.steps[0].by == BackBy::Switching, by_switching);
        let done = ferro.brew_go_back(&back, &mut Silent).unwrap();
        assert!(done.notes.is_empty(), "{done:?}");
        assert_eq!(there(&ferro), ["app 1.0"]);
        assert_eq!(run(&world.root(), "tool"), "app 1.0\n");
        install(&mut ferro, &[], Mode::Upgrade).unwrap();
        install(&mut ferro, &["other"], Mode::Install).unwrap();
    }

    // At the same version, only its links are missing: they cannot be made either.
    ferro.brew_link("app", false, false).unwrap();
    ferro.brew_switch("app", "1.0").unwrap();
    let other = BrewState::of(&ferro.brew_installed("other").unwrap().unwrap());
    part.packages.push(other);
    let back = ferro.brew_plan_restore(&part, false).unwrap();
    assert!(back.is_empty(), "{back:?}");
    assert!(why(&back)[0].1.contains("not linked, as"), "{back:?}");
}

#[test]
fn what_is_pinned_since_stays() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    font(&mut world, "1.0", true);
    let options = in_fonts(&world);
    world.publish("app", "1.0", &[]);
    world.publish("same", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app", "same"], Mode::Install).unwrap();
    cask(&mut ferro, Mode::Install, &options).unwrap();
    let (_, _, taken) = ferro.snapshot_create(None).unwrap();
    drop(ferro);
    world.publish("app", "1.1", &[]);
    world.publish("extra", "1.0", &[]);
    font(&mut world, "2.0", true);
    let mut ferro = world.ferro();
    install(&mut ferro, &[], Mode::Upgrade).unwrap();
    install(&mut ferro, &["extra"], Mode::Install).unwrap();
    cask(&mut ferro, Mode::Upgrade, &options).unwrap();
    for name in ["app", "extra", "same"] {
        ferro.brew_pin(name, true).unwrap();
    }
    let prefix = ferro.brew_place().unwrap().prefix;
    ferro_brew::pour::pin_cask(&prefix, "font-test", "2.0", true).unwrap();
    let before = (held(&ferro), applications(&ferro));
    let part = taken.homebrew.unwrap();
    let back = ferro.brew_plan_restore(&part, false).unwrap();
    assert!(back.is_empty(), "{back:?}");
    let left = why(&back);
    for (name, version) in [("app", "1.1"), ("extra", "1.0"), ("font-test", "2.0")] {
        let said = format!("it is pinned at {version} (`ferro unpin {name}` releases it)");
        assert!(left.contains(&(name, said.as_str())), "{left:?}");
    }
    assert_eq!(back.warnings, ["same was pinned since, and stays pinned"]);
    ferro.brew_go_back(&back, &mut Silent).unwrap();
    assert_eq!((held(&ferro), applications(&ferro)), before);
    // Nor does it go, if it was not there then.
    let mut without = part;
    without.applications.clear();
    let back = ferro.brew_plan_restore(&without, false).unwrap();
    let said = "it is pinned at 2.0 (`ferro unpin font-test` releases it)";
    assert!(why(&back).contains(&("font-test", said)), "{back:?}");
}

#[test]
fn an_application_is_held_as_it_was() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    font(&mut world, "1.0", true);
    let options = in_fonts(&world);
    let mut ferro = world.ferro();
    cask(&mut ferro, Mode::Install, &options).unwrap();
    let prefix = ferro.brew_place().unwrap().prefix;
    ferro_brew::pour::pin_cask(&prefix, "font-test", "1.0", true).unwrap();
    assert_eq!(applications(&ferro), ["font-test 1.0 pinned asked"]);
    let (_, _, taken) = ferro.snapshot_create(None).unwrap();
    let part = taken.homebrew.unwrap();
    let pin = world.root().join("var/homebrew/pinned_casks/font-test");
    // As Homebrew writes it.
    let said = Path::new("../../../Caskroom/font-test/1.0");
    assert_eq!(std::fs::read_link(&pin).unwrap(), said);

    let released = |ferro: &mut Ferro| {
        std::fs::remove_file(&pin).unwrap();
        ferro_brew::caskroom::ask_for(&prefix, "font-test", false).unwrap();
        assert_eq!(applications(ferro), ["font-test 1.0"]);
    };
    released(&mut ferro);
    let back = ferro.brew_plan_restore(&part, false).unwrap();
    let to = vec!["asked for", "pinned"];
    assert_eq!(back.steps[0].by, BackBy::Marking { to });
    ferro.brew_go_back(&back, &mut Silent).unwrap();
    assert_eq!(applications(&ferro), ["font-test 1.0 pinned asked"]);

    // The same when it was not there any more.
    released(&mut ferro);
    let names = ["font-test".to_owned()];
    ferro
        .cask_uninstall(&names, false, false, &options)
        .unwrap();
    let back = ferro.brew_plan_restore(&part, false).unwrap();
    ferro.brew_go_back(&back, &mut Silent).unwrap();
    assert_eq!(applications(&ferro), ["font-test 1.0 pinned asked"]);
    let back = ferro.brew_plan_restore(&part, false).unwrap();
    assert!(back.is_empty() && back.left.is_empty(), "{back:?}");
}

#[test]
fn an_application_has_its_place_from_the_one_that_goes() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    font(&mut world, "1.0", true);
    let mut other = world.catalog.casks[0].clone();
    other.token = "font-other".into();
    other.conflicts = vec!["font-test".into()];
    world.catalog.casks[0].conflicts = vec!["font-other".into()];
    world.catalog.casks.insert(0, other);
    let options = in_fonts(&world);
    let mut ferro = world.ferro();
    cask(&mut ferro, Mode::Install, &options).unwrap();
    let (_, _, taken) = ferro.snapshot_create(None).unwrap();
    let names = ["font-test".to_owned()];
    ferro
        .cask_uninstall(&names, false, false, &options)
        .unwrap();
    let plan = ferro.cask_plan(&["font-other".to_owned()], Mode::Install, &options);
    ferro
        .cask_install(&plan.unwrap(), &options, &mut Silent)
        .unwrap();
    assert_eq!(applications(&ferro), ["font-other 1.0 asked"]);
    let part = taken.homebrew.unwrap();
    let back = ferro.brew_plan_restore(&part, false).unwrap();
    assert!(back.left.is_empty(), "{back:?}");
    ferro.brew_go_back(&back, &mut Silent).unwrap();
    assert_eq!(applications(&ferro), ["font-test 1.0 asked"]);
    assert!(world.dir.path().join("fonts/Test.ttf").exists());
}

#[test]
fn an_application_comes_back_only_with_what_it_needs() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    font(&mut world, "1.0", true);
    world.publish("lib", "1.0", &[]);
    let archive = tar_gz(&[Entry::file("fonts/App.ttf", "app")]);
    let mut app = world.catalog.casks[0].clone();
    app.token = "a-app".into();
    app.sha256 = Some(sha256(&archive));
    app.urls = vec![world.server.serve("/fonts/app.tar.gz", archive)];
    app.artifacts = vec![serde_json::json!({ "font": ["fonts/App.ttf"] })];
    app.depends_on.casks = vec!["font-test".into()];
    app.depends_on.formulas = vec!["lib".into()];
    world.catalog.casks.insert(0, app);
    let options = in_fonts(&world);
    let mut ferro = world.ferro();
    install(&mut ferro, &["lib"], Mode::Install).unwrap();
    let plan = ferro.cask_plan(&["a-app".to_owned()], Mode::Install, &options);
    ferro
        .cask_install(&plan.unwrap(), &options, &mut Silent)
        .unwrap();
    let all = ["a-app 1.0 asked", "font-test 1.0"];
    assert_eq!(applications(&ferro), all);
    let (_, _, taken) = ferro.snapshot_create(None).unwrap();
    let part = taken.homebrew.unwrap();
    // A package, or an application, that another one needs stays, whatever a snapshot says.
    let mut without = part.clone();
    let applications_then = &mut without.applications;
    applications_then.retain(|application| application.name == "a-app");
    let back = ferro.brew_plan_restore(&without, false).unwrap();
    assert_eq!(why(&back), [("font-test", "a-app needs it, and stays")]);
    assert!(back.is_empty(), "{back:?}");
    let mut without = part.clone();
    without.packages.clear();
    let back = ferro.brew_plan_restore(&without, false).unwrap();
    assert_eq!(why(&back), [("lib", "a-app needs it, and stays")]);
    assert!(back.is_empty(), "{back:?}");

    for name in ["a-app", "font-test"] {
        command(&ferro);
        let name = [name.to_owned()];
        ferro.cask_uninstall(&name, false, false, &options).unwrap();
    }
    command(&ferro);
    let app = BrewUndo::Package("a-app".into());
    let back = ferro.brew_plan_rollback(&app).unwrap();
    let said = "it needs font-test, which is not here";
    assert_eq!(why(&back), [("a-app", said)]);
    // Together, what is needed first.
    let back = ferro.brew_plan_restore(&part, false).unwrap();
    let order: Vec<&str> = back.steps.iter().map(|step| step.name.as_str()).collect();
    assert_eq!(order, ["font-test", "a-app"]);
    ferro.brew_go_back(&back, &mut Silent).unwrap();
    assert_eq!(applications(&ferro), all);

    // Without the package neither.
    ferro
        .cask_uninstall(&["a-app".to_owned()], false, false, &options)
        .unwrap();
    ferro.brew_uninstall(&["lib".to_owned()], false).unwrap();
    let back = ferro.brew_plan_rollback(&app).unwrap();
    let said = "it needs lib, which is not here";
    assert_eq!(why(&back), [("a-app", said)]);
}

#[test]
fn homebrew_is_kept_from_what_changes_and_from_nothing_else() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("app", "1.0", &["base"]);
    world.publish("apart", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app", "apart"], Mode::Install).unwrap();
    let (_, _, taken) = ferro.snapshot_create(None).unwrap();
    let part = taken.homebrew.unwrap();
    ferro.brew_uninstall(&["app".to_owned()], false).unwrap();
    let prefix = ferro.brew_place().unwrap().prefix;
    let locked = |name: &str| ferro_brew::survey::locked(&prefix, &[name.to_owned()]);
    // `brew upgrade apart` is at work.
    let _theirs = locked("apart").unwrap();
    let back = ferro.brew_plan_restore(&part, false).unwrap();
    let base = std::cell::Cell::new(None);
    let mut progress = Meanwhile {
        name: "app",
        step: Step::Install,
        does: Box::new(|| base.set(Some(locked("base").is_ok()))),
    };
    ferro.brew_go_back(&back, &mut progress).unwrap();
    drop(progress);
    // It could not remove what `app` was about to need.
    assert_eq!(base.get(), Some(false));
    assert_eq!(there(&ferro), ["apart 1.0", "app 1.0", "base 1.0"]);

    // Of one that is to go too.
    let mut without = part.clone();
    without.packages.retain(|package| package.name != "app");
    ferro.brew_link("base", false, false).unwrap();
    let _app = locked("app").unwrap();
    let back = ferro.brew_plan_restore(&without, false).unwrap();
    let busy = ferro.brew_go_back(&back, &mut Silent).unwrap_err();
    assert!(busy.to_string().contains("working on app"), "{busy}");
    // Before anything of the others changed.
    assert!(!ferro.brew_installed("base").unwrap().unwrap().linked);
}

#[test]
fn what_is_needed_since_does_not_go() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    font(&mut world, "1.0", true);
    world.publish("lib", "1.0", &[]);
    let options = in_fonts(&world);
    let mut ferro = world.ferro();
    cask(&mut ferro, Mode::Install, &options).unwrap();
    let (_, _, taken) = ferro.snapshot_create(None).unwrap();
    let names = ["font-test".to_owned()];
    ferro
        .cask_uninstall(&names, false, false, &options)
        .unwrap();
    install(&mut ferro, &["lib"], Mode::Install).unwrap();
    let back = ferro.brew_plan_restore(&taken.homebrew.unwrap(), false);
    let back = back.unwrap();
    assert_eq!(back.steps.len(), 2, "{back:?}");
    let prefix = ferro.brew_place().unwrap().prefix;
    let mut progress = Meanwhile {
        name: "font-test",
        step: Step::Install,
        does: Box::new(|| brew_installs_late(&prefix)),
    };
    let done = ferro.brew_go_back(&back, &mut progress).unwrap();
    assert_eq!(there(&ferro), ["late 1.0", "lib 1.0"]);
    assert_eq!(done.done.len(), 1, "{done:?}");
    assert_eq!(done.left[0].name, "lib");
    assert_eq!(done.left[0].why, "late needs it, and stays");
}

#[test]
fn what_changed_since_the_question_is_not_done() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    world.publish("other", "1.0", &[]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["app", "other"], Mode::Install).unwrap();
    let (_, _, taken) = ferro.snapshot_create(None).unwrap();
    let names = ["app", "other"].map(str::to_owned);
    ferro.brew_uninstall(&names, false).unwrap();
    drop(ferro);
    // A policy that came meanwhile, then a package.
    let mut ferro = world.ferro();
    let back = ferro.brew_plan_restore(&taken.homebrew.unwrap(), false);
    let back = back.unwrap();
    assert_eq!(back.steps.len(), 2);
    let policy = ferro.policy_file();
    std::fs::write(&policy, "[packages]\ndeny = [\"other\"]\n").unwrap();
    let error = ferro.brew_go_back(&back, &mut Silent).unwrap_err();
    assert!(error.to_string().contains("run it again"), "{error}");
    assert!(there(&ferro).is_empty());
    std::fs::remove_file(&policy).unwrap();
    drop(ferro);
    let mut ferro = world.ferro();
    install(&mut ferro, &["other"], Mode::Install).unwrap();
    let error = ferro.brew_go_back(&back, &mut Silent).unwrap_err();
    assert!(error.to_string().contains("run it again"), "{error}");
    assert_eq!(there(&ferro), ["other 1.0"]);
}

#[test]
fn a_command_that_cannot_be_undone_says_what_came_before() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("one", "1.0", &[]);
    world.publish("three", "1.0", &[]);
    world.publish("two", "1.0", &[]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["one", "three"], Mode::Install).unwrap();
    let first = ferro.history(1).unwrap()[0].id;
    command(&ferro);
    install(&mut ferro, &["two"], Mode::Install).unwrap();
    // `brew upgrade two`.
    let prefix = ferro.brew_place().unwrap().prefix;
    let (old, new) = (prefix.keg("two", "1.0"), prefix.keg("two", "1.1"));
    std::fs::rename(old.path, new.path).unwrap();
    // As often as it is asked, nothing older goes in its place.
    for _ in 0..2 {
        command(&ferro);
        let back = undo(&mut ferro, &BrewUndo::Last).unwrap();
        assert!(back.is_empty() && why(&back)[0].0 == "two", "{back:?}");
        let further = back.further.unwrap();
        assert_eq!((further.operation.id, further.all), (first, true));
    }
    let all = ["one 1.0", "three 1.0", "two 1.1"];
    assert_eq!(there(&ferro), all);
    // Installed again: there is nothing to go back to, and it is said.
    command(&ferro);
    install(&mut ferro, &["one"], Mode::Reinstall).unwrap();
    command(&ferro);
    let back = undo(&mut ferro, &BrewUndo::Last).unwrap();
    assert!(back.is_empty());
    let said = "it was only installed again: there is nothing to go back to";
    assert_eq!(why(&back), [("one", said)]);
    assert!(back.further.is_some());
    assert_eq!(there(&ferro), all);
    // Once it is named.
    let back = undo(&mut ferro, &BrewUndo::Command(first)).unwrap();
    assert_eq!(back.undoes.len(), 2);
    assert!(!there(&ferro).contains(&"three 1.0".to_owned()));
}

#[test]
fn an_operation_that_changed_nothing_is_said() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    world.publish("other", "1.0", &[]);
    let mut ferro = world.ferro();
    command(&ferro);
    let own = ferro.db.begin("install", "tool", "1").unwrap();
    let done = TransactionStatus::Committed;
    ferro.db.finish(own, done, None).unwrap();
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    // The power goes before the first change.
    command(&ferro);
    let before = Before::of(&ferro.brew_place().unwrap().prefix, "other");
    ferro
        .brew_begin("brew-install", ("other", "1.0"), &before)
        .unwrap();
    drop(ferro);
    let mut ferro = world.ferro();
    ferro.cleanup(false, false).unwrap();
    let cut = ferro.history(1).unwrap().remove(0);
    assert_eq!(cut.status, TransactionStatus::Failed);
    assert_eq!(ferro.whose_operation(own, true).unwrap(), (true, true));
    command(&ferro);
    // It is said, whether the history says that it was interrupted or not, and what is older
    // stays until it is named.
    for ended in [cut.status, TransactionStatus::Started] {
        ferro
            .db
            .finish(cut.id, ended, cut.detail.as_deref())
            .unwrap();
        command(&ferro);
        let back = undo(&mut ferro, &BrewUndo::Last).unwrap();
        let said = "that was interrupted before it changed anything";
        assert_eq!(why(&back), [("other", said)]);
        assert!(back.is_empty() && !back.finished);
        assert_eq!(back.further.unwrap().operation.package, "app");
        assert_eq!(there(&ferro), ["app 1.0"]);
    }
    undo(&mut ferro, &BrewUndo::Command(own)).unwrap();
    assert!(there(&ferro).is_empty());
    // What is left of that command is about FERRO's own package alone.
    assert_eq!(ferro.whose_operation(own, true).unwrap(), (false, true));
}

#[test]
fn what_was_interrupted_before_it_was_held_is_held() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    world.publish("other", "1.0", &[]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["app", "other"], Mode::Install).unwrap();
    ferro.brew_pin("app", true).unwrap();
    command(&ferro);
    let names = ["app", "other"].map(str::to_owned);
    ferro.brew_uninstall(&names, false).unwrap();
    // It ends as the second one is about to be put in place.
    command(&ferro);
    let back = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
    let mut progress = Meanwhile {
        name: "other",
        step: Step::Install,
        does: Box::new(|| panic!("the power goes")),
    };
    let went = std::panic::AssertUnwindSafe(|| ferro.brew_go_back(&back, &mut progress));
    assert!(std::panic::catch_unwind(went).is_err());
    drop(progress);
    drop(ferro);
    let mut ferro = world.ferro();
    ferro.brew_put_right().unwrap();
    assert_eq!(held(&ferro), ["app 1.0 pinned asked"]);
    command(&ferro);
    undo(&mut ferro, &BrewUndo::Last).unwrap();
    let both = ["app 1.0 pinned asked", "other 1.0 asked"];
    assert_eq!(held(&ferro), both);

    // Later still: it is in place, and the history does not say that it is undone.
    ferro.brew_pin("app", false).unwrap();
    ferro.brew_uninstall(&names[1..], false).unwrap();
    ferro.brew_link("app", false, false).unwrap();
    command(&ferro);
    install(&mut ferro, &["other"], Mode::Install).unwrap();
    ferro.brew_pin("other", true).unwrap();
    command(&ferro);
    let prefix = ferro.brew_place().unwrap().prefix;
    let asked = Before::of(&prefix, "other");
    let removed = ferro
        .brew_begin("brew-uninstall", ("other", "1.0"), &asked)
        .unwrap();
    ferro.brew_done(removed, None, None).unwrap();
    ferro.brew_pin("other", false).unwrap();
    command(&ferro);
    let undoing = Before::of(&prefix, "other").undoing(true);
    let cut = ferro
        .brew_begin("brew-install", ("other", "1.0"), &undoing)
        .unwrap();
    ferro
        .db
        .finish(cut, TransactionStatus::Failed, None)
        .unwrap();
    let back = undo(&mut ferro, &BrewUndo::Last).unwrap();
    let to = vec!["pinned"];
    assert_eq!(back.steps[0].by, BackBy::Marking { to });
    assert_eq!(held(&ferro)[1], "other 1.0 pinned asked");
    let record = ferro.db.transaction(removed).unwrap().unwrap();
    assert_eq!(record.reverted_by, Some(cut));
}

#[test]
fn a_version_that_is_still_here_is_held_at_once() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    world.publish("other", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app", "other"], Mode::Install).unwrap();
    ferro.brew_pin("app", true).unwrap();
    let (_, _, taken) = ferro.snapshot_create(None).unwrap();
    ferro.brew_pin("app", false).unwrap();
    ferro.brew_uninstall(&["other".to_owned()], false).unwrap();
    drop(ferro);
    world.publish("app", "1.1", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &[], Mode::Upgrade).unwrap();
    let back = ferro.brew_plan_restore(&taken.homebrew.unwrap(), false);
    let back = back.unwrap();
    assert_eq!(back.steps[0].by, BackBy::Switching);
    let mut progress = Meanwhile {
        name: "other",
        step: Step::Install,
        does: Box::new(|| panic!("the power goes")),
    };
    let went = std::panic::AssertUnwindSafe(|| ferro.brew_go_back(&back, &mut progress));
    assert!(std::panic::catch_unwind(went).is_err());
    drop(progress);
    assert_eq!(held(&ferro), ["app 1.0 pinned asked"]);
}

#[test]
fn how_a_package_is_held_is_shown_with_its_version() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    drop(ferro);
    world.publish("app", "1.1", &[]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &[], Mode::Upgrade).unwrap();
    ferro.brew_link("app", false, false).unwrap();
    command(&ferro);
    let back = undo(&mut ferro, &BrewUndo::Last).unwrap();
    assert_eq!(back.steps[0].also, ["linked"]);
    assert_eq!(held(&ferro), ["app 1.0 asked"]);
}

/// The version of today comes in the place of one that nothing describes.
#[test]
fn what_another_one_needs_comes_as_it_is_today() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("app", "1.0", &["base"]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["base"], Mode::Install).unwrap();
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    let (_, _, taken) = ferro.snapshot_create(None).unwrap();
    let names = ["app", "base"].map(str::to_owned);
    ferro.brew_uninstall(&names, false).unwrap();
    // As when Homebrew itself had installed it.
    let kept = world.root().join("homebrew/entries/formula/base");
    std::fs::remove_dir_all(kept).unwrap();
    drop(ferro);
    world.publish("base", "2.0", &[]);
    let mut ferro = world.ferro();
    let part = taken.homebrew.unwrap();
    let back = ferro.brew_plan_restore(&part, false).unwrap();
    assert_eq!(why(&back)[0].0, "base", "{back:?}");
    assert!(back.warnings[0].contains("2.0 comes with it"), "{back:?}");
    ferro.brew_go_back(&back, &mut Silent).unwrap();
    assert_eq!(held(&ferro), ["app 1.0 asked", "base 2.0 asked"]);
}

/// The pin was of the version that does not come back.
#[test]
fn a_pin_is_put_back_only_on_the_version_that_had_it() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("app", "1.0", &["base"]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    ferro.brew_pin("app", true).unwrap();
    ferro.brew_pin("base", true).unwrap();
    let (_, _, taken) = ferro.snapshot_create(None).unwrap();
    let names = ["app", "base"].map(str::to_owned);
    ferro.brew_uninstall(&names, false).unwrap();
    let kept = world.root().join("homebrew/entries/formula/base");
    std::fs::remove_dir_all(kept).unwrap();
    drop(ferro);
    world.publish("base", "2.0", &[]);
    let mut ferro = world.ferro();
    let back = ferro.brew_plan_restore(&taken.homebrew.unwrap(), false);
    ferro.brew_go_back(&back.unwrap(), &mut Silent).unwrap();
    assert_eq!(held(&ferro), ["app 1.0 pinned asked", "base 2.0"]);
}

/// All that a command did can be undone as long as one of its operations is among the last
/// ones, or as its undoing goes on.
#[test]
fn what_is_left_of_a_command_is_kept_whatever_comes_after() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    let names: Vec<String> = (10..36).map(|i| format!("p{i}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    for name in &names {
        world.publish(name, "1.0", &[]);
    }
    world.publish("x", "1.0", &[]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &refs, Mode::Install).unwrap();
    command(&ferro);
    ferro.brew_uninstall(&names, false).unwrap();
    drop(ferro);
    for name in &names {
        world.publish(name, "2.0", &[]);
    }
    let mut ferro = world.ferro();
    let kept = |ferro: &mut Ferro| {
        ferro.cleanup(false, false).unwrap();
        ferro.brew_sweep(&ferro.brew_place().unwrap());
        let kept = |name: &&String| ferro.brew_kept::<BrewFormula>(name, "1.0").is_some();
        names.iter().filter(kept).count()
    };
    command(&ferro);
    install(&mut ferro, &["x"], Mode::Install).unwrap();
    assert_eq!(kept(&mut ferro), 26);
    // One of them alone is no reason to keep the others any longer.
    let one = ferro.history(100).unwrap();
    let one = one.iter().find(|r| r.package == "p20").unwrap().id;
    command(&ferro);
    undo(&mut ferro, &BrewUndo::Operation(one)).unwrap();
    assert!(!before_is_whole(&ferro));
    undo(&mut ferro, &BrewUndo::Package("x".to_owned())).unwrap();

    // The undoing of all of them is stopped, and the last operations are others.
    let stop = Stop::default();
    ferro.set_stop(stop.clone());
    let mut progress = StopAt {
        stop,
        name: "p13",
        steps: Vec::new(),
    };
    command(&ferro);
    let back = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
    assert_eq!(back.steps.len(), 25);
    let stopped = ferro.brew_go_back(&back, &mut progress).unwrap_err();
    assert!(matches!(stopped, Error::Stopped { .. }), "{stopped}");
    ferro.set_stop(Stop::default());
    let done = there(&ferro).len();
    assert!((2..10).contains(&done), "{done}");
    assert!(before_is_whole(&ferro));
    for _ in 0..11 {
        command(&ferro);
        install(&mut ferro, &["x"], Mode::Install).unwrap();
        ferro.brew_uninstall(&["x".to_owned()], false).unwrap();
    }
    // `brew install p35`: a rollback would leave it alone.
    command(&ferro);
    install(&mut ferro, &["p35"], Mode::Install).unwrap();
    let id = ferro.history(1).unwrap()[0].id;
    ferro.db.mark_reverted(id, id).unwrap();
    assert!(kept(&mut ferro) >= 26 - done - 1);
    assert!(ferro.brew_kept::<BrewFormula>("p35", "1.0").is_none());
    offline(&mut ferro);
    let back = undo(&mut ferro, &BrewUndo::Command(one)).unwrap();
    assert_eq!(back.steps.len(), 26 - done - 1);
    assert_eq!(there(&ferro).len(), 26);
}

/// The others of a command of which only one package went back, as it was asked, are not to
/// come back later.
#[test]
fn what_one_package_came_back_without_is_not_kept_for_ever() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    for name in ["app", "other", "x"] {
        world.publish(name, "1.0", &[]);
    }
    let mut ferro = world.ferro();
    install(&mut ferro, &["app", "other"], Mode::Install).unwrap();
    command(&ferro);
    let names = ["app", "other"].map(str::to_owned);
    ferro.brew_uninstall(&names, false).unwrap();
    command(&ferro);
    undo(&mut ferro, &BrewUndo::Package("app".to_owned())).unwrap();
    let kept = |ferro: &Ferro| {
        ferro.brew_sweep(&ferro.brew_place().unwrap());
        ferro.brew_kept::<BrewFormula>("other", "1.0").is_some()
    };
    assert!(kept(&ferro));
    for _ in 0..10 {
        command(&ferro);
        install(&mut ferro, &["x"], Mode::Install).unwrap();
        ferro.brew_uninstall(&["x".to_owned()], false).unwrap();
    }
    assert!(!kept(&ferro));
}

/// Whether the last operation was a part of undoing a command.
fn before_is_whole(ferro: &Ferro) -> bool {
    let last = ferro.history(1).unwrap()[0].id;
    let before = ferro.db.before(last).unwrap().unwrap();
    before.contains("\"whole\":true")
}

/// The power goes when all is undone: before the history says it, or during the steps that
/// come after an installation.
#[test]
fn what_was_all_undone_is_said_and_nothing_older_goes() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("old", "1.0", &[]);
    world.publish("app", "1.0", &[]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    command(&ferro);
    install(&mut ferro, &["old"], Mode::Install).unwrap();
    drop(ferro);
    world.publish("app", "1.1", &[]);
    for late in [false, true] {
        let mut ferro = world.ferro();
        command(&ferro);
        install(&mut ferro, &[], Mode::Upgrade).unwrap();
        assert_eq!(there(&ferro), ["app 1.1", "old 1.0"]);
        let upgrade = ferro.history(1).unwrap()[0].id;
        command(&ferro);
        let prefix = ferro.brew_place().unwrap().prefix;
        if late {
            undo(&mut ferro, &BrewUndo::Last).unwrap();
            let task = ferro_brew::unfinished::Task {
                name: "app".to_owned(),
                version: "1.0".to_owned(),
                steps: Vec::new(),
                url: String::new(),
                sha256: String::new(),
            };
            drop(ferro_brew::unfinished::Unfinished::begin(&prefix, vec![task]).unwrap());
            assert!(ferro.brew_is_interrupted().unwrap());
        } else {
            let was = Before::of(&prefix, "app").undoing(true);
            ferro
                .brew_begin("brew-switch", ("app", "1.0"), &was)
                .unwrap();
            ferro_brew::pour::switch(&prefix, "app", "1.0").unwrap();
        }
        drop(ferro);

        // Only shown, then done as the command does it.
        let mut ferro = world.ferro();
        let shown = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
        assert!(shown.finished, "{late}: {shown:?}");
        assert_eq!(ferro.db.interrupted().unwrap().len(), usize::from(!late));
        ferro.brew_put_right().unwrap();
        command(&ferro);
        let back = undo(&mut ferro, &BrewUndo::Last).unwrap();
        assert!(back.finished && back.is_empty() && back.left.is_empty());
        assert!(ferro.db.interrupted().unwrap().is_empty(), "{late}");
        assert_eq!(back.undoes[0].id, upgrade);
        assert_eq!(back.further.unwrap().operation.package, "old");
        assert_eq!(there(&ferro), ["app 1.0", "old 1.0"], "{late}");
        let record = ferro.db.transaction(upgrade).unwrap().unwrap();
        assert!(record.reverted_by.is_some(), "{late}");
        if late {
            // The same FERRO goes on, and undoes something else.
            undo(&mut ferro, &BrewUndo::Package("old".to_owned())).unwrap();
            let next = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
            assert!(!next.finished && next.steps[0].name == "app", "{next:?}");
            break;
        }
        drop(ferro);
        // It is known now: the next one is about the command before.
        let ferro = world.ferro();
        let next = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
        assert_eq!(next.steps[0].name, "old", "{late}: {next:?}");
    }
}

#[test]
fn what_is_left_out_stays_with_what_needs_it() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    font(&mut world, "1.0", true);
    for (name, needs) in [("base", &[][..]), ("app", &["base"]), ("alone", &[])] {
        world.publish(name, "1.0", needs);
    }
    let options = in_fonts(&world);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app", "alone"], Mode::Install).unwrap();
    cask(&mut ferro, Mode::Install, &options).unwrap();
    let (_, _, taken) = ferro.snapshot_create(None).unwrap();
    let part = taken.homebrew.unwrap();
    command(&ferro);
    let names = ["app", "alone", "base"].map(str::to_owned);
    ferro.brew_uninstall(&names, false).unwrap();
    let font = ["font-test".to_owned()];
    ferro.cask_uninstall(&font, false, false, &options).unwrap();
    let back = ferro.brew_plan_restore(&part, false).unwrap();
    assert_eq!(back.steps.len(), 4);
    let out = |ferro: &Ferro, back: &BrewBack, names: &[&str]| {
        let names: Vec<String> = names.iter().map(|&name| name.to_owned()).collect();
        ferro.brew_leave_out(back, &names)
    };
    let error = out(&ferro, &back, &["other"]).unwrap_err().to_string();
    assert!(error.contains("`other` is not one of"), "{error}");
    let back = out(&ferro, &back, &["homebrew/base", "font-test"]).unwrap();
    let left: Vec<_> = back
        .left
        .iter()
        .map(|l| (l.name.as_str(), l.asked))
        .collect();
    assert_eq!(
        left,
        [("base", true), ("font-test", true), ("app", false)],
        "{back:?}"
    );
    let said = "it needs base, which is not here: base is left out, as asked";
    assert_eq!(back.left[2].why, said);
    ferro.brew_go_back(&back, &mut Silent).unwrap();
    assert_eq!(there(&ferro), ["alone 1.0"]);
    assert!(applications(&ferro).is_empty());

    // What the rollback left is still to undo, and nothing older goes with it.
    command(&ferro);
    let back = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
    let names: Vec<_> = back.steps.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["base", "app", "font-test"]);
    let back = out(&ferro, &back, &["app", "base", "font-test"]).unwrap();
    assert!(back.is_empty(), "{back:?}");
    let asked = back.left.iter().filter(|left| left.asked);
    assert_eq!(asked.count(), 3, "{back:?}");
    assert!(back.further.is_some());
}

/// The file that cannot be had is that of today's version too.
#[test]
fn a_file_that_cannot_be_had_is_asked_for_once() {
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
    let names = ["app", "base"].map(str::to_owned);
    ferro.brew_uninstall(&names, false).unwrap();
    ferro.cleanup(true, false).unwrap();
    let base = world.catalog.formulas.iter().find(|f| f.name == "base");
    let digest = &base.unwrap().bottle.as_ref().unwrap().sha256;
    world
        .server
        .refuse(&format!("/bottles/base/blobs/sha256:{digest}"), 404);
    let back = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
    let missing = match ferro.brew_go_back(&back, &mut Silent) {
        Err(Error::BrewNotHad {
            missing,
            gone: true,
        }) => missing,
        other => panic!("{other:?}"),
    };
    let back = ferro.brew_plan_without(&back, &missing).unwrap();
    assert!(back.is_empty(), "{back:?}");
    assert_eq!(back.left.len(), 2, "{back:?}");
}

#[test]
fn what_comes_back_beside_a_newer_one_is_said() {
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
    world.publish("base", "1.1", &[]);
    world.publish("app", "1.1", &["base"]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &[], Mode::Upgrade).unwrap();
    let back = ferro
        .brew_plan_rollback(&BrewUndo::Package("app".to_owned()))
        .unwrap();
    let said = "app 1.0 comes back with base 1.1 (it was 1.0): check that it still works";
    assert_eq!(back.warnings, [said]);
}
