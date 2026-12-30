use std::path::Path;

use ferro_installer::InstallError;
use ferro_model::{Arch, Os, Platform, TransactionStatus};
use ferro_testkit::{TempDir, TestServer, publish_tool};

use super::*;

/// The definitions of services are in the real home of the user: a test that writes one is
/// alone, and one that counts what is left over waits for it.
static SERVICES: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn no_service_written() -> std::sync::RwLockReadGuard<'static, ()> {
    SERVICES
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A FERRO home with a local registry served by a test server.
struct World {
    dir: TempDir,
    server: TestServer,
}

impl World {
    fn new() -> World {
        World {
            dir: TempDir::new("core"),
            server: TestServer::start(),
        }
    }

    /// The policy of the machine is that of the test, whatever this one has.
    fn paths(&self) -> Paths {
        let machine = self.dir.path().join("etc/ferro/policy.toml");
        Paths::at(self.dir.path().join("ferro")).with_machine_policy(machine)
    }

    fn publish(&self, name: &str, version: &str, dependencies: &[&str]) -> PathBuf {
        publish_tool(
            &self.server,
            &self.paths().registries(),
            "test",
            name,
            version,
            dependencies,
        )
    }

    /// Opened after publishing: registries are read when FERRO starts.
    fn ferro(&self) -> Ferro {
        Ferro::open(self.paths()).unwrap()
    }
}

/// Builds are isolated unless told otherwise: on a machine that cannot isolate
/// them, the tests that build accept builds without isolation, as a user would.
fn accept_builds_here(ferro: &mut Ferro) {
    if ferro_build::Isolation::detect().is_err() {
        // Refused first, with the way out.
        assert!(matches!(
            ferro.build_isolation(),
            Err(Error::NoIsolation { .. })
        ));
        ferro.set_config("build.sandbox", "auto").unwrap();
    }
}

fn targets(names: &[&str]) -> Vec<Target> {
    names.iter().map(|n| Target::parse(n).unwrap()).collect()
}

fn names(plan: &Plan) -> Vec<(&str, bool)> {
    plan.steps
        .iter()
        .map(|s| (s.formula.package.name.as_str(), s.explicit))
        .collect()
}

fn install(
    ferro: &mut Ferro,
    what: &[&str],
    options: InstallOptions,
) -> Result<Vec<InstalledPackage>, Error> {
    let plan = ferro.plan_install(&targets(what), options)?;
    ferro.install(&plan, &mut Silent)
}

#[test]
fn dependencies_are_planned_first_each_once() {
    let world = World::new();
    world.publish("app", "1.0.0", &["library", "runtime"]);
    world.publish("library", "1.0.0", &["base"]);
    world.publish("runtime", "1.0.0", &["base"]);
    world.publish("base", "1.0.0", &[]);
    let ferro = world.ferro();
    let plan = ferro
        .plan_install(&targets(&["app", "runtime"]), InstallOptions::default())
        .unwrap();
    assert_eq!(
        names(&plan),
        [
            ("base", false),
            ("library", false),
            ("runtime", true),
            ("app", true)
        ]
    );
    assert!(plan.already_installed.is_empty() && plan.missing_dependencies.is_empty());
    // Planning changes nothing.
    assert!(ferro.list().unwrap().is_empty());
    assert_eq!(world.server.hits("/base-1.0.0.tar.gz"), 0);
}

#[test]
fn installs_a_package_with_its_dependencies_and_removes_them() {
    let world = World::new();
    world.publish("app", "1.0.0", &["library"]);
    world.publish("library", "1.0.0", &[]);
    let mut ferro = world.ferro();
    let installed = install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    assert_eq!(installed.len(), 2);
    let list = ferro.list().unwrap();
    assert_eq!(
        list.iter()
            .map(|p| (p.name.as_str(), p.explicit))
            .collect::<Vec<_>>(),
        [("app", true), ("library", false)]
    );
    assert_eq!(list[0].registry, "test");
    assert_eq!(list[0].dependencies, ["library"]);

    // Asking again is not an error: it is already there.
    let plan = ferro
        .plan_install(&targets(&["app"]), InstallOptions::default())
        .unwrap();
    assert!(plan.steps.is_empty());
    assert_eq!(
        plan.already_installed,
        [("app".to_owned(), "1.0.0".to_owned())]
    );
    // With --force, the package asked for is installed again, not its dependencies.
    let force = InstallOptions {
        force: true,
        ..InstallOptions::default()
    };
    let plan = ferro.plan_install(&targets(&["app"]), force).unwrap();
    assert_eq!(names(&plan), [("app", true)]);
    assert_eq!(plan.steps[0].replaces.as_deref(), Some("1.0.0"));

    assert!(matches!(
        ferro.uninstall("library", false),
        Err(Error::Install(ferro_installer::InstallError::Needed { .. }))
    ));
    ferro.uninstall("app", false).unwrap();
    ferro.uninstall("library", false).unwrap();
    assert!(ferro.list().unwrap().is_empty());

    let history = ferro.history(10).unwrap();
    let actions: Vec<_> = history
        .iter()
        .map(|r| (r.action.as_str(), r.package.as_str()))
        .collect();
    assert_eq!(
        actions,
        [
            ("uninstall", "library"),
            ("uninstall", "app"),
            ("install", "app"),
            ("install", "library")
        ]
    );
}

#[test]
fn what_cannot_be_installed_is_refused_before_anything_changes() {
    let world = World::new();
    world.publish("a", "1.0.0", &["b"]);
    world.publish("b", "1.0.0", &["c"]);
    world.publish("c", "1.0.0", &["a"]);
    world.publish("orphan", "1.0.0", &["nowhere"]);
    world.publish("fine", "1.0.0", &[]);
    let ferro = world.ferro();
    let plan = |what: &[&str]| ferro.plan_install(&targets(what), InstallOptions::default());

    let error = plan(&["a"]).unwrap_err();
    assert_eq!(
        error.to_string(),
        "these packages depend on each other in a circle: a → b → c → a"
    );
    let error = plan(&["orphan"]).unwrap_err();
    assert!(matches!(error, Error::MissingDependency { .. }), "{error}");
    let error = plan(&["fine", "fin"]).unwrap_err().to_string();
    assert!(
        error.contains("no package named `fin`") && error.contains("fine"),
        "{error}"
    );
    assert!(matches!(Target::parse("Bad Name"), Err(Error::Name(_))));
    assert_eq!(world.server.hits("/fine-1.0.0.tar.gz"), 0);
}

#[test]
fn without_dependencies_what_is_missing_is_reported() {
    let world = World::new();
    world.publish("app", "1.0.0", &["library", "base"]);
    world.publish("library", "1.0.0", &[]);
    world.publish("base", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["base"], InstallOptions::default()).unwrap();
    let options = InstallOptions {
        no_dependencies: true,
        ..InstallOptions::default()
    };
    let plan = ferro.plan_install(&targets(&["app"]), options).unwrap();
    assert_eq!(names(&plan), [("app", true)]);
    assert_eq!(plan.missing_dependencies, ["library"]);
}

#[test]
fn a_formula_file_installs_like_a_registry_package() {
    let world = World::new();
    let file = world.publish("tool", "1.0.0", &[]);
    // Moved out of the registry: only the file knows it now.
    let alone = world.dir.path().join("tool.toml");
    std::fs::rename(&file, &alone).unwrap();
    let mut ferro = world.ferro();
    assert!(ferro.info(&Target::parse("tool").unwrap()).is_err());
    let target = Target::parse(alone.to_str().unwrap()).unwrap();
    let info = ferro.info(&target).unwrap();
    assert_eq!(info.registry, "file");
    assert!(info.binary.is_some() && info.installed.is_none());

    let plan = ferro
        .plan_install(std::slice::from_ref(&target), InstallOptions::default())
        .unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    let info = ferro.info(&target).unwrap();
    assert_eq!(info.installed.unwrap().registry, "file");

    std::fs::write(&alone, "schema = 1").unwrap();
    assert!(matches!(ferro.info(&target), Err(Error::Formula(_))));
}

/// The names of some official packages, that have a binary for this machine and need no
/// other: any of them can be withdrawn one day.
fn official(count: usize, here: Platform) -> Vec<String> {
    let set = ferro_registry::RegistrySet::official();
    let alone = set
        .formulas()
        .filter(|(_, f)| f.dependencies.packages.is_empty() && f.binary_for(here).is_some());
    let names = alone.map(|(_, formula)| formula.package.name.clone());
    names.take(count).collect()
}

#[test]
fn the_official_registry_is_known_out_of_the_box() {
    let world = World::new();
    let ferro = world.ferro();
    let names = official(4, ferro.platform());
    let info = ferro.info(&Target::parse(&names[0]).unwrap()).unwrap();
    assert_eq!(info.registry, "official");
    assert_eq!(info.platform, ferro.platform());
    assert!(info.binary.unwrap().url.starts_with("https://"));
    // Planned without touching the network.
    let plan = ferro
        .plan_install(
            &targets(&names.iter().map(String::as_str).collect::<Vec<_>>()),
            InstallOptions::default(),
        )
        .unwrap();
    assert_eq!(plan.steps.len(), 4);
}

#[test]
fn only_one_ferro_changes_an_installation_at_a_time() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut first = world.ferro();
    let mut second = world.ferro();
    install(&mut first, &["tool"], InstallOptions::default()).unwrap();
    // The first one still holds the lock.
    assert!(matches!(second.uninstall("tool", false), Err(Error::Busy)));
    assert_eq!(
        second.list().unwrap().len(),
        1,
        "reading is always possible"
    );
    // A program that was just started still has the file, for an instant.
    let copy = first.lock.as_ref().unwrap().0.try_clone().unwrap();
    drop(first);
    second.uninstall("tool", false).unwrap();
    drop(copy);
}

#[test]
fn settings_are_changed_and_persist() {
    let world = World::new();
    let mut ferro = world.ferro();
    assert_eq!(ferro.config().get("download.retries").unwrap(), "3");
    ferro.set_config("download.retries", "7").unwrap();
    assert!(matches!(
        ferro.set_config("download.retries", "many"),
        Err(Error::Config(_))
    ));
    assert_eq!(world.ferro().config().get("download.retries").unwrap(), "7");
    ferro.reset_config().unwrap();
    assert_eq!(world.ferro().config(), &Config::default());

    // A configuration FERRO cannot read stops it with the reason.
    std::fs::write(world.paths().config_file(), "[download]\nretries = -1\n").unwrap();
    let error = Ferro::open(world.paths()).unwrap_err().to_string();
    assert!(error.contains("config.toml"), "{error}");
}

#[test]
fn the_doctor_finds_what_is_broken() {
    let _services = no_service_written();
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    let status = |ferro: &Ferro, name: &str| {
        let check = ferro.doctor().into_iter().find(|c| c.name == name).unwrap();
        (check.status, check.detail)
    };
    // A new installation is healthy; its bin/ is just not on the PATH yet.
    for check in ferro.doctor() {
        // Builds are isolated only where the system offers it.
        let unisolated =
            check.name == "build isolation" && ferro_build::Isolation::detect().is_err();
        let expected = if check.name == "PATH" || unisolated {
            Status::Warning
        } else {
            Status::Ok
        };
        assert_eq!(check.status, expected, "{}: {}", check.name, check.detail);
    }
    assert!(status(&ferro, "PATH").1.contains("export PATH="));

    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    assert_eq!(status(&ferro, "packages").0, Status::Ok);
    assert!(status(&ferro, "cache").1.starts_with("1 artifact"));

    // A command that no longer leads to the package.
    let link = ferro.paths().bin().join("tool");
    std::fs::remove_file(&link).unwrap();
    let (state, detail) = status(&ferro, "packages");
    assert_eq!(state, Status::Failure);
    assert!(
        detail.contains("the command `tool` is broken") && detail.contains("--force"),
        "{detail}"
    );

    // Files that disappeared.
    std::fs::remove_dir_all(ferro.paths().package_dir("tool", "1.0.0")).unwrap();
    assert!(
        status(&ferro, "packages")
            .1
            .contains("its files are missing")
    );

    // Reinstalling repairs it.
    let force = InstallOptions {
        force: true,
        ..InstallOptions::default()
    };
    install(&mut ferro, &["tool"], force).unwrap();
    assert_eq!(status(&ferro, "packages").0, Status::Ok);

    // Leftovers of an interrupted run, and a formula that cannot be read.
    std::fs::create_dir(ferro.paths().tmp().join("txn-99")).unwrap();
    assert_eq!(status(&ferro, "transactions").0, Status::Warning);
    std::fs::write(
        world
            .paths()
            .registries()
            .join("test/formulas/tool/broken.toml"),
        "nonsense",
    )
    .unwrap();
    let (state, detail) = status(&world.ferro(), "registries");
    assert_eq!(state, Status::Warning);
    assert!(detail.contains("broken.toml"), "{detail}");
}

#[test]
fn search_finds_packages_and_tells_which_are_installed() {
    let world = World::new();
    world.publish("grepper", "1.0.0", &[]);
    world.publish("mygrep", "1.0.0", &[]);
    let pager = world.publish("pager", "1.0.0", &[]);
    let text = std::fs::read_to_string(&pager).unwrap();
    let text = text.replace("The pager tool", "For diff and grep output");
    std::fs::write(&pager, text).unwrap();
    let mut ferro = world.ferro();
    install(&mut ferro, &["grepper"], InstallOptions::default()).unwrap();
    let mut results = ferro.search("grep", None).unwrap();
    results.retain(|r| r.found.registry == "test");
    let found: Vec<(&str, Option<&str>)> = results
        .iter()
        .map(|r| {
            (
                r.found.formula.package.name.as_str(),
                r.installed.as_deref(),
            )
        })
        .collect();
    // Names first, then descriptions.
    assert_eq!(
        found,
        [
            ("grepper", Some("1.0.0")),
            ("mygrep", None),
            ("pager", None)
        ]
    );
    assert!(ferro.search("zzz", None).unwrap().is_empty());
}

#[test]
fn a_version_is_told_as_it_was_published() {
    let world = World::new();
    world.publish("tool", "1.0", &[]);
    let mut ferro = world.ferro();
    let install = |ferro: &Ferro| {
        ferro
            .plan_install(&targets(&["tool"]), InstallOptions::default())
            .unwrap()
    };
    let plan = install(&ferro);
    ferro.install(&plan, &mut Silent).unwrap();
    // Not `1.0.0`, which is what it is compared as.
    let there = ("tool".to_owned(), "1.0".to_owned());
    assert_eq!(install(&ferro).already_installed, [there]);
    world.publish("tool", "1.1", &[]);
    let ferro = world.ferro();
    let plan = ferro.plan_upgrade(&[]).unwrap();
    assert_eq!(plan.steps[0].replaces.as_deref(), Some("1.0"));
}

#[test]
fn upgrades_replace_older_versions_and_respect_pins() {
    let world = World::new();
    world.publish("app", "1.0.0", &[]);
    world.publish("library", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app", "library"], InstallOptions::default()).unwrap();
    assert!(ferro.outdated().unwrap().is_empty());

    // New versions are published; app 2 needs a package it did not need before.
    drop(ferro);
    world.publish("app", "2.0.0", &["extra"]);
    world.publish("library", "1.1.0", &[]);
    world.publish("extra", "1.0.0", &[]);
    let mut ferro = world.ferro();
    let outdated = ferro.outdated().unwrap();
    let summary: Vec<(&str, &str, &str, bool)> = outdated
        .iter()
        .map(|o| {
            (
                o.name.as_str(),
                o.installed.as_str(),
                o.available.as_str(),
                o.major,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("app", "1.0.0", "2.0.0", true),
            ("library", "1.0.0", "1.1.0", false)
        ]
    );

    // A pinned package is held, and cannot be replaced by another version.
    assert_eq!(
        ferro.pin("library").unwrap(),
        ("library".to_owned(), "1.0.0".to_owned())
    );
    assert!(matches!(
        ferro.pin("library@2"),
        Err(Error::PinMismatch { .. })
    ));
    assert!(matches!(
        ferro.pin("absent"),
        Err(Error::Install(InstallError::NotInstalled { .. }))
    ));
    assert_eq!(
        ferro.outdated().unwrap()[1].pinned.as_deref(),
        Some("1.0.0")
    );
    let force = InstallOptions {
        force: true,
        ..InstallOptions::default()
    };
    // Installing it again keeps the pinned version; another version is refused.
    let again = ferro.plan_install(&targets(&["library"]), force).unwrap();
    assert_eq!(again.steps[0].formula.package.version, "1.0.0");
    let error = ferro
        .plan_install(&targets(&["library@1.1"]), force)
        .unwrap_err();
    assert!(matches!(error, Error::Conflict { .. }), "{error}");
    assert!(error.to_string().contains("pinned at 1.0.0"), "{error}");

    let plan = ferro.plan_upgrade(&[]).unwrap();
    assert_eq!(names(&plan), [("extra", false), ("app", true)]);
    assert_eq!(plan.steps[1].replaces.as_deref(), Some("1.0.0"));
    assert_eq!(plan.held, [("library".to_owned(), "1.0.0".to_owned())]);
    ferro.install(&plan, &mut Silent).unwrap();
    let versions: Vec<(String, String)> = ferro
        .list()
        .unwrap()
        .into_iter()
        .map(|p| (p.name, p.version))
        .collect();
    assert_eq!(
        versions,
        [
            ("app".to_owned(), "2.0.0".to_owned()),
            ("extra".to_owned(), "1.0.0".to_owned()),
            ("library".to_owned(), "1.0.0".to_owned()),
        ]
    );
    assert!(!ferro.paths().package_dir("app", "1.0.0").exists());

    // Released, it is upgraded; asking for a package that is up to date is fine.
    assert!(ferro.unpin("library").unwrap());
    assert!(!ferro.unpin("library").unwrap());
    let plan = ferro
        .plan_upgrade(&["library".to_owned(), "app".to_owned()])
        .unwrap();
    assert_eq!(names(&plan), [("library", true)]);
    assert_eq!(plan.up_to_date, ["app"]);
    ferro.install(&plan, &mut Silent).unwrap();
    assert!(ferro.outdated().unwrap().is_empty());
    assert!(matches!(
        ferro.plan_upgrade(&["absent".to_owned()]),
        Err(Error::Install(InstallError::NotInstalled { .. }))
    ));
}

#[test]
fn a_pin_goes_with_its_package() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    ferro.pin("tool@1").unwrap();
    assert_eq!(ferro.pins().unwrap().len(), 1);
    ferro.uninstall("tool", false).unwrap();
    assert!(ferro.pins().unwrap().is_empty());
}

#[test]
fn autoremove_takes_the_dependencies_nothing_needs() {
    let world = World::new();
    world.publish("app", "1.0.0", &["library"]);
    world.publish("library", "1.0.0", &["base"]);
    world.publish("base", "1.0.0", &[]);
    world.publish("kept", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app", "kept"], InstallOptions::default()).unwrap();
    assert_eq!(ferro.plan_autoremove().unwrap(), Autoremove::default());

    ferro.uninstall("app", false).unwrap();
    let plan: Vec<String> = ferro
        .plan_autoremove()
        .unwrap()
        .removed
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(plan, ["library", "base"]);
    assert_eq!(ferro.list().unwrap().len(), 3, "planning changes nothing");
    let removed: Vec<String> = ferro
        .autoremove()
        .unwrap()
        .removed
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(removed, ["library", "base"]);
    let left: Vec<String> = ferro.list().unwrap().into_iter().map(|p| p.name).collect();
    assert_eq!(left, ["kept"], "a package asked for stays");
}

fn beside(ferro: &mut Ferro, spec: &str) {
    let plan = ferro.plan_side_by_side(spec).unwrap();
    ferro.install_side_by_side(&plan, &mut Silent).unwrap();
}

/// What cannot be removed is said by all, with the reason, and the others go.
#[test]
fn a_dependency_that_stays_does_not_stop_the_others() {
    let world = World::new();
    world.publish("base", "1.0.0", &[]);
    world.publish("held", "1.0.0", &[]);
    world.publish("library", "1.0.0", &[]);
    world.publish("library", "2.0.0", &["base"]);
    world.publish("middle", "1.0.0", &["library"]);
    world.publish("zed", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["held", "middle", "zed"]);
    let mut ferro = world.ferro();
    ferro.set_config("homebrew.enabled", "false").unwrap();
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    beside(&mut ferro, "library@1.0.0");
    ferro.pin("held").unwrap();
    ferro.uninstall("app", false).unwrap();

    let names =
        |all: &[InstalledPackage]| -> Vec<String> { all.iter().map(|p| p.name.clone()).collect() };
    let plan = ferro.plan_autoremove().unwrap();
    assert_eq!(names(&plan.removed), ["middle", "zed"]);
    let stays: Vec<_> = plan.left.iter().map(|p| (&*p.name, p.failed)).collect();
    assert_eq!(stays, [("held", false), ("library", false)]);
    assert!(plan.left[0].reason.contains("ferro unpin held"));
    assert!(
        plan.left[1]
            .reason
            .contains("ferro uninstall library@<version>")
    );
    // The graph, `clean` and `why` say the same.
    let summary = ferro.graph(&[]).unwrap().summary();
    assert_eq!(summary.unneeded, ["middle", "zed"]);
    assert_eq!(summary.stays, ["held", "library"]);
    let clean = ferro.plan_clean(false).unwrap();
    assert_eq!(clean.left, plan.left);
    let label = "dependencies nothing needs any more (middle, zed)";
    assert!(clean.items.iter().any(|item| item.label == label));
    let why = ferro.why("library").unwrap();
    assert_eq!(
        (why.unneeded, why.stays.as_ref()),
        (false, Some(&plan.left[1].reason))
    );
    assert_eq!(why.chains, [["middle", "library"]]);
    // Nobody asked for `middle`.
    assert!(why.roots.is_empty() && ferro.why("middle").unwrap().unneeded);
    assert!(!ferro.why("base").unwrap().unneeded);

    let done = ferro.clean(&clean).unwrap();
    assert_eq!(done.left, plan.left);
    assert_eq!(names(&ferro.list().unwrap()), ["base", "held", "library"]);
    // Again: nothing to do, and no error.
    assert!(ferro.autoremove().unwrap().removed.is_empty());
    ferro.remove_kept("library", "1.0.0").unwrap();
    assert_eq!(
        names(&ferro.autoremove().unwrap().removed),
        ["library", "base"]
    );
}

#[test]
fn a_dependency_that_cannot_be_removed_does_not_stop_the_others() {
    let world = World::new();
    world.publish("base", "1.0.0", &[]);
    world.publish("library", "1.0.0", &["base"]);
    world.publish("zed", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["library", "zed"]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    ferro.uninstall("app", false).unwrap();
    let refuse = "CREATE TRIGGER no BEFORE DELETE ON installed WHEN OLD.name = 'library'
                  BEGIN SELECT RAISE(ABORT, 'not this one'); END";
    let database = rusqlite::Connection::open(world.paths().db_file()).unwrap();
    database.execute_batch(refuse).unwrap();

    let plan = ferro.plan_clean(false).unwrap();
    let done = ferro.clean(&plan).unwrap();
    let left: Vec<_> = done.left.iter().map(|p| (&*p.name, p.failed)).collect();
    // What it needs stays with it.
    assert_eq!(left, [("library", true), ("base", true)]);
    assert!(
        done.left[0].reason.contains("not this one"),
        "{:?}",
        done.left
    );
    assert!(done.left[1].reason.contains("library"), "{:?}", done.left);
    assert!(ferro.installed("zed").unwrap().is_none());
    assert!(ferro.installed("base").unwrap().is_some());
    database.execute_batch("DROP TRIGGER no").unwrap();
    assert_eq!(ferro.autoremove().unwrap().removed.len(), 2);
}

/// Removed, it would be missing to a version that can be used.
#[test]
fn what_a_version_kept_beside_needs_is_needed() {
    let world = World::new();
    world.publish("base", "1.0.0", &[]);
    world.publish("tool", "1.0.0", &["base"]);
    world.publish("tool", "2.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool@1"], InstallOptions::default()).unwrap();
    let plan = ferro.plan_upgrade(&[]).unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    let unneeded = ferro.plan_autoremove().unwrap().removed;
    assert_eq!(unneeded.len(), 1);
    beside(&mut ferro, "tool@1.0.0");
    assert_eq!(ferro.plan_autoremove().unwrap(), Autoremove::default());
}

/// Only looking changes nothing; the first command that changes something puts back in
/// order what an interruption left.
#[test]
fn the_next_command_puts_back_in_order_what_was_interrupted() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let link = ferro.paths().bin().join("tool");
    let interrupt = |ferro: &Ferro| {
        ferro.db.begin("install", "tool", "2.0.0").unwrap();
        std::fs::remove_file(&link).unwrap();
    };

    interrupt(&ferro);
    drop(ferro);
    let mut ferro = world.ferro();
    assert_eq!(ferro.cleanup(false, true).unwrap().interrupted, 1);
    assert!(std::fs::symlink_metadata(&link).is_err());
    drop(ferro);
    let mut ferro = world.ferro();
    assert_eq!(ferro.cleanup(false, false).unwrap().interrupted, 1);
    assert!(link.exists());
    assert_eq!(ferro.cleanup(false, false).unwrap().interrupted, 0);
    let last = ferro.history(1).unwrap().remove(0);
    assert_eq!(last.status, TransactionStatus::Failed);

    interrupt(&ferro);
    drop(ferro);
    let mut ferro = world.ferro();
    ferro.pin("tool").unwrap();
    assert!(link.exists());
}

/// What cannot be put right keeps neither the other packages nor `cleanup` from working,
/// and nothing of it is removed: it may be the only copy.
#[test]
fn what_cannot_be_put_right_yet_is_kept_and_the_rest_goes_on() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let own = ferro.paths().packages().join("tool");
    let id = ferro.db.begin("install", "tool", "2.0.0").unwrap();
    let aside = ferro.paths().tmp().join(format!("txn-{id}-previous/0"));
    std::fs::create_dir_all(aside.parent().unwrap()).unwrap();
    std::fs::rename(own.join("1.0.0"), &aside).unwrap();
    std::fs::remove_dir(&own).unwrap();
    std::fs::write(&own, "in the way").unwrap();
    drop(ferro);

    let mut ferro = world.ferro();
    install(&mut ferro, &["other"], InstallOptions::default()).unwrap();
    let report = ferro.cleanup(true, false).unwrap();
    // Not said to be closed, which it is not.
    assert_eq!((report.interrupted, report.waiting), (0, 1));
    assert!(aside.join("bin/tool").exists());
    drop(ferro);
    std::fs::remove_file(&own).unwrap();
    let mut ferro = world.ferro();
    let report = ferro.cleanup(true, false).unwrap();
    assert_eq!((report.interrupted, report.waiting), (1, 0));
    assert!(own.join("1.0.0/bin/tool").exists() && !aside.exists());

    // What was kept for the user is said until they have looked at it.
    let warned = |ferro: &Ferro| ferro.doctor().iter().any(|check| check.name == "recovered");
    assert!(!warned(&ferro));
    std::fs::create_dir_all(ferro.paths().recovered().join("tool-1")).unwrap();
    assert!(warned(&ferro));
}

