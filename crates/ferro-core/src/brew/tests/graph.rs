//! The graph, and what an upgrade changes, with the packages of Homebrew.

use std::collections::BTreeSet;
use std::os::unix::fs::symlink;

use ferro_brew::api::Retired;
use ferro_brew::cask::{CaskEntry, DependsOn};
use serde_json::{Value, json};

use super::*;
use crate::{CaskOptions, Change, Effect, Graph, RetiredState, UpgradeImpact};

fn with(mut formula: BrewFormula, compatibility: u32) -> BrewFormula {
    formula.compatibility = compatibility;
    formula
}

fn effect<'a>(change: &'a Change, user: &str) -> &'a Effect {
    let user = change.users.iter().find(|u| u.package == user);
    &user.unwrap().effect
}

#[test]
fn what_homebrew_retires_is_in_the_graph() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let all = || {
        vec![
            world.formula("old", "1", &[]),
            world.formula("tool", "1", &["old"]),
            world.formula("left", "1", &[]),
        ]
    };
    publish(&ferro, all(), &[]);
    install(&mut ferro, &["tool", "left"], Mode::Install).unwrap();
    assert!(ferro.graph(&[]).unwrap().summary().retired.is_empty());

    let mut formulas = all();
    formulas[0].deprecated = Some(Retired {
        date: "2020-01-01".into(),
        because: "is not maintained".into(),
        replacement: Some("new".into()),
    });
    formulas.pop();
    publish(&ferro, formulas, &[]);
    let graph = ferro.graph(&[]).unwrap();
    let retired = graph.summary().retired;
    let ids: Vec<&str> = retired.iter().map(|r| r.package.as_str()).collect();
    assert_eq!(ids, ["homebrew/left", "homebrew/old"]);
    assert_eq!(retired[1].needed_by, ["homebrew/tool"]);
    let state = |id: &str| graph.package(id).unwrap().retired.clone().unwrap().state;
    assert_eq!(state("homebrew/left"), RetiredState::Gone);
    assert_eq!(state("homebrew/old"), RetiredState::Deprecated);
    assert!(graph.catalog.is_some());

    // What nothing needs is what `autoremove` removes.
    ferro.brew_uninstall(&owned(&["tool"]), false).unwrap();
    let orphans = ferro.brew_orphans().unwrap();
    let orphans: Vec<String> = orphans
        .iter()
        .map(|p| format!("homebrew/{}", p.keg.name))
        .collect();
    assert_eq!(orphans, ["homebrew/old"]);
    assert_eq!(ferro.graph(&[]).unwrap().summary().unneeded, orphans);

    // Without Homebrew, nothing of it.
    ferro.set_config("homebrew.enabled", "false").unwrap();
    assert!(ferro.graph(&[]).unwrap().is_empty());
}

#[test]
fn an_upgrade_tells_what_homebrew_says_of_the_others() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish(
        &ferro,
        vec![
            with(world.formula("library", "1.0", &[]), 1),
            with(world.formula("same", "1.0", &["library"]), 1),
            with(world.formula("behind", "1.0", &["library"]), 1),
            with(world.formula("extra", "1.0", &[]), 1),
        ],
        &[],
    );
    install(&mut ferro, &["same", "behind"], Mode::Install).unwrap();
    let changed = |compatibility| {
        vec![
            with(world.formula("library", "2.0", &[]), compatibility),
            with(world.formula("same", "1.0", &["library"]), 1),
            with(world.formula("behind", "1.0_1", &["extra"]), 1),
            with(world.formula("extra", "1.0", &[]), 1),
        ]
    };
    publish(&ferro, changed(2), &[]);
    let impact = ferro.upgrade_impact(&[], &CaskOptions::default()).unwrap();
    let ids: Vec<&str> = impact.changes.iter().map(|c| c.package.as_str()).collect();
    assert_eq!(ids, ["homebrew/behind", "homebrew/library"]);
    let behind = &impact.changes[0];
    assert!(behind.revision && !behind.major);
    assert_eq!(behind.added[0].package, "homebrew/extra");
    assert!(!behind.added[0].installed);
    assert_eq!(behind.removed, ["homebrew/library"]);
    let library = &impact.changes[1];
    assert!(library.major);
    assert_eq!(*effect(library, "homebrew/same"), Effect::Current);
    let to = "1.0_1".to_owned();
    assert_eq!(*effect(library, "homebrew/behind"), Effect::Upgraded { to });

    // A program Homebrew has built again since, which stays because it is pinned.
    ferro.brew_pin("behind", true).unwrap();
    for (compatibility, expected) in [
        (1, Effect::Compatible),
        (2, Effect::Incompatible),
        (0, Effect::Unsaid),
    ] {
        publish(&ferro, changed(compatibility), &[]);
        let impact = ferro
            .brew_upgrade_impact(&owned(&["library"]), &CaskOptions::default())
            .unwrap();
        let library = impact.changes.iter();
        let library = library.clone().find(|c| c.package == "homebrew/library");
        assert_eq!(*effect(library.unwrap(), "homebrew/behind"), expected);
    }
}

#[test]
fn without_a_catalog_nothing_is_said_of_what_is_newer() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish(&ferro, vec![world.formula("a", "1", &[])], &[]);
    install(&mut ferro, &["a"], Mode::Install).unwrap();
    let tag = ferro.brew_tag().unwrap();
    fs::remove_file(ferro.brew_store(&tag).index_file()).unwrap();
    let graph = ferro.graph(&[]).unwrap();
    assert!(graph.catalog.is_none() && graph.summary().retired.is_empty());
    let impact = ferro.upgrade_impact(&[], &CaskOptions::default()).unwrap();
    assert!(impact.changes.is_empty() && impact.without_catalog);
    assert!(impact.notes[0].contains("ferro update homebrew"));
}

