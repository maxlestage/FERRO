//! What the rules of a policy mean for the packages of FERRO's registries.

use super::*;

/// The packages of the Homebrew this machine may have are not looked at.
fn alone(world: &World) -> Ferro {
    let mut ferro = world.ferro();
    ferro.set_config("homebrew.enabled", "false").unwrap();
    ferro
}

fn rule(ferro: &mut Ferro, text: &str) {
    let policy = Policy::parse(text, "test").unwrap();
    ferro.policy_apply(&policy).unwrap();
}

fn refused(ferro: &Ferro, name: &str) -> String {
    let plan = ferro.plan_install(&targets(&[name]), InstallOptions::default());
    plan.unwrap_err().to_string()
}

fn planned(ferro: &Ferro, name: &str) -> Vec<String> {
    let plan = ferro.plan_install(&targets(&[name]), InstallOptions::default());
    let steps = plan.unwrap().steps.into_iter();
    steps
        .map(|s| format!("{} {}", s.formula.package.name, s.formula.package.version))
        .collect()
}

/// What breaks the policy in force: name, version and reason.
fn broken(ferro: &Ferro) -> Vec<(String, String, String)> {
    let all = ferro.policy_violations(None).unwrap().into_iter();
    all.map(|v| (v.package, v.version, v.reason)).collect()
}

#[test]
fn versions_are_refused_as_they_are_written() {
    let world = World::new();
    world.publish("beta", "2.0.0-rc.1", &[]);
    world.publish("tool", "1.0.0", &[]);
    world.publish("tool", "1.0.1", &[]);
    world.publish("py", "3.12.4", &[]);
    world.publish("py", "3.14.2", &[]);
    world.publish("dated", "2026-12-03", &[]);
    let mut ferro = alone(&world);
    install(&mut ferro, &["beta"], InstallOptions::default()).unwrap();

    // A release that is not out yet is before it.
    rule(&mut ferro, "[versions]\ndeny = [\"beta <3\"]\n");
    let told = broken(&ferro);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].2.contains("(`beta <3`)"), "{told:?}");
    ferro.uninstall("beta", false).unwrap();
    assert!(refused(&ferro, "beta").contains("beta 2.0.0-rc.1 is denied by"));

    // The version that repairs is not the one refused.
    rule(
        &mut ferro,
        "[versions]\ndeny = [\"tool@1.0.0\", \"py@3.12\"]\n",
    );
    assert_eq!(planned(&ferro, "tool"), ["tool 1.0.1"]);
    assert!(refused(&ferro, "tool@1.0.0").contains("(`tool@1.0.0`)"));
    assert_eq!(planned(&ferro, "py"), ["py 3.14.2"]);
    assert!(refused(&ferro, "py@3.12").contains("(`py@3.12`)"));

    // A date is no pre-release.
    rule(&mut ferro, "[versions]\nallow_prerelease = false\n");
    assert_eq!(planned(&ferro, "dated"), ["dated 2026-12-03"]);
    assert!(refused(&ferro, "beta").contains("2.0.0-rc.1 is a pre-release"));
}

#[test]
fn a_rule_can_name_the_registry() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    let mut ferro = alone(&world);
    rule(
        &mut ferro,
        "[packages]\nallow = [\"test/tool\", \"company/*\"]\n",
    );
    assert_eq!(planned(&ferro, "tool"), ["tool 1.0.0"]);
    assert!(refused(&ferro, "other").contains("other is not in `packages.allow` of"));
    rule(
        &mut ferro,
        "[packages]\nallow = [\"test/*\"]\ndeny = [\"test/ot*\", \"official/tool\"]\n",
    );
    assert_eq!(planned(&ferro, "tool"), ["tool 1.0.0"]);
    assert!(refused(&ferro, "other").contains("(`test/ot*`)"));
}

const APP_ALONE: &str = "[packages]\nallow = [\"app\"]\n";
const APP_AND_NEEDS: &str = "[packages]\nallow = [\"app\"]\nallow_needed = true\n";

