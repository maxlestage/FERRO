//! What a withdrawal does to a version kept beside, a dependency that is asked for, an
//! operation undone and a package that came from a formula file.

use super::*;

fn plan_of(ferro: &Ferro, what: &str, options: InstallOptions) -> Result<Plan, Error> {
    ferro.plan_install(&[Target::parse(what).unwrap()], options)
}

fn detail(ferro: &Ferro, name: &str) -> Check {
    let mut checks = ferro.doctor().into_iter();
    checks.find(|check| check.name == name).unwrap()
}

/// `tool` 1.0.0, to be put beside 1.1.1, needs what `acme` withdrew in three ways, and one
/// thing that is good.
fn needing() -> World {
    let world = World::new();
    world.publish("acme", "old", "1.0.0", &[]);
    world.publish("other", "old", "1.0.0", &[]);
    world.publish("acme", "part", "1.0.0", &[]);
    world.publish("acme", "part", "1.1.0", &[]);
    world.publish("acme", "over", "1.0.0", &["old"]);
    world.publish("acme", "good", "1.0.0", &[]);
    let needs = ["old", "part <1.1", "over", "good"];
    world.publish("acme", "tool", "1.0.0", &needs);
    install(
        &mut world.ferro(),
        "acme/tool@1.1.1",
        InstallOptions::default(),
    )
    .unwrap();
    world.withdraw("old");
    world.withdraw("part@1.0.0");
    world
}

/// What a version put beside needs is installed with it, but never what was withdrawn, nor
/// that of another registry in its place: it is said, and the rest is installed.
#[test]
fn what_a_version_beside_needs_is_not_what_was_withdrawn() {
    let world = needing();
    let mut ferro = world.ferro();
    let plan = ferro.plan_side_by_side("tool@1.0.0").unwrap();
    let steps = plan.steps.iter().map(|s| &*s.formula.package.name);
    assert_eq!(steps.collect::<Vec<_>>(), ["good", "tool"]);
    assert!(plan.missing_dependencies.is_empty());
    let why = |what: &str| {
        let today = today();
        format!("registry `acme` withdrew {what} on {today} as dangerous: \"{WHY}\"")
    };
    let another = "`ferro install other/old` installs the one of `other`, which is another package";
    let starts = "tool 1.0.0 is installed without";
    let expected = [
        format!("{starts} old: {}. {another}", why("it")),
        format!("{starts} part: {}", why("1.0.0")),
        format!(
            "{starts} over: over cannot be installed: it needs old, and {}. {another}",
            why("it")
        ),
    ];
    assert_eq!(plan.notes, expected);
    ferro.install_side_by_side(&plan, &mut Silent).unwrap();
    assert_eq!(world.installed(), ["good 1.0.0", "tool 1.1.1"]);

    // The same once it is there: a note, whose command works.
    let report = ferro.verify(&["tool".into()], false, &mut Silent).unwrap();
    let tool = &report.packages[0];
    assert!(tool.issues.is_empty() && tool.verdict == "attention");
    let note = format!(
        "tool@1.0.0, kept beside it, needs old, which is not installed: {}. {another}",
        why("it")
    );
    assert!(tool.notes.contains(&note), "{:?}", tool.notes);
    let check = detail(&ferro, "dependencies");
    assert_eq!(check.status, Status::Warning);
    assert!(
        check
            .detail
            .contains(&format!("; old: {}. {another}", why("it"))),
        "{}",
        check.detail
    );
    drop(ferro);
    run(&mut world.ferro(), &commands(&note)[0]).unwrap();
    let mut ferro = world.ferro();
    let left = ferro.verify(&["tool".into()], false, &mut Silent).unwrap();
    let left = left.packages[0].notes.join("\n");
    assert!(
        !left.contains("needs old") && left.contains("needs part"),
        "{left}"
    );
    drop(ferro);

    // `--no-dependencies` installs none of them, and proposes only what can be had.
    let world = needing();
    let options = InstallOptions {
        no_dependencies: true,
        ..FORCE
    };
    let plan = plan_of(&world.ferro(), "tool@1.0.0", options).unwrap();
    assert_eq!(plan.missing_dependencies, ["over", "good"]);
    assert_eq!(plan.notes, expected[..2]);
}

/// There as a dependency, then asked for: it counts as such, and what was withdrawn is told
/// all the same, once.
#[test]
fn a_withdrawn_dependency_that_is_asked_for_is_told() {
    let world = World::new();
    world.publish("acme", "tool", "1.1.1", &[]);
    world.publish("acme", "app", "1.0.0", &["tool =1.1.0"]);
    install(&mut world.ferro(), "app", InstallOptions::default()).unwrap();
    world.withdraw("tool@1.1.0");
    let mut ferro = world.ferro();
    for (what, asked) in [("tool", true), ("tool@1.1.0", false)] {
        let plan = plan_of(&ferro, what, InstallOptions::default()).unwrap();
        assert!(plan.steps.is_empty());
        assert_eq!(plan.withdrawn, [world.told()]);
        assert_eq!(plan.now_asked.len(), usize::from(asked));
        ferro.install(&plan, &mut Silent).unwrap();
        assert!(ferro.installed("tool").unwrap().unwrap().explicit);
    }
}

