//! Stopping on request, for the packages and the applications of Homebrew.

use super::*;
use crate::tests::stopping::{StopAt, once_asked};

fn there(ferro: &Ferro) -> Vec<String> {
    let all = ferro.brew_list().unwrap().into_iter();
    all.map(|p| p.keg.name).collect()
}

/// The path of the archive of a package on the server.
fn bottle(world: &World, name: &str) -> String {
    let mut formulas = world.catalog.formulas.iter();
    let bottle = formulas.find(|f| f.name == name).unwrap().bottle.clone();
    format!("/bottles/{name}/blobs/sha256:{}", bottle.unwrap().sha256)
}

#[test]
fn the_packages_in_place_stay_and_the_others_are_not_begun() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    let names = ["a", "b", "c", "d", "e"].map(str::to_owned);
    for name in &names {
        world.publish(name, "1.0", &[]);
    }
    let mut ferro = world.ferro();
    let plan = ferro.brew_plan(&names, Mode::Install).unwrap();
    let stop = Stop::default();
    ferro.set_stop(stop.clone());
    let mut progress = StopAt {
        stop,
        name: "b",
        steps: Vec::new(),
    };
    let stopped = ferro.brew_install(&plan, false, &mut progress);
    assert!(
        matches!(stopped, Err(Error::Stopped { done: 2, of: 5 })),
        "{stopped:?}"
    );
    assert_eq!(there(&ferro), ["a", "b"]);
    // They are whole, and followed from now on.
    assert!(ferro.brew_adopted().unwrap());
    let report = ferro.brew_verify(&names[..2], false, &mut Silent).unwrap();
    assert!(report.intact(), "{report:?}");
    let history = ferro.history(10).unwrap();
    let done = |r: &TransactionRecord| r.status == TransactionStatus::Committed;
    assert!(
        history.len() == 2 && history.iter().all(done),
        "{history:?}"
    );
    drop(ferro);

    // Nothing is to be put right, and the rest needs no download.
    let mut ferro = world.ferro();
    let place = ferro.brew_place().unwrap();
    assert!(!ferro_brew::pour::is_interrupted(&place.prefix));
    assert_eq!(
        install(&mut ferro, &["a", "b", "c", "d", "e"], Mode::Install).unwrap(),
        ["c", "d", "e"]
    );
    for name in &names {
        assert_eq!(world.server.hits(&bottle(&world, name)), 1);
    }
}

#[test]
fn a_download_is_stopped_before_anything_changes() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    let names = ["a", "b", "c"].map(str::to_owned);
    for name in &names {
        world.publish(name, "1.0", &[]);
    }
    let path = bottle(&world, "b");
    world.server.hold_after(&path, 100);
    let mut ferro = world.ferro();
    let plan = ferro.brew_plan(&names, Mode::Install).unwrap();
    let stop = Stop::default();
    ferro.set_stop(stop.clone());
    let stopped = std::thread::scope(|scope| {
        scope.spawn(|| once_asked(&world.server, &path, &stop));
        ferro.brew_install(&plan, false, &mut Silent)
    });
    assert!(
        matches!(stopped, Err(Error::Stopped { done: 0, of: 3 })),
        "{stopped:?}"
    );
    assert!(there(&ferro).is_empty() && ferro.history(10).unwrap().is_empty());
}

#[test]
fn applications_are_counted_after_the_packages_they_need() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("more", "1.0", &[]);
    font(&mut world, "1.0", true);
    let mut second = world.catalog.casks[0].clone();
    world.catalog.casks[0].depends_on.formulas = ["base", "more"].map(str::to_owned).into();
    second.token = "font-other".to_owned();
    second.artifacts =
        vec![serde_json::json!({ "font": ["fonts/Test.ttf", { "target": "Other.ttf" }] })];
    world.catalog.casks.push(second);
    let place = world.dir.path().join("fonts");
    let options = CaskOptions {
        places: vec![("fontdir".to_owned(), place.display().to_string())],
        ..CaskOptions::default()
    };
    let names = ["font-test", "font-other"].map(str::to_owned);
    let casks = |ferro: &Ferro| -> Vec<String> {
        let all = ferro.cask_list().unwrap().into_iter();
        all.map(|c| c.token).collect()
    };
    for (at, packages, fonts) in [
        ("base", &["base"][..], &[][..]),
        ("font-test", &["base", "more"], &["font-test"]),
    ] {
        let mut ferro = world.ferro();
        ferro.brew_uninstall(&["base".to_owned()], true).ok();
        let plan = ferro.cask_plan(&names, Mode::Install, &options).unwrap();
        let stop = Stop::default();
        ferro.set_stop(stop.clone());
        let mut progress = StopAt {
            stop,
            name: at,
            steps: Vec::new(),
        };
        let stopped = ferro.cask_install(&plan, &options, &mut progress);
        assert!(
            matches!(stopped, Err(Error::Stopped { done: n, of: 4 }) if n == packages.len() + fonts.len()),
            "{at}: {stopped:?}"
        );
        assert_eq!(there(&ferro), packages);
        assert_eq!(casks(&ferro), fonts);
    }
}

#[test]
fn an_application_that_is_gone_is_not_a_mere_stop() {
    use ferro_brew::caskroom::{Answer, Call, Runner};
    /// Ctrl+C while the program of the vendor runs, which ends with it.
    #[derive(Debug)]
    struct Ended(Stop);
    impl Runner for Ended {
        fn run(&self, call: &Call) -> std::io::Result<Answer> {
            // A Mac also reads and writes the mark of the file, before anything is removed.
            let installer = call.root && call.typed().contains("Test.ttf");
            if installer {
                self.0.ask();
            }
            Ok(Answer {
                success: !installer,
                ..Answer::default()
            })
        }
    }
    let mut world = World::new();
    let place = world.dir.path().join("fonts");
    let options = CaskOptions {
        places: vec![("fontdir".to_owned(), place.display().to_string())],
        administrator: true,
        vendor_programs: true,
        ..CaskOptions::default()
    };
    font(&mut world, "1.0", true);
    // What the administrator does is done last, and has no way back.
    let closed = world.dir.path().join("closed");
    for held in ["held", ".ferro-write-test"] {
        std::fs::create_dir_all(closed.join(held)).unwrap();
    }
    let removal = serde_json::json!({ "uninstall": [{ "delete": closed.join("held") }] });
    world.catalog.casks[0].artifacts.push(removal);
    let mut ferro = world.ferro();
    cask(&mut ferro, Mode::Install, &options).unwrap();
    drop(ferro);

    font(&mut world, "2.0", true);
    let installer = serde_json::json!({ "installer": [
        { "script": { "executable": "fonts/Test.ttf", "sudo": true } },
    ] });
    world.catalog.casks[0].artifacts.push(installer);
    let mut ferro = world.ferro();
    let stop = Stop::default();
    ferro.set_stop(stop.clone());
    ferro.set_runner(std::sync::Arc::new(Ended(stop.clone())));
    let error = cask(&mut ferro, Mode::Upgrade, &options).unwrap_err();
    assert!(stop.asked(), "{error:?}");
    let gone = "The files of the older version are gone already: install font-test again";
    assert!(error.to_string().ends_with(gone), "{error:?}");
}
