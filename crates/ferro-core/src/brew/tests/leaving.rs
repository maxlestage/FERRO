//! What is on its way out, among the packages and the applications of Homebrew.

use ferro_brew::api::Retired;
use ferro_brew::cask::CaskEntry;
use serde_json::json;

use super::graph::{font, publish_all};
use super::*;
use crate::{CaskOptions, Kind, Leaving, RetiredState};

const OLD: &str = "is no longer maintained";

fn since(day: &str, other: Option<&str>) -> Option<Retired> {
    Some(Retired {
        date: day.into(),
        because: OLD.into(),
        replacement: other.map(Into::into),
    })
}

/// Those found, as a list tells them, with those that need them.
fn told(ferro: &Ferro) -> Vec<(String, RetiredState, Vec<String>)> {
    let found = ferro.on_their_way_out().unwrap().into_iter();
    found
        .map(|l| (l.called, l.retired.state, l.needed_by))
        .collect()
}

#[test]
fn an_installation_says_until_when_and_what_replaces_it() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    let sold = CaskEntry {
        deprecated: since("2026-01-05", Some("aging")),
        ..font("font-sold", "1", &[], &[])
    };
    let catalog = Catalog {
        formulas: vec![BrewFormula {
            deprecated: since("2026-01-05", Some("font-good")),
            disabled: since("2999-01-05", None),
            ..world.formula("aging", "1", &[])
        }],
        casks: vec![font("font-good", "1", &[], &[]), sold],
        ..Catalog::default()
    };
    publish_all(&ferro, catalog);
    let plan = ferro.brew_plan(&owned(&["aging"]), Mode::Install).unwrap();
    assert_eq!(plan.steps.len(), 1);
    assert_eq!(
        plan.warnings,
        [
            "aging is on its way out of Homebrew: it is no longer maintained; it will no longer \
          install from 2999-01-05; homebrew/cask/font-good replaces it"
        ]
    );
    let options = CaskOptions::default();
    let plan = ferro
        .cask_plan(&owned(&["font-sold"]), Mode::Install, &options)
        .unwrap();
    assert_eq!(
        plan.warnings,
        [
            "font-sold is on its way out of Homebrew: it is no longer maintained; homebrew/aging \
          replaces it, but is deprecated too"
        ]
    );
}

#[test]
fn an_installed_package_is_told_with_what_needs_it() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let formulas = vec![
        BrewFormula {
            deprecated: since("2026-01-05", None),
            ..world.formula("aging", "1", &[])
        },
        BrewFormula {
            disabled: since("2026-01-05", None),
            ..world.formula("twin", "1", &[])
        },
        world.formula("tool", "1", &["aging"]),
        world.formula("top", "1", &["tool"]),
    ];
    let casks = vec![CaskEntry {
        disabled: since("2026-01-05", None),
        ..font("twin", "1", &[], &[])
    }];
    let catalog = || Catalog {
        generated_at: 2_000,
        formulas: formulas.clone(),
        casks: casks.clone(),
        renames: [("former".to_owned(), "aging".to_owned())].into(),
        ..Catalog::default()
    };
    publish_all(&ferro, catalog());
    // Nothing is installed yet, not even a prefix.
    assert!(told(&ferro).is_empty());
    let before = json!({ "time": 1_000 });
    world.keg("aging", "1", &[], json!({ "installed_on_request": false }));
    world.keg("tool", "1", &[("aging", true)], json!({}));
    // Indirectly: it is not said.
    world.keg("top", "1", &[("tool", true), ("aging", false)], json!({}));
    world.keg("twin", "1", &[], json!({}));
    world.keg("vanished", "1", &[], before.clone());
    let receipt = json!({ "source": { "tap": "homebrew/cask" }, "time": 1_000 });
    world.room("twin", "1", Some(receipt.clone()));
    world.room("font-vanished", "1", Some(receipt));
    ferro.brew_pin("twin", true).unwrap();

    let found = told(&ferro);
    let none = Vec::new;
    let expected = [
        ("aging", RetiredState::Deprecated, vec!["tool".to_owned()]),
        ("font-vanished", RetiredState::Gone, none()),
        ("homebrew/twin", RetiredState::Disabled, none()),
        ("homebrew/cask/twin", RetiredState::Disabled, none()),
        ("vanished", RetiredState::Gone, none()),
    ];
    assert_eq!(
        found,
        expected.map(|(name, state, users)| (name.to_owned(), state, users))
    );
    let all: Vec<Leaving> = ferro.on_their_way_out().unwrap();
    let pinned = all.iter().filter(|l| l.pinned).map(|l| l.kind);
    assert_eq!(pinned.collect::<Vec<_>>(), [Kind::Package]);
    assert_eq!(
        ferro.over().unwrap(),
        [
            "font-vanished",
            "homebrew/twin",
            "homebrew/cask/twin",
            "vanished"
        ]
    );

    // Installed after the catalog was made: it may be too new for it.
    fs::remove_dir_all(world.prefix().join("Cellar/vanished")).unwrap();
    world.keg("vanished", "1", &[], json!({ "time": 2_001 }));
    world.keg("former", "1", &[], json!({ "time": 2_001 }));
    let names: Vec<String> = told(&ferro).into_iter().map(|(name, ..)| name).collect();
    assert!(!names.contains(&"vanished".to_owned()), "{names:?}");
    // What the catalog knows is told whatever the day, by a former name too.
    assert!(names.contains(&"former".to_owned()), "{names:?}");
}