impl World {
    /// A package as Homebrew writes it: `needs` as `(name, declared directly)`.
    pub(super) fn keg(&self, name: &str, version: &str, needs: &[(&str, bool)], more: Value) {
        let needs = needs.iter().map(|(name, direct)| {
            json!({ "full_name": name, "version": "1", "declared_directly": direct })
        });
        let mut receipt = json!({
            "installed_on_request": true,
            "poured_from_bottle": true,
            "runtime_dependencies": needs.collect::<Vec<_>>(),
            "source": { "tap": "homebrew/core", "spec": "stable" },
        });
        for (key, value) in more.as_object().into_iter().flatten() {
            receipt[key] = value.clone();
        }
        let keg = self.prefix().join("Cellar").join(name).join(version);
        fs::create_dir_all(&keg).unwrap();
        fs::write(keg.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
        let opt = self.prefix().join("opt");
        fs::create_dir_all(&opt).unwrap();
        // The first one stays the one in use.
        let _ = std::os::unix::fs::symlink(&keg, opt.join(name));
    }

    /// A cask as Homebrew writes it; no receipt without `receipt`.
    pub(super) fn room(&self, token: &str, version: &str, receipt: Option<Value>) {
        let metadata = self.prefix().join("Caskroom").join(token).join(".metadata");
        let saved = metadata.join(version).join("20260101000000.000/Casks");
        fs::create_dir_all(&saved).unwrap();
        fs::write(saved.join(format!("{token}.json")), "{}").unwrap();
        fs::create_dir_all(self.prefix().join("Caskroom").join(token).join(version)).unwrap();
        if let Some(receipt) = receipt {
            fs::write(metadata.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
        }
    }
}

fn needing(packages: &[&str], casks: &[&str], direct: bool) -> Option<Value> {
    let list = |names: &[&str]| -> Vec<Value> {
        let all = names.iter();
        all.map(|n| json!({ "full_name": n, "declared_directly": direct }))
            .collect()
    };
    Some(json!({
        "installed_on_request": true,
        "source": { "tap": "homebrew/cask" },
        "runtime_dependencies": { "formula": list(packages), "cask": list(casks) },
    }))
}

/// A font, which every system can have.
pub(super) fn font(token: &str, version: &str, packages: &[&str], casks: &[&str]) -> CaskEntry {
    CaskEntry {
        token: token.into(),
        version: version.into(),
        urls: vec!["https://example.com/font.zip".into()],
        sha256: Some("0".repeat(64)),
        artifacts: vec![json!({ "font": ["Test.ttf"] })],
        depends_on: DependsOn {
            formulas: owned(packages),
            casks: owned(casks),
            ..DependsOn::default()
        },
        ..CaskEntry::default()
    }
}

pub(super) fn publish_all(ferro: &Ferro, catalog: Catalog) {
    let tag = ferro.brew_tag().unwrap();
    let file = ferro.brew_store(&tag).index_file();
    Index::write(&file, &catalog, &tag).unwrap();
    fs::write(file.with_extension("etag"), "").unwrap();
}

fn pairs(names: &[(&str, &str)]) -> BTreeMap<String, String> {
    let owned = |(a, b): &(&str, &str)| ((*a).to_owned(), (*b).to_owned());
    names.iter().map(owned).collect()
}

fn links(graph: &Graph) -> Vec<(&str, &str)> {
    let short = |id: &'_ str| -> usize { "homebrew/".len().min(id.len()) };
    let links = graph.links.iter();
    links
        .map(|l| (&l.from[short(&l.from)..], &l.to[short(&l.to)..]))
        .collect()
}

fn impact(ferro: &Ferro, names: &[&str]) -> UpgradeImpact {
    let options = CaskOptions::default();
    ferro.upgrade_impact(&owned(names), &options).unwrap()
}

fn change<'a>(impact: &'a UpgradeImpact, id: &str) -> &'a Change {
    let found = impact.changes.iter().find(|c| c.package == id);
    found.unwrap_or_else(|| panic!("{id}: {impact:?}"))
}

fn orphans(ferro: &Ferro) -> Vec<String> {
    let all = ferro.brew_orphans().unwrap().into_iter();
    all.map(|p| p.keg.name).collect()
}

const DEPENDENCY: &str = "installed_on_request";

#[test]
fn what_is_named_by_an_alias_is_linked() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    publish_all(
        &ferro,
        Catalog {
            formulas: vec![
                world.formula("certs", "1", &[]),
                world.formula("ssl@4", "4.1", &["certs"]),
                world.formula("engine", "1", &[]),
                world.formula("query", "1", &["engine"]),
            ],
            aliases: pairs(&[("ssl", "ssl@4")]),
            casks: vec![
                font("font-app", "1", &["ssl"], &[]),
                font("font-old", "1", &["ssl"], &[]),
            ],
            ..Catalog::default()
        },
    );
    let dependency = || json!({ DEPENDENCY: false });
    world.keg("certs", "1", &[], dependency());
    world.keg("ssl@4", "4.0", &[("certs", true)], dependency());
    world.keg("engine", "1", &[], dependency());
    // Its receipt says nothing: the catalog does, as for `ferro autoremove`.
    world.keg("query", "1", &[], json!({ "runtime_dependencies": null }));
    // Its formula says `ssl`, so Homebrew writes that it does not name `ssl@4`.
    let tap = json!({ "source": { "tap": "user/tap" } });
    world.keg("acme", "1", &[("certs", false), ("ssl@4", false)], tap);
    world.room("font-app", "1", needing(&["ssl@4", "certs"], &[], false));
    world.room("font-old", "1", None);
    let graph = ferro.graph(&[]).unwrap();
    let expected = [
        ("acme", "ssl@4"),
        ("cask/font-app", "ssl@4"),
        ("cask/font-old", "ssl@4"),
        ("query", "engine"),
        ("ssl@4", "certs"),
    ];
    assert_eq!(links(&graph), expected);
    assert!(orphans(&ferro).is_empty());
    assert!(graph.summary().unneeded.is_empty());
    let tree = ferro.brew_tree("acme", false).unwrap();
    assert_eq!(tree.children[0].children[0].name, "certs");
    let impact = impact(&ferro, &["ssl"]);
    assert_eq!(change(&impact, "homebrew/ssl@4").users.len(), 3);
}