/// The history keeps who signed a version; it does not make it good again.
#[test]
fn a_rollback_to_a_withdrawn_version_is_refused_and_keeps_its_signer_otherwise() {
    let mut acme = Published::new(Some("key"));
    install(&mut acme.ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    let signer = acme.ferro.installed("tool").unwrap().unwrap().signed_by;
    assert!(signer.is_some());
    let plan = acme.ferro.plan_upgrade(&[]).unwrap();
    acme.ferro.install(&plan, &mut Silent).unwrap();
    let formula = std::fs::read(acme.source.join("formulas/tool/tool-1.1.0.toml")).unwrap();
    acme.withdraw("1.1.0");
    acme.update(Some("key"));
    let refused = acme.ferro.plan_rollback(None).unwrap_err().to_string();
    assert!(refused.contains("`acme` withdrew 1.1.0"), "{refused}");
    undo_withdrawal(&acme.source, "tool", Some("1.1.0")).unwrap();
    std::fs::write(acme.source.join("formulas/tool/tool-1.1.0.toml"), formula).unwrap();
    acme.update(Some("key"));
    let undo = acme.ferro.plan_rollback(None).unwrap();
    acme.ferro.rollback(&undo, &mut Silent).unwrap();
    let tool = acme.ferro.installed("tool").unwrap().unwrap();
    assert_eq!((tool.version.as_str(), tool.signed_by), ("1.1.0", signer));
}

/// A formula file is the user's: no registry keeps from putting it back. What one withdrew
/// under this name and version is said.
#[test]
fn a_package_from_a_file_is_put_back_whatever_was_withdrawn() {
    for (what, others) in [("tool", false), ("tool@1.1.0", false), ("tool", true)] {
        let world = World::new();
        let copy = world.dir.path().join("tool.toml");
        let formula = "acme/formulas/tool/tool-1.1.0.toml";
        std::fs::copy(world.paths().registries().join(formula), &copy).unwrap();
        let mut ferro = world.ferro();
        let copy = copy.to_str().unwrap();
        install(&mut ferro, copy, InstallOptions::default()).unwrap();
        drop(ferro);
        world.withdraw(what);
        if others {
            world.publish("other", "tool", "3.0.0", &[]);
        }
        std::fs::remove_dir_all(world.paths().packages().join("tool")).unwrap();
        let mut ferro = world.ferro();
        let check = detail(&ferro, "packages");
        let again = "(reinstall with `ferro install --force tool`)";
        assert!(check.detail.contains(again), "{}", check.detail);
        let plan = plan_of(&ferro, "tool", FORCE).unwrap();
        let [note] = &plan.notes[..] else {
            panic!("{:?}", plan.notes)
        };
        let said = "registry `acme` withdrew its own tool 1.1.0 on ";
        let from = ". This one comes from a formula file";
        assert!(note.starts_with(said) && note.ends_with(from), "{note}");
        ferro
            .apply_fix(&check.action.unwrap(), false, &mut Silent)
            .unwrap();
        let tool = ferro.installed("tool").unwrap().unwrap();
        assert_eq!((&*tool.registry, &*tool.version), ("file", "1.1.0"));
        // The same for the file itself.
        ferro.uninstall("tool", false).unwrap();
        assert_eq!(plan_of(&ferro, copy, FORCE).unwrap().notes, plan.notes);
    }
}

/// What its registry has of it cannot be read: this is said, and no other registry is
/// suggested, withdrawn or not.
#[test]
fn a_withdrawn_package_whose_formula_cannot_be_used_is_not_said_to_have_nothing_else() {
    let world = World::new();
    installed(&world, &[]);
    world.withdraw("tool@1.1.0");
    world.remove("1.0.0");
    let formulas = world.paths().registries().join("acme/formulas/tool");
    std::fs::write(formulas.join("tool-1.1.1.toml"), "nonsense").unwrap();
    world.publish("other", "tool", "3.0.0", &[]);
    let said = "What else there is of it is not known, as the formula of `tool` in `acme` cannot be used (`ferro tap info acme`): `ferro uninstall tool` removes it";
    assert_eq!(world.told().remedy, said);
    let refused = plan_of(&world.ferro(), "tool", FORCE).unwrap_err();
    assert!(!refused.to_string().contains("other/tool"), "{refused}");
}