#[test]
fn a_package_of_the_same_name_from_elsewhere_is_another_one() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    let catalog = Catalog {
        generated_at: 2_000,
        formulas: vec![
            BrewFormula {
                disabled: since("2026-01-05", None),
                ..world.formula("over", "1", &[])
            },
            BrewFormula {
                deprecated: since("2026-01-05", None),
                ..world.formula("aging", "1", &[])
            },
        ],
        ..Catalog::default()
    };
    publish_all(&ferro, catalog);
    let elsewhere = json!({ "source": { "tap": "someone/tap" }, "time": 1_000 });
    world.keg("over", "1", &[], elsewhere.clone());
    world.keg("vanished", "1", &[], elsewhere.clone());
    world.room("font-private", "1", Some(elsewhere));
    // Nothing says where these come from: the catalog tells of the one it has only.
    world.keg("aging", "1", &[], json!({ "source": {}, "time": 1_000 }));
    world.keg("unknown", "1", &[], json!({ "source": {}, "time": 1_000 }));
    let expected = [("aging".to_owned(), RetiredState::Deprecated, Vec::new())];
    assert_eq!(told(&ferro), expected);
    assert!(ferro.over().unwrap().is_empty());

    // Asked for by its name, it is up to date, not disabled.
    let plan = ferro.brew_plan(&owned(&["aging"]), Mode::Upgrade).unwrap();
    assert_eq!((plan.already.len(), plan.over.len()), (1, 0));
    assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
    let plan = ferro.brew_plan(&owned(&["over"]), Mode::Upgrade).unwrap();
    assert_eq!((plan.already.len(), plan.over.len()), (1, 0));
    assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
}

#[test]
fn an_old_catalog_is_read_as_it_is() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let api = world.server.url("");
    ferro.set_config("homebrew.api", &api).unwrap();
    let over = BrewFormula {
        disabled: since("2026-01-05", None),
        ..world.formula("over", "1", &[])
    };
    publish(&ferro, vec![over], &[]);
    world.keg("over", "1", &[], json!({}));
    let tag = ferro.brew_tag().unwrap();
    let record = ferro.brew_store(&tag).index_file().with_extension("etag");
    let record = fs::File::options().write(true).open(record).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(9 * 24 * 3600);
    record.set_modified(old).unwrap();
    assert_eq!(told(&ferro).len(), 1);
    assert_eq!(ferro.over().unwrap(), ["over"]);
    assert!(ferro.check_leaving().is_some());
    assert_eq!(world.server.asked(), Vec::<String>::new());
}

#[test]
fn a_disabled_package_that_is_named_stays_as_it_is() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let package = world.formula("over", "1", &[]);
    publish(&ferro, vec![package.clone()], &[]);
    install(&mut ferro, &["over"], Mode::Install).unwrap();
    let over = BrewFormula {
        disabled: since("2026-01-05", Some("other")),
        ..package
    };
    publish(&ferro, vec![over, world.formula("other", "1", &[])], &[]);
    let plan = ferro.brew_plan(&owned(&["over"]), Mode::Upgrade).unwrap();
    assert!(plan.steps.is_empty());
    assert_eq!(plan.over, ["over"]);
    assert_eq!(
        plan.warnings,
        ["over stays as it is: disabled by Homebrew: is no longer maintained; replaced by `other`"]
    );
    assert_eq!(listed(&ferro), ["over"]);
    assert_eq!(ferro.over().unwrap(), ["over"]);
}
