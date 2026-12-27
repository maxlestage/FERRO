//! An installed package stays with its registry: what is said, and what is done, when that
//! one gives nothing of it any more.

use super::*;
use crate::{Fix, Lost, Unfollowed};

const FORCE: InstallOptions = InstallOptions {
    force: true,
    no_dependencies: false,
    build_from_source: false,
};

fn directory(world: &World, registry: &str) -> String {
    let directory = world.dir.path().join(registry);
    directory.to_str().unwrap().to_owned()
}

fn publish(world: &World, registry: &str, name: &str, version: &str, needs: &[&str]) {
    let root = world.dir.path();
    publish_tool(&world.server, root, registry, name, version, needs);
}

fn add(world: &World, ferro: &mut Ferro, registry: &str, key: Option<&str>) {
    let directory = directory(world, registry);
    ferro.tap_add(registry, &directory, key).unwrap();
}

fn lines(ferro: &Ferro) -> Vec<String> {
    Unfollowed::lines(&ferro.unfollowed().unwrap())
}

fn check(ferro: &Ferro, name: &str) -> Option<crate::Check> {
    ferro.doctor().into_iter().find(|check| check.name == name)
}

/// The files of an installed package, deleted.
fn damage(ferro: &Ferro, name: &str) -> PathBuf {
    let version = version_of(ferro, name).unwrap();
    let files = ferro.paths().package_dir(name, &version);
    std::fs::remove_dir_all(&files).unwrap();
    files
}

#[test]
fn a_registry_set_aside_is_told_from_one_removed_and_no_other_is_suggested() {
    let world = World::new();
    publish(&world, "mine", "tool", "1.0.0", &[]);
    publish(&world, "other", "tool", "2.0.0", &[]);
    let key = world.dir.path().join("signing.key");
    let public = generate_key(&key).unwrap().to_string();
    let mine = world.dir.path().join("mine");
    sign_registry(&mine, &key, 30).unwrap();
    let mut ferro = world.ferro();
    add(&world, &mut ferro, "mine", Some(&public));
    add(&world, &mut ferro, "other", None);
    install(&mut ferro, &["mine/tool"], InstallOptions::default()).unwrap();
    assert!(lines(&ferro).is_empty() && check(&ferro, "followed").is_none());
    drop(ferro);

    let refused = |why: &str| {
        let mut ferro = world.ferro();
        let error = install(&mut ferro, &["tool"], FORCE).unwrap_err();
        assert!(matches!(&error, Error::NoLongerOffered(lost) if lost.others.is_empty()));
        let said = [error.to_string(), lines(&ferro).join("; ")];
        for text in &said {
            assert!(text.contains(why), "{why}: {text}");
            assert!(
                !text.contains("removed") && !text.contains("other"),
                "{text}"
            );
        }
        // Nor in the advice about files to put back.
        let files = damage(&ferro, "tool");
        let audit = ferro.audit(&[]).unwrap().remove(0);
        let notes = audit.notes.join("; ");
        assert!(notes.contains(why) && !notes.contains("--force"), "{notes}");
        let packages = check(&ferro, "packages").unwrap().detail;
        assert!(
            packages.contains(why) && !packages.contains("--force"),
            "{packages}"
        );
        std::fs::create_dir_all(files).unwrap();
    };
    let formula = mine.join("formulas/tool/tool-1.0.0.toml");
    let text = std::fs::read_to_string(&formula).unwrap();
    std::fs::write(&formula, format!("{text}\n# altered")).unwrap();
    refused("was changed since the registry was signed");
    std::fs::write(&formula, text).unwrap();
    let signature = mine.join("ferro-registry.sig");
    let signed = std::fs::read(&signature).unwrap();
    std::fs::remove_file(&signature).unwrap();
    refused("it is not signed");
    std::fs::write(&signature, signed).unwrap();
    let aside = world.dir.path().join("aside");
    std::fs::rename(&mine, &aside).unwrap();
    refused("there is no registry in");
    std::fs::rename(&aside, &mine).unwrap();
    std::fs::write(&formula, "nonsense").unwrap();
    let mut ferro = world.ferro();
    ferro.db.set_tap_key("mine", None).unwrap();
    refused("the formula of `tool` in `mine` cannot be used");
    ferro
        .set_config("security.require_signatures", "true")
        .unwrap();
    refused("security.require_signatures is on");
    // Removed, it is said to be, and the other is suggested.
    ferro
        .set_config("security.require_signatures", "false")
        .unwrap();
    ferro.tap_remove("mine", true).unwrap();
    let lost = ferro.unfollowed().unwrap().remove(0);
    assert_eq!(
        (lost.lost, lost.others),
        (Lost::Removed, vec!["other".into()])
    );
}

