//! Packages of Homebrew through the engine: a made-up catalog, and its packages served
//! by a local HTTP server.

use std::path::{Path, PathBuf};

use ferro_brew::api::Catalog;
use ferro_brew::cask::CaskEntry;
use ferro_brew::plan::Mode;
use ferro_brew::{Bottle, BrewFormula, Index, Prefix};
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
        // What is not of Homebrew's own catalog is not asked for on GitHub.
        ferro.set_config("homebrew.taps", "off").unwrap();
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
    assert_eq!(ferro.brew_why("base").unwrap().chains, [["app", "base"]]);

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
fn a_package_of_another_tap_is_what_the_new_one_uses() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("deep", "2.0", &[]);
    world.publish("base", "2.0", &["deep"]);
    world.publish("app", "2.0", &["base"]);
    // The base of Homebrew takes this away with it.
    let base = world.catalog.formulas.iter_mut();
    let base = { base }.find(|f| f.name == "base").unwrap();
    base.steps = vec![serde_json::json!({
        "type": "symlink",
        "source": { "path": "/nowhere", "base": "absolute" },
        "target": { "path": "of-homebrew", "base": "var" },
        "uninstall": true,
    })];
    let mut ferro = world.ferro();
    let keg = world.root().join("Cellar/base/1.0");
    std::fs::create_dir_all(&keg).unwrap();
    let receipt = r#"{"source": {"tap": "someone/tools"}}"#;
    std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt).unwrap();

    assert_eq!(
        install(&mut ferro, &["app"], Mode::Install).unwrap(),
        ["app"]
    );
    let app = ferro.brew_installed("app").unwrap().unwrap();
    let needs = &app.receipt.as_value()["runtime_dependencies"];
    assert_eq!(needs.as_array().map(Vec::len), Some(1), "{needs}");
    assert_eq!(
        (&needs[0]["full_name"], &needs[0]["version"]),
        (&"base".into(), &"1.0".into())
    );

    let link = world.root().join("var/of-homebrew");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("/nowhere", &link).unwrap();
    let names = ["app".to_owned(), "someone/tools/base".to_owned()];
    assert_eq!(ferro.brew_uninstall(&names, false).unwrap().len(), 2);
    assert!(link.is_symlink() && !keg.exists());

    // Even at the same version, what the one of Homebrew does once in place is not for it.
    let keg = world.root().join("Cellar/deep/2.0");
    std::fs::create_dir_all(&keg).unwrap();
    std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt).unwrap();
    let error = ferro.brew_postinstall("deep").unwrap_err().to_string();
    assert!(error.contains("comes from someone/tools"), "{error}");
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
    // A newer version of one Homebrew disabled is none: said, and the rest goes on.
    drop(ferro);
    world.publish("base", "1.2", &[]);
    let last = world.catalog.formulas.last_mut().unwrap();
    last.disabled = Some(ferro_brew::api::Retired {
        date: "2020-01-01".to_owned(),
        because: "it is unmaintained".to_owned(),
        replacement: None,
    });
    let mut ferro = world.ferro();
    assert!(ferro.brew_outdated().unwrap().is_empty());
    let plan = ferro.brew_plan(&[], Mode::Upgrade).unwrap();
    assert!(plan.steps.is_empty());
    assert!(
        plan.warnings
            .iter()
            .any(|w| w.contains("base stays") && w.contains("unmaintained")),
        "{:?}",
        plan.warnings
    );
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
fn the_archive_of_an_installed_package_stays_in_the_cache() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    world.publish("other", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app", "other"], Mode::Install).unwrap();
    let cached = |ferro: &Ferro| -> Vec<Option<String>> {
        let entries = ferro.cache_entries().unwrap();
        entries.into_iter().map(|entry| entry.package).collect()
    };
    assert_eq!(cached(&ferro).len(), 2);
    assert_eq!(ferro.cleanup(false, false).unwrap().cache_files, 0);
    ferro.brew_uninstall(&["other".to_owned()], false).unwrap();
    // `ferro rollback` puts it back from there.
    assert_eq!(ferro.cleanup(false, false).unwrap().cache_files, 0);
    let mut named: Vec<String> = cached(&ferro).into_iter().flatten().collect();
    named.sort();
    assert_eq!(named, ["app 1.0", "other 1.0 (rollback)"]);

    // A portable bundle does not hold it, and says so.
    let packed = ferro.bundle_pack(&world.dir.path().join("env.tar.gz"), false);
    let packed = packed.unwrap();
    assert_eq!(
        (packed.packages, packed.left_out),
        (0, vec!["app".to_owned()])
    );

    // Only `--all` removes it.
    assert_eq!(ferro.cleanup(true, false).unwrap().cache_files, 2);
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
fn the_service_written_in_a_package_is_not_an_unexpected_file() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    world.catalog.formulas[0].service = Some(serde_json::json!({
        "service_run_args": [["$HOMEBREW_PREFIX/opt/app/bin/app"]],
    }));
    let mut ferro = world.ferro();
    // Written in the first moments of an installation: more than once, to see one.
    for mode in [Mode::Install, Mode::Reinstall, Mode::Reinstall] {
        install(&mut ferro, &["app"], mode).unwrap();
        let names = ["app".to_owned()];
        let report = ferro.brew_verify(&names, true, &mut Silent).unwrap();
        assert!(report.intact(), "{report:?}");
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
    world.publish("lang@24", "24.1", &[]);
    let registries = Paths::at(world.root()).registries();
    publish_tool(&world.server, &registries, "test", "both", "2.0.0", &[]);
    let ferro = world.ferro();
    let takes = |ferro: &Ferro, name: &str| ferro.brew_takes(name).unwrap();
    assert_eq!(takes(&ferro, "both"), None);
    assert_eq!(takes(&ferro, "homebrew/both").as_deref(), Some("both"));
    assert_eq!(takes(&ferro, "theirs").as_deref(), Some("theirs"));
    assert_eq!(takes(&ferro, "lang@24").as_deref(), Some("lang@24"));
    assert_eq!(takes(&ferro, "neither"), None);
    assert_eq!(takes(&ferro, "test/both"), None);

    // Withdrawn by a registry that was added: it has no say about Homebrew's package,
    // which is taken, and this is told.
    let request = WithdrawalRequest {
        name: "both",
        version: None,
        severity: WithdrawalSeverity::Dangerous,
        reason: "it harms",
        instead: None,
    };
    let test = registries.join("test");
    withdraw_version(&test, &request).unwrap();
    let mut ferro = {
        drop(ferro);
        world.ferro()
    };
    assert_eq!(takes(&ferro, "both").as_deref(), Some("both"));
    let told = ferro.withdrawn_elsewhere("both", "homebrew");
    assert!(
        told.len() == 1 && told[0].contains("registry `test` withdrew its own both"),
        "{told:?}"
    );
    assert!(told[0].contains("The one of `homebrew` is another package"));
    // A dependency is not looked for there: the command that installs it is given.
    publish_tool(
        &world.server,
        &registries,
        "test",
        "app",
        "1.0.0",
        &["both"],
    );
    let app = [crate::Target::parse("app").unwrap()];
    let refused = {
        drop(ferro);
        ferro = world.ferro();
        ferro.plan_install(&app, crate::InstallOptions::default())
    };
    let refused = refused.unwrap_err().to_string();
    assert!(
        refused.contains("`ferro install homebrew/both` installs the one of Homebrew"),
        "{refused}"
    );
    assert_eq!(takes(&ferro, "homebrew/both").as_deref(), Some("both"));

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
fn the_same_program_is_found_under_both_names() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("git-delta", "0.18.0", &[]);
    let mut ferro = world.ferro();
    assert_eq!(ferro.brew_takes("delta").unwrap(), None);
    assert_eq!(ferro.brew_owns("delta").unwrap(), None);
    install(&mut ferro, &["git-delta"], Mode::Install).unwrap();
    // What installs it and what removes it agree.
    let theirs = Some("git-delta".to_owned());
    assert_eq!(ferro.brew_takes("delta").unwrap(), theirs);
    assert_eq!(ferro.brew_owns("delta").unwrap(), theirs);
}

#[test]
fn the_name_of_a_line_is_ours_where_there_is_its_package() {
    if !ready() {
        return;
    }
    let (theirs, ours) = ("python@3.14", "python3.14");
    let mut world = World::new();
    world.publish(theirs, "3.14.1", &[]);
    world.publish("python@3.1", "3.1.5", &[]);
    let mut ferro = world.ferro();
    // A line that FERRO's registry has no more is Homebrew's again.
    let spec = ferro_model::PackageSpec::parse(ours).unwrap();
    if ferro.registries().find(&spec).is_ok() {
        assert_eq!(ferro.brew_takes(theirs).unwrap(), None);
    }
    let without = ferro.brew_takes("python@3.1").unwrap();
    assert_eq!(without.as_deref(), Some("python@3.1"));
    // The one of Homebrew that is here stays the one that is meant.
    install(&mut ferro, &[theirs], Mode::Install).unwrap();
    assert_eq!(ferro.brew_takes(theirs).unwrap().as_deref(), Some(theirs));
    assert_eq!(ferro.brew_owns(ours).unwrap().as_deref(), Some(theirs));
}

#[test]
fn packages_downloaded_together_all_say_what_they_received() {
    if !ready() {
        return;
    }
    #[derive(Default)]
    struct Received(std::collections::BTreeMap<String, (u64, Option<u64>)>);
    impl Progress for Received {
        fn step(&mut self, _: &str, _: Step) {}
        fn downloading(&mut self, package: &str, _: u64, _: Option<u64>) {
            panic!("{package} is not alone");
        }
        fn receiving(&mut self, package: &str, received: u64, total: Option<u64>) {
            self.0.insert(package.to_owned(), (received, total));
        }
    }
    let mut world = World::new();
    world.publish("one", "1.0", &[]);
    world.publish("two", "1.0", &[]);
    let mut ferro = world.ferro();
    let names = ["one", "two"].map(str::to_owned);
    let plan = ferro.brew_plan(&names, Mode::Install).unwrap();
    let mut progress = Received::default();
    ferro.brew_install(&plan, false, &mut progress).unwrap();
    let names: Vec<&str> = progress.0.keys().map(String::as_str).collect();
    assert_eq!(names, ["one", "two"]);
    for (received, total) in progress.0.values() {
        assert!(*received > 0 && Some(*received) == *total);
    }
}

/// A font, as Homebrew publishes one: the same on every system.
fn font(world: &mut World, version: &str, digest: bool) {
    let archive = tar_gz(&[Entry::file("fonts/Test.ttf", version)]);
    let path = format!("/fonts/{version}.tar.gz");
    let sha = digest.then(|| sha256(&archive));
    let url = world.server.serve(&path, archive);
    world.catalog.casks = vec![CaskEntry {
        token: "font-test".to_owned(),
        version: version.to_owned(),
        urls: vec![url],
        sha256: sha,
        artifacts: vec![serde_json::json!({ "font": ["fonts/Test.ttf"] })],
        ..CaskEntry::default()
    }];
    world.catalog.generated_at += 1;
}

fn cask(ferro: &mut Ferro, mode: Mode, options: &CaskOptions) -> Result<Vec<CaskDone>, Error> {
    let names: &[String] = match mode {
        Mode::Upgrade => &[],
        _ => &["font-test".to_owned()],
    };
    let plan = ferro.cask_plan(names, mode, options)?;
    ferro.cask_install(&plan, options, &mut Silent)
}

/// The applications of FERRO's own directory go to the new place with the packages, those that
/// nobody asked for too, and a move that was stopped is finished by the next one.
#[test]
fn everything_moves_to_the_place_of_homebrew() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("app", "1.0", &["lib"]);
    world.publish("lib", "1.0", &[]);
    world.publish("alone", "1.0", &[]);
    font(&mut world, "1.0", true);
    let mut ferro = world.ferro();
    let options = CaskOptions {
        places: vec![(
            "fontdir".to_owned(),
            world.dir.path().join("fonts").display().to_string(),
        )],
        ..CaskOptions::default()
    };
    install(&mut ferro, &["app", "alone"], Mode::Install).unwrap();
    cask(&mut ferro, Mode::Install, &options).unwrap();
    let asked = |ferro: &Ferro, name: &str| {
        let here = ferro.brew_installed(name).unwrap().unwrap();
        here.receipt.on_request()
    };
    let mut alone = ferro.brew_installed("alone").unwrap().unwrap();
    alone.receipt.set_on_request(false);
    alone.receipt.write(&alone.keg.path).unwrap();
    let own = Prefix::new(&world.root());
    std::fs::create_dir_all(world.root().join("var/app")).unwrap();
    std::fs::write(world.root().join("var/app/data"), "kept").unwrap();

    let there = world.dir.path().join("there");
    // What it needs is not to be had any more: nothing changed.
    let lib = world.catalog.formulas.iter().find(|f| f.name == "lib");
    let digest = lib.unwrap().bottle.clone().unwrap().sha256;
    let path = format!("/bottles/lib/blobs/sha256:{digest}");
    world.server.refuse(&path, 404);
    let _ = std::fs::remove_dir_all(world.root().join("cache"));
    if ferro.brew_move(&there, &mut Silent).is_err() {
        assert_eq!(own.names(), ["alone", "app", "lib"]);
        assert_eq!(ferro.brew_place().unwrap().prefix, own);
        assert_eq!(ferro.cask_list().unwrap().len(), 1);
    }
    let archive = tar_gz(&[
        Entry::bin(
            "lib/1.0/bin/lib",
            "#!/bin/sh\necho lib 1.0 @@HOMEBREW_PREFIX@@\n",
        ),
        Entry::file("lib/1.0/README.md", "1.0"),
    ]);
    world.server.refuse(&path, 200);
    world.server.serve(&path, archive);
    // Stopped once the place was changed: it is seen, and finished.
    let moved = ferro.brew_move(&there, &mut Silent).unwrap();
    assert_eq!(moved.casks, ["font-test"]);
    assert_eq!(moved.left, [""; 0]);
    assert!(own.names().is_empty() && !ferro_brew::caskroom::any(&own));
    let new = Prefix::new(&there);
    assert_eq!(new.names(), ["alone", "app", "lib"]);
    assert!(asked(&ferro, "app") && !asked(&ferro, "alone") && !asked(&ferro, "lib"));
    assert_eq!(ferro.cask_list().unwrap()[0].token, "font-test");
    assert!(world.root().join("var/app/data").is_file());
    ferro
        .cask_uninstall(&["font-test".to_owned()], false, false, &options)
        .unwrap();
}

