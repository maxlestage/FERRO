//! What the rules of a policy mean for the packages of FERRO's registries, and what a check
//! of what is installed sees.

use super::*;

/// The packages of the Homebrew this machine may have are not looked at.
pub(super) fn alone(world: &World) -> Ferro {
    let mut ferro = world.ferro();
    ferro.set_config("homebrew.enabled", "false").unwrap();
    ferro
}

pub(super) fn rule(ferro: &mut Ferro, text: &str) {
    let policy = Policy::parse(text, "test").unwrap();
    ferro.policy_apply(&policy).unwrap();
}

pub(super) fn refused(ferro: &Ferro, name: &str) -> String {
    let plan = ferro.plan_install(&targets(&[name]), InstallOptions::default());
    plan.unwrap_err().to_string()
}

pub(super) fn planned(ferro: &Ferro, name: &str) -> Vec<String> {
    let plan = ferro.plan_install(&targets(&[name]), InstallOptions::default());
    let steps = plan.unwrap().steps.into_iter();
    steps
        .map(|s| format!("{} {}", s.formula.package.name, s.formula.package.version))
        .collect()
}

/// What breaks the policy in force: name, version and reason.
pub(super) fn broken(ferro: &Ferro) -> Vec<(String, String, String)> {
    let check = ferro.policy_check(None).unwrap();
    assert!(check.not_judged.is_empty(), "{check:?}");
    let all = check.violations.into_iter();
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
    world.publish("next", "2.0.0-next.1", &[]);
    drop(ferro);
    let ferro = alone(&world);
    assert!(refused(&ferro, "next").contains("2.0.0-next.1 is a pre-release"));
}

#[test]
fn a_version_with_a_comma_is_refused_with_what_to_write() {
    let text = "[versions]\ndeny = [\"font@3.0.1,d916271\"]\n";
    let said = Policy::parse(text, "test").unwrap_err().to_string();
    for expected in ["line 2", "`font@3.0.1,d916271`", "write `font@3.0.1`"] {
        assert!(said.contains(expected), "{said}");
    }
}

