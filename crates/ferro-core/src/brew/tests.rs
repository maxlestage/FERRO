//! The packages of Homebrew from a catalog and a server made here: no network.

use std::fs;

use ferro_brew::{Bottle, Catalog};
use ferro_config::Paths;
use ferro_installer::Silent;
use ferro_testkit::{Entry, TempDir, TestServer, publish_tool, sha256, tar_gz};

use super::*;
use crate::ServiceAction;

mod finishing;
mod former;
mod graph;
mod kept;
mod leaving;
mod locks;
mod rules;
mod vulnerabilities;

struct World {
    dir: TempDir,
    server: TestServer,
}

/// A package, with its bottle on the server.
fn formula(server: &TestServer, name: &str, version: &str, needs: &[&str]) -> BrewFormula {
    let run = format!("#!/bin/sh\necho {version}\n");
    let archive = tar_gz(&[Entry::bin(&format!("{name}/{version}/bin/{name}"), &run)]);
    let digest = sha256(&archive);
    let image = name.replace('@', "/");
    server.serve(&format!("/bottles/{image}/blobs/sha256:{digest}"), archive);
    BrewFormula {
        name: name.into(),
        version: version.into(),
        dependencies: needs.iter().map(|n| (*n).to_owned()).collect(),
        bottle: Some(Bottle {
            sha256: digest,
            cellar: ":any".into(),
            tag: None,
        }),
        ..BrewFormula::default()
    }
}

impl World {
    /// `None` on a system whose C library is too old for the packages of Homebrew.
    fn new() -> Option<World> {
        let world = World {
            dir: TempDir::new("brew-core"),
            server: TestServer::start(),
        };
        (cfg!(target_os = "macos") || !missing_runtime().any()).then_some(world)
    }

    fn formula(&self, name: &str, version: &str, needs: &[&str]) -> BrewFormula {
        formula(&self.server, name, version, needs)
    }

    fn prefix(&self) -> PathBuf {
        self.dir.path().join("prefix")
    }

    /// The policy of the machine is that of the test, whatever this one has.
    fn paths(&self) -> Paths {
        let machine = self.dir.path().join("etc/ferro/policy.toml");
        Paths::at(self.dir.path().join("ferro")).with_machine_policy(machine)
    }

    fn ferro(&self) -> Ferro {
        let mut ferro = Ferro::open(self.paths()).unwrap();
        let bottles = self.server.url("/bottles");
        ferro.set_config("homebrew.bottles", &bottles).unwrap();
        let api = "http://127.0.0.1:9";
        ferro.set_config("homebrew.api", api).unwrap();
        // What is not of Homebrew's own catalog is not asked for on GitHub.
        ferro.set_config("homebrew.taps", "off").unwrap();
        ferro.set_config("download.retries", "0").unwrap();
        let prefix = self.prefix().display().to_string();
        ferro.set_config("homebrew.prefix", &prefix).unwrap();
        ferro
    }
}

/// The catalog of Homebrew, just downloaded.
fn publish(ferro: &Ferro, formulas: Vec<BrewFormula>, renames: &[(&str, &str)]) {
    let owned = |(a, b): &(&str, &str)| ((*a).to_owned(), (*b).to_owned());
    let catalog = Catalog {
        formulas,
        homebrew_version: "7.0.0".into(),
        renames: renames.iter().map(owned).collect(),
        ..Catalog::default()
    };
    let tag = ferro.brew_tag().unwrap();
    let file = ferro.brew_store(&tag).index_file();
    Index::write(&file, &catalog, &tag).unwrap();
    fs::write(file.with_extension("etag"), "").unwrap();
}

fn install(ferro: &mut Ferro, names: &[&str], mode: Mode) -> Result<Vec<String>, Error> {
    let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
    let plan = ferro.brew_plan(&names, mode)?;
    let done = ferro.brew_install(&plan, false, &mut Silent)?;
    Ok(done
        .into_iter()
        .map(|d| format!("{} {}", d.name, d.version))
        .collect())
}

/// Refuses these packages, and nothing else.
fn deny(ferro: &mut Ferro, name: &str) {
    let text = format!("[packages]\ndeny = [\"{name}\"]\n");
    let policy = crate::Policy::parse(&text, "test").unwrap();
    ferro.policy_apply(&policy).unwrap();
}

