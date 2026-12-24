//! Where the checks meet what was withdrawn, and the files that nobody reads.

use std::os::unix::fs::symlink;

use ferro_testkit::publish_tool;

use super::*;
use crate::{WithdrawalRequest, WithdrawalSeverity};

/// `test`, the registry added here, withdraws the only version of `name`.
fn withdraw(world: &World, name: &str, severity: WithdrawalSeverity) {
    withdraw_from(&world.paths().registries().join("test"), name, severity);
}

fn withdraw_from(registry: &Path, name: &str, severity: WithdrawalSeverity) {
    let request = WithdrawalRequest {
        name,
        version: Some("1.0.0"),
        severity,
        reason: "it sends the environment away",
        instead: None,
    };
    crate::withdraw_version(registry, &request).unwrap();
}

fn check(world: &World, file: &Path) -> Vec<FormulaCheck> {
    let mut ferro = world.ferro();
    let files = [file.to_path_buf()];
    ferro
        .check_formulas(&files, &CheckOptions::default(), &mut Silent)
        .unwrap()
}

fn problems(checks: &[FormulaCheck]) -> Vec<String> {
    let all = checks.iter().flat_map(|check| &check.problems);
    all.cloned().collect()
}

/// Whoever adds a registry reads no link in it and no file beyond a megabyte: the check and
/// the signature say so, and read none either.
#[test]
fn what_nobody_would_read_is_refused_by_the_check_and_the_signature() {
    let world = World::new();
    let file = world.write("tool", "", &[], &[]);
    let registry = world.registry();
    let key = world.dir.path().join("key");
    crate::generate_key(&key).unwrap();
    let sign = || crate::sign_registry(&registry, &key, 30);
    let refused = |what: &str| {
        let said = problems(&world.check(&CheckOptions::default()));
        assert!(said.len() == 1 && said[0].contains(what), "{said:?}");
        let error = sign().unwrap_err().to_string();
        assert!(error.contains(what), "{error}");
    };
    let text = std::fs::read_to_string(&file).unwrap();
    let filled = "# more\n".repeat(200_000);
    std::fs::write(&file, format!("{text}{filled}")).unwrap();
    refused("larger than");
    let bumps = bump(&world, std::slice::from_ref(&file), &BumpOptions::default());
    let reason = bumps[0].reason.as_deref().unwrap();
    assert!(bumps[0].status == "error" && reason.contains("larger than"));
    std::fs::write(&file, &text).unwrap();
    let withdrawal = file.with_file_name("0.9.0.withdrawn");
    let said = "schema = 1\nname = \"tool\"\nversion = \"0.9.0\"\ndate = \"2026-01-01\"\nseverity = \"broken\"\nreason = \"it is\"\n";
    std::fs::write(&withdrawal, format!("{said}{filled}")).unwrap();
    refused("larger than");
    std::fs::remove_file(&withdrawal).unwrap();

    // A link of the registry, named itself; and one that no registry has.
    let elsewhere = world.dir.path().join("elsewhere.toml");
    std::fs::write(&elsewhere, &text).unwrap();
    let link = file.with_file_name("link.toml");
    symlink(&elsewhere, &link).unwrap();
    let said = problems(&check(&world, &link));
    assert!(said.len() == 1 && said[0].contains("is a link"), "{said:?}");
    let same = CheckOptions {
        against: Some(registry.display().to_string()),
        ..deep()
    };
    std::fs::rename(&file, world.dir.path().join("aside")).unwrap();
    let against = (world.ferro())
        .check_formulas(std::slice::from_ref(&elsewhere), &same, &mut Silent)
        .unwrap();
    assert!(!against[0].unchanged, "{against:?}");
    std::fs::rename(world.dir.path().join("aside"), &file).unwrap();
    std::fs::remove_file(&link).unwrap();
    let alone = world.dir.path().join("alone.toml");
    symlink(&elsewhere, &alone).unwrap();
    assert!(check(&world, &alone)[0].valid);

    // What says how the registry is maintained, and what it signed.
    for name in ["registry.toml", "ferro-registry.toml"] {
        let settings = world.dir.path().join("settings");
        std::fs::write(&settings, "").unwrap();
        symlink(&settings, registry.join(name)).unwrap();
        let said = problems(&world.check(&CheckOptions::default()));
        assert!(
            said.len() == 1 && said[0].contains(name) && said[0].contains("it is a link"),
            "{said:?}"
        );
        assert_eq!(sign().is_ok(), name == "registry.toml");
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "");
        for file in [name, "ferro-registry.toml", "ferro-registry.sig"] {
            let _ = std::fs::remove_file(registry.join(file));
        }
    }
    // Nor is anything written where a link leads.
    let kept = world.dir.path().join("kept");
    std::fs::write(&kept, "of the user").unwrap();
    symlink(&kept, registry.join("ferro-registry.sig")).unwrap();
    assert!(sign().unwrap_err().to_string().contains("is a link"));
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "of the user");
}