/// A file to check first is that of somebody else: its refusal is not to look like a success.
#[test]
fn what_a_policy_holds_does_not_command_the_terminal() {
    let hidden = "\\u001b[1A\\u001b[2K\\n\\u001b[32mvalid\\u001b[8m";
    for text in [
        format!("\"{hidden}\" = 1\n"),
        format!("[platforms]\nos = [\"{hidden}\"]\n"),
        format!("[platforms]\narch = [\"{hidden}\"]\n"),
        format!("[services]\nhardening = \"{hidden}\"\n"),
        format!("[versions]\ndeny = [\"{hidden}\"]\n"),
    ] {
        let said = Policy::parse(&text, "test").unwrap_err().to_string();
        assert!(!said.contains(char::is_control), "{said:?}");
        assert!(said.contains("[32mvalid"), "{said:?}");
    }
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

    // The one of another registry is allowed: it is not enough to say that `tool` is not.
    rule(
        &mut ferro,
        "[packages]\nallow = [\"tools\", \"company/*\", \"homebrew/tool\"]\n",
    );
    let named = ferro.policy_file().display().to_string();
    assert_eq!(
        refused(&ferro, "tool"),
        format!(
            "tool cannot be installed: test/tool is not in `packages.allow` of the policy {named}, \
             which has `homebrew/tool` (`ferro install homebrew/tool`)"
        )
    );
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

/// Whether something needs a package is known with the formulas, which can be in the registry
/// to add: a bundle that is refused leaves none behind it, and says so before when it can.
#[test]
fn a_refused_bundle_leaves_no_registry() {
    let world = World::new();
    let root = world.dir.path();
    let publish = |name: &str, needs: &[&str]| {
        publish_tool(&world.server, root, "other", name, "1.0.0", needs);
    };
    publish("app", &["lib9"]);
    publish("lib9", &[]);
    publish("stray", &[]);
    let mut here = alone(&world);
    let source = root.join("other").display().to_string();
    here.tap_add("other", &source, None).unwrap();
    install(&mut here, &["app", "stray"], InstallOptions::default()).unwrap();
    let mut all = here.bundle_export().unwrap();
    for package in &mut all.packages {
        package.explicit = package.name == "app";
    }
    let only = |names: &[&str]| {
        let mut bundle = all.clone();
        bundle.packages.retain(|p| names.contains(&&*p.name));
        bundle
    };
    let mut there = Ferro::open(Paths::at(root.join("there"))).unwrap();
    there.set_config("homebrew.enabled", "false").unwrap();
    rule(&mut there, APP_AND_NEEDS);
    let list = |ferro: &Ferro| ferro.taps().unwrap().len();
    let before = list(&there);
    // Nothing else is in it: nothing can need it.
    let error = there.bundle_taps_missing(&only(&["stray"])).unwrap_err();
    assert!(error.to_string().starts_with("stray cannot be installed: "));
    for bundle in [only(&["stray"]), all.clone()] {
        for error in [
            there.bundle_add_taps(&bundle).unwrap_err(),
            there.bundle_sync(&bundle, false, &mut Silent).unwrap_err(),
        ] {
            let said = error.to_string();
            assert!(said.starts_with("stray cannot be installed: "), "{said}");
            assert_eq!(list(&there), before);
            assert!(!there.registries.has("other"));
        }
    }
    let good = only(&["app", "lib9"]);
    // Nor the one whose packages have not the attestation that is required.
    let attested = "[security]\nrequire_attestation = true\n";
    rule(&mut there, attested);
    for error in [
        there.bundle_add_taps(&good).unwrap_err(),
        there.bundle_sync(&good, false, &mut Silent).unwrap_err(),
    ] {
        assert!(matches!(error, Error::NotAttested { .. }), "{error}");
        assert_eq!(list(&there), before);
    }
    rule(&mut there, APP_AND_NEEDS);
    let synced = there.bundle_sync(&good, false, &mut Silent).unwrap();
    assert_eq!((synced.taps_added.len(), synced.installed.len()), (1, 2));
}

/// The last entry would say that it is only needed, and the first that it was asked for.
#[test]
fn a_bundle_names_a_package_once() {
    let entry = |name: &str, explicit: bool| {
        format!(
            "[[package]]\nname = \"{name}\"\nversion = \"1.0.0\"\nregistry = \"test\"\n\
             explicit = {explicit}\nformula_sha256 = \"\"\n"
        )
    };
    let read = |entries: &[String]| {
        let text = format!("schema = 1\ncreated = \"2026-12-24\"\n{}", entries.concat());
        Bundle::parse(&text, "test").map_err(|error| error.to_string())
    };
    let (asked, needed) = (entry("evil", true), entry("evil", false));
    let app = entry("app", true);
    assert!(read(&[app.clone(), asked.clone()]).is_ok());
    for entries in [
        [asked.clone(), app.clone(), needed.clone()],
        [needed, app, asked],
    ] {
        let said = read(&entries).unwrap_err();
        assert!(said.contains("evil is in it twice"), "{said}");
    }
}

#[test]
fn a_check_sees_all_that_is_here() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("tool", "2.0.0", &[]);
    world.publish("old", "1.0.0", &[]);
    let mut ferro = alone(&world);
    install(
        &mut ferro,
        &["tool@2.0.0", "old"],
        InstallOptions::default(),
    )
    .unwrap();
    let beside = ferro.plan_side_by_side("tool@1.0.0").unwrap();
    ferro.install_side_by_side(&beside, &mut Silent).unwrap();

    // A version kept beside.
    rule(&mut ferro, "[versions]\ndeny = [\"tool <2\"]\n");
    let told = broken(&ferro);
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!((&*told[0].0, &*told[0].1), ("tool", "1.0.0"));
    assert!(told[0].2.starts_with("kept beside the version in use: "));
    let audit = &ferro.audit(&["tool".to_owned()]).unwrap()[0];
    let noted = "1.0.0, kept beside it, is no longer allowed: ";
    assert!(
        audit.notes.iter().any(|n| n.starts_with(noted)),
        "{audit:?}"
    );

    // The attestation that none of them has.
    rule(&mut ferro, "[security]\nrequire_attestation = true\n");
    let told = broken(&ferro);
    assert_eq!(told.len(), 3, "{told:?}");
    assert!(
        told.iter()
            .all(|t| t.2.contains("without a verified build attestation"))
    );
    let doctor = ferro
        .doctor()
        .into_iter()
        .find(|c| c.name == "policy")
        .unwrap();
    assert_eq!(doctor.status, Status::Warning);

    // One that FERRO 0.3 installed, without its formula.
    let package = ferro.installed("old").unwrap().unwrap();
    let bare = InstalledPackage {
        formula: None,
        ..package
    };
    ferro.db.record_installed(&bare).unwrap();
    rule(&mut ferro, "[packages]\ndeny = [\"old\"]\n");
    assert_eq!(broken(&ferro).len(), 1);
    let audit = &ferro.audit(&["old".to_owned()]).unwrap()[0];
    assert!(
        audit
            .notes
            .iter()
            .any(|n| n.starts_with("no longer allowed: ")),
        "{audit:?}"
    );
}