/// On a full disk, nothing can be written in the database: what was interrupted cannot be
/// closed in the history, and yet what makes room can be done.
#[test]
fn cleanup_makes_room_on_a_full_disk() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    ferro.db.begin("install", "tool", "2.0.0").unwrap();
    let link = ferro.paths().bin().join("tool");
    std::fs::remove_file(&link).unwrap();
    let (paths, full) = (ferro.paths().clone(), "database or disk is full");
    drop(ferro);
    let database = rusqlite::Connection::open(paths.db_file()).unwrap();
    for (name, change) in [("a", "UPDATE"), ("b", "INSERT"), ("c", "DELETE")] {
        let sql = format!(
            "CREATE TRIGGER {name} BEFORE {change} ON transactions \
             BEGIN SELECT RAISE(ABORT, '{full}'); END"
        );
        database.execute_batch(&sql).unwrap();
    }
    for deep in [false, true] {
        let leftover = paths.tmp().join("txn-41-replaced/file");
        std::fs::create_dir_all(leftover.parent().unwrap()).unwrap();
        std::fs::write(&leftover, "12345").unwrap();
        std::fs::write(paths.downloads().join("abc.part"), "123").unwrap();
        let mut ferro = world.ferro();
        if deep {
            let plan = ferro.plan_clean(true).unwrap();
            assert!(ferro.clean(&plan).unwrap().freed >= 8);
        } else {
            let report = ferro.cleanup(true, false).unwrap();
            assert_eq!((report.interrupted, report.waiting), (0, 1));
            assert!(report.bytes >= 8);
        }
        assert!(!leftover.exists() && link.exists());
    }
    database
        .execute_batch("DROP TRIGGER a; DROP TRIGGER b; DROP TRIGGER c")
        .unwrap();
    let report = world.ferro().cleanup(false, false).unwrap();
    assert_eq!((report.interrupted, report.waiting), (1, 0));
}

/// One thing that cannot be removed is said, and does not keep the rest.
#[test]
fn cleanup_goes_on_after_what_it_cannot_remove() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    let mut ferro = world.ferro();
    let paths = ferro.paths().clone();
    std::fs::write(paths.tmp().join("leftover"), "12345").unwrap();
    let partial = paths.downloads().join("abc.part");
    std::fs::write(&partial, "123").unwrap();
    let rights = |mode| {
        std::fs::set_permissions(paths.tmp(), std::fs::Permissions::from_mode(mode)).unwrap();
    };
    rights(0o500);
    // Whoever has every right (root) cannot be refused.
    let refused = std::fs::write(paths.tmp().join("probe"), "").is_err();
    let done = ferro.cleanup(false, false);
    rights(0o700);
    assert!(!partial.exists());
    if refused {
        let error = done.unwrap_err().to_string();
        assert!(error.contains("leftover"), "{error}");
        assert_eq!(ferro.cleanup(false, false).unwrap().leftovers, 1);
    }
}

#[test]
fn cleanup_removes_leftovers_and_unused_artifacts() {
    let _services = no_service_written();
    let world = World::new();
    world.publish("used", "1.0.0", &[]);
    world.publish("gone", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["used", "gone"], InstallOptions::default()).unwrap();
    ferro.uninstall("gone", false).unwrap();
    let paths = ferro.paths().clone();
    std::fs::create_dir_all(paths.tmp().join("txn-41")).unwrap();
    std::fs::write(paths.tmp().join("txn-41/file"), "12345").unwrap();
    std::fs::write(paths.downloads().join("abc.part"), "123").unwrap();
    // An artifact nothing needs any more (`gone` is still kept for a rollback).
    let stray = world.dir.path().join("stray");
    std::fs::write(&stray, "stray artifact").unwrap();
    let digest =
        ferro_security::Sha256Hex::parse(&ferro_testkit::sha256(b"stray artifact")).unwrap();
    ArtifactCache::new(paths.cache())
        .store(&stray, &digest)
        .unwrap();
    let entries = ferro.cache_entries().unwrap();
    assert_eq!(entries.len(), 3);
    let labels: Vec<_> = entries
        .iter()
        .filter_map(|e| e.package.as_deref())
        .collect();
    assert_eq!(labels.len(), 2, "{labels:?}");
    assert!(labels.contains(&"gone 1.0.0 (rollback)"), "{labels:?}");

    let preview = ferro.cleanup(false, true).unwrap();
    assert_eq!(
        (
            preview.leftovers,
            preview.partial_downloads,
            preview.cache_files
        ),
        (1, 1, 1)
    );
    assert!(preview.bytes >= 8);
    assert!(
        paths.tmp().join("txn-41").exists(),
        "a dry run changes nothing"
    );

    let done = ferro.cleanup(false, false).unwrap();
    assert_eq!(done, preview);
    assert!(std::fs::read_dir(paths.tmp()).unwrap().next().is_none());
    assert!(
        std::fs::read_dir(paths.downloads())
            .unwrap()
            .next()
            .is_none()
    );
    assert_eq!(
        ferro.cache_usage().files,
        2,
        "the artifacts of an installed package and of a rollback stay"
    );
    assert_eq!(ferro.cleanup(true, false).unwrap().cache_files, 2);
    assert_eq!(ferro.cache_usage().files, 0);
    assert_eq!(ferro.cleanup(false, false).unwrap(), Cleanup::default());
    assert!(
        ferro
            .doctor()
            .iter()
            .all(|c| c.name == "PATH" || c.name == "build isolation" || c.status == Status::Ok)
    );
}

// ----- Registries (`ferro tap`, `ferro update`) ------------------------------------------

/// The formula of a made-up tool whose archive is served by `world`.
fn served_formula(world: &World, name: &str, version: &str) -> String {
    let archive = ferro_testkit::tool_archive(name, version);
    let url = world
        .server
        .serve(&format!("/{name}-{version}.tar.gz"), archive.clone());
    ferro_testkit::tool_formula(name, version, &url, &ferro_testkit::sha256(&archive), &[])
}

fn package_names(ferro: &Ferro, registry: &str) -> Vec<String> {
    let mut names: Vec<String> = ferro
        .registries()
        .formulas()
        .filter(|(r, _)| *r == registry)
        .map(|(_, f)| format!("{} {}", f.package.name, f.package.version))
        .collect();
    names.sort();
    names
}

#[test]
fn a_local_directory_becomes_a_registry_and_stays_the_users() {
    let world = World::new();
    let mine = world.dir.path().join("my-formulas");
    publish_tool(
        &world.server,
        world.dir.path(),
        "my-formulas",
        "tool",
        "1.0.0",
        &[],
    );
    let mut ferro = world.ferro();
    let info = ferro.tap_add("mine", mine.to_str().unwrap(), None).unwrap();
    assert_eq!(
        (info.tap.kind, info.formulas),
        (ferro_model::TapKind::Local, 1)
    );
    install(&mut ferro, &["mine/tool"], InstallOptions::default()).unwrap();
    assert_eq!(ferro.list().unwrap()[0].registry, "mine");
    assert_eq!(ferro.tap_info("mine").unwrap().installed, ["tool"]);

    // A new formula in the directory is seen at the next update.
    publish_tool(
        &world.server,
        world.dir.path(),
        "my-formulas",
        "tool",
        "2.0.0",
        &[],
    );
    let report = ferro.update(None).unwrap();
    assert_eq!(report[0].formulas, Some(2));
    assert_eq!(ferro.outdated().unwrap()[0].available, "2.0.0");

    assert!(matches!(
        ferro.tap_remove("mine", false),
        Err(Error::TapInUse { .. })
    ));
    ferro.tap_remove("mine", true).unwrap();
    assert!(
        mine.join("formulas/tool").is_dir(),
        "the user's directory stays"
    );
    assert_eq!(ferro.list().unwrap().len(), 1, "installed packages stay");
    assert!(
        ferro.outdated().unwrap().is_empty(),
        "and are no longer compared"
    );
    assert!(package_names(&ferro, "mine").is_empty());
}

/// The name is the same, not the package: another registry's is no newer version of it,
/// whether its own registry stopped offering it or is gone.
#[test]
fn an_installed_package_never_moves_to_another_registry_by_itself() {
    let world = World::new();
    let publish = |registry: &str, name: &str, version: &str| {
        let root = world.dir.path();
        publish_tool(&world.server, root, registry, name, version, &[]);
    };
    publish("mine", "tool", "1.0.0");
    publish("mine", "rest", "1.0.0");
    publish("other", "tool", "2.0.0");
    let mut ferro = world.ferro();
    for name in ["mine", "other"] {
        let directory = world.dir.path().join(name);
        ferro
            .tap_add(name, directory.to_str().unwrap(), None)
            .unwrap();
    }
    install(&mut ferro, &["mine/tool"], InstallOptions::default()).unwrap();
    let stays = |ferro: &mut Ferro| {
        assert!(ferro.plan_upgrade(&[]).unwrap().steps.is_empty());
        assert!(ferro.outdated().unwrap().is_empty());
        let force = InstallOptions {
            force: true,
            ..InstallOptions::default()
        };
        let error = install(ferro, &["tool"], force).unwrap_err().to_string();
        assert!(
            error.contains("`ferro install --force other/tool`"),
            "{error}"
        );
        let _ = install(ferro, &["tool"], InstallOptions::default());
        let installed = ferro.list().unwrap().remove(0);
        assert_eq!(
            (installed.registry, installed.version),
            ("mine".into(), "1.0.0".into())
        );
    };
    std::fs::remove_dir_all(world.dir.path().join("mine/formulas/tool")).unwrap();
    ferro.update(None).unwrap();
    stays(&mut ferro);
    ferro.tap_remove("mine", true).unwrap();
    stays(&mut ferro);
    // Asked for by its whole name, it takes its place.
    let force = InstallOptions {
        force: true,
        ..InstallOptions::default()
    };
    install(&mut ferro, &["other/tool"], force).unwrap();
    assert_eq!(ferro.list().unwrap()[0].version, "2.0.0");
}

#[test]
fn an_archive_registry_is_downloaded_and_refreshed() {
    let world = World::new();
    let archive = |formulas: &[(&str, String)]| {
        let entries: Vec<ferro_testkit::Entry> = formulas
            .iter()
            .map(|(path, text)| {
                ferro_testkit::Entry::file(&format!("registry-main/formulas/{path}"), text)
            })
            .collect();
        ferro_testkit::tar_gz(&entries)
    };
    let v1 = served_formula(&world, "tool", "1.0.0");
    let url = world.server.serve(
        "/registry.tar.gz",
        archive(&[("tool/tool-1.0.0.toml", v1.clone())]),
    );
    let mut ferro = world.ferro();
    let info = ferro.tap_add("community", &url, None).unwrap();
    assert_eq!(
        (info.tap.kind, info.formulas),
        (ferro_model::TapKind::Archive, 1)
    );
    assert!(
        ferro
            .paths()
            .registries()
            .join("community/formulas/tool")
            .is_dir()
    );
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();

    let v2 = served_formula(&world, "tool", "2.0.0");
    world.server.serve(
        "/registry.tar.gz",
        archive(&[("tool/tool-1.0.0.toml", v1), ("tool/tool-2.0.0.toml", v2)]),
    );
    let report = ferro.update(Some("community")).unwrap();
    assert_eq!(
        (report[0].formulas, report[0].error.as_deref()),
        (Some(2), None)
    );
    assert_eq!(
        package_names(&ferro, "community"),
        ["tool 1.0.0", "tool 2.0.0"]
    );

    // A registry that cannot be fetched keeps what it had.
    world.server.serve("/registry.tar.gz", "not an archive");
    let report = ferro.update(None).unwrap();
    assert!(
        report[0].error.as_ref().unwrap().contains("damaged"),
        "{report:?}"
    );
    assert_eq!(package_names(&ferro, "community").len(), 2);
    assert!(
        std::fs::read_dir(ferro.paths().tmp())
            .unwrap()
            .next()
            .is_none()
    );
}

#[test]
fn a_git_registry_is_cloned_and_refreshed() {
    let world = World::new();
    let git = |dir: &Path, args: &[&str]| {
        let output = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=FERRO",
                "-c",
                "user.email=ferro@example.org",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    // A working copy, and the bare repository served over plain HTTP ("dumb" protocol).
    let work = world.dir.path().join("work");
    std::fs::create_dir_all(work.join("formulas/tool")).unwrap();
    std::fs::write(
        work.join("formulas/tool/tool-1.0.0.toml"),
        served_formula(&world, "tool", "1.0.0"),
    )
    .unwrap();
    git(&work, &["init", "--quiet"]);
    git(&work, &["add", "."]);
    git(&work, &["commit", "--quiet", "-m", "tool 1.0.0"]);
    let bare = world.dir.path().join("registry.git");
    git(
        world.dir.path(),
        &[
            "clone",
            "--quiet",
            "--bare",
            work.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    git(&bare, &["update-server-info"]);
    let url = world.server.serve_tree("/registry.git", &bare);

    let mut ferro = world.ferro();
    let info = ferro.tap_add("community", &url, None).unwrap();
    assert_eq!(
        (info.tap.kind, info.formulas),
        (ferro_model::TapKind::Git, 1)
    );
    assert!(!ferro.paths().registries().join("community/.git").exists());

    std::fs::write(
        work.join("formulas/tool/tool-2.0.0.toml"),
        served_formula(&world, "tool", "2.0.0"),
    )
    .unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "--quiet", "-m", "tool 2.0.0"]);
    git(
        &work,
        &["push", "--quiet", bare.to_str().unwrap(), "HEAD:main"],
    );
    git(&bare, &["update-server-info"]);
    world.server.serve_tree("/registry.git", &bare);
    assert_eq!(ferro.update(None).unwrap()[0].formulas, Some(2));

    // Its files are lost: what is proposed brings them back.
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    std::fs::remove_dir_all(ferro.paths().registries().join("community")).unwrap();
    drop(ferro);
    let mut ferro = world.ferro();
    let lost = ferro.unfollowed().unwrap().remove(0).to_string();
    assert!(lost.contains("(`ferro update community`)"), "{lost}");
    ferro.update(Some("community")).unwrap();
    assert!(ferro.unfollowed().unwrap().is_empty());

    let error = ferro
        .tap_add("missing", &world.server.url("/nowhere.git"), None)
        .unwrap_err();
    assert!(matches!(error, Error::Git { .. }), "{error}");
}

#[test]
fn wrong_registries_are_refused() {
    let world = World::new();
    let mut ferro = world.ferro();
    let empty = world.dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let empty = empty.to_str().unwrap();
    assert!(matches!(
        ferro.tap_add("official", empty, None),
        Err(Error::TapReserved(_))
    ));
    assert!(matches!(
        ferro.tap_add("file", empty, None),
        Err(Error::TapReserved(_))
    ));
    // A policy calls Homebrew's packages so.
    assert!(matches!(
        ferro.tap_add("homebrew", empty, None),
        Err(Error::TapReserved(_))
    ));
    assert!(matches!(
        ferro.tap_add("Bad Name", empty, None),
        Err(Error::Name(_))
    ));
    assert!(matches!(
        ferro.tap_add("x", empty, None),
        Err(Error::NotARegistry { .. })
    ));
    assert!(matches!(
        ferro.tap_add("x", "/no/such/dir", None),
        Err(Error::TapSource(_))
    ));
    assert!(matches!(
        ferro.tap_add("x", "http://example.org/r.git", None),
        Err(Error::TapSource(_))
    ));
    assert!(matches!(
        ferro.tap_remove("official", false),
        Err(Error::OfficialTap)
    ));
    assert!(matches!(
        ferro.tap_remove("nope", false),
        Err(Error::UnknownTap(_))
    ));
    assert!(matches!(
        ferro.update(Some("nope")),
        Err(Error::UnknownTap(_))
    ));

    drop(ferro);
    world.publish("tool", "1.0.0", &[]);
    let registry = world.paths().registries().join("test");
    let mut ferro = world.ferro();
    // `test` exists as a plain directory under registries/: the name is taken.
    assert!(matches!(
        ferro.tap_add("test", registry.to_str().unwrap(), None),
        Err(Error::TapNotAdded { .. })
    ));
    let taps: Vec<String> = ferro
        .taps()
        .unwrap()
        .into_iter()
        .map(|t| t.tap.name)
        .collect();
    assert_eq!(taps, ["official"]);
    assert!(ferro.update(None).unwrap().is_empty());
}

// ----- Rollback --------------------------------------------------------------------------

fn version_of(ferro: &Ferro, name: &str) -> Option<String> {
    ferro.installed(name).unwrap().map(|p| p.version)
}

#[test]
fn rolling_back_walks_back_through_the_history() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    drop(ferro);
    world.publish("tool", "2.0.0", &[]);
    let mut ferro = world.ferro();
    let plan = ferro.plan_upgrade(&[]).unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    assert_eq!(version_of(&ferro, "tool").as_deref(), Some("2.0.0"));

    // Undo the upgrade: 1.0.0 comes back, from the cache.
    let rollback = ferro.plan_rollback(None).unwrap();
    assert_eq!(rollback.target.version, "2.0.0");
    assert!(
        matches!(&rollback.action, RollbackAction::Restore { replaces: Some(v), .. } if v == "2.0.0")
    );
    let restored = ferro.rollback(&rollback, &mut Silent).unwrap().unwrap();
    assert_eq!(restored.version, "1.0.0");
    assert!(restored.explicit);
    assert_eq!(
        world.server.hits("/tool-1.0.0.tar.gz"),
        1,
        "the artifact came from the cache"
    );
    assert!(!ferro.paths().package_dir("tool", "2.0.0").exists());

    // The history tells who undid what.
    let history = ferro.history(10).unwrap();
    let upgrade = history.iter().find(|r| r.version == "2.0.0").unwrap();
    let undo = history
        .iter()
        .find(|r| r.reverts == Some(upgrade.id))
        .unwrap();
    assert_eq!(upgrade.reverted_by, Some(undo.id));
    assert_eq!(upgrade.previous_version.as_deref(), Some("1.0.0"));
    assert!(matches!(
        ferro.plan_rollback(Some(upgrade.id)),
        Err(Error::AlreadyRolledBack { .. })
    ));
    // A rollback can be undone by naming it: 2.0.0 would come back.
    let redo = ferro.plan_rollback(Some(undo.id)).unwrap();
    assert!(
        matches!(&redo.action, RollbackAction::Restore { formula, replaces: Some(v), .. }
            if v == "1.0.0" && formula.package.version == "2.0.0"),
        "{redo:?}"
    );

    // Again: the rollback itself is skipped, the first installation is undone.
    let rollback = ferro.plan_rollback(None).unwrap();
    assert_eq!(
        (
            rollback.target.action.as_str(),
            rollback.target.version.as_str()
        ),
        ("install", "1.0.0")
    );
    assert!(matches!(rollback.action, RollbackAction::Remove { .. }));
    assert_eq!(ferro.rollback(&rollback, &mut Silent).unwrap(), None);
    assert!(ferro.list().unwrap().is_empty());
    assert!(matches!(
        ferro.plan_rollback(None),
        Err(Error::NothingToRollBack)
    ));
    // The rollback that is now out of step is refused, with the reason.
    assert!(matches!(
        ferro.plan_rollback(Some(undo.id)),
        Err(Error::ChangedSince { .. })
    ));
}

#[test]
fn a_removed_package_comes_back_even_without_its_cache() {
    let world = World::new();
    world.publish("app", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    ferro.uninstall("app", false).unwrap();
    ferro.cleanup(true, false).unwrap();
    let rollback = ferro.plan_rollback(None).unwrap();
    assert_eq!(rollback.target.action, "uninstall");
    let restored = ferro.rollback(&rollback, &mut Silent).unwrap().unwrap();
    assert_eq!(
        (restored.version.as_str(), restored.registry.as_str()),
        ("1.0.0", "test")
    );
    assert_eq!(
        world.server.hits("/app-1.0.0.tar.gz"),
        2,
        "downloaded again, and verified"
    );
    let link = ferro.paths().bin().join("app");
    assert!(ferro_platform::is_executable(&link));
}

#[test]
fn what_cannot_be_undone_is_refused() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    assert!(matches!(
        ferro.plan_rollback(None),
        Err(Error::NothingToRollBack)
    ));
    assert!(matches!(
        ferro.plan_rollback(Some(42)),
        Err(Error::UnknownTransaction(42))
    ));
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let first = ferro.history(1).unwrap()[0].id;

    // A failed operation changed nothing.
    let failed = ferro.db.begin("install", "x", "1.0.0").unwrap();
    ferro
        .db
        .finish(failed, TransactionStatus::Failed, Some("boom"))
        .unwrap();
    assert!(matches!(
        ferro.plan_rollback(Some(failed)),
        Err(Error::NotCommitted { .. })
    ));
    // An operation recorded by an older FERRO kept nothing.
    let old = ferro.db.begin("install", "y", "1.0.0").unwrap();
    ferro
        .db
        .finish(old, TransactionStatus::Committed, None)
        .unwrap();
    assert!(matches!(
        ferro.plan_rollback(Some(old)),
        Err(Error::NoSnapshot { .. })
    ));

    // A removal of a package whose formula was not kept (installed by 0.3 or older).
    let mut legacy = ferro.installed("tool").unwrap().unwrap();
    legacy.name = "legacy".to_owned();
    legacy.bins = vec!["legacy".to_owned()];
    legacy.formula = None;
    ferro.db.record_installed(&legacy).unwrap();
    ferro.uninstall("legacy", true).unwrap();
    let error = ferro.plan_rollback(None).unwrap_err();
    assert!(matches!(error, Error::NoFormula { .. }), "{error}");
    assert!(
        error.to_string().contains("ferro install legacy"),
        "{error}"
    );

    // The package changed since: the later operation has to be undone first.
    drop(ferro);
    world.publish("tool", "2.0.0", &[]);
    let mut ferro = world.ferro();
    let plan = ferro.plan_upgrade(&[]).unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    let error = ferro.plan_rollback(Some(first)).unwrap_err();
    assert!(matches!(error, Error::ChangedSince { .. }), "{error}");
    assert!(
        error.to_string().contains("2.0.0 is installed now"),
        "{error}"
    );

    // A pinned package keeps its version.
    ferro.pin("tool").unwrap();
    assert!(matches!(
        ferro.plan_rollback(None),
        Err(Error::Pinned { .. })
    ));
    ferro.unpin("tool").unwrap();
    assert!(ferro.plan_rollback(None).is_ok());
}

// ----- Version requirements --------------------------------------------------------------

#[test]
fn requirements_choose_versions_and_replace_what_is_too_old() {
    let world = World::new();
    world.publish("library", "1.0.0", &[]);
    world.publish("library", "2.0.0", &[]);
    world.publish("library", "3.0.0", &[]);
    world.publish("app", "1.0.0", &["library >=2, <3"]);
    let mut ferro = world.ferro();

    // The newest version that satisfies the requirement, not the newest.
    let plan = ferro
        .plan_install(&targets(&["app"]), InstallOptions::default())
        .unwrap();
    let chosen: Vec<String> = plan
        .steps
        .iter()
        .map(|s| format!("{} {}", s.formula.package.name, s.formula.package.version))
        .collect();
    assert_eq!(chosen, ["library 2.0.0", "app 1.0.0"]);

    // An installed version that is too old is replaced, and stays asked for.
    install(&mut ferro, &["library@1"], InstallOptions::default()).unwrap();
    let plan = ferro
        .plan_install(&targets(&["app"]), InstallOptions::default())
        .unwrap();
    assert_eq!(plan.steps[0].replaces.as_deref(), Some("1.0.0"));
    assert!(plan.steps[0].explicit);
    ferro.install(&plan, &mut Silent).unwrap();
    assert_eq!(version_of(&ferro, "library").as_deref(), Some("2.0.0"));
    assert_eq!(
        ferro.list().unwrap()[0].dependencies,
        ["library"],
        "names only in the record"
    );

    // An upgrade stays within what app needs.
    let plan = ferro.plan_upgrade(&[]).unwrap();
    assert!(plan.steps.is_empty(), "{plan:?}");
    assert_eq!(plan.up_to_date, ["app", "library"]);
    assert_eq!(
        ferro.outdated().unwrap()[0].available,
        "3.0.0",
        "outdated shows what exists"
    );

    // Asking for what app refuses is a conflict that names who needs what.
    let error = ferro
        .plan_install(
            &targets(&["library@3"]),
            InstallOptions {
                force: true,
                ..InstallOptions::default()
            },
        )
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("no version of library satisfies every requirement"),
        "{error}"
    );
    assert!(
        error.contains("app 1.0.0 (installed) needs >=2, <3"),
        "{error}"
    );
    assert!(error.contains("your request needs ~3"), "{error}");
}