fn listed(ferro: &Ferro) -> Vec<String> {
    let all = ferro.brew_list().unwrap();
    all.into_iter().map(|p| p.keg.name).collect()
}

fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

#[test]
fn one_package_that_cannot_be_upgraded_keeps_only_its_own_back() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let all = |version: &str| {
        vec![
            world.formula("engine", version, &[]),
            world.formula("library", version, &[]),
            world.formula("one", version, &["engine", "library"]),
            world.formula("two", version, &["engine"]),
            world.formula("free", version, &["library"]),
            world.formula("refused", version, &[]),
        ]
    };
    publish(&ferro, all("1"), &[]);
    install(
        &mut ferro,
        &["one", "two", "free", "refused"],
        Mode::Install,
    )
    .unwrap();
    ferro.brew_pin("engine", true).unwrap();
    publish(&ferro, all("2"), &[]);
    deny(&mut ferro, "refused");

    let plan = ferro.brew_plan(&[], Mode::Upgrade).unwrap();
    let steps: Vec<&str> = plan.steps.iter().map(|s| s.formula.name.as_str()).collect();
    assert_eq!(steps, ["library", "free"]);
    let said = plan.warnings.join("\n");
    for expected in [
        "engine is pinned at 1",
        "one, two stay as they are: engine cannot be installed",
        "refused stays as it is",
    ] {
        assert!(said.contains(expected), "{expected}: {said}");
    }
    let done = install(&mut ferro, &[], Mode::Upgrade).unwrap();
    assert_eq!(done, ["library 2", "free 2"]);
}

#[test]
fn what_was_done_before_a_failure_is_said() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish(
        &ferro,
        vec![world.formula("a", "1", &[]), world.formula("b", "1", &[])],
        &[],
    );
    let cellar = world.prefix().join("Cellar");
    fs::create_dir_all(&cellar).unwrap();
    fs::write(cellar.join("b"), "in the way").unwrap();
    let error = install(&mut ferro, &["a", "b"], Mode::Install).unwrap_err();
    assert_eq!(error.to_string(), "only a part was done: a 1 installed");
    assert_eq!(listed(&ferro), ["a"]);
    let error = install(&mut ferro, &["b"], Mode::Install).unwrap_err();
    assert!(!matches!(error, Error::BrewPartly { .. }), "{error}");
}

#[test]
fn nothing_to_do_writes_nothing() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish(&ferro, vec![world.formula("a", "1", &[])], &[]);
    assert!(install(&mut ferro, &[], Mode::Upgrade).unwrap().is_empty());
    ferro.brew_plan(&owned(&["a"]), Mode::Install).unwrap();
    assert!(ferro.brew_cleanup(false).unwrap().is_empty());
    let report = ferro.brew_verify(&[], true, &mut Silent).unwrap();
    assert!(report.packages.is_empty());
    assert!(!world.prefix().exists());
}

#[test]
fn a_package_that_changed_its_name_is_followed() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish(
        &ferro,
        vec![
            world.formula("former", "1", &[]),
            world.formula("tool", "1", &["former"]),
        ],
        &[],
    );
    install(&mut ferro, &["tool"], Mode::Install).unwrap();
    publish(
        &ferro,
        vec![
            world.formula("current", "2", &[]),
            world.formula("tool", "1", &["current"]),
        ],
        &[("former", "current")],
    );
    // Under its former name it still is what `tool` needs.
    assert!(ferro.brew_orphans().unwrap().is_empty());
    let outdated = ferro.brew_outdated().unwrap();
    assert_eq!((outdated.len(), outdated[0].name.as_str()), (1, "former"));
    assert_eq!(
        install(&mut ferro, &[], Mode::Upgrade).unwrap(),
        ["current 2"]
    );
    assert_eq!(listed(&ferro), ["current", "tool"]);
    assert!(ferro.brew_outdated().unwrap().is_empty());
    assert!(ferro.brew_orphans().unwrap().is_empty());
    let former = ferro.brew_installed("former").unwrap().unwrap();
    assert_eq!(former.keg.name, "current");
    let error = ferro.brew_uninstall(&owned(&["current"]), false);
    assert!(matches!(error, Err(Error::BrewNeeded { .. })));
    let report = ferro.brew_verify(&[], false, &mut Silent).unwrap();
    let issues: Vec<_> = report.packages.iter().flat_map(|p| &p.issues).collect();
    assert!(issues.is_empty(), "{issues:?}");

    ferro.brew_uninstall(&owned(&["tool"]), false).unwrap();
    let orphans = ferro.brew_orphans().unwrap();
    assert_eq!(orphans[0].keg.name, "current");
}

