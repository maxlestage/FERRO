use ferro_testkit::{TempDir, TestServer, publish_tool};

use super::*;
use crate::{CaskOptions, InstallOptions, Paths, Silent, Target};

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
    let nothing = ferro.upgrade_impact(&[], &CaskOptions::default()).unwrap();
    assert_eq!(nothing, UpgradeImpact::default());

    world.publish("library", "2.0.0", &[]);
    world.publish("extra", "1.0.0", &[]);
    world.publish("moving", "1.1.0", &["library >=2", "extra"]);
    let ferro = world.ferro();
    let impact = ferro.upgrade_impact(&[], &CaskOptions::default()).unwrap();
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
    // `top` only uses it through `free`, which stays: it asks nothing of it.
    assert_eq!(users.len(), 4);
    assert_eq!(users[3], ("top", &Effect::Through));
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
    let impact = ferro
        .upgrade_impact(&names(&["moving"]), &CaskOptions::default())
        .unwrap();
    let library = impact.changes.iter().find(|c| c.package == "library");
    assert_eq!(library.unwrap().needed_by, ["moving"]);

    // The same is said by `upgrade --explain`, and nothing was done.
    let explained = ferro.explain_plan(&ferro.plan_upgrade(&[]).unwrap());
    let library = explained.steps.iter().find(|s| s.package == "library");
    let actions = library.unwrap().actions.join("\n");
    assert!(
        actions.contains("used by 4 packages, 1 of them through others"),
        "{actions}"
    );
    assert!(
        ferro
            .upgrade_impact(&names(&["nope"]), &CaskOptions::default())
            .is_err()
    );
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
    let impact = ferro.upgrade_impact(&[], &CaskOptions::default()).unwrap();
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

#[test]
fn a_version_not_for_this_machine_is_not_blamed_on_the_others() {
    let world = World::new();
    world.publish("solo", "1.0.0", &[]);
    world.installed(&["solo"]);
    let other = match cfg!(target_os = "macos") {
        true => "linux",
        false => "macos",
    };
    world.publish("solo", "2.0.0", &[]);
    let file = world.paths().registries();
    let file = file.join("test/formulas/solo/solo-2.0.0.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    // No binary for this system, then not this system at all.
    let (head, binaries) = text.split_once("\n[[binary]]").unwrap();
    let theirs = binaries.split("\n[[binary]]").filter(|b| b.contains(other));
    let theirs: String = theirs.map(|b| format!("\n[[binary]]{b}")).collect();
    let end = if theirs.contains("[install]") {
        ""
    } else {
        "\n[install]\nbin = [\"bin/solo\"]\n"
    };
    let text = format!("{head}{theirs}{end}");
    std::fs::write(&file, &text).unwrap();
    let held = |ferro: &Ferro| {
        let impact = ferro.upgrade_impact(&[], &CaskOptions::default()).unwrap();
        assert!(impact.changes.is_empty());
        impact.held[0].clone()
    };
    let ferro = world.ferro();
    let said = held(&ferro).to_string();
    assert!(said.contains("left aside: it has no binary for "), "{said}");
    std::fs::write(
        &file,
        text.replace(
            "os = [\"macos\", \"linux\"]",
            &format!("os = [\"{other}\"]"),
        ),
    )
    .unwrap();
    let ferro = world.ferro();
    let said = held(&ferro).to_string();
    assert!(
        said.contains("left aside: it is not published for "),
        "{said}"
    );
    let explained = ferro.explain_plan(&ferro.plan_upgrade(&[]).unwrap());
    assert!(explained.notes.contains(&said), "{:?}", explained.notes);

    // A reason that is not known is not given.
    let unknown = Held {
        unusable: None,
        ..held(&ferro)
    };
    assert_eq!(unknown.to_string(), "solo 2.0.0 is left aside");
}

#[test]
fn explain_says_who_brings_what_was_not_named() {
    let world = World::new();
    world.publish("base", "1.0.0", &[]);
    world.publish("left", "1.0.0", &["base"]);
    world.installed(&["base", "left"]);
    world.publish("base", "1.5.0", &[]);
    world.publish("new", "1.0.0", &[]);
    world.publish("left", "1.1.0", &["base >=1.5", "new"]);
    let ferro = world.ferro();
    let named = names(&["left"]);
    let explained = ferro.explain_plan(&ferro.plan_upgrade(&named).unwrap());
    let base = explained
        .steps
        .iter()
        .find(|s| s.package == "base")
        .unwrap();
    assert_eq!(base.why, "needed by left (upgrade)");
    let actions = base.actions.join("\n");
    assert!(
        actions.contains("upgraded because left needs it"),
        "{actions}"
    );
    let left = explained
        .steps
        .iter()
        .find(|s| s.package == "left")
        .unwrap();
    assert_eq!(left.why, "asked for (upgrade)");

    let impact = ferro
        .upgrade_impact(&named, &CaskOptions::default())
        .unwrap();
    let asked: Vec<_> = impact
        .changes
        .iter()
        .map(|c| (&*c.package, c.asked))
        .collect();
    assert_eq!(asked, [("base", false), ("left", true)]);
    let new = Arrival {
        package: "new".into(),
        version: "1.0.0".into(),
        needed_by: names(&["left"]),
    };
    assert_eq!(impact.installs, [new]);
}

#[test]
fn why_draws_as_it_always_did() {
    let world = World::new();
    world.publish("base", "1.0.0", &[]);
    world.publish("left", "1.0.0", &["base"]);
    world.publish("right", "1.0.0", &["base"]);
    world.publish("app", "1.0.0", &["right", "left"]);
    world.installed(&["app"]);
    let ferro = world.ferro();
    let tree = ferro.why_tree("app", false).unwrap();
    let below: Vec<_> = tree
        .children
        .iter()
        .map(|t| (&*t.name, t.children[0].repeated))
        .collect();
    assert_eq!(below, [("right", false), ("left", true)]);
    let tree = ferro.why_tree("base", true).unwrap();
    let below: Vec<_> = tree
        .children
        .iter()
        .map(|t| (&*t.name, t.children[0].repeated))
        .collect();
    assert_eq!(below, [("left", false), ("right", true)]);
}
