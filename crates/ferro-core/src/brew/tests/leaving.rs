//! What is on its way out, among the packages and the applications of Homebrew.

use ferro_brew::api::Retired;
use ferro_brew::cask::CaskEntry;
use rusqlite::Connection;
use serde_json::json;

use super::graph::{font, publish_all};
use super::*;
use crate::{CaskOptions, Kind, Leaving, RetiredState};
use std::os::unix::fs::symlink;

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

    // Asked for by its name, it is up to date; the other one is not said to be disabled.
    let plan = ferro.brew_plan(&owned(&["aging"]), Mode::Upgrade).unwrap();
    assert_eq!((plan.already.len(), plan.over.len()), (1, 0));
    assert!(plan.warnings.is_empty(), "{:?}", plan.warnings);
    let plan = ferro.brew_plan(&owned(&["over"]), Mode::Upgrade).unwrap();
    assert_eq!((plan.already.len(), plan.over.len()), (1, 1));
    assert_eq!(
        plan.warnings,
        [
            "over stays as it is: it comes from someone/tap, which only Homebrew can install \
             from. The over of Homebrew's own catalog is another package"
        ]
    );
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

/// The receipt of an application of Homebrew, older than the catalogs of these tests.
fn old_receipt() -> Option<serde_json::Value> {
    Some(json!({ "source": { "tap": "homebrew/cask" }, "time": 1_000 }))
}

#[test]
fn what_ferro_could_not_read_is_not_said_to_be_gone() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    let catalog = Catalog {
        generated_at: 2_000,
        unread: ["strange".to_owned()].into(),
        unread_casks: ["font-strange".to_owned()].into(),
        renames: [("odd".to_owned(), "strange".to_owned())].into(),
        migrations: [("away".to_owned(), "homebrew/cask/font-strange".to_owned())].into(),
        ..Catalog::default()
    };
    publish_all(&ferro, catalog);
    for name in ["strange", "odd", "vanished", "away"] {
        world.keg(name, "1", &[], json!({ "time": 1_000 }));
    }
    world.room("font-strange", "1", old_receipt());
    world.room("font-vanished", "1", old_receipt());
    let found = ferro.on_their_way_out().unwrap();
    let said: Vec<_> = found
        .iter()
        .map(|l| format!("{} {}", l.called, l.retired))
        .collect();
    let gone = "no longer published: it is not in Homebrew's catalog any more";
    let away = "no longer published: it is an application for Homebrew now; \
                homebrew/cask/font-strange replaces it";
    assert_eq!(
        said,
        [
            format!("away {away}"),
            format!("font-vanished {gone}"),
            format!("vanished {gone}")
        ]
    );
}

#[test]
fn what_became_something_that_is_gone_too_is_only_gone() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    let catalog = Catalog {
        generated_at: 2_000,
        formulas: vec![world.formula("tool", "1", &[])],
        casks: vec![font("font-new", "1", &[], &[])],
        migrations: [
            pair("lost", "homebrew/cask"),
            pair("changed", "homebrew/cask/font-new"),
        ]
        .into(),
        cask_migrations: [
            pair("font-lost", "homebrew/core/nothing"),
            pair("font-tool", "homebrew/core/tool"),
        ]
        .into(),
        ..Catalog::default()
    };
    publish_all(&ferro, catalog);
    for name in ["lost", "changed"] {
        world.keg(name, "1", &[], json!({ "time": 1_000 }));
    }
    for token in ["font-lost", "font-tool"] {
        world.room(token, "1", old_receipt());
    }
    let found = ferro.on_their_way_out().unwrap();
    let said: Vec<_> = found
        .iter()
        .map(|l| format!("{} {}", l.called, l.retired.tail()))
        .collect();
    assert_eq!(
        said,
        [
            "changed it is an application for Homebrew now; homebrew/cask/font-new replaces it",
            "font-lost it is not in Homebrew's catalog any more",
            "font-tool it is a package for Homebrew now; homebrew/tool replaces it",
            "lost it is not in Homebrew's catalog any more",
        ]
    );
    let lost = found.iter().filter(|l| l.name.ends_with("lost"));
    for package in lost {
        assert_eq!(package.retired.replacement, None);
        assert_eq!(package.retired.replacement_state, None);
    }
}