// ----- Building from source --------------------------------------------------------------

#[test]
fn packages_without_a_binary_are_planned_and_built_from_source() {
    let world = World::new();
    ferro_testkit::publish_source_tool(
        &world.server,
        &world.paths().registries(),
        "test",
        "maker",
        "1.0.0",
    );
    world.publish("app", "1.0.0", &["maker"]);
    let mut ferro = world.ferro();
    accept_builds_here(&mut ferro);
    let plan = ferro
        .plan_install(&targets(&["app"]), InstallOptions::default())
        .unwrap();
    let builds: Vec<(&str, bool)> = plan
        .steps
        .iter()
        .map(|s| (s.formula.package.name.as_str(), s.build))
        .collect();
    assert_eq!(builds, [("maker", true), ("app", false)]);
    let maker = &plan.builds().next().unwrap().formula;
    let steps = ferro.build_steps(maker).unwrap();
    assert_eq!(steps.len(), 1);
    assert!(steps[0].starts_with("make -j "), "{steps:?}");

    // Turned off, nothing is built (nor installed).
    ferro.set_config("build.enabled", "false").unwrap();
    assert!(matches!(
        ferro.install(&plan, &mut Silent),
        Err(Error::BuildsDisabled { .. })
    ));
    assert!(ferro.list().unwrap().is_empty());
    assert!(
        ferro
            .doctor()
            .iter()
            .any(|c| c.name == "build tools" && c.detail.contains("turned off"))
    );

    ferro.set_config("build.enabled", "true").unwrap();
    ferro.set_config("build.jobs", "2").unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    let run = ferro_testkit::output(&ferro.paths().bin().join("maker"));
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "maker 1.0.0 built"
    );
    let log = std::fs::read_to_string(ferro.paths().logs().join("build-maker-1.0.0.log")).unwrap();
    assert!(log.contains("make -j 2"), "{log}");

    // A built package is rolled back (and restored) like any other.
    ferro.uninstall("app", false).unwrap();
    ferro.uninstall("maker", false).unwrap();
    let rollback = ferro.plan_rollback(None).unwrap();
    assert!(rollback.build, "the restored version has no binary");
    ferro.rollback(&rollback, &mut Silent).unwrap();
    assert_eq!(version_of(&ferro, "maker").as_deref(), Some("1.0.0"));
}

/// What was built from source comes back built from source, also when a binary is published.
#[test]
fn what_was_built_is_built_again() {
    let world = World::new();
    let registries = world.paths().registries();
    let file =
        ferro_testkit::publish_source_tool(&world.server, &registries, "test", "maker", "1.0.0");
    let binary = "#!/bin/sh\necho downloaded\n";
    let url = world.server.serve("/maker-bin", binary);
    let digest = ferro_testkit::sha256(binary.as_bytes());
    let mut formula = std::fs::read_to_string(&file).unwrap();
    for os in ["macos", "linux"] {
        for arch in ["x86_64", "aarch64"] {
            formula.push_str(&format!(
                "\n[[binary]]\nos = \"{os}\"\narch = \"{arch}\"\nurl = \"{url}\"\nsha256 = \"{digest}\"\nformat = \"binary\"\n"
            ));
        }
    }
    std::fs::write(&file, formula).unwrap();
    let mut ferro = world.ferro();
    accept_builds_here(&mut ferro);
    let said = |ferro: &Ferro| {
        let run = ferro_testkit::output(&ferro.paths().bin().join("maker"));
        String::from_utf8_lossy(&run.stdout).trim().to_owned()
    };
    for (build_from_source, says) in [(true, "maker 1.0.0 built"), (false, "downloaded")] {
        let options = InstallOptions {
            build_from_source,
            ..InstallOptions::default()
        };
        install(&mut ferro, &["maker"], options).unwrap();
        assert_eq!(said(&ferro), says);
        let (name, _, _) = ferro.snapshot_create(None).unwrap();
        ferro.uninstall("maker", false).unwrap();
        let rollback = ferro.plan_rollback(None).unwrap();
        assert_eq!(rollback.build, build_from_source);
        ferro.rollback(&rollback, &mut Silent).unwrap();
        assert_eq!(said(&ferro), says);
        ferro.uninstall("maker", false).unwrap();
        let (_, saved) = ferro.snapshot(&name).unwrap();
        let plan = ferro.plan_bundle(&saved).unwrap();
        assert_eq!(plan.steps[0].build, build_from_source);
        ferro.snapshot_remove(&name).unwrap();
    }
}

#[test]
fn building_from_source_can_be_asked_for() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    let options = InstallOptions {
        build_from_source: true,
        ..InstallOptions::default()
    };
    // A formula with only binaries cannot be built.
    assert!(matches!(
        ferro.plan_install(&targets(&["tool"]), options),
        Err(Error::NotBuildable { .. })
    ));
    let plan = ferro
        .plan_install(&targets(&["tool"]), InstallOptions::default())
        .unwrap();
    assert!(plan.builds().next().is_none());
    ferro.install(&plan, &mut Silent).unwrap();
}

/// A registry signed with `key`, as an archive (`registry-main/…`), from formulas.
fn signed_archive(
    world: &World,
    key_file: &Path,
    label: &str,
    formulas: &[(&str, String)],
) -> Vec<u8> {
    let directory = world.dir.path().join(format!("signed-{label}"));
    let _ = std::fs::remove_dir_all(&directory);
    for (path, text) in formulas {
        let file = directory.join("formulas").join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    // Each signing goes one version up: keep the previous manifest.
    let previous = world.dir.path().join("signed-manifest");
    if previous.is_file() {
        std::fs::copy(&previous, directory.join(ferro_registry::MANIFEST)).unwrap();
    }
    sign_registry(&directory, key_file, 30).unwrap();
    std::fs::copy(directory.join(ferro_registry::MANIFEST), &previous).unwrap();
    let mut entries = Vec::new();
    for name in [ferro_registry::MANIFEST, ferro_registry::SIGNATURE] {
        let text = std::fs::read_to_string(directory.join(name)).unwrap();
        entries.push(ferro_testkit::Entry::file(
            &format!("registry-main/{name}"),
            &text,
        ));
    }
    for (path, text) in formulas {
        entries.push(ferro_testkit::Entry::file(
            &format!("registry-main/formulas/{path}"),
            text,
        ));
    }
    ferro_testkit::tar_gz(&entries)
}

#[test]
fn signed_registries_are_checked_when_added_refreshed_and_read() {
    let world = World::new();
    let key_file = world.dir.path().join("signing.key");
    let public = generate_key(&key_file).unwrap().to_string();
    assert!(matches!(generate_key(&key_file), Err(Error::KeyExists(_))));
    assert_eq!(public_key(&key_file).unwrap().to_string(), public);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&key_file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    let v1 = served_formula(&world, "tool", "1.0.0");
    let first = signed_archive(
        &world,
        &key_file,
        "v1",
        &[("tool/tool-1.0.0.toml", v1.clone())],
    );
    let url = world.server.serve("/registry.tar.gz", first.clone());
    let mut ferro = world.ferro();

    // Another key: refused, nothing added.
    let stranger = ferro_security::SecretKey::generate()
        .unwrap()
        .public()
        .to_string();
    let error = ferro
        .tap_add("community", &url, Some(&stranger))
        .unwrap_err();
    assert!(matches!(error, Error::Untrusted { .. }), "{error}");
    assert!(ferro.db.tap("community").unwrap().is_none());
    assert!(!ferro.paths().registries().join("community").exists());
    assert!(
        ferro
            .tap_add("community", &url, Some("ed25519:nope"))
            .is_err()
    );

    let info = ferro.tap_add("community", &url, Some(&public)).unwrap();
    assert_eq!(info.formulas, 1);
    assert!(matches!(&info.signature, Some(SignatureStatus::Valid(v)) if v.version == 1));
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();

    // A newer signed copy replaces it.
    let v2 = served_formula(&world, "tool", "2.0.0");
    let second = signed_archive(
        &world,
        &key_file,
        "v2",
        &[("tool/tool-1.0.0.toml", v1), ("tool/tool-2.0.0.toml", v2)],
    );
    world.server.serve("/registry.tar.gz", second);
    let report = ferro.update(Some("community")).unwrap();
    assert_eq!(report[0].error, None);
    assert_eq!(
        ferro.db.tap("community").unwrap().unwrap().signed_version,
        2
    );

    // The old copy served again: a rollback, refused; the newer one stays.
    world.server.serve("/registry.tar.gz", first);
    let report = ferro.update(Some("community")).unwrap();
    let error = report[0].error.as_deref().unwrap();
    assert!(error.contains("rollback"), "{error}");
    assert_eq!(package_names(&ferro, "community").len(), 2);
    assert_eq!(ferro.tap_verify("community").unwrap().version, 2);

    // Changed on disk after the check: the registry is no longer used at all.
    let formula = ferro
        .paths()
        .registries()
        .join("community/formulas/tool/tool-2.0.0.toml");
    let text = std::fs::read_to_string(&formula).unwrap();
    std::fs::write(&formula, format!("{text}\n# changed\n")).unwrap();
    drop(ferro);
    let ferro = world.ferro();
    assert!(package_names(&ferro, "community").is_empty());
    assert!(
        ferro
            .registries()
            .warnings()
            .iter()
            .any(|w| w.contains("was changed")),
        "{:?}",
        ferro.registries().warnings()
    );
    let info = ferro.tap_info("community").unwrap();
    assert_eq!(info.formulas, 0);
    assert!(matches!(
        info.signature,
        Some(SignatureStatus::Invalid { .. })
    ));
    assert!(matches!(
        ferro.tap_verify("community"),
        Err(Error::Untrusted { .. })
    ));
    assert!(matches!(
        ferro.tap_verify("official"),
        Err(Error::OfficialTap)
    ));
}

#[test]
fn signatures_can_be_required() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    ferro
        .set_config("security.require_signatures", "true")
        .unwrap();
    drop(ferro);
    let mut ferro = world.ferro();
    // The registry placed by hand is not signed: left out.
    assert!(package_names(&ferro, "test").is_empty());
    let mine = world.dir.path().join("mine");
    std::fs::create_dir_all(mine.join("formulas")).unwrap();
    assert!(matches!(
        ferro.tap_add("mine", mine.to_str().unwrap(), None),
        Err(Error::SignatureRequired(_))
    ));
    let error = ferro.tap_verify("test").unwrap_err();
    assert!(matches!(error, Error::UnknownTap(_)), "{error}");
}

#[test]
fn an_audit_finds_changed_files_and_tells_the_provenance() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool", "other"], InstallOptions::default()).unwrap();

    let audits = ferro.audit(&[]).unwrap();
    assert_eq!(audits.len(), 2);
    for audit in &audits {
        assert_eq!(audit.status, Status::Ok, "{audit:?}");
        assert_eq!(audit.provenance.registry, "test");
        assert_eq!(audit.provenance.signed_by, None);
        assert!(!audit.provenance.built);
    }
    assert!(!ferro.db.files("tool").unwrap().is_empty());

    // A file changed, one added, one removed.
    let directory = ferro.paths().package_dir("tool", "1.0.0");
    let files = ferro.db.files("tool").unwrap();
    let first = directory.join(&files[0].path);
    std::fs::write(&first, "#!/bin/sh\necho tampered\n").unwrap();
    std::fs::write(directory.join("planted"), "x").unwrap();
    let audit = &ferro.audit(&["tool".to_owned()]).unwrap()[0];
    assert_eq!(audit.status, Status::Failure);
    assert_eq!(audit.changed, [files[0].path.clone()]);
    assert_eq!(audit.added, ["planted"]);
    std::fs::remove_dir_all(&directory).unwrap();
    let audit = &ferro.audit(&["tool".to_owned()]).unwrap()[0];
    assert_eq!(audit.missing.len(), files.len());

    // Installed again: as it was.
    install(
        &mut ferro,
        &["tool"],
        InstallOptions {
            force: true,
            ..InstallOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        ferro.audit(&["tool".to_owned()]).unwrap()[0].status,
        Status::Ok
    );
    assert!(ferro.audit(&["nothing".to_owned()]).is_err());

    // Unsigned registries are pointed out once signatures are required.
    ferro
        .set_config("security.require_signatures", "true")
        .unwrap();
    drop(ferro);
    let ferro = world.ferro();
    let audit = &ferro.audit(&["other".to_owned()]).unwrap()[0];
    assert_eq!(audit.status, Status::Warning);
    assert!(audit.notes[0].contains("not signed"), "{:?}", audit.notes);
    // Its registry gone: said so.
    std::fs::remove_dir_all(ferro.paths().registries().join("test")).unwrap();
    let audit = &ferro.audit(&["other".to_owned()]).unwrap()[0];
    assert!(audit.notes[0].contains("removed"), "{:?}", audit.notes);
}

#[test]
fn a_package_from_a_signed_registry_records_its_key() {
    let world = World::new();
    let key_file = world.dir.path().join("signing.key");
    let public = generate_key(&key_file).unwrap().to_string();
    let directory = world.dir.path().join("mine");
    ferro_testkit::publish_tool(
        &world.server,
        world.dir.path(),
        "mine",
        "tool",
        "1.0.0",
        &[],
    );
    sign_registry(&directory, &key_file, 30).unwrap();
    let mut ferro = world.ferro();
    ferro
        .tap_add("mine", directory.to_str().unwrap(), Some(&public))
        .unwrap();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let package = ferro.installed("tool").unwrap().unwrap();
    assert_eq!(package.signed_by.as_deref(), Some(public.as_str()));
    let audit = &ferro.audit(&[]).unwrap()[0];
    assert_eq!(
        (audit.status, audit.provenance.signed_by.as_deref()),
        (Status::Ok, Some(public.as_str()))
    );

    // The registry changed: the package is fine, its registry is not.
    let formula = directory.join("formulas/tool/tool-1.0.0.toml");
    let text = std::fs::read_to_string(&formula).unwrap();
    std::fs::write(&formula, format!("{text}\n# changed\n")).unwrap();
    drop(ferro);
    let ferro = world.ferro();
    let audit = &ferro.audit(&[]).unwrap()[0];
    assert_eq!(audit.status, Status::Warning);
    assert!(
        audit.notes[0].contains("no longer verifies"),
        "{:?}",
        audit.notes
    );
}

#[test]
fn trust_policies_limit_builds_and_hosts() {
    let world = World::new();
    let directory = world.dir.path().join("mine");
    ferro_testkit::publish_tool(
        &world.server,
        world.dir.path(),
        "mine",
        "tool",
        "1.0.0",
        &[],
    );
    ferro_testkit::publish_source_tool(&world.server, world.dir.path(), "mine", "maker", "1.0.0");
    let mut ferro = world.ferro();
    accept_builds_here(&mut ferro);
    ferro
        .tap_add("mine", directory.to_str().unwrap(), None)
        .unwrap();
    assert!(matches!(
        ferro.tap_policy("official", Some(false), None, None),
        Err(Error::OfficialTap)
    ));

    // No builds from this registry: refused before anything happens.
    let tap = ferro.tap_policy("mine", Some(false), None, None).unwrap();
    assert!(!tap.allow_builds);
    let error = ferro
        .plan_install(&targets(&["maker"]), InstallOptions::default())
        .unwrap_err();
    assert!(
        matches!(error, Error::Policy { .. }) && error.to_string().contains("builds"),
        "{error}"
    );
    ferro
        .plan_install(&targets(&["tool"]), InstallOptions::default())
        .unwrap();

    // Artifacts from other hosts only: refused; this one allowed (and its subdomains).
    ferro
        .tap_policy(
            "mine",
            Some(true),
            Some(vec!["example.org".to_owned()]),
            None,
        )
        .unwrap();
    let error = ferro
        .plan_install(&targets(&["tool"]), InstallOptions::default())
        .unwrap_err();
    assert!(error.to_string().contains("example.org"), "{error}");
    let tap = ferro
        .tap_policy(
            "mine",
            None,
            Some(vec!["*.example.org".to_owned(), "127.0.0.1".to_owned()]),
            None,
        )
        .unwrap();
    assert_eq!(
        tap.hosts.as_deref(),
        Some(&["example.org".to_owned(), "127.0.0.1".to_owned()][..])
    );
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    assert!(matches!(
        ferro.tap_policy("mine", None, Some(vec!["not a host".to_owned()]), None),
        Err(Error::InvalidHost(_))
    ));

    // A stricter policy afterwards: the audit says so.
    ferro
        .tap_policy("mine", None, Some(vec!["example.org".to_owned()]), None)
        .unwrap();
    let audit = &ferro.audit(&["tool".to_owned()]).unwrap()[0];
    assert_eq!(audit.status, Status::Warning);
    assert!(
        audit.notes.iter().any(|n| n.contains("no longer allowed")),
        "{:?}",
        audit.notes
    );
    // Any host again.
    assert_eq!(
        ferro
            .tap_policy("mine", None, Some(Vec::new()), None)
            .unwrap()
            .hosts,
        None
    );
}

#[test]
fn a_registry_key_is_rotated_and_removed() {
    let world = World::new();
    let old = world.dir.path().join("old.key");
    let new = world.dir.path().join("new.key");
    let old_public = generate_key(&old).unwrap().to_string();
    let new_public = generate_key(&new).unwrap().to_string();
    let directory = world.dir.path().join("mine");
    ferro_testkit::publish_tool(
        &world.server,
        world.dir.path(),
        "mine",
        "tool",
        "1.0.0",
        &[],
    );
    sign_registry(&directory, &old, 30).unwrap();
    let mut ferro = world.ferro();
    ferro
        .tap_add("mine", directory.to_str().unwrap(), Some(&old_public))
        .unwrap();

    // The new key does not verify the registry yet: refused, the old one stays.
    assert!(matches!(
        ferro.tap_key("mine", Some(&new_public)),
        Err(Error::Untrusted { .. })
    ));
    assert_eq!(
        ferro.db.tap("mine").unwrap().unwrap().key.as_deref(),
        Some(old_public.as_str())
    );
    // What an environment was saved with before is still the same registry after a rotation,
    // and only then.
    install(&mut ferro, &["mine/tool"], InstallOptions::default()).unwrap();
    let bundle = ferro.bundle_export().unwrap();
    assert_eq!(bundle.taps[0].key.as_deref(), Some(old_public.as_str()));
    let is_here = |ferro: &Ferro| ferro.bundle_taps_missing(&bundle);
    assert_eq!(is_here(&ferro).unwrap(), [""; 0]);
    ferro.db.set_tap_key("mine", Some(&new_public)).unwrap();
    is_here(&ferro).unwrap_err();
    crate::rotate_registry(&directory, &old, &new_public).unwrap();
    crate::cosign_rotation(&directory, &new).unwrap();
    assert_eq!(is_here(&ferro).unwrap(), [""; 0]);
    std::fs::remove_dir_all(directory.join("rotations")).unwrap();
    ferro.db.set_tap_key("mine", Some(&old_public)).unwrap();
    ferro.uninstall("tool", false).unwrap();

    // Signed again with the new key (version 2): accepted.
    sign_registry(&directory, &new, 30).unwrap();
    let tap = ferro.tap_key("mine", Some(&new_public)).unwrap();
    assert_eq!(
        (tap.key.as_deref(), tap.signed_version),
        (Some(new_public.as_str()), 2)
    );
    assert_eq!(package_names(&ferro, "mine"), ["tool 1.0.0"]);

    // Unsigned again: allowed, unless signatures are required.
    ferro
        .set_config("security.require_signatures", "true")
        .unwrap();
    drop(ferro);
    let mut ferro = world.ferro();
    assert!(matches!(
        ferro.tap_key("mine", None),
        Err(Error::SignatureRequired(_))
    ));
    ferro
        .set_config("security.require_signatures", "false")
        .unwrap();
    drop(ferro);
    let mut ferro = world.ferro();
    assert_eq!(ferro.tap_key("mine", None).unwrap().key, None);
}

/// One that is there and that nobody recorded is not taken for one that was added.
#[test]
fn a_registry_that_was_not_recorded_is_told_of() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    let directory = world.paths().registries().join("test");
    let source = directory.display().to_string();
    let error = ferro.tap_add("test", &source, None).unwrap_err();
    assert!(matches!(&error, Error::TapNotAdded { path, .. } if *path == source));
    // Nothing is left of one that could not be put in its place.
    let registries = world.paths().registries();
    let moved = world.dir.path().join("moved");
    std::fs::rename(&registries, &moved).unwrap();
    let source = moved.join("test").display().to_string();
    ferro.tap_add("test", &source, None).unwrap_err();
    assert!(ferro.db.tap("test").unwrap().is_none());
    std::fs::create_dir(&registries).unwrap();
    ferro.tap_add("test", &source, None).unwrap();
}

/// A second FERRO home with the same registries as `world`.
fn other_home(world: &World) -> Paths {
    let paths = Paths::at(world.dir.path().join("elsewhere"));
    let registries = paths.registries();
    std::fs::create_dir_all(&registries).unwrap();
    for entry in std::fs::read_dir(world.paths().registries()).unwrap() {
        let entry = entry.unwrap();
        let target = registries.join(entry.file_name());
        let status = std::process::Command::new("cp")
            .arg("-R")
            .arg(entry.path())
            .arg(&target)
            .status()
            .unwrap();
        assert!(status.success());
    }
    paths
}

#[test]
fn a_bundle_reproduces_an_environment_elsewhere() {
    let world = World::new();
    world.publish("lib", "1.0.0", &[]);
    world.publish("tool", "1.0.0", &["lib"]);
    world.publish("other", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool", "other"], InstallOptions::default()).unwrap();
    ferro.pin("other").unwrap();

    let bundle = ferro.bundle_export().unwrap();
    assert_eq!(bundle.packages.len(), 3);
    let lib = bundle.packages.iter().find(|p| p.name == "lib").unwrap();
    assert!(!lib.explicit && lib.formula.is_none() && lib.formula_sha256.len() == 64);
    assert!(
        bundle
            .packages
            .iter()
            .find(|p| p.name == "other")
            .unwrap()
            .pinned
    );
    // Written and read back, unchanged.
    let text = bundle.to_toml();
    assert_eq!(Bundle::parse(&text, "test").unwrap(), bundle);
    assert!(ferro.bundle_diff(&bundle).unwrap().is_empty());

    // Elsewhere: everything comes back, with its role and its pin.
    let mut elsewhere = Ferro::open(other_home(&world)).unwrap();
    let diff = elsewhere.bundle_diff(&bundle).unwrap();
    assert_eq!(diff.missing.len(), 3);
    let synced = elsewhere.bundle_sync(&bundle, false, &mut Silent).unwrap();
    assert_eq!(synced.installed.len(), 3);
    assert_eq!(synced.pinned, ["other"]);
    assert!(elsewhere.bundle_diff(&bundle).unwrap().is_empty());
    assert!(!elsewhere.installed("lib").unwrap().unwrap().explicit);
    assert!(elsewhere.installed("tool").unwrap().unwrap().explicit);
    // Again: nothing to do.
    assert!(
        elsewhere
            .bundle_sync(&bundle, false, &mut Silent)
            .unwrap()
            .installed
            .is_empty()
    );
}

#[test]
fn a_bundle_holds_versions_and_refuses_changed_formulas() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let bundle = ferro.bundle_export().unwrap();
    drop(ferro);

    // A newer version appears and is installed; plus a package of its own.
    world.publish("tool", "2.0.0", &[]);
    world.publish("extra", "1.0.0", &[]);
    let mut ferro = world.ferro();
    ferro.plan_upgrade(&[]).unwrap();
    let plan = ferro.plan_upgrade(&[]).unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    install(&mut ferro, &["extra"], InstallOptions::default()).unwrap();
    let diff = ferro.bundle_diff(&bundle).unwrap();
    assert_eq!(
        diff.different,
        [("tool".to_owned(), "2.0.0".to_owned(), "1.0.0".to_owned())]
    );
    assert_eq!(diff.extra, [("extra".to_owned(), "1.0.0".to_owned())]);

    // Synced, pruned: back to the bundle.
    let synced = ferro.bundle_sync(&bundle, true, &mut Silent).unwrap();
    assert_eq!(synced.removed, ["extra"]);
    assert_eq!(version_of(&ferro, "tool").as_deref(), Some("1.0.0"));
    assert!(ferro.bundle_diff(&bundle).unwrap().is_empty());

    // A formula that is not the exported one: refused, with the reason.
    let mut changed = bundle.clone();
    changed.packages[0].formula_sha256 = "0".repeat(64);
    let error = ferro.plan_bundle(&changed).unwrap_err();
    assert!(
        matches!(error, Error::BundleChanged { .. }) && error.to_string().contains("SHA-256"),
        "{error}"
    );
    let mut gone = bundle.clone();
    gone.packages[0].version = "9.9.9".to_owned();
    assert!(
        ferro
            .plan_bundle(&gone)
            .unwrap_err()
            .to_string()
            .contains("no such version")
    );
    assert!(Bundle::parse("schema = 2\ncreated = \"x\"\n", "t").is_err());
}