#[test]
fn an_application_upgraded_needs_nothing_it_had() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let catalog = |casks| Catalog {
        formulas: vec![
            world.formula("icu@79", "79", &[]),
            world.formula("extra", "1", &[]),
        ],
        aliases: pairs(&[("icu", "icu@79")]),
        casks,
        ..Catalog::default()
    };
    publish_all(
        &ferro,
        catalog(vec![
            font("font-manager", "3.2", &["icu", "extra"], &["font-more"]),
            font("font-bare", "2", &["icu"], &[]),
            font("font-more", "5", &[], &[]),
        ]),
    );
    world.keg("icu@79", "79", &[], json!({ DEPENDENCY: false }));
    world.room("font-manager", "3.1", needing(&["icu@79"], &[], true));
    world.room("font-bare", "1", None);
    let all = impact(&ferro, &[]);
    let manager = change(&all, "homebrew/cask/font-manager");
    assert_eq!((manager.from.as_str(), manager.to.as_str()), ("3.1", "3.2"));
    let added: Vec<_> = manager
        .added
        .iter()
        .map(|a| (&*a.package, a.installed))
        .collect();
    let expected = [
        ("homebrew/cask/font-more", false),
        ("homebrew/extra", false),
    ];
    assert_eq!(added, expected);
    // What it needed is not known: nothing is said of it.
    assert!(change(&all, "homebrew/cask/font-bare").added.is_empty());

    // The same as the plan of `ferro upgrade`, what it installs included.
    let planned = |ferro: &Ferro| {
        let plan = ferro
            .cask_plan(&[], Mode::Upgrade, &CaskOptions::default())
            .unwrap();
        let casks = plan
            .steps
            .into_iter()
            .map(|s| format!("homebrew/cask/{}", s.cask.token));
        let packages = plan.packages.steps.into_iter();
        let packages = packages.map(|s| format!("homebrew/{}", s.formula.name));
        let all: BTreeSet<String> = casks.chain(packages).collect();
        (all, plan.warnings)
    };
    let told = |impact: &UpgradeImpact| -> BTreeSet<String> {
        let changes = impact.changes.iter().map(|c| c.package.clone());
        let installs = impact.installs.iter().map(|new| new.package.clone());
        changes.chain(installs).collect()
    };
    assert_eq!(told(&all), planned(&ferro).0);
    let more = all
        .installs
        .iter()
        .find(|n| n.package.ends_with("font-more"));
    assert_eq!(more.unwrap().needed_by, ["homebrew/cask/font-manager"]);

    // Pinned, it is left alone.
    let record = world.prefix().join("var/homebrew/pinned_casks");
    fs::create_dir_all(&record).unwrap();
    let room = world.prefix().join("Caskroom/font-bare/1");
    symlink(room, record.join("font-bare")).unwrap();
    let pinned = impact(&ferro, &[]);
    assert_eq!(told(&pinned), planned(&ferro).0);
    assert!(!told(&pinned).contains("homebrew/cask/font-bare"));
    let note = "font-bare is pinned at 1: left alone".to_owned();
    assert!(pinned.notes.contains(&note), "{:?}", pinned.notes);
    fs::remove_dir_all(&record).unwrap();

    // Refused there, it is not announced here.
    deny(&mut ferro, "font-manager");
    let all = impact(&ferro, &[]);
    assert_eq!(told(&all), planned(&ferro).0);
    assert_eq!(all.changes.len(), 1);
    for warning in planned(&ferro).1 {
        assert!(all.notes.contains(&warning), "{warning}");
    }
    assert!(
        all.notes[0].contains("denied by the policy"),
        "{:?}",
        all.notes
    );
    let named = owned(&["font-manager"]);
    assert!(
        ferro
            .upgrade_impact(&named, &CaskOptions::default())
            .is_err()
    );
}

#[test]
fn a_package_and_the_application_that_uses_it_are_upgraded_together() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    publish_all(
        &ferro,
        Catalog {
            formulas: vec![world.formula("base", "2", &[])],
            casks: vec![
                font("font-a", "2", &["base"], &[]),
                font("font-b", "1", &["base"], &[]),
            ],
            ..Catalog::default()
        },
    );
    world.keg("base", "1", &[], json!({ DEPENDENCY: false }));
    world.room("font-a", "1", needing(&["base"], &[], true));
    world.room("font-b", "1", needing(&["base"], &[], true));
    let all = impact(&ferro, &[]);
    let base = change(&all, "homebrew/base");
    let to = "2".to_owned();
    assert_eq!(
        *effect(base, "homebrew/cask/font-a"),
        Effect::Upgraded { to }
    );
    let any = Effect::Accepts { requirement: None };
    assert_eq!(*effect(base, "homebrew/cask/font-b"), any);
    assert!(change(&all, "homebrew/cask/font-a").added.is_empty());
}

