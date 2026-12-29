//! What a policy asks of the packages and the applications of Homebrew, and what a check of
//! what is installed sees of them.

use ferro_brew::cask::CaskEntry;
use serde_json::json;

use super::graph::{font, publish_all};
use super::*;
use crate::{CaskOptions, Policy, Status};

fn rule(ferro: &mut Ferro, text: &str) {
    let policy = Policy::parse(text, "test").unwrap();
    ferro.policy_apply(&policy).unwrap();
}

fn planned(ferro: &Ferro, name: &str) -> Result<Vec<String>, String> {
    let plan = ferro.brew_plan(&owned(&[name]), Mode::Install);
    let plan = plan.map_err(|error| error.to_string())?;
    Ok(plan.steps.into_iter().map(|s| s.formula.name).collect())
}

fn application(ferro: &Ferro, name: &str) -> Result<usize, String> {
    let plan = ferro.cask_plan(&owned(&[name]), Mode::Install, &CaskOptions::default());
    let plan = plan.map_err(|error| error.to_string())?;
    Ok(plan.packages.steps.len() + plan.steps.len())
}

fn denied(said: Result<impl std::fmt::Debug, String>, why: &str) {
    let said = said.unwrap_err();
    assert!(said.contains(why), "{said}");
}

#[test]
fn a_rule_means_the_same_for_the_packages_of_homebrew() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let versions = [
        ("argtable3", "3.3.1_1"),
        ("ca-certificates", "2026-12-03"),
        ("node", "25.2.1"),
        ("node@22", "22.22.3"),
        ("node@21", "21.7.3"),
        ("openssl@3", "3.4.1"),
        ("early", "1.4rc5"),
        ("node-build", "5.4.7"),
    ];
    let formulas = versions.map(|(name, version)| world.formula(name, version, &[]));
    let catalog = Catalog {
        formulas: formulas.to_vec(),
        casks: vec![font("font-new", "latest", &[], &[])],
        ..Catalog::default()
    };
    publish_all(&ferro, catalog);
    for (text, refused) in [
        (
            "[versions]\ndeny = [\"argtable3 <99999999\"]",
            &["argtable3"][..],
        ),
        ("[versions]\ndeny = [\"argtable3@3.3.1\"]", &["argtable3"]),
        ("[versions]\ndeny = [\"node@21\"]", &["node@21"]),
        ("[versions]\ndeny = [\"node <25\"]", &["node@22", "node@21"]),
        ("[versions]\ndeny = [\"openssl@3 <3.5\"]", &["openssl@3"]),
        ("[versions]\ndeny = [\"openssl@3 <3.4\"]", &[]),
        ("[versions]\nallow_prerelease = false", &["early"]),
        (
            "[packages]\ndeny = [\"node\"]",
            &["node", "node@22", "node@21"],
        ),
        (
            "[packages]\ndeny = [\"homebrew/node\"]",
            &["node", "node@22", "node@21"],
        ),
        ("[packages]\ndeny = [\"company/*\"]", &[]),
        (
            "[packages]\nallow = [\"node\", \"homebrew/absent\"]",
            &[
                "argtable3",
                "ca-certificates",
                "node@22",
                "node@21",
                "openssl@3",
                "early",
                "node-build",
                "font-new",
            ],
        ),
        ("[packages]\nallow = [\"homebrew/*\"]", &[]),
        (
            "[packages]\ndeny = [\"homebrew/cask/font-new\"]",
            &["font-new"],
        ),
        // Nobody can tell which version `latest` is.
        ("[versions]\ndeny = [\"font-new <3\"]", &["font-new"]),
    ] {
        rule(&mut ferro, text);
        let named = ferro.policy_file().display().to_string();
        for (name, _) in versions {
            match refused.contains(&name) {
                true => denied(planned(&ferro, name), &named),
                false => assert_eq!(planned(&ferro, name).unwrap(), [name], "{text}"),
            }
        }
        match refused.contains(&"font-new") {
            true => denied(application(&ferro, "font-new"), &named),
            false => assert_eq!(application(&ferro, "font-new"), Ok(1), "{text}"),
        }
    }
}

