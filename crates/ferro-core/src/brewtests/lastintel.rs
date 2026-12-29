//! What Homebrew last compiled for Intel Macs: only for who asks, each time.

use super::*;
use crate::{LastIntel, Policy};

/// The day of the last catalog, and one of today.
const LAST: i64 = 1_787_864_664;
const TODAY: i64 = 1_797_000_000;

impl World {
    /// Homebrew goes on with this package, and compiles it no more for this machine.
    fn drops(&mut self, name: &str, version: &str) {
        let formula = self.catalog.formulas.iter_mut().find(|f| f.name == name);
        let formula = formula.unwrap();
        formula.bottle = None;
        version.clone_into(&mut formula.version);
    }

    /// Opened on an Intel Mac: the catalog as it is now is the last one for these Macs, and
    /// what `since` does is what came after.
    fn intel(&mut self, since: impl FnOnce(&mut World)) -> Ferro {
        let mut last = self.catalog.clone();
        last.generated_at = LAST;
        last.homebrew_version = "6.0.20".to_owned();
        for formula in &mut last.formulas {
            formula.last = Some("2026-08-27".to_owned());
        }
        since(self);
        self.catalog.generated_at = TODAY;
        let ferro = self.ferro();
        let tag = ferro.brew_tag().unwrap();
        Index::write(&ferro.brew_store(&tag).last_file(), &last, &tag).unwrap();
        ferro
    }
}

/// `app` needs `base` and `data`; only `data` still is compiled.
fn world() -> World {
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("data", "1.0", &[]);
    world.publish("app", "1.0", &["base", "data"]);
    world
}

fn since(world: &mut World) {
    world.drops("base", "2.0");
    world.drops("app", "2.0");
    world.publish("data", "2.0", &[]);
}

fn there(ferro: &Ferro) -> Vec<String> {
    let all = ferro.brew_list().unwrap().into_iter();
    all.map(|p| format!("{} {}", p.keg.name, p.keg.version))
        .collect()
}

fn install_last(ferro: &mut Ferro, names: &[&str], mode: Mode) -> Result<Vec<String>, Error> {
    let names: Vec<String> = names.iter().map(|&n| n.to_owned()).collect();
    let plan = ferro.brew_plan_last(&names, mode)?;
    let done = ferro.brew_install(&plan, false, &mut Silent)?;
    Ok(done.into_iter().map(|d| d.name).collect())
}

fn refusal<T: std::fmt::Debug>(result: Result<T, Error>) -> String {
    result.unwrap_err().to_string()
}

#[test]
fn nothing_of_the_last_catalog_comes_without_being_asked_for() {
    if !ready() {
        return;
    }
    let mut world = world();
    let mut ferro = world.intel(since);
    let error = refusal(install(&mut ferro, &["app"], Mode::Install));
    let hint = "The last one it compiled for Intel Macs, 1.0 of 2026-08-27, is still there: neither it \
                nor the other package it needs gets corrections any more. To have it all the \
                same: `ferro brew install --last-intel app`";
    assert!(error.ends_with(hint), "{error}");
    let error = refusal(install(&mut ferro, &["base"], Mode::Install));
    assert!(
        error.contains("it gets no corrections any more. To have it"),
        "{error}"
    );
    let error = refusal(install(&mut ferro, &["app", "base", "data"], Mode::Install));
    let both = "ones it compiled for Intel Macs, base 1.0, app 1.0 of 2026-08-27, are still there: \
                they get no corrections any more. To have them all the same: `ferro brew install \
                --last-intel app base data`";
    assert!(error.contains(both), "{error}");
    // Nor as what a package of FERRO needs.
    let index = ferro.brew_index().unwrap();
    let needed = ferro.brew_plan_for(&index, &["app".to_owned()], Mode::Install, true);
    assert!(refusal(needed).contains("cannot be installed"));
    assert!(there(&ferro).is_empty());

    // What still is compiled is what it was, and there is nothing to accept.
    let plan = ferro
        .brew_plan_last(&["data".to_owned()], Mode::Install)
        .unwrap();
    assert!(crate::lasts(&plan).is_empty());
    assert_eq!(plan.steps[0].formula.version, "2.0");
}

