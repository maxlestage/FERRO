//! A package that its registry withdrew, and one that it no longer offers: which of the two
//! is said, and that neither is a way round the other.

use super::*;
use crate::{Lost, Provision, Unfollowed};

const ANOTHER: &str = "installs the one of `other`, which is another package";

fn refusal<T: std::fmt::Debug>(result: Result<T, Error>) -> String {
    result.unwrap_err().to_string()
}

fn force(ferro: &Ferro, what: &str) -> Result<Plan, Error> {
    ferro.plan_install(&[Target::parse(what).unwrap()], FORCE)
}

fn check(ferro: &Ferro, name: &str) -> Option<Check> {
    ferro.doctor().into_iter().find(|check| check.name == name)
}

fn damage(world: &World, name: &str) {
    std::fs::remove_dir_all(world.paths().packages().join(name)).unwrap();
}

/// `tool` 1.1.0 is installed, and nothing of it is left in `acme`, which withdrew what is
/// said.
fn nothing_left(withdrawn: &str) -> World {
    let world = World::new();
    installed(&world, &[]);
    world.withdraw(withdrawn);
    for version in ["1.0.0", "1.1.0", "1.1.1"] {
        let tool = world.paths().registries().join("acme/formulas/tool");
        let _ = std::fs::remove_file(tool.join(format!("tool-{version}.toml")));
    }
    world
}

/// FERRO keeps the formula of what is installed: it is not installed again from it.
#[test]
fn the_formula_kept_of_a_withdrawn_version_is_not_used() {
    // Pinned, it is the only version that would do, whatever else is offered.
    let world = World::new();
    installed(&world, &[]);
    world.ferro().pin("tool").unwrap();
    force(&world.ferro(), "tool").unwrap();
    world.withdraw("tool@1.1.0");
    let mut ferro = world.ferro();
    let told = refusal(force(&ferro, "tool"));
    let said = "tool cannot be installed: registry `acme` withdrew 1.1.0 on ";
    assert!(told.starts_with(said), "{told}");
    let commands = commands(&told);
    assert_eq!(commands, ["ferro unpin tool", "ferro upgrade tool"]);
    for command in commands {
        run(&mut ferro, &command).unwrap();
    }
    assert_eq!(world.installed(), ["tool 1.1.1"]);

    // Nothing else, for one version or all of them.
    for what in ["tool", "tool@1.1.0"] {
        for pinned in [false, true] {
            let world = nothing_left(what);
            let mut ferro = world.ferro();
            if pinned {
                ferro.pin("tool").unwrap();
            }
            damage(&world, "tool");
            for asked in ["tool", "tool@1.1.0", "tool@1"] {
                let told = refusal(force(&ferro, asked));
                assert!(told.contains("`acme` withdrew"), "{asked}: {told}");
                assert!(told.contains(WHY), "{asked}: {told}");
            }
            // The doctor neither proposes it nor does it when it is asked to.
            let packages = check(&ferro, "packages").unwrap();
            assert_eq!(packages.action, None);
            assert!(!packages.detail.contains("--force"), "{}", packages.detail);
            let fix = Fix::Reinstall(vec!["tool".to_owned()]);
            let told = refusal(ferro.apply_fix(&fix, true, &mut Silent));
            assert!(told.contains("`acme` withdrew"), "{told}");
            assert!(!world.paths().packages().join("tool/1.1.0").exists());
        }
    }
}