#[test]
fn what_applications_run_goes_through_the_caller() {
    use ferro_brew::caskroom::{Answer, Call, Runner};
    /// Shows what it is given, and runs nothing.
    #[derive(Default, Debug)]
    struct Shown(std::sync::Mutex<Vec<(bool, String)>>);
    impl Runner for Shown {
        fn run(&self, call: &Call) -> std::io::Result<Answer> {
            let mut shown = self.0.lock().unwrap();
            shown.push((call.root, call.typed()));
            Ok(Answer {
                success: true,
                ..Answer::default()
            })
        }
    }
    let mut world = World::new();
    font(&mut world, "1.0", true);
    let removal = serde_json::json!({ "uninstall": [
        { "script": { "executable": "/usr/bin/true", "args": ["An app"], "sudo": true } },
    ] });
    world.catalog.casks[0].artifacts.push(removal);
    let place = world.dir.path().join("fonts");
    let options = CaskOptions {
        places: vec![("fontdir".to_owned(), place.display().to_string())],
        administrator: true,
        vendor_programs: true,
        ..CaskOptions::default()
    };
    let mut ferro = world.ferro();
    let shown = std::sync::Arc::new(Shown::default());
    ferro.set_runner(shown.clone());
    cask(&mut ferro, Mode::Install, &options).unwrap();
    let names = ["font-test".to_owned()];
    ferro
        .cask_uninstall(&names, false, false, &options)
        .unwrap();
    let shown = shown.0.lock().unwrap();
    let root: Vec<&String> = shown.iter().filter(|(r, _)| *r).map(|(_, c)| c).collect();
    let [command] = root.as_slice() else {
        panic!("{shown:?}");
    };
    // Whole: with what `sudo` is given for it to have.
    assert!(
        command.starts_with("sudo /usr/bin/env PATH=")
            && command.ends_with(" /usr/bin/true 'An app'"),
        "{command}"
    );
}