#[test]
fn what_comes_from_a_file_is_not_homebrew_s() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    let retired = || {
        Some(Retired {
            date: "2020-01-01".into(),
            because: "changed its licence".into(),
            replacement: None,
        })
    };
    let mut same = world.formula("same", "9", &[]);
    same.disabled = retired();
    let mut sold = font("font-same", "9", &[], &[]);
    sold.deprecated = retired();
    publish_all(
        &ferro,
        Catalog {
            formulas: vec![same],
            casks: vec![sold],
            ..Catalog::default()
        },
    );
    let file = || json!({ "source": { "tap": null, "spec": "stable", "path": "/home/me/a.rb" } });
    world.keg("mine", "1", &[], file());
    world.keg("same", "1", &[], file());
    world.keg("silent", "1", &[], json!({ "source": {} }));
    world.room("font-mine", "1", Some(file()));
    world.room("font-same", "1", Some(file()));
    let graph = ferro.graph(&[]).unwrap();
    assert!(graph.summary().retired.is_empty(), "{:?}", graph.summary());
    let registry = |id: &str| graph.package(id).unwrap().registry.as_deref();
    for id in ["mine", "same", "cask/font-mine", "cask/font-same"] {
        assert_eq!(registry(&format!("homebrew/{id}")), Some("file"));
    }
    assert_eq!(registry("homebrew/silent"), None);
    // Nor is it upgraded to another one of the same name.
    let options = CaskOptions::default();
    let plan = ferro.cask_plan(&[], Mode::Upgrade, &options).unwrap();
    assert!(plan.steps.is_empty());
    assert!(
        ferro
            .brew_plan(&[], Mode::Upgrade)
            .unwrap()
            .steps
            .is_empty()
    );
    assert!(impact(&ferro, &[]).changes.is_empty());
}

#[test]
fn an_application_that_changed_its_name_is_found() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    world.room("font-now", "1", needing(&[], &[], true));
    symlink("font-now", world.prefix().join("Caskroom/font-then")).unwrap();
    world.room("font-user", "1", needing(&[], &["font-then"], true));
    // As its link says, without any catalog.
    let graph = ferro.graph(&[]).unwrap();
    assert_eq!(links(&graph), [("cask/font-user", "cask/font-now")]);
    assert!(graph.summary().missing.is_empty());
    let id = ferro.graph_id(&graph, "font-then").unwrap();
    assert_eq!(id, "homebrew/cask/font-now");
    // Or as the catalog does.
    fs::remove_file(world.prefix().join("Caskroom/font-then")).unwrap();
    publish_all(
        &ferro,
        Catalog {
            casks: vec![
                font("font-now", "1", &[], &[]),
                font("font-user", "1", &[], &[]),
            ],
            cask_renames: pairs(&[("font-then", "font-now")]),
            ..Catalog::default()
        },
    );
    let graph = ferro.graph(&[]).unwrap();
    assert_eq!(links(&graph), [("cask/font-user", "cask/font-now")]);
}

#[test]
fn a_program_built_with_an_older_library_is_told_apart() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let library = with(world.formula("library", "3", &[]), 2);
    let program = with(world.formula("program", "2", &["library"]), 1);
    publish(&ferro, vec![library, program], &[]);
    world.keg("library", "2", &[], json!({ "source": { "tap": "homebrew/core", "spec": "stable", "versions": { "compatibility_version": 2 } } }));
    let noted =
        json!([{ "full_name": "library", "compatibility_version": 1, "declared_directly": true }]);
    world.keg(
        "program",
        "1",
        &[],
        json!({ "runtime_dependencies": noted }),
    );
    let prefix = ferro.brew_place().unwrap().prefix;
    assert_eq!(
        prefix.installed("library").unwrap().receipt.compatibility(),
        2
    );
    ferro.brew_pin("program", true).unwrap();
    let all = impact(&ferro, &["library"]);
    let library = change(&all, "homebrew/library");
    assert_eq!(*effect(library, "homebrew/program"), Effect::Behind);
    let said = library.effects().join("\n");
    assert!(
        said.contains("built with a version Homebrew does not call compatible"),
        "{said}"
    );
    assert!(!said.contains("the two versions"), "{said}");
    // The plan says it in its own words: not twice.
    assert!(
        !all.notes.iter().any(|n| n.contains("which changes")),
        "{:?}",
        all.notes
    );
}

#[test]
fn each_package_brought_by_the_others_has_its_reason() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    publish(
        &ferro,
        vec![
            world.formula("ssl", "2", &[]),
            world.formula("text", "2", &[]),
            world.formula("get", "2", &["ssl", "text"]),
        ],
        &[],
    );
    world.keg("ssl", "1", &[], json!({ DEPENDENCY: false }));
    world.keg("text", "1", &[], json!({}));
    world.keg("get", "1", &[("ssl", true), ("text", true)], json!({}));
    let all = impact(&ferro, &["ssl"]);
    let reasons: Vec<_> = all
        .changes
        .iter()
        .map(|c| (c.package.as_str(), c.asked, c.reason().unwrap_or_default()))
        .collect();
    let expected = [
        (
            "homebrew/get",
            false,
            "upgraded because it was built with an earlier ssl".to_owned(),
        ),
        ("homebrew/ssl", true, String::new()),
        (
            "homebrew/text",
            false,
            "upgraded because get needs it".to_owned(),
        ),
    ];
    assert_eq!(reasons, expected);
    let named = owned(&["ssl"]);
    let planned = ferro.brew_plan(&named, Mode::Upgrade).unwrap().steps.len();
    assert_eq!(planned, all.changes.len());
}

#[test]
fn a_package_ferro_lacks_does_not_hide_that_of_homebrew() {
    let Some(world) = World::new() else { return };
    let registries = Paths::at(world.dir.path().join("ferro")).registries();
    publish_tool(&world.server, &registries, "test", "query", "2.0.0", &[]);
    publish_tool(
        &world.server,
        &registries,
        "test",
        "wrap",
        "1.0.0",
        &["query"],
    );
    let mut ferro = world.ferro();
    publish(&ferro, vec![world.formula("query", "1.8", &[])], &[]);
    world.keg("query", "1.6", &[], json!({}));
    let options = crate::InstallOptions {
        no_dependencies: true,
        ..crate::InstallOptions::default()
    };
    let target = [crate::Target::parse("wrap").unwrap()];
    let plan = ferro.plan_install(&target, options).unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    let named = owned(&["query"]);
    let graph = ferro.graph(&named).unwrap();
    assert_eq!(ferro.graph_id(&graph, "query").unwrap(), "homebrew/query");
    assert!(!graph.package("query").unwrap().installed);
    let all = impact(&ferro, &["query"]);
    assert_eq!(all.changes[0].package, "homebrew/query");
    // With none installed, it is the missing one.
    fs::remove_dir_all(world.prefix().join("Cellar/query")).unwrap();
    let graph = ferro.graph(&named).unwrap();
    assert_eq!(ferro.graph_id(&graph, "query").unwrap(), "query");
}