#[test]
fn a_rule_can_name_a_package_or_the_application_of_the_same_name() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let twin = "font-twin";
    let catalog = Catalog {
        formulas: vec![world.formula(twin, "1.0", &[])],
        casks: vec![font(twin, "1.0", &[], &[])],
        ..Catalog::default()
    };
    publish_all(&ferro, catalog);
    for (text, package, app) in [
        ("deny = [\"homebrew/core/font-twin\"]", false, true),
        ("deny = [\"homebrew/cask/font-twin\"]", true, false),
        ("deny = [\"homebrew/core/*\"]", false, true),
        ("deny = [\"homebrew/cask/*\"]", true, false),
        ("deny = [\"homebrew/font-twin\"]", false, false),
        ("allow = [\"homebrew/core/font-twin\"]", true, false),
        ("allow = [\"homebrew/cask/font-twin\"]", false, true),
        ("allow = [\"homebrew/core/*\"]", true, false),
        ("allow = [\"homebrew/cask/*\"]", false, true),
        ("allow = [\"homebrew/font-twin\"]", true, true),
        ("allow = [\"company/font-twin\"]", false, false),
    ] {
        rule(&mut ferro, &format!("[packages]\n{text}\n"));
        assert_eq!(planned(&ferro, twin).is_ok(), package, "{text}");
        assert_eq!(application(&ferro, twin).is_ok(), app, "{text}");
    }
    // The refusal says what is allowed, and how to ask for it.
    rule(
        &mut ferro,
        "[packages]\nallow = [\"homebrew/cask/font-twin\"]\n",
    );
    denied(
        planned(&ferro, twin),
        "which has `homebrew/cask/font-twin` (`ferro install homebrew/cask/font-twin`)",
    );
}

#[test]
fn what_an_allowed_package_needs_can_come_with_it() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let formulas = |version: &str| {
        vec![
            world.formula("low", version, &[]),
            world.formula("middle", version, &["low"]),
            world.formula("app", version, &["middle"]),
        ]
    };
    let casks = vec![
        font("font-app", "1", &["app"], &["font-more"]),
        font("font-more", "1", &[], &[]),
    ];
    let catalog = |version: &str| Catalog {
        formulas: formulas(version),
        casks: casks.clone(),
        ..Catalog::default()
    };
    publish_all(&ferro, catalog("1"));

    let alone = "[packages]\nallow = [\"homebrew/app\", \"font-app\"]\n";
    rule(&mut ferro, alone);
    denied(
        planned(&ferro, "app"),
        "app cannot be installed, because of low, which it needs: low is not in",
    );
    denied(
        planned(&ferro, "app"),
        "`allow_needed = true` under `[packages]`",
    );
    denied(
        application(&ferro, "font-app"),
        "font-app cannot be installed, because of font-more, which it needs",
    );

    let needed = format!("{alone}allow_needed = true\n");
    rule(&mut ferro, &format!("{needed}deny = [\"low\"]\n"));
    denied(
        application(&ferro, "font-app"),
        "font-app cannot be installed, because of low, which it needs: low is denied by",
    );
    rule(&mut ferro, &needed);
    assert_eq!(planned(&ferro, "app").unwrap(), ["low", "middle", "app"]);
    assert_eq!(application(&ferro, "font-app"), Ok(5));
    denied(planned(&ferro, "low"), "low is not in `packages.allow`");
    denied(
        application(&ferro, "font-more"),
        "font-more is not in `packages.allow`",
    );
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    assert!(ferro.policy_check(None).unwrap().violations.is_empty());
    denied(planned(&ferro, "low"), "it is here because others need it");
    // Upgraded, it is still not asked for.
    publish_all(&ferro, catalog("2"));
    assert_eq!(
        install(&mut ferro, &["low"], Mode::Upgrade).unwrap()[0],
        "low 2"
    );
}