#[test]
fn who_asks_has_all_of_that_day_but_what_still_is_compiled() {
    if !ready() {
        return;
    }
    let mut world = world();
    let mut ferro = world.intel(since);
    let names = install_last(&mut ferro, &["app"], Mode::Install).unwrap();
    assert_eq!(names, ["base", "data", "app"]);
    assert_eq!(there(&ferro), ["app 1.0", "base 1.0", "data 2.0"]);
    assert!(run(&world.root(), "app").starts_with("app 1.0 "));
    // As Homebrew writes it, with the version that had these.
    let receipt = |name: &str| ferro.brew_installed(name).unwrap().unwrap().receipt;
    let written = |name: &str| receipt(name).as_value()["homebrew_version"].clone();
    assert!(written("app").as_str().unwrap().starts_with("6.0.20"));
    assert!(written("data").as_str().unwrap().starts_with("7.0.0"));
    let needs = receipt("app").needs();
    let needs: Vec<_> = needs.iter().map(|n| (&*n.name, &*n.version)).collect();
    assert_eq!(needs, [("base", "1.0"), ("data", "2.0")]);

    // They are not up to date, and nothing upgrades them.
    let outdated = ferro.brew_outdated().unwrap();
    let outdated: Vec<_> = outdated.iter().map(|o| (&*o.name, o.last_intel)).collect();
    assert_eq!(outdated, [("app", true), ("base", true)]);
    let last = |name: &str| LastIntel {
        name: name.to_owned(),
        version: "1.0".to_owned(),
        day: "2026-08-27".to_owned(),
    };
    assert_eq!(ferro.brew_lasts().unwrap(), [last("app"), last("base")]);
    let plan = ferro.brew_plan(&[], Mode::Upgrade).unwrap();
    assert!(
        plan.steps.is_empty() && plan.warnings.len() == 2,
        "{plan:?}"
    );
    let info = ferro.brew_info("app").unwrap();
    let day = Some(("1.0".to_owned(), "2026-08-27".to_owned()));
    assert_eq!(
        (info.formula.version.as_str(), info.last_intel),
        ("2.0", day)
    );

    // Each time: to install it again too, with its archive or without a catalog.
    let error = refusal(install(&mut ferro, &["app"], Mode::Reinstall));
    assert!(
        error.contains("`ferro brew reinstall --last-intel app`"),
        "{error}"
    );
    let names = install_last(&mut ferro, &["app"], Mode::Reinstall).unwrap();
    assert_eq!(names, ["app"]);
    let tag = ferro.brew_tag().unwrap();
    std::fs::remove_file(ferro.brew_store(&tag).index_file()).unwrap();
    ferro
        .set_config("homebrew.api", "http://127.0.0.1:9/none")
        .unwrap();
    ferro.set_config("download.retries", "0").unwrap();
    assert!(install(&mut ferro, &["app"], Mode::Reinstall).is_err());
}

#[test]
fn one_that_was_removed_comes_back_by_a_rollback_which_says_what_it_is() {
    if !ready() {
        return;
    }
    let mut world = world();
    let mut ferro = world.intel(since);
    install_last(&mut ferro, &["app"], Mode::Install).unwrap();
    let taken = ferro.snapshot_take().unwrap().homebrew.unwrap();
    let state = ferro.brew_installed("app").unwrap().unwrap();
    ferro.db.end_batch();
    ferro.db.start_batch();
    ferro.brew_uninstall(&["app".to_owned()], false).unwrap();
    ferro.db.end_batch();
    ferro.db.start_batch();
    let back = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
    let said = "app 1.0 is the last one Homebrew compiled for Intel Macs: it gets no \
                corrections any more";
    assert!(back.warnings.iter().any(|w| w == said), "{back:?}");
    ferro.brew_go_back(&back, &mut Silent).unwrap();
    let here = ferro.brew_installed("app").unwrap().unwrap();
    assert_eq!(here.receipt.needs(), state.receipt.needs());
    drop(ferro);

    // On a machine that never had it, no list of packages brings it.
    let mut other = self::world();
    let ferro = other.intel(since);
    let back = ferro.brew_plan_restore(&taken, true).unwrap();
    let left: Vec<_> = back.left.iter().map(|l| (&*l.name, &*l.why)).collect();
    let why = "nothing is kept of 1.0, and Homebrew has 2.0 now";
    assert!(
        left.contains(&("app", why)) && left.contains(&("base", why)),
        "{left:?}"
    );
}