/// The check says of a reason what whoever signs it is told, word for word.
#[test]
fn a_reason_that_cannot_be_signed_does_not_pass_the_check() {
    let world = World::new();
    let file = world.write("tool", "", &[], &[]);
    let key = world.dir.path().join("key");
    crate::generate_key(&key).unwrap();
    let withdrawal = file.with_file_name("0.9.0.withdrawn");
    for (reason, valid) in [
        ("it writes in /etc".to_owned(), true),
        ("run `ferro update` now".to_owned(), false),
        ("the \u{201c}fast\u{201d} mode is wrong".to_owned(), false),
        (
            "the \u{2018}fast\u{2019} mode\u{202e} is wrong".to_owned(),
            false,
        ),
        ("see https://example.org".to_owned(), false),
        ("see example.org/fix".to_owned(), false),
        ("two\nlines".to_owned(), false),
        ("  ".to_owned(), false),
        ("long ".repeat(200), false),
    ] {
        let text = format!(
            "schema = 1\nname = \"tool\"\nversion = \"0.9.0\"\ndate = \"2026-01-01\"\nseverity = \"broken\"\nreason = {reason:?}\n"
        );
        // As TOML writes them.
        let text = text.replace("\\u{202e}", "\\u202e");
        std::fs::write(&withdrawal, text).unwrap();
        let said = problems(&world.check(&CheckOptions::default()));
        let signed = crate::sign_registry(&world.registry(), &key, 30);
        assert_eq!(
            (said.is_empty(), signed.is_ok()),
            (valid, valid),
            "{reason}: {said:?}"
        );
        if let Err(error) = signed {
            let (_, why) = said[0].split_once(".withdrawn: ").unwrap();
            assert!(error.to_string().contains(why), "{error}\n{why}");
        }
        for file in ["ferro-registry.toml", "ferro-registry.sig"] {
            let _ = std::fs::remove_file(world.registry().join(file));
        }
    }
}

/// Neither a registry named with `--with` nor the formula of a file gets a withdrawn version
/// installed or run without a word.
#[test]
fn what_was_withdrawn_is_not_tried_in_silence() {
    let world = World::new();
    for name in ["base", "alone"] {
        publish(&world, name, "echo it ran", &[name]);
    }
    std::fs::remove_dir_all(world.registry()).unwrap();
    world.write("needs", "base", &["base"], &["needs"]);
    let with = CheckOptions {
        with: vec!["test".to_owned()],
        ..run()
    };
    let checks = world.check(&with);
    assert!(checks[0].valid && checks[0].tests.as_ref().unwrap().notes.is_empty());
    withdraw(&world, "base", WithdrawalSeverity::Dangerous);
    let checks = world.check(&with);
    let said = problems(&checks);
    assert!(checks[0].tests.is_none(), "{checks:?}");
    assert!(
        said.len() == 1
            && said[0].contains("registry `test` withdrew")
            && said[0].contains("it sends the environment away"),
        "{said:?}"
    );
    // Without it, it is not said to have what it withdrew.
    let said = problems(&world.check(&run()));
    assert!(said.len() == 1 && !said[0].contains("--with"), "{said:?}");

    // The registry that is checked withdraws what one of its packages needs.
    world.write("base", "echo base", &[], &["base"]);
    assert!(problems(&world.check(&run())).is_empty());
    withdraw_from(&world.registry(), "base", WithdrawalSeverity::Broken);
    let said = problems(&world.check(&run()));
    assert!(
        said.len() == 1 && said[0].contains("cannot be installed: it needs base"),
        "{said:?}"
    );
    assert!(said[0].contains("withdrew 1.0.0 on "), "{said:?}");

    // The same version from a file: it is another one, and is said to have its number.
    let file = world.paths().registries();
    let file = file.join("test/formulas/alone/formula.toml");
    let alone = world.dir.path().join("alone.toml");
    std::fs::copy(&file, &alone).unwrap();
    withdraw(&world, "alone", WithdrawalSeverity::Dangerous);
    let checks = (world.ferro())
        .check_formulas(std::slice::from_ref(&alone), &with, &mut Silent)
        .unwrap();
    let tests = checks[0].tests.as_ref().unwrap();
    assert_eq!(tests.tests[0].said, "it ran");
    assert!(
        tests.notes.len() == 1
            && tests.notes[0].contains("registry `test` withdrew its own alone 1.0.0"),
        "{tests:?}"
    );
}