#[test]
fn a_version_beside_comes_from_the_registry_of_the_package() {
    let world = World::new();
    publish(&world, "mine", "tool", "2.0.0", &[]);
    publish(&world, "other", "tool", "1.0.0", &[]);
    publish(&world, "other", "tool", "3.0.0", &[]);
    let mut ferro = world.ferro();
    add(&world, &mut ferro, "mine", None);
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    add(&world, &mut ferro, "other", None);
    let want = |text: &str| ferro_project::Want::parse(text).unwrap();
    // What `install --side-by-side`, `use --global` and the files of projects ask for.
    let asked = |ferro: &Ferro, registry: Option<&str>| {
        let spec = registry.map_or("tool@3".to_owned(), |r| format!("{r}/tool@3"));
        let beside = ferro.plan_side_by_side(&spec);
        let provided = ferro.plan_tool(registry, "tool", &want("3"));
        let provided = provided.map(|provision| match provision {
            crate::Provision::Beside(plan) => plan,
            other => panic!("{other:?}"),
        });
        [beside, provided]
    };
    for plan in asked(&ferro, None) {
        let error = plan.unwrap_err().to_string();
        assert!(
            error.contains("no version `3`. `ferro ") && error.contains("other/tool@3` installs"),
            "{error}"
        );
    }
    for plan in asked(&ferro, Some("other")) {
        assert_eq!(plan.unwrap().steps[0].registry, "other");
    }
    ferro.tap_remove("mine", true).unwrap();
    for plan in asked(&ferro, None) {
        let error = plan.unwrap_err();
        assert!(matches!(error, Error::NoLongerOffered(_)), "{error}");
        assert!(error.to_string().contains("other/tool"), "{error}");
    }
    for plan in asked(&ferro, Some("other")) {
        assert_eq!(plan.unwrap().steps[0].registry, "other");
    }
}

/// A registry added again under another name: nothing of it is followed by itself.
#[test]
fn packages_no_longer_followed_are_named_with_what_to_do() {
    let world = World::new();
    publish(&world, "mine", "lib", "1.0.0", &[]);
    publish(&world, "mine", "app", "1.0.0", &["lib"]);
    let mut ferro = world.ferro();
    add(&world, &mut ferro, "mine", None);
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    ferro.tap_remove("mine", true).unwrap();
    std::fs::rename(world.dir.path().join("mine"), world.dir.path().join("team")).unwrap();
    publish(&world, "team", "lib", "2.0.0", &[]);
    publish(&world, "team", "app", "2.0.0", &["lib >=2"]);
    publish(&world, "team", "needs", "1.0.0", &["lib >=2"]);
    add(&world, &mut ferro, "team", None);

    let plan = ferro.plan_upgrade(&[]).unwrap();
    assert!(plan.steps.is_empty() && plan.up_to_date.is_empty());
    let line = "app, lib: no longer upgraded, their registry `mine` was removed. \
                `ferro install --force team/app team/lib` installs those of `team`, which are other packages";
    assert_eq!(Unfollowed::lines(&plan.unfollowed), [line]);
    assert_eq!(lines(&ferro), [line]);
    assert_eq!(check(&ferro, "followed").unwrap().detail, line);
    assert!(ferro.explain_plan(&plan).notes.contains(&line.to_owned()));
    let options = crate::CaskOptions::default();
    let impact = ferro.upgrade_impact(&[], &options).unwrap();
    assert_eq!(impact.notes, [line]);
    // Those that are named only.
    let plan = ferro.plan_upgrade(&["lib".to_owned()]).unwrap();
    assert_eq!(plan.unfollowed.len(), 1);

    // Wherever something else ends on it, the same is said.
    let why = "`lib` was installed from the registry `mine`, which was removed: it cannot be \
               installed again from there. `ferro install --force team/lib` installs the one of \
               `team`, which is another package";
    for (what, options) in [
        ("needs", InstallOptions::default()),
        ("lib@2.0.0", InstallOptions::default()),
        ("lib@2.0.0", FORCE),
        ("lib", FORCE),
        ("team/app@2.0.0", FORCE),
    ] {
        let error = install(&mut ferro, &[what], options).unwrap_err();
        let error = error.to_string();
        assert!(error.ends_with(why), "{what}: {error}");
        assert!(!error.contains("available"), "{what}: {error}");
    }
    install(&mut ferro, &["team/app", "team/lib"], FORCE).unwrap();
    assert!(lines(&ferro).is_empty());
}