#[test]
fn a_policy_can_forbid_them() {
    if !ready() {
        return;
    }
    let mut world = world();
    let mut ferro = world.intel(since);
    let policy = |text: &str| Policy::parse(text, "test").unwrap();
    let names = ["app".to_owned()];
    ferro
        .policy_apply(&policy("[versions]\nallow_last_intel = false"))
        .unwrap();
    let error = refusal(ferro.brew_plan_last(&names, Mode::Install));
    assert!(
        error.contains("does not allow what Homebrew last compiled for Intel Macs"),
        "{error}"
    );
    // It would be of no use to say how to ask for it.
    let error = refusal(ferro.brew_plan(&names, Mode::Install));
    assert!(!error.contains("--last-intel"), "{error}");
    ferro
        .policy_apply(&policy("[security]\nrequire_signed_registry = true"))
        .unwrap();
    let error = refusal(ferro.brew_plan_last(&names, Mode::Install));
    assert!(
        error.contains("did not sign the last catalog for Intel Macs"),
        "{error}"
    );
    ferro
        .brew_plan(&["data".to_owned()], Mode::Install)
        .unwrap();
    // Each may have one: it is known once they are downloaded, and before anything changes.
    ferro
        .policy_apply(&policy("[security]\nrequire_attestation = true"))
        .unwrap();
    for refused in [
        refusal(install_last(&mut ferro, &["app"], Mode::Install)),
        refusal(install(&mut ferro, &["data"], Mode::Install)),
    ] {
        assert!(refused.contains("no build attestation"), "{refused}");
        assert!(refused.contains("the policy"), "{refused}");
    }
    assert!(there(&ferro).is_empty());

    // What is installed breaks the first one, whoever installed it.
    ferro.policy_clear().unwrap();
    install_last(&mut ferro, &["app"], Mode::Install).unwrap();
    let strict = policy("[versions]\nallow_last_intel = false");
    let check = ferro.policy_check(Some(&strict)).unwrap();
    let names: Vec<_> = check
        .violations
        .iter()
        .map(|v| v.package.as_str())
        .collect();
    assert_eq!(names, ["app", "base"]);
}

#[test]
fn a_file_that_is_not_the_one_of_that_day_is_refused_in_true_words() {
    if !ready() {
        return;
    }
    let mut world = world();
    let digest = world.catalog.formulas[0].bottle.clone().unwrap().sha256;
    world
        .server
        .serve(&format!("/bottles/base/blobs/sha256:{digest}"), "other");
    let mut ferro = world.intel(since);
    let error = refusal(install_last(&mut ferro, &["base"], Mode::Install));
    assert!(
        error.contains(&format!("the formula Homebrew had of it said {digest}")),
        "{error}"
    );
    assert!(there(&ferro).is_empty());
}

#[test]
fn what_ferro_has_itself_is_what_is_proposed() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("ripgrep", "1.0", &[]);
    world.publish("app", "1.0", &[]);
    let ferro = world.intel(|world| {
        world.drops("ripgrep", "2.0");
        world.drops("app", "2.0");
    });
    let names = ["ripgrep".to_owned()];
    let error = refusal(ferro.brew_plan(&names, Mode::Install));
    assert!(
        error.contains("`ferro install official/ripgrep`"),
        "{error}"
    );
    assert!(!error.contains("--last-intel"), "{error}");
    // That it has this one says nothing of the other.
    for names in [["ripgrep", "app"], ["app", "ripgrep"]] {
        let names = names.map(str::to_owned);
        let error = refusal(ferro.brew_plan(&names, Mode::Install));
        assert!(
            error.contains("`ferro install official/ripgrep`. The last one")
                && error.ends_with("`ferro brew install --last-intel app`"),
            "{error}"
        );
    }
    let plan = ferro.brew_plan_last(&names, Mode::Install).unwrap();
    assert!(
        plan.warnings[0].contains("`ferro install official/ripgrep`"),
        "{plan:?}"
    );
}