#[test]
fn a_package_service_is_described_started_and_stopped() {
    let _alone = SERVICES
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = World::new();
    let formula = world.publish("daemon", "1.0.0", &[]);
    let text = std::fs::read_to_string(&formula).unwrap();
    std::fs::write(
        &formula,
        format!("{text}\n[service]\ncommand = [\"daemon\", \"--serve\"]\nrestart = \"always\"\nenvironment = {{ DAEMON_MODE = \"test\" }}\n"),
    )
    .unwrap();
    world.publish("plain", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["daemon", "plain"], InstallOptions::default()).unwrap();

    let services = ferro.services().unwrap();
    assert_eq!(services.len(), 1);
    let service = &services[0];
    assert_eq!(
        (service.package.as_str(), service.state.as_str()),
        ("daemon", "stopped")
    );
    assert_eq!(
        service.command[0],
        ferro.paths().bin().join("daemon").display().to_string()
    );
    assert_eq!(service.command[1], "--serve");
    let (_, unit) = ferro.service_info("daemon").unwrap();
    assert!(
        unit.contains("DAEMON_MODE") && unit.contains("--serve"),
        "{unit}"
    );
    assert!(matches!(
        ferro.service_info("plain"),
        Err(Error::NoService(_))
    ));
    assert!(ferro.service_info("nothing").is_err());

    // Not while another FERRO changes the installation.
    drop(ferro);
    let (mut ferro, mut other) = (world.ferro(), world.ferro());
    other.alone().unwrap();
    assert!(matches!(ferro.service_start("daemon"), Err(Error::Busy)));
    // It is stopped all the same: FERRO never keeps a service from that.
    assert_eq!(ferro.service_stop("daemon").unwrap().state, "stopped");
    drop(other);

    // Started for real where the system has a service manager for the user.
    match ferro.service_manager().available() {
        Ok(()) => {
            let started = ferro.service_start("daemon").unwrap();
            assert_ne!(started.state, "stopped");
            assert!(started.file.is_file());
            assert_eq!(ferro.service_stop("daemon").unwrap().state, "stopped");
            assert!(!started.file.exists());
        }
        Err(reason) => {
            let error = ferro.service_start("daemon").unwrap_err();
            assert!(
                error.to_string().contains("no service manager"),
                "{error}: {reason}"
            );
            // Nothing was written.
            assert!(!ferro.service_manager().file("daemon").exists());
        }
    }
    ferro.uninstall("daemon", false).unwrap();
}

#[test]
fn the_cache_stays_under_its_limit_without_losing_what_is_needed() {
    let world = World::new();
    world.publish("app", "1.0.0", &[]);
    world.publish("gone", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    let mut ferro = world.ferro();
    ferro.set_config("cache.max_size_mb", "1").unwrap();
    install(&mut ferro, &["gone"], InstallOptions::default()).unwrap();
    ferro.uninstall("gone", false).unwrap();

    // Old artifacts nothing needs any more, 400 KB each, used one and two days ago.
    let cache = ArtifactCache::new(world.paths().cache());
    let file = world.dir.path().join("old");
    let mut strays = Vec::new();
    for (days, byte) in [(2u64, 1u8), (1, 2)] {
        let content = vec![byte; 400 * 1024];
        std::fs::write(&file, &content).unwrap();
        let digest = ferro_security::Sha256Hex::parse(&ferro_testkit::sha256(&content)).unwrap();
        let stored = cache.store(&file, &digest).unwrap();
        let when = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
        std::fs::File::options()
            .append(true)
            .open(&stored)
            .unwrap()
            .set_modified(when)
            .unwrap();
        strays.push(digest);
    }
    // 800 KB and a few small artifacts: still under 1 MB, nothing goes.
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    assert_eq!(cache.usage().files, 4);

    // One more stray tips it over: the least recently used goes first, and only
    // as many as needed.
    let content = vec![3u8; 400 * 1024];
    std::fs::write(&file, &content).unwrap();
    let newest = ferro_security::Sha256Hex::parse(&ferro_testkit::sha256(&content)).unwrap();
    cache.store(&file, &newest).unwrap();
    install(&mut ferro, &["other"], InstallOptions::default()).unwrap();
    let left: Vec<_> = cache.entries().into_iter().map(|(d, _, _)| d).collect();
    assert!(!left.contains(&strays[0]), "the oldest stray went");
    assert!(left.contains(&strays[1]) && left.contains(&newest));
    assert!(cache.usage().bytes <= 1024 * 1024);
    // Kept: the installed packages, and what undoing the removal of `gone` needs.
    let entries = ferro.cache_entries().unwrap();
    let labels: Vec<_> = entries.iter().filter_map(|e| e.package.clone()).collect();
    for expected in ["app 1.0.0", "other 1.0.0", "gone 1.0.0 (rollback)"] {
        assert!(labels.iter().any(|l| l == expected), "{labels:?}");
    }

    // No limit: nothing is removed.
    ferro.set_config("cache.max_size_mb", "0").unwrap();
    let content = vec![4u8; 900 * 1024];
    std::fs::write(&file, &content).unwrap();
    let big = ferro_security::Sha256Hex::parse(&ferro_testkit::sha256(&content)).unwrap();
    cache.store(&file, &big).unwrap();
    ferro.uninstall("other", false).unwrap();
    install(&mut ferro, &["other"], InstallOptions::default()).unwrap();
    assert_eq!(cache.entries().len(), left.len() + 1);
}

#[test]
fn a_registry_trusted_with_several_keys_needs_enough_signatures() {
    let world = World::new();
    let first = world.dir.path().join("first.key");
    let second = world.dir.path().join("second.key");
    let (a, b) = (
        generate_key(&first).unwrap().to_string(),
        generate_key(&second).unwrap().to_string(),
    );
    let directory = world.dir.path().join("mine");
    ferro_testkit::publish_tool(
        &world.server,
        world.dir.path(),
        "mine",
        "tool",
        "1.0.0",
        &[],
    );
    sign_registry(&directory, &first, 30).unwrap();
    let both = format!("2 of {a}, {b}");
    let mut ferro = world.ferro();
    // One signature of the two required: refused, nothing added.
    let error = ferro
        .tap_add("mine", directory.to_str().unwrap(), Some(&both))
        .unwrap_err();
    assert!(error.to_string().contains("1 of the keys"), "{error}");
    assert!(ferro.db.tap("mine").unwrap().is_none());
    // Keys that cannot make a key set.
    for bad in [format!("3 of {a}, {b}"), format!("2 of {a}, {a}")] {
        let error = ferro
            .tap_add("mine", directory.to_str().unwrap(), Some(&bad))
            .unwrap_err();
        assert!(matches!(error, Error::Keys(_)), "{error}");
    }

    // The second key co-signs: trusted, and both keys are its provenance.
    cosign_registry(&directory, &second).unwrap();
    let info = ferro
        .tap_add("mine", directory.to_str().unwrap(), Some(&both))
        .unwrap();
    assert_eq!(info.tap.key.as_deref(), Some(both.as_str()));
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let package = ferro.installed("tool").unwrap().unwrap();
    assert_eq!(package.signed_by, Some(format!("{a}, {b}")));
    // The keys it was signed with are those the registry is trusted with.
    assert_eq!(ferro.audit(&[]).unwrap()[0].status, Status::Ok);

    // Signed anew by one key only: the registry is no longer used.
    sign_registry(&directory, &first, 30).unwrap();
    drop(ferro);
    let ferro = world.ferro();
    assert!(matches!(
        ferro.tap_verify("mine"),
        Err(Error::Untrusted { .. })
    ));
    // Trusting one of the two keys is enough again (a rotation).
    let mut ferro = ferro;
    let tap = ferro.tap_key("mine", Some(&a)).unwrap();
    assert_eq!(tap.key.as_deref(), Some(a.as_str()));
    assert_eq!(ferro.tap_verify("mine").unwrap().version, 2);
}

#[test]
fn a_policy_can_require_artifacts_from_the_declared_repository() {
    let world = World::new();
    let directory = world.dir.path().join("mine");
    let formula = ferro_testkit::publish_tool(
        &world.server,
        world.dir.path(),
        "mine",
        "tool",
        "1.0.0",
        &[],
    );
    let mut ferro = world.ferro();
    ferro
        .tap_add("mine", directory.to_str().unwrap(), None)
        .unwrap();
    let tap = ferro.tap_policy("mine", None, None, Some(true)).unwrap();
    assert!(tap.declared_origin && tap.allow_builds);
    // No repository declared: refused before anything is downloaded.
    let error = ferro
        .plan_install(&targets(&["tool"]), InstallOptions::default())
        .unwrap_err()
        .to_string();
    assert!(error.contains("declares no repository"), "{error}");
    // A repository the artifact does not come from.
    let text = std::fs::read_to_string(&formula).unwrap();
    let elsewhere = text.replace(
        "homepage = ",
        "repository = \"https://github.com/example/tool\"\nhomepage = ",
    );
    std::fs::write(&formula, &elsewhere).unwrap();
    drop(ferro);
    let ferro = world.ferro();
    let error = ferro
        .plan_install(&targets(&["tool"]), InstallOptions::default())
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("not its repository") && error.contains("github.com/example/tool"),
        "{error}"
    );
    // The repository the artifact comes from (the test server): allowed, and
    // recorded in its provenance.
    let url = world.server.url("/tool");
    std::fs::write(
        &formula,
        text.replace(
            "homepage = ",
            &format!("repository = \"{url}\"\nhomepage = "),
        ),
    )
    .unwrap();
    drop(ferro);
    let mut ferro = world.ferro();
    // The test server is plain HTTP: the origin compares HTTPS addresses only, so
    // the policy is lifted to install, and the provenance still says where from.
    let error = ferro
        .plan_install(&targets(&["tool"]), InstallOptions::default())
        .unwrap_err()
        .to_string();
    assert!(error.contains("not its repository"), "{error}");
    ferro.tap_policy("mine", None, None, Some(false)).unwrap();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let audit = &ferro.audit(&["tool".to_owned()]).unwrap()[0];
    assert_eq!(audit.provenance.repository.as_deref(), Some(url.as_str()));
    assert!(!audit.provenance.origin.is_declared());
}

/// The formula of `tool` 1.0.0, from the repository it declares as far as addresses say, with
/// this text of its own.
fn with_a_text(world: &World, text: &str) -> String {
    let archive = ferro_testkit::tool_archive("tool", "1.0.0");
    let url = world.server.serve("/tool.tar.gz", archive.clone());
    let digest = ferro_testkit::sha256(&archive);
    let formula = ferro_testkit::tool_formula("tool", "1.0.0", &url, &digest, &[]);
    format!("{formula}\n[[install.file]]\npath = \"bin/NOTE\"\ntext = \"{text}\"\n")
}

#[test]
fn what_a_formula_writes_itself_is_shown_and_is_not_of_the_declared_repository() {
    let world = World::new();
    let place = world.dir.path().join("mine/formulas/tool");
    std::fs::create_dir_all(&place).unwrap();
    std::fs::write(place.join("tool.toml"), with_a_text(&world, "for you")).unwrap();
    let mut ferro = world.ferro();
    let mine = world.dir.path().join("mine");
    let added = ferro.tap_add("mine", mine.to_str().unwrap(), None).unwrap();
    assert_eq!(added.adds.len(), 1);
    assert_eq!(added.adds[0].package, "tool");
    let shown = "`bin/NOTE` (7 bytes)";
    assert_eq!(ferro_model::listed(&added.adds[0].texts), shown);

    let options = InstallOptions::default();
    let plan = ferro.plan_install(&targets(&["tool"]), options).unwrap();
    let explained = ferro.explain_plan(&plan);
    let actions = &explained.steps[0].actions;
    let said = |action: &String| action.contains("not by its vendor") && action.contains(shown);
    assert!(actions.iter().any(said), "{actions:?}");

    // Whatever its archive comes from, that file does not come from there.
    ferro.tap_policy("mine", None, None, Some(true)).unwrap();
    let refused = ferro.plan_install(&targets(&["tool"]), options);
    let refused = refused.unwrap_err().to_string();
    assert!(
        refused.contains("its formula itself writes") && refused.contains(shown),
        "{refused}"
    );
    ferro.tap_policy("mine", None, None, Some(false)).unwrap();
    install(&mut ferro, &["tool"], options).unwrap();
    let audit = ferro.audit(&[]).unwrap().remove(0);
    assert_eq!(audit.status, Status::Ok);
    assert_eq!(ferro_model::listed(&audit.provenance.added), shown);
}

#[test]
fn a_text_that_changes_in_the_registry_is_no_change_of_the_package() {
    let world = World::new();
    let place = world.paths().registries().join("test/formulas/tool");
    std::fs::create_dir_all(&place).unwrap();
    let file = place.join("tool.toml");
    std::fs::write(&file, with_a_text(&world, "for you")).unwrap();
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    drop(ferro);
    std::fs::write(&file, with_a_text(&world, "for all of you")).unwrap();
    let mut ferro = world.ferro();
    for deep in [false, true] {
        let report = ferro.verify(&[], deep, &mut Silent).unwrap();
        let check = &report.packages[0];
        assert_eq!(
            (check.verdict, check.issues.len()),
            ("attention", 0),
            "{check:?}"
        );
        let others = "`test` has other texts than those installed (bin/NOTE), for the same version: `ferro install --force tool` puts them in place";
        assert!(
            check.notes.iter().any(|note| note.contains(others)),
            "{check:?}"
        );
        assert!(!check.notes.iter().any(|note| note.contains("database")));
    }

    // Changed here, and in what FERRO recorded too: only the artifact tells.
    let changed = world.paths().package_dir("tool", "1.0.0").join("bin/tool");
    let was = ferro_security::hash_file(&changed).unwrap().to_string();
    std::fs::write(&changed, "#!/bin/sh\n").unwrap();
    let now = ferro_security::hash_file(&changed).unwrap().to_string();
    let mut package = ferro.installed("tool").unwrap().unwrap();
    package.files = ferro.db.files("tool").unwrap();
    for file in package
        .files
        .iter_mut()
        .filter(|file| file.path == "bin/tool")
    {
        file.digest.clone_from(&now);
    }
    ferro.db.record_installed(&package).unwrap();
    let report = ferro.verify(&[], true, &mut Silent).unwrap();
    let issue = &report.packages[0].issues[0];
    assert_eq!(
        (issue.expected.as_ref(), issue.actual.as_ref()),
        (Some(&was), Some(&now))
    );

    let force = InstallOptions {
        force: true,
        ..InstallOptions::default()
    };
    install(&mut ferro, &["tool"], force).unwrap();
    assert_eq!(ferro.audit(&[]).unwrap()[0].status, Status::Ok);
}

#[test]
fn delegated_packages_are_trusted_through_the_root_keys() {
    let world = World::new();
    let root = world.dir.path().join("root.key");
    let team = world.dir.path().join("team.key");
    let root_public = generate_key(&root).unwrap().to_string();
    let team_public = generate_key(&team).unwrap();
    let directory = world.dir.path().join("mine");
    for name in ["tool", "libz"] {
        ferro_testkit::publish_tool(&world.server, world.dir.path(), "mine", name, "1.0.0", &[]);
    }
    delegate_registry(
        &directory,
        &root,
        "team",
        Some(&team_public.to_string()),
        &["lib*".to_owned()],
        None,
        30,
    )
    .unwrap();
    sign_delegation(&directory, &team, "team", 30).unwrap();
    let mut ferro = world.ferro();
    ferro
        .tap_add("mine", directory.to_str().unwrap(), Some(&root_public))
        .unwrap();
    let verified = ferro.tap_verify("mine").unwrap();
    assert_eq!((verified.files, verified.delegations.len()), (2, 1));
    install(&mut ferro, &["tool", "libz"], InstallOptions::default()).unwrap();
    assert_eq!(
        ferro
            .installed("tool")
            .unwrap()
            .unwrap()
            .signed_by
            .as_deref(),
        Some(root_public.as_str())
    );
    let delegated = ferro.installed("libz").unwrap().unwrap().signed_by.unwrap();
    assert_eq!(
        delegated,
        format!("{team_public} (delegation `team` of {root_public})")
    );
    assert!(
        ferro
            .audit(&[])
            .unwrap()
            .iter()
            .all(|a| a.status == Status::Ok),
        "{:?}",
        ferro.audit(&[]).unwrap()
    );

    // The team publishes a new version alone: its delegated manifest, no root key.
    let old_manifest = std::fs::read(directory.join("delegations/team.toml")).unwrap();
    let old_signature = std::fs::read(directory.join("delegations/team.sig")).unwrap();
    ferro_testkit::publish_tool(
        &world.server,
        world.dir.path(),
        "mine",
        "libz",
        "1.1.0",
        &[],
    );
    sign_delegation(&directory, &team, "team", 30).unwrap();
    drop(ferro);
    let ferro = world.ferro();
    assert_eq!(ferro.tap_verify("mine").unwrap().delegations[0].version, 2);
    // Its previous manifest served again: a rollback, refused.
    std::fs::write(directory.join("delegations/team.toml"), old_manifest).unwrap();
    std::fs::write(directory.join("delegations/team.sig"), old_signature).unwrap();
    let error = ferro.tap_verify("mine").unwrap_err().to_string();
    assert!(error.contains("older than version 2"), "{error}");
}

/// A registry `mine` in the test's directory whose `lib*` packages are delegated to `team`,
/// with `tool` and `libz` 1.0.0. Its directory, the keys and their public parts.
fn delegated_registry(world: &World) -> (PathBuf, [PathBuf; 2], [String; 2]) {
    let keys = ["root.key", "team.key"].map(|name| world.dir.path().join(name));
    let public = [0, 1].map(|i: usize| generate_key(&keys[i]).unwrap().to_string());
    let directory = world.dir.path().join("mine");
    for name in ["tool", "libz"] {
        publish_mine(world, name, "1.0.0");
    }
    let lib = ["lib*".to_owned()];
    let to = Some(public[1].as_str());
    delegate_registry(&directory, &keys[0], "team", to, &lib, None, 30).unwrap();
    sign_delegation(&directory, &keys[1], "team", 30).unwrap();
    (directory, keys, public)
}

fn publish_mine(world: &World, name: &str, version: &str) -> PathBuf {
    publish_tool(&world.server, world.dir.path(), "mine", name, version, &[])
}

#[test]
fn a_version_beside_records_the_delegated_key() {
    let world = World::new();
    let (directory, [_, team], [root_public, team_public]) = delegated_registry(&world);
    publish_mine(&world, "libz", "2.0.0");
    sign_delegation(&directory, &team, "team", 30).unwrap();
    let mut ferro = world.ferro();
    ferro
        .tap_add("mine", directory.to_str().unwrap(), Some(&root_public))
        .unwrap();
    install(&mut ferro, &["libz"], InstallOptions::default()).unwrap();
    let plan = ferro.plan_side_by_side("libz@1.0.0").unwrap();
    let beside = ferro.install_side_by_side(&plan, &mut Silent).unwrap();
    assert_eq!(
        beside.signed_by.unwrap(),
        format!("{team_public} (delegation `team` of {root_public})")
    );
}

#[test]
fn checking_a_registry_notes_its_delegated_versions() {
    let world = World::new();
    let (directory, [_, team], [root_public, _]) = delegated_registry(&world);
    let mut ferro = world.ferro();
    ferro
        .tap_add("mine", directory.to_str().unwrap(), Some(&root_public))
        .unwrap();
    assert_eq!(ferro.db.delegation_versions("mine").unwrap()["team"], 1);
    sign_delegation(&directory, &team, "team", 30).unwrap();
    ferro.tap_verify("mine").unwrap();
    assert_eq!(ferro.db.delegation_versions("mine").unwrap()["team"], 2);
}

/// Stopped or failing before the new copy of a registry is in place, FERRO goes on with
/// the one it has; stopped right after, with the new one.
#[test]
fn a_refresh_that_stops_leaves_a_registry_that_is_used() {
    let world = World::new();
    let key_file = world.dir.path().join("signing.key");
    let public = generate_key(&key_file).unwrap().to_string();
    let formula = |version: &str| served_formula(&world, "tool", version);
    let (v1, v2) = (formula("1.0.0"), formula("2.0.0"));
    let first = signed_archive(&world, &key_file, "v1", &[("tool/1.toml", v1.clone())]);
    let both = [("tool/1.toml", v1), ("tool/2.toml", v2)];
    let second = signed_archive(&world, &key_file, "v2", &both);
    let url = world.server.serve("/registry.tar.gz", first);
    let mut ferro = world.ferro();
    ferro.tap_add("community", &url, Some(&public)).unwrap();
    let seen = |ferro: &Ferro| ferro.db.tap("community").unwrap().unwrap().signed_version;

    // The copy cannot be put in place.
    world.server.serve("/registry.tar.gz", second);
    let registries = ferro.paths().registries();
    let aside = world.dir.path().join("aside");
    std::fs::rename(&registries, &aside).unwrap();
    let report = ferro.update(Some("community")).unwrap();
    assert!(report[0].error.is_some(), "{report:?}");
    assert_eq!(seen(&ferro), 1);
    std::fs::rename(&aside, &registries).unwrap();
    drop(ferro);
    let ferro = world.ferro();
    assert_eq!(package_names(&ferro, "community").len(), 1);
    drop(ferro);

    // It is in place, and its version is not recorded.
    let new = world.dir.path().join("signed-v2");
    std::fs::remove_dir_all(registries.join("community")).unwrap();
    std::fs::rename(new, registries.join("community")).unwrap();
    let ferro = world.ferro();
    assert_eq!(package_names(&ferro, "community").len(), 2);
    assert_eq!(seen(&ferro), 2);
}

#[test]
fn an_audit_finds_what_its_signed_registry_does_not_offer() {
    let world = World::new();
    let (directory, [root, _], [root_public, _]) = delegated_registry(&world);
    for version in ["1.0.0", "2.0.0", "9.9.9"] {
        publish_mine(&world, "other", version);
    }
    sign_registry(&directory, &root, 30).unwrap();
    let mut ferro = world.ferro();
    ferro
        .tap_add("mine", directory.to_str().unwrap(), Some(&root_public))
        .unwrap();
    install(&mut ferro, &["other", "tool"], InstallOptions::default()).unwrap();
    drop(ferro);
    let note = |name: &str| -> Option<String> {
        let audit = world.ferro().audit(&[name.to_owned()]).unwrap().remove(0);
        assert_eq!(audit.status == Status::Ok, audit.notes.is_empty());
        audit.notes.first().cloned()
    };
    let other = |version: &str| directory.join(format!("formulas/other/other-{version}.toml"));
    assert_eq!(note("other"), None);

    // What was put among the formulas of `tool` is no longer used. The registry delegates:
    // a key that does not sign for `other` may have published it.
    let or = ", or published in the directory of another package, maybe by a key that does not sign for `other` (FERRO 0.40.0 and earlier did not check)";
    let gone = |or: &str| {
        format!(
            "its registry `mine` no longer has this package: removed{or}: `ferro uninstall other` removes it"
        )
    };
    let older = |or: &str| {
        format!(
            "its registry `mine` no longer has this version, and none after it: removed{or}: `ferro install --force mine/other` puts back the latest it has"
        )
    };
    let another = |or: &str| {
        format!(
            "its registry `mine` gives another artifact for this version: published again since{or}: `ferro install --force mine/other` replaces it"
        )
    };
    std::fs::remove_file(other("9.9.9")).unwrap();
    sign_registry(&directory, &root, 30).unwrap();
    assert_eq!(note("other"), Some(older(or)));
    // Removed, then put back from the formula FERRO kept: said again.
    let mut ferro = world.ferro();
    let signed_by = ferro.uninstall("other", false).unwrap().signed_by;
    let rollback = ferro.plan_rollback(None).unwrap();
    ferro.rollback(&rollback, &mut Silent).unwrap();
    let mut back = ferro.installed("other").unwrap().unwrap();
    assert!(signed_by.is_some() && back.signed_by == signed_by);
    drop(ferro);
    assert_eq!(note("other"), Some(older(or)));
    // FERRO 0.43 and earlier forgot who signed it.
    let mut ferro = world.ferro();
    back.signed_by = None;
    back.files = ferro.db.files("other").unwrap();
    ferro.db.record_installed(&back).unwrap();
    drop(ferro);
    assert_eq!(note("other"), Some(older(or)));
    std::fs::remove_dir_all(directory.join("formulas/other")).unwrap();
    sign_registry(&directory, &root, 30).unwrap();
    assert_eq!(note("other"), Some(gone(or)));

    // The same version with another artifact.
    let file = publish_mine(&world, "other", "9.9.9");
    let text = std::fs::read_to_string(&file).unwrap();
    let digest = ferro_testkit::sha256(&ferro_testkit::tool_archive("other", "9.9.9"));
    std::fs::write(&file, text.replace(&digest, &"0".repeat(64))).unwrap();
    sign_registry(&directory, &root, 30).unwrap();
    assert_eq!(note("other"), Some(another(or)));

    // Only a later one: nothing shows who may sign the one installed, pinned or not.
    let later = publish_mine(&world, "other", "10.0.0");
    std::fs::remove_file(&file).unwrap();
    sign_registry(&directory, &root, 30).unwrap();
    let only_later = |unpin: &str| {
        format!(
            "its registry `mine` no longer offers this version, so nothing shows today who may sign it: {unpin}`ferro upgrade other` puts a verified one in place"
        )
    };
    assert_eq!(note("other"), Some(only_later("")));
    world.ferro().pin("other").unwrap();
    assert_eq!(
        note("other"),
        Some(only_later("`ferro unpin other`, then "))
    );
    world.ferro().unpin("other").unwrap();
    assert_eq!(note("tool"), None);

    // Nothing is delegated any more: no other key could have published it.
    let team = "team";
    delegate_registry(&directory, &root, team, None, &[], None, 30).unwrap();
    // Only a later one: it is out of date, and nothing is wrong.
    assert_eq!(note("other"), None);
    std::fs::remove_file(&later).unwrap();
    sign_registry(&directory, &root, 30).unwrap();
    assert_eq!(note("other"), Some(gone("")));
    std::fs::write(&file, text.replace(&digest, &"0".repeat(64))).unwrap();
    sign_registry(&directory, &root, 30).unwrap();
    assert_eq!(note("other"), Some(another("")));
    std::fs::remove_file(&file).unwrap();
    publish_mine(&world, "other", "1.0.0");
    sign_registry(&directory, &root, 30).unwrap();
    assert_eq!(note("other"), Some(older("")));

    // The command it gives remedies.
    let force = InstallOptions {
        force: true,
        ..InstallOptions::default()
    };
    install(&mut world.ferro(), &["mine/other"], force).unwrap();
    let ferro = world.ferro();
    assert_eq!(ferro.installed("other").unwrap().unwrap().version, "1.0.0");
    assert_eq!(note("other"), None);
}