/// What is accepted is looked at again once nothing else can change.
#[test]
fn what_was_not_accepted_is_not_run() {
    use ferro_brew::caskroom::{Answer, Call, Runner};
    #[derive(Debug)]
    struct Nothing;
    impl Runner for Nothing {
        fn run(&self, _: &Call) -> std::io::Result<Answer> {
            Ok(Answer {
                success: true,
                ..Answer::default()
            })
        }
    }
    let mut world = World::new();
    font(&mut world, "1.0", true);
    let artifacts = &mut world.catalog.casks[0].artifacts;
    let run = |name: &str| serde_json::json!({"type": "run", "command": {"path": name}});
    artifacts.push(serde_json::json!({"postflight_steps": [{"steps": [run("/bin/come")]}]}));
    artifacts.push(serde_json::json!({"uninstall_preflight_steps": [{"steps": [run("/bin/go")]}]}));
    let mut other = world.catalog.casks[0].clone();
    other.token = "other".to_owned();
    let mut plain = other.clone();
    plain.token = "plain".to_owned();
    plain.artifacts.truncate(1);
    world.catalog.casks.extend([other, plain]);
    let place = world.dir.path().join("fonts");
    let both = CaskOptions {
        places: vec![("fontdir".to_owned(), place.display().to_string())],
        administrator: true,
        vendor_programs: true,
        ..CaskOptions::default()
    };
    let mut ferro = world.ferro();
    ferro.set_runner(std::sync::Arc::new(Nothing));
    let names = ["font-test".to_owned()];
    let plan = ferro.cask_plan(&names, Mode::Install, &both).unwrap();
    let asked = plan.steps[0].consent.clone().unwrap();
    let accepting = |commands: &[&str]| {
        let mut consent = asked.clone();
        consent.commands = commands.iter().map(|&command| command.to_owned()).collect();
        CaskOptions {
            accepted: Some(vec![("font-test".to_owned(), consent)]),
            ..both.clone()
        }
    };
    let plan = ferro
        .cask_plan(&names, Mode::Install, &accepting(&["/bin/come"]))
        .unwrap();
    let refused = |error: Error, command: &str| {
        let said = error.to_string();
        assert!(said.contains(&format!("accepted ({command})")), "{said}");
    };
    let other = accepting(&["/bin/other"]);
    let error = ferro.cask_install(&plan, &other, &mut Silent);
    refused(error.unwrap_err(), "/bin/come");
    assert!(ferro.cask_installed("font-test").unwrap().is_none());
    let done = ferro.cask_install(&plan, &accepting(&["/bin/come"]), &mut Silent);
    assert_eq!(done.unwrap()[0].runs, ["/bin/come"]);

    // Of several, none goes before the last one is looked at.
    for name in ["other", "plain"] {
        let place = world.dir.path().join(name).display().to_string();
        let elsewhere = CaskOptions {
            places: vec![("fontdir".to_owned(), place)],
            ..both.clone()
        };
        let plan = ferro.cask_plan(&[name.to_owned()], Mode::Install, &elsewhere);
        let done = ferro.cask_install(&plan.unwrap(), &elsewhere, &mut Silent);
        assert_eq!(done.unwrap().len(), 1);
    }
    let accepted = CaskOptions {
        accepted: accepting(&["/bin/go"]).accepted.map(|mut accepted| {
            accepted[0].0 = "other".to_owned();
            accepted
        }),
        ..both.clone()
    };
    for (first, options, why) in [
        ("other", &accepted, "accepted (/bin/go)"),
        ("plain", &CaskOptions::default(), "not allowed"),
    ] {
        let several = [first.to_owned(), names[0].clone()];
        let error = ferro.cask_uninstall(&several, false, false, options);
        let said = error.unwrap_err().to_string();
        assert!(said.contains(why), "{said}");
        assert!(!said.contains("already"), "{said}");
        assert!(ferro.cask_installed(first).unwrap().is_some());
    }

    // The same for the version that is taken away.
    let come = accepting(&["/bin/come"]);
    let error = ferro.cask_uninstall(&names, false, false, &come);
    refused(error.unwrap_err(), "/bin/go");
    let error = ferro.cask_plan(&names, Mode::Reinstall, &come);
    refused(error.unwrap_err(), "/bin/go");
    assert!(ferro.cask_installed("font-test").unwrap().is_some());
    let plan = ferro.cask_plan(&names, Mode::Reinstall, &both).unwrap();
    let consent = plan.steps[0].consent.clone().unwrap();
    assert_eq!(consent.runs(), ["/bin/go", "/bin/come"]);
    // With nobody to accept, it is refused with all that it runs.
    let error = ferro.cask_plan(&names, Mode::Reinstall, &CaskOptions::default());
    let Error::Homebrew(error) = error.unwrap_err() else {
        panic!()
    };
    let ferro_brew::BrewError::NeedsConsent { commands, .. } = *error else {
        panic!("{error}")
    };
    assert_eq!(commands, consent.runs());
    let done = ferro.cask_uninstall(&names, false, false, &accepting(&["/bin/go"]));
    assert_eq!(done.unwrap()[0].runs, ["/bin/go"]);
    drop(ferro);

    // Neither what comes for another one.
    let mut needs = world.catalog.casks[0].clone();
    needs.token = "needs".to_owned();
    needs.artifacts.truncate(1);
    needs.depends_on.casks = names.to_vec();
    world.catalog.casks.push(needs);
    let plan = |options: &CaskOptions| {
        let names = ["needs".to_owned()];
        world.ferro().cask_plan(&names, Mode::Install, options)
    };
    let error = plan(&CaskOptions::default()).unwrap_err().to_string();
    assert!(
        error.contains("because of font-test") && error.contains("a program of its vendor"),
        "{error}"
    );
    let plan = plan(&both).unwrap();
    let runs = plan.steps.iter().map(|step| step.consent.is_some());
    assert_eq!(runs.collect::<Vec<_>>(), [true, false]);
}