#[test]
fn one_that_homebrew_no_longer_has_is_the_last_one_too() {
    if !ready() {
        return;
    }
    let mut world = world();
    world.publish("other", "1.0", &[]);
    let mut ferro = world.intel(|world| world.catalog.formulas.retain(|f| f.name == "other"));
    let error = refusal(install(&mut ferro, &["app"], Mode::Install));
    assert!(error.contains("app cannot be installed: Homebrew no longer has it. The last one"));
    assert!(
        error.contains("nor the 2 other packages needed get corrections"),
        "{error}"
    );
    assert_eq!(ferro.brew_takes("app").unwrap().as_deref(), Some("app"));
    assert_eq!(ferro.brew_takes("nothing").unwrap(), None);
    let info = ferro.brew_info("app").unwrap();
    assert_eq!(
        (info.formula.version.as_str(), info.closure.len()),
        ("1.0", 2)
    );
    install_last(&mut ferro, &["app"], Mode::Install).unwrap();
    assert_eq!(ferro.brew_lasts().unwrap().len(), 3);
    let error = refusal(ferro.brew_plan_last(&["nothing".to_owned()], Mode::Install));
    assert!(error.contains("does not have `nothing`"), "{error}");
    // It is put back as any other is installed: for who asks.
    let error = refusal(install(&mut ferro, &["app"], Mode::Reinstall));
    assert!(
        error.contains("Homebrew no longer has it. The last one")
            && error.ends_with("`ferro brew reinstall --last-intel app`"),
        "{error}"
    );
    install_last(&mut ferro, &["app"], Mode::Reinstall).unwrap();
}

/// Who never asked for one has what there was before FERRO knew them, but for what is said.
#[test]
fn nothing_changes_for_who_never_asked_for_one() {
    if !ready() {
        return;
    }
    // Installed from the catalog of a day before, then followed with that of today.
    let lived = |known: bool| {
        let mut world = world();
        world.publish("same", "1.0", &[]);
        world.catalog.generated_at = LAST - 86_400;
        install(&mut world.ferro(), &["app", "same"], Mode::Install).unwrap();
        // Another program put this one there, of which nothing is kept.
        let bare = world.root().join("homebrew/entries/formula/same");
        std::fs::remove_dir_all(bare).unwrap();
        let mut ferro = world.intel(|world| {
            since(world);
            world.drops("same", "1.0");
            let same = world.catalog.formulas.iter_mut().find(|f| f.name == "same");
            same.unwrap().caveats = Some("corrected since".to_owned());
        });
        let tag = ferro.brew_tag().unwrap();
        if !known {
            let last = ferro.brew_store(&tag).last_file();
            std::fs::remove_file(&last).unwrap();
            // The program for Intel Macs has its own, and would make it again.
            if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
                Index::write(&last, &Catalog::default(), &tag).unwrap();
            }
        }
        let mut told = Vec::new();
        let index = ferro.brew_index().unwrap();
        let last = index.last().map(|last| last.len().unwrap());
        assert_eq!(last.unwrap_or_default() > 0, known);
        for package in ferro.brew_list().unwrap() {
            let described = ferro.brew_described(Some(&index), &package.keg).unwrap();
            let (mut formula, day) = described.unwrap();
            if package.keg.name == "same" {
                assert_eq!(formula.bottle.is_some(), known);
                formula.bottle = None;
            } else {
                assert_eq!(formula.last, None);
            }
            formula.last = None;
            told.push(format!("{formula:?} {day:?}"));
        }
        let plan = |ferro: &Ferro, names: &[&str], mode| {
            let names: Vec<String> = names.iter().map(|&n| n.to_owned()).collect();
            match ferro.brew_plan(&names, mode) {
                Ok(plan) => format!("{plan:?}"),
                // How to have it is said after.
                Err(error) => {
                    let error = error.to_string();
                    let before = error.split(". The last one").next().unwrap();
                    before.to_owned()
                }
            }
        };
        told.push(plan(&ferro, &[], Mode::Upgrade));
        for names in [&["app"][..], &["data"], &["base", "data"], &["none"]] {
            for mode in [Mode::Install, Mode::Upgrade] {
                told.push(plan(&ferro, names, mode));
            }
        }
        told.push(plan(&ferro, &["data"], Mode::Reinstall));
        told.push(plan(&ferro, &["same"], Mode::Reinstall));
        install(&mut ferro, &[], Mode::Upgrade).unwrap();
        told.push(there(&ferro).join(", "));
        // The files of the two machines are not at the same place.
        let root = world.root().display().to_string();
        let port = world.server.url("");
        told.into_iter()
            .map(|told| told.replace(&root, "@").replace(&port, "@"))
            .collect::<Vec<_>>()
    };
    let (known, unknown) = (lived(true), lived(false));
    for (known, unknown) in known.iter().zip(&unknown) {
        assert_eq!(known, unknown);
    }
    assert!(known.iter().any(|told| told.contains("corrected since")));
    assert_eq!(
        known.last().unwrap(),
        "app 1.0, base 1.0, data 2.0, same 1.0"
    );
}