#[test]
fn a_missing_network_is_waited_for_once() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    let first = ferro.brew_index().unwrap_err().to_string();
    assert!(ferro.brew_access.problem().is_some());
    assert_eq!(ferro.brew_index().unwrap_err().to_string(), first);
    // The catalog that is there still serves, however old.
    publish(&ferro, vec![world.formula("a", "1", &[])], &[]);
    let file = ferro.brew_store(&ferro.brew_tag().unwrap()).index_file();
    let etag = fs::File::options()
        .write(true)
        .open(file.with_extension("etag"));
    let old = std::time::SystemTime::now() - 3 * FRESH;
    etag.unwrap().set_modified(old).unwrap();
    assert_eq!(ferro.brew_index().unwrap().len().unwrap(), 1);
}

#[test]
fn a_version_ferro_does_not_have_is_homebrews() {
    let Some(world) = World::new() else { return };
    let registries = Paths::at(world.dir.path().join("ferro")).registries();
    publish_tool(&world.server, &registries, "test", "tool", "3.0.0", &[]);
    let mut ferro = world.ferro();
    let formulas = ["tool", "tool@2", "tool@3", "other"];
    let formulas = formulas.map(|name| world.formula(name, "1", &[]));
    publish(&ferro, formulas.to_vec(), &[]);
    let takes = |ferro: &Ferro, name: &str| ferro.brew_takes(name).unwrap();
    for _ in 0..2 {
        assert_eq!(takes(&ferro, "tool"), None);
        assert_eq!(takes(&ferro, "tool@3"), None);
        assert_eq!(takes(&ferro, "tool@2").as_deref(), Some("tool@2"));
        assert_eq!(takes(&ferro, "other").as_deref(), Some("other"));
        assert_eq!(takes(&ferro, "homebrew/tool").as_deref(), Some("tool"));
        assert_eq!(takes(&ferro, "homebrew/core/tool").as_deref(), Some("tool"));
        // The same once FERRO's own is installed.
        let own = [crate::Target::parse("tool").unwrap()];
        let plan = ferro.plan_install(&own, crate::InstallOptions::default());
        ferro.install(&plan.unwrap(), &mut Silent).unwrap();
    }
}

#[test]
fn another_ferro_at_work_is_waited_for() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish(&ferro, vec![world.formula("a", "1", &[])], &[]);
    install(&mut ferro, &["a"], Mode::Install).unwrap();
    let _other = pour::lock(&Prefix::new(&world.prefix())).unwrap();
    let busy = |result: Result<(), Error>| match result {
        Err(Error::Homebrew(error)) => matches!(*error, BrewError::Working),
        _ => false,
    };
    assert!(busy(ferro.brew_postinstall("a").map(drop)));
    assert!(busy(ferro.brew_pin("a", true).map(drop)));
    assert!(busy(ferro.brew_retire().map(drop)));
    assert!(busy(ferro.brew_restore().map(drop)));
    assert!(busy(ferro.brew_verify(&[], true, &mut Silent).map(drop)));
    // Reading does not wait.
    assert!(ferro.brew_verify(&[], false, &mut Silent).is_ok());
    assert!(ferro.brew_cleanup(true).is_ok());
    assert!(ferro.brew_service("a", ServiceAction::Start).is_err());
}