#[test]
fn an_upgrade_left_aside_says_what_it_needs() {
    let world = World::new();
    publish(&world, "mine", "lib", "1.0.0", &[]);
    publish(&world, "team", "app", "1.0.0", &["lib"]);
    let mut ferro = world.ferro();
    add(&world, &mut ferro, "mine", None);
    add(&world, &mut ferro, "team", None);
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    ferro.tap_remove("mine", true).unwrap();
    publish(&world, "team", "app", "2.0.0", &["lib >=2"]);
    ferro.update(None).unwrap();
    let options = crate::CaskOptions::default();
    let plan = ferro.plan_upgrade(&["app".to_owned()]).unwrap();
    assert_eq!(plan.unfollowed[0].name, "lib");
    let held = ferro.upgrade_impact(&[], &options).unwrap().held;
    let held = held[0].to_string();
    assert!(
        held.contains("app 2.0.0 is left aside: it needs lib >=2, and `lib` was installed from")
            && held.contains("which was removed"),
        "{held}"
    );
}

#[test]
fn the_doctor_puts_back_each_package_on_its_own() {
    let world = World::new();
    publish(&world, "mine", "gone", "1.0.0", &[]);
    publish(&world, "mine", "alone", "1.0.0", &[]);
    publish(&world, "other", "gone", "2.0.0", &[]);
    publish(&world, "other", "base", "1.0.0", &[]);
    publish(&world, "other", "tool", "1.0.0", &["base"]);
    let mut ferro = world.ferro();
    add(&world, &mut ferro, "mine", None);
    add(&world, &mut ferro, "other", None);
    let all = ["mine/gone", "mine/alone", "tool"];
    install(&mut ferro, &all, InstallOptions::default()).unwrap();
    ferro.tap_remove("mine", true).unwrap();
    let files = ["alone", "base", "gone", "tool"].map(|name| damage(&ferro, name));

    let found = check(&ferro, "packages").unwrap();
    let advice = "gone: its registry `mine` was removed. `ferro install --force other/gone`";
    assert!(found.detail.contains(advice), "{}", found.detail);
    assert!(!found.detail.contains("base: its registry"));
    // What cannot be is not proposed again and again.
    let all = |names: &[&str]| Fix::Reinstall(names.iter().map(ToString::to_string).collect());
    assert_eq!(found.action, Some(all(&["alone", "base", "tool"])));
    let all = all(&["alone", "base", "gone", "tool"]);
    let error = ferro.apply_fix(&all, true, &mut Silent).unwrap_err();
    let Error::NotAllPutBack { done, left } = &error else {
        panic!("{error}");
    };
    assert_eq!(*done, ["alone 1.0.0", "base 1.0.0", "tool 1.0.0"]);
    assert!(left.len() == 1 && left[0].contains("--force other/gone"));
    assert_eq!(files.map(|f| f.is_dir()), [true, true, false, true]);
    // Nobody asked for `base`.
    assert!(!ferro.installed("base").unwrap().unwrap().explicit);

    // A missing dependency is one too, when it is installed again.
    ferro.uninstall("base", true).unwrap();
    let missing = Fix::InstallMissing(vec!["absent".into(), "base".into()]);
    assert!(ferro.apply_fix(&missing, true, &mut Silent).is_err());
    assert!(!ferro.installed("base").unwrap().unwrap().explicit);
}