/// What the plans of `ferro upgrade` put in place, and what they say.
fn upgraded(ferro: &Ferro) -> (BTreeSet<String>, Vec<String>) {
    let packages = ferro.brew_plan(&[], Mode::Upgrade).unwrap();
    let casks = ferro.cask_plan(&[], Mode::Upgrade, &CaskOptions::default());
    let casks = casks.unwrap();
    let all = packages.steps.iter().chain(&casks.packages.steps);
    let all = all.map(|s| format!("homebrew/{}", s.formula.name));
    let tokens = casks.steps.iter();
    let tokens = tokens.map(|s| format!("homebrew/cask/{}", s.cask.token));
    let said = [packages.warnings, casks.warnings].concat();
    (all.chain(tokens).collect(), said)
}

/// What an upgrade of everything takes and says, which the graph gives the same.
fn taken(ferro: &Ferro) -> (Vec<String>, String) {
    let (planned, said) = upgraded(ferro);
    let impact = impact(ferro, &[]);
    let changes = impact.changes.iter().map(|c| &c.package);
    let told = changes.chain(impact.installs.iter().map(|new| &new.package));
    assert_eq!(told.cloned().collect::<BTreeSet<_>>(), planned);
    let [told, planned_notes] = [&impact.notes, &said].map(|n| n.iter().collect::<BTreeSet<_>>());
    assert_eq!(told, planned_notes);
    let short = |id: &String| id.trim_start_matches("homebrew/").to_owned();
    (planned.iter().map(short).collect(), said.join("\n"))
}

#[test]
fn an_application_refused_brings_nothing() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let publish_with = |ferro: &Ferro, change: &dyn Fn(&mut CaskEntry)| {
        let mut refused = font(
            "font-refused",
            "2",
            &["only", "both"],
            &["font-only", "font-both"],
        );
        change(&mut refused);
        publish_all(
            ferro,
            Catalog {
                formulas: vec![
                    world.formula("only", "1", &["under"]),
                    world.formula("under", "1", &[]),
                    world.formula("both", "1", &[]),
                ],
                casks: vec![
                    refused,
                    font("font-taken", "2", &["both"], &["font-both"]),
                    font("font-only", "1", &[], &[]),
                    font("font-both", "1", &[], &[]),
                ],
                ..Catalog::default()
            },
        );
    };
    world.room("font-refused", "1", needing(&[], &[], true));
    world.room("font-taken", "1", needing(&[], &[], true));
    world.room("font-there", "1", needing(&[], &[], true));
    publish_with(&ferro, &|_| {});
    assert_eq!(taken(&ferro).0.len(), 7);

    let kept = ["both", "cask/font-both", "cask/font-taken"];
    let check = |ferro: &Ferro, why: &str| {
        let (all, said) = taken(ferro);
        assert_eq!(all, kept, "{why}");
        assert!(said.contains(why), "{said}");
        // What stays has its own reason, and what is refused is not one.
        let impact = impact(ferro, &[]);
        for new in &impact.installs {
            assert_eq!(new.needed_by, ["homebrew/cask/font-taken"]);
        }
        // Named, it is refused as before.
        let named = owned(&["font-refused"]);
        let options = CaskOptions::default();
        let refused = ferro.cask_plan(&named, Mode::Upgrade, &options);
        assert!(refused.unwrap_err().to_string().contains(why));
        let told = ferro.upgrade_impact(&named, &options);
        assert!(told.unwrap_err().to_string().contains(why));
    };
    publish_with(&ferro, &|cask| cask.conflicts = owned(&["font-there"]));
    check(&ferro, "it cannot be there together with font-there");
    publish_with(&ferro, &|cask| cask.incompatible = true);
    check(&ferro, "font-refused cannot be installed");
    publish_with(&ferro, &|cask| cask.sha256 = None);
    ferro.config.security.require_signatures = true;
    check(&ferro, "its vendor gives no digest");
    ferro.config.security.require_signatures = false;
    publish_with(&ferro, &|_| {});
    deny(&mut ferro, "font-refused");
    check(&ferro, "denied by the policy");
}

#[test]
fn a_chain_of_applications_is_refused_as_a_whole() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish_all(
        &ferro,
        Catalog {
            formulas: vec![
                world.formula("low", "1", &[]),
                world.formula("mid", "1", &["low"]),
            ],
            casks: vec![
                font("font-a", "2", &[], &["font-b"]),
                font("font-b", "2", &["mid"], &["font-c"]),
                font("font-c", "2", &[], &[]),
                font("font-d", "2", &[], &["font-c"]),
            ],
            ..Catalog::default()
        },
    );
    world.room("font-a", "1", needing(&[], &[], true));
    let all = ["cask/font-a", "cask/font-b", "cask/font-c", "low", "mid"];
    assert_eq!(taken(&ferro).0, all);

    // The one in the middle is refused: neither end is left, and it is said of the first.
    deny(&mut ferro, "font-b");
    let (none, said) = taken(&ferro);
    assert!(none.is_empty(), "{none:?}");
    let because = "font-a cannot be installed, because of font-b, which it needs: ";
    assert!(said.starts_with(because), "{said}");

    // Another one needs the last.
    world.room("font-d", "1", needing(&[], &[], true));
    assert_eq!(taken(&ferro).0, ["cask/font-c", "cask/font-d"]);
    let brought = impact(&ferro, &[]).installs;
    assert_eq!(brought[0].needed_by, ["homebrew/cask/font-d"]);

    // It is there, and outdated: it is upgraded for itself.
    world.room("font-c", "1", needing(&[], &[], true));
    assert_eq!(taken(&ferro).0, ["cask/font-c", "cask/font-d"]);
    let all = impact(&ferro, &[]);
    assert!(all.installs.is_empty() && change(&all, "homebrew/cask/font-c").asked);

    // The one in the middle is there: only what it brings goes with it.
    world.room("font-b", "1", needing(&[], &[], true));
    let expected = ["cask/font-a", "cask/font-c", "cask/font-d"];
    assert_eq!(taken(&ferro).0, expected);
}