#[test]
fn what_an_earlier_ferro_kept_is_one_of_them_too() {
    if !ready() {
        return;
    }
    let mut world = world();
    // It did not write that they are the last ones.
    install(&mut world.ferro(), &["app"], Mode::Install).unwrap();
    let mut ferro = world.intel(since);
    let error = refusal(install(&mut ferro, &["base"], Mode::Reinstall));
    assert!(
        error.contains("`ferro brew reinstall --last-intel base`"),
        "{error}"
    );
    install_last(&mut ferro, &["base"], Mode::Reinstall).unwrap();
    // As it was: with nothing of the last catalog.
    let tag = ferro.brew_tag().unwrap();
    std::fs::remove_file(ferro.brew_store(&tag).last_file()).unwrap();
    install(&mut ferro, &["app"], Mode::Reinstall).unwrap();
}

#[test]
fn a_dependency_that_is_older_than_the_last_one_can_be_named() {
    if !ready() {
        return;
    }
    let mut world = world();
    install(&mut world.ferro(), &["app"], Mode::Install).unwrap();
    world.publish("base", "1.5", &[]);
    let ferro = world.intel(since);
    let error = refusal(ferro.brew_plan(&["base".to_owned()], Mode::Upgrade));
    assert!(
        error.contains("The last one it compiled for Intel Macs, 1.5 of")
            && error.ends_with("`ferro brew install --last-intel base`"),
        "{error}"
    );
}

#[test]
fn one_that_is_renamed_since_is_still_one_of_them() {
    if !ready() {
        return;
    }
    let mut world = world();
    let renamed = |world: &mut World| {
        since(world);
        let app = world.catalog.formulas.iter_mut().find(|f| f.name == "app");
        app.unwrap().name = "player".to_owned();
        let renames = [("app".to_owned(), "player".to_owned())];
        world.catalog.renames = renames.into_iter().collect();
    };
    let mut ferro = world.intel(renamed);
    let error = refusal(install(&mut ferro, &["player"], Mode::Install));
    assert!(
        error.ends_with("`ferro brew install --last-intel player`"),
        "{error}"
    );
    let info = ferro.brew_info("player").unwrap();
    assert_eq!(info.last_intel.unwrap().0, "1.0");
    install_last(&mut ferro, &["player"], Mode::Install).unwrap();
    assert_eq!(there(&ferro), ["app 1.0", "base 1.0", "data 2.0"]);

    // Moved to the name it has now, as Homebrew does.
    let place = ferro.brew_place().unwrap();
    ferro.brew_rename(&place, "app", "player").unwrap();
    assert_eq!(there(&ferro), ["base 1.0", "data 2.0", "player 1.0"]);
    let lasts = ferro
        .brew_lasts()
        .unwrap()
        .into_iter()
        .map(|last| last.name);
    assert_eq!(lasts.collect::<Vec<_>>(), ["base", "player"]);
    let outdated = ferro.brew_outdated().unwrap();
    assert!(outdated.iter().all(|o| o.last_intel) && outdated.len() == 2);
    let strict = Policy::parse("[versions]\nallow_last_intel = false", "test").unwrap();
    let broken = ferro.policy_check(Some(&strict)).unwrap().violations;
    assert_eq!(broken.len(), 2, "{broken:?}");
    let plan = ferro
        .brew_plan_last(&["player".to_owned()], Mode::Install)
        .unwrap();
    assert!(plan.steps.is_empty() && plan.already.len() == 1, "{plan:?}");
}

