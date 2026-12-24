//! What the registries withdrew: refused however it is asked for, told where it is
//! installed, and never taken away.

use ferro_testkit::{Entry, TempDir, TestServer, publish_tool, tar_gz};

use super::*;

struct World {
    dir: TempDir,
    server: TestServer,
}

const WHY: &str = "it sends the environment away";

impl World {
    /// `tool` 1.0.0, 1.1.0 and 1.1.1 in the registry `acme`.
    fn new() -> World {
        let world = World {
            dir: TempDir::new("withdrawn"),
            server: TestServer::start(),
        };
        for version in ["1.0.0", "1.1.0", "1.1.1"] {
            world.publish("acme", "tool", version, &[]);
        }
        world
    }

    fn paths(&self) -> Paths {
        Paths::at(self.dir.path().join("ferro"))
    }

    fn publish(&self, registry: &str, name: &str, version: &str, needs: &[&str]) -> PathBuf {
        let registries = self.paths().registries();
        publish_tool(&self.server, &registries, registry, name, version, needs)
    }

    fn withdraw_as(&self, severity: WithdrawalSeverity, what: &str, instead: Option<&str>) {
        self.withdraw_from("acme", severity, what, instead);
    }

    fn withdraw_from(
        &self,
        registry: &str,
        severity: WithdrawalSeverity,
        what: &str,
        instead: Option<&str>,
    ) {
        let (name, version) = match what.split_once('@') {
            Some((name, version)) => (name, Some(version)),
            None => (what, None),
        };
        let request = WithdrawalRequest {
            name,
            version,
            severity,
            reason: WHY,
            instead,
        };
        withdraw_version(&self.paths().registries().join(registry), &request).unwrap();
    }

    fn withdraw(&self, what: &str) {
        self.withdraw_as(WithdrawalSeverity::Dangerous, what, None);
    }

    fn remove(&self, version: &str) {
        let tool = self.paths().registries().join("acme/formulas/tool");
        std::fs::remove_file(tool.join(format!("tool-{version}.toml"))).unwrap();
    }

    /// Opened after publishing: the registries are read when FERRO starts.
    fn ferro(&self) -> Ferro {
        Ferro::open(self.paths()).unwrap()
    }

    fn installed(&self) -> Vec<String> {
        let packages = self.ferro().list().unwrap();
        let named = packages.iter();
        named.map(|p| format!("{} {}", p.name, p.version)).collect()
    }

    /// The only installed version that was withdrawn.
    fn told(&self) -> WithdrawnPackage {
        let mut told = self.ferro().withdrawn().unwrap();
        told.retain(|w| !w.kept || w.version == "1.1.0");
        assert_eq!(told.len(), 1, "{told:?}");
        told.remove(0)
    }
}