#[test]
fn an_application_can_be_refused_without_a_digest() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let bare = |token: &str| CaskEntry {
        sha256: None,
        ..font(token, "2", &[], &[])
    };
    let casks = vec![
        font("font-good", "2", &[], &[]),
        bare("font-bare"),
        bare("font-gone"),
    ];
    publish_all(
        &ferro,
        Catalog {
            casks,
            ..Catalog::default()
        },
    );
    for (token, version) in [("font-good", "2"), ("font-bare", "2"), ("font-gone", "1")] {
        let receipt = json!({ "source": { "tap": "homebrew/cask" } });
        world.room(token, version, Some(receipt));
    }
    // Every policy that an older FERRO wrote has this line, whatever was asked for.
    rule(&mut ferro, "[security]\nrequire_checksum = true\n");
    assert!(ferro.policy_check(None).unwrap().violations.is_empty());

    let wanted = "[security]\nrequire_vendor_checksum = true\n";
    rule(&mut ferro, wanted);
    let check = ferro.policy_check(None).unwrap();
    assert_eq!(check.names(), ["font-bare"]);
    assert!(
        check.violations[0]
            .reason
            .contains("`require_vendor_checksum`")
    );
    // Another version than that of the catalog: nobody knows.
    assert_eq!(check.not_judged.len(), 1);
    assert_eq!(check.not_judged[0].package, "font-gone");
    fs::remove_dir_all(world.prefix().join("Caskroom")).unwrap();
    denied(
        application(&ferro, "font-bare"),
        "its vendor gives no digest to check it by",
    );
    assert_eq!(application(&ferro, "font-good"), Ok(1));
}

#[test]
fn a_check_sees_all_that_homebrew_has() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    world.keg("wget", "1", &[], json!({}));
    world.keg("wget", "2", &[], json!({}));
    world.keg(
        "acme",
        "1",
        &[],
        json!({ "source": { "tap": "acme/tools" } }),
    );
    let opt = world.prefix().join("opt/wget");
    fs::remove_file(&opt).unwrap();
    std::os::unix::fs::symlink("../Cellar/wget/2", opt).unwrap();
    world.keg("made", "1", &[], json!({ "poured_from_bottle": false }));
    world.room(
        "font-new",
        "latest",
        Some(json!({ "source": { "tap": "homebrew/cask" } })),
    );
    let broken = |ferro: &Ferro| -> Vec<String> {
        let check = ferro.policy_check(None).unwrap();
        assert!(check.not_judged.is_empty(), "{check:?}");
        let all = check.violations.iter();
        all.map(|v| format!("{} {} {}", v.registry, v.package, v.version))
            .collect()
    };
    for (text, expected) in [
        ("[packages]\ndeny = [\"wget\"]", &["wget 2", "wget 1"][..]),
        ("[versions]\ndeny = [\"wget <2\"]", &["wget 1"]),
        ("[versions]\ndeny = [\"font-new <2\"]", &["font-new latest"]),
        ("[registries]\nallow = [\"homebrew\"]", &["acme 1"]),
        ("[registries]\nallow = [\"homebrew\", \"acme/tools\"]", &[]),
        ("[security]\nrequire_signed_registry = true", &["acme 1"]),
        ("[builds]\nallow = false", &["made 1"]),
        (
            "[registries]\nallow = [\"official\"]",
            &["acme 1", "made 1", "wget 2", "wget 1", "font-new latest"],
        ),
    ] {
        rule(&mut ferro, text);
        let expected: Vec<_> = expected.iter().map(|e| format!("homebrew {e}")).collect();
        assert_eq!(broken(&ferro), expected, "{text}");
        let doctor = ferro.doctor().into_iter().find(|c| c.name == "policy");
        let followed = doctor.unwrap().status == Status::Ok;
        assert_eq!(followed, expected.is_empty(), "{text}");
    }
    let homebrew = ferro.policy_check_homebrew().unwrap();
    assert_eq!(homebrew.names(), ["acme", "made", "wget", "font-new"]);
    // Turned off, FERRO says nothing of them.
    ferro.set_config("homebrew.enabled", "false").unwrap();
    assert!(broken(&ferro).is_empty());
}