#[test]
fn a_font_comes_is_upgraded_and_goes() {
    let mut world = World::new();
    let place = world.dir.path().join("fonts");
    let options = CaskOptions {
        places: vec![("fontdir".to_owned(), place.display().to_string())],
        ..CaskOptions::default()
    };
    let read = || std::fs::read_to_string(place.join("Test.ttf"));
    font(&mut world, "1.0", true);
    let mut ferro = world.ferro();
    assert!(ferro.cask_has("font-test").unwrap());
    assert_eq!(
        ferro.brew_takes("font-test").unwrap().as_deref(),
        Some("font-test")
    );
    let done = cask(&mut ferro, Mode::Install, &options).unwrap();
    assert_eq!(
        (done[0].name.as_str(), done[0].version.as_str()),
        ("font-test", "1.0")
    );
    assert_eq!(read().unwrap(), "1.0");
    assert!(ferro.brew_adopted().unwrap());
    // What it was downloaded from is remembered: Homebrew's record does not say.
    let digest = |ferro: &Ferro| {
        let sbom = ferro.sbom(&[], crate::SbomFormat::Spdx, Some(0)).unwrap();
        let sbom: serde_json::Value = serde_json::from_str(&sbom.text).unwrap();
        let fonts = sbom["packages"].as_array().unwrap().iter();
        let mut fonts = fonts.filter(|p| p["name"] == "font-test");
        fonts.next().map(|font| font["checksums"][0].clone())
    };
    assert_eq!(
        digest(&ferro).unwrap()["checksumValue"],
        world.catalog.casks[0].sha256.clone().unwrap()
    );
    let again = ferro.cask_plan(&["font-test".to_owned()], Mode::Install, &options);
    assert_eq!(again.unwrap().already.len(), 1);

    // What an application needs is no leaf.
    let leaves = |ferro: &Ferro| -> Vec<String> {
        let all = ferro.brew_leaves().unwrap().into_iter();
        all.map(|p| p.keg.name).collect()
    };
    let keg = world.root().join("Cellar/base/1.0");
    std::fs::create_dir_all(&keg).unwrap();
    std::fs::write(keg.join("INSTALL_RECEIPT.json"), "{}").unwrap();
    assert_eq!(leaves(&ferro), ["base"]);
    let receipt = world
        .root()
        .join("Caskroom/font-test/.metadata/INSTALL_RECEIPT.json");
    let written = std::fs::read(&receipt).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&written).unwrap();
    json["runtime_dependencies"] = serde_json::json!({"formula": [{"full_name": "base"}]});
    std::fs::write(&receipt, json.to_string()).unwrap();
    assert!(leaves(&ferro).is_empty());
    std::fs::write(&receipt, written).unwrap();
    // From another source: named, as FERRO cannot tell whether it is outdated.
    assert!(ferro.brew_not_compared().unwrap().is_empty());
    std::fs::write(
        keg.join("INSTALL_RECEIPT.json"),
        r#"{"source": {"tap": "someone/tools"}}"#,
    )
    .unwrap();
    let others = ferro.brew_not_compared().unwrap();
    assert_eq!(others.len(), 1);
    assert_eq!(others[0].full_name(), "someone/tools/base");
    std::fs::remove_dir_all(keg.parent().unwrap()).unwrap();

    drop(ferro);

    // The place chosen for it is kept, without saying it again.
    font(&mut world, "1.1", true);
    let mut ferro = world.ferro();
    let outdated = ferro.cask_outdated(false).unwrap();
    assert_eq!(outdated.len(), 1);
    assert_eq!(
        (
            outdated[0].installed.as_str(),
            outdated[0].available.as_str()
        ),
        ("1.0", "1.1")
    );
    // To install it again is to upgrade it, as for a package.
    let names = ["font-test".to_owned()];
    let plan = ferro.cask_plan(&names, Mode::Install, &CaskOptions::default());
    assert_eq!(plan.unwrap().steps.len(), 1);
    let done = cask(&mut ferro, Mode::Upgrade, &CaskOptions::default()).unwrap();
    assert_eq!(done[0].replaces.as_deref(), Some("1.0"));
    assert_eq!(read().unwrap(), "1.1");

    let names = ["font-test".to_owned()];
    // A Homebrew that is stopped has not written its receipt yet.
    let halfway = |ferro: &Ferro| ferro.doctor().into_iter().find(|c| c.name == "halfway");
    let stopped = || {
        std::fs::remove_file(&receipt).unwrap();
        std::fs::write(place.join("Test.ttf"), "half").unwrap();
    };
    for mode in [Mode::Install, Mode::Upgrade, Mode::Reinstall] {
        assert!(halfway(&ferro).is_none());
        stopped();
        let check = halfway(&ferro).unwrap();
        assert_eq!(check.fix.unwrap(), "`ferro brew reinstall font-test`");
        let plan = ferro.cask_plan(&names, mode, &CaskOptions::default());
        let plan = plan.unwrap();
        assert!(plan.already.is_empty() && plan.warnings[0].contains("left halfway"));
        ferro
            .cask_install(&plan, &CaskOptions::default(), &mut Silent)
            .unwrap();
        assert_eq!(read().unwrap(), "1.1");
        assert!(receipt.is_file());
    }
    stopped();
    ferro
        .cask_uninstall(&names, false, false, &CaskOptions::default())
        .unwrap();
    assert!(read().is_err());
    assert!(ferro.cask_list().unwrap().is_empty());
}