#[test]
fn an_application_whose_packages_are_refused_does_not_stop_the_others() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish_all(
        &ferro,
        Catalog {
            formulas: vec![
                world.formula("fine", "1", &[]),
                world.formula("denied", "1", &["fine"]),
                world.formula("program", "1", &["denied"]),
            ],
            casks: vec![
                font("font-a", "2", &["program"], &["font-more"]),
                font("font-b", "2", &["fine"], &[]),
                font("font-more", "1", &[], &[]),
            ],
            ..Catalog::default()
        },
    );
    world.room("font-a", "1", needing(&[], &[], true));
    world.room("font-b", "1", needing(&[], &[], true));
    deny(&mut ferro, "denied");
    let (all, said) = taken(&ferro);
    assert_eq!(all, ["cask/font-b", "fine"]);
    let because = "font-a cannot be installed, because of denied, which it needs: ";
    assert!(said.starts_with(because), "{said}");
}

#[test]
fn a_package_refused_leaves_nothing_of_what_it_needs() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish(
        &ferro,
        vec![
            world.formula("low", "1", &[]),
            world.formula("mid", "1", &["low"]),
            world.formula("shared", "1", &[]),
            world.formula("top", "2", &["mid", "shared"]),
            world.formula("other", "2", &["shared"]),
        ],
        &[],
    );
    world.keg("top", "1", &[], json!({}));
    world.keg("other", "1", &[], json!({}));
    assert_eq!(taken(&ferro).0, ["low", "mid", "other", "shared", "top"]);
    // Itself, or in the middle of a chain.
    for denied in ["top", "mid"] {
        deny(&mut ferro, denied);
        let (all, said) = taken(&ferro);
        assert_eq!(all, ["other", "shared"], "{denied}");
        assert!(said.starts_with("top stays as it is: "), "{said}");
        assert_eq!(
            impact(&ferro, &[]).installs[0].needed_by,
            ["homebrew/other"]
        );
    }
}

/// The links of a bill of materials, by the names of the graph; and what is not known of
/// them, by package.
fn told(ferro: &Ferro, named: &[&str]) -> (Vec<(String, String)>, Vec<String>) {
    let sbom = ferro
        .sbom(&owned(named), crate::SbomFormat::CycloneDx, Some(0))
        .unwrap();
    let sbom: Value = serde_json::from_str(&sbom.text).unwrap();
    let mut ids = BTreeMap::new();
    let mut links = Vec::new();
    for component in sbom["components"].as_array().unwrap() {
        let name = component["name"].as_str().unwrap();
        let reference = component["bom-ref"].as_str().unwrap();
        let id = match reference.split('-').next().unwrap() {
            "brew" => format!("homebrew/{name}"),
            "cask" => format!("homebrew/cask/{name}"),
            _ => name.to_owned(),
        };
        for property in component["properties"].as_array().unwrap() {
            if property["name"] == "ferro:needs-not-installed" {
                let missing = property["value"].as_str().unwrap().split(", ");
                links.extend(missing.map(|name| (id.clone(), format!("homebrew/{name}"))));
            }
        }
        ids.insert(reference.to_owned(), id);
    }
    for dependency in sbom["dependencies"].as_array().unwrap() {
        let Some(from) = ids.get(dependency["ref"].as_str().unwrap()) else {
            continue;
        };
        for to in dependency["dependsOn"].as_array().unwrap() {
            links.push((from.clone(), ids[to.as_str().unwrap()].clone()));
        }
    }
    links.sort();
    let unknown = sbom["compositions"].as_array().unwrap().iter();
    let unknown = unknown.filter(|c| c["aggregate"] == "unknown");
    let unknown = unknown.flat_map(|c| c["dependencies"].as_array().into_iter().flatten());
    let unknown = unknown
        .map(|id| ids[id.as_str().unwrap()].clone())
        .collect();
    (links, unknown)
}

fn drawn(ferro: &Ferro, named: &[&str]) -> Vec<(String, String)> {
    let graph = ferro.graph(&owned(named)).unwrap();
    let links = graph.links.iter();
    links.map(|l| (l.from.clone(), l.to.clone())).collect()
}

/// Aliases, former names, casks, receipts that say nothing, old ones, what is missing.
fn varied(world: &World, ferro: &Ferro) {
    publish_all(
        ferro,
        Catalog {
            formulas: vec![
                world.formula("certs", "1", &[]),
                world.formula("ssl@4", "4.1", &["certs"]),
                world.formula("ssh", "1", &["ssl@4"]),
                world.formula("query", "1", &["ssl"]),
                world.formula("silent", "1", &[]),
                world.formula("tool", "1", &[]),
            ],
            aliases: pairs(&[("ssl", "ssl@4")]),
            renames: pairs(&[("tool-old", "tool")]),
            casks: vec![font("font-old", "1", &["ssl"], &[])],
            ..Catalog::default()
        },
    );
    let nothing = || json!({ "runtime_dependencies": null });
    world.keg("certs", "1", &[], json!({}));
    world.keg("ssl@4", "4.0", &[("certs", true)], json!({}));
    world.keg("ssh", "1", &[("ssl@4", true), ("certs", false)], json!({}));
    world.keg("tool-old", "1", &[], json!({}));
    world.keg("query", "1", &[], nothing());
    world.keg("silent", "1", &[], nothing());
    // Under an alias, a former name and that of today; and one that is not there.
    let needs = [("ssl", true), ("tool", true), ("gone", true)];
    world.keg("acme", "1", &needs, json!({}));
    // An old receipt: all it needs, without telling what its formula names.
    let all = ["ssh", "ssl@4", "certs"].map(|name| json!({ "full_name": name }));
    world.keg("aged", "1", &[], json!({ "runtime_dependencies": all }));
    world.room(
        "font-app",
        "1",
        needing(&["ssl@4", "certs"], &["font-old"], false),
    );
    world.room("font-old", "1", None);
}