/// A registry that is added and set aside is not said not to be there.
#[test]
fn a_registry_that_is_not_used_is_not_said_to_be_unknown() {
    let world = World::new();
    let file = world.write("tool", "echo tool", &[], &["tool"]);
    publish(&world, "base", "echo base", &["base"]);
    let registry = world.paths().registries().join("test");
    std::fs::write(registry.join("ferro-registry.toml"), "changed").unwrap();
    let mut config = world.ferro().config().clone();
    config.security.require_signatures = true;
    config.save(&world.paths().config_file()).unwrap();
    let mut ferro = world.ferro();
    let with = CheckOptions {
        with: vec!["test".to_owned()],
        ..run()
    };
    let refused = ferro.check_formulas(&[file], &with, &mut Silent);
    let error = refused.unwrap_err().to_string();
    assert!(
        error.starts_with("registry `test` is not used: "),
        "{error}"
    );
}

/// `ferro verify --run`: what is dangerous is not run, nor what needs it, and what is broken
/// is run with a word.
#[test]
fn a_dangerous_version_is_not_run_nor_what_needs_it() {
    let world = World::new();
    for name in ["base", "good", "old"] {
        publish(&world, name, &format!("echo {name}"), &[name]);
    }
    let file = world.write("needs", "base", &["base"], &["needs"]);
    let to = world.paths().registries().join("test/formulas/needs");
    std::fs::create_dir_all(&to).unwrap();
    std::fs::rename(file, to.join("formula.toml")).unwrap();
    let mut ferro = world.ferro();
    let names = ["good", "needs", "old"].map(|name| Target::parse(name).unwrap());
    let plan = ferro
        .plan_install(&names, InstallOptions::default())
        .unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    assert!(verify(&mut ferro, &[]).iter().all(PackageTests::passed));
    drop(ferro);
    withdraw(&world, "base", WithdrawalSeverity::Dangerous);
    withdraw(&world, "old", WithdrawalSeverity::Broken);
    let mut ferro = world.ferro();
    let all = verify(&mut ferro, &[]);
    let of = |name: &str| all.iter().find(|tests| tests.name == name).unwrap();
    for (name, start) in [
        ("base", "registry `test` withdrew 1.0.0 on "),
        (
            "needs",
            "it needs base 1.0.0, and registry `test` withdrew ",
        ),
    ] {
        let tests = of(name);
        assert!(tests.tests.is_empty() && !tests.passed(), "{tests:?}");
        assert!(tests.withdrawn && !tests.changed);
        assert!(
            tests.not_run.as_deref().unwrap().starts_with(start),
            "{tests:?}"
        );
    }
    let old = of("old");
    assert!(old.passed() && old.tests[0].said == "old", "{old:?}");
    assert!(old.notes[0].contains("withdrew 1.0.0 on ") && old.notes[0].contains("as broken"));
    assert!(of("good").passed() && of("good").notes.is_empty());
    // Named alone, it is told of what it needs all the same.
    let tests = verify(&mut ferro, &["needs"]);
    assert!(tests.len() == 1 && tests[0].withdrawn, "{tests:?}");
}

/// The formula written again was the only one with its version: a withdrawal that advised it
/// would keep the registry from being signed.
#[test]
fn a_withdrawal_advises_the_version_that_a_bump_wrote_in_place() {
    let world = World::new();
    release(&world, "tool", "echo tool 1.6.0");
    release(&world, "beside", "echo beside 1.6.0");
    let mut files = Vec::new();
    for (name, file) in [("tool", "tool.toml"), ("beside", "beside-1.5.0.toml")] {
        older(&world, name, "1.4.0", "old.toml");
        files.push(older(&world, name, "1.5.0", file));
        let request = WithdrawalRequest {
            name,
            version: Some("1.4.0"),
            severity: WithdrawalSeverity::Broken,
            reason: "it does not start",
            instead: Some("1.5"),
        };
        crate::withdraw_version(&world.registry(), &request).unwrap();
    }
    let bumps = bump(&world, &[world.registry()], &BumpOptions::default());
    assert_eq!(
        statuses(&bumps),
        [("beside", "updated"), ("tool", "updated")]
    );
    let note = |name: &str| bumps.iter().find(|b| b.name == name).unwrap().note.clone();
    assert_eq!(
        note("tool").as_deref(),
        Some("formulas/tool/1.4.0.withdrawn advised 1.5.0: 1.6.0 now")
    );
    // The version advised is still there, in its own file.
    assert_eq!(note("beside"), None);
    assert_eq!(
        problems(&check(&world, &world.registry())),
        Vec::<String>::new()
    );
    let advised = |name: &str| {
        let withdrawn = world
            .registry()
            .join(format!("formulas/{name}/1.4.0.withdrawn"));
        let text = std::fs::read_to_string(withdrawn).unwrap();
        crate::Withdrawal::read(&text).unwrap().instead.unwrap()
    };
    assert_eq!([advised("tool"), advised("beside")], ["1.6.0", "1.5"]);
}