/// With the programs of macOS themselves.
#[test]
#[cfg(target_os = "macos")]
fn an_application_comes_updates_itself_and_goes() {
    let mut world = World::new();
    let place = world.dir.path().join("Applications");
    let options = CaskOptions {
        places: vec![("appdir".to_owned(), place.display().to_string())],
        ..CaskOptions::default()
    };
    let publish = |world: &mut World, version: &str| {
        font(world, version, false);
        let info = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
             <key>CFBundleIdentifier</key><string>dev.ferro.test</string>\
             <key>CFBundleShortVersionString</key><string>{version}</string>\
             </dict></plist>"
        );
        let archive = tar_gz(&[
            Entry::file("Test.app/Contents/Info.plist", &info),
            Entry::bin("Test.app/Contents/MacOS/test", "#!/bin/sh\n"),
        ]);
        let url = world
            .server
            .serve(&format!("/app/{version}.tar.gz"), archive);
        let cask = &mut world.catalog.casks[0];
        cask.urls = vec![url];
        cask.auto_updates = true;
        cask.artifacts = vec![serde_json::json!({ "app": ["Test.app"] })];
    };
    publish(&mut world, "1.0");
    let mut ferro = world.ferro();
    cask(&mut ferro, Mode::Install, &options).unwrap();
    let info = place.join("Test.app/Contents/Info.plist");
    assert!(std::fs::read_to_string(&info).unwrap().contains(">1.0<"));
    drop(ferro);

    publish(&mut world, "1.1");
    let mut ferro = world.ferro();
    // It did not update itself: it is late as the others are.
    assert_eq!(ferro.cask_outdated(false).unwrap().len(), 1);
    assert_eq!(ferro.cask_outdated(true).unwrap().len(), 1);
    let kept = std::fs::read_to_string(&info).unwrap();
    // As its own updater writes it: in the binary form.
    std::fs::write(&info, kept.replace(">1.0<", ">1.2<")).unwrap();
    let converted = std::process::Command::new("/usr/bin/plutil")
        .args(["-convert", "binary1"])
        .arg(&info)
        .status();
    assert!(converted.unwrap().success());
    assert!(ferro.cask_outdated(true).unwrap().is_empty());
    assert!(ferro.cask_outdated(false).unwrap().is_empty());
    let info = ferro.cask_info("font-test").unwrap();
    assert_eq!(info.moved_to.as_deref(), Some("1.2"));
    let names = ["font-test".to_owned()];
    let plan = ferro.cask_plan(&names, Mode::Upgrade, &options).unwrap();
    assert!(plan.steps.is_empty());
    assert_eq!(plan.already, [("font-test".to_owned(), "1.2".to_owned())]);

    ferro
        .cask_uninstall(&names, false, false, &options)
        .unwrap();
    assert!(!place.join("Test.app").exists());
    assert!(ferro.cask_list().unwrap().is_empty());
}

