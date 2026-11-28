use ferro_testkit::{TempDir, TestServer, publish_tool};

use super::*;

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

    fn paths(&self) -> Paths {
        Paths::at(self.dir.path().join("ferro"))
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

#[test]
fn the_official_registry_is_known_out_of_the_box() {
    let world = World::new();
    let ferro = world.ferro();
    let info = ferro.info(&Target::parse("ripgrep").unwrap()).unwrap();
    assert_eq!(info.registry, "official");
    assert_eq!(info.platform, ferro.platform());
    assert!(
        info.binary
            .unwrap()
            .url
            .starts_with("https://github.com/BurntSushi/ripgrep/")
    );
    // Planned without touching the network.
    let plan = ferro
        .plan_install(
            &targets(&["ripgrep", "fd", "bat", "jq"]),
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
    drop(first);
    second.uninstall("tool", false).unwrap();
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
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    let status = |ferro: &Ferro, name: &str| {
        let check = ferro.doctor().into_iter().find(|c| c.name == name).unwrap();
        (check.status, check.detail)
    };
    // A new installation is healthy; its bin/ is just not on the PATH yet.
    for check in ferro.doctor() {
        let expected = if check.name == "PATH" {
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