/// Where each version came from is in its own receipt: a check says it of the right one, and
/// none that the policy refuses becomes the one in use.
#[test]
fn a_version_kept_is_judged_by_its_own_receipt() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish(&ferro, Vec::new(), &[]);
    let link = |name: &str, version: &str| {
        let opt = world.prefix().join("opt");
        fs::create_dir_all(&opt).unwrap();
        let _ = fs::remove_file(opt.join(name));
        std::os::unix::fs::symlink(format!("../Cellar/{name}/{version}"), opt.join(name)).unwrap();
    };
    let acme = json!({ "source": { "tap": "acme/tools" } });
    let bare = json!({ "source": { "tap": null, "path": "/tmp/bare.rb" } });
    let made = json!({ "poured_from_bottle": false });
    let needed = json!({ "installed_on_request": false });
    for (name, before) in [
        ("wget", acme),
        ("bare", bare),
        ("curl", made),
        ("low", needed),
    ] {
        world.keg(name, "1.0", &[], before);
        world.keg(name, "2.0", &[], json!({}));
        world.keg(name, "0.9", &[], json!({}));
        link(name, "2.0");
    }
    for (text, name, version, why) in [
        (
            "[registries]\nallow = [\"homebrew\"]",
            "wget",
            "1.0",
            "it comes from `acme/tools`, which is not allowed by",
        ),
        (
            "[security]\nrequire_signed_registry = true",
            "wget",
            "1.0",
            "`acme/tools` is not signed",
        ),
        (
            "[security]\nrequire_signed_registry = true",
            "bare",
            "1.0",
            "`file` is not signed",
        ),
        (
            "[builds]\nallow = false",
            "curl",
            "1.0",
            "builds from source",
        ),
        (
            "[packages]\nallow_needed = true\nallow = [\"wget\", \"bare\", \"curl\"]",
            "low",
            "2.0",
            "low is not in `packages.allow`",
        ),
    ] {
        rule(&mut ferro, text);
        let check = ferro.policy_check(None).unwrap();
        let mut told = check.violations.iter().filter(|v| v.package == name);
        assert!(told.any(|v| v.version == version && v.reason.contains(why)));
        let good = if version == "1.0" { "2.0" } else { "1.0" };
        assert!(
            !check
                .violations
                .iter()
                .any(|v| v.package == name && v.version == good)
        );
        link(name, "0.9");
        let refused = ferro.brew_switch(name, version).unwrap_err().to_string();
        assert!(refused.contains(why), "{text}: {refused}");
        assert_eq!(
            ferro.brew_installed(name).unwrap().unwrap().keg.version,
            "0.9"
        );
        ferro.brew_switch(name, good).unwrap();
        link(name, "2.0");
    }
}

/// An audit is of FERRO's packages: that Homebrew has nothing for this system changes nothing.
#[test]
fn an_audit_does_not_need_homebrew() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    ferro.platform.os = Os::Macos;
    if !cfg!(target_os = "macos") {
        // Its version cannot be asked: as on a macOS that Homebrew left.
        assert!(matches!(ferro.brew_place(), Err(Error::NoHomebrew)));
    }
    for text in ["# None.\n", "[packages]\ndeny = [\"wget\"]\n"] {
        rule(&mut ferro, text);
        let looked = ferro.policy_check_homebrew().unwrap();
        assert_eq!(looked, crate::PolicyCheck::default());
    }
}