/// Signed and checked by macOS itself.
#[test]
#[cfg(target_os = "macos")]
fn what_the_user_allowed_an_application_stays_with_its_author() {
    let mut world = World::new();
    let place = world.dir.path().join("Applications");
    let options = CaskOptions {
        places: vec![("appdir".to_owned(), place.display().to_string())],
        ..CaskOptions::default()
    };
    let run = |program: &str, args: &[&str]| {
        let output = std::process::Command::new(program).args(args).output();
        let output = output.unwrap();
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{program} {args:?}: {said}");
        String::from_utf8(output.stdout).unwrap()
    };
    // The author is the identifier: the tests have no certificate.
    let publish = |world: &mut World, version: &str, author: &str| {
        font(world, version, false);
        let made = world.dir.path().join(format!("made-{version}"));
        let contents = made.join("Test.app/Contents");
        std::fs::create_dir_all(contents.join("MacOS")).unwrap();
        std::fs::copy("/usr/bin/true", contents.join("MacOS/test")).unwrap();
        let info = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
             <key>CFBundleIdentifier</key><string>{author}</string>\
             <key>CFBundleExecutable</key><string>test</string>\
             <key>CFBundlePackageType</key><string>APPL</string>\
             <key>CFBundleShortVersionString</key><string>{version}</string>\
             </dict></plist>"
        );
        std::fs::write(contents.join("Info.plist"), info).unwrap();
        let application = made.join("Test.app").display().to_string();
        let requirement = format!("-r=designated => identifier \"{author}\"");
        let sign = ["--force", "--sign", "-", &requirement, &application];
        run("/usr/bin/codesign", &sign);
        let archive = made.join("test.tar.gz").display().to_string();
        let directory = made.display().to_string();
        run(
            "/usr/bin/tar",
            &["-czf", &archive, "-C", &directory, "Test.app"],
        );
        let path = format!("/app/{version}.tar.gz");
        let url = world.server.serve(&path, std::fs::read(archive).unwrap());
        let cask = &mut world.catalog.casks[0];
        cask.urls = vec![url];
        cask.artifacts = vec![serde_json::json!({ "app": ["Test.app"] })];
    };
    let application = place.join("Test.app").display().to_string();
    let mark = || {
        let read = ["-p", "com.apple.quarantine", &application];
        run("/usr/bin/xattr", &read)
    };
    publish(&mut world, "1.0", "dev.ferro.one");
    cask(&mut world.ferro(), Mode::Install, &options).unwrap();
    assert!(mark().starts_with("0181;"), "{}", mark());

    // Its user agreed to open it.
    let agreed = mark().trim().replacen("0181;", "01c1;", 1);
    let write = ["-w", "com.apple.quarantine", &agreed, &application];
    run("/usr/bin/xattr", &write);
    // And gave it a colour in the Finder.
    let colour = format!("{:0<64}", "0000000000000000000C");
    let write = ["-wx", "com.apple.FinderInfo", &colour, &application];
    run("/usr/bin/xattr", &write);
    publish(&mut world, "1.1", "dev.ferro.one");
    let done = cask(&mut world.ferro(), Mode::Upgrade, &options).unwrap();
    assert_eq!(done[0].notes, Vec::<String>::new());
    assert!(mark().starts_with("01c1;"), "{}", mark());
    run("/usr/bin/codesign", &["--verify", &application]);

    publish(&mut world, "1.2", "dev.ferro.two");
    let done = cask(&mut world.ferro(), Mode::Upgrade, &options).unwrap();
    assert!(
        done[0].notes[0].contains("signature"),
        "{:?}",
        done[0].notes
    );
    assert!(mark().starts_with("0181;"), "{}", mark());
}