#[test]
fn what_is_compiled_here_is_not_one_of_them() {
    if !ready() {
        return;
    }
    let mut world = world();
    let mut ferro = world.intel(since);
    install_last(&mut ferro, &["base"], Mode::Install).unwrap();
    let keg = ferro.brew_installed("base").unwrap().unwrap().keg;
    let receipt = keg.path.join("INSTALL_RECEIPT.json");
    let written = std::fs::read_to_string(&receipt).unwrap();
    let mut written: serde_json::Value = serde_json::from_str(&written).unwrap();
    written["poured_from_bottle"] = false.into();
    std::fs::write(&receipt, written.to_string()).unwrap();
    assert!(ferro.brew_lasts().unwrap().is_empty());
    assert!(!ferro.brew_is_last(&keg));
    assert!(!ferro.brew_outdated().unwrap()[0].last_intel);
}

/// Its file is there again, and not that of its library: it is not it that is not compiled.
#[test]
fn it_is_said_of_which_one_there_is_no_file() {
    if !ready() {
        return;
    }
    let mut world = world();
    let mut ferro = world.intel(|world| {
        world.publish("app", "2.0", &["base", "data"]);
        world.drops("base", "2.0");
    });
    install_last(&mut ferro, &["app"], Mode::Install).unwrap();
    let outdated = ferro.brew_outdated().unwrap();
    let said: Vec<_> = outdated
        .iter()
        .map(|o| (&*o.name, o.last_intel, o.compiled))
        .collect();
    assert_eq!(said, [("app", true, true), ("base", true, false)]);
}

/// A server that says that there is no catalog may be mistaken for a moment.
#[test]
fn that_homebrew_gives_no_catalog_is_not_believed_for_long() {
    if !ready() {
        return;
    }
    let mut world = world();
    let ferro = world.intel(since);
    let tag = ferro.brew_tag().unwrap();
    let store = ferro.brew_store(&tag);
    let record = store.index_file().with_extension("etag");
    let path = format!("/internal/packages.{tag}.jws.json");
    world.server.refuse(&path, 404);
    drop(ferro);
    let mut hits = 0;
    // Each time as another command.
    let mut asked = |since: Option<u64>| {
        let mut ferro = Ferro::open(Paths::at(world.root())).unwrap();
        ferro
            .set_config("homebrew.api", &world.server.url(""))
            .unwrap();
        if let Some(since) = since {
            let then = std::time::SystemTime::now() - std::time::Duration::from_secs(since);
            let file = std::fs::File::options().write(true).open(&record).unwrap();
            file.set_modified(then).unwrap();
        }
        ferro.brew_index().unwrap();
        let before = std::mem::replace(&mut hits, world.server.hits(&path));
        (hits > before, ferro)
    };
    let (went, ferro) = asked(Some(2 * 86_400));
    assert!(went && !ferro.brew_is_void());
    let said = ferro.brew_left_old().unwrap().unwrap();
    let none = "Homebrew publishes no catalog for Intel Macs any more, or did not give it just now";
    assert_eq!(said, format!("{none}: the one here is of 2026-12-11"));
    assert!(!asked(None).0);
    assert!(asked(Some(6 * 60)).0);

    // Without any here, nothing is said of what it has today.
    std::fs::remove_file(store.index_file()).unwrap();
    std::fs::remove_file(&record).unwrap();
    let (went, mut ferro) = asked(None);
    assert!(went && ferro.brew_is_void());
    let told = format!("{none}: nothing says which versions it has now");
    assert_eq!(ferro.brew_left_old().unwrap(), Some(told.clone()));
    let error = refusal(install(&mut ferro, &["nothing"], Mode::Install));
    assert_eq!(
        error,
        format!("the catalog of Homebrew cannot be used: {none}")
    );
    let error = refusal(install(&mut ferro, &["base"], Mode::Install));
    let start = format!("base cannot be installed: {none}. The last one it compiled");
    assert!(error.starts_with(&start), "{error}");
    let refused = ferro.brew_info("base").unwrap().refusal;
    assert_eq!(refused.as_deref(), Some(none));
    assert!(refusal(ferro.brew_info("nothing")).ends_with(none));
    assert!(refusal(ferro.cask_info("nothing")).ends_with(none));
    let plan = ferro
        .brew_plan_last(&["base".to_owned()], Mode::Install)
        .unwrap();
    assert!(plan.warnings[0].starts_with(none), "{plan:?}");
    ferro.brew_install(&plan, false, &mut Silent).unwrap();
    let checks = ferro.doctor();
    assert!(
        checks.iter().any(|check| check.detail == told),
        "{checks:?}"
    );
    assert!(!asked(None).0);
    assert!(asked(Some(6 * 60)).0);
}