/// The keys of a registry are replaced: what it offers today is asked before the key that
/// signed what is installed.
#[test]
fn an_audit_after_a_rotation_asks_the_registry_first() {
    let world = World::new();
    let (directory, [root, team], [root_public, _]) = delegated_registry(&world);
    for name in ["gone", "later"] {
        publish_mine(&world, name, "1.0.0");
    }
    sign_registry(&directory, &root, 30).unwrap();
    let mut ferro = world.ferro();
    ferro
        .tap_add("mine", directory.to_str().unwrap(), Some(&root_public))
        .unwrap();
    let names = ["gone", "later", "libz", "tool"];
    install(&mut ferro, &names, InstallOptions::default()).unwrap();

    let new = world.dir.path().join("new.key");
    let public = generate_key(&new).unwrap().to_string();
    rotate_registry(&directory, &root, &public).unwrap();
    cosign_rotation(&directory, &new).unwrap();
    for name in ["gone", "later"] {
        std::fs::remove_dir_all(directory.join("formulas").join(name)).unwrap();
    }
    publish_mine(&world, "later", "2.0.0");
    sign_registry(&directory, &new, 30).unwrap();
    sign_delegation(&directory, &team, "team", 30).unwrap();
    let report = ferro.update(Some("mine")).unwrap();
    assert_eq!(report[0].error, None);
    assert_eq!(ferro.db.tap("mine").unwrap().unwrap().key, Some(public));
    let audits = ferro.audit(&names.map(str::to_owned)).unwrap();
    let notes: Vec<&[String]> = audits.iter().map(|audit| &audit.notes[..]).collect();
    assert!(
        notes[0][0].contains("no longer has this package"),
        "{notes:?}"
    );
    assert!(
        notes[1][0].contains("no longer offers this version"),
        "{notes:?}"
    );
    assert!(notes[2].is_empty() && notes[3].is_empty(), "{notes:?}");

    // Without a delegation, an old version is out of date only: the key is what is said.
    delegate_registry(&directory, &new, "team", None, &[], None, 30).unwrap();
    let audits = world.ferro().audit(&["later".to_owned()]).unwrap();
    assert!(
        audits[0].notes[0].contains("no longer trusted with the key"),
        "{audits:?}"
    );
}

/// A version kept beside the one in use can have been published by a key that had no right
/// to, too.
#[test]
fn an_audit_looks_at_the_versions_kept_beside() {
    let world = World::new();
    let (directory, [root, _], [root_public, _]) = delegated_registry(&world);
    let first = directory.join("formulas/tool/tool-1.0.0.toml");
    publish_mine(&world, "tool", "2.0.0");
    sign_registry(&directory, &root, 30).unwrap();
    let mut ferro = world.ferro();
    ferro
        .tap_add("mine", directory.to_str().unwrap(), Some(&root_public))
        .unwrap();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let plan = ferro.plan_side_by_side("tool@1.0.0").unwrap();
    ferro.install_side_by_side(&plan, &mut Silent).unwrap();
    drop(ferro);
    let notes = || world.ferro().audit(&[]).unwrap().remove(0).notes;
    assert_eq!(notes(), [""; 0]);
    std::fs::remove_file(first).unwrap();
    sign_registry(&directory, &root, 30).unwrap();
    assert_eq!(
        notes(),
        [
            "1.0.0, kept beside it: its registry `mine` no longer offers this version, so nothing shows today who may sign it: `ferro uninstall tool@1.0.0` removes it"
        ]
    );
    // Nothing is delegated: an old version is one that was kept, and that is all.
    delegate_registry(&directory, &root, "team", None, &[], None, 30).unwrap();
    assert_eq!(notes(), [""; 0]);
}

/// A bundle can hold formulas, and say they are from a signed registry: nothing is
/// credited to the keys of that registry but what it has.
#[test]
fn a_bundle_does_not_borrow_the_keys_of_a_registry() {
    let world = World::new();
    let (directory, _, [root_public, _]) = delegated_registry(&world);
    let mut ferro = world.ferro();
    ferro
        .tap_add("mine", directory.to_str().unwrap(), Some(&root_public))
        .unwrap();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let mut bundle = ferro.bundle_export().unwrap();
    ferro.uninstall("tool", false).unwrap();

    // The formula of the registry, held by the bundle: signed by its keys.
    let held = |name: &str, version: &str| {
        ferro_formula::parse(&served_formula(&world, name, version), name).unwrap()
    };
    let hold = |bundle: &mut Bundle, formula: &Formula| {
        bundle.packages[0].formula = Some(ferro_formula::to_toml(formula));
        bundle.packages[0].formula_sha256 = bundle::formula_digest(formula);
    };
    let own = directory.join("formulas/tool/tool-1.0.0.toml");
    hold(&mut bundle, &ferro_formula::load(&own).unwrap());
    ferro.bundle_sync(&bundle, false, &mut Silent).unwrap();
    let signed_by = |ferro: &Ferro| ferro.installed("tool").unwrap().unwrap().signed_by;
    assert_eq!(signed_by(&ferro), Some(root_public));
    ferro.uninstall("tool", false).unwrap();

    // One of its own.
    hold(&mut bundle, &held("tool", "7.0.0"));
    "7.0.0".clone_into(&mut bundle.packages[0].version);
    ferro.bundle_sync(&bundle, false, &mut Silent).unwrap();
    assert_eq!(signed_by(&ferro), None);
    ferro.uninstall("tool", false).unwrap();

    // One of another package, or version, than it says.
    for (name, version) in [("other", "7.0.0"), ("tool", "8.0.0")] {
        hold(&mut bundle, &held(name, version));
        let error = ferro
            .bundle_sync(&bundle, false, &mut Silent)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(&format!("is that of {name} {version}")),
            "{error}"
        );
    }
}

#[test]
fn a_bundle_that_is_not_installed_leaves_the_pins() {
    let world = World::new();
    world.publish("app", "2.0.0", &[]);
    world.publish("lint", "2.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app", "lint"], InstallOptions::default()).unwrap();
    let bundle = ferro.bundle_export().unwrap();
    for name in ["app", "lint"] {
        ferro.uninstall(name, false).unwrap();
        world.publish(name, "1.0.0", &[]);
    }
    drop(ferro);
    let mut ferro = world.ferro();
    install(
        &mut ferro,
        &["app@1.0.0", "lint@1.0.0"],
        InstallOptions::default(),
    )
    .unwrap();
    ferro.pin("app").unwrap();
    ferro.pin("lint").unwrap();
    let pins = |ferro: &Ferro| {
        let pins = ferro.pins().unwrap().into_iter();
        pins.map(|(name, version, _)| (name, version))
            .collect::<Vec<_>>()
    };
    let before = pins(&ferro);
    assert_eq!(before.len(), 2);

    // Neither when it cannot be planned, nor when it cannot be downloaded.
    let mut other = bundle.clone();
    other.packages[1].formula_sha256 = "0".repeat(64);
    ferro.bundle_sync(&other, false, &mut Silent).unwrap_err();
    assert_eq!(pins(&ferro), before);
    let cache = ferro.paths().cache();
    std::fs::remove_dir_all(&cache).unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    world.server.serve("/lint-2.0.0.tar.gz", "something else");
    ferro.bundle_sync(&bundle, false, &mut Silent).unwrap_err();
    // What was done before that is done.
    let same = |(name, version): &(String, String)| {
        ferro.installed(name).unwrap().unwrap().version == *version
    };
    let kept: Vec<_> = before.into_iter().filter(same).collect();
    assert_eq!(pins(&ferro), kept);
    assert_eq!(kept.last().unwrap().0, "lint");

    // Those that changed are no longer held at what they were.
    world.publish("lint", "2.0.0", &[]);
    let synced = ferro.bundle_sync(&bundle, false, &mut Silent).unwrap();
    assert_eq!(synced.unpinned.last().unwrap(), "lint");
    assert_eq!(pins(&ferro), []);
}

#[test]
fn profiles_are_saved_made_current_and_removed() {
    let world = World::new();
    world.publish("app", "1.0.0", &[]);
    world.publish("lint", "1.0.0", &[]);
    world.publish("db", "1.0.0", &[]);
    let mut ferro = world.ferro();
    assert!(ferro.profiles().unwrap().is_empty());
    assert_eq!(ferro.active_profile(), None);

    // Two environments: work (app and lint), then home (db).
    install(&mut ferro, &["app", "lint"], InstallOptions::default()).unwrap();
    let (file, work) = ferro.profile_save("work").unwrap();
    assert!(file.ends_with("profiles/work.toml"));
    assert_eq!(work.packages.len(), 2);
    let work_ref = ProfileRef::Named("work".to_owned());
    ferro
        .bundle_sync(&ferro.profile(&work_ref).unwrap(), true, &mut Silent)
        .unwrap();
    ferro.uninstall("app", false).unwrap();
    ferro.uninstall("lint", false).unwrap();
    install(&mut ferro, &["db"], InstallOptions::default()).unwrap();
    ferro.profile_save("home").unwrap();
    assert!(matches!(
        ferro.profile_save("Bad Name"),
        Err(Error::Name(_))
    ));

    // Back to work: its packages installed, db removed (pruned).
    let bundle = ferro.profile(&work_ref).unwrap();
    let synced = ferro.bundle_sync(&bundle, true, &mut Silent).unwrap();
    assert_eq!(synced.removed, ["db"]);
    ferro.set_active_profile(&work_ref).unwrap();
    let names: Vec<_> = ferro.list().unwrap().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["app", "lint"]);
    assert!(ferro.bundle_diff(&bundle).unwrap().is_empty());
    let profiles = ferro.profiles().unwrap();
    let listed: Vec<_> = profiles
        .iter()
        .map(|p| (p.name.as_str(), p.packages, p.active))
        .collect();
    assert_eq!(listed, [("home", 1, false), ("work", 2, true)]);
    assert_eq!(ferro.active_profile(), Some(work_ref.clone()));

    // Unknown, then removed (the active one is forgotten with it).
    assert!(matches!(
        ferro.profile(&ProfileRef::Named("nope".to_owned())),
        Err(Error::UnknownProfile(_))
    ));
    ferro.profile_remove("work").unwrap();
    assert_eq!(ferro.active_profile(), None);
    assert_eq!(ferro.profiles().unwrap().len(), 1);
    // The packages stay.
    assert_eq!(ferro.list().unwrap().len(), 2);
}

#[test]
fn a_project_profile_is_the_nearest_ferrofile() {
    let world = World::new();
    let project = world.dir.path().join("project");
    let deep = project.join("src/module");
    std::fs::create_dir_all(&deep).unwrap();
    assert!(matches!(
        project_profile(&deep),
        Err(Error::NoProjectProfile(_))
    ));
    std::fs::write(project.join(BUNDLE_FILE), "schema = 1\n").unwrap();
    let found = project_profile(&deep).unwrap();
    assert_eq!(found, project.canonicalize().unwrap().join(BUNDLE_FILE));
    let ferro = world.ferro();
    let profile = ProfileRef::Project(found.clone());
    ferro.set_active_profile(&profile).unwrap();
    assert_eq!(ferro.active_profile(), Some(profile));
}

#[test]
fn versions_side_by_side_are_installed_switched_and_removed() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("tool", "2.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    assert_eq!(ferro.installed("tool").unwrap().unwrap().version, "2.0.0");
    assert!(matches!(
        ferro.plan_side_by_side("tool"),
        Err(Error::NoVersion(_))
    ));
    let plan = ferro.plan_side_by_side("tool@1.0.0").unwrap();
    assert!(!plan.steps[0].build);
    let kept = ferro.install_side_by_side(&plan, &mut Silent).unwrap();
    assert_eq!(kept.bins, ["tool@1.0.0"]);
    let (active, others) = ferro.versions("tool").unwrap();
    assert_eq!(active.unwrap().version, "2.0.0");
    assert_eq!(others.len(), 1);
    // The kept version's artifact stays in the cache; doctor sees both.
    let labels: Vec<_> = ferro
        .cache_entries()
        .unwrap()
        .into_iter()
        .filter_map(|e| e.package)
        .collect();
    assert_eq!(labels.len(), 2, "{labels:?}");
    let packages = ferro
        .doctor()
        .into_iter()
        .find(|c| c.name == "packages")
        .unwrap();
    assert!(
        packages.detail.contains("1 version(s) kept"),
        "{}",
        packages.detail
    );

    // The package cannot be uninstalled while a version is kept beside it.
    assert!(matches!(
        ferro.uninstall("tool", false),
        Err(Error::KeptVersions { .. })
    ));
    // Pinned: no switch.
    ferro.pin("tool").unwrap();
    assert!(matches!(
        ferro.switch("tool", "1.0.0"),
        Err(Error::Pinned { .. })
    ));
    ferro.unpin("tool").unwrap();
    let (active, now_kept) = ferro.switch("tool", "1.0.0").unwrap();
    assert_eq!(
        (active.version.as_str(), now_kept.version.as_str()),
        ("1.0.0", "2.0.0")
    );
    // A bundle holds the active version only.
    let bundle = ferro.bundle_export().unwrap();
    assert_eq!(bundle.packages[0].version, "1.0.0");

    // Rollback skips what changed kept versions, and refuses to undo it by number.
    let switch_id = ferro.history(1).unwrap()[0].id;
    assert!(matches!(
        ferro.plan_rollback(Some(switch_id)),
        Err(Error::NotUndoable { .. })
    ));
    // Without a number, what goes back is said, and nothing before it is undone in its place.
    let said = ferro.plan_rollback(None).unwrap_err().to_string();
    assert!(said.contains("`ferro switch tool 2.0.0`"), "{said}");
    assert!(said.contains("`ferro rollback 1`"), "{said}");
    assert!(matches!(
        ferro.plan_rollback(Some(1)),
        Err(Error::ChangedSince { id: 1, .. })
    ));

    ferro.remove_kept("tool", "2.0.0").unwrap();
    assert!(ferro.versions("tool").unwrap().1.is_empty());
    ferro.uninstall("tool", false).unwrap();
}

#[test]
fn a_version_side_by_side_can_be_built_from_source() {
    let world = World::new();
    for version in ["1.0.0", "2.0.0"] {
        ferro_testkit::publish_source_tool(
            &world.server,
            &world.paths().registries(),
            "test",
            "maker",
            version,
        );
    }
    let mut ferro = world.ferro();
    accept_builds_here(&mut ferro);
    install(&mut ferro, &["maker"], InstallOptions::default()).unwrap();
    let plan = ferro.plan_side_by_side("maker@1.0.0").unwrap();
    assert!(plan.steps[0].build, "no binary: built from source");
    let kept = ferro.install_side_by_side(&plan, &mut Silent).unwrap();
    assert!(kept.built);
    assert_eq!(kept.bins, ["maker@1.0.0"]);
    let run = |command: &str| {
        let output = ferro_testkit::output(&world.paths().bin().join(command));
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    assert_eq!(run("maker"), "maker 2.0.0 built");
    assert_eq!(run("maker@1.0.0"), "maker 1.0.0 built");
    // Builds turned off: refused when planned.
    ferro.set_config("build.enabled", "false").unwrap();
    ferro.remove_kept("maker", "1.0.0").unwrap();
    assert!(matches!(
        ferro.plan_side_by_side("maker@1.0.0"),
        Err(Error::BuildsDisabled { .. })
    ));
}

// ----- Build attestations ---------------------------------------------------------

/// A real package of npm and its real attestations (sigstore-js 5.0.1).
const NPM_TARBALL: &[u8] = include_bytes!("../../ferro-attest/tests/fixtures/sigstore-5.0.1.tgz");
const NPM_ATTESTATIONS: &str =
    include_str!("../../ferro-attest/tests/fixtures/npm-sigstore-5.0.1.json");

/// Publishes that package, its formula declaring `repository`, and `attestations`
/// where its formula says they are.
fn publish_attested(world: &World, repository: &str, attestations: &str) {
    let url = world
        .server
        .serve("/sigstore-5.0.1.tgz", NPM_TARBALL.to_vec());
    let place = world.server.serve(
        "/sigstore-5.0.1.attestations.json",
        attestations.as_bytes().to_vec(),
    );
    let digest = ferro_testkit::sha256(NPM_TARBALL);
    let mut formula = format!(
        "schema = 1\n\n[package]\nname = \"sigstore\"\nversion = \"5.0.1\"\ndescription = \"Sigstore for JavaScript\"\nhomepage = \"https://example.org/sigstore\"\nrepository = \"{repository}\"\nlicense = \"Apache-2.0\"\n\n[platform]\nos = [\"macos\", \"linux\"]\narch = [\"x86_64\", \"aarch64\"]\n"
    );
    for os in ["macos", "linux"] {
        for arch in ["x86_64", "aarch64"] {
            formula.push_str(&format!(
                "\n[[binary]]\nos = \"{os}\"\narch = \"{arch}\"\nurl = \"{url}\"\nsha256 = \"{digest}\"\nstrip_components = 1\nattestation = \"{place}\"\n"
            ));
        }
    }
    formula.push_str("\n[install]\nbin = [\"dist/index.js\"]\n");
    let directory = world.paths().registries().join("test/formulas/sigstore");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("sigstore-5.0.1.toml"), formula).unwrap();
}

#[test]
fn an_attested_artifact_records_who_built_it() {
    let world = World::new();
    publish_attested(
        &world,
        "https://github.com/sigstore/sigstore-js",
        NPM_ATTESTATIONS,
    );
    let mut ferro = world.ferro();
    install(&mut ferro, &["sigstore"], InstallOptions::default()).unwrap();
    let audit = &ferro.audit(&["sigstore".to_owned()]).unwrap()[0];
    let attestation = audit.provenance.attestation.as_ref().expect("attested");
    assert_eq!(
        attestation.repository.as_deref(),
        Some("https://github.com/sigstore/sigstore-js")
    );
    assert_eq!(attestation.commit.as_ref().map(String::len), Some(40));
    assert_eq!(
        attestation.predicate.as_deref(),
        Some("https://slsa.dev/provenance/v1")
    );
}

#[test]
fn an_attestation_of_another_repository_is_refused() {
    let world = World::new();
    publish_attested(&world, "https://github.com/someone/else", NPM_ATTESTATIONS);
    let mut ferro = world.ferro();
    let error = install(&mut ferro, &["sigstore"], InstallOptions::default()).unwrap_err();
    assert!(
        matches!(&error, Error::Attestation { problem, .. } if problem.contains("sigstore/sigstore-js")),
        "{error}"
    );
    assert!(ferro.db.installed("sigstore").unwrap().is_none());
}

/// The signed statement, replaced by another one: its signature no longer holds.
fn false_attestations() -> String {
    let mut document: serde_json::Value = serde_json::from_str(NPM_ATTESTATIONS).unwrap();
    for attestation in document["attestations"].as_array_mut().unwrap() {
        attestation["bundle"]["dsseEnvelope"]["payload"] =
            serde_json::Value::String("eyJfdHlwZSI6ImZvcmdlZCJ9".to_owned());
    }
    document.to_string()
}

#[test]
fn a_false_attestation_is_refused_even_when_only_checked() {
    let world = World::new();
    publish_attested(
        &world,
        "https://github.com/sigstore/sigstore-js",
        &false_attestations(),
    );
    let mut ferro = world.ferro();
    let error = install(&mut ferro, &["sigstore"], InstallOptions::default()).unwrap_err();
    assert!(matches!(error, Error::Attestation { .. }), "{error}");
    assert!(ferro.db.installed("sigstore").unwrap().is_none());

    // Not looked for: installed, nothing attested, the attestation not even fetched.
    ferro.set_config("security.attestations", "off").unwrap();
    install(&mut ferro, &["sigstore"], InstallOptions::default()).unwrap();
    let audit = &ferro.audit(&["sigstore".to_owned()]).unwrap()[0];
    assert_eq!(audit.provenance.attestation, None);
    assert_eq!(world.server.hits("/sigstore-5.0.1.attestations.json"), 1);
}

/// A bundle that is stopped takes back the registry it brought, unless something came from it.
#[test]
fn a_bundle_stopped_by_a_false_attestation_leaves_no_registry() {
    let world = World::new();
    publish_attested(
        &world,
        "https://github.com/sigstore/sigstore-js",
        &false_attestations(),
    );
    world.publish("app", "1.0.0", &[]);
    let root = world.dir.path();
    let source = root.join("source");
    std::fs::rename(world.paths().registries().join("test"), &source).unwrap();
    let source = source.display().to_string();
    let mut here = world.ferro();
    here.set_config("security.attestations", "off").unwrap();
    here.tap_add("other", &source, None).unwrap();
    let options = InstallOptions::default();
    install(&mut here, &["app", "sigstore"], options).unwrap();
    let all = here.bundle_export().unwrap();
    let mut only = all.clone();
    only.packages.retain(|p| p.name == "sigstore");
    let mut there = Ferro::open(Paths::at(root.join("there"))).unwrap();
    there.set_config("homebrew.enabled", "false").unwrap();
    let named = |ferro: &Ferro| {
        let taps = ferro.taps().unwrap();
        taps.iter().any(|tap| tap.tap.name == "other")
    };

    let error = there.bundle_sync(&only, false, &mut Silent).unwrap_err();
    assert!(matches!(error, Error::Attestation { .. }), "{error}");
    assert!(!named(&there) && !there.registries.has("other"));
    // The same when the registry was added first, to show the plan.
    let added = there.bundle_add_taps(&only).unwrap();
    assert!(named(&there));
    there.bundle_sync(&only, false, &mut Silent).unwrap_err();
    assert_eq!(there.bundle_drop_taps(&added), ["other"]);
    assert!(!named(&there));
    // Refused before anything is installed, with others too.
    let error = there.bundle_sync(&all, false, &mut Silent).unwrap_err();
    assert!(matches!(error, Error::Attestation { .. }), "{error}");
    assert!(there.installed("app").unwrap().is_none() && !named(&there));

    // One that was here before the bundle is not its own.
    there.tap_add("other", &source, None).unwrap();
    there.bundle_sync(&only, false, &mut Silent).unwrap_err();
    assert!(named(&there));

    // The second registry of a bundle cannot be had: neither stays.
    let mut two = all;
    let mut second = two.taps[0].clone();
    second.name = "second".to_owned();
    second.source = root.join("nowhere").display().to_string();
    two.taps.push(second);
    let mut empty = Ferro::open(Paths::at(root.join("empty"))).unwrap();
    empty.set_config("homebrew.enabled", "false").unwrap();
    empty.bundle_add_taps(&two).unwrap_err();
    assert!(!named(&empty));
}

/// What was installed before the bundle was stopped needs the registry it comes from.
#[test]
fn a_bundle_stopped_after_a_package_leaves_its_registry() {
    let world = World::new();
    for name in ["atool", "btool"] {
        world.publish(name, "1.0.0", &[]);
    }
    let root = world.dir.path();
    let source = root.join("source");
    std::fs::rename(world.paths().registries().join("test"), &source).unwrap();
    let mut here = world.ferro();
    here.tap_add("other", &source.display().to_string(), None)
        .unwrap();
    install(&mut here, &["atool", "btool"], InstallOptions::default()).unwrap();
    let bundle = here.bundle_export().unwrap();
    let mut there = Ferro::open(Paths::at(root.join("there"))).unwrap();
    there.set_config("homebrew.enabled", "false").unwrap();
    let in_the_way = there.paths().packages().join("btool");
    std::fs::create_dir_all(in_the_way.parent().unwrap()).unwrap();
    std::fs::write(&in_the_way, "").unwrap();
    there.bundle_sync(&bundle, false, &mut Silent).unwrap_err();
    let is_here = |name: &str| there.installed(name).unwrap().is_some();
    assert!(is_here("atool") && !is_here("btool"));
    assert!(there.registries.has("other"));
    assert!(
        there
            .taps()
            .unwrap()
            .iter()
            .any(|tap| tap.tap.name == "other")
    );
}