#[test]
fn what_nothing_offers_any_more_is_put_back_from_the_formula_kept() {
    let world = World::new();
    publish(&world, "mine", "tool", "1.0.0", &[]);
    publish(&world, "mine", "rest", "1.0.0", &[]);
    let mut ferro = world.ferro();
    add(&world, &mut ferro, "mine", None);
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let formula = world.dir.path().join("mine/formulas/tool");
    let repaired = |ferro: &mut Ferro, what: &str| {
        let files = damage(ferro, "tool");
        let advice = ferro.audit(&[]).unwrap().remove(0).notes.join("; ");
        assert!(
            advice.contains("`ferro install --force tool` puts them back"),
            "{advice}"
        );
        install(ferro, &[what], FORCE).unwrap();
        assert!(files.is_dir());
        let tool = ferro.installed("tool").unwrap().unwrap();
        assert_eq!((&*tool.registry, &*tool.version), ("mine", "1.0.0"));
        assert!(ferro.audit(&[]).unwrap()[0].changed.is_empty());
    };
    // Another version only: the doctor installs the same one again.
    publish(&world, "mine", "tool", "2.0.0", &[]);
    std::fs::remove_file(formula.join("tool-1.0.0.toml")).unwrap();
    ferro.update(None).unwrap();
    let files = damage(&ferro, "tool");
    let fix = check(&ferro, "packages").unwrap().action.unwrap();
    let done = ferro.apply_fix(&fix, false, &mut Silent).unwrap();
    assert_eq!((&*done, files.is_dir()), ("installed: tool 1.0.0", true));
    let plan = ferro.plan_install(&targets(&["tool@1"]), FORCE).unwrap();
    let said = ferro.explain_plan(&plan).steps.remove(0).actions.join("; ");
    assert!(
        said.contains("the one kept when it was installed"),
        "{said}"
    );
    assert!(said.starts_with("1.0.0 installed again;"), "{said}");
    // None at all, then no registry. Pinned, it is put back all the same.
    std::fs::remove_dir_all(&formula).unwrap();
    ferro.update(None).unwrap();
    repaired(&mut ferro, "tool");
    ferro.tap_remove("mine", true).unwrap();
    ferro.pin("tool").unwrap();
    repaired(&mut ferro, "tool");

    // The artifact is verified, wherever it comes from.
    damage(&ferro, "tool");
    ferro.cache_clear().unwrap();
    world
        .server
        .serve("/tool-1.0.0.tar.gz", b"something else".to_vec());
    let error = install(&mut ferro, &["tool"], FORCE).unwrap_err();
    assert!(
        error.to_string().contains("integrity check failed"),
        "{error}"
    );
}