/// What is noted for the shell hook goes as soon as the same version is that of another
/// registry, also by a rollback.
#[test]
fn what_is_noted_follows_what_is_installed() {
    let world = World::new();
    world.publish("other", "tool", "1.1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, "other/tool@1.1.0", InstallOptions::default()).unwrap();
    install(&mut ferro, "acme/tool@1.1.0", FORCE).unwrap();
    drop(ferro);
    let noted = world.paths().withdrawn_file();
    assert!(!noted.exists());
    for how in ["rollback", "install"] {
        world.withdraw("tool@1.1.0");
        let mut ferro = world.ferro();
        let text = std::fs::read_to_string(&noted).unwrap();
        assert!(
            text.starts_with("tool\t1.1.0\tregistry `acme` withdrew it"),
            "{text}"
        );
        if how == "rollback" {
            let undo = ferro.plan_rollback(None).unwrap();
            ferro.rollback(&undo, &mut Silent).unwrap();
        } else {
            install(&mut ferro, "other/tool@1.1.0", FORCE).unwrap();
        }
        assert!(!noted.exists(), "{how}");
        let file = world
            .paths()
            .registries()
            .join("acme/formulas/tool/1.1.0.withdrawn");
        std::fs::remove_file(file).unwrap();
        drop(ferro);
        world.publish("acme", "tool", "1.1.0", &[]);
        install(&mut world.ferro(), "acme/tool@1.1.0", FORCE).unwrap();
    }
}

/// The commands between backquotes in what is told.
fn commands(told: &str) -> Vec<String> {
    let quoted = told.split('`').skip(1).step_by(2);
    quoted
        .filter(|text| text.starts_with("ferro "))
        .map(str::to_owned)
        .collect()
}

/// Runs a command that was proposed, as it is written.
fn run(ferro: &mut Ferro, command: &str) -> Result<(), Error> {
    let words: Vec<&str> = command.split(' ').skip(1).collect();
    match words[..] {
        ["upgrade", ref names @ ..] => {
            let names: Vec<String> = names.iter().map(|&n| n.to_owned()).collect();
            let plan = ferro.plan_upgrade(&names)?;
            assert!(!plan.steps.is_empty(), "`{command}` does nothing");
            ferro.install(&plan, &mut Silent).map(drop)
        }
        ["install", "--force", what] => install(ferro, what, FORCE),
        ["install", "--side-by-side", what] => beside(ferro, what),
        ["install", what] => install(ferro, what, InstallOptions::default()),
        ["switch", name, version] => ferro.switch(name, version).map(drop),
        ["unpin", name] => ferro.unpin(name).map(drop),
        ["uninstall", ref targets @ ..] => {
            for target in targets {
                match target.split_once('@') {
                    Some((name, version)) => ferro.remove_kept(name, version)?,
                    None => ferro.uninstall(target, false)?,
                };
            }
            Ok(())
        }
        _ => panic!("`{command}`"),
    }
}

const FORCE: InstallOptions = InstallOptions {
    force: true,
    no_dependencies: false,
    build_from_source: false,
};

fn install(ferro: &mut Ferro, what: &str, options: InstallOptions) -> Result<(), Error> {
    let plan = ferro.plan_install(&[Target::parse(what).unwrap()], options)?;
    ferro.install(&plan, &mut Silent).map(drop)
}

fn beside(ferro: &mut Ferro, what: &str) -> Result<(), Error> {
    let plan = ferro.plan_side_by_side(what)?;
    ferro.install_side_by_side(&plan, &mut Silent).map(drop)
}

/// The refusal says which registry, when, how bad, why, and what to use.
fn refused<T: std::fmt::Debug>(result: Result<T, Error>) {
    let refused = result.unwrap_err().to_string();
    let today = today();
    let said = format!("`acme` withdrew 1.1.0 on {today} as dangerous: \"{WHY}\"; use 1.1.1");
    assert!(refused.contains(&said), "{refused}");
    // And nothing else: not that the resolver found no version.
    assert!(refused.contains(" cannot be "), "{refused}");
}

#[test]
fn a_withdrawn_version_is_refused_whoever_insists() {
    let world = World::new();
    // It was installed once: the cache has it.
    let mut ferro = world.ferro();
    install(&mut ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    ferro.uninstall("tool", false).unwrap();
    let bundle = {
        install(&mut ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
        let bundle = ferro.bundle_export().unwrap();
        ferro.uninstall("tool", false).unwrap();
        bundle
    };
    drop(ferro);
    world.withdraw_as(WithdrawalSeverity::Dangerous, "tool@1.1.0", Some("1.1.1"));

    let mut ferro = world.ferro();
    for what in ["tool@1.1.0", "acme/tool@1.1.0"] {
        refused(install(&mut ferro, what, InstallOptions::default()));
        refused(install(&mut ferro, what, FORCE));
    }
    refused(ferro.plan_rollback(None));
    refused(ferro.plan_bundle(&bundle));
    install(&mut ferro, "tool@1.0.0", InstallOptions::default()).unwrap();
    refused(beside(&mut ferro, "tool@1.1.0"));
    assert_eq!(world.installed(), ["tool 1.0.0"]);
    // The others are as before.
    beside(&mut ferro, "tool@1.1.1").unwrap();
}

/// A formula that did not come from the registry's files: kept by FERRO, or in a bundle.
#[test]
fn a_formula_kept_elsewhere_is_no_way_round() {
    let world = World::new();
    let mut ferro = world.ferro();
    install(&mut ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    let mut kept = ferro.bundle_export().unwrap();
    kept.packages[0].formula = ferro.installed("tool").unwrap().unwrap().formula;
    ferro.uninstall("tool", false).unwrap();
    drop(ferro);
    world.withdraw_as(WithdrawalSeverity::Dangerous, "tool@1.1.0", Some("1.1.1"));
    refused(world.ferro().plan_bundle(&kept));
}

#[test]
fn a_kept_version_that_was_withdrawn_is_not_made_active() {
    let world = World::new();
    let mut ferro = world.ferro();
    install(&mut ferro, "tool@1.1.1", InstallOptions::default()).unwrap();
    beside(&mut ferro, "tool@1.1.0").unwrap();
    beside(&mut ferro, "tool@1.0.0").unwrap();
    drop(ferro);
    world.withdraw_as(WithdrawalSeverity::Dangerous, "tool@1.1.0", Some("1.1.1"));

    let mut ferro = world.ferro();
    refused(ferro.switch("tool", "1.1.0"));
    ferro.switch("tool", "1.0.0").unwrap();
    // It is still there, and told with the command that removes it.
    let told = world.told();
    assert!(told.kept);
    assert_eq!(told.remedy, "`ferro uninstall tool@1.1.0` removes it");
    ferro.remove_kept("tool", "1.1.0").unwrap();
    drop(ferro);
    assert!(world.ferro().withdrawn().unwrap().is_empty());
}

#[test]
fn what_is_installed_keeps_working_and_is_told() {
    let world = World::new();
    let mut ferro = world.ferro();
    install(&mut ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    drop(ferro);
    world.withdraw("tool@1.1.0");
    let mut ferro = world.ferro();
    // Asking for it: it is there, and why it should not be is said.
    let asked = [Target::parse("tool@1.1.0").unwrap()];
    let plan = ferro
        .plan_install(&asked, InstallOptions::default())
        .unwrap();
    assert!(plan.steps.is_empty());
    assert_eq!(plan.withdrawn, [world.told()]);
    ferro.cleanup(true, false).unwrap();
    ferro.autoremove().unwrap();
    let command = std::process::Command::new(world.paths().bin().join("tool"));
    let output = { command }.output().unwrap();
    assert!(String::from_utf8_lossy(&output.stdout).contains("1.1.0"));
}

#[test]
fn an_upgrade_goes_up_and_never_down() {
    let world = World::new();
    let mut ferro = world.ferro();
    install(&mut ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    drop(ferro);
    world.withdraw("tool@1.1.0");

    // A higher version: that is what an upgrade is for.
    let ferro = world.ferro();
    let outdated = ferro.outdated().unwrap();
    assert_eq!(outdated[0].available, "1.1.1");
    assert_eq!(outdated[0].withdrawn.as_ref().unwrap().reason, WHY);
    assert_eq!(world.told().newer.as_deref(), Some("1.1.1"));
    let plan = ferro.plan_upgrade(&[]).unwrap();
    assert_eq!(plan.steps[0].formula.package.version, "1.1.1");
    assert!(plan.withdrawn.is_empty());

    // Only a lower one: said, with the command, and not run.
    world.remove("1.1.1");
    let mut ferro = world.ferro();
    assert!(ferro.outdated().unwrap().is_empty());
    let plan = ferro.plan_upgrade(&[]).unwrap();
    assert!(plan.steps.is_empty() && plan.up_to_date.is_empty());
    let told = world.told();
    assert_eq!(plan.withdrawn, std::slice::from_ref(&told));
    assert_eq!(told.newer, None);
    let command = "ferro install --force acme/tool@1.0.0";
    assert!(told.remedy.contains(command), "{}", told.remedy);
    ferro.install(&plan, &mut Silent).unwrap();
    assert_eq!(world.installed(), ["tool 1.1.0"]);
    // The command does what is said.
    install(&mut ferro, "acme/tool@1.0.0", FORCE).unwrap();
    assert_eq!(world.installed(), ["tool 1.0.0"]);
}

#[test]
fn a_pin_holds_a_withdrawn_version_and_is_named() {
    let world = World::new();
    let mut ferro = world.ferro();
    install(&mut ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    ferro.pin("tool").unwrap();
    drop(ferro);
    world.withdraw("tool@1.1.0");
    let plan = world.ferro().plan_upgrade(&[]).unwrap();
    assert!(plan.steps.is_empty());
    assert_eq!(plan.held.len(), 1);
    assert_eq!(
        plan.withdrawn[0].remedy,
        "`ferro unpin tool`, then `ferro upgrade tool` puts 1.1.1 in its place"
    );
}

/// Another registry has a package of the same name: it is not the one the user has.
#[test]
fn a_withdrawn_package_is_not_replaced_from_another_registry() {
    let world = World::new();
    let mut ferro = world.ferro();
    install(&mut ferro, "tool@1.1.1", InstallOptions::default()).unwrap();
    drop(ferro);
    world.publish("other", "tool", "9.0.0", &[]);
    world.publish("other", "tool", "1.1.1", &[]);
    world.withdraw("tool");
    let mut ferro = world.ferro();
    assert!(ferro.plan_upgrade(&[]).unwrap().steps.is_empty());
    for (what, options) in [
        ("tool", FORCE),
        ("tool@9.0.0", InstallOptions::default()),
        ("tool@1.1.1", FORCE),
    ] {
        let refused = install(&mut ferro, what, options).unwrap_err().to_string();
        let said = "tool cannot be installed: registry `acme` withdrew it";
        assert!(refused.starts_with(said), "{what}: {refused}");
    }
    let told = world.told();
    assert!(told.remedy.contains("`ferro uninstall tool` removes it"));
    // The other registry is not touched: its package is there for who names it.
    ferro.uninstall("tool", false).unwrap();
    install(&mut ferro, "other/tool@1.1.1", InstallOptions::default()).unwrap();
    drop(ferro);
    let ferro = world.ferro();
    assert!(ferro.withdrawn().unwrap().is_empty());
    assert_eq!(ferro.plan_upgrade(&[]).unwrap().steps.len(), 1);
}

#[test]
fn a_dependency_that_was_withdrawn_is_not_installed() {
    let world = World::new();
    world.publish("acme", "app", "1.0.0", &["tool >=1.1"]);
    world.withdraw("tool@1.1.0");
    let plan = |world: &World| {
        let app = [Target::parse("app").unwrap()];
        world.ferro().plan_install(&app, InstallOptions::default())
    };
    let steps = plan(&world).unwrap().steps;
    assert_eq!(steps[0].formula.package.version, "1.1.1");
    // Nothing answers any more: the withdrawal is why.
    world.remove("1.1.1");
    let conflict = plan(&world).unwrap_err().to_string();
    assert!(conflict.contains("available: 1.0.0"), "{conflict}");
    assert!(conflict.contains("`acme` withdrew 1.1.0"), "{conflict}");
    world.withdraw("tool");
    let refused = plan(&world).unwrap_err().to_string();
    let said = "app cannot be installed: it needs tool, and registry `acme` withdrew it on ";
    assert!(refused.starts_with(said), "{refused}");
}

#[test]
fn audit_and_doctor_fail_for_what_is_dangerous_and_warn_for_what_is_broken() {
    for (severity, expected) in [
        (WithdrawalSeverity::Dangerous, Status::Failure),
        (WithdrawalSeverity::Broken, Status::Warning),
    ] {
        for kept in [false, true] {
            let world = World::new();
            let mut ferro = world.ferro();
            if kept {
                install(&mut ferro, "tool@1.1.1", InstallOptions::default()).unwrap();
                beside(&mut ferro, "tool@1.1.0").unwrap();
            } else {
                install(&mut ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
            }
            let doctor = |ferro: &Ferro| {
                let mut checks = ferro.doctor().into_iter();
                checks.find(|check| check.name == "withdrawn")
            };
            assert!(doctor(&ferro).is_none());
            assert_eq!(ferro.audit(&[]).unwrap()[0].status, Status::Ok);
            drop(ferro);
            world.withdraw_as(severity, "tool@1.1.0", None);
            let ferro = world.ferro();
            let check = doctor(&ferro).unwrap();
            assert_eq!(check.status, expected);
            assert!(check.detail.contains(WHY), "{}", check.detail);
            let audit = ferro.audit(&[]).unwrap().remove(0);
            assert_eq!(audit.status, expected);
            // Once, with what to do.
            assert_eq!(audit.notes.len(), 1, "{:?}", audit.notes);
            assert!(audit.notes[0].contains("`ferro "), "{:?}", audit.notes);
        }
    }
}

#[test]
fn info_says_what_was_withdrawn() {
    let world = World::new();
    let mut ferro = world.ferro();
    install(&mut ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    drop(ferro);
    let info = |what: &str| world.ferro().info(&Target::parse(what).unwrap());
    assert!(info("tool").unwrap().withdrawn.is_empty());
    world.withdraw("tool@1.1.0");
    let about = info("tool").unwrap();
    assert_eq!(about.formula.package.version, "1.1.1");
    assert_eq!(about.withdrawn[0].version, "1.1.0");
    // Nothing is left of it but what is installed.
    world.withdraw("tool");
    let about = info("tool").unwrap();
    assert_eq!(about.formula.package.version, "1.1.0");
    assert_eq!(about.withdrawn.len(), 2);
    assert!(info("tool@1.0.0").is_err());
}

#[test]
fn the_graph_shows_a_withdrawn_package_on_its_way_out() {
    let world = World::new();
    let mut ferro = world.ferro();
    install(&mut ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    drop(ferro);
    world.withdraw_as(WithdrawalSeverity::Broken, "tool@1.1.0", Some("1.1.1"));
    let graph = world.ferro().graph(&[]).unwrap();
    let retired = graph.package("tool").unwrap().retired.as_ref().unwrap();
    assert_eq!(
        retired.to_string(),
        format!(
            "withdrawn since {}: it is broken according to the registry `acme`: \"{WHY}\"; tool@1.1.1 replaces it",
            today()
        )
    );
}

#[test]
fn a_formula_is_not_brought_to_a_withdrawn_version() {
    let world = World::new();
    let file = world
        .paths()
        .registries()
        .join("acme/formulas/tool/tool-1.0.0.toml");
    world.withdraw("tool@1.1.0");
    let ferro = world.ferro();
    let bump = |version| {
        ferro
            .formula_bump(&file, Some(version), true, None)
            .unwrap()
    };
    assert_eq!(bump("1.1.0").status, "skipped");
    assert!(bump("1.1.0").reason.unwrap().contains(WHY));
    assert_eq!(bump("1.2.0").status, "available");
}

/// The registry says it: that its version is no longer offered is not said as well.
#[test]
fn a_signed_registry_is_audited_with_one_reason() {
    let key = Some("root.key");
    let mut acme = Published::new(key);
    install(&mut acme.ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    assert_eq!(acme.ferro.audit(&[]).unwrap()[0].status, Status::Ok);
    acme.withdraw("1.1.0");
    acme.remove("tool", "1.1.1");
    acme.update(key);
    let audit = acme.ferro.audit(&[]).unwrap().remove(0);
    assert_eq!(audit.status, Status::Warning);
    let [note] = &audit.notes[..] else {
        panic!("{:?}", audit.notes)
    };
    assert!(note.contains(WHY), "{note}");
}

// ----- The same name in another registry --------------------------------------------------

fn plan(world: &World, what: &str) -> Result<Plan, Error> {
    let what = [Target::parse(what).unwrap()];
    world.ferro().plan_install(&what, InstallOptions::default())
}

/// Not installed yet: the user chooses, and the command that is given does it.
#[test]
fn a_withdrawn_package_is_not_taken_from_another_registry_in_silence() {
    let world = World::new();
    world.publish("other", "tool", "9.0.0", &[]);
    world.withdraw("tool");
    for what in ["tool", "tool@9.0.0"] {
        let refused = plan(&world, what).unwrap_err().to_string();
        assert!(refused.contains("registry `acme` withdrew it"), "{refused}");
        assert!(refused.contains(WHY), "{refused}");
        let command = what.replace("tool", "ferro install other/tool");
        assert_eq!(commands(&refused), [command.as_str()]);
        let mut ferro = world.ferro();
        run(&mut ferro, &command).unwrap();
        assert_eq!(ferro.installed("tool").unwrap().unwrap().registry, "other");
        ferro.uninstall("tool", false).unwrap();
    }

    // The same for the version a directory asks for, and for one put beside another.
    let mut ferro = world.ferro();
    let want = ferro_project::Want::parse("9").unwrap();
    let refused = ferro
        .plan_tool(None, "tool", &want)
        .unwrap_err()
        .to_string();
    assert_eq!(commands(&refused), ["ferro install other/tool@9"]);
    // With nothing to put it beside, it is the one.
    install(&mut ferro, "other/tool@9.0.0", InstallOptions::default()).unwrap();
    ferro.uninstall("tool", false).unwrap();
    let refused = ferro.plan_side_by_side("tool@9.0.0").unwrap_err();
    let refused = refused.to_string();
    assert_eq!(commands(&refused), ["ferro install other/tool@9.0.0"]);
    drop(ferro);
    let world = World::new();
    installed(&world, &[]);
    world.publish("other", "tool", "9.0.0", &[]);
    world.withdraw("tool");
    let mut ferro = world.ferro();
    let refused = ferro.plan_side_by_side("tool@9.0.0").unwrap_err();
    let command = "ferro install --side-by-side other/tool@9.0.0";
    assert_eq!(commands(&refused.to_string()), [command]);
    run(&mut ferro, command).unwrap();
    let refused = ferro.plan_tool(None, "tool", &ferro_project::Want::parse("1.0").unwrap());
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("`acme` withdrew it")
    );

    // One that cannot be installed here is not proposed.
    let world = World::new();
    let file = world.publish("other", "tool", "9.0.0", &[]);
    let text = std::fs::read_to_string(&file).unwrap();
    let elsewhere = text.replace("os = \"linux\"", "os = \"macos\"");
    let elsewhere = match cfg!(target_os = "linux") {
        true => elsewhere.replace("[\"macos\", \"linux\"]", "[\"macos\"]"),
        false => return,
    };
    let once = elsewhere.find("[[binary]]").unwrap();
    let half = elsewhere[once..]
        .match_indices("[[binary]]")
        .nth(2)
        .unwrap()
        .0;
    let install = elsewhere.find("[install]").unwrap();
    let elsewhere = format!("{}{}", &elsewhere[..once + half], &elsewhere[install..]);
    std::fs::write(&file, elsewhere).unwrap();
    world.withdraw("tool");
    let refused = plan(&world, "tool").unwrap_err().to_string();
    assert!(refused.contains("`acme` withdrew it"), "{refused}");
    assert_eq!(commands(&refused), Vec::<String>::new());
}

#[test]
fn a_dependency_is_not_taken_from_another_registry_in_silence() {
    let world = World::new();
    world.publish("acme", "app", "1.0.0", &["tool"]);
    world.publish("other", "tool", "9.0.0", &[]);
    world.publish("other", "theirs", "1.0.0", &["tool"]);
    world.withdraw("tool");
    let refused = plan(&world, "app").unwrap_err().to_string();
    let said = "app cannot be installed: it needs tool, and registry `acme` withdrew it on ";
    assert!(refused.starts_with(said), "{refused}");
    // What `other` needs of itself is its own: told, and not refused.
    let own = plan(&world, "theirs").unwrap();
    assert_eq!(own.steps.len(), 2);
    assert!(own.notes[0].contains("registry `acme` withdrew its own tool"));
    // The command that is given, then the first one again.
    let mut ferro = world.ferro();
    for command in commands(&refused) {
        run(&mut ferro, &command).unwrap();
    }
    install(&mut ferro, "app", InstallOptions::default()).unwrap();
    assert_eq!(world.installed().len(), 2);
}

/// A registry that was added cannot keep anybody from FERRO's own packages, whatever it
/// withdraws: this is said, and that is all.
#[test]
fn a_registry_cannot_withdraw_an_official_package() {
    let world = World::new();
    let official = ferro_registry::RegistrySet::official();
    let platform = world.ferro().platform;
    let mut names = official.formulas().map(|(_, f)| f);
    let theirs = names.find(|f| f.binary_for(platform).is_some()).unwrap();
    let name = theirs.package.name.as_str();
    world.withdraw(name);
    world.publish("acme", "app", "1.0.0", &[name]);
    world.publish("other", "app2", "1.0.0", &[name]);
    for what in [name.to_owned(), "app2".to_owned()] {
        let plan = plan(&world, &what).unwrap();
        let step = plan.steps.iter().find(|s| s.formula.package.name == name);
        assert_eq!(step.unwrap().registry, "official");
        let said = format!("registry `acme` withdrew its own {name}");
        assert!(plan.notes[0].contains(&said), "{:?}", plan.notes);
    }
    // Also where it takes the place of one that came from a file.
    let copy = world.dir.path().join("copy.toml");
    std::fs::rename(world.publish("other", name, "0.0.1", &[]), &copy).unwrap();
    let mut ferro = world.ferro();
    let copy = copy.to_str().unwrap();
    install(&mut ferro, copy, InstallOptions::default()).unwrap();
    let upgrade = ferro.plan_upgrade(&[]).unwrap();
    assert_eq!(upgrade.steps[0].registry, "official");
    let said = format!("registry `acme` withdrew its own {name}");
    assert!(upgrade.notes[0].contains(&said), "{:?}", upgrade.notes);
    ferro.uninstall(name, false).unwrap();
    drop(ferro);
    // For its own package, it withdrew its own.
    let refused = plan(&world, "app").unwrap_err().to_string();
    let command = format!("`ferro install official/{name}`");
    assert!(refused.contains(&command), "{refused}");
}

#[test]
fn info_is_about_the_package_that_is_installed() {
    let world = World::new();
    let mut ferro = world.ferro();
    install(&mut ferro, "acme/tool@1.1.0", InstallOptions::default()).unwrap();
    drop(ferro);
    world.publish("other", "tool", "9.0.0", &[]);
    world.withdraw("tool@1.1.0");
    // What its registry has now, while another one has the name too.
    let about = world.ferro().info(&Target::parse("tool").unwrap()).unwrap();
    assert_eq!(about.registry, "acme");
    assert_eq!(about.formula.package.version, "1.1.1");
    assert_eq!(about.withdrawn.len(), 1);
    world.withdraw("tool");
    let about = world.ferro().info(&Target::parse("tool").unwrap()).unwrap();
    assert_eq!(about.registry, "acme");
    assert_eq!(about.withdrawn.len(), 2);
}

// ----- What is proposed --------------------------------------------------------------------

/// Each command told for `tool`, run in a copy of its own of what `prepare` makes.
fn every_command_works(prepare: impl Fn() -> World) -> Vec<String> {
    let remedy = prepare().told().remedy;
    let mut done = Vec::new();
    // `ferro unpin` goes with the one that follows it.
    let ways: Vec<Vec<String>> = {
        let mut ways: Vec<Vec<String>> = Vec::new();
        for command in commands(&remedy) {
            match ways.last_mut() {
                Some(last) if last.iter().all(|c| c.starts_with("ferro unpin")) => {
                    last.push(command);
                }
                _ => ways.push(vec![command]),
            }
        }
        ways
    };
    assert!(!ways.is_empty(), "{remedy}");
    for way in ways {
        let world = prepare();
        let mut ferro = world.ferro();
        for command in &way {
            let ran = run(&mut ferro, command);
            assert!(ran.is_ok(), "`{command}` of \"{remedy}\": {ran:?}");
        }
        let left = ferro.withdrawn().unwrap();
        assert!(left.iter().all(|w| w.kept), "{way:?}: {left:?}");
        done.extend(way);
    }
    done
}

/// With `tool` 1.1.0, asked for as `names` too, and withdrawn after that.
fn installed(world: &World, names: &[&str]) {
    let mut ferro = world.ferro();
    install(&mut ferro, "acme/tool@1.1.0", InstallOptions::default()).unwrap();
    for name in names {
        install(&mut ferro, name, InstallOptions::default()).unwrap();
    }
}

#[test]
fn what_needs_a_withdrawn_package_is_removed_with_it() {
    let ran = every_command_works(|| {
        let world = World::new();
        world.publish("acme", "app", "1.0.0", &["tool"]);
        world.publish("acme", "over", "1.0.0", &["app"]);
        installed(&world, &["app", "over"]);
        beside(&mut world.ferro(), "tool@1.0.0").unwrap();
        world.withdraw("tool");
        world
    });
    assert_eq!(ran, ["ferro uninstall over app tool@1.0.0 tool"]);
}

#[test]
fn a_good_version_kept_beside_is_the_way_back() {
    for pinned in [false, true] {
        let ran = every_command_works(|| {
            let world = World::new();
            installed(&world, &[]);
            let mut ferro = world.ferro();
            beside(&mut ferro, "tool@1.0.0").unwrap();
            if pinned {
                ferro.pin("tool").unwrap();
            }
            world.withdraw("tool@1.1.0");
            world.remove("1.1.1");
            world
        });
        assert!(
            ran.contains(&"ferro switch tool 1.0.0".to_owned()),
            "{ran:?}"
        );
        assert_eq!(ran[0] == "ferro unpin tool", pinned, "{ran:?}");
    }
}

/// `ferro upgrade tool` does not tell to run `ferro upgrade tool`.
#[test]
fn what_keeps_the_next_version_out_is_named() {
    let prepare = |requirement: &'static str| {
        move || {
            let world = World::new();
            world.publish("acme", "app", "1.0.0", &[requirement]);
            installed(&world, &["app"]);
            world.withdraw("tool@1.1.0");
            world
        }
    };
    let world = prepare("tool <1.1.1")();
    let told = world.told();
    assert_eq!(told.newer, None);
    let said = "app 1.0.0 needs tool <1.1.1, which keeps 1.1.1 out: `ferro install --force acme/tool@1.0.0`";
    assert!(told.remedy.starts_with(said), "{}", told.remedy);
    let plan = world.ferro().plan_upgrade(&["tool".to_owned()]).unwrap();
    assert!(plan.steps.is_empty());
    assert_eq!(plan.withdrawn, [told]);
    assert!(plan.up_to_date.is_empty(), "{:?}", plan.up_to_date);
    every_command_works(prepare("tool <1.1.1"));
    // Nor is an older one proposed that it does not accept.
    let ran = every_command_works(prepare("tool >=1.1.0, <1.1.1"));
    assert_eq!(ran, ["ferro uninstall app tool"]);
    // Where all go up together.
    let ran = every_command_works(|| {
        let world = prepare("tool <1.1.1")();
        world.publish("acme", "app", "2.0.0", &["tool"]);
        world
    });
    assert_eq!(ran, ["ferro upgrade"]);
}

/// What nobody asked for is told as well: what is installed now rests on it.
#[test]
fn a_withdrawn_dependency_that_is_there_is_told() {
    let world = World::new();
    world.publish("acme", "app", "1.0.0", &["tool"]);
    installed(&world, &["app"]);
    world.withdraw("tool@1.1.0");
    world.publish("acme", "direct", "1.0.0", &["tool"]);
    world.publish("acme", "over", "1.0.0", &["app"]);
    world.publish("acme", "app", "2.0.0", &["tool"]);
    world.publish("acme", "aside", "1.0.0", &[]);
    let told = world.told();
    for what in ["direct", "over"] {
        let plan = plan(&world, what).unwrap();
        assert_eq!(plan.steps.len(), 1, "{what}");
        assert_eq!(plan.withdrawn, std::slice::from_ref(&told), "{what}");
        assert!(plan.already_installed.is_empty());
    }
    let ferro = world.ferro();
    let both = ["direct", "tool"].map(|what| Target::parse(what).unwrap());
    let plan_both = ferro.plan_install(&both, InstallOptions::default());
    assert_eq!(plan_both.unwrap().withdrawn.len(), 1);
    let beside = ferro.plan_side_by_side("direct@1.0.0").unwrap();
    assert_eq!(beside.withdrawn, std::slice::from_ref(&told));
    // The upgrade of what needs it, which leaves it.
    ferro.db.pin("tool", "1.1.0").unwrap();
    let plan = ferro.plan_upgrade(&["app".to_owned()]).unwrap();
    assert_eq!((plan.steps.len(), plan.withdrawn.len()), (1, 1));
    ferro.db.unpin("tool").unwrap();
    // Not where it goes, nor where nothing needs it.
    assert!(ferro.plan_upgrade(&[]).unwrap().withdrawn.is_empty());
    let aside = [Target::parse("aside").unwrap()];
    let aside = ferro.plan_install(&aside, InstallOptions::default());
    assert!(aside.unwrap().withdrawn.is_empty());
}

/// A new version that needs a version that was withdrawn, and not the package, is left out
/// as well: it is said, and nothing is called up to date.
#[test]
fn a_version_left_out_for_what_it_needs_is_told() {
    let world = World::new();
    world.publish("acme", "app", "1.0.0", &["tool"]);
    let mut ferro = world.ferro();
    install(&mut ferro, "acme/tool@1.0.0", InstallOptions::default()).unwrap();
    install(&mut ferro, "app", InstallOptions::default()).unwrap();
    drop(ferro);
    let need = "tool >=1.1.0, <1.1.1";
    world.publish("acme", "app", "2.0.0", &[need]);
    world.withdraw("tool@1.1.0");
    // That of another registry is another package.
    world.publish("other", "tool", "1.1.0", &[]);
    let today = today();
    let said = format!(
        "app 2.0.0 is left out: it needs {need}, and registry `acme` withdrew 1.1.0 on {today} as dangerous: \"{WHY}\""
    );
    let mut ferro = world.ferro();
    for names in [vec![], vec!["app".to_owned()]] {
        let plan = ferro.plan_upgrade(&names).unwrap();
        assert_eq!(plan.notes, std::slice::from_ref(&said));
        assert!(plan.up_to_date.is_empty(), "{:?}", plan.up_to_date);
    }
    // A pin is reason enough.
    ferro.db.pin("app", "1.0.0").unwrap();
    let pinned = ferro.plan_upgrade(&[]).unwrap();
    assert_eq!(
        (pinned.held.len(), pinned.notes.len()),
        (1, 0),
        "{pinned:?}"
    );
    ferro.db.unpin("app").unwrap();
    let impact = ferro
        .upgrade_impact(&["app".to_owned()], &crate::CaskOptions::default())
        .unwrap();
    let why = impact.held[0].unusable.as_ref().unwrap();
    assert!(said.ends_with(why), "{why}");
    // Another one is installed in its place, unless it is the one asked for.
    ferro.uninstall("app", false).unwrap();
    for (what, notes) in [("app", 1), ("app@1", 0)] {
        let plan = plan(&world, what).unwrap();
        assert_eq!(plan.steps[0].formula.package.version, "1.0.0");
        assert_eq!(plan.notes.len(), notes, "{:?}", plan.notes);
    }
    // It is what it needs that counts, not that something was withdrawn.
    world.publish("acme", "app", "2.0.0", &["tool >=9"]);
    assert_eq!(plan(&world, "app").unwrap().notes, <[String; 0]>::default());
}

/// Without a registry of its own, a package follows the only one that has it; it does not
/// go to another one because the first withdrew its own.
#[test]
fn a_package_from_a_file_is_not_replaced_in_silence() {
    let prepare = || {
        let world = World::new();
        for registry in ["one", "other"] {
            world.publish(registry, "mine", "9.0.0", &[]);
        }
        world.publish("acme", "aside", "1.0.0", &[]);
        world.publish("acme", "needs", "1.0.0", &["mine"]);
        world.publish("acme", "needs9", "1.0.0", &["mine >=9"]);
        let file = world.publish("away", "mine", "1.0.0", &[]);
        let copy = world.dir.path().join("mine.toml");
        std::fs::copy(file, &copy).unwrap();
        std::fs::remove_dir_all(world.paths().registries().join("away")).unwrap();
        let mut ferro = world.ferro();
        install(
            &mut ferro,
            copy.to_str().unwrap(),
            InstallOptions::default(),
        )
        .unwrap();
        install(&mut ferro, "aside", InstallOptions::default()).unwrap();
        world.publish("acme", "aside", "2.0.0", &[]);
        world.withdraw_from("one", WithdrawalSeverity::Broken, "mine", None);
        world
    };
    let world = prepare();
    let ferro = world.ferro();
    let another =
        "`ferro install --force other/mine` installs the one of `other`, which is another package";
    for (names, steps) in [(vec![], 1), (vec!["mine".to_owned()], 0)] {
        let plan = ferro.plan_upgrade(&names).unwrap();
        // The others are upgraded all the same.
        assert_eq!(plan.steps.len(), steps, "{:?}", plan.steps);
        assert!(plan.steps.iter().all(|s| s.formula.package.name == "aside"));
        let [note] = &plan.notes[..] else {
            panic!("{:?}", plan.notes)
        };
        let said = "mine 1.0.0, installed from a formula file, stays as it is: registry `one` withdrew it on ";
        assert!(note.starts_with(said) && note.ends_with(another), "{note}");
        assert!(plan.up_to_date.is_empty());
    }
    let both = |needs: &str| {
        let both = [needs, "mine"].map(|what| Target::parse(what).unwrap());
        ferro.plan_install(&both, InstallOptions::default())
    };
    let plan = both("needs").unwrap();
    assert_eq!((plan.steps.len(), plan.notes.len()), (1, 1));
    let refused = both("needs9").unwrap_err().to_string();
    assert!(refused.starts_with("needs9 cannot be installed: it needs mine, and registry"));
    assert!(refused.ends_with(another), "{refused}");
    drop(ferro);
    run(&mut world.ferro(), &commands(another)[0]).unwrap();
    assert!(world.installed().contains(&"mine 9.0.0".to_owned()));
}

/// Something newer and good is not passed over because the newest cannot be had.
#[test]
fn a_good_version_below_the_newest_is_proposed() {
    for pinned in [false, true] {
        let prepare = || {
            let world = World::new();
            world.publish("acme", "tool", "2.0.0", &["nowhere"]);
            installed(&world, &[]);
            let mut ferro = world.ferro();
            beside(&mut ferro, "tool@1.0.0").unwrap();
            if pinned {
                ferro.pin("tool").unwrap();
            }
            world.withdraw("tool@1.1.0");
            world
        };
        let told = prepare().told();
        let why = "2.0.0 cannot take its place (`ferro upgrade tool` says why): ";
        assert!(told.remedy.starts_with(why), "{}", told.remedy);
        assert_eq!(told.newer, None);
        let ran = commands(&told.remedy).split_off(1);
        let last = "ferro uninstall tool@1.0.0 tool";
        let mut expected = vec!["ferro install acme/tool@1.1.1", last];
        if pinned {
            expected.insert(0, "ferro unpin tool");
        }
        assert_eq!(ran, expected);
        let world = prepare();
        let mut ferro = world.ferro();
        for command in &expected[..expected.len() - 1] {
            run(&mut ferro, command).unwrap();
        }
        assert_eq!(world.installed(), ["tool 1.1.1"]);
    }
}

/// Leaves nothing in a formula for the processor of this machine.
fn for_other_machines(file: &Path) {
    let text = std::fs::read_to_string(file).unwrap();
    let (this, other) = match cfg!(target_arch = "x86_64") {
        true => ("x86_64", "aarch64"),
        false => ("aarch64", "x86_64"),
    };
    let (head, rest) = text.split_once("\n[[binary]]").unwrap();
    let (binaries, install) = rest.split_once("\n[install]").unwrap();
    let mut kept = head.replace(&format!("\"{this}\""), &format!("\"{other}\""));
    kept = kept.replace(
        &format!("[\"{other}\", \"{other}\"]"),
        &format!("[\"{other}\"]"),
    );
    for binary in binaries.split("\n[[binary]]") {
        if binary.contains(other) {
            kept.push_str("\n[[binary]]");
            kept.push_str(binary);
        }
    }
    kept.push_str("\n[install]");
    kept.push_str(install);
    std::fs::write(file, kept).unwrap();
}

/// The advice of the registry may be for other machines, or a version above.
#[test]
fn the_advice_of_the_registry_is_followed_where_it_can_be() {
    let prepare = |instead: &'static str, here: bool| {
        move || {
            let world = World::new();
            world.publish("acme", "tool", "0.9.0", &[]);
            installed(&world, &[]);
            world.remove("1.1.1");
            let severity = WithdrawalSeverity::Broken;
            world.withdraw_as(severity, "tool@1.1.0", Some(instead));
            if !here {
                let tool = world.paths().registries().join("acme/formulas/tool");
                for_other_machines(&tool.join(format!("tool-{instead}.toml")));
            }
            world
        }
    };
    let ran = every_command_works(prepare("0.9.0", true));
    assert_eq!(ran[0], "ferro install --force acme/tool@0.9.0");
    let ran = every_command_works(prepare("1.0.0", false));
    assert_eq!(ran[0], "ferro install --force acme/tool@0.9.0");
    let ran = every_command_works(prepare("0.9.0", false));
    assert_eq!(ran[0], "ferro install --force acme/tool@1.0.0");

    // Nor is a later version that this machine cannot have spoken of.
    let world = World::new();
    installed(&world, &[]);
    world.withdraw("tool@1.1.0");
    let tool = world.paths().registries().join("acme/formulas/tool");
    for_other_machines(&tool.join("tool-1.1.1.toml"));
    let remedy = world.told().remedy;
    let said = "There is no version after it for this machine: `ferro install --force";
    assert!(remedy.starts_with(said), "{remedy}");
}

/// One package that was withdrawn does not keep the others where they are.
#[test]
fn a_withdrawn_dependency_does_not_stop_the_other_upgrades() {
    let world = World::new();
    world.publish("acme", "app", "1.0.0", &[]);
    world.publish("acme", "aside", "1.0.0", &[]);
    installed(&world, &["app", "aside"]);
    world.publish("acme", "app", "1.1.0", &[]);
    world.publish("acme", "app", "2.0.0", &["dep"]);
    world.publish("acme", "aside", "2.0.0", &[]);
    world.publish("acme", "dep", "1.0.0", &[]);
    world.withdraw("dep");
    let plan = world.ferro().plan_upgrade(&[]).unwrap();
    let steps = plan.steps.iter().map(|s| &s.formula.package);
    let steps: Vec<_> = steps.map(|p| format!("{} {}", p.name, p.version)).collect();
    assert_eq!(steps, ["app 1.1.0", "aside 2.0.0", "tool 1.1.1"]);
    let [note] = &plan.notes[..] else {
        panic!("{:?}", plan.notes)
    };
    let said = "app 2.0.0 is left out: it needs dep, and registry `acme` withdrew it";
    assert!(note.starts_with(said), "{note}");
}

/// What is there already is not refused: the environment is the same.
#[test]
fn an_environment_that_is_there_is_not_refused() {
    let world = World::new();
    installed(&world, &[]);
    let bundle = world.ferro().bundle_export().unwrap();
    world.publish("acme", "more", "1.0.0", &[]);
    install(&mut world.ferro(), "more", InstallOptions::default()).unwrap();
    let larger = world.ferro().bundle_export().unwrap();
    world.withdraw_as(WithdrawalSeverity::Dangerous, "tool@1.1.0", Some("1.1.1"));
    let mut ferro = world.ferro();
    let plan = ferro.plan_bundle(&bundle).unwrap();
    assert!(plan.steps.is_empty());
    assert_eq!(plan.withdrawn, [world.told()], "it is told all the same");
    ferro.uninstall("more", false).unwrap();
    ferro.bundle_sync(&larger, true, &mut Silent).unwrap();
    assert_eq!(world.installed(), ["more 1.0.0", "tool 1.1.0"]);
    // The rest is refused, with the reason.
    ferro.uninstall("tool", false).unwrap();
    refused(ferro.plan_bundle(&bundle));
    // As is the same number, when it is something else that is there.
    install(&mut ferro, "tool@1.0.0", InstallOptions::default()).unwrap();
    refused(ferro.plan_bundle(&bundle));
}

#[test]
fn a_repair_leaves_out_what_was_withdrawn() {
    let world = World::new();
    world.publish("acme", "aside", "1.0.0", &[]);
    installed(&world, &["aside"]);
    let packages = world.paths().packages();
    for name in ["tool", "aside"] {
        std::fs::remove_dir_all(packages.join(name)).unwrap();
    }
    world.withdraw("tool@1.1.0");
    let mut ferro = world.ferro();
    let broken = |ferro: &Ferro| {
        let mut checks = ferro.doctor().into_iter();
        let check = checks.find(|check| check.name == "packages").unwrap();
        (check.action, check.detail)
    };
    let (action, _) = broken(&ferro);
    let fix = action.unwrap();
    assert_eq!(fix, Fix::Reinstall(vec!["aside".to_owned()]));
    ferro.apply_fix(&fix, false, &mut Silent).unwrap();
    let (action, detail) = broken(&ferro);
    assert_eq!(action, None);
    assert!(
        detail.contains("tool") && !detail.contains("--force"),
        "{detail}"
    );

    // Nor are the other dependencies left missing.
    let world = World::new();
    world.publish("acme", "aside", "1.0.0", &[]);
    world.publish("acme", "app", "1.0.0", &["tool", "aside"]);
    let mut ferro = world.ferro();
    install(&mut ferro, "app", InstallOptions::default()).unwrap();
    for name in ["tool", "aside"] {
        ferro.uninstall(name, true).unwrap();
    }
    drop(ferro);
    world.withdraw("tool");
    let mut checks = world.ferro().doctor().into_iter();
    let check = checks.find(|check| check.name == "dependencies").unwrap();
    assert_eq!(
        check.action,
        Some(Fix::InstallMissing(vec!["aside".to_owned()]))
    );
}

// ----- `ferro update` ------------------------------------------------------------------

/// The registry `acme`, written by its maintainer, signed or not, and downloaded.
struct Published {
    world: World,
    source: PathBuf,
    ferro: Ferro,
}

impl Published {
    /// With `tool` 1.0.0, 1.1.0 and 1.1.1; `key`: the file of the key that signs it.
    fn new(key: Option<&str>) -> Published {
        let world = World::new();
        let source = world.dir.path().join("source");
        std::fs::rename(world.paths().registries().join("acme"), &source).unwrap();
        let public = key.map(|key| {
            let file = world.dir.path().join(key);
            generate_key(&file).unwrap().to_string()
        });
        let ferro = world.ferro();
        let mut published = Published {
            world,
            source,
            ferro,
        };
        let url = published.serve(key);
        let added = published.ferro.tap_add("acme", &url, public.as_deref());
        added.unwrap();
        published
    }

    /// Where FERRO has it.
    fn there(&self) -> PathBuf {
        self.world.paths().registries().join("acme")
    }

    fn serve(&self, key: Option<&str>) -> String {
        if let Some(key) = key {
            sign_registry(&self.source, &self.world.dir.path().join(key), 30).unwrap();
        }
        let mut entries = Vec::new();
        let mut pending = vec![self.source.clone()];
        while let Some(directory) = pending.pop() {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                let name = path.strip_prefix(&self.source).unwrap().to_str().unwrap();
                let text = std::fs::read_to_string(&path).unwrap();
                entries.push(Entry::file(&format!("acme/{name}"), &text));
            }
        }
        self.world.server.serve("/acme.tar.gz", tar_gz(&entries))
    }

    fn publish(&self, name: &str, version: &str) -> PathBuf {
        let registries = self.world.dir.path();
        publish_tool(&self.world.server, registries, "source", name, version, &[])
    }

    fn remove(&self, name: &str, version: &str) -> String {
        let file = self
            .source
            .join(format!("formulas/{name}/{name}-{version}.toml"));
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(file).unwrap();
        text
    }

    fn withdraw(&self, version: &str) {
        let request = WithdrawalRequest {
            name: "tool",
            version: Some(version),
            severity: WithdrawalSeverity::Broken,
            reason: WHY,
            instead: None,
        };
        withdraw_version(&self.source, &request).unwrap();
    }

    fn update(&mut self, key: Option<&str>) -> Changes {
        self.serve(key);
        let mut report = self.ferro.update(Some("acme")).unwrap();
        assert_eq!(report[0].error, None);
        assert_eq!(report[0].signed_at, key.map(|_| today()));
        report.remove(0).changes.unwrap()
    }
}

fn versions(named: &[NamedVersion]) -> Vec<String> {
    let named = named.iter();
    named.map(|v| format!("{} {}", v.name, v.version)).collect()
}

#[test]
fn update_says_what_is_new_and_what_is_gone() {
    // Signed or not: what is said is the same.
    for key in [None, Some("root.key")] {
        let mut acme = Published::new(key);
        acme.publish("old", "3.0.0");
        assert_eq!(versions(&acme.update(key).added), ["old 3.0.0"]);
        assert!(acme.update(key).is_empty());

        acme.publish("just", "1.61.0");
        acme.publish("tool", "1.4.0");
        acme.publish("tool", "1.0.9");
        acme.remove("tool", "1.0.0");
        acme.remove("old", "3.0.0");
        let changes = acme.update(key);
        assert_eq!(versions(&changes.added), ["just 1.61.0", "tool 1.0.9"]);
        let [updated] = &changes.updated[..] else {
            panic!("{changes:?}")
        };
        assert_eq!((&*updated.from, &*updated.to), ("1.1.1", "1.4.0"));
        // An older version that goes is not said.
        assert_eq!(versions(&changes.removed), ["old 3.0.0"]);
        assert!(changes.withdrawn.is_empty() && changes.altered.is_empty());

        acme.remove("tool", "1.4.0");
        assert_eq!(versions(&acme.update(key).removed), ["tool 1.4.0"]);
    }
}

#[test]
fn update_says_what_was_withdrawn_with_what_is_installed_first() {
    let mut acme = Published::new(None);
    install(&mut acme.ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    acme.withdraw("1.0.0");
    acme.withdraw("1.1.0");
    let changes = acme.update(None);
    let told: Vec<_> = changes.withdrawn.iter().collect();
    assert_eq!(told[0].withdrawal.version, "1.1.0");
    let remedy = "`ferro upgrade tool` puts 1.1.1 in its place";
    assert_eq!(told[0].installed[0].remedy, remedy);
    assert_eq!(told[1].withdrawal.version, "1.0.0");
    assert!(told[1].installed.is_empty());
    // Said once.
    assert!(acme.update(None).is_empty());
    // Nothing is left: it is not said to be gone as well.
    acme.withdraw("1.1.1");
    let changes = acme.update(None);
    assert_eq!(changes.withdrawn.len(), 1);
    assert!(changes.removed.is_empty(), "{changes:?}");
    assert_eq!(acme.world.installed(), ["tool 1.1.0"]);
}

#[test]
fn update_says_when_a_version_comes_back_as_something_else() {
    let mut acme = Published::new(None);
    let source = acme.source.clone();
    let file = |version: &str| source.join(format!("formulas/tool/tool-{version}.toml"));
    let read = |version: &str| std::fs::read_to_string(file(version)).unwrap();
    let (first, second) = (read("1.0.0"), read("1.1.0"));
    for version in ["1.0.0", "1.1.0", "1.1.1"] {
        acme.withdraw(version);
    }
    acme.update(None);
    for version in ["1.0.0", "1.1.0", "1.1.1"] {
        undo_withdrawal(&source, "tool", Some(version)).unwrap();
    }
    std::fs::write(file("1.0.0"), &first).unwrap();
    let digest = ferro_testkit::sha256(&ferro_testkit::tool_archive("tool", "1.1.0"));
    std::fs::write(file("1.1.0"), second.replace(&digest, &"0".repeat(64))).unwrap();
    let changes = acme.update(None);
    let back: Vec<_> = changes
        .restored
        .iter()
        .map(|r| (r.version.as_str(), r.offered, r.other_content))
        .collect();
    assert_eq!(
        back,
        [
            ("1.0.0", true, false),
            ("1.1.0", true, true),
            ("1.1.1", false, false)
        ]
    );
    assert!(changes.added.is_empty(), "{changes:?}");

    // The same number, other files, without any withdrawal.
    let digest = ferro_testkit::sha256(&ferro_testkit::tool_archive("tool", "1.0.0"));
    std::fs::write(file("1.0.0"), first.replace(&digest, &"0".repeat(64))).unwrap();
    assert_eq!(versions(&acme.update(None).altered), ["tool 1.0.0"]);
    // One machine less is not another content.
    let text = read("1.1.0");
    let binaries = text
        .find("[[binary]]\nos = \"macos\"\narch = \"aarch64\"")
        .unwrap();
    let end = text[binaries + 5..].find("[[binary]]").unwrap() + binaries + 5;
    std::fs::write(
        file("1.1.0"),
        format!("{}{}", &text[..binaries], &text[end..]),
    )
    .unwrap();
    assert!(acme.update(None).is_empty());
}

/// A machine that is left out, or added, is not another content: a file that is replaced is.
#[test]
fn a_version_that_comes_back_for_other_machines_is_the_same() {
    let mut acme = Published::new(None);
    let file = acme.source.join("formulas/tool/tool-1.1.1.toml");
    let all = std::fs::read_to_string(&file).unwrap();
    let start = all.find("[[binary]]\nos = \"macos\"").unwrap();
    let end = all[start + 5..].find("[[binary]]").unwrap() + start + 5;
    let digest = ferro_testkit::sha256(&ferro_testkit::tool_archive("tool", "1.1.1"));
    let with = |digit: &str| {
        let theirs = all[start..end].replace(&digest, &digit.repeat(64));
        format!("{}{theirs}{}", &all[..start], &all[end..])
    };
    let without = format!("{}{}", &all[..start], &all[end..]);
    for (before, after, other) in [
        (&with("a"), &without, false),
        (&without, &with("a"), false),
        (&with("a"), &with("A"), false),
        (&with("a"), &with("b"), true),
    ] {
        std::fs::write(&file, before).unwrap();
        acme.withdraw("1.1.1");
        acme.update(None);
        undo_withdrawal(&acme.source, "tool", Some("1.1.1")).unwrap();
        std::fs::write(&file, after).unwrap();
        let back = acme.update(None).restored.remove(0);
        assert!(back.offered && back.not_compared.is_empty(), "{back:?}");
        assert_eq!(back.other_content, other, "{back:?}");
    }
}

/// The whole package, then published again under the same numbers.
#[test]
fn update_compares_each_version_that_comes_back() {
    let mut acme = Published::new(None);
    install(&mut acme.ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    let source = acme.source.clone();
    let file = |version: &str| source.join(format!("formulas/tool/tool-{version}.toml"));
    let all = ["1.0.0", "1.1.0", "1.1.1"];
    let before = all.map(|version| std::fs::read_to_string(file(version)).unwrap());
    let request = WithdrawalRequest {
        name: "tool",
        version: None,
        severity: WithdrawalSeverity::Dangerous,
        reason: WHY,
        instead: None,
    };
    let other = |text: &str| {
        let digest = text.split("sha256 = \"").nth(1).unwrap();
        text.replace(digest.split('"').next().unwrap(), &"0".repeat(64))
    };
    // `known`: the withdrawal says what the versions were, as FERRO writes it.
    let mut back = |known: bool| {
        withdraw_version(&source, &request).unwrap();
        let withdrawal = source.join("formulas/tool/all.withdrawn");
        if !known {
            let text = std::fs::read_to_string(&withdrawal).unwrap();
            let end = text.find("\n[versions]").unwrap();
            std::fs::write(&withdrawal, &text[..end]).unwrap();
        }
        acme.update(None);
        undo_withdrawal(&source, "tool", None).unwrap();
        std::fs::write(file("1.0.0"), &before[0]).unwrap();
        std::fs::write(file("1.1.0"), other(&before[1])).unwrap();
        std::fs::write(file("1.1.1"), other(&before[2])).unwrap();
        acme.publish("tool", "2.0.0");
        let mut restored = acme.update(None).restored;
        assert_eq!(restored.len(), 1, "{restored:?}");
        // As before, for the next time.
        std::fs::remove_file(file("2.0.0")).unwrap();
        for (version, text) in all.iter().zip(&before) {
            std::fs::write(file(version), text).unwrap();
        }
        acme.update(None);
        let restored = restored.remove(0);
        assert!(restored.offered && restored.other_content);
        (restored.other_versions, restored.not_compared)
    };
    assert_eq!(
        back(true),
        (vec!["1.1.0".to_owned(), "1.1.1".to_owned()], vec![])
    );
    // Otherwise the one that is installed says it for its version, and nobody for the rest.
    let (other_versions, not_compared) = back(false);
    assert_eq!(other_versions, ["1.1.0"]);
    assert_eq!(not_compared, ["1.0.0", "1.1.1", "2.0.0"]);
}

/// A registry whose signature expired is not one that has nothing else.
#[test]
fn what_an_expired_registry_has_is_not_known() {
    let mut acme = Published::new(Some("key"));
    install(&mut acme.ferro, "tool@1.1.0", InstallOptions::default()).unwrap();
    acme.withdraw("1.1.0");
    acme.update(Some("key"));
    let key = std::fs::read_to_string(acme.world.dir.path().join("key")).unwrap();
    let key = ferro_security::SecretKey::parse(&key).unwrap();
    let there = acme.world.paths().registries().join("acme");
    let past = ferro_db::now() - 40 * 86_400;
    ferro_registry::manifest::sign(&there, &key, 30, past).unwrap();
    let ferro = acme.world.ferro();
    assert!(ferro.registries().warnings()[0].contains("expired"));
    let told = acme.world.told();
    assert_eq!(told.newer, None);
    let remedy = &told.remedy;
    assert!(!remedy.contains("no other version"), "{remedy}");
    assert_eq!(
        commands(remedy),
        [
            "ferro tap verify acme",
            "ferro update acme",
            "ferro uninstall tool"
        ]
    );
    // Said by the first, put right by the second once the registry is signed again.
    assert!(ferro.tap_verify("acme").is_err());
    sign_registry(&acme.source, &acme.world.dir.path().join("key"), 30).unwrap();
    sign_registry(&acme.source, &acme.world.dir.path().join("key"), 30).unwrap();
    drop(ferro);
    acme.update(Some("key"));
    assert!(acme.world.told().remedy.contains("`ferro upgrade tool`"));
}

#[test]
fn update_says_when_the_keys_change() {
    let key = Some("root.key");
    let mut acme = Published::new(key);
    let at = |name: &str| acme.world.dir.path().join(name);
    let (root, team, next) = (at("root.key"), at("team.key"), at("next.key"));
    let team_public = generate_key(&team).unwrap().to_string();
    let next_public = generate_key(&next).unwrap().to_string();
    acme.publish("libz", "1.0.0");
    let lib = ["lib*".to_owned()];
    delegate_registry(
        &acme.source,
        &root,
        "team",
        Some(&team_public),
        &lib,
        None,
        30,
    )
    .unwrap();
    sign_delegation(&acme.source, &team, "team", 30).unwrap();
    let changes = acme.update(key);
    let [change] = &changes.keys[..] else {
        panic!("{changes:?}")
    };
    assert_eq!(change.delegation.as_deref(), Some("team"));
    assert_eq!(
        (&change.from, change.to.as_deref()),
        (&None, Some(&*team_public))
    );
    assert_eq!(change.packages, ["lib*"]);
    assert!(acme.update(key).keys.is_empty());

    let root_public = public_key(&root).unwrap().to_string();
    rotate_registry(&acme.source, &root, &next_public).unwrap();
    cosign_rotation(&acme.source, &next).unwrap();
    let changes = acme.update(Some("next.key"));
    let [change] = &changes.keys[..] else {
        panic!("{changes:?}")
    };
    assert_eq!(change.delegation, None);
    assert_eq!(change.from.as_deref(), Some(&*root_public));
    assert_eq!(change.to.as_deref(), Some(&*next_public));
}

/// With what a registry gives nothing of any more, without a word.
mod followed;
mod together;