#[test]
fn required_attestations_refuse_artifacts_without_one() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    ferro
        .set_config("security.attestations", "required")
        .unwrap();
    let error = install(&mut ferro, &["tool"], InstallOptions::default()).unwrap_err();
    assert!(matches!(error, Error::NotAttested { .. }), "{error}");
    let setting = "and security.attestations is `required`";
    assert!(error.to_string().ends_with(setting), "{error}");
    assert!(ferro.db.installed("tool").unwrap().is_none());
    // A policy that asks for them is named, not the setting.
    ferro.set_config("security.attestations", "off").unwrap();
    let rule = Policy::parse("[security]\nrequire_attestation = true\n", "test").unwrap();
    ferro.policy_apply(&rule).unwrap();
    let error = install(&mut ferro, &["tool"], InstallOptions::default()).unwrap_err();
    let policy = format!(
        "and the policy {} requires one",
        ferro.policy_file().display()
    );
    assert!(error.to_string().ends_with(&policy), "{error}");
    ferro.policy_clear().unwrap();
    // Checked only where published (the default): installed, not attested.
    ferro.set_config("security.attestations", "check").unwrap();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    assert_eq!(ferro.audit(&[]).unwrap()[0].provenance.attestation, None);
}

#[test]
fn a_required_attestation_is_verified_before_a_rollback_changes_anything() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    world.publish("tool", "2.0.0", &[]);
    drop(ferro);
    let mut ferro = world.ferro();
    // One command: the upgrade, then another package.
    ferro.start_batch();
    let plan = ferro.plan_upgrade(&["tool".to_owned()]).unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    install(&mut ferro, &["other"], InstallOptions::default()).unwrap();
    ferro.end_batch();
    let rule = Policy::parse("[security]\nrequire_attestation = true\n", "test").unwrap();
    ferro.policy_apply(&rule).unwrap();

    let versions = |ferro: &Ferro| {
        let version = |name: &str| ferro.db.installed(name).unwrap().map(|p| p.version);
        (version("tool"), version("other"))
    };
    let both = (Some("2.0.0".to_owned()), Some("1.0.0".to_owned()));
    // The package that would go first is still there: all is verified before.
    let error = ferro.rollback_batch(None, false, &mut Silent).unwrap_err();
    assert!(matches!(error, Error::NotAttested { .. }), "{error}");
    assert_eq!(versions(&ferro), both);
    let upgraded = ferro.plan_rollback_batch(None).unwrap();
    let upgraded = upgraded.iter().find(|r| r.target.package == "tool");
    let error = ferro.rollback(upgraded.unwrap(), &mut Silent).unwrap_err();
    assert!(matches!(error, Error::NotAttested { .. }), "{error}");
    assert_eq!(versions(&ferro), both);
}

#[test]
fn a_version_kept_without_a_required_attestation_does_not_become_the_active_one() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("tool", "2.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    beside(&mut ferro, "tool@1.0.0");
    let rule = Policy::parse("[security]\nrequire_attestation = true\n", "test").unwrap();
    ferro.policy_apply(&rule).unwrap();
    let error = ferro.switch("tool", "1.0.0").unwrap_err();
    assert!(matches!(error, Error::NotActive { .. }), "{error}");
    let reason = "it was installed without a verified build attestation";
    assert!(error.to_string().contains(reason), "{error}");
    assert_eq!(
        ferro.db.installed("tool").unwrap().unwrap().version,
        "2.0.0"
    );
}

#[test]
fn a_rollback_records_the_attestation_it_verified() {
    let world = World::new();
    publish_attested(
        &world,
        "https://github.com/sigstore/sigstore-js",
        NPM_ATTESTATIONS,
    );
    let mut ferro = world.ferro();
    let rule = Policy::parse("[security]\nrequire_attestation = true\n", "test").unwrap();
    ferro.policy_apply(&rule).unwrap();
    install(&mut ferro, &["sigstore"], InstallOptions::default()).unwrap();
    ferro.uninstall("sigstore", false).unwrap();
    let removal = ferro.plan_rollback(None).unwrap();
    ferro.rollback(&removal, &mut Silent).unwrap();
    assert!(
        ferro
            .db
            .installed("sigstore")
            .unwrap()
            .unwrap()
            .attestation
            .is_some()
    );
}

/// What it puts back is in the cache: it works without a network, and does not wait for one.
#[test]
fn a_rollback_asks_nobody_for_attestations_that_are_not_required() {
    let world = World::new();
    let place = world.server.refuse("/attestation.json", 404);
    let publish = |name: &str, version: &str| {
        let file = world.publish(name, version, &[]);
        let formula = std::fs::read_to_string(&file).unwrap();
        let strip = "strip_components = 1\n";
        let formula = formula.replace(strip, &format!("{strip}attestation = \"{place}\"\n"));
        std::fs::write(&file, formula).unwrap();
    };
    publish("one", "1.0.0");
    publish("two", "1.0.0");
    let mut ferro = world.ferro();
    install(&mut ferro, &["one", "two"], InstallOptions::default()).unwrap();
    publish("one", "2.0.0");
    publish("two", "2.0.0");
    drop(ferro);
    let mut ferro = world.ferro();
    ferro.start_batch();
    let plan = ferro.plan_upgrade(&[]).unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    ferro.end_batch();
    assert_eq!(world.server.hits("/attestation.json"), 4);
    let undone = ferro.rollback_batch(None, false, &mut Silent).unwrap();
    let versions: Vec<_> = undone.into_iter().flatten().map(|p| p.version).collect();
    assert_eq!(versions, ["1.0.0", "1.0.0"]);
    assert_eq!(world.server.hits("/attestation.json"), 4);

    // One that was fetched once is verified again, and recorded.
    publish_attested(
        &world,
        "https://github.com/sigstore/sigstore-js",
        NPM_ATTESTATIONS,
    );
    drop(ferro);
    let mut ferro = world.ferro();
    install(&mut ferro, &["sigstore"], InstallOptions::default()).unwrap();
    ferro.uninstall("sigstore", false).unwrap();
    let removal = ferro.plan_rollback(None).unwrap();
    ferro.rollback(&removal, &mut Silent).unwrap();
    let back = ferro.db.installed("sigstore").unwrap().unwrap();
    assert!(back.attestation.is_some());
    assert_eq!(world.server.hits("/sigstore-5.0.1.attestations.json"), 1);
}

#[test]
fn a_deep_audit_finds_a_change_hidden_in_the_database_too() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let audit = &ferro.audit_deep(&[], &mut Silent).unwrap()[0];
    assert_eq!(audit.status, Status::Ok, "{audit:?}");
    assert!(
        audit
            .notes
            .iter()
            .any(|n| n.contains("artifact of its registry"))
    );

    // A file changed, and its digest in the database with it: the plain audit sees
    // nothing, the deep one sees both.
    let directory = ferro.paths().package_dir("tool", "1.0.0");
    let mut package = ferro.db.installed("tool").unwrap().unwrap();
    let mut files = ferro.db.files("tool").unwrap();
    let changed = files[0].path.clone();
    std::fs::write(directory.join(&changed), "#!/bin/sh\necho hidden\n").unwrap();
    files[0].digest = ferro_testkit::sha256(b"#!/bin/sh\necho hidden\n");
    package.files = files;
    ferro.db.record_installed(&package).unwrap();
    assert_eq!(ferro.audit(&[]).unwrap()[0].status, Status::Ok);
    let audit = &ferro.audit_deep(&["tool".to_owned()], &mut Silent).unwrap()[0];
    assert_eq!(audit.status, Status::Failure);
    assert_eq!(audit.changed, [changed]);
    assert!(
        audit.notes[0].contains("database does not match"),
        "{:?}",
        audit.notes
    );
}

// ----- Intelligence: why, explain, doctor --fix -------------------------------------------

#[test]
fn why_tells_what_needs_a_package_and_what_its_removal_breaks() {
    let world = World::new();
    world.publish("openssl", "3.0.0", &[]);
    world.publish("curl", "8.0.0", &["openssl"]);
    world.publish("git", "2.0.0", &["curl"]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["git"], InstallOptions::default()).unwrap();

    let why = ferro.why("openssl").unwrap();
    assert!(!why.explicit);
    assert_eq!(why.needed_by, ["curl"]);
    assert_eq!(why.chains, [vec!["git", "curl", "openssl"]]);
    assert_eq!(why.roots, ["git"]);
    assert_eq!(why.impacted, ["curl", "git"]);
    assert!(why.transaction.is_some());
    let git = ferro.why("git").unwrap();
    assert!(git.explicit && git.needed_by.is_empty() && git.impacted.is_empty());
    assert_eq!(git.dependencies, ["curl"]);

    let tree = ferro.why_tree("git", false).unwrap();
    assert_eq!(tree.children[0].name, "curl");
    assert_eq!(tree.children[0].children[0].name, "openssl");
    let reverse = ferro.why_tree("openssl", true).unwrap();
    assert_eq!(reverse.children[0].name, "curl");
    assert_eq!(reverse.children[0].children[0].name, "git");
    assert!(ferro.why("nope").is_err());

    // The audit says the same. Not of the Homebrew of this machine, and to nobody.
    ferro.set_config("homebrew.enabled", "false").unwrap();
    let nobody = "http://127.0.0.1:9";
    ferro.set_config("security.advisories", nobody).unwrap();
    let report = ferro.vulnerabilities(&["curl".to_owned()]).unwrap();
    let told: Vec<_> = report
        .packages
        .iter()
        .map(|p| (&*p.name, &p.needed_by, &p.because))
        .collect();
    let curl = ferro.why("curl").unwrap();
    let expected = [
        ("curl", &curl.needed_by, &curl.chains[0]),
        ("openssl", &why.needed_by, &why.chains[0]),
    ];
    assert_eq!(told, expected);
}

#[test]
fn explain_gives_the_reason_of_every_step_and_changes_nothing() {
    let world = World::new();
    world.publish("library", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["library"]);
    let mut ferro = world.ferro();
    let plan = ferro
        .plan_install(&targets(&["app"]), InstallOptions::default())
        .unwrap();
    let explanation = ferro.explain_plan(&plan);
    assert_eq!(explanation.action, "install");
    let library = &explanation.steps[0];
    assert_eq!(
        (library.package.as_str(), library.why.as_str()),
        ("library", "needed by app")
    );
    assert_eq!(explanation.steps[1].why, "asked for");
    let actions = explanation.steps[1].actions.join("\n");
    assert!(actions.contains("SHA-256"), "{actions}");
    assert!(actions.contains("unsigned"), "{actions}");
    assert!(actions.contains("its commands linked"), "{actions}");
    assert!(ferro.db.all_installed().unwrap().is_empty());

    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    let removal = ferro
        .explain_uninstall(&["library".to_owned()], false)
        .unwrap();
    assert!(removal.steps[0].actions[0].starts_with("refused: needed by app"));
    let removal = ferro.explain_uninstall(&["app".to_owned()], false).unwrap();
    assert!(
        removal.notes[0].contains("nothing will need library"),
        "{:?}",
        removal.notes
    );
}

#[test]
fn doctor_finds_problems_around_ferro_and_fixes_them_when_asked() {
    let _services = no_service_written();
    let world = World::new();
    world.publish("library", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["library"]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    let find =
        |checks: &[Check], name: &str| checks.iter().find(|c| c.name == name).cloned().unwrap();
    let healthy = ferro.doctor();
    for name in [
        "dependencies",
        "permissions",
        "leftovers",
        "unmanaged",
        "architecture",
    ] {
        assert_eq!(find(&healthy, name).status, Status::Ok, "{name}");
    }

    // A dependency removed by force, a leftover, a file of someone else in
    // bin/, a directory others can write.
    ferro.uninstall("library", true).unwrap();
    std::fs::create_dir_all(ferro.paths().package_dir("ghost", "1.0")).unwrap();
    std::fs::write(ferro.paths().bin().join("mine"), "#!/bin/sh\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(ferro.paths().bin(), std::fs::Permissions::from_mode(0o777))
            .unwrap();
    }
    let checks = ferro.doctor();
    let dependencies = find(&checks, "dependencies");
    assert_eq!(dependencies.status, Status::Failure);
    assert_eq!(
        dependencies.action,
        Some(Fix::InstallMissing(vec!["library".to_owned()]))
    );
    assert!(find(&checks, "leftovers").action.is_some());
    assert!(find(&checks, "permissions").action.is_some());
    let unmanaged = find(&checks, "unmanaged");
    assert_eq!(unmanaged.status, Status::Warning);
    assert!(
        unmanaged.action.is_none(),
        "a file of someone else is never removed"
    );

    for fix in checks.iter().filter_map(|c| c.action.clone()) {
        ferro.apply_fix(&fix, false, &mut Silent).unwrap();
    }
    let after = ferro.doctor();
    for name in ["dependencies", "permissions", "leftovers"] {
        assert_eq!(
            find(&after, name).status,
            Status::Ok,
            "{name}: {:?}",
            find(&after, name)
        );
    }
    assert!(ferro.paths().bin().join("mine").exists());
    assert!(!ferro.paths().packages().join("ghost").exists());
}

/// While someone is asked, another command can end.
#[test]
fn a_plan_that_is_not_true_any_more_is_not_done() {
    let world = World::new();
    world.publish("library", "1.0.0", &[]);
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["library", "tool"], InstallOptions::default()).unwrap();
    world.publish("tool", "2.0.0", &[]);
    world.publish("app", "1.0.0", &["library"]);
    drop(ferro);
    let mut ferro = world.ferro();
    let outdated = |done: Result<Vec<InstalledPackage>, Error>, of: &str| {
        assert!(matches!(done, Err(Error::Outdated(name)) if name == of));
    };

    let app = [Target::parse("app").unwrap()];
    let app = ferro.plan_install(&app, InstallOptions::default()).unwrap();
    let upgrade = ferro.plan_upgrade(&["tool".to_owned()]).unwrap();
    let back = ferro.plan_rollback_package("tool").unwrap();
    ferro.uninstall("library", false).unwrap();
    outdated(ferro.install(&app, &mut Silent), "library");

    world.publish("tool", "3.0.0", &[]);
    drop(ferro);
    let mut ferro = world.ferro();
    let newer = ferro.plan_upgrade(&["tool".to_owned()]).unwrap();
    ferro.install(&newer, &mut Silent).unwrap();
    outdated(ferro.install(&upgrade, &mut Silent), "tool");
    ferro.rollback(&back, &mut Silent).unwrap_err();
    assert_eq!(ferro.installed("tool").unwrap().unwrap().version, "3.0.0");
    // Done already by the other one.
    let after = ferro.plan_upgrade(&["tool".to_owned()]).unwrap();
    assert!(after.steps.is_empty());
}

#[test]
fn a_rollback_does_not_leave_a_version_without_its_package() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("tool", "2.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    beside(&mut ferro, "tool@1.0.0");
    let back = ferro.plan_rollback(None).unwrap();
    assert!(matches!(
        ferro.rollback(&back, &mut Silent),
        Err(Error::KeptVersions { .. })
    ));
    assert_eq!(ferro.installed("tool").unwrap().unwrap().version, "2.0.0");
}

// ----- Recovery: rollback by package and by command, snapshots, clean -----------------------

#[test]
fn rollback_undoes_a_package_or_a_whole_command() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    world.publish("third", "1.0.0", &[]);
    let mut ferro = world.ferro();
    ferro.start_batch();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    ferro.end_batch();
    // One command, two packages: one batch.
    ferro.start_batch();
    install(&mut ferro, &["other", "third"], InstallOptions::default()).unwrap();
    ferro.end_batch();

    let plans = ferro.plan_rollback_batch(None).unwrap();
    let mut names: Vec<&str> = plans.iter().map(|r| r.target.package.as_str()).collect();
    names.sort();
    assert_eq!(names, ["other", "third"]);
    // A command that is not the last one is known by one of its operations.
    let first = ferro.history(3).unwrap()[2].id;
    let named = |id| ferro.plan_rollback_batch(Some(id)).unwrap();
    assert_eq!(named(first)[0].target.package, "tool");
    assert_eq!(named(plans[1].target.id).len(), 2);
    ferro.start_batch();
    ferro.rollback_batch(None, false, &mut Silent).unwrap();
    ferro.end_batch();
    let left: Vec<String> = ferro
        .db
        .all_installed()
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(left, ["tool"]);

    // By package: the last operation of that package, whatever came after.
    let rollback = ferro.plan_rollback_package("tool").unwrap();
    assert_eq!(rollback.target.package, "tool");
    ferro.rollback(&rollback, &mut Silent).unwrap();
    assert!(ferro.db.all_installed().unwrap().is_empty());
    assert!(matches!(
        ferro.plan_rollback_package("tool"),
        Err(Error::NothingToRollBackFor(_))
    ));
}

#[test]
fn a_snapshot_brings_the_environment_back() {
    let world = World::new();
    world.publish("library", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["library"]);
    world.publish("extra", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    ferro.pin("library").unwrap();
    let (name, file, snapshot) = ferro.snapshot_create(Some("work")).unwrap();
    assert_eq!(name, "work");
    assert!(file.is_file());
    assert_eq!(
        snapshot.platform.as_deref(),
        Some(ferro.platform.to_string().as_str())
    );
    assert_eq!(snapshot.ferro.as_deref(), Some(crate::VERSION));
    assert!(matches!(
        ferro.snapshot_create(Some("work")),
        Err(Error::SnapshotExists(_))
    ));
    let (default_name, _, _) = ferro.snapshot_create(None).unwrap();
    assert!(default_name.starts_with("snapshot-"));
    assert_eq!(ferro.snapshots().unwrap().len(), 2);

    // The environment drifts, the snapshot brings it back.
    ferro.unpin("library").unwrap();
    ferro.uninstall("app", false).unwrap();
    install(&mut ferro, &["extra"], InstallOptions::default()).unwrap();
    let (_, saved) = ferro.snapshot("work").unwrap();
    let restored = ferro.snapshot_restore(&saved, &mut Silent).unwrap();
    assert!(restored.warnings.is_empty(), "{:?}", restored.warnings);
    let mut names: Vec<String> = ferro
        .db
        .all_installed()
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    names.sort();
    assert_eq!(names, ["app", "library"]);
    assert_eq!(
        ferro.db.pinned("library").unwrap().as_deref(),
        Some("1.0.0")
    );

    // Taken elsewhere: said so.
    let mut elsewhere = saved.clone();
    elsewhere.platform = Some("macos aarch64".to_owned());
    if ferro.platform.to_string() != "macos aarch64" {
        let restored = ferro.snapshot_restore(&elsewhere, &mut Silent).unwrap();
        assert!(restored.warnings[0].contains("taken on macos aarch64"));
    }
    ferro.snapshot_remove("work").unwrap();
    assert!(matches!(
        ferro.snapshot("work"),
        Err(Error::UnknownSnapshot(_))
    ));
}

#[test]
fn clean_counts_before_removing_and_keeps_what_is_needed() {
    let world = World::new();
    world.publish("library", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["library"]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    // app goes, its dependency stays behind; a leftover; three snapshots, one kept.
    ferro.uninstall("app", false).unwrap();
    std::fs::write(ferro.paths().tmp().join("txn-99"), vec![0u8; 4096]).unwrap();
    ferro.set_config("snapshots.keep", "1").unwrap();
    for name in ["one", "two", "three"] {
        ferro.snapshot_create(Some(name)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
    }
    let plan = ferro.plan_clean(false).unwrap();
    let kinds: Vec<&str> = plan.items.iter().map(|i| i.kind).collect();
    assert!(
        kinds.contains(&"leftovers") && kinds.contains(&"orphans") && kinds.contains(&"snapshots"),
        "{kinds:?}"
    );
    assert_eq!(
        plan.items
            .iter()
            .find(|i| i.kind == "snapshots")
            .unwrap()
            .count,
        2
    );
    assert!(plan.total() > 4096);
    // Counting removed nothing.
    assert!(ferro.db.installed("library").unwrap().is_some());

    let done = ferro.clean(&plan).unwrap();
    assert!(done.freed >= 4096 && done.left.is_empty());
    assert!(ferro.db.installed("library").unwrap().is_none());
    let left: Vec<String> = ferro
        .snapshots()
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(left, ["three"]);
    assert!(ferro.plan_clean(false).unwrap().is_empty());
}

// ----- Integrity: verify, quarantine ---------------------------------------------------

#[test]
fn verify_says_what_was_expected_and_what_was_found() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool", "other"], InstallOptions::default()).unwrap();
    let report = ferro.verify(&[], false, &mut Silent).unwrap();
    assert_eq!(
        (report.checked, report.verified, report.modified),
        (2, 2, 0)
    );
    assert!(report.intact());

    let directory = ferro.paths().package_dir("tool", "1.0.0");
    let file = ferro.db.files("tool").unwrap()[0].clone();
    std::fs::write(directory.join(&file.path), "#!/bin/sh\necho changed\n").unwrap();
    std::fs::write(directory.join("planted"), "x").unwrap();
    let report = ferro
        .verify(&["tool".to_owned()], false, &mut Silent)
        .unwrap();
    assert!(!report.intact());
    assert_eq!(
        (report.checked, report.modified, report.unexpected),
        (1, 1, 1)
    );
    let tool = &report.packages[0];
    assert_eq!(tool.verdict, "modified");
    let modified = tool.issues.iter().find(|i| i.kind == "modified").unwrap();
    assert_eq!(modified.path, file.path);
    assert_eq!(modified.expected.as_deref(), Some(file.digest.as_str()));
    assert_ne!(modified.actual, modified.expected);

    // A command that no longer leads into its package.
    let link = ferro.paths().bin().join("other");
    std::fs::remove_file(&link).unwrap();
    let report = ferro
        .verify(&["other".to_owned()], false, &mut Silent)
        .unwrap();
    assert!(
        report.packages[0]
            .issues
            .iter()
            .any(|i| i.kind == "command")
    );
}

#[test]
fn a_package_in_quarantine_cannot_run_until_restored_or_reinstalled() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let link = ferro.paths().bin().join("tool");
    let target = std::fs::canonicalize(&link).unwrap();
    let report = ferro
        .verify(&["tool".to_owned()], false, &mut Silent)
        .unwrap();

    let quarantine = ferro.quarantine("tool", "suspicious", &report).unwrap();
    assert_eq!(quarantine.commands, ["tool"]);
    assert!(quarantine.files >= 1);
    assert!(quarantine.report_file.as_ref().unwrap().is_file());
    assert!(std::fs::symlink_metadata(&link).is_err(), "off the PATH");
    assert_eq!(
        std::fs::metadata(&target).unwrap().permissions().mode() & 0o111,
        0
    );
    assert!(matches!(
        ferro.quarantine("tool", "again", &report),
        Err(Error::AlreadyQuarantined(_))
    ));
    // Intact files: noted, not modified; doctor tells it.
    let report = ferro.verify(&[], false, &mut Silent).unwrap();
    assert_eq!(report.packages[0].verdict, "attention");
    assert!(report.packages[0].quarantined);
    assert!(ferro.doctor().iter().any(|c| c.name == "quarantine"));

    let restored = ferro.quarantine_restore("tool").unwrap();
    assert_eq!(restored.commands, ["tool"]);
    assert!(ferro_platform::is_executable(&link));
    assert!(ferro.verify(&[], false, &mut Silent).unwrap().intact());

    // What cannot be recorded changes nothing.
    let reports = ferro.paths().root.join("quarantine");
    std::fs::remove_dir_all(&reports).unwrap();
    std::fs::write(&reports, "a file").unwrap();
    let report = ferro.verify(&[], false, &mut Silent).unwrap();
    ferro.quarantine("tool", "suspicious", &report).unwrap_err();
    assert!(ferro_platform::is_executable(&link));
    std::fs::remove_file(&reports).unwrap();

    // Installing it again ends a quarantine.
    let report = ferro.verify(&[], false, &mut Silent).unwrap();
    ferro.quarantine("tool", "suspicious", &report).unwrap();
    install(
        &mut ferro,
        &["tool"],
        InstallOptions {
            force: true,
            ..InstallOptions::default()
        },
    )
    .unwrap();
    assert!(ferro.quarantined().unwrap().is_empty());
    assert!(ferro_platform::is_executable(&link));
    assert!(matches!(
        ferro.quarantine_restore("tool"),
        Err(Error::NotQuarantined(_))
    ));
}

#[test]
fn a_version_asked_by_a_directory_is_found_or_planned() {
    use ferro_project::Want;
    let world = World::new();
    world.publish("tool", "1.0.0", &["library"]);
    world.publish("tool", "1.5.0", &["library"]);
    world.publish("tool", "2.0.0", &["library"]);
    world.publish("library", "1.0.0", &[]);
    let mut ferro = world.ferro();
    let want = |text: &str| Want::parse(text).unwrap();

    // Not installed at all: an ordinary installation, its dependencies first.
    let Provision::Install(plan) = ferro.plan_tool(None, "tool", &want("1")).unwrap() else {
        panic!("an installation was expected");
    };
    assert_eq!(names(&plan), [("library", false), ("tool", true)]);
    assert_eq!(plan.steps[1].formula.package.version, "1.5.0");
    ferro.install(&plan, &mut Silent).unwrap();

    // Installed: the newest version that answers, and nothing to do.
    for asked in ["1", "1.5", "latest"] {
        assert!(matches!(
            ferro.plan_tool(None, "tool", &want(asked)).unwrap(),
            Provision::Present { ref package, active: true } if package.version == "1.5.0"
        ));
    }
    // Another version: beside the active one.
    let Provision::Beside(plan) = ferro.plan_tool(None, "tool", &want("2")).unwrap() else {
        panic!("a version beside the active one was expected");
    };
    ferro.install_side_by_side(&plan, &mut Silent).unwrap();
    assert!(matches!(
        ferro.plan_tool(None, "tool", &want("latest")).unwrap(),
        Provision::Present { ref package, active: false } if package.version == "2.0.0"
    ));
    assert!(matches!(
        ferro.plan_tool(None, "tool", &want("1.0")).unwrap(),
        Provision::Beside(_)
    ));
    // What no registry has is refused, as for any installation.
    assert!(ferro.plan_tool(None, "tool", &want("3")).is_err());
    assert!(ferro.plan_tool(None, "absent", &want("latest")).is_err());
    assert!(ferro.plan_tool(None, "Tool", &want("latest")).is_err());
}

#[test]
fn an_upgrade_keeps_the_versions_directories_ask_for() {
    use ferro_project::{PROJECT_FILE, Want};
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool", "other"], InstallOptions::default()).unwrap();

    // A project asks for tool 1.0, another for any 1.x of other.
    let project = world.dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let file = project.join(PROJECT_FILE);
    ferro_project::set(&file, "tool", &Want::parse("1.0").unwrap()).unwrap();
    ferro_project::set(&file, "other", &Want::parse("1").unwrap()).unwrap();
    assert!(ferro.projects_holding("tool", "1.0.0", "1.1.0").is_empty());
    ferro_project::remember(ferro.paths(), &file);
    assert_eq!(
        ferro.projects_holding("tool", "1.0.0", "1.1.0"),
        std::slice::from_ref(&file)
    );
    // The new version would answer too, or the old one is not asked for: not held.
    assert!(ferro.projects_holding("tool", "1.0.0", "1.0.1").is_empty());
    assert!(ferro.projects_holding("other", "1.0.0", "1.1.0").is_empty());
    assert!(ferro.projects_holding("tool", "0.9.0", "1.1.0").is_empty());

    world.publish("tool", "1.1.0", &[]);
    world.publish("other", "1.1.0", &[]);
    drop(ferro);
    let mut ferro = world.ferro();
    let plan = ferro.plan_upgrade(&[]).unwrap();
    assert_eq!(plan.steps.len(), 2);
    ferro.install(&plan, &mut Silent).unwrap();
    // tool: the new version is active, the one the project asks for stays beside it.
    let (active, kept) = ferro.versions("tool").unwrap();
    assert_eq!(active.unwrap().version, "1.1.0");
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (kept[0].version.as_str(), &kept[0].bins[..]),
        ("1.0.0", &["tool@1.0.0".to_owned()][..])
    );
    // other: replaced, as any upgrade.
    let (active, kept) = ferro.versions("other").unwrap();
    assert_eq!(active.unwrap().version, "1.1.0");
    assert!(kept.is_empty());
    // The project gets its version, the rest of the machine the new one.
    let env = ferro_project::Env::of(ferro.paths(), ferro_project::tools(&project).unwrap());
    assert!(env.missing().next().is_none());
    assert!(env.commands["tool"].ends_with("packages/tool/1.0.0/bin/tool"));
    assert!(!env.commands.contains_key("other"));

    // The project gone, nothing is held any more.
    std::fs::remove_file(&file).unwrap();
    assert!(ferro.projects_holding("tool", "1.0.0", "1.1.0").is_empty());
}