#[test]
fn only_the_packages_in_ferros_own_directory_move() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let formulas = |version: &str| {
        vec![
            world.formula("a", version, &["b"]),
            world.formula("b", version, &[]),
        ]
    };
    publish(&ferro, formulas("1"), &[]);
    install(&mut ferro, &["a"], Mode::Install).unwrap();
    let elsewhere = world.dir.path().join("elsewhere");
    let error = ferro.brew_move(&elsewhere, &mut Silent).unwrap_err();
    assert!(error.to_string().contains("they do not move"), "{error}");
    assert_eq!(listed(&ferro), ["a", "b"]);

    let own = ferro.paths().root.display().to_string();
    ferro.set_config("homebrew.prefix", &own).unwrap();
    install(&mut ferro, &["a"], Mode::Install).unwrap();
    ferro.brew_pin("b", true).unwrap();
    // Its version is no longer published: it could not be the same there.
    publish(&ferro, formulas("2"), &[]);
    let error = ferro.brew_move(&elsewhere, &mut Silent).unwrap_err();
    assert!(error.to_string().contains("ferro unpin b"), "{error}");
    publish(&ferro, formulas("1"), &[]);
    ferro.brew_move(&elsewhere, &mut Silent).unwrap();
    let there = Prefix::new(&elsewhere);
    assert_eq!(there.names(), ["a", "b"]);
    assert_eq!(there.pinned("b").as_deref(), Some("1"));
    assert!(Prefix::new(Path::new(&own)).names().is_empty());
}

#[test]
fn a_bundle_goes_on_without_what_cannot_be() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let formulas = vec![
        world.formula("good", "1", &[]),
        world.formula("above", "1", &["source"]),
        BrewFormula {
            bottle: None,
            ..world.formula("source", "1", &[])
        },
    ];
    publish(&ferro, formulas, &[]);
    let path = world.dir.path().join("Brewfile");
    fs::write(&path, "brew \"above\"\nbrew \"good\"\n").unwrap();
    let file = ferro.brewfile(&path).unwrap();
    let needs = ferro.brew_bundle_needs(&file, |_| true).unwrap();
    assert_eq!(needs.packages, ["good"]);
    let possible: Vec<bool> = needs.gaps.iter().map(|g| g.possible).collect();
    assert_eq!(possible, [false, true]);
    let plan = ferro.brew_bundle_plan(&file, &needs).unwrap();
    assert_eq!(plan.steps.len(), 1);
}

#[test]
fn what_homebrew_does_not_compile_is_said_to_be_in_ferros_own_registry() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let source = |name: &str, version: &str| BrewFormula {
        bottle: None,
        ..world.formula(name, version, &[])
    };
    let refused = |ferro: &Ferro, names: &[&str]| {
        let plan = ferro.brew_plan(&owned(names), Mode::Install);
        plan.unwrap_err().to_string()
    };
    let formulas = |version: &str| {
        vec![
            source("ripgrep", version),
            source("go-task", version),
            source("task", version),
            source("nobodys", version),
            source("lib", version),
            world.formula("fd", version, &["lib"]),
        ]
    };
    publish(&ferro, formulas("2"), &[]);
    let error = refused(&ferro, &["ripgrep"]);
    assert!(error.contains("no compiled package of it"), "{error}");
    assert!(error.contains(". FERRO has its own ripgrep "), "{error}");
    assert!(
        error.ends_with(": `ferro install official/ripgrep`"),
        "{error}"
    );
    // Its name there, and not another program's.
    let error = refused(&ferro, &["go-task"]);
    assert!(error.ends_with("`ferro install official/task`"), "{error}");
    for name in ["task", "nobodys"] {
        let error = refused(&ferro, &[name]);
        assert!(!error.contains("its own"), "{error}");
    }
    // What it needs is what is not compiled.
    let error = refused(&ferro, &["fd"]);
    assert!(error.contains("because of lib"), "{error}");
    assert!(error.ends_with("`ferro install official/fd`"), "{error}");

    // An upgrade says it once for all.
    for name in ["ripgrep", "fd", "nobodys"] {
        world.keg(name, "1", &[], serde_json::json!({}));
    }
    let plan = ferro.brew_plan(&[], Mode::Upgrade).unwrap();
    let ours: Vec<_> = plan.warnings.iter().filter(|w| w.contains("own")).collect();
    let [ours] = ours.as_slice() else {
        panic!("{:?}", plan.warnings)
    };
    assert!(
        ours.ends_with(": `ferro install official/fd official/ripgrep`"),
        "{ours}"
    );
    let plan = ferro.brew_plan(&owned(&["ripgrep"]), Mode::Upgrade);
    let error = plan.unwrap_err().to_string();
    assert!(
        error.ends_with("`ferro install official/ripgrep`"),
        "{error}"
    );
    // A pin is a choice: nothing to say of it.
    ferro.brew_pin("fd", true).unwrap();
    ferro.brew_pin("ripgrep", true).unwrap();
    let plan = ferro.brew_plan(&[], Mode::Upgrade).unwrap();
    assert!(
        !plan.warnings.iter().any(|w| w.contains("its own")),
        "{:?}",
        plan.warnings
    );
}

