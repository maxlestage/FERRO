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