// ----- Isolation: profiles as separate environments -----------------------------------------

#[test]
fn isolated_profiles_keep_their_packages_apart_and_share_the_cache() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    let mut default = world.ferro();
    install(&mut default, &["tool"], InstallOptions::default()).unwrap();
    let root = default
        .environment_create("research", "experiments")
        .unwrap();
    assert!(root.ends_with("envs/research"));
    assert!(matches!(
        default.environment_create("research", ""),
        Err(Error::ProfileExists(_))
    ));
    assert!(matches!(
        default.environment_create("default", ""),
        Err(Error::ProfileExists(_))
    ));

    // The profile: its own registries (copied here as a user would add them), its
    // own packages; the artifacts of the cache are shared.
    let base = world.paths().root.clone();
    let paths = ferro_config::Paths::profile(&base, "research");
    copy_dir(&world.paths().registries(), &paths.registries());
    let mut research = Ferro::open(paths.clone()).unwrap();
    install(&mut research, &["other"], InstallOptions::default()).unwrap();
    assert_eq!(research.paths().cache(), default.paths().cache());
    let names = |ferro: &Ferro| -> Vec<String> {
        ferro
            .db
            .all_installed()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect()
    };
    assert_eq!(names(&default), ["tool"]);
    assert_eq!(names(&research), ["other"]);
    assert!(research.paths().bin().join("other").exists());
    assert!(!default.paths().bin().join("other").exists());
    // Their services do not share names.
    assert_eq!(research.service_name("web"), "research-web");
    assert_eq!(default.service_name("web"), "web");

    let environments = default.environments().unwrap();
    let listed: Vec<(&str, bool, usize)> = environments
        .iter()
        .map(|e| (e.name.as_str(), e.active, e.packages))
        .collect();
    assert_eq!(listed, [("default", true, 1), ("research", false, 1)]);
    assert_eq!(environments[1].description, "experiments");

    // Switching is remembered, and `active` follows.
    default.environment_switch("research").unwrap();
    assert_eq!(
        std::fs::read_link(base.join("active")).unwrap(),
        Path::new("envs/research")
    );
    assert!(matches!(
        default.environment_switch("nope"),
        Err(Error::UnknownEnvironment(_))
    ));
    assert!(matches!(
        research.environment_delete("research"),
        Err(Error::ProfileInUse(_))
    ));
    default.environment_switch("default").unwrap();
    assert_eq!(
        std::fs::read_link(base.join("active")).unwrap(),
        Path::new(".")
    );
    drop(research);
    // Not the directory of all of them, nor the one of FERRO.
    for name in ["", ".", "..", "../envs/research", "research/../.."] {
        assert!(
            matches!(default.environment_delete(name), Err(Error::Name(_))),
            "{name}"
        );
        default.environment_switch(name).unwrap_err();
    }
    assert!(paths.root.is_dir() && names(&default) == ["tool"]);
    default.environment_delete("research").unwrap();
    assert!(!paths.root.exists());
    assert_eq!(names(&default), ["tool"]);
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

// ----- Governance: policies -------------------------------------------------------------------

#[test]
fn a_policy_refuses_what_it_does_not_allow_and_tells_what_breaks_it() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    world.publish("beta", "2.0.0-rc.1", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    assert!(ferro.policies().is_empty());

    let policy = Policy::parse(
        "[packages]\ndeny = [\"tool\"]\n[versions]\nallow_prerelease = false\ndeny = [\"other <2\"]\n",
        "test",
    )
    .unwrap();
    let violations = ferro.policy_check(Some(&policy)).unwrap().violations;
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].package, "tool");
    ferro.policy_apply(&policy).unwrap();
    assert!(ferro.policy_file().is_file());

    let refused =
        |ferro: &mut Ferro, name: &str| match install(ferro, &[name], InstallOptions::default()) {
            Err(Error::Policy { reason, .. }) => reason,
            other => panic!("{name}: {other:?}"),
        };
    // With the file it comes from.
    let named = format!(
        "denied by the policy {} (`other <2`)",
        ferro.policy_file().display()
    );
    assert!(refused(&mut ferro, "other").contains(&named));
    assert!(refused(&mut ferro, "beta").contains("pre-release"));
    // The audit and doctor say what is installed against it.
    let audit = &ferro.audit(&["tool".to_owned()]).unwrap()[0];
    assert!(
        audit
            .notes
            .iter()
            .any(|n| n.contains("denied by the policy")),
        "{:?}",
        audit.notes
    );
    assert!(
        ferro
            .doctor()
            .iter()
            .any(|c| c.name == "policy" && c.status == Status::Warning)
    );

    // Unsigned registries, other machines.
    let strict = Policy::parse("[security]\nrequire_signed_registry = true\n", "test").unwrap();
    ferro.policy_apply(&strict).unwrap();
    assert!(refused(&mut ferro, "other").contains("requires signed registries"));
    let elsewhere = if ferro.platform.to_string().ends_with("aarch64") {
        "x86_64"
    } else {
        "aarch64"
    };
    let other_machine =
        Policy::parse(&format!("[platforms]\narch = [\"{elsewhere}\"]\n"), "test").unwrap();
    ferro.policy_apply(&other_machine).unwrap();
    assert!(refused(&mut ferro, "other").contains("allows only the processors"));

    // A policy that would weaken FERRO, or says nonsense, is refused.
    assert!(matches!(
        Policy::parse("[security]\nrequire_checksum = false\n", "test"),
        Err(Error::PolicyFile { .. })
    ));
    assert!(Policy::parse("[platforms]\narch = [\"sparc\"]\n", "test").is_err());
    assert!(Policy::parse("[nope]\n", "test").is_err());
    ferro.policy_clear().unwrap();
    install(&mut ferro, &["other"], InstallOptions::default()).unwrap();
}

// ----- ferro self update ----------------------------------------------------------

/// Publishes `archive` as the binary of FERRO for this machine, with its manifest,
/// its SHA-256 and, when given, its signature. Returns the base address.
fn publish_ferro(
    world: &World,
    ferro: &Ferro,
    version: &str,
    archive: &[u8],
    bundle: Option<&str>,
) -> String {
    publish(world, &ferro.self_archive(), version, archive, bundle)
}

fn publish(
    world: &World,
    name: &str,
    version: &str,
    archive: &[u8],
    bundle: Option<&str>,
) -> String {
    let digest = ferro_testkit::sha256(archive);
    world.server.serve(&format!("/dl/{name}"), archive.to_vec());
    world
        .server
        .serve(&format!("/dl/{name}.sha256"), format!("{digest}  {name}\n"));
    world.server.serve(
        &format!("/dl/{name}.json"),
        format!("{{\"version\":\"{version}\",\"commit\":\"0123456789abcdef0123\",\"sha256\":\"{digest}\"}}"),
    );
    if let Some(bundle) = bundle {
        world.server.serve(
            &format!("/dl/{name}.sigstore.json"),
            bundle.as_bytes().to_vec(),
        );
    }
    world.server.url("/dl")
}

#[test]
fn self_update_compares_the_published_version() {
    let world = World::new();
    let ferro = world.ferro();
    let base = publish_ferro(&world, &ferro, "999.0.0", b"archive", None);
    let found = ferro
        .self_check(&["http://127.0.0.1:9/nothing".to_owned(), base.clone()])
        .unwrap();
    assert_eq!(found.comparison, "newer");
    assert_eq!(found.published.version, "999.0.0");
    assert_eq!(
        found.published.source, base,
        "the first source that answers"
    );
    let base = publish_ferro(&world, &ferro, crate::VERSION, b"archive", None);
    assert_eq!(ferro.self_check(&[base]).unwrap().comparison, "same");
    let base = publish_ferro(&world, &ferro, "0.0.1", b"archive", None);
    assert_eq!(ferro.self_check(&[base]).unwrap().comparison, "older");
    assert!(matches!(
        ferro.self_check(&["http://127.0.0.1:9/nothing".to_owned()]),
        Err(Error::SelfUpdate(_))
    ));
}

/// A FERRO older than the database goes forward again, and one that would refuse it is
/// told before it takes the place of this one.
#[test]
fn self_update_works_with_a_database_that_is_too_recent() {
    let world = World::new();
    let ferro = world.ferro();
    let check = |version: &str| {
        let base = publish_ferro(&world, &ferro, version, b"archive", None);
        let ferro = Ferro::for_self_update(world.paths()).unwrap();
        ferro.self_check(&[base]).unwrap()
    };
    let found = check("0.40.0");
    assert!(!found.refuses_database && !found.no_way_back);
    // From before the schema of this one.
    assert!(check("0.33.0").refuses_database);
    // The same schema in a profile, and a later one.
    let profile = Paths::profile(&world.paths().base, "work");
    profile.ensure().unwrap();
    let database = rusqlite::Connection::open(profile.db_file()).unwrap();
    database.pragma_update(None, "user_version", 99).unwrap();
    assert!(check("0.40.0").refuses_database);
    let database = rusqlite::Connection::open(world.paths().db_file()).unwrap();
    database.pragma_update(None, "user_version", 99).unwrap();
    let error = Ferro::open(world.paths()).unwrap_err().to_string();
    assert!(error.contains("ferro self update"), "{error}");
    assert!(check("0.40.0").refuses_database);
    // The one published says what it knows.
    let base = publish_ferro(&world, &ferro, "999.0.0", b"archive", None);
    let manifest = format!("/dl/{}.json", ferro.self_archive());
    let text = r#"{"version":"999.0.0","sha256":"","schema":99}"#;
    world.server.serve(&manifest, text.to_owned());
    let found = ferro.self_check(&[base]).unwrap();
    assert!(!found.refuses_database && found.no_way_back);
}

#[test]
fn self_update_refuses_a_binary_without_the_signature_of_ferros_ci() {
    let world = World::new();
    let ferro = world.ferro();
    let target = world.dir.path().join("ferro-in-use");
    std::fs::write(&target, "in use").unwrap();
    let update = |bundle: Option<&str>, signer: &crate::Signer| {
        let base = publish_ferro(&world, &ferro, "999.0.0", NPM_TARBALL, bundle);
        let found = ferro.self_check(&[base]).unwrap();
        ferro
            .self_update(&found.published, signer, &target)
            .unwrap_err()
            .to_string()
    };

    // No signature at all.
    let error = update(None, &crate::Signer::default());
    assert!(
        error.contains("signature could not be downloaded"),
        "{error}"
    );
    // A genuine signature, of another project's CI.
    let error = update(Some(NPM_ATTESTATIONS), &crate::Signer::default());
    assert!(
        error.contains("not by the CI of https://github.com/maxlestage/FERRO"),
        "{error}"
    );
    // A signature of the expected CI, for another archive.
    let other = ferro_testkit::tar_gz(&[ferro_testkit::Entry::bin("ferro", "#!/bin/sh\n")]);
    let base = publish_ferro(&world, &ferro, "999.0.0", &other, Some(NPM_ATTESTATIONS));
    let found = ferro.self_check(&[base]).unwrap();
    let error = ferro
        .self_update(&found.published, &crate::Signer::default(), &target)
        .unwrap_err()
        .to_string();
    assert!(error.contains("signature is refused"), "{error}");
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "in use",
        "nothing replaced"
    );

    // The signer accepted, but for another file.
    let sigstore_js = crate::Signer {
        repository: "https://github.com/sigstore/sigstore-js".to_owned(),
        workflow:
            "https://github.com/sigstore/sigstore-js/.github/workflows/release.yml@refs/heads/"
                .to_owned(),
        branches: vec!["main".to_owned()],
        issuer: "https://token.actions.githubusercontent.com".to_owned(),
    };
    let error = update(Some(NPM_ATTESTATIONS), &sigstore_js);
    assert!(error.contains("it was signed as pkg:npm/"), "{error}");

    // Signed by the CI of FERRO: the catalog is not taken for a binary; under the name
    // of the binary, the archive is then opened (this one holds no ferro).
    let sigstore = ferro_testkit::Sigstore::new(1);
    let trust = ferro_attest::TrustRoot::parse(&sigstore.trusted_root()).unwrap();
    let ci = ferro_testkit::Workflow {
        repository: "https://github.com/maxlestage/FERRO".to_owned(),
        path: ".github/workflows/ci.yml".to_owned(),
        branch: "dev".to_owned(),
    };
    let update = |name: &str| {
        let bundle = sigstore.attest(name, NPM_TARBALL, &ci);
        let base = publish_ferro(&world, &ferro, "999.0.0", NPM_TARBALL, Some(&bundle));
        let found = ferro.self_check(&[base]).unwrap();
        let signer = crate::Signer::default();
        ferro
            .self_update_trusting(&found.published, &signer, &trust, &target)
            .unwrap_err()
            .to_string()
    };
    let error = update("ferro-catalog.tar.gz");
    assert!(
        error.contains("it was signed as ferro-catalog.tar.gz, not as ferro-"),
        "{error}"
    );
    let error = update(&ferro.self_archive());
    assert!(error.contains("does not hold the ferro binary"), "{error}");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "in use");
}

#[test]
fn self_update_refuses_a_download_that_is_not_the_one_published() {
    let world = World::new();
    let ferro = world.ferro();
    let target = world.dir.path().join("ferro-in-use");
    std::fs::write(&target, "in use").unwrap();
    let base = publish_ferro(
        &world,
        &ferro,
        "999.0.0",
        NPM_TARBALL,
        Some(NPM_ATTESTATIONS),
    );
    let mut found = ferro.self_check(&[base]).unwrap();
    found.published.sha256 = "0".repeat(64);
    let error = ferro
        .self_update(&found.published, &crate::Signer::default(), &target)
        .unwrap_err()
        .to_string();
    assert!(error.contains("published SHA-256"), "{error}");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "in use");
}

// ----- ferro desktop --------------------------------------------------------------

/// An archive of FERRO Desktop as the CI makes it, whose program says it is `says`.
fn desktop_archive(says: &str) -> Vec<u8> {
    let inside = match cfg!(target_os = "macos") {
        true => "FERRO.app/Contents/MacOS/ferro-desktop",
        false => "ferro-desktop",
    };
    let program = format!("#!/bin/sh\necho {says}\n");
    ferro_testkit::tar_gz(&[ferro_testkit::Entry::bin(inside, &program)])
}

#[test]
fn the_window_is_installed_updated_and_taken_away() {
    let world = World::new();
    let mut ferro = world.ferro();
    if ferro.platform.os == ferro_model::Os::Macos {
        // It is published for no other Mac.
        ferro.platform.arch = ferro_model::Arch::Aarch64;
    }
    let home = world.dir.path().join("user");
    let engine = std::path::Path::new("/somewhere/ferro");
    let sigstore = ferro_testkit::Sigstore::new(1);
    let trust = ferro_attest::TrustRoot::parse(&sigstore.trusted_root()).unwrap();
    let ci = ferro_testkit::Workflow {
        repository: "https://github.com/maxlestage/FERRO".to_owned(),
        path: ".github/workflows/ci.yml".to_owned(),
        branch: "dev".to_owned(),
    };
    let name = ferro.desktop_archive().unwrap();
    let install = |version: &str, says: &str, signed_as: &str| {
        let archive = desktop_archive(says);
        let bundle = sigstore.attest(signed_as, &archive, &ci);
        let base = publish(&world, &name, version, &archive, Some(&bundle));
        let (published, _) = ferro.desktop_check(&[base]).unwrap();
        let places = ferro.desktop_places_in(&home, None);
        let signer = crate::Signer::default();
        ferro.desktop_install_in(&places, &published, &signer, &trust, engine)
    };
    let refused = |version: &str, says: &str, signed_as: &str| {
        let error = install(version, says, signed_as).unwrap_err().to_string();
        assert!(error.starts_with("FERRO Desktop: "), "{error}");
        error
    };

    // FERRO itself is not taken for it, nor one that says something else.
    let error = refused("1.2.0", "ferro-desktop 1.2.0", &ferro.self_archive());
    assert!(error.contains("not as ferro-desktop-"), "{error}");
    let error = refused("1.2.0", "ferro-desktop 1.1.0", &name);
    assert!(error.contains("says it is 1.1.0, not 1.2.0"), "{error}");
    let error = refused("1.2.0", "ferro 1.2.0", &name);
    assert!(error.contains("does not run on this machine"), "{error}");
    let places = || ferro.desktop_places_in(&home, None);
    assert_eq!(ferro.desktop_remove_from(places()).unwrap(), None);

    let first = install("1.2.0", "ferro-desktop 1.2.0", &name).unwrap();
    assert_eq!((first.from, &*first.desktop.version), (None, "1.2.0"));
    let entry = home.join(".local/share/applications/ferro.desktop");
    if cfg!(target_os = "macos") {
        assert_eq!(first.desktop.path, home.join("Applications/FERRO.app"));
        assert!(!entry.exists());
    } else {
        assert_eq!(first.desktop.path, world.paths().base.join("desktop"));
        let text = std::fs::read_to_string(&entry).unwrap();
        assert!(text.contains("--engine \"/somewhere/ferro\"\n"), "{text}");
    }
    let next = install("1.3.0", "ferro-desktop 1.3.0", &name).unwrap();
    assert_eq!(next.from.as_deref(), Some("1.2.0"));
    let removed = ferro.desktop_remove_from(places()).unwrap();
    assert_eq!(removed.as_deref(), Some(&*next.desktop.path));
    assert!(!next.desktop.path.exists() && !entry.exists());

    // Something else of that name, among the applications of the user.
    if cfg!(target_os = "macos") {
        std::fs::create_dir_all(home.join("Applications/FERRO.app/Contents")).unwrap();
        let error = refused("1.3.0", "ferro-desktop 1.3.0", &name);
        assert!(error.contains("is not FERRO Desktop"), "{error}");
        assert!(home.join("Applications/FERRO.app/Contents").is_dir());
    }
}

// ----- ferro formula bump ---------------------------------------------------------