/// What Homebrew no longer publishes is on its way out; one of the last is what it is.
#[test]
fn it_is_not_said_to_be_on_its_way_out_as_well() {
    if !ready() {
        return;
    }
    let mut world = world();
    world.publish("other", "1.0", &[]);
    let mut ferro = world.intel(|world| world.catalog.formulas.retain(|f| f.name == "data"));
    install_last(&mut ferro, &["app", "other"], Mode::Install).unwrap();
    // Installed before that catalog; and `other` is older than the last one.
    for package in ferro.brew_list().unwrap() {
        let receipt = package.keg.path.join("INSTALL_RECEIPT.json");
        let mut written: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&receipt).unwrap()).unwrap();
        written["time"] = 1_700_000_000.into();
        std::fs::write(&receipt, written.to_string()).unwrap();
        if package.keg.name == "other" {
            let older = package.keg.path.with_file_name("0.9");
            std::fs::rename(&package.keg.path, older).unwrap();
        }
    }
    let leaving = |ferro: &Ferro| -> Vec<String> {
        let leaving = ferro.on_their_way_out().unwrap().into_iter();
        leaving.map(|package| package.name).collect()
    };
    assert_eq!(leaving(&ferro), ["other"]);

    // Without any catalog of Homebrew, an empty one is in its place, and says nothing.
    let tag = ferro.brew_tag().unwrap();
    let empty = Catalog {
        generated_at: LAST,
        ..Catalog::default()
    };
    Index::write(&ferro.brew_store(&tag).index_file(), &empty, &tag).unwrap();
    assert!(leaving(&ferro).is_empty());
    assert_eq!(ferro.brew_lasts().unwrap().len(), 3);
}

/// Nothing newer came since: it is as old, and an upgrade does not say it is right.
#[test]
fn the_same_version_as_that_of_today_is_not_up_to_date_either() {
    if !ready() {
        return;
    }
    let mut world = world();
    let mut ferro = world.intel(|world| world.drops("base", "1.0"));
    install_last(&mut ferro, &["base"], Mode::Install).unwrap();
    assert_eq!(ferro.brew_lasts().unwrap().len(), 1);
    assert!(ferro.brew_outdated().unwrap().is_empty());
    for names in [vec![], vec!["base".to_owned()]] {
        let plan = ferro.brew_plan(&names, Mode::Upgrade).unwrap();
        assert!(plan.steps.is_empty());
    }
    assert!(
        ferro
            .brew_plan(&["base".to_owned()], Mode::Install)
            .unwrap()
            .steps
            .is_empty()
    );
}

/// Everywhere else there is nothing of the kind.
#[test]
fn the_option_is_refused_where_homebrew_goes_on() {
    let mut world = world();
    let ferro = world.ferro();
    let error = refusal(ferro.brew_plan_last(&["app".to_owned()], Mode::Install));
    // On an Intel Mac, this catalog is of the time when Homebrew still compiled for it.
    if ferro.brew_tag().unwrap().is_intel_mac() {
        return assert!(error.contains("when it still did"), "{error}");
    }
    assert!(error.contains("this machine is not one of them"), "{error}");
    world.catalog.formulas.clear();
    let error = refusal(world.ferro().brew_plan(&["app".to_owned()], Mode::Install));
    assert!(!error.contains("Intel"), "{error}");
}