/// Who needed what goes is told to the one who withdraws it, only when nothing is left.
#[test]
fn a_withdrawal_names_the_packages_that_nothing_answers_any_more() {
    let world = World::new();
    let registries = world.paths().registries();
    let publish = |name: &str, version: &str, needs: &[&str]| {
        publish_tool(&world.server, &registries, "test", name, version, needs);
    };
    publish("base", "1.0.0", &[]);
    publish("base", "2.0.0", &[]);
    publish("any", "1.0.0", &["base"]);
    publish("first", "1.0.0", &["base <2"]);
    publish("alone", "1.0.0", &[]);
    let withdraw = |version: Option<&str>| {
        let request = WithdrawalRequest {
            name: "base",
            version,
            severity: WithdrawalSeverity::Broken,
            reason: "it does not start",
            instead: None,
        };
        let done = crate::withdraw_version(&registries.join("test"), &request);
        done.unwrap().needed_by
    };
    assert_eq!(withdraw(Some("1.0.0")), ["first 1.0.0"]);
    assert_eq!(withdraw(None), ["any 1.0.0", "first 1.0.0"]);
    // Their formulas were deleted before.
    publish("late", "1.0.0", &["gone >=2"]);
    let withdraw = |version: Option<&str>| {
        let request = WithdrawalRequest {
            name: "gone",
            version,
            severity: WithdrawalSeverity::Broken,
            reason: "it does not start",
            instead: None,
        };
        let done = crate::withdraw_version(&registries.join("test"), &request);
        done.unwrap().needed_by
    };
    assert!(withdraw(Some("1.0.0")).is_empty());
    assert_eq!(withdraw(Some("2.0.0")), ["late 1.0.0"]);
    assert_eq!(withdraw(None), ["late 1.0.0"]);
}

/// A registry that has the package, but no version that fits, is not one to add.
#[test]
fn only_a_registry_that_has_the_version_needed_is_advised() {
    let world = World::new();
    let registries = world.paths().registries();
    for (registry, version) in [("test", "1.0.0"), ("newer", "3.0.0")] {
        publish_tool(&world.server, &registries, registry, "base", version, &[]);
    }
    std::fs::remove_dir_all(world.registry()).ok();
    let said = |needs: &str| {
        let file = world.write("needs", "base", &[needs], &["needs"]);
        let check = world.check(&run()).remove(0);
        std::fs::remove_file(file).unwrap();
        let why = check.tests.and_then(|tests| tests.not_run);
        (
            check.valid,
            why.unwrap_or_else(|| check.problems.join("; ")),
        )
    };
    let (valid, why) = said("base >=3");
    assert!(
        valid && why.contains("`newer` has it here (--with newer uses it)"),
        "{why}"
    );
    let (valid, why) = said("base");
    assert!(
        valid && why.contains("`newer`, `test` have it here: name one"),
        "{why}"
    );
    // Withdrawn, the only version that would do: the reason, from the one that has it.
    let request = WithdrawalRequest {
        name: "base",
        version: Some("4.0.0"),
        severity: WithdrawalSeverity::Broken,
        reason: "it does not start",
        instead: None,
    };
    crate::withdraw_version(&registries.join("newer"), &request).unwrap();
    let (valid, why) = said("base >=4");
    assert!(
        !valid && why.contains("registry `newer` withdrew 4.0.0") && !why.contains("--with"),
        "{why}"
    );
    let (valid, why) = said("base >=5");
    assert!(
        !valid && why.contains("no version that fits") && !why.contains("--with"),
        "{why}"
    );
}

/// What another package further down asks of it counts too.
#[test]
fn a_registry_is_advised_only_if_it_answers_all_that_need_it() {
    let world = World::new();
    let registries = world.paths().registries();
    for (registry, version) in [("test", "1.0.0"), ("newer", "3.0.0")] {
        publish_tool(&world.server, &registries, registry, "base", version, &[]);
    }
    world.write("plug", "plug", &["base >=3"], &["plug"]);
    let file = world.write("needs", "needs", &["base", "plug"], &["needs"]);
    let checks = world.check(&run());
    let shown = file.display().to_string();
    let check = checks.iter().find(|c| c.file == shown).unwrap();
    let why = check.tests.as_ref().unwrap().not_run.clone().unwrap();
    assert!(check.valid && why.contains("--with newer uses it"), "{why}");
}