/// A registry that is not used withdrew it all the same.
#[test]
fn a_withdrawal_is_known_while_its_registry_is_not_used() {
    let mut acme = Published::new(Some("key"));
    install(&mut acme.ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    beside(&mut acme.ferro, "tool@1.0.0").unwrap();
    acme.withdraw("1.1.0");
    acme.update(Some("key"));
    acme.world.publish("other", "tool", "9.0.0", &[]);
    let expire = |acme: &Published| {
        let key = std::fs::read_to_string(acme.world.dir.path().join("key")).unwrap();
        let key = ferro_security::SecretKey::parse(&key).unwrap();
        let there = acme.world.paths().registries().join("acme");
        let past = ferro_db::now() - 40 * 86_400;
        ferro_registry::manifest::sign(&there, &key, 30, past).unwrap();
    };
    expire(&acme);
    let ferro = acme.world.ferro();
    assert_eq!(ferro.withdrawn().unwrap().len(), 1);
    assert_eq!(ferro.unfollowed().unwrap(), []);
    // A good version is there already: it needs no registry, and comes first.
    let told = commands(&ferro.withdrawn().unwrap()[0].remedy);
    let removal = "ferro uninstall tool@1.0.0 tool";
    let first = ["ferro tap verify acme", "ferro switch tool 1.0.0"];
    assert_eq!(told, [&first[..], &["ferro update acme", removal]].concat());
    // What else it has is not known: that of another is not proposed.
    let told = refusal(force(&ferro, "tool"));
    assert!(told.contains("`acme` withdrew 1.1.0"), "{told}");
    assert!(!told.contains("other"), "{told}");
    let told = refusal(ferro.plan_side_by_side("tool@9.0.0"));
    assert!(told.contains("is not used") && !told.contains("other"));
    drop((ferro, acme.ferro));
    let mut ferro = acme.world.ferro();
    run(&mut ferro, first[1]).unwrap();
    run(&mut ferro, "ferro uninstall tool@1.1.0").unwrap();
    assert!(ferro.withdrawn().unwrap().is_empty());
}

/// Withdrawn, or no longer offered: the same one everywhere, and never both.
#[test]
fn a_package_is_withdrawn_or_no_longer_offered_and_never_both() {
    for (withdrawn, is_withdrawn) in [
        // The package, the version that is installed, and one that is not.
        ("tool", true),
        ("tool@1.1.0", true),
        ("tool@1.0.0", false),
    ] {
        let world = nothing_left(withdrawn);
        world.publish("other", "tool", "9.0.0", &[]);
        let ferro = world.ferro();
        let expected = |found: usize| usize::from(is_withdrawn) == found;
        let one = |lines: &[String]| {
            let [line] = lines else {
                panic!("{withdrawn}: {lines:?}")
            };
            let gone = line.contains("no longer offers it");
            assert_eq!(line.contains("`acme` withdrew"), is_withdrawn, "{line}");
            assert_eq!(gone, !is_withdrawn, "{line}");
            assert!(
                line.contains("`ferro install --force other/tool`"),
                "{line}"
            );
            assert!(line.contains(ANOTHER), "{line}");
        };
        assert!(expected(ferro.withdrawn().unwrap().len()));
        assert!(!expected(ferro.unfollowed().unwrap().len()));
        for names in [vec![], vec!["tool".to_owned()]] {
            let plan = ferro.plan_upgrade(&names).unwrap();
            assert!(plan.steps.is_empty() && plan.up_to_date.is_empty());
            assert!(expected(plan.withdrawn.len()) && !expected(plan.unfollowed.len()));
            one(&ferro.explain_plan(&plan).notes);
        }
        let options = crate::CaskOptions::default();
        one(&ferro.upgrade_impact(&[], &options).unwrap().notes);
        let told = |name: &str| check(&ferro, name).map(|check| check.detail);
        one(&[told("withdrawn"), told("followed")]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>());
        let graph = ferro.graph(&[]).unwrap();
        let retired = graph.package("tool").unwrap().retired.as_ref().unwrap();
        let withdrew = retired.to_string().starts_with("withdrawn since");
        assert_eq!(withdrew, is_withdrawn, "{retired}");
        // What is installed is still described, by its own formula.
        let info = ferro.info(&Target::parse("tool").unwrap()).unwrap();
        assert_eq!(
            (&*info.registry, &*info.formula.package.version),
            ("acme", "1.1.0")
        );
        assert_eq!(info.unfollowed.is_none(), is_withdrawn);
        let there = info.withdrawn.iter().any(|w| w.covers("tool", "1.1.0"));
        assert_eq!(there, is_withdrawn);
        // Its files are gone: once more, no reason is given twice.
        damage(&world, "tool");
        let notes = ferro.audit(&[]).unwrap().remove(0).notes;
        let reasons = notes.iter().filter(|n| n.contains("`acme`")).count();
        assert_eq!(reasons, 1, "{notes:?}");
        let packages = check(&ferro, "packages").unwrap().detail;
        assert_eq!(!packages.contains("`acme`"), is_withdrawn, "{packages}");
    }
}

/// What a registry withdrew of another version keeps nobody from having the same one back.
#[test]
fn a_version_that_was_not_withdrawn_is_put_back() {
    let world = nothing_left("tool@1.0.0");
    let mut ferro = world.ferro();
    damage(&world, "tool");
    assert!(ferro.audit(&[]).unwrap()[0].notes[0].contains("`ferro install --force tool` puts"));
    install(&mut ferro, "tool", FORCE).unwrap();
    assert_eq!(ferro.audit(&[]).unwrap()[0].missing, [""; 0]);
    let told = refusal(force(&ferro, "tool@1.0.0"));
    assert!(told.contains("`acme` withdrew 1.0.0"), "{told}");
}

/// What is asked for beside the version in use, by `install`, `use --global` and the files
/// of projects.
fn asked(ferro: &Ferro, registry: Option<&str>, version: &str) -> Result<Plan, String> {
    let from = registry.map(|r| format!("{r}/")).unwrap_or_default();
    let beside = ferro.plan_side_by_side(&format!("{from}tool@{version}"));
    let want = ferro_project::Want::parse(version).unwrap();
    let provided = ferro.plan_tool(registry, "tool", &want);
    let provided = provided.map(|provision| match provision {
        Provision::Beside(plan) | Provision::Install(plan) => plan,
        other => panic!("{other:?}"),
    });
    let named = |plan: Plan| (plan.steps[0].registry.clone(), plan);
    let beside = beside.map(named).map_err(|e| e.to_string());
    let provided = provided.map(named).map_err(|e| e.to_string());
    match (beside, provided) {
        (Ok(beside), Ok(provided)) => {
            assert_eq!(beside.0, provided.0);
            Ok(beside.1)
        }
        (Err(beside), Err(provided)) => {
            // Each says the command it was asked with.
            let used = provided.replace("ferro use ", "ferro install --side-by-side ");
            assert_eq!(beside, used);
            Err(beside)
        }
        other => panic!("{other:?}"),
    }
}

/// Installed, a package is followed where it came from; otherwise the one of a registry is
/// not put in the place of what another withdrew. Nothing is between the two.
#[test]
fn who_answers_depends_on_what_is_installed() {
    let world = |install: Option<&str>, withdraw: &str| {
        let world = World::new();
        world.publish("other", "tool", "1.0.0", &[]);
        world.publish("other", "tool", "9.0.0", &[]);
        if let Some(what) = install {
            super::install(&mut world.ferro(), what, InstallOptions::default()).unwrap();
        }
        world.withdraw(withdraw);
        world
    };
    let withdrew = |told: Result<Plan, String>, command: &str| {
        let told = told.unwrap_err();
        assert!(told.contains("`acme` withdrew"), "{told}");
        assert!(told.ends_with(ANOTHER), "{told}");
        assert_eq!(commands(&told), [command]);
    };
    // Not installed.
    let there = world(None, "tool");
    let ferro = there.ferro();
    withdrew(asked(&ferro, None, "9"), "ferro install other/tool@9");
    let plan = asked(&ferro, Some("other"), "9").unwrap();
    assert_eq!(plan.steps[0].registry, "other");
    // Installed from the registry that withdrew all of it, or one version.
    let there = world(Some("acme/tool@1.1.0"), "tool");
    let beside = "ferro install --side-by-side other/tool@9";
    withdrew(asked(&there.ferro(), None, "9"), beside);
    let there = world(Some("acme/tool@1.1.0"), "tool@1.0.0");
    let beside = "ferro install --side-by-side other/tool@1.0.0";
    withdrew(asked(&there.ferro(), None, "1.0.0"), beside);
    run(&mut there.ferro(), beside).unwrap();
    // One it never had, while the other has it.
    let told = asked(&there.ferro(), None, "9").unwrap_err();
    assert!(told.contains("`acme`, which has no version `9`"), "{told}");
    assert!(told.ends_with(ANOTHER), "{told}");
    let command = "ferro install --side-by-side other/tool@9";
    assert_eq!(commands(&told), [command]);
    run(&mut there.ferro(), command).unwrap();
    // It has nothing left, and withdrew something else.
    let there = nothing_left("tool@1.0.0");
    there.publish("other", "tool", "1.0.0", &[]);
    there.publish("other", "tool", "9.0.0", &[]);
    let told = asked(&there.ferro(), None, "9").unwrap_err();
    assert!(told.contains("no longer offers it"), "{told}");
    assert!(told.ends_with(ANOTHER), "{told}");
    withdrew(asked(&there.ferro(), None, "1.0.0"), beside);
    // It has nothing left, as it withdrew the version that is installed.
    let there = nothing_left("tool@1.1.0");
    there.publish("other", "tool", "9.0.0", &[]);
    let command = "ferro install --side-by-side other/tool@9";
    withdrew(asked(&there.ferro(), None, "9"), command);
    // But that one was not withdrawn: Homebrew's `tool@9` is looked for.
    for (what, withdrawn) in [("tool", true), ("tool@1.1.0", true), ("tool@9", false)] {
        let spec = ferro_model::PackageSpec::parse(what).unwrap();
        assert_eq!(there.ferro().is_withdrawn(&spec).unwrap(), withdrawn);
    }
    // Installed from the other: it is that one, and there is nothing to say.
    let there = world(Some("other/tool@1.0.0"), "tool");
    let plan = asked(&there.ferro(), None, "9").unwrap();
    assert_eq!(plan.steps[0].registry, "other");
    assert_eq!(plan.notes, [""; 0]);
}

/// Wherever the package of another registry is proposed, it is in the same words, and it can
/// be installed here.
#[test]
fn another_registry_is_proposed_in_the_same_words() {
    let told = |other_here: bool, silent: bool| {
        let world = match silent {
            true => nothing_left("tool@1.0.0"),
            false => nothing_left("tool"),
        };
        let file = world.publish("other", "tool", "9.0.0", &[]);
        if !other_here {
            for_other_machines(&file);
        }
        world.publish("acme", "app", "1.0.0", &["tool >=2"]);
        let ferro = world.ferro();
        let mut told = vec![
            refusal(force(&ferro, "app")),
            refusal(ferro.plan_side_by_side("tool@9.0.0")),
        ];
        match silent {
            true => told.extend(Unfollowed::lines(&ferro.unfollowed().unwrap())),
            false => told.extend([world.told().line(), refusal(force(&ferro, "tool"))]),
        }
        if other_here && silent {
            told.push(refusal(force(&ferro, "tool")));
        }
        (world, told)
    };
    for silent in [false, true] {
        let (world, all) = told(true, silent);
        for one in &all {
            assert!(one.ends_with(ANOTHER), "{one}");
            assert!(!one.contains("available"), "{one}");
            let last = commands(one).pop().unwrap();
            assert!(last.ends_with(" other/tool") || last.ends_with(" other/tool@9.0.0"));
        }
        let mut ferro = world.ferro();
        run(&mut ferro, "ferro install --force other/tool").unwrap();
        assert!(ferro.withdrawn().unwrap().is_empty() && ferro.unfollowed().unwrap().is_empty());
        let (world, all) = told(false, silent);
        for one in &all {
            assert!(!one.contains("other/"), "{one}");
        }
        // Then the formula kept is all there is, for what was not withdrawn.
        assert_eq!(force(&world.ferro(), "tool").is_ok(), silent);
        // Nor what the policy of this environment does not let in.
        let (world, _) = told(true, silent);
        let rule = "[registries]\ndeny = [\"other\"]\n";
        std::fs::write(world.paths().root.join("policy.toml"), rule).unwrap();
        let ferro = world.ferro();
        let one = match silent {
            true => Unfollowed::lines(&ferro.unfollowed().unwrap()).remove(0),
            false => world.told().line(),
        };
        assert!(!one.contains("other/"), "{one}");
    }
    // Between two that both have it.
    let world = World::new();
    installed(&world, &[]);
    world.publish("other", "tool", "9.0.0", &[]);
    let conflicts = world.ferro().conflicts(&[], &[]).unwrap();
    let fix = conflicts.iter().find(|c| c.kind == "registry").unwrap();
    assert!(fix.fix.as_ref().unwrap().ends_with(ANOTHER), "{fix:?}");
}

#[test]
fn an_upgrade_left_aside_names_what_was_withdrawn() {
    let world = World::new();
    world.publish("other", "app", "1.0.0", &["tool"]);
    installed(&world, &["app"]);
    world.publish("other", "app", "2.0.0", &["tool >=2"]);
    world.withdraw("tool");
    let ferro = world.ferro();
    let plan = ferro.plan_upgrade(&["app".to_owned()]).unwrap();
    assert_eq!(plan.withdrawn, [world.told()]);
    assert_eq!(plan.unfollowed, []);
    let options = crate::CaskOptions::default();
    let held = ferro.upgrade_impact(&[], &options).unwrap().held;
    let held = held[0].to_string();
    let said =
        "app 2.0.0 is left aside: it needs tool >=2, and tool 1.1.0: registry `acme` withdrew it";
    assert!(held.contains(said), "{held}");
}

// ----- Versions kept beside --------------------------------------------------------------

/// `tool` 1.1.1 is in use, 1.0.0 beside it, which alone needs `old`: it does not come with it.
fn with_a_need(world: &World, old: &str) {
    world.publish("acme", "tool", "1.0.0", &[old]);
    let mut ferro = world.ferro();
    install(&mut ferro, "acme/tool@1.1.1", InstallOptions::default()).unwrap();
    let mut plan = ferro.plan_side_by_side("tool@1.0.0").unwrap();
    plan.steps.drain(..plan.steps.len() - 1);
    ferro.install_side_by_side(&plan, &mut Silent).unwrap();
}

#[test]
fn what_a_kept_version_needs_is_removed_after_it() {
    for active_too in [false, true] {
        let prepare = || {
            let world = World::new();
            world.publish("acme", "old", "1.0.0", &[]);
            if active_too {
                world.publish("acme", "tool", "1.1.1", &["old"]);
            }
            install(&mut world.ferro(), "old", InstallOptions::default()).unwrap();
            with_a_need(&world, "old");
            world.withdraw("old");
            world
        };
        let world = prepare();
        let told = world.ferro().withdrawn().unwrap().remove(0);
        let command = match active_too {
            false => "ferro uninstall tool@1.0.0 old",
            true => "ferro uninstall tool@1.0.0 tool old",
        };
        assert_eq!(commands(&told.remedy), [command]);
        run(&mut world.ferro(), command).unwrap();
        assert_eq!(world.installed().len(), usize::from(!active_too));
    }
}

/// It is needed by a package of `acme`, although by a version kept beside only.
#[test]
fn what_a_kept_version_needs_is_expected_from_its_registry() {
    let world = World::new();
    let platform = world.ferro().platform;
    let official = ferro_registry::RegistrySet::official();
    let mut names = official.formulas().map(|(_, f)| f);
    let theirs = names.find(|f| f.binary_for(platform).is_some()).unwrap();
    let name = theirs.package.name.as_str();
    with_a_need(&world, name);
    let dependencies = || check(&world.ferro(), "dependencies").unwrap();
    let missing = Some(Fix::InstallMissing(vec![name.to_owned()]));
    assert_eq!(dependencies().action, missing);
    world.withdraw(name);
    let check = dependencies();
    assert!(check.detail.contains("tool@1.0.0 (kept beside)"));
    let command = format!("`ferro install official/{name}` installs the one of `official`");
    assert!(check.detail.contains(&command), "{}", check.detail);
    assert_eq!(
        check.action, None,
        "the official one is not taken in silence"
    );
}

#[test]
fn a_kept_version_that_was_withdrawn_is_told_where_it_is() {
    let world = World::new();
    world.publish("acme", "old", "1.0.0", &[]);
    with_a_need(&world, "old");
    beside(&mut world.ferro(), "tool@1.1.0").unwrap();
    world.withdraw("tool@1.0.0");
    world.withdraw("tool@1.1.0");
    let mut ferro = world.ferro();
    // The version in use is followed, and it is not the one that was withdrawn.
    assert!(ferro.unfollowed().unwrap().is_empty());
    let graph = ferro.graph(&[]).unwrap();
    assert!(graph.package("tool").unwrap().retired.is_none());
    // One needs something, the other does not.
    for id in ["tool@1.0.0", "tool@1.1.0"] {
        let retired = graph.package(id).unwrap().retired.as_ref().unwrap();
        assert!(retired.to_string().starts_with("withdrawn since"));
    }
    // With its files gone too, installing it again is not the way.
    for version in ["1.0.0", "1.1.0"] {
        std::fs::remove_dir_all(ferro.paths().package_dir("tool", version)).unwrap();
        let told = refusal(ferro.switch("tool", version));
        assert!(told.contains("`acme` withdrew"), "{told}");
        assert!(!told.contains("--side-by-side"), "{told}");
    }
    let packages = check(&ferro, "packages").unwrap();
    assert_eq!(packages.action, None);
    assert_eq!(
        commands(&packages.detail),
        ["ferro uninstall tool@1.0.0", "ferro uninstall tool@1.1.0"]
    );
}

/// Without its files, a version kept beside is not the way back.
#[test]
fn a_kept_version_without_its_files_is_not_proposed() {
    let ran = every_command_works(|| {
        let world = World::new();
        installed(&world, &[]);
        beside(&mut world.ferro(), "tool@1.0.0").unwrap();
        damage(&world, "tool/1.0.0");
        world.remove("1.1.1");
        world.withdraw("tool@1.1.0");
        world
    });
    assert_eq!(ran[0], "ferro install --force acme/tool@1.0.0");
}

/// `tool` 1.0.0 is active, 1.1.1 was removed and 1.1.0 is kept beside, in the signed registry
/// `acme` that then withdrew it; and what this one was before.
fn remembered() -> (Published, PathBuf) {
    let mut acme = Published::new(Some("key"));
    let ferro = &mut acme.ferro;
    install(ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    ferro.uninstall("tool", false).unwrap();
    install(ferro, "tool@1.0.0", InstallOptions::default()).unwrap();
    beside(ferro, "tool@1.1.0").unwrap();
    let (there, before) = (acme.there(), acme.world.dir.path().join("before"));
    copy(&there, &before);
    acme.withdraw("1.1.0");
    acme.update(Some("key"));
    (acme, before)
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        match entry.path().is_dir() {
            true => copy(&entry.path(), &to.join(entry.file_name())),
            false => drop(std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap()),
        }
    }
}

/// Whoever can change the files of a signed registry does not make FERRO forget what it saw
/// withdrawn, nor does removing the registry.
#[test]
fn what_was_withdrawn_is_remembered_without_its_registry() {
    for how in ["changed", "older", "gone", "removed"] {
        let (acme, before) = remembered();
        acme.world.publish("other", "tool", "9.0.0", &[]);
        let there = acme.there();
        match how {
            "changed" => {
                std::fs::remove_file(there.join("formulas/tool/1.1.0.withdrawn")).unwrap();
            }
            "older" => {
                std::fs::remove_dir_all(&there).unwrap();
                copy(&before, &there);
            }
            "gone" => std::fs::remove_dir_all(&there).unwrap(),
            _ => {}
        }
        let Published {
            world, mut ferro, ..
        } = acme;
        if how == "removed" {
            ferro.tap_remove("acme", true).unwrap();
        }
        drop(ferro);
        let mut ferro = world.ferro();
        let kept = ferro.withdrawn().unwrap();
        assert_eq!(kept.len(), 1, "{how}");
        assert_eq!((&*kept[0].version, kept[0].kept), ("1.1.0", true), "{how}");
        let told = refusal(ferro.switch("tool", "1.1.0"));
        assert!(told.contains("`acme` withdrew 1.1.0"), "{how}: {told}");
        let notes = ferro.audit(&[]).unwrap().remove(0).notes;
        assert!(notes.iter().any(|n| n.contains("withdrew")), "{notes:?}");
        // The first installation, removed since.
        ferro.remove_kept("tool", "1.1.0").unwrap();
        ferro.uninstall("tool", false).unwrap();
        let removal = ferro.history(10).unwrap();
        let removal = removal.iter().rfind(|r| r.action == "uninstall").unwrap();
        let told = refusal(ferro.plan_rollback(Some(removal.id)));
        assert!(told.contains("`acme` withdrew 1.1.0"), "{how}: {told}");
        // It has nothing to do with the package of another registry, once it is removed.
        if how == "removed" {
            install(&mut ferro, "tool", InstallOptions::default()).unwrap();
            assert!(ferro.plan_upgrade(&[]).unwrap().notes.is_empty());
            assert!(ferro.withdrawn().unwrap().is_empty());
        }
    }
}

/// `ferro tap remove --force` leaves the formula of what is installed: a withdrawn version is
/// not installed again from it, and what can be done is said.
#[test]
fn a_removed_registry_does_not_give_back_what_it_withdrew() {
    let prepare = |other: bool| {
        move || {
            let mut acme = Published::new(Some("key"));
            install(&mut acme.ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
            acme.withdraw("1.1.0");
            // What it advised instead cannot be had any more.
            let file = acme.source.join("formulas/tool/1.1.0.withdrawn");
            let text = std::fs::read_to_string(&file).unwrap();
            std::fs::write(file, text + "instead = \"1.1.1\"\n").unwrap();
            acme.update(Some("key"));
            let there = acme.ferro.withdrawn().unwrap().remove(0);
            assert_eq!(there.withdrawal.instead.as_deref(), Some("1.1.1"));
            acme.ferro.tap_remove("acme", true).unwrap();
            if other {
                acme.world.publish("other", "tool", "9.0.0", &[]);
            }
            let Published { world, ferro, .. } = acme;
            drop(ferro);
            world
        }
    };
    let world = prepare(false)();
    let ferro = world.ferro();
    let told = refusal(force(&ferro, "tool"));
    assert!(told.contains("`acme` withdrew 1.1.0"), "{told}");
    let said = "Its registry was removed: `ferro uninstall tool` removes it";
    assert_eq!(world.told().remedy, said);
    assert_eq!(ferro.unfollowed().unwrap(), []);
    assert_eq!(world.told().withdrawal.instead, None);
    drop(ferro);
    let ran = every_command_works(prepare(true));
    let another = "ferro install --force other/tool";
    assert_eq!(ran, ["ferro uninstall tool", another]);
    let ran = every_command_works(|| {
        let world = prepare(true)();
        world.publish("test", "tool", "1.2.0", &[]);
        beside(&mut world.ferro(), "test/tool@1.2.0").unwrap();
        world
    });
    assert_eq!(ran[0], "ferro switch tool 1.2.0");
}

/// What is remembered is what the registry says now, and only of one that is signed.
#[test]
fn only_what_a_signature_covers_is_remembered() {
    let count = |ferro: &Ferro| ferro.withdrawn().unwrap().len();
    // Taken back, as the registry is signed again.
    let (mut acme, _) = remembered();
    assert_eq!(count(&acme.ferro), 1);
    let file = acme.source.join("formulas/tool/1.1.0.withdrawn");
    std::fs::remove_file(file).unwrap();
    acme.update(Some("key"));
    acme.ferro.tap_remove("acme", true).unwrap();
    assert_eq!(count(&acme.world.ferro()), 0);

    // Without a signature, it is known while the registry is there and says so.
    let mut acme = Published::new(None);
    install(&mut acme.ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    acme.withdraw("1.1.0");
    acme.update(None);
    assert_eq!(count(&acme.ferro), 1);
    assert!(acme.ferro.db.seen_withdrawals().unwrap().is_empty());
    acme.ferro.tap_remove("acme", true).unwrap();
    let ferro = &acme.ferro;
    assert_eq!(count(ferro), 0);
    assert_eq!(ferro.unfollowed().unwrap()[0].lost, Lost::Removed);

    // Nor does another one, under the same name, have what the signed one withdrew.
    let (mut acme, before) = remembered();
    acme.ferro.tap_remove("acme", true).unwrap();
    let before = before.to_str().unwrap();
    acme.ferro.tap_add("acme", before, None).unwrap();
    assert_eq!(count(&acme.ferro), 0);
    acme.ferro.tap_remove("acme", true).unwrap();
    assert_eq!(count(&acme.world.ferro()), 0);
}