/// The policy of the file holds, and not the one there was when the plan was made.
#[test]
fn a_policy_changed_since_the_plan_holds_for_homebrew() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    let bare = CaskEntry {
        sha256: None,
        ..font("font-bare", "1.0", &[], &[])
    };
    let catalog = Catalog {
        formulas: vec![
            world.formula("app", "1.0", &["low"]),
            world.formula("low", "1.0", &[]),
        ],
        casks: vec![font("font-new", "1.0", &["low"], &[]), bare],
        ..Catalog::default()
    };
    publish_all(&ferro, catalog);
    let files = [ferro.policy_file(), world.paths().machine_policy.unwrap()];
    fs::create_dir_all(files[1].parent().unwrap()).unwrap();
    drop(ferro);
    let vendor = "[security]\nrequire_vendor_checksum = true";
    for (file, text, name, why) in [
        ("[packages]\ndeny = [\"app\"]", "app", "app is denied by"),
        ("[packages]\ndeny = [\"low\"]", "app", "low is denied by"),
        (
            "[packages]\ndeny = [\"low\"]",
            "font-new",
            "low is denied by",
        ),
        (
            "[packages]\ndeny = [\"font-new\"]",
            "font-new",
            "font-new is denied by",
        ),
        (vendor, "font-bare", "gives no digest"),
    ]
    .into_iter()
    .flat_map(|(text, name, why)| files.iter().map(move |file| (file, text, name, why)))
    {
        let mut ferro = world.ferro();
        let options = CaskOptions::default();
        let error = match name {
            "app" => {
                let plan = ferro.brew_plan(&owned(&[name]), Mode::Install).unwrap();
                fs::write(file, text).unwrap();
                let done = ferro.brew_install(&plan, false, &mut Silent);
                done.map(drop).unwrap_err()
            }
            _ => {
                let plan = ferro.cask_plan(&owned(&[name]), Mode::Install, &options);
                let plan = plan.unwrap();
                fs::write(file, text).unwrap();
                let done = ferro.cask_install(&plan, &options, &mut Silent);
                done.map(drop).unwrap_err()
            }
        };
        let said = error.to_string();
        assert!(said.contains(why), "{text}: {said}");
        assert!(listed(&ferro).is_empty());
        fs::remove_file(file).unwrap();
    }
}

/// Homebrew gives other names to its packages: a rule written before still covers them, and
/// one written since covers those that are here under their former name.
#[test]
fn a_rule_follows_a_package_that_changed_its_name() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let machine = world.paths().machine_policy.unwrap();
    fs::create_dir_all(machine.parent().unwrap()).unwrap();
    let names = |names: &[(&str, &str)]| {
        let owned = |(a, b): &(&str, &str)| ((*a).to_owned(), (*b).to_owned());
        names.iter().map(owned).collect()
    };
    let catalog = Catalog {
        formulas: vec![
            world.formula("current", "3.0", &[]),
            world.formula("other", "1.0", &[]),
            // Its name was given to another package since.
            world.formula("taken", "1.0", &[]),
            world.formula("heir", "1.0", &[]),
        ],
        casks: vec![font("font-current", "2.0", &[], &[])],
        renames: names(&[
            ("oldest", "former"),
            ("former", "current"),
            ("taken", "heir"),
        ]),
        cask_renames: names(&[("font-former", "font-current")]),
        ..Catalog::default()
    };
    publish_all(&ferro, catalog);
    let every = ["current", "former", "other", "heir", "font-current"];
    for (text, refused) in [
        (
            "[packages]\ndeny = [\"former\"]",
            &["current", "former"][..],
        ),
        ("[packages]\ndeny = [\"oldest\"]", &["current", "former"]),
        (
            "[packages]\ndeny = [\"homebrew/core/former\"]",
            &["current", "former"],
        ),
        ("[packages]\ndeny = [\"current\"]", &["current", "former"]),
        ("[packages]\ndeny = [\"taken\"]", &[]),
        ("[packages]\ndeny = [\"homebrew/cask/former\"]", &[]),
        ("[packages]\ndeny = [\"font-former\"]", &["font-current"]),
        (
            "[packages]\nallow = [\"former\"]",
            &["other", "heir", "font-current"],
        ),
        ("[versions]\ndeny = [\"former <4\"]", &["current", "former"]),
        ("[versions]\ndeny = [\"former <3\"]", &[]),
        ("[versions]\ndeny = [\"font-former@2\"]", &["font-current"]),
    ] {
        // By the policy of the environment, then by that of the machine beside another one.
        for file in [ferro.policy_file(), machine.clone()] {
            rule(&mut ferro, "[builds]\nallow = true");
            let _ = fs::remove_file(&machine);
            fs::write(&file, text).unwrap();
            ferro.policy_again();
            for name in every {
                let said = match name.starts_with("font-") {
                    true => application(&ferro, name).map(drop),
                    false => planned(&ferro, name).map(drop),
                };
                assert_eq!(
                    said.is_err(),
                    refused.contains(&name),
                    "{text}: {name} {said:?}"
                );
            }
        }
    }
    fs::remove_file(&machine).unwrap();
    ferro.policy_again();
    rule(&mut ferro, "[packages]\ndeny = [\"former\"]");
    denied(
        planned(&ferro, "current"),
        "(`former`: former is another of its names)",
    );

    // What is here, under either name, and from another source than Homebrew; for a file that
    // is only tried.
    ferro.policy_clear().unwrap();
    world.keg("former", "2.0", &[], json!({}));
    world.keg(
        "current",
        "3.0",
        &[],
        json!({ "source": { "tap": "acme/tools" } }),
    );
    for name in ["former", "current"] {
        let text = format!("[packages]\ndeny = [\"{name}\"]");
        let check = ferro.policy_check(Some(&Policy::parse(&text, "test").unwrap()));
        let check = check.unwrap();
        let broken: Vec<&str> = check
            .violations
            .iter()
            .map(|v| v.package.as_str())
            .collect();
        let expected: &[&str] = match name {
            "former" => &["former"],
            _ => &["current", "former"],
        };
        assert_eq!(broken, expected);
    }
}