#[test]
fn what_an_allowed_package_needs_can_come_with_it() {
    let world = World::new();
    world.publish("app", "1.0.0", &["lib9"]);
    world.publish("lib9", "1.0.0", &["base"]);
    world.publish("base", "1.0.0", &[]);
    let mut ferro = alone(&world);

    // Not by itself: the refusal names who needs it, and the line that lets it in.
    rule(&mut ferro, APP_ALONE);
    let file = ferro.policy_file().display().to_string();
    assert_eq!(
        refused(&ferro, "app"),
        format!(
            "app cannot be installed: it needs base, and base is not in `packages.allow` of the \
             policy {file}; `allow_needed = true` under `[packages]` lets in what the packages \
             asked for need"
        )
    );
    let beside = ferro.plan_side_by_side("app@1.0.0").unwrap();
    let without = "app 1.0.0 is installed without lib9: lib9 cannot be installed: it needs base, ";
    assert!(beside.notes[0].starts_with(without), "{beside:?}");

    rule(&mut ferro, APP_AND_NEEDS);
    assert_eq!(
        planned(&ferro, "app"),
        ["base 1.0.0", "lib9 1.0.0", "app 1.0.0"]
    );
    assert_eq!(ferro.plan_side_by_side("app@1.0.0").unwrap().steps.len(), 3);
    // Nobody can ask for it.
    assert_eq!(
        refused(&ferro, "lib9"),
        format!("lib9 cannot be installed: lib9 is not in `packages.allow` of the policy {file}")
    );
    // What is denied is, whatever needs it.
    let denied = format!("{APP_AND_NEEDS}deny = [\"base\"]\n");
    rule(&mut ferro, &denied);
    assert!(refused(&ferro, "app").contains("it needs base, and base is denied by"));

    // Once there, it does not become one asked for.
    rule(&mut ferro, APP_AND_NEEDS);
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    assert_eq!(broken(&ferro), []);
    for said in [
        refused(&ferro, "lib9"),
        ferro.ask_for("lib9").unwrap_err().to_string(),
    ] {
        assert!(said.contains("it is here because others need it"), "{said}");
    }
    assert!(!ferro.installed("lib9").unwrap().unwrap().explicit);

    // It is upgraded, put back and repaired for what it is.
    world.publish("lib9", "1.1.0", &["base"]);
    drop(ferro);
    let mut ferro = alone(&world);
    let upgrade = ferro.plan_upgrade(&[]).unwrap();
    ferro.install(&upgrade, &mut Silent).unwrap();
    let last = ferro.plan_rollback(None).unwrap();
    ferro.rollback(&last, &mut Silent).unwrap();
    assert_eq!(ferro.installed("lib9").unwrap().unwrap().version, "1.0.0");
    let again = crate::Fix::Reinstall(vec!["lib9".to_owned()]);
    ferro.apply_fix(&again, false, &mut Silent).unwrap();
    ferro.uninstall("lib9", true).unwrap();
    let missing = crate::Fix::InstallMissing(vec!["lib9".to_owned()]);
    ferro.apply_fix(&missing, false, &mut Silent).unwrap();
    assert!(!ferro.installed("lib9").unwrap().unwrap().explicit);
    assert_eq!(broken(&ferro), []);
}

#[test]
fn a_bundle_does_not_get_round_the_list() {
    let world = World::new();
    world.publish("app", "1.0.0", &["lib9"]);
    world.publish("lib9", "1.0.0", &[]);
    world.publish("stray", "1.0.0", &[]);
    let mut here = alone(&world);
    install(&mut here, &["app", "stray"], InstallOptions::default()).unwrap();
    let mut bundle = here.bundle_export().unwrap();
    for package in &mut bundle.packages {
        package.formula = here.installed(&package.name).unwrap().unwrap().formula;
    }
    let ferro = |name: &str| {
        let mut ferro = Ferro::open(Paths::at(world.dir.path().join(name))).unwrap();
        ferro.set_config("homebrew.enabled", "false").unwrap();
        rule(&mut ferro, APP_AND_NEEDS);
        ferro
    };
    let there = ferro("there");
    let refused = |bundle: &Bundle| there.plan_bundle(bundle).unwrap_err().to_string();
    assert!(refused(&bundle).starts_with("stray cannot be installed: "));
    // Said to be a dependency, which nothing in it has.
    let stray = bundle.packages.iter_mut().find(|p| p.name == "stray");
    stray.unwrap().explicit = false;
    assert!(refused(&bundle).starts_with("stray cannot be installed: "));
    bundle.packages.retain(|p| p.name != "stray");
    let plan = there.plan_bundle(&bundle).unwrap();
    assert_eq!(names(&plan), [("lib9", false), ("app", true)]);
}
