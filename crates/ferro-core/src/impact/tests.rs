use ferro_testkit::{TempDir, TestServer, publish_tool};

use super::*;
use crate::{InstallOptions, Paths, Silent, Target};

struct World {
    dir: TempDir,
    server: TestServer,
}

impl World {
    fn new() -> World {
        World {
            dir: TempDir::new("impact"),
            server: TestServer::start(),
        }
    }

    fn publish(&self, name: &str, version: &str, needs: &[&str]) {
        let registries = self.paths().registries();
        publish_tool(&self.server, &registries, "test", name, version, needs);
    }

    fn paths(&self) -> Paths {
        Paths::at(self.dir.path().join("ferro"))
    }

    fn installed(&self, names: &[&str]) {
        let mut ferro = self.ferro();
        let targets: Vec<Target> = names.iter().map(|n| Target::parse(n).unwrap()).collect();
        let plan = ferro.plan_install(&targets, InstallOptions::default());
        ferro.install(&plan.unwrap(), &mut Silent).unwrap();
    }

    fn ferro(&self) -> Ferro {
        let mut ferro = Ferro::open(self.paths()).unwrap();
        ferro.set_config("homebrew.enabled", "false").unwrap();
        ferro
    }
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

#[test]
fn a_year_is_not_a_major_version() {
    for (from, to, major) in [
        ("1.2", "2.0", true),
        ("v1.2", "v1.3", false),
        ("2025.1", "2026.1", false),
        ("2026-12-03", "2027-01-01", false),
        ("9", "10", true),
        ("a", "b", false),
        ("20260101", "20270101", false),
    ] {
        assert_eq!(is_major(from, to), major, "{from} {to}");
    }
}

#[test]
fn an_upgrade_tells_what_becomes_of_those_that_use_it() {
    let world = World::new();
    world.publish("library", "1.0.0", &[]);
    world.publish("strict", "1.0.0", &["library <3"]);
    world.publish("free", "1.0.0", &["library"]);
    world.publish("top", "1.0.0", &["free"]);
    world.publish("dropped", "1.0.0", &[]);
    world.publish("moving", "1.0.0", &["library", "dropped"]);
    world.installed(&["strict", "top", "moving"]);
    let ferro = world.ferro();
    let nothing = ferro.upgrade_impact(&[]).unwrap();
    assert_eq!(nothing, UpgradeImpact::default());

    world.publish("library", "2.0.0", &[]);
    world.publish("extra", "1.0.0", &[]);
    world.publish("moving", "1.1.0", &["library >=2", "extra"]);
    let ferro = world.ferro();
    let impact = ferro.upgrade_impact(&[]).unwrap();
    let change = |name: &str| impact.changes.iter().find(|c| c.package == name).unwrap();
    let library = change("library");
    assert!(library.major && library.needed_by.is_empty());
    let users: Vec<(&str, &Effect)> = library
        .users
        .iter()
        .map(|user| (user.package.as_str(), &user.effect))
        .collect();
    let accepts = |requirement: Option<&str>| Effect::Accepts {
        requirement: requirement.map(Into::into),
    };
    // `top` only uses it through `free`, which stays: it sees nothing of it.
    assert_eq!(users.len(), 3);
    assert_eq!(users[0], ("free", &accepts(None)));
    assert_eq!(users[1].0, "moving");
    assert_eq!(*users[1].1, Effect::Upgraded { to: "1.1.0".into() });
    assert_eq!(users[2].0, "strict");
    assert!(matches!(users[2].1, Effect::Accepts { requirement: Some(r) } if r.contains("<3")));
    let moving = change("moving");
    let extra = Added {
        package: "extra".into(),
        installed: false,
    };
    assert_eq!(moving.added, [extra]);
    assert_eq!(moving.removed, ["dropped"]);
    let said = moving.effects().join("\n");
    assert!(
        said.contains("needs from now on: extra (to install)"),
        "{said}"
    );

    // Asked for alone, `moving` brings the library it needs.
    let impact = ferro.upgrade_impact(&names(&["moving"])).unwrap();
    let library = impact.changes.iter().find(|c| c.package == "library");
    assert_eq!(library.unwrap().needed_by, ["moving"]);

    // The same is said by `upgrade --explain`, and nothing was done.
    let explained = ferro.explain_plan(&ferro.plan_upgrade(&[]).unwrap());
    let library = explained.steps.iter().find(|s| s.package == "library");
    let actions = library.unwrap().actions.join("\n");
    assert!(actions.contains("used by 3 packages"), "{actions}");
    assert!(ferro.upgrade_impact(&names(&["nope"])).is_err());
    assert_eq!(ferro.outdated().unwrap().len(), 2);
}

#[test]
fn a_version_left_aside_names_who_refuses_it() {
    let world = World::new();
    world.publish("library", "1.0.0", &[]);
    world.publish("strict", "1.0.0", &["library <2"]);
    world.publish("alone", "1.0.0", &[]);
    world.installed(&["strict", "alone"]);
    world.publish("library", "1.5.0", &[]);
    world.publish("library", "2.0.0", &[]);
    world.publish("alone", "2.0.0", &[]);
    let mut ferro = world.ferro();
    ferro.pin("alone").unwrap();
    let impact = ferro.upgrade_impact(&[]).unwrap();
    let held = |name: &str| impact.held.iter().find(|h| h.package == name).unwrap();
    let library = held("library");
    assert_eq!(library.available, "2.0.0");
    assert_eq!(library.refused_by.len(), 1);
    assert_eq!(library.refused_by[0].package, "strict");
    let said = library.to_string();
    assert!(
        said.starts_with("library 2.0.0 is left aside: strict needs "),
        "{said}"
    );
    let alone = held("alone");
    assert!(alone.pinned && alone.taken.is_none());
    assert_eq!(
        alone.to_string(),
        "alone 2.0.0 is left aside: it is pinned at 1.0.0"
    );
}