/// A receipt that cannot be read does not say that a version is Homebrew's own.
#[test]
fn a_version_whose_receipt_cannot_be_read_is_not_judged() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish(&ferro, Vec::new(), &[]);
    for version in ["1.0", "2.0", "3.0"] {
        world.keg("wget", version, &[], json!({}));
    }
    let rack = world.prefix().join("Cellar/wget");
    let opt = world.prefix().join("opt");
    fs::remove_file(opt.join("wget")).unwrap();
    std::os::unix::fs::symlink("../Cellar/wget/3.0", opt.join("wget")).unwrap();
    fs::write(rack.join("1.0/INSTALL_RECEIPT.json"), "{bad").unwrap();
    fs::write(rack.join("2.0/INSTALL_RECEIPT.json"), "").unwrap();
    for text in [
        "[registries]\nallow = [\"homebrew\"]",
        "[registries]\ndeny = [\"acme/*\"]",
        "[security]\nrequire_signed_registry = true",
        "[builds]\nallow = false",
    ] {
        rule(&mut ferro, text);
        let check = ferro.policy_check(None).unwrap();
        assert!(check.violations.is_empty(), "{text}: {check:?}");
        let told: Vec<_> = check.not_judged.iter().map(|n| &*n.package).collect();
        assert_eq!(told, ["wget", "wget"], "{text}");
        for (version, unknown) in ["1.0", "2.0"].iter().zip(check.not_judged) {
            let said = unknown.reason;
            assert!(said.contains(version) && said.contains("receipt"), "{said}");
            let refused = ferro.brew_switch("wget", version).unwrap_err().to_string();
            assert!(refused.contains("cannot be read"), "{text}: {refused}");
        }
        // One that is not there is said not to be.
        let absent = ferro.brew_switch("wget", "9.0").unwrap_err().to_string();
        assert!(!absent.contains("receipt"), "{absent}");
    }
    // What the rules ask of it is known.
    rule(&mut ferro, "[versions]\ndeny = [\"wget <2\"]");
    let check = ferro.policy_check(None).unwrap();
    assert_eq!((check.violations.len(), check.not_judged.len()), (1, 0));
    ferro.brew_switch("wget", "2.0").unwrap();
}