/// Another command may have changed the policy between a plan and its beginning: it is the one
/// of the file that holds, and nothing has changed when it refuses.
#[test]
fn a_policy_changed_since_the_plan_is_asked_again() {
    changed_since_the_plan(Paths::policy_file);
}

/// The same of the one of the machine.
#[test]
fn a_policy_of_the_machine_changed_since_the_plan_is_asked_again() {
    changed_since_the_plan(|paths| paths.machine_policy.clone().unwrap());
}

fn changed_since_the_plan(of: impl Fn(&Paths) -> PathBuf) {
    let world = World::new();
    let registries = world.paths().registries();
    world.publish("lib9", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["lib9"]);
    world.publish("tool", "1.0.0", &[]);
    world.publish("tool", "1.1.0", &["lib9"]);
    ferro_testkit::publish_source_tool(&world.server, &registries, "test", "made", "1.0.0");
    let file = of(&world.paths());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let another = |text: &str| std::fs::write(&file, text).unwrap();
    let forget = || std::fs::remove_file(&file).unwrap();
    let refused = |error: Error, why: &str| {
        let said = error.to_string();
        assert!(said.contains(why), "{said}");
    };
    let mut ferro = alone(&world);
    accept_builds_here(&mut ferro);
    install(&mut ferro, &["tool@1.0"], InstallOptions::default()).unwrap();
    drop(ferro);

    let lib9 = "[packages]\ndeny = [\"lib9\"]\n";
    for (text, why) in [
        (lib9, "lib9 is denied by"),
        ("[packages]\ndeny = [\"app\"]\n", "app is denied by"),
        ("[packages\n", "policy.toml"),
    ] {
        let mut ferro = alone(&world);
        let options = InstallOptions::default();
        let plan = ferro.plan_install(&targets(&["app"]), options).unwrap();
        another(text);
        refused(ferro.install(&plan, &mut Silent).unwrap_err(), why);
        assert_eq!(ferro.list().unwrap().len(), 1);
        forget();
    }
    // The version asked for, or what it needs: not even that one is installed.
    for (text, why) in [
        (lib9, "lib9 is denied by"),
        (
            "[versions]\ndeny = [\"tool 1.1\"]\n",
            "tool 1.1.0 is denied by",
        ),
    ] {
        let mut ferro = alone(&world);
        let plan = ferro.plan_side_by_side("tool@1.1").unwrap();
        another(text);
        let error = ferro.install_side_by_side(&plan, &mut Silent).unwrap_err();
        refused(error, why);
        assert!(ferro.db.kept_versions("tool").unwrap().is_empty());
        assert_eq!(ferro.list().unwrap().len(), 1);
        forget();
    }

    let mut ferro = alone(&world);
    ferro.uninstall("tool", false).unwrap();
    drop(ferro);
    let mut ferro = alone(&world);
    let back = ferro.plan_rollback(None).unwrap();
    another("[packages]\ndeny = [\"tool\"]\n");
    let error = ferro.rollback(&back, &mut Silent).map(drop).unwrap_err();
    refused(error, "tool is denied by");
    assert!(ferro.list().unwrap().is_empty());
    forget();
    drop(ferro);

    let mut ferro = alone(&world);
    let subject = ferro.subject(&Target::parse("made").unwrap()).unwrap();
    another("[builds]\nallow = false\n");
    let error = ferro
        .reproduce(&subject, &mut Silent)
        .map(drop)
        .unwrap_err();
    refused(error, "builds from source");
    forget();
    drop(ferro);

    // Nor does what others needed become one that is asked for.
    let mut ferro = alone(&world);
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    drop(ferro);
    let mut ferro = alone(&world);
    let both = targets(&["lib9", "tool"]);
    let plan = ferro
        .plan_install(&both, InstallOptions::default())
        .unwrap();
    assert_eq!(plan.now_asked, ["lib9"]);
    another("[packages]\nallow_needed = true\nallow = [\"app\", \"tool\"]\n");
    refused(
        ferro.install(&plan, &mut Silent).unwrap_err(),
        "it is here because others need it",
    );
    assert!(ferro.db.installed("tool").unwrap().is_none());
    assert!(!ferro.db.installed("lib9").unwrap().unwrap().explicit);
    forget();
    ferro.uninstall("app", false).unwrap();
    ferro.uninstall("lib9", false).unwrap();
    drop(ferro);

    // One that lets it in again needs no other plan, and one that says the same changes
    // nothing.
    another("[packages]\nallow_needed = true\nallow = [\"app\"]\n");
    let mut ferro = alone(&world);
    let plan = |ferro: &Ferro| ferro.plan_install(&targets(&["app"]), InstallOptions::default());
    let made = plan(&ferro).unwrap();
    another("[packages]\nallow_needed = true\nallow = [\"app\", \"tool\"]\n");
    ferro.install(&made, &mut Silent).unwrap();
    assert_eq!(ferro.list().unwrap().len(), 2);
}