#[test]
fn what_a_vendor_sends_is_checked() {
    let mut world = World::new();
    font(&mut world, "1.0", true);
    world.server.serve("/fonts/1.0.tar.gz", "something else");
    let place = world.dir.path().join("fonts");
    let options = CaskOptions {
        places: vec![("fontdir".to_owned(), place.display().to_string())],
        ..CaskOptions::default()
    };
    let mut ferro = world.ferro();
    let refused = cask(&mut ferro, Mode::Install, &options).unwrap_err();
    assert!(refused.to_string().contains("SHA-256"), "{refused}");
    assert!(ferro.cask_list().unwrap().is_empty() && !place.exists());

    drop(ferro);

    // Without a digest it is said, and refused where signatures are required.
    font(&mut world, "2.0", false);
    let mut ferro = world.ferro();
    let names = ["font-test".to_owned()];
    let plan = ferro.cask_plan(&names, Mode::Install, &options).unwrap();
    assert!(
        plan.warnings[0].contains("no digest"),
        "{:?}",
        plan.warnings
    );
    ferro
        .set_config("security.require_signatures", "true")
        .unwrap();
    let refused = ferro.cask_plan(&names, Mode::Install, &options);
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("require_signatures")
    );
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
    let version_file = world.dir.path().join(".app-version");
    let text = format!(
        "brew \"app\", pin: true, version_file: \"{}\"\nbrew \"other\"\nbrew \"a/b/c\"\n",
        version_file.display()
    );
    std::fs::write(&path, text).unwrap();
    let file = ferro.brewfile(&path).unwrap();
    let needs = ferro.brew_bundle_needs(&file, |_| true).unwrap();
    assert_eq!(needs.packages, ["app", "other"]);
    assert_eq!(needs.gaps.iter().filter(|g| !g.possible).count(), 1);
    let plan = ferro.brew_bundle_plan(&file, &needs).unwrap();
    let done = ferro.brew_install(&plan, false, &mut Silent).unwrap();
    let changed: Vec<String> = done.into_iter().map(|d| d.name).collect();
    ferro.brew_bundle_settle(&file, &changed).unwrap();
    let version = std::fs::read_to_string(version_file).unwrap();
    assert_eq!(version, "1.0\n");
    assert_eq!(
        ferro.brew_bundle_dump(&EVERYTHING).unwrap(),
        "brew \"app\", pin: true\nbrew \"other\"\n"
    );
    let needs = ferro.brew_bundle_needs(&file, |_| true).unwrap();
    assert_eq!((needs.packages.len(), needs.gaps.len()), (0, 1));

    // What Homebrew installed from another source is there, and says what it is itself.
    let keg = world.root().join("Cellar/c/2");
    std::fs::create_dir_all(keg.join(".brew")).unwrap();
    let receipt = r#"{"source": {"tap": "a/b"}, "installed_on_request": true}"#;
    std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt).unwrap();
    let definition = "class C < Formula\n  desc \"A \\\"tool\\\"\"\nend\n";
    std::fs::write(keg.join(".brew/c.rb"), definition).unwrap();
    std::fs::create_dir_all(world.root().join("opt")).unwrap();
    std::os::unix::fs::symlink(&keg, world.root().join("opt/c")).unwrap();
    let node = world.root().join("lib/node_modules/@x/y");
    std::fs::create_dir_all(&node).unwrap();
    std::fs::write(node.join("package.json"), "{}").unwrap();
    let text = "brew \"a/b/c\"\nbrew \"z/b/c\"\nnpm \"@x/y\"\nnpm \"other\"\n";
    std::fs::write(&path, text).unwrap();
    let file = ferro.brewfile(&path).unwrap();
    let needs = ferro.brew_bundle_needs(&file, |_| true).unwrap();
    let lines: Vec<usize> = needs.gaps.iter().map(|gap| gap.line).collect();
    assert_eq!(lines, [2, 4]);
    let described = crate::BundleDump {
        describe: true,
        ..EVERYTHING
    };
    let text = ferro.brew_bundle_dump(&described).unwrap();
    assert!(text.contains("# A \"tool\"\nbrew \"a/b/c\"\n"), "{text}");
}

/// All that a Brewfile can have, and nothing said of it.
const EVERYTHING: crate::BundleDump = crate::BundleDump {
    taps: true,
    formulas: true,
    casks: true,
    services: true,
    describe: false,
};

mod among;
mod asbrew;
mod back;
mod backagain;
mod bundled;
mod lastintel;
mod stopping;
mod taken;

/// What another one needs is brought up to date for it, and stays what its user asked for: they
/// would lose it when nothing needs it any more.
#[test]
fn what_was_asked_for_stays_so_when_another_one_needs_it() {
    if !ready() {
        return;
    }
    let mut world = World::new();
    world.publish("base", "1.0", &[]);
    install(&mut world.ferro(), &["base"], Mode::Install).unwrap();
    world.publish("base", "2.0", &[]);
    world.publish("lib", "1.0", &["base"]);
    font(&mut world, "1.0", true);
    let needs = serde_json::json!({ "formulas": ["lib"] });
    world.catalog.casks[0].depends_on = serde_json::from_value(needs).unwrap();
    let mut ferro = world.ferro();
    let options = CaskOptions {
        needed: true,
        places: vec![(
            "fontdir".to_owned(),
            world.dir.path().join("fonts").display().to_string(),
        )],
        ..CaskOptions::default()
    };
    cask(&mut ferro, Mode::Install, &options).unwrap();
    let asked = |ferro: &Ferro, name: &str| {
        let here = ferro.brew_installed(name).unwrap().unwrap();
        (here.keg.version, here.receipt.on_request())
    };
    assert_eq!(asked(&ferro, "base"), ("2.0".to_owned(), true));
    assert_eq!(asked(&ferro, "lib"), ("1.0".to_owned(), false));
    // The application itself came for another one.
    assert!(!ferro.cask_list().unwrap()[0].on_request);

    drop(ferro);

    // The same of a package that is said to be needed.
    world.publish("base", "3.0", &[]);
    world.publish("lib", "2.0", &["base"]);
    world.publish("new", "1.0", &[]);
    let mut ferro = world.ferro();
    let names = ["base", "lib", "new"].map(str::to_owned);
    let plan = ferro.brew_plan_as_needed(&names).unwrap();
    ferro.brew_install(&plan, false, &mut Silent).unwrap();
    assert_eq!(asked(&ferro, "base"), ("3.0".to_owned(), true));
    assert_eq!(asked(&ferro, "lib"), ("2.0".to_owned(), false));
    assert_eq!(asked(&ferro, "new"), ("1.0".to_owned(), false));
    assert!(ferro.brew_plan_as_needed(&[]).unwrap().steps.is_empty());
}

#[test]
fn the_language_of_an_application_is_the_one_that_was_chosen() {
    use ferro_brew::cask::LanguageVariation;
    // What it has by default is neither French nor German.
    let speaking = |world: &mut World, version: &str| {
        font(world, version, true);
        let spoken = ["fr", "de"].map(|language| {
            let text = format!("{language} {version}");
            let archive = tar_gz(&[Entry::file("fonts/Test.ttf", &text)]);
            let path = format!("/fonts/{language}-{version}.tar.gz");
            let sha256 = sha256(&archive);
            let url = world.server.serve(&path, archive);
            let overrides = serde_json::json!({ "url_args": [url], "sha256": sha256 });
            LanguageVariation {
                languages: vec![language.to_owned()],
                overrides: overrides.as_object().unwrap().clone(),
                ..LanguageVariation::default()
            }
        });
        world.catalog.casks[0].languages = spoken.to_vec();
    };
    let mut world = World::new();
    speaking(&mut world, "1.0");
    let fonts = TempDir::new("core-fonts-spoken");
    let read = || std::fs::read_to_string(fonts.path().join("Test.ttf")).unwrap();
    let options = |language: Option<&str>| {
        let place = ("fontdir".to_owned(), fonts.path().display().to_string());
        let language = language.map(|language| ("languages".to_owned(), language.to_owned()));
        CaskOptions {
            places: std::iter::once(place).chain(language).collect(),
            ..CaskOptions::default()
        }
    };
    let mut ferro = world.ferro();
    // The first that it has.
    cask(&mut ferro, Mode::Install, &options(Some("it,de,fr"))).unwrap();
    assert_eq!(read(), "de 1.0");
    drop(ferro);
    // Kept without saying it again, as the directory.
    speaking(&mut world, "1.1");
    let mut ferro = world.ferro();
    cask(&mut ferro, Mode::Upgrade, &CaskOptions::default()).unwrap();
    assert_eq!(read(), "de 1.1");
    let info = ferro.cask_info("font-test").unwrap();
    assert!(info.cask.urls[0].contains("de-1.1"), "{:?}", info.cask.urls);
    // Until another one is.
    cask(&mut ferro, Mode::Reinstall, &options(Some("fr"))).unwrap();
    assert_eq!(read(), "fr 1.1");
    cask(&mut ferro, Mode::Reinstall, &CaskOptions::default()).unwrap();
    assert_eq!(read(), "fr 1.1");
}