#[test]
fn a_name_given_since_the_catalog_is_not_said_to_be_gone() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    let catalog = Catalog {
        generated_at: 2_000,
        formulas: vec![
            world.formula("before", "1", &[]),
            BrewFormula {
                deprecated: since("2026-01-05", None),
                ..world.formula("aging", "1", &[])
            },
        ],
        casks: vec![font("font-before", "1", &[], &[])],
        aliases: [("tool".to_owned(), "before".to_owned())].into(),
        ..Catalog::default()
    };
    publish_all(&ferro, catalog);
    // As Homebrew leaves them: the receipt keeps its date, and a link its former name.
    let cellar = world.prefix().join("Cellar");
    for (former, name) in [
        ("before", "after"),
        ("aging", "aged"),
        ("never", "vanished"),
        // Its former name is now an alias of another package.
        ("tool", "tool@1"),
    ] {
        world.keg(name, "1", &[], json!({ "time": 1_000 }));
        symlink(name, cellar.join(former)).unwrap();
    }
    // It had another name before, which the catalog does not have any more.
    symlink("after", cellar.join("ancient")).unwrap();
    let caskroom = world.prefix().join("Caskroom");
    for (former, name) in [
        ("font-before", "font-after"),
        ("font-never", "font-vanished"),
    ] {
        world.room(name, "1", old_receipt());
        symlink(name, caskroom.join(former)).unwrap();
    }
    // What the catalog says of the former name is true of it, and an unknown one proves
    // nothing.
    let expected = [
        ("aged", RetiredState::Deprecated),
        ("font-vanished", RetiredState::Gone),
        ("tool@1", RetiredState::Gone),
        ("vanished", RetiredState::Gone),
    ];
    let expected = expected.map(|(name, state)| (name.to_owned(), state, Vec::new()));
    assert_eq!(told(&ferro), expected);
}

#[test]
fn a_damaged_catalog_costs_only_what_cannot_be_read() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    let over = |name: &str| BrewFormula {
        disabled: since("2026-01-05", None),
        ..world.formula(name, "1", &[])
    };
    publish(&ferro, vec![over("over"), over("torn")], &[]);
    for name in ["over", "torn"] {
        world.keg(name, "1", &[], json!({}));
    }
    world.keg("tool", "1", &[("over", true)], json!({ "source": {} }));
    let needed = vec!["tool".to_owned()];
    let expected = |called: &str, by: Vec<String>| (called.to_owned(), RetiredState::Disabled, by);
    let whole = [
        expected("over", needed.clone()),
        expected("torn", Vec::new()),
    ];
    assert_eq!(told(&ferro), whole);
    let tag = ferro.brew_tag().unwrap();
    let db = Connection::open(ferro.brew_store(&tag).index_file()).unwrap();
    db.execute_batch("UPDATE formula SET data = '{' WHERE name = 'torn'")
        .unwrap();
    assert_eq!(told(&ferro)[0].0, "over", "{:?}", told(&ferro));
    // The list of all the names cannot be read either: who needs it is not told.
    db.execute_batch("INSERT INTO formula VALUES (x'ff', '1', '', 0, NULL, '{}')")
        .unwrap();
    assert_eq!(told(&ferro), [expected("homebrew/over", Vec::new())]);
}

#[test]
fn a_disabled_package_stays_under_its_former_name_too() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    let over = BrewFormula {
        disabled: since("2026-01-05", None),
        ..world.formula("now", "1", &[])
    };
    publish(&ferro, vec![over], &[("before", "now")]);
    world.keg("before", "1", &[], json!({}));
    let plan = ferro.brew_plan(&owned(&["before"]), Mode::Upgrade).unwrap();
    assert_eq!(plan.over, ["now"]);
    let expected = "now stays as it is: disabled by Homebrew: is no longer maintained";
    assert!(plan.warnings.contains(&expected.to_owned()), "{plan:?}");
}

#[test]
fn a_disabled_application_that_is_named_stays_as_it_is() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    let over = |token: &str| CaskEntry {
        disabled: since("2026-01-05", Some("font-good")),
        ..font(token, "1", &[], &[])
    };
    let catalog = Catalog {
        casks: vec![
            over("font-over"),
            over("font-private"),
            font("font-good", "1", &[], &[]),
        ],
        ..Catalog::default()
    };
    publish_all(&ferro, catalog);
    let elsewhere = json!({ "source": { "tap": "someone/tap" }, "time": 1_000 });
    world.room("font-over", "1", old_receipt());
    world.room("font-good", "1", old_receipt());
    world.room("font-private", "1", Some(elsewhere));
    let plan = |mode: Mode| {
        let names = owned(&["font-over", "font-good", "font-private"]);
        ferro
            .cask_plan(&names, mode, &CaskOptions::default())
            .unwrap()
    };
    let upgrade = plan(Mode::Upgrade);
    assert!(upgrade.steps.is_empty());
    assert_eq!(
        (upgrade.already.len(), upgrade.over.as_slice()),
        (3, &["font-private".to_owned(), "font-over".to_owned()][..])
    );
    assert_eq!(
        upgrade.warnings,
        [
            "font-private stays as it is: it comes from someone/tap, which only Homebrew \
             can install from. The font-private of Homebrew's own catalog is another package",
            "font-over stays as it is: disabled by Homebrew: is no longer maintained; replaced by \
          `font-good`"
        ]
    );
    // To have it is no question of upgrading it, and that of Homebrew can be meant.
    let install = plan(Mode::Install);
    assert!(install.over.is_empty());
    let first = ": to have it, `ferro uninstall someone/tap/font-private` first";
    assert_eq!(
        install.warnings,
        [format!("{}{first}", upgrade.warnings[0])]
    );
}
