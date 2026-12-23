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
        withdraw_version(&self.paths().registries().join("acme"), &request).unwrap();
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
        assert_eq!(told.len(), 1, "{told:?}");
        told.remove(0)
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
        "`ferro unpin tool` then `ferro upgrade tool` puts 1.1.1 in its place"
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
