//! Packages of Homebrew through the engine: a made-up catalog, and its packages served
//! by a local HTTP server.

use std::path::{Path, PathBuf};

use ferro_brew::api::Catalog;
use ferro_brew::plan::Mode;
use ferro_brew::{Bottle, BrewFormula, Index};
use ferro_model::TransactionStatus;
use ferro_testkit::{Entry, TempDir, TestServer, publish_tool, sha256, tar_gz};

use super::*;

struct World {
    dir: TempDir,
    server: TestServer,
    catalog: Catalog,
}

impl World {
    fn new() -> World {
        World {
            dir: TempDir::new("brew"),
            server: TestServer::start(),
            catalog: Catalog {
                generated_at: 1,
                homebrew_version: "7.0.0".to_owned(),
                ..Catalog::default()
            },
        }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("ferro")
    }

    /// Publishes a version of a package, with one command of its name.
    fn publish(&mut self, name: &str, version: &str, dependencies: &[&str]) {
        let command = name.split('@').next().unwrap();
        let archive = tar_gz(&[
            Entry::bin(
                &format!("{name}/{version}/bin/{command}"),
                &format!("#!/bin/sh\necho {name} {version} @@HOMEBREW_PREFIX@@\n"),
            ),
            Entry::file(&format!("{name}/{version}/README.md"), version),
        ]);
        let digest = sha256(&archive);
        let image = name.replace('@', "/");
        let path = format!("/bottles/{image}/blobs/sha256:{digest}");
        self.server.serve(&path, archive);
        self.catalog.formulas.retain(|f| f.name != name);
        self.catalog.formulas.push(BrewFormula {
            name: name.to_owned(),
            version: version.to_owned(),
            description: format!("the {name} of the tests"),
            bottle: Some(Bottle {
                sha256: digest,
                cellar: ":any".to_owned(),
                tag: None,
            }),
            dependencies: dependencies.iter().map(|&d| d.to_owned()).collect(),
            executables: vec![command.to_owned()],
            ..BrewFormula::default()
        });
        self.catalog.generated_at += 1;
    }

    /// Opened with the catalog as it is now, just compared with the published one.
    fn ferro(&self) -> Ferro {
        let mut ferro = Ferro::open(Paths::at(self.root())).unwrap();
        let prefix = self.root().display().to_string();
        ferro.set_config("homebrew.prefix", &prefix).unwrap();
        ferro
            .set_config("homebrew.bottles", &self.server.url("/bottles"))
            .unwrap();
        let tag = ferro.brew_place().unwrap().tag;
        let store = ferro_brew::store::Store::new(&self.root().join("homebrew"), &tag);
        std::fs::create_dir_all(self.root().join("homebrew")).unwrap();
        Index::write(&store.index_file(), &self.catalog, &tag).unwrap();
        std::fs::write(store.index_file().with_extension("etag"), "x").unwrap();
        ferro
    }
}

fn install(ferro: &mut Ferro, names: &[&str], mode: Mode) -> Result<Vec<String>, Error> {
    let names: Vec<String> = names.iter().map(|&n| n.to_owned()).collect();
    let plan = ferro.brew_plan(&names, mode)?;
    let done = ferro.brew_install(&plan, false, &mut Silent)?;
    Ok(done.into_iter().map(|d| d.name).collect())
}

fn run(root: &Path, command: &str) -> String {
    let command = root.join("bin").join(command);
    let output = std::process::Command::new("/bin/sh").arg(command).output();
    String::from_utf8(output.unwrap().stdout).unwrap()
}

/// This machine has the libraries packages expect of the system: otherwise theirs are
/// installed too, which the catalog of these tests does not have.
fn ready() -> bool {
    !cfg!(target_os = "linux") || !ferro_brew::runtime::missing_runtime().any()
}

#[test]
fn a_package_of_homebrew_lives_and_goes() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("app", "2.0", &["base"]);
    let mut ferro = world.ferro();
    assert_eq!(
        install(&mut ferro, &["app"], Mode::Install).unwrap(),
        ["base", "app"]
    );
    let root = world.root();
    assert_eq!(run(&root, "app"), format!("app 2.0 {}\n", root.display()));
    assert!(ferro.brew_adopted().unwrap());
    assert_eq!(ferro.brew_uses("base").unwrap(), ["app"]);
    assert_eq!(ferro.brew_chains("base").unwrap(), [["app", "base"]]);

    // Needed: it stays, and nothing changes.
    let refused = ferro.brew_uninstall(&["base".to_owned()], false);
    assert!(
        matches!(refused, Err(Error::BrewNeeded { .. })),
        "{refused:?}"
    );
    assert_eq!(run(&root, "base"), format!("base 1.0 {}\n", root.display()));
    assert!(ferro.brew_orphans().unwrap().is_empty());

    ferro.brew_uninstall(&["app".to_owned()], false).unwrap();
    assert!(!root.join("bin/app").exists());
    let orphans = ferro.brew_orphans().unwrap();
    assert_eq!(orphans.len(), 1);
    assert_eq!(orphans[0].keg.name, "base");

    let history = ferro.history(10).unwrap();
    let actions: Vec<&str> = history.iter().map(|r| r.action.as_str()).collect();
    assert_eq!(actions, ["brew-uninstall", "brew-install", "brew-install"]);
    assert!(
        history
            .iter()
            .all(|r| r.status == TransactionStatus::Committed)
    );
}