/// A world whose packages are in FERRO's own directory, and where they are to go.
fn to_move(world: &World, formulas: Vec<BrewFormula>, asked: &[&str]) -> (Ferro, PathBuf, PathBuf) {
    let mut ferro = world.ferro();
    publish(&ferro, formulas, &[]);
    let own = ferro.paths().root.clone();
    ferro
        .set_config("homebrew.prefix", &own.display().to_string())
        .unwrap();
    install(&mut ferro, asked, Mode::Install).unwrap();
    (ferro, own, world.dir.path().join("there"))
}

fn asked_for(place: &Path) -> Vec<(String, bool)> {
    let all = Prefix::new(place).all().into_iter();
    all.map(|p| (p.keg.name.clone(), p.receipt.on_request()))
        .collect()
}

#[test]
fn a_move_that_stopped_does_not_ask_for_what_was_not() {
    let Some(world) = World::new() else { return };
    let formulas = || {
        let names: [(&str, &[&str]); 3] = [("a", &["b"]), ("b", &[]), ("z", &[])];
        names
            .map(|(name, needs)| world.formula(name, "1", needs))
            .to_vec()
    };
    let is = [("a", true), ("b", false), ("z", true)].map(|(name, asked)| (name.to_owned(), asked));
    let (mut ferro, own, there) = to_move(&world, formulas(), &["a", "z"]);
    // Something is where `z` goes.
    fs::create_dir_all(there.join("Cellar")).unwrap();
    fs::write(there.join("Cellar/z"), "theirs").unwrap();
    ferro.brew_move(&there, &mut Silent).unwrap_err();
    assert_eq!(asked_for(&own), is);
    assert_eq!(asked_for(&there), is[..2]);
    fs::remove_file(there.join("Cellar/z")).unwrap();
    ferro.brew_move(&there, &mut Silent).unwrap();
    assert_eq!(asked_for(&there), is);
    assert!(asked_for(&own).is_empty());

    // All was there, and here too.
    ferro
        .set_config("homebrew.prefix", &own.display().to_string())
        .unwrap();
    install(&mut ferro, &["a"], Mode::Install).unwrap();
    ferro
        .set_config("homebrew.prefix", &there.display().to_string())
        .unwrap();
    ferro.brew_move(&there, &mut Silent).unwrap();
    assert_eq!(asked_for(&there), is);
    assert!(asked_for(&own).is_empty());
}

#[test]
fn a_place_that_was_chosen_is_not_left_for_another() {
    let Some(world) = World::new() else { return };
    let formulas = ["a", "c"].map(|name| world.formula(name, "1", &[]));
    let (mut ferro, own, there) = to_move(&world, formulas.to_vec(), &["a"]);
    let chosen = world.prefix().display().to_string();
    ferro.set_config("homebrew.prefix", &chosen).unwrap();
    install(&mut ferro, &["c"], Mode::Install).unwrap();
    for error in [
        ferro.brew_setup().unwrap_err(),
        ferro.brew_move(&there, &mut Silent).unwrap_err(),
    ] {
        assert!(error.to_string().contains("they do not move"), "{error}");
    }
    assert_eq!(ferro.config().homebrew.prefix, chosen);
    assert_eq!(
        (listed(&ferro), asked_for(&own).len()),
        (vec!["c".to_owned()], 1)
    );
}

