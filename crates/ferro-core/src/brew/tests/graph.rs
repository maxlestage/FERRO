//! The graph, and what an upgrade changes, with the packages of Homebrew.

use ferro_brew::api::Retired;

use super::*;
use crate::{Change, Effect, RetiredState};

fn with(mut formula: BrewFormula, compatibility: u32) -> BrewFormula {
    formula.compatibility = compatibility;
    formula
}

fn effect<'a>(change: &'a Change, user: &str) -> &'a Effect {
    let user = change.users.iter().find(|u| u.package == user);
    &user.unwrap().effect
}

#[test]
fn what_homebrew_retires_is_in_the_graph() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let all = || {
        vec![
            world.formula("old", "1", &[]),
            world.formula("tool", "1", &["old"]),
            world.formula("left", "1", &[]),
        ]
    };
    publish(&ferro, all(), &[]);
    install(&mut ferro, &["tool", "left"], Mode::Install).unwrap();
    assert!(ferro.graph(&[]).unwrap().summary().retired.is_empty());

    let mut formulas = all();
    formulas[0].deprecated = Some(Retired {
        date: "2020-01-01".into(),
        because: "is not maintained".into(),
        replacement: Some("new".into()),
    });
    formulas.pop();
    publish(&ferro, formulas, &[]);
    let graph = ferro.graph(&[]).unwrap();
    let retired = graph.summary().retired;
    let ids: Vec<&str> = retired.iter().map(|r| r.package.as_str()).collect();
    assert_eq!(ids, ["homebrew/left", "homebrew/old"]);
    assert_eq!(retired[1].needed_by, ["homebrew/tool"]);
    let state = |id: &str| graph.package(id).unwrap().retired.clone().unwrap().state;
    assert_eq!(state("homebrew/left"), RetiredState::Gone);
    assert_eq!(state("homebrew/old"), RetiredState::Deprecated);
    assert!(graph.catalog.is_some());

    // What nothing needs is what `autoremove` removes.
    ferro.brew_uninstall(&owned(&["tool"]), false).unwrap();
    let orphans = ferro.brew_orphans().unwrap();
    let orphans: Vec<String> = orphans
        .iter()
        .map(|p| format!("homebrew/{}", p.keg.name))
        .collect();
    assert_eq!(orphans, ["homebrew/old"]);
    assert_eq!(ferro.graph(&[]).unwrap().summary().unneeded, orphans);

    // Without Homebrew, nothing of it.
    ferro.set_config("homebrew.enabled", "false").unwrap();
    assert!(ferro.graph(&[]).unwrap().is_empty());
}

#[test]
fn an_upgrade_tells_what_homebrew_says_of_the_others() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish(
        &ferro,
        vec![
            with(world.formula("library", "1.0", &[]), 1),
            with(world.formula("same", "1.0", &["library"]), 1),
            with(world.formula("behind", "1.0", &["library"]), 1),
            with(world.formula("extra", "1.0", &[]), 1),
        ],
        &[],
    );
    install(&mut ferro, &["same", "behind"], Mode::Install).unwrap();
    let changed = |compatibility| {
        vec![
            with(world.formula("library", "2.0", &[]), compatibility),
            with(world.formula("same", "1.0", &["library"]), 1),
            with(world.formula("behind", "1.0_1", &["extra"]), 1),
            with(world.formula("extra", "1.0", &[]), 1),
        ]
    };
    publish(&ferro, changed(2), &[]);
    let impact = ferro.upgrade_impact(&[]).unwrap();
    let ids: Vec<&str> = impact.changes.iter().map(|c| c.package.as_str()).collect();
    assert_eq!(ids, ["homebrew/behind", "homebrew/library"]);
    let behind = &impact.changes[0];
    assert!(behind.revision && !behind.major);
    assert_eq!(behind.added[0].package, "homebrew/extra");
    assert!(!behind.added[0].installed);
    assert_eq!(behind.removed, ["homebrew/library"]);
    let library = &impact.changes[1];
    assert!(library.major);
    assert_eq!(*effect(library, "homebrew/same"), Effect::Current);
    let to = "1.0_1".to_owned();
    assert_eq!(*effect(library, "homebrew/behind"), Effect::Upgraded { to });

    // A program Homebrew has built again since, which stays because it is pinned.
    ferro.brew_pin("behind", true).unwrap();
    for (compatibility, expected) in [
        (1, Effect::Compatible),
        (2, Effect::Incompatible),
        (0, Effect::Unsaid),
    ] {
        publish(&ferro, changed(compatibility), &[]);
        let impact = ferro.brew_upgrade_impact(&owned(&["library"])).unwrap();
        let library = impact.changes.iter();
        let library = library.clone().find(|c| c.package == "homebrew/library");
        assert_eq!(*effect(library.unwrap(), "homebrew/behind"), expected);
    }
}

#[test]
fn without_a_catalog_nothing_is_said_of_what_is_newer() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish(&ferro, vec![world.formula("a", "1", &[])], &[]);
    install(&mut ferro, &["a"], Mode::Install).unwrap();
    let tag = ferro.brew_tag().unwrap();
    fs::remove_file(ferro.brew_store(&tag).index_file()).unwrap();
    let graph = ferro.graph(&[]).unwrap();
    assert!(graph.catalog.is_none() && graph.summary().retired.is_empty());
    let impact = ferro.upgrade_impact(&[]).unwrap();
    assert!(impact.changes.is_empty());
    assert!(impact.notes[0].contains("ferro update homebrew"));
}