/// Upgrading all brings what can be: what the policy refuses stays, with what cannot go
/// without it, and is told of.
#[test]
fn what_the_policy_refuses_does_not_keep_the_other_upgrades_back() {
    let world = World::new();
    for (name, needs) in [
        ("tool", &[][..]),
        ("good", &[]),
        ("lib9", &[]),
        ("app", &["lib9"]),
        ("fresh", &[]),
        ("calm", &[]),
    ] {
        world.publish(name, "1.0.0", needs);
    }
    let mut ferro = alone(&world);
    let all = ["tool", "good", "app", "fresh", "calm"];
    install(&mut ferro, &all, InstallOptions::default()).unwrap();
    drop(ferro);
    world.publish("tool", "2.0.0", &[]);
    world.publish("good", "2.0.0", &["added"]);
    world.publish("added", "1.0.0", &[]);
    world.publish("lib9", "2.0.0", &[]);
    world.publish("app", "2.0.0", &["lib9 >=2"]);
    world.publish("fresh", "2.0.0", &["bad"]);
    world.publish("bad", "1.0.0", &[]);
    let mut ferro = alone(&world);
    let rules = "[versions]\ndeny = [\"tool@2.0.0\", \"lib9 >=2\"]\n[packages]\ndeny = [\"bad\"]\n";
    rule(&mut ferro, rules);
    let plan = ferro.plan_upgrade(&[]).unwrap();
    let steps = plan.steps.iter().map(|s| s.formula.package.name.as_str());
    assert_eq!(steps.collect::<Vec<_>>(), ["added", "good"]);
    assert_eq!(plan.up_to_date, ["calm"]);
    for told in [
        "tool stays as it is: tool 2.0.0 is denied by",
        "lib9 stays as it is: lib9 2.0.0 is denied by",
        "app stays as it is: it needs lib9, and lib9 2.0.0 is denied by",
        "fresh stays as it is: it needs bad, and bad is denied by",
    ] {
        let found = plan.notes.iter().filter(|note| note.starts_with(told));
        assert_eq!(found.count(), 1, "{told}: {:?}", plan.notes);
    }
    assert_eq!(plan.notes.len(), 4);
    let impact = ferro
        .upgrade_impact(&[], &crate::CaskOptions::default())
        .unwrap();
    let held = impact
        .held
        .iter()
        .find(|held| held.package == "tool")
        .unwrap();
    assert!(held.unusable.as_ref().unwrap().contains("denied by"));
    ferro.install(&plan, &mut Silent).unwrap();
    let here = ferro.list().unwrap().into_iter();
    let here: Vec<String> = here.map(|p| format!("{} {}", p.name, p.version)).collect();
    assert_eq!(
        here,
        [
            "added 1.0.0",
            "app 1.0.0",
            "calm 1.0.0",
            "fresh 1.0.0",
            "good 2.0.0",
            "lib9 1.0.0",
            "tool 1.0.0"
        ]
    );
    // By its name, it is refused.
    for name in ["tool", "app", "fresh"] {
        assert!(matches!(
            ferro.plan_upgrade(&[name.to_owned()]),
            Err(Error::Policy { .. })
        ));
    }
    let nothing = ferro.plan_upgrade(&[]).unwrap();
    assert!(nothing.steps.is_empty() && nothing.notes.len() == 4);
    assert_eq!(nothing.up_to_date, ["added", "calm", "good"]);
}