#[test]
fn what_is_pinned_and_arrived_does_not_keep_the_move_from_ending() {
    let Some(world) = World::new() else { return };
    let formula = |version: &str| vec![world.formula("b", version, &[])];
    let (mut ferro, own, there) = to_move(&world, formula("1"), &["b"]);
    ferro.brew_pin("b", true).unwrap();
    ferro
        .set_config("homebrew.prefix", &there.display().to_string())
        .unwrap();
    install(&mut ferro, &["b"], Mode::Install).unwrap();
    publish(&ferro, formula("2"), &[]);
    ferro.brew_move(&there, &mut Silent).unwrap();
    assert!(asked_for(&own).is_empty());
    assert_eq!(Prefix::new(&there).pinned("b").as_deref(), Some("1"));
}

fn linked_of(place: &Path) -> Vec<(String, bool)> {
    let all = Prefix::new(place).all().into_iter();
    all.map(|p| (p.keg.name.clone(), p.linked)).collect()
}

/// Its owner chose which commands are on the `PATH`: a move changes none, stopped or not.
#[test]
fn what_is_linked_stays_so_when_it_moves() {
    let Some(world) = World::new() else { return };
    let conflicting = |name: &str, other: &str| BrewFormula {
        conflicts: vec![(other.to_owned(), "both have it".to_owned())],
        ..world.formula(name, "1", &[])
    };
    let another = BrewFormula {
        keg_only: Some("it is an alternate version of another formula".to_owned()),
        ..world.formula("node@22", "22", &[])
    };
    let formulas = vec![
        conflicting("a", "b"),
        conflicting("b", "a"),
        world.formula("c", "1", &[]),
        world.formula("node", "24", &[]),
        another,
    ];
    let asked = ["a", "c", "node", "node@22"];
    let (mut ferro, own, there) = to_move(&world, formulas, &asked);
    for name in ["a", "c", "node"] {
        ferro.brew_link(name, false, false).unwrap();
    }
    ferro.brew_link("node@22", true, true).unwrap();
    install(&mut ferro, &["b"], Mode::Install).unwrap();
    let linked = linked_of(&own);
    let on = linked.iter().filter(|(_, linked)| *linked);
    let on: Vec<&str> = on.map(|(name, _)| name.as_str()).collect();
    assert_eq!(on, ["b", "node@22"]);

    // Stopped between the two that are in conflict.
    fs::create_dir_all(there.join("Cellar")).unwrap();
    fs::write(there.join("Cellar/b"), "theirs").unwrap();
    ferro.brew_move(&there, &mut Silent).unwrap_err();
    assert_eq!(linked_of(&own), linked);
    fs::remove_file(there.join("Cellar/b")).unwrap();
    ferro.brew_move(&there, &mut Silent).unwrap();
    assert_eq!(linked_of(&there), linked);
}

#[test]
fn a_move_changes_no_version_that_is_pinned_and_asks_for_nothing_under_a_new_name() {
    let Some(world) = World::new() else { return };
    let formulas = vec![
        world.formula("a", "1", &["old"]),
        world.formula("old", "1", &[]),
        world.formula("p", "1", &[]),
    ];
    let (mut ferro, own, there) = to_move(&world, formulas, &["a", "p"]);
    ferro.brew_pin("p", true).unwrap();
    let formulas = vec![
        world.formula("a", "1", &["new"]),
        world.formula("new", "1", &[]),
        world.formula("p", "2", &[]),
    ];
    publish(&ferro, formulas, &[("old", "new")]);
    ferro
        .set_config("homebrew.prefix", &there.display().to_string())
        .unwrap();
    install(&mut ferro, &["p"], Mode::Install).unwrap();
    let error = ferro.brew_move(&there, &mut Silent).unwrap_err();
    let error = error.to_string();
    assert!(error.contains("p is pinned at 1, and"), "{error}");
    assert_eq!(asked_for(&own).len(), 3);

    ferro.brew_uninstall(&["p".to_owned()], true).unwrap();
    ferro
        .set_config("homebrew.prefix", &own.display().to_string())
        .unwrap();
    ferro.brew_pin("p", false).unwrap();
    ferro.brew_move(&there, &mut Silent).unwrap();
    let is = [("a", true), ("new", false), ("p", true)];
    assert_eq!(
        asked_for(&there),
        is.map(|(name, asked)| (name.to_owned(), asked))
    );
}