/// What an administrator, or the user, told Homebrew holds for who takes its place.
#[test]
fn what_homebrew_was_told_is_followed() {
    use ferro_brew::settings::{Settings, Sources};
    if !ready() {
        return;
    }
    fn told(ferro: &mut Ferro, said: &[(&str, &str)]) {
        let nowhere = Path::new("/nowhere");
        let environment = said.iter();
        let environment = environment
            .map(|(name, value)| (format!("HOMEBREW_{name}"), (*value).to_owned()))
            .collect();
        ferro.brew_told = Settings::read(&Sources {
            system: nowhere,
            prefix: nowhere,
            home: nowhere,
            config: None,
            environment,
        })
        .into();
    }
    let mut world = World::new();
    world.publish("lib", "1.0", &[]);
    world.publish("app", "1.0", &["lib"]);
    let at = world.catalog.formulas.iter().position(|f| f.name == "lib");
    world.catalog.formulas[at.unwrap()].license = Some("GPL-3.0-or-later".to_owned());
    font(&mut world, "1.0", true);
    let mut ferro = world.ferro();
    let refused = |ferro: &mut Ferro, said: &[(&str, &str)]| {
        told(ferro, said);
        let error = install(ferro, &["app"], Mode::Install).unwrap_err();
        error.to_string()
    };
    let owner = ("FORBIDDEN_OWNER", "the team");
    let why = refused(&mut ferro, &[("FORBIDDEN_FORMULAE", "x lib"), owner]);
    assert!(
        why.contains("lib") && why.contains("forbidden by the team"),
        "{why}"
    );
    let why = refused(&mut ferro, &[("FORBIDDEN_LICENSES", "GPL-3.0-or-later")]);
    assert!(why.contains("licence"), "{why}");
    refused(&mut ferro, &[("FORBIDDEN_TAPS", "homebrew/core")]);

    let place = world.dir.path().join("fonts");
    let options = CaskOptions {
        places: vec![("fontdir".to_owned(), place.display().to_string())],
        ..CaskOptions::default()
    };
    for said in [
        ("FORBIDDEN_CASKS", "font-test"),
        ("FORBID_CASKS", "1"),
        ("FORBIDDEN_CASK_ARTIFACTS", "font"),
    ] {
        told(&mut ferro, &[said]);
        let error = cask(&mut ferro, Mode::Install, &options).unwrap_err();
        assert!(error.to_string().contains("forbidden"), "{error}");
    }
    // A mirror that does not have a package leaves it to the one that does.
    told(&mut ferro, &[("ARTIFACT_DOMAIN", "http://127.0.0.1:9")]);
    cask(&mut ferro, Mode::Install, &options).unwrap();
    install(&mut ferro, &["app"], Mode::Install).unwrap();

    // What is not to be cleaned up stays, with what it needs.
    ferro.brew_uninstall(&["app".to_owned()], false).unwrap();
    let orphans = |ferro: &Ferro| ferro.brew_orphans().unwrap().len();
    assert_eq!(orphans(&ferro), 1);
    told(&mut ferro, &[("NO_CLEANUP_FORMULAE", "other,lib")]);
    assert_eq!(orphans(&ferro), 0);
    let error = ferro
        .brew_cleanup_of(&["lib".to_owned()], true)
        .unwrap_err();
    assert!(error.to_string().contains("NO_CLEANUP_FORMULAE"), "{error}");

    // An old catalog is renewed, unless only `update` is to do it.
    let store = ferro.brew_store(&ferro.brew_tag().unwrap());
    let etag = store.index_file().with_extension("etag");
    let etag = std::fs::File::options().write(true).open(etag).unwrap();
    let old = std::time::Duration::from_secs(30 * 24 * 3600);
    etag.set_modified(std::time::SystemTime::now() - old)
        .unwrap();
    assert!(!ferro.brew_is_fresh(&store));
    told(&mut ferro, &[("NO_AUTO_UPDATE", "1")]);
    assert!(ferro.brew_is_fresh(&store));
}

/// `HOMEBREW_NO_SUDO`: nothing that takes the administrator is begun, even accepted.
#[test]
fn the_administrator_is_not_asked_when_homebrew_was_told_not_to() {
    let mut world = World::new();
    font(&mut world, "1.0", true);
    let run = serde_json::json!({"type": "run", "command": {"path": "/bin/x"}, "sudo": true});
    let steps = serde_json::json!({"postflight_steps": [{"steps": [run]}]});
    world.catalog.casks[0].artifacts.push(steps);
    let place = world.dir.path().join("fonts");
    let options = CaskOptions {
        places: vec![("fontdir".to_owned(), place.display().to_string())],
        administrator: true,
        vendor_programs: true,
        no_sudo: true,
        ..CaskOptions::default()
    };
    let mut ferro = world.ferro();
    let refused = cask(&mut ferro, Mode::Install, &options).unwrap_err();
    assert!(
        refused.to_string().contains("HOMEBREW_NO_SUDO"),
        "{refused}"
    );
    assert!(!place.exists());
}