#[test]
fn a_formula_is_brought_to_the_latest_release() {
    let world = World::new();
    let ferro = world.ferro();
    let new_archive = ferro_testkit::tool_archive("tool", "2.0.0");
    let mut formula = String::from(
        "schema = 1\n\n[package]\nname = \"tool\"\nversion = \"1.0.0\"\ndescription = \"A tool\"\nhomepage = \"https://example.org\"\nrepository = \"https://github.com/someone/tool\"\nlicense = \"MIT\"\n\n[platform]\nos = [\"macos\", \"linux\"]\narch = [\"x86_64\", \"aarch64\"]\n",
    );
    for (os, arch) in [
        ("macos", "aarch64"),
        ("macos", "x86_64"),
        ("linux", "x86_64"),
        ("linux", "aarch64"),
    ] {
        let url = format!(
            "https://github.com/someone/tool/releases/download/v1.0.0/tool-1.0.0-{os}-{arch}.tar.gz"
        );
        world.server.serve(
            &format!(
                "/github.com/someone/tool/releases/download/v2.0.0/tool-2.0.0-{os}-{arch}.tar.gz"
            ),
            new_archive.clone(),
        );
        formula.push_str(&format!(
            "\n[[binary]]\nos = \"{os}\"\narch = \"{arch}\"\nurl = \"{url}\"\nsha256 = \"{}\"\nstrip_components = 1\n",
            "0".repeat(64)
        ));
    }
    formula.push_str("\n[install]\nbin = [\"bin/tool\"]\n");
    let file = world.dir.path().join("tool.toml");
    std::fs::write(&file, &formula).unwrap();
    let mirror = world.server.url("");
    world.server.serve(
        "/github.com/someone/tool/releases/tag/v2.0.0",
        "release page",
    );
    world.server.redirect(
        "/github.com/someone/tool/releases/latest",
        &world
            .server
            .url("/github.com/someone/tool/releases/tag/v2.0.0"),
    );

    let check = ferro
        .formula_bump(&file, None, true, Some(&mirror))
        .unwrap();
    assert_eq!(
        (check.status, check.to.as_deref()),
        ("available", Some("2.0.0"))
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        formula,
        "--check writes nothing"
    );

    // What FERRO compiled is compiled again first.
    let made = formula.replace(
        "/github.com/someone/tool/releases/download/v1.0.0/",
        "/maxlestage.github.io/FERRO/dl/made/",
    );
    let of_ferro = world.dir.path().join("made.toml");
    std::fs::write(&of_ferro, &made).unwrap();
    let left = ferro
        .formula_bump(&of_ferro, None, false, Some(&mirror))
        .unwrap();
    assert_eq!(left.status, "skipped");
    assert!(
        left.reason
            .unwrap()
            .contains("2.0.0 is there: the CI of FERRO compiles it first")
    );
    assert_eq!(std::fs::read_to_string(&of_ferro).unwrap(), made);

    let bump = ferro
        .formula_bump(&file, None, false, Some(&mirror))
        .unwrap();
    assert_eq!((bump.status, bump.artifacts), ("updated", 4));
    let bumped = ferro_formula::load(&file).unwrap();
    assert_eq!(bumped.package.version, "2.0.0");
    let digest = ferro_testkit::sha256(&new_archive);
    for binary in &bumped.binaries {
        assert!(binary.url.contains("/v2.0.0/tool-2.0.0-"), "{}", binary.url);
        assert_eq!(binary.sha256, digest);
    }
    assert_eq!(
        ferro
            .formula_bump(&file, None, false, Some(&mirror))
            .unwrap()
            .status,
        "current"
    );

    // A release whose artifacts are missing leaves the formula as it was.
    world.server.serve(
        "/github.com/someone/tool/releases/tag/v3.0.0",
        "release page",
    );
    world.server.redirect(
        "/github.com/someone/tool/releases/latest",
        &world
            .server
            .url("/github.com/someone/tool/releases/tag/v3.0.0"),
    );
    let before = std::fs::read_to_string(&file).unwrap();
    let skipped = ferro
        .formula_bump(&file, None, false, Some(&mirror))
        .unwrap();
    assert_eq!(skipped.status, "skipped");
    assert!(skipped.reason.unwrap().contains("404"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
}

/// A formula of one bare binary for each platform, whose addresses are `address` with
/// `{v}`, `{os}` and `{arch}` replaced.
fn bare_formula(repository: &str, address: &str) -> String {
    let mut formula = format!(
        "schema = 1\n\n[package]\nname = \"tool\"\nversion = \"1.0.0\"\ndescription = \"A tool\"\nhomepage = \"https://example.org\"\nrepository = \"{repository}\"\nlicense = \"MIT\"\n\n[platform]\nos = [\"macos\", \"linux\"]\narch = [\"x86_64\", \"aarch64\"]\n",
    );
    for platform in Platform::ALL {
        let (os, arch) = (platform.os.to_string(), platform.arch.to_string());
        let url = address
            .replace("{v}", "1.0.0")
            .replace("{os}", &os)
            .replace("{arch}", &arch);
        formula.push_str(&format!(
            "\n[[binary]]\nos = \"{os}\"\narch = \"{arch}\"\nurl = \"{url}\"\nsha256 = \"{}\"\nformat = \"binary\"\n",
            "0".repeat(64)
        ));
    }
    formula + "\n[install]\nbin = [\"bin/tool\"]\n"
}

#[test]
fn a_formula_follows_the_place_where_its_vendor_publishes() {
    let world = World::new();
    let ferro = world.ferro();
    let mirror = world.server.url("");
    let file = world.dir.path().join("tool.toml");
    let node = r#"[{"version":"v3.0.0","lts":false,"files":["osx-arm64-tar","osx-x64-tar","linux-x64","linux-arm64"]},
        {"version":"v2.0.0","lts":"Name","files":["osx-arm64-tar","osx-x64-tar","linux-x64","linux-arm64"]}]"#;
    let go = r#"[{"version":"go3rc1","stable":false},{"version":"go2.0.0","stable":true}]"#;
    let docker = r#"<a href="docker-1.0.0.tgz"></a><a href="docker-2.0.0.tgz"></a>"#;
    for (address, page, answer) in [
        (
            "https://nodejs.org/dist/v{v}/tool-{os}-{arch}",
            "nodejs.org/dist/index.json",
            node,
        ),
        ("https://go.dev/dl/go{v}.{os}-{arch}", "go.dev/dl/", go),
        (
            "https://dl.k8s.io/release/v{v}/bin/{os}/{arch}/tool",
            "dl.k8s.io/release/stable.txt",
            "v2.0.0",
        ),
        (
            "https://get.helm.sh/tool-v{v}-{os}-{arch}",
            "get.helm.sh/helm-latest-version",
            "v2.0.0\n",
        ),
        (
            "https://download.docker.com/{os}/static/stable/{arch}/docker-{v}",
            "download.docker.com/linux/static/stable/x86_64/",
            docker,
        ),
    ] {
        world.server.serve(&format!("/{page}"), answer);
        for platform in Platform::ALL {
            let path = address
                .trim_start_matches("https:/")
                .replace("{v}", "2.0.0")
                .replace("{os}", &platform.os.to_string())
                .replace("{arch}", &platform.arch.to_string());
            world.server.serve(&path, "#!/bin/sh\n");
        }
        // Whatever its repository is.
        std::fs::write(&file, bare_formula("https://example.org/tool", address)).unwrap();
        let bump = ferro
            .formula_bump(&file, None, false, Some(&mirror))
            .unwrap();
        assert_eq!(
            (bump.status, bump.to.as_deref(), bump.artifacts),
            ("updated", Some("2.0.0"), 4),
            "{address}: {bump:?}"
        );
        assert!(!std::fs::read_to_string(&file).unwrap().contains("1.0.0"));
    }

    // GitLab: where its permanent address of the latest release leads.
    let project = "/gitlab.com/someone/tool/-/releases";
    world
        .server
        .serve(&format!("{project}/v2.0.0"), "release page");
    world.server.redirect(
        &format!("{project}/permalink/latest"),
        &world.server.url(&format!("{project}/v2.0.0")),
    );
    let address = "https://gitlab.com/someone/tool/-/releases/v{v}/downloads/{os}-{arch}";
    std::fs::write(
        &file,
        bare_formula("https://gitlab.com/someone/tool", address),
    )
    .unwrap();
    let found = ferro
        .formula_bump(&file, None, true, Some(&mirror))
        .unwrap();
    assert_eq!(
        (found.status, found.to.as_deref()),
        ("available", Some("2.0.0"))
    );

    // A page that says no version is said, and nothing changes.
    world
        .server
        .serve("/dl.k8s.io/release/stable.txt", "<html>Sorry</html>");
    let formula = bare_formula(
        "https://example.org/tool",
        "https://dl.k8s.io/release/v{v}/{os}/{arch}",
    );
    std::fs::write(&file, &formula).unwrap();
    let skipped = ferro
        .formula_bump(&file, None, false, Some(&mirror))
        .unwrap();
    assert_eq!(skipped.status, "skipped");
    assert!(skipped.reason.unwrap().contains("names no version"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), formula);
}

#[test]
fn a_language_goes_from_one_line_to_the_next_with_all_that_names_it() {
    let world = World::new();
    let ferro = world.ferro();
    let mirror = world.server.url("");
    let releases = "github.com/astral-sh/python-build-standalone/releases";
    let triple = |platform: Platform| match (platform.os, platform.arch) {
        (Os::Macos, arch) => format!("{arch}-apple-darwin"),
        (_, arch) => format!("{arch}-unknown-linux-gnu"),
    };
    // One made for each platform, which holds the directory of its line.
    let mut sums = String::new();
    for platform in Platform::ALL {
        let name = format!(
            "cpython-3.16.0+20270112-{}-install_only_stripped.tar.gz",
            triple(platform)
        );
        let archive = ferro_testkit::tar_gz(&[
            ferro_testkit::Entry::bin("python/bin/python3", "#!/bin/sh\n"),
            ferro_testkit::Entry::file("python/lib/python3.16/os.py", ""),
        ]);
        sums.push_str(&format!("{}  {name}\n", ferro_testkit::sha256(&archive)));
        world
            .server
            .serve(&format!("/{releases}/download/20270112/{name}"), archive);
    }
    let published = |sums: String| {
        for place in ["latest/download", "download/20270112"] {
            let path = format!("/{releases}/{place}/SHA256SUMS");
            world.server.serve(&path, sums.clone());
        }
    };
    published(sums.clone());

    let formula = |name: &str| {
        let mut text = format!(
            "schema = 1\n\n[package]\nname = \"{name}\"\nversion = \"3.15.3+20261215\"\ndescription = \"Python\"\nhomepage = \"https://www.python.org\"\nrepository = \"https://github.com/astral-sh/python-build-standalone\"\nlicense = \"Python-2.0\"\n\n[platform]\nos = [\"macos\", \"linux\"]\narch = [\"x86_64\", \"aarch64\"]\n"
        );
        for platform in Platform::ALL {
            text.push_str(&format!(
                "\n[[binary]]\nos = \"{}\"\narch = \"{}\"\nurl = \"https://{releases}/download/20261215/cpython-3.15.3+20261215-{}-install_only_stripped.tar.gz\"\nsha256 = \"{}\"\nstrip_components = 1\n",
                platform.os,
                platform.arch,
                triple(platform),
                "0".repeat(64)
            ));
        }
        // What the text holds is not of the formula, whatever it looks like.
        text + "\n[install]\nbin = [\"bin/python3\"]\n\n[[install.file]]\ntext = \"\"\"\n[x]\nurl = \"https://example.org/3.15.3+20261215\"\n\"\"\"\npath = \"lib/python3.15/NOTE\"\n"
    };
    let bump = |name: &str| {
        let file = world.dir.path().join(format!("{name}.toml"));
        std::fs::write(&file, formula(name)).unwrap();
        let bump = ferro
            .formula_bump(&file, None, false, Some(&mirror))
            .unwrap();
        (bump, std::fs::read_to_string(&file).unwrap())
    };
    let (bumped, text) = bump("python");
    assert_eq!(
        (bumped.status, bumped.to.as_deref(), bumped.artifacts),
        ("updated", Some("3.16.0+20270112"), 4),
        "{bumped:?}"
    );
    assert!(text.contains("path = \"lib/python3.16/NOTE\""), "{text}");
    let own = "url = \"https://example.org/3.15.3+20261215\"\n";
    assert!(text.contains(own), "{text}");
    let rest = text.replace(own, "");
    assert!(
        !rest.contains("3.15") && !rest.contains("20261215"),
        "{text}"
    );
    // The package of a line never leaves it.
    let (stays, text) = bump("python3.15");
    assert_eq!(stays.status, "skipped", "{stays:?}");
    assert_eq!(text, formula("python3.15"));
    // A file that is not the one its vendor speaks of, or that it does not speak of.
    let (first, others) = sums.split_once('\n').unwrap();
    let wrong = format!("{}{}", "0".repeat(64), &first[64..]);
    for (sums, why) in [
        (format!("{wrong}\n{others}"), "its vendor says 0000"),
        (
            sums.replace("aarch64-apple", "other-apple"),
            "does not have its digest",
        ),
    ] {
        // Its latest version is still known.
        let path = format!("/{releases}/download/20270112/SHA256SUMS");
        world.server.serve(&path, sums);
        let (left, text) = bump("python");
        let reason = left.reason.unwrap();
        assert_eq!(left.status, "skipped");
        assert!(reason.contains(why), "{reason}");
        assert_eq!(text, formula("python"));
    }
}

#[test]
fn the_repository_of_a_project_stays_when_its_version_is_in_it() {
    let world = World::new();
    let ferro = world.ferro();
    let url = "https://github.com/acme/tl3-tools/releases/download/v3/tool.tar.gz";
    let text = ferro_testkit::tool_formula("tool", "3", url, &"0".repeat(64), &[]);
    let repository = "repository = \"https://github.com/acme/tl3-tools\"";
    let text = text.replace("license = ", &format!("{repository}\nlicense = "));
    let file = world.dir.path().join("tool.toml");
    std::fs::write(&file, text).unwrap();
    // The number is followed wherever it is in the addresses of the files.
    let archive = ferro_testkit::tool_archive("tool", "4");
    let place = "/github.com/acme/tl4-tools/releases/download/v4/tool.tar.gz";
    world.server.serve(place, archive);
    let mirror = world.server.url("");
    let bump = ferro.formula_bump(&file, Some("4"), false, Some(&mirror));
    assert_eq!(bump.unwrap().status, "updated");
    assert!(std::fs::read_to_string(&file).unwrap().contains(repository));
}

#[test]
fn a_file_for_another_processor_is_not_brought_into_a_formula() {
    let world = World::new();
    let ferro = world.ferro();
    let mirror = world.server.url("");
    let file = world.dir.path().join("tool.toml");
    let address = "https://github.com/someone/tool/releases/download/v{v}/tool-{os}-{arch}";
    let formula = bare_formula("https://github.com/someone/tool", address);
    std::fs::write(&file, &formula).unwrap();
    // The header of a program: Mach-O of 64 bits, or ELF.
    let program = |os: Os, arch: Arch| {
        let mut header = match os {
            Os::Macos => vec![0xcf, 0xfa, 0xed, 0xfe],
            _ => b"\x7fELF\x02\x01\x01".to_vec(),
        };
        header.resize(64, 0);
        match (os, arch) {
            (Os::Macos, Arch::Aarch64) => {
                header[4..8].copy_from_slice(&0x0100_000c_u32.to_le_bytes())
            }
            (Os::Macos, _) => header[4..8].copy_from_slice(&0x0100_0007_u32.to_le_bytes()),
            (_, Arch::Aarch64) => header[18] = 0xb7,
            _ => header[18] = 0x3e,
        }
        header
    };
    let serve = |os: Os, arch: Arch, holds: Vec<u8>| {
        let path = format!("/github.com/someone/tool/releases/download/v2.0.0/tool-{os}-{arch}");
        world.server.serve(&path, holds);
    };
    for platform in Platform::ALL {
        serve(
            platform.os,
            platform.arch,
            program(platform.os, platform.arch),
        );
    }
    // Its vendor gave the ARM file under the name of the Intel one.
    serve(Os::Macos, Arch::X86_64, program(Os::Macos, Arch::Aarch64));
    let bump = |wanted| {
        ferro
            .formula_bump(&file, wanted, false, Some(&mirror))
            .unwrap()
    };
    let refused = bump(Some("2.0.0"));
    assert_eq!(refused.status, "skipped", "{refused:?}");
    let reason = refused.reason.unwrap();
    assert!(
        reason.contains("macos x86_64") && reason.contains("made for macOS ARM64"),
        "{reason}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), formula);

    // The right one is taken, and nothing is left of the work.
    serve(Os::Macos, Arch::X86_64, program(Os::Macos, Arch::X86_64));
    assert_eq!(bump(Some("2.0.0")).status, "updated");
    let left = std::fs::read_dir(world.paths().tmp()).unwrap().count();
    assert_eq!(left, 0);
}

// ----- ferro watch ----------------------------------------------------------------

#[test]
fn watch_reports_changes_as_they_happen() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    // A symbolic link of the package is recorded as such, not as its target.
    let alias = world.paths().package_dir("tool", "1.0.0").join("bin/alias");
    std::os::unix::fs::symlink("tool", &alias).unwrap();
    let (mut watch, events) = ferro.watch_start(&[]).unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(
        (events[0].kind, events[0].path.as_str()),
        ("unexpected", "bin/alias")
    );
    assert!(ferro.watch_next(&mut watch).unwrap().is_empty());

    let file = world.paths().package_dir("tool", "1.0.0").join("bin/tool");
    let original = std::fs::read(&file).unwrap();
    std::fs::write(&file, "#!/bin/sh\necho changed\n").unwrap();
    let events = ferro.watch_next(&mut watch).unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(
        (events[0].kind, events[0].path.as_str()),
        ("modified", "bin/tool")
    );
    assert!(events[0].is_tampering());
    assert!(
        ferro.watch_next(&mut watch).unwrap().is_empty(),
        "reported once"
    );

    std::fs::write(&file, &original).unwrap();
    let events = ferro.watch_next(&mut watch).unwrap();
    assert_eq!(events[0].kind, "restored");

    std::fs::write(
        world.paths().package_dir("tool", "1.0.0").join("added"),
        "x",
    )
    .unwrap();
    std::fs::remove_file(world.paths().bin().join("tool")).unwrap();
    let kinds: Vec<&str> = ferro
        .watch_next(&mut watch)
        .unwrap()
        .iter()
        .map(|e| e.kind)
        .collect();
    assert_eq!(kinds, ["unexpected", "command"]);

    install(&mut ferro, &["other"], InstallOptions::default()).unwrap();
    ferro.uninstall("tool", true).unwrap();
    let events = ferro.watch_next(&mut watch).unwrap();
    let kinds: Vec<(&str, &str)> = events
        .iter()
        .map(|e| (e.package.as_str(), e.kind))
        .collect();
    assert_eq!(kinds, [("tool", "removed"), ("other", "installed")]);
}

#[test]
fn what_python_compiles_in_a_package_is_not_a_change_of_it() {
    let world = World::new();
    let archive = ferro_testkit::tar_gz(&[
        ferro_testkit::Entry::bin("bin/snake", "#!/bin/sh\n"),
        ferro_testkit::Entry::file("lib/os.py", "import sys\n"),
        ferro_testkit::Entry::file("lib/__pycache__/os.cpython-315.pyc", "of the vendor"),
    ]);
    let digest = ferro_testkit::sha256(&archive);
    let url = world.server.serve("/snake.tar.gz", archive);
    let formula = ferro_testkit::tool_formula("snake", "1.0.0", &url, &digest, &[])
        .replace("strip_components = 1\n", "");
    let place = world.paths().registries().join("test/formulas/snake");
    std::fs::create_dir_all(&place).unwrap();
    std::fs::write(place.join("snake.toml"), formula).unwrap();
    let mut ferro = world.ferro();
    install(&mut ferro, &["snake"], InstallOptions::default()).unwrap();
    let (mut watch, _) = ferro.watch_start(&[]).unwrap();
    let audit = |ferro: &Ferro| ferro.audit(&[]).unwrap().remove(0);
    assert_eq!(audit(&ferro).compiled, 0);

    // It writes what the vendor had there again, and more.
    let cache = world
        .paths()
        .package_dir("snake", "1.0.0")
        .join("lib/__pycache__");
    let compiled = ferro_testkit::compiled_python(&cache.join("../os.py"));
    std::fs::write(cache.join("os.cpython-315.pyc"), &compiled).unwrap();
    std::fs::write(cache.join("os.cpython-315.opt-1.pyc"), &compiled).unwrap();
    assert!(ferro.watch_next(&mut watch).unwrap().is_empty());
    let used = audit(&ferro);
    assert!(!used.is_changed(), "{used:?}");
    assert_eq!((used.status, used.compiled), (Status::Ok, 2));
    // It is said, as nobody compared them.
    let said = "2 files in `__pycache__`, not verified: Python writes them, and runs them in place of the modules; `ferro install --force snake` removes them";
    assert!(used.notes.iter().any(|note| note == said), "{used:?}");
    let checked = ferro.verify(&[], true, &mut Silent).unwrap();
    assert!(checked.intact(), "{checked:?}");

    // What is of no module of the package is not Python's work, nor what it would run without
    // a look at the source.
    std::fs::write(cache.join("planted.cpython-315.pyc"), &compiled).unwrap();
    let mut unchecked = compiled;
    unchecked[4] = 1;
    std::fs::write(cache.join("os.cpython-315.pyc"), &unchecked).unwrap();
    std::fs::write(cache.join("os.cpython-314.pyc"), &unchecked).unwrap();
    let events = ferro.watch_next(&mut watch).unwrap();
    let kinds: Vec<&str> = events.iter().map(|event| event.kind).collect();
    assert_eq!(
        kinds,
        ["modified", "unexpected", "unexpected"],
        "{events:?}"
    );
    let own = "lib/__pycache__/os.cpython-315.pyc";
    let added = [
        "lib/__pycache__/os.cpython-314.pyc",
        "lib/__pycache__/planted.cpython-315.pyc",
    ];
    for deep in [false, true] {
        let found = match deep {
            true => ferro.audit_deep(&[], &mut Silent).unwrap().remove(0),
            false => audit(&ferro),
        };
        assert_eq!(
            (&found.changed[..], &found.added[..]),
            (&[own.to_owned()][..], &added.map(str::to_owned)[..])
        );
        assert_eq!(found.status, Status::Failure);
    }
    let force = InstallOptions {
        force: true,
        ..InstallOptions::default()
    };
    install(&mut ferro, &["snake"], force).unwrap();
    assert_eq!(
        (audit(&ferro).status, audit(&ferro).compiled),
        (Status::Ok, 0)
    );
    // The one of the vendor is a file as the others.
    std::fs::remove_file(cache.join("os.cpython-315.pyc")).unwrap();
    assert_eq!(audit(&ferro).missing, [own]);
}

// ----- ferro env --------------------------------------------------------------------

#[test]
fn env_says_what_ferro_gives_a_shell() {
    let world = World::new();
    let ferro = world.ferro();
    let directory = world.dir.path().join("project");
    std::fs::create_dir_all(&directory).unwrap();
    let shell = vec![PathBuf::from("/usr/bin")];
    let env = ferro.environment_in(&directory, &shell).unwrap();
    assert_eq!(env.path, [world.paths().bin(), PathBuf::from("/usr/bin")]);
    assert_eq!(env.path_entries.len(), 1);
    assert!(env.variables.iter().any(|v| v.name == "FERRO_HOME"));
    let exported = env.export("sh");
    assert!(exported.starts_with("export PATH='"), "{exported}");
    assert!(env.export("fish").contains("set -gx PATH '"));
    let json: serde_json::Value = serde_json::from_str(&env.export("json")).unwrap();
    assert!(json["PATH"].as_str().unwrap().ends_with(":/usr/bin"));

    // The shell lacks FERRO's directory and its variable.
    let differences = env.compare_with_shell(&shell, &|_| None);
    let names: Vec<&str> = differences.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["PATH", "FERRO_HOME"]);
    // As FERRO gives it: nothing differs.
    let home = world.paths().base.display().to_string();
    assert!(
        env.compare_with_shell(&env.path, &|name| (name == "FERRO_HOME")
            .then(|| home.clone()))
            .is_empty()
    );
    assert!(env.compare_with(&env).is_empty());
}

// ----- ferro conflict ---------------------------------------------------------------

#[test]
fn conflicts_are_found_and_explained() {
    let world = World::new();
    world.publish("lib", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["lib"]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    let path = vec![world.paths().bin()];
    assert!(ferro.conflicts(&[], &path).unwrap().is_empty());

    // A dependency removed by force.
    ferro.uninstall("lib", true).unwrap();
    let conflicts = ferro.conflicts(&[], &path).unwrap();
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
    assert_eq!(conflicts[0].kind, "dependency");
    assert_eq!(conflicts[0].fix.as_deref(), Some("`ferro install lib`"));

    // A program of the same name earlier on the PATH.
    let elsewhere = world.dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("app"), "").unwrap();
    let conflicts = ferro
        .conflicts(&[], &[elsewhere.clone(), world.paths().bin()])
        .unwrap();
    assert!(
        conflicts.iter().any(|c| c.kind == "shadowed"),
        "{conflicts:?}"
    );

    // Before installing: an unknown package.
    let conflicts = ferro
        .conflicts(&["nothing-like-it".to_owned()], &path)
        .unwrap();
    assert!(conflicts.iter().any(|c| c.kind == "plan"), "{conflicts:?}");
}

// ----- Portable bundles -------------------------------------------------------------

#[test]
fn a_portable_bundle_installs_without_a_network() {
    let world = World::new();
    world.publish("lib", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["lib"]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
    let file = world.dir.path().join("env.tar.gz");
    let packed = ferro.bundle_pack(&file, false).unwrap();
    assert_eq!((packed.packages, packed.artifacts), (2, 2));
    assert!(crate::is_portable(&file));

    // Elsewhere, without the registry, and with the server failing every download.
    world.server.fail_first("/app-1.0.0.tar.gz", 1000);
    world.server.fail_first("/lib-1.0.0.tar.gz", 1000);
    let elsewhere = TempDir::new("portable");
    let mut fresh = Ferro::open(Paths::at(elsewhere.path().join("ferro"))).unwrap();
    let bundle = fresh.bundle_unpack(&file).unwrap();
    assert!(bundle.taps.is_empty());
    let plan = fresh.plan_bundle(&bundle).unwrap();
    assert!(
        plan.notes[0].starts_with("nothing here shows that lib, app come from registry `test`"),
        "{:?}",
        plan.notes
    );
    fresh.install(&plan, &mut Silent).unwrap();
    assert!(fresh.list().unwrap().iter().all(|p| p.registry == "file"));
    let names: Vec<String> = fresh.list().unwrap().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["app", "lib"]);
    assert!(fresh.verify(&[], false, &mut Silent).unwrap().intact());

    // A damaged artifact is refused before anything is installed.
    let work = world.dir.path().join("damaged");
    ferro_archive::extract(
        &file,
        ferro_model::ArchiveFormat::TarGz,
        &work,
        &Default::default(),
    )
    .unwrap();
    let artifact = std::fs::read_dir(work.join("artifacts"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(&artifact, "not it").unwrap();
    let entries: Vec<(String, PathBuf)> = ["Ferrofile.toml".to_owned()]
        .into_iter()
        .map(|n| (n.clone(), work.join(&n)))
        .chain(std::iter::once((
            format!(
                "artifacts/{}",
                artifact.file_name().unwrap().to_string_lossy()
            ),
            artifact.clone(),
        )))
        .collect();
    let damaged = world.dir.path().join("damaged.tar.gz");
    ferro_archive::create_tar_gz(&damaged, &entries).unwrap();
    let error = fresh.bundle_unpack(&damaged).unwrap_err().to_string();
    assert!(error.contains("does not have the SHA-256"), "{error}");
}

/// An upgrade ends the quarantine, also of a version that stays beside for a project; to
/// change to another version by hand does not.
#[test]
fn an_upgrade_ends_the_quarantine_of_a_version_a_project_holds() {
    use ferro_project::{PROJECT_FILE, Want};
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let project = world.dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let file = project.join(PROJECT_FILE);
    ferro_project::set(&file, "tool", &Want::parse("1.0").unwrap()).unwrap();
    ferro_project::remember(ferro.paths(), &file);
    let report = ferro.verify(&[], false, &mut Silent).unwrap();
    ferro.quarantine("tool", "suspicious", &report).unwrap();
    world.publish("tool", "1.1.0", &[]);
    drop(ferro);
    let mut ferro = world.ferro();
    let plan = ferro.plan_upgrade(&[]).unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    assert_eq!(ferro.versions("tool").unwrap().1.len(), 1);
    assert_eq!(ferro.quarantined().unwrap().len(), 0);
    assert!(ferro_platform::is_executable(
        &ferro.paths().bin().join("tool")
    ));
    let report = ferro.verify(&["tool".to_owned()], false, &mut Silent);
    assert!(!report.unwrap().packages[0].quarantined);
}

mod apart;
mod builds;
mod cache;
mod carried;
mod claimed;
mod followed;
mod halfway;
mod kept;
mod machine;
mod rules;
pub(crate) mod stopping;