/// Installing from the formula kept gets round no policy.
#[test]
fn what_is_put_back_is_allowed_as_any_other() {
    let world = World::new();
    publish(&world, "mine", "tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    add(&world, &mut ferro, "mine", None);
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    ferro.tap_remove("mine", true).unwrap();
    ferro.plan_install(&targets(&["tool"]), FORCE).unwrap();
    let refused = |rule: &str| {
        std::fs::write(world.paths().root.join("policy.toml"), rule).unwrap();
        let error = world
            .ferro()
            .plan_install(&targets(&["tool"]), FORCE)
            .unwrap_err();
        assert!(matches!(error, Error::Policy { .. }), "{rule}: {error}");
        std::fs::remove_file(world.paths().root.join("policy.toml")).unwrap();
    };
    refused("[packages]\ndeny = [\"tool\"]\n");
    refused("[registries]\ndeny = [\"mine\"]\n");
    refused("[security]\nrequire_signed_registry = true\n");
    ferro
        .set_config("security.require_signatures", "true")
        .unwrap();
    let error = ferro.plan_install(&targets(&["tool"]), FORCE).unwrap_err();
    assert!(
        error.to_string().contains("no signature is recorded"),
        "{error}"
    );
}

/// The keys that signed what is put back are not forgotten.
#[test]
fn what_was_signed_stays_so_once_put_back() {
    let world = World::new();
    publish(&world, "mine", "tool", "1.0.0", &[]);
    publish(&world, "mine", "rest", "1.0.0", &[]);
    let key = world.dir.path().join("signing.key");
    let public = generate_key(&key).unwrap().to_string();
    let mine = world.dir.path().join("mine");
    sign_registry(&mine, &key, 30).unwrap();
    let mut ferro = world.ferro();
    add(&world, &mut ferro, "mine", Some(&public));
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    ferro
        .set_config("security.require_signatures", "true")
        .unwrap();
    ferro.tap_remove("mine", true).unwrap();
    for _ in 0..2 {
        install(&mut ferro, &["tool"], FORCE).unwrap();
        let tool = ferro.installed("tool").unwrap().unwrap();
        assert_eq!(tool.signed_by.as_deref(), Some(&*public));
    }
}

#[test]
fn an_upgrade_asks_for_nothing_new() {
    let world = World::new();
    world.publish("lib", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["lib"]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    drop(ferro);
    world.publish("lib", "2.0.0", &[]);
    world.publish("new", "1.0.0", &[]);
    world.publish("app", "2.0.0", &["lib", "new"]);
    let mut ferro = world.ferro();
    let plan = ferro.plan_upgrade(&[]).unwrap();
    assert_eq!(
        names(&plan),
        [("lib", false), ("new", false), ("app", true)]
    );
    let steps = ferro.explain_plan(&plan).steps;
    let whys: Vec<&str> = steps.iter().map(|step| step.why.as_str()).collect();
    let asked = "asked for (upgrade)";
    assert_eq!(whys, [asked, "needed by app", asked]);
    ferro.install(&plan, &mut Silent).unwrap();
    let explicit: Vec<bool> = ferro.list().unwrap().iter().map(|p| p.explicit).collect();
    assert_eq!(explicit, [true, false, false]);
    ferro.uninstall("app", false).unwrap();
    assert_eq!(ferro.autoremove().unwrap().removed.len(), 2);
}

/// The version of `tool` with the registry it came from.
fn tool_of(ferro: &Ferro) -> (String, String) {
    let tool = ferro.installed("tool").unwrap().unwrap();
    (tool.registry, tool.version)
}

#[test]
fn a_rollback_keeps_the_keys_and_a_policy_asks_for_them() {
    let world = World::new();
    publish(&world, "mine", "tool", "1.0.0", &[]);
    publish(&world, "mine", "rest", "1.0.0", &[]);
    let key = world.dir.path().join("signing.key");
    let public = generate_key(&key).unwrap().to_string();
    let mine = world.dir.path().join("mine");
    sign_registry(&mine, &key, 30).unwrap();
    let mut ferro = world.ferro();
    add(&world, &mut ferro, "mine", Some(&public));
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    publish(&world, "mine", "tool", "2.0.0", &[]);
    std::fs::remove_file(mine.join("formulas/tool/tool-1.0.0.toml")).unwrap();
    sign_registry(&mine, &key, 30).unwrap();
    ferro.update(None).unwrap();
    let plan = ferro.plan_upgrade(&[]).unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    let rollback = ferro.plan_rollback(None).unwrap();
    ferro.rollback(&rollback, &mut Silent).unwrap();
    let tool = ferro.installed("tool").unwrap().unwrap();
    assert_eq!(tool.version, "1.0.0");
    assert_eq!(tool.signed_by.as_deref(), Some(&*public));
    drop(ferro);

    // One that nobody signed is not put back, whichever of the two rules asks for it.
    let policy = world.paths().root.join("policy.toml");
    std::fs::write(&policy, "[security]\nrequire_signed_registry = true\n").unwrap();
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool@1.0.0"], FORCE).unwrap();
    let mut unsigned = ferro.installed("tool").unwrap().unwrap();
    unsigned.signed_by = None;
    ferro.db.record_installed(&unsigned).unwrap();
    drop(ferro);
    let machine = world.paths().machine_policy.unwrap();
    std::fs::create_dir_all(machine.parent().unwrap()).unwrap();
    // By the policy of the environment, then by that of the machine.
    for file in [&policy, &machine] {
        if file == &machine {
            std::fs::rename(&policy, &machine).unwrap();
        }
        let error = world
            .ferro()
            .plan_install(&targets(&["tool@1.0.0"]), FORCE)
            .unwrap_err()
            .to_string();
        let asks = format!("{} requires signed registries", file.display());
        assert!(
            error.contains("no signature is recorded") && error.contains(&asks),
            "{error}"
        );
    }
}

/// A formula that cannot be read beside others that can: the registry is in use.
#[test]
fn one_unreadable_formula_does_not_keep_from_repairing() {
    let world = World::new();
    publish(&world, "mine", "tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    add(&world, &mut ferro, "mine", None);
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    publish(&world, "mine", "tool", "1.5.0", &[]);
    let formulas = world.dir.path().join("mine/formulas/tool");
    std::fs::remove_file(formulas.join("tool-1.0.0.toml")).unwrap();
    std::fs::write(formulas.join("tool-2.0.0.toml"), "schema = 99").unwrap();
    ferro.update(None).unwrap();
    damage(&ferro, "tool");
    let fix = check(&ferro, "packages").unwrap().action.unwrap();
    ferro.apply_fix(&fix, false, &mut Silent).unwrap();
    assert_eq!(tool_of(&ferro), ("mine".into(), "1.0.0".into()));
}

#[test]
fn only_what_is_not_used_is_said_not_to_be() {
    let world = World::new();
    for name in ["a", "b", "tool"] {
        publish(&world, "mine", name, "1.0.0", &[]);
    }
    let mut ferro = world.ferro();
    add(&world, &mut ferro, "mine", None);
    install(&mut ferro, &["a", "b", "tool"], InstallOptions::default()).unwrap();
    for name in ["a", "b"] {
        let formula = format!("mine/formulas/{name}/{name}-1.0.0.toml");
        std::fs::write(world.dir.path().join(formula), "nonsense").unwrap();
    }
    ferro.update(None).unwrap();
    let why = |name| {
        format!(
            "{name}: not upgraded, the formula of `{name}` in `mine` cannot be used (`ferro tap info mine`)"
        )
    };
    assert_eq!(lines(&ferro), [why("a"), why("b")]);
    let error = ferro.plan_install(&targets(&["a"]), FORCE).unwrap_err();
    assert!(!error.to_string().contains("not used"), "{error}");
}

/// What a formula file installed is put back from it, not from a registry.
#[test]
fn a_package_from_a_file_is_put_back_as_it_was() {
    let world = World::new();
    publish(&world, "place", "tool", "1.0.0", &[]);
    let file = world.dir.path().join("place/formulas/tool/tool-1.0.0.toml");
    let mut ferro = world.ferro();
    let file = file.to_str().unwrap().to_owned();
    install(&mut ferro, &[file.as_str()], InstallOptions::default()).unwrap();
    for (registry, version) in [("one", "1.0.0"), ("two", "3.0.0")] {
        publish(&world, registry, "tool", version, &[]);
        add(&world, &mut ferro, registry, None);
        let fix = {
            damage(&ferro, "tool");
            let notes = ferro.audit(&[]).unwrap().remove(0).notes.join("; ");
            let advice = "`ferro install --force tool` puts them back";
            assert!(notes.contains(advice), "{notes}");
            check(&ferro, "packages").unwrap().action.unwrap()
        };
        ferro.apply_fix(&fix, false, &mut Silent).unwrap();
        assert_eq!(tool_of(&ferro), ("file".into(), "1.0.0".into()));
        damage(&ferro, "tool");
        install(&mut ferro, &["tool"], FORCE).unwrap();
        assert_eq!(tool_of(&ferro), ("file".into(), "1.0.0".into()));
    }
    let conflicts = ferro.conflicts(&[], &[]).unwrap();
    let conflict = conflicts.iter().find(|c| c.kind == "registry").unwrap();
    let choice = "choose one: `ferro install --force one/tool` installs the one of `one`, which is another package, or `ferro install --force two/tool` installs the one of `two`, which is another package";
    assert_eq!(conflict.fix.as_deref(), Some(choice));
    install(&mut ferro, &["two/tool"], FORCE).unwrap();
    assert_eq!(tool_of(&ferro), ("two".into(), "3.0.0".into()));
}

/// Its reason is not worked out again for each package.
#[test]
fn a_registry_set_aside_is_verified_once() {
    let world = World::new();
    let names: Vec<String> = (0..12).map(|i| format!("tool{i}")).collect();
    for name in &names {
        publish(&world, "mine", name, "1.0.0", &[]);
    }
    let key = world.dir.path().join("signing.key");
    let public = generate_key(&key).unwrap().to_string();
    let mine = world.dir.path().join("mine");
    sign_registry(&mine, &key, 30).unwrap();
    let mut ferro = world.ferro();
    add(&world, &mut ferro, "mine", Some(&public));
    let all: Vec<&str> = names.iter().map(String::as_str).collect();
    install(&mut ferro, &all, InstallOptions::default()).unwrap();
    drop(ferro);
    let formula = mine.join("formulas/tool0/tool0-1.0.0.toml");
    let text = std::fs::read_to_string(&formula).unwrap();
    std::fs::write(&formula, format!("{text}\n# altered")).unwrap();
    let ferro = world.ferro();
    // Found when the registries were read: what changes on the disk since is not looked at.
    std::fs::write(&formula, text).unwrap();
    let all = ferro.unfollowed().unwrap();
    assert_eq!(all.len(), names.len());
    for one in &all {
        let Lost::Aside(why) = &one.lost else {
            panic!("{one:?}");
        };
        assert!(why.contains("was changed since the registry was signed"));
    }
}

/// Files that are lost leave an empty directory: it is not a leftover to remove afterwards.
#[test]
fn the_doctor_does_not_remove_what_it_has_just_installed() {
    let _services = no_service_written();
    let world = World::new();
    world.publish("lib", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["lib"]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    let files = damage(&ferro, "lib");
    assert!(check(&ferro, "leftovers").unwrap().action.is_none());
    // Nor is what was one when it was found.
    ferro.uninstall("lib", true).unwrap();
    std::fs::create_dir_all(&files).unwrap();
    let fixes: Vec<Fix> = ferro
        .doctor()
        .into_iter()
        .filter_map(|c| c.action)
        .collect();
    assert_eq!(fixes.len(), 2, "{fixes:?}");
    for fix in fixes {
        ferro.apply_fix(&fix, false, &mut Silent).unwrap();
    }
    assert!(files.join("bin/lib").exists());
}

/// An operation undone before the user asked for the package does not undo that.
#[test]
fn a_rollback_does_not_forget_what_was_asked_since() {
    let world = World::new();
    world.publish("lib", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["lib"]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    drop(ferro);
    world.publish("lib", "2.0.0", &[]);
    let mut ferro = world.ferro();
    let plan = ferro.plan_upgrade(&[]).unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    install(&mut ferro, &["lib"], InstallOptions::default()).unwrap();
    let rollback = ferro.plan_rollback(None).unwrap();
    ferro.rollback(&rollback, &mut Silent).unwrap();
    let lib = ferro.installed("lib").unwrap().unwrap();
    assert_eq!((lib.version.as_str(), lib.explicit), ("1.0.0", true));
}

/// What `ferro use mine/tool@2` makes active, or writes, is the one of `mine`: another
/// registry can have published the same version, which is not the same files.
#[test]
fn a_version_here_from_another_registry_is_not_the_one_named() {
    let world = World::new();
    for (registry, version) in [("mine", "1.0.0"), ("mine", "2.0.0"), ("other", "2.0.0")] {
        publish(&world, registry, "tool", version, &[]);
    }
    let mut ferro = world.ferro();
    add(&world, &mut ferro, "mine", None);
    add(&world, &mut ferro, "other", None);
    install(&mut ferro, &["mine/tool@1"], InstallOptions::default()).unwrap();
    let beside = ferro.plan_side_by_side("other/tool@2.0.0").unwrap();
    ferro.install_side_by_side(&beside, &mut Silent).unwrap();
    let asked = |ferro: &Ferro, registry: Option<&str>, want: &str| {
        let want = ferro_project::Want::parse(want).unwrap();
        match ferro.plan_tool(registry, "tool", &want) {
            Ok(crate::Provision::Present { package, active }) => {
                Ok((package.registry, package.version, active))
            }
            Ok(other) => panic!("{other:?}"),
            Err(error) => Err(error.to_string()),
        }
    };
    let here = |registry: &str, version: &str, active: bool| {
        Ok((registry.to_owned(), version.to_owned(), active))
    };
    for want in ["2.0.0", "2"] {
        let refused = asked(&ferro, Some("mine"), want).unwrap_err();
        assert_eq!(
            refused,
            "the tool 2.0.0 that is here comes from registry `other`, and not from `mine`: \
             `ferro uninstall tool@2.0.0` removes it"
        );
        assert_eq!(
            asked(&ferro, Some("other"), want),
            here("other", "2.0.0", false)
        );
        assert_eq!(asked(&ferro, None, want), here("other", "2.0.0", false));
    }
    for want in ["1", "latest"] {
        assert_eq!(
            asked(&ferro, Some("mine"), want),
            here("mine", "1.0.0", true)
        );
    }
    // In use, it is replaced.
    ferro.switch("tool", "2.0.0").unwrap();
    let refused = asked(&ferro, Some("mine"), "2").unwrap_err();
    let replaces = "`ferro install --force mine/tool@2.0.0` replaces it";
    assert!(refused.ends_with(replaces), "{refused}");
    let force = InstallOptions {
        force: true,
        ..InstallOptions::default()
    };
    install(&mut ferro, &["mine/tool@2.0.0"], force).unwrap();
    assert_eq!(
        asked(&ferro, Some("mine"), "2"),
        here("mine", "2.0.0", true)
    );
}