#[test]
fn an_upgrade_keeps_the_version_before() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("app", "1.0", &["base"]);
    install(&mut world.ferro(), &["app"], Mode::Install).unwrap();

    world.publish("base", "1.1", &[]);
    world.publish("app", "1.1", &["base"]);
    let mut ferro = world.ferro();
    let outdated: Vec<String> = ferro
        .brew_outdated()
        .unwrap()
        .into_iter()
        .map(|o| o.name)
        .collect();
    assert_eq!(outdated, ["app", "base"]);
    assert_eq!(
        install(&mut ferro, &[], Mode::Upgrade).unwrap(),
        ["base", "app"]
    );
    let root = world.root();
    assert!(run(&root, "app").starts_with("app 1.1 "));
    // Only asked for by name are those that were.
    let base = ferro.brew_installed("base").unwrap().unwrap();
    assert!(!base.receipt.on_request());
    assert_eq!(base.others, ["1.0"]);

    ferro.brew_switch("app", "1.0").unwrap();
    assert!(run(&root, "app").starts_with("app 1.0 "));
    ferro.brew_pin("app", true).unwrap();
    assert_eq!(
        install(&mut ferro, &[], Mode::Upgrade).unwrap(),
        [] as [String; 0]
    );
    assert!(run(&root, "app").starts_with("app 1.0 "));
}

#[test]
fn a_changed_file_is_found() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    let names = ["app".to_owned()];
    for deep in [false, true] {
        let report = ferro.brew_verify(&names, deep, &mut Silent).unwrap();
        assert!(report.intact(), "{report:?}");
        assert_eq!(report.packages[0].verdict, "verified");
    }
    std::fs::write(world.root().join("Cellar/app/1.0/README.md"), "other").unwrap();
    std::fs::write(world.root().join("Cellar/app/1.0/new"), "x").unwrap();
    for deep in [false, true] {
        let report = ferro.brew_verify(&names, deep, &mut Silent).unwrap();
        let issues = &report.packages[0].issues;
        let issues: Vec<(&str, &str)> = issues.iter().map(|i| (i.kind, i.path.as_str())).collect();
        assert_eq!(issues, [("modified", "README.md"), ("unexpected", "new")]);
    }
}

#[test]
fn a_file_that_is_not_the_one_signed_is_refused() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    world.publish("app", "1.0", &["base"]);
    let digest = world.catalog.formulas[1]
        .bottle
        .as_ref()
        .unwrap()
        .sha256
        .clone();
    let path = format!("/bottles/app/blobs/sha256:{digest}");
    world.server.serve(&path, "something else");
    let mut ferro = world.ferro();
    let refused = install(&mut ferro, &["app"], Mode::Install).unwrap_err();
    assert!(refused.to_string().contains("SHA-256"), "{refused}");
    // Nothing was put in place, the dependency neither.
    assert!(ferro.brew_list().unwrap().is_empty());
}

#[test]
fn a_name_is_ours_first_then_homebrew_s() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("both", "1.0", &[]);
    world.publish("theirs", "1.0", &[]);
    world.publish("node@24", "24.1", &[]);
    let registries = Paths::at(world.root()).registries();
    publish_tool(&world.server, &registries, "test", "both", "2.0.0", &[]);
    let mut ferro = world.ferro();
    let takes = |ferro: &Ferro, name: &str| ferro.brew_takes(name).unwrap();
    assert_eq!(takes(&ferro, "both"), None);
    assert_eq!(takes(&ferro, "homebrew/both").as_deref(), Some("both"));
    assert_eq!(takes(&ferro, "theirs").as_deref(), Some("theirs"));
    assert_eq!(takes(&ferro, "node@24").as_deref(), Some("node@24"));
    assert_eq!(takes(&ferro, "neither"), None);
    assert_eq!(takes(&ferro, "test/both"), None);

    // Once installed from Homebrew, it stays Homebrew's.
    install(&mut ferro, &["both"], Mode::Install).unwrap();
    assert_eq!(takes(&ferro, "both").as_deref(), Some("both"));
    assert_eq!(ferro.brew_owns("both").unwrap().as_deref(), Some("both"));
    assert_eq!(ferro.brew_owns("theirs").unwrap(), None);

    ferro.set_config("homebrew.enabled", "false").unwrap();
    assert_eq!(takes(&ferro, "theirs"), None);
    assert!(!ferro.brew_adopted().unwrap());
}

#[test]
fn a_brewfile_is_followed() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    world.publish("other", "1.0", &[]);
    let mut ferro = world.ferro();
    let path = world.dir.path().join("Brewfile");
    let text =
        "brew \"app\", pin: true, version_file: \".app-version\"\nbrew \"other\"\nbrew \"a/b/c\"\n";
    std::fs::write(&path, text).unwrap();
    let file = ferro.brewfile(&path).unwrap();
    let needs = ferro.brew_bundle_needs(&file, true).unwrap();
    assert_eq!(needs.packages, ["app", "other"]);
    assert_eq!(needs.gaps.iter().filter(|g| !g.possible).count(), 1);
    let plan = ferro.brew_bundle_plan(&file, &needs).unwrap();
    let done = ferro.brew_install(&plan, false, &mut Silent).unwrap();
    let changed: Vec<String> = done.into_iter().map(|d| d.name).collect();
    ferro.brew_bundle_settle(&path, &file, &changed).unwrap();
    let version = std::fs::read_to_string(world.dir.path().join(".app-version")).unwrap();
    assert_eq!(version, "1.0\n");
    assert_eq!(
        ferro.brew_bundle_dump().unwrap(),
        "brew \"app\", pin: true\nbrew \"other\"\n"
    );
    let needs = ferro.brew_bundle_needs(&file, true).unwrap();
    assert_eq!((needs.packages.len(), needs.gaps.len()), (0, 1));
}