/// `ferro sbom` has the links of `ferro graph`.
#[test]
fn a_bill_of_materials_has_the_links_of_the_graph() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    varied(&world, &ferro);
    let (links, unknown) = told(&ferro, &[]);
    assert_eq!(links, drawn(&ferro, &[]));
    let of = |from: &str| -> Vec<&str> {
        let links = links.iter().filter(|(id, _)| id == from);
        links.map(|(_, to)| to.as_str()).collect()
    };
    assert_eq!(of("homebrew/aged"), ["homebrew/ssh"]);
    assert_eq!(of("homebrew/query"), ["homebrew/ssl@4"]);
    assert_eq!(
        of("homebrew/acme"),
        ["homebrew/gone", "homebrew/ssl@4", "homebrew/tool-old"]
    );
    // Not that it needs nothing: that it is not recorded.
    let expected = [
        "homebrew/aged",
        "homebrew/query",
        "homebrew/silent",
        "homebrew/cask/font-old",
    ];
    assert_eq!(unknown, expected);

    // One is found under each of its names, with what it needs.
    for (name, expected) in [
        ("homebrew/ssl", 1),
        ("tool", 0),
        ("tool-old", 0),
        ("font-app", 4),
        ("homebrew/ssl@4@4.0", 1),
    ] {
        assert_eq!(told(&ferro, &[name]).0.len(), expected, "{name}");
    }
    let refused = |name: &str| ferro.sbom(&owned(&[name]), crate::SbomFormat::Spdx, None);
    assert!(refused("gone").is_err() && refused("homebrew/acme@2").is_err());

    // Another version kept beside has the needs of its own receipt.
    world.keg("ssh", "0.9", &[("certs", true)], json!({}));
    let (links, _) = told(&ferro, &["homebrew/ssh@0.9"]);
    let certs = ("homebrew/ssh".to_owned(), "homebrew/certs".to_owned());
    assert_eq!(links, [certs]);
}

/// What `ferro audit --vulnerabilities` looks at, by the names of the graph; without the
/// packages of the Homebrew the machine of these tests may have, which it reads too.
fn audited(ferro: &Ferro, named: &[&str]) -> BTreeMap<String, crate::Checked> {
    let report = ferro.vulnerabilities(&owned(named)).unwrap();
    let packages = report.packages.into_iter();
    packages
        .filter(|p| p.other_homebrew.is_none())
        .map(|p| {
            let id = match p.source {
                crate::Owner::Ferro => p.name.clone(),
                crate::Owner::Homebrew => format!("homebrew/{}", p.name),
                crate::Owner::Application => format!("homebrew/cask/{}", p.name),
            };
            match p.beside {
                true => (format!("{id} {}", p.version), p),
                false => (id, p),
            }
        })
        .collect()
}

/// The name of the graph, from one of the audit.
fn id_of(called: &str) -> String {
    match called.strip_suffix(" (application)") {
        Some(token) => format!("homebrew/cask/{token}"),
        None => format!("homebrew/{called}"),
    }
}

/// `ferro audit --vulnerabilities` has the links of `ferro graph` and of `ferro sbom`, and
/// the ways of `ferro why`.
#[test]
fn the_audit_has_the_links_of_the_graph() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    varied(&world, &ferro);
    // An application with the name of a package; one only another application needs.
    world.keg(
        "quiet",
        "1",
        &[("aged", true)],
        json!({ DEPENDENCY: false }),
    );
    world.room("quiet", "1", needing(&["quiet"], &["font-more"], true));
    let mut brought = needing(&["certs"], &[], true).unwrap();
    brought[DEPENDENCY] = false.into();
    world.room("font-more", "1", Some(brought));
    // Only another version, kept beside, needs this one.
    world.keg("legacy", "1", &[], json!({ DEPENDENCY: false }));
    for name in ["certs", "ssl@4"] {
        let version = if name == "certs" { "1" } else { "4.0" };
        let needs: &[_] = if name == "certs" {
            &[]
        } else {
            &[("certs", true)]
        };
        world.keg(name, version, needs, json!({ DEPENDENCY: false }));
    }

    let same = |named: &[&str]| -> usize {
        let packages = audited(&ferro, named);
        let graph = ferro.graph(&owned(named)).unwrap();
        let ids = named
            .iter()
            .map(|name| ferro.graph_id(&graph, name).unwrap());
        let ids: Vec<String> = ids.collect();
        let part = match named.is_empty() {
            true => graph.clone(),
            false => graph.around(&ids, false),
        };
        let there = part.packages.iter().filter(|p| p.installed);
        let there: Vec<&String> = there.map(|p| &p.id).collect();
        assert_eq!(packages.keys().collect::<Vec<_>>(), there, "{named:?}");
        for (id, package) in &packages {
            let users = graph.links.iter().filter(|link| link.to == *id);
            let users: BTreeSet<_> = users.map(|link| link.from.clone()).collect();
            let told: BTreeSet<_> = package.needed_by.iter().map(|n| id_of(n)).collect();
            assert_eq!(told, users, "{id}");
            assert_eq!(package.asked, graph.package(id).unwrap().explicit, "{id}");
            if let Some(name) = id.strip_prefix("homebrew/").filter(|n| !n.contains('/')) {
                let why = ferro.brew_why(name).unwrap();
                let direct: BTreeSet<_> = why.needed_by.iter().collect();
                assert_eq!(direct, package.needed_by.iter().collect(), "{id}");
                let shortest = why.chains.first().filter(|_| !package.asked);
                assert_eq!(
                    shortest.cloned().unwrap_or_default(),
                    package.because,
                    "{id}"
                );
            }
        }
        packages.len()
    };
    let all = same(&[]);
    assert_eq!(all, 14);
    assert_eq!(told(&ferro, &[]).0, drawn(&ferro, &[]));
    for name in [
        "homebrew/ssl",
        "tool",
        "font-app",
        "homebrew/cask/quiet",
        "aged",
        "query",
    ] {
        assert!(same(&[name]) < all, "{name}");
    }
    let packages = audited(&ferro, &[]);
    let certs = &packages["homebrew/certs"];
    assert_eq!(certs.because.last().unwrap(), "certs");
    assert_eq!(certs.needed_by, ["font-more (application)", "ssl@4"]);
    assert_eq!(packages["homebrew/ssl@4"].needed_by.len(), 5);
    let more = &packages["homebrew/cask/font-more"];
    assert_eq!(
        more.because,
        ["quiet (application)", "font-more (application)"]
    );
    // Under one name, what is there under it: the package and the application.
    let both = audited(&ferro, &["quiet"]);
    assert!(both.contains_key("homebrew/quiet") && both.contains_key("homebrew/cask/quiet"));
    // One that is needed, and is not there.
    let error = ferro.vulnerabilities(&owned(&["gone"])).unwrap_err();
    assert!(error.to_string().contains("gone"), "{error}");

    // A version kept beside: its own needs, which the one in use may not have.
    world.keg(
        "ssh",
        "0.9",
        &[("legacy", true), ("ssl@4", true)],
        json!({ DEPENDENCY: false }),
    );
    let packages = audited(&ferro, &["ssh"]);
    let ids: Vec<&str> = packages.keys().map(String::as_str).collect();
    let expected = ["certs", "legacy", "ssh", "ssh 0.9", "ssl@4"];
    assert_eq!(ids, expected.map(|name| format!("homebrew/{name}")));
    let legacy = &packages["homebrew/legacy"];
    assert_eq!(legacy.needed_by, ["ssh 0.9"]);
    assert_eq!(legacy.because, ["ssh 0.9", "legacy"]);
    // Said once when both need it; and what needs the package uses the one in use.
    assert!(
        !packages["homebrew/ssl@4"]
            .needed_by
            .contains(&"ssh 0.9".to_owned())
    );
    let old = &packages["homebrew/ssh 0.9"];
    assert!(old.asked && old.needed_by.is_empty() && old.because.is_empty());
    let sbom = ferro
        .sbom(&owned(&["ssh"]), crate::SbomFormat::Spdx, None)
        .unwrap();
    assert_eq!(sbom.packages, packages.len());
}

/// The catalog is downloaded for the vulnerabilities, not for the links.
#[test]
fn the_audit_does_without_a_catalog_for_links_alone() {
    let Some(world) = World::new() else { return };
    let ferro = world.ferro();
    let private =
        |needs: Value| json!({ "source": { "tap": "someone/tap" }, "runtime_dependencies": needs });
    world.keg(
        "mine",
        "1",
        &[],
        private(json!([{ "full_name": "someone/tap/base" }])),
    );
    world.keg("base", "1", &[], private(Value::Null));
    // Damaged: nothing says what it needs, nor where it comes from.
    world.keg("broken", "1", &[], json!({}));
    let broken = world.prefix().join("Cellar/broken/1/INSTALL_RECEIPT.json");
    fs::write(broken, "{").unwrap();
    world.room("font-old", "1", None);
    // Named: the Homebrew of the machine of these tests may have public ones.
    let mut all = vec!["mine", "base", "broken", "font-old"];
    let packages = audited(&ferro, &all);
    assert_eq!(packages.len(), 4);
    assert_eq!(packages["homebrew/base"].needed_by, ["mine"]);
    assert!(ferro.brew_known().unwrap().is_none());
    // One of Homebrew's own is looked up: then it is needed.
    world.keg("core", "1", &[], json!({}));
    all.push("core");
    assert!(ferro.vulnerabilities(&owned(&all)).is_err());
    assert_eq!(audited(&ferro, &["mine"]).len(), 2);
}

/// One that cannot be removed stays, with what it needs, and the others go.
#[test]
fn an_orphan_that_cannot_be_removed_does_not_stop_the_others() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let orphan = || json!({ DEPENDENCY: false, "poured_from_bottle": true });
    world.keg("base", "1", &[], orphan());
    world.keg("tool", "1", &[("base", true)], orphan());
    world.keg("shared", "1", &[], orphan());
    world.keg("zed", "1", &[("shared", true)], orphan());
    let database = rusqlite::Connection::open(ferro.paths().db_file()).unwrap();
    let refuse = "CREATE TRIGGER no BEFORE INSERT ON transactions WHEN NEW.package = 'tool'
                  BEGIN SELECT RAISE(ABORT, 'not this one'); END";
    database.execute_batch(refuse).unwrap();
    let (removed, left) = ferro.brew_autoremove().unwrap();
    let removed: Vec<&str> = removed.iter().map(|p| p.keg.name.as_str()).collect();
    // What needs another goes before it.
    assert_eq!(removed, ["zed", "shared"]);
    let names: Vec<&str> = left.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["tool", "base"]);
    assert!(left[0].reason.contains("not this one"), "{left:?}");
    assert!(left[1].reason.contains("tool needs it"), "{left:?}");
    database.execute_batch("DROP TRIGGER no").unwrap();
    assert_eq!(ferro.brew_autoremove().unwrap().0.len(), 2);
    assert!(ferro.brew_orphans().unwrap().is_empty());
}
