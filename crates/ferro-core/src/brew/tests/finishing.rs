//! What comes once the packages are in place.

use ferro_brew::pour::Linking;
use ferro_brew::{Bottle, Catalog};
use ferro_installer::Silent;
use ferro_model::InstalledPackage;
use ferro_testkit::{Entry, TempDir, sha256, tar_gz};
use serde_json::{Value, json};

use super::super::*;
use crate::Paths;

/// A prefix of Homebrew, and a FERRO that has its catalog and its bottles already.
struct World {
    dir: TempDir,
    ferro: Ferro,
    formulas: Vec<BrewFormula>,
}

impl World {
    fn new() -> World {
        let dir = TempDir::new("core-brew");
        let mut ferro = Ferro::open(Paths::at(dir.path().join("ferro"))).unwrap();
        let prefix = dir.path().join("prefix");
        std::fs::create_dir_all(prefix.join("Cellar")).unwrap();
        let prefix = prefix.display().to_string();
        ferro.set_config("homebrew.prefix", &prefix).unwrap();
        World {
            dir,
            ferro,
            formulas: Vec::new(),
        }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join("prefix").join(path)
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.at("log")).unwrap_or_default()
    }

    /// Publishes a package with a program that writes in the log.
    fn publish(&mut self, name: &str, program: &str, says: &str, steps: Value) {
        let script = format!("#!/bin/sh\necho {says} >> @@HOMEBREW_PREFIX@@/log\n");
        let archive = tar_gz(&[Entry::bin(&format!("{name}/1.0/{program}"), &script)]);
        let digest = sha256(&archive);
        let file = self.dir.path().join(&digest);
        std::fs::write(&file, archive).unwrap();
        ArtifactCache::new(self.ferro.paths.cache())
            .store(&file, &Sha256Hex::parse(&digest).unwrap())
            .unwrap();
        self.formulas.push(BrewFormula {
            name: name.into(),
            version: "1.0".into(),
            bottle: Some(Bottle {
                sha256: digest,
                cellar: ":any".into(),
                tag: None,
            }),
            steps: steps.as_array().unwrap().clone(),
            ..BrewFormula::default()
        });
        let catalog = Catalog {
            formulas: self.formulas.clone(),
            ..Catalog::default()
        };
        let tag = self.ferro.brew_tag().unwrap();
        let index = self.ferro.brew_store(&tag).index_file();
        std::fs::create_dir_all(index.parent().unwrap()).unwrap();
        Index::write(&index, &catalog, &tag).unwrap();
    }

    /// All that is published, in that order.
    fn plan(&self) -> Plan {
        let step = |formula: &BrewFormula| plan::Step {
            formula: formula.clone(),
            on_request: true,
            replaces: None,
            linking: Linking::Full,
            unlink: Vec::new(),
            kept: None,
        };
        Plan {
            steps: self.formulas.iter().map(step).collect(),
            ..Plan::default()
        }
    }

    fn has(&self, name: &str) {
        let keg = self.at("Cellar").join(name).join("1.0");
        std::fs::create_dir_all(&keg).unwrap();
        std::fs::write(keg.join("INSTALL_RECEIPT.json"), "{}").unwrap();
    }
}

fn schemas() -> Value {
    json!([{"type": "compile_gsettings_schemas",
        "path": {"base": "homebrew_prefix", "path": "share/schemas"}}])
}

#[test]
fn what_packages_share_is_done_once_even_if_one_fails() {
    let mut world = World::new();
    world.publish("glib", "bin/glib-compile-schemas", "schemas", json!([]));
    let find = json!([{"type": "run", "command": {"base": "libexec", "path": "post-install"}}]);
    world.publish(
        "ca-certificates",
        "libexec/post-install",
        "$(command -v openssl || echo none)",
        find,
    );
    world.publish("openssl@4", "bin/openssl", "", json!([]));
    world.publish("app", "bin/app", "", schemas());
    world.publish("other", "bin/other", "", schemas());
    let whole = world.plan();
    world.publish("broken", "bin/broken", "", schemas());

    // Its place is taken: it cannot be put there, and is the last one tried.
    std::fs::write(world.at("Cellar/broken"), "").unwrap();
    let plan = world.plan();
    let error = world.ferro.brew_install(&plan, false, &mut Silent);
    assert!(error.is_err());
    // On Linux the certificates wait for `openssl`, which this machine may have not.
    let log = world.log();
    let lines: Vec<&str> = log.lines().collect();
    if world.ferro.brew_tag().unwrap().is_linux() {
        assert_eq!(lines[0], world.at("bin/openssl").display().to_string());
    }
    assert_eq!(lines.len(), 2, "{log}");
    assert_eq!(lines[1], "schemas");
    assert!(!world.at("Cellar/.ferro/unfinished").exists());
    let report = world.ferro.brew_verify(&[], false, &mut Silent).unwrap();
    let verdicts: Vec<_> = report.packages.iter().map(|p| p.verdict).collect();
    assert_eq!(verdicts, ["verified"; 5]);

    // Interrupted when all were in place, and only `ca-certificates` was finished.
    let place = world.ferro.brew_place().unwrap();
    let task = |step: &plan::Step| Task {
        name: step.formula.name.clone(),
        version: step.formula.version.clone(),
        steps: step.formula.steps.clone(),
        url: String::new(),
        sha256: String::new(),
    };
    let tasks = whole.steps.iter().map(task).collect();
    let mut unfinished = Unfinished::begin(&place.prefix, tasks).unwrap();
    unfinished.done("ca-certificates");
    drop(unfinished);
    std::fs::remove_file(world.at("log")).unwrap();
    world.ferro.brew_forget("app");
    world.ferro.brew_cleanup(false).unwrap();
    assert_eq!(world.log(), "schemas\n");
    assert!(!world.at("Cellar/.ferro/unfinished").exists());
    let report = world
        .ferro
        .brew_verify(&["app".to_owned()], false, &mut Silent);
    assert_eq!(report.unwrap().packages[0].verdict, "verified");
    world.ferro.brew_cleanup(false).unwrap();
    assert_eq!(world.log(), "schemas\n");
}

#[test]
fn the_same_program_under_another_name_is_known() {
    let mut world = World::new();
    world.publish("git-delta", "bin/delta", "", json!([]));
    // Each name is one of FERRO's registry.
    for (ours, _) in crate::takeover::SAME {
        let spec = ferro_model::PackageSpec::parse(ours).unwrap();
        // Offered, or withdrawn since.
        match world.ferro.registries.find(&spec) {
            Ok(found) => assert_eq!(found.registry, "official"),
            Err(ferro_registry::RegistryError::Withdrawn { .. }) => {}
            Err(other) => panic!("{other}"),
        }
    }
    // Homebrew's `task` is another program than FERRO's.
    world.has("task");
    assert_eq!(world.ferro.brew_takes("task").unwrap(), None);
    world.has("go-task");
    let theirs = world.ferro.brew_takes("task").unwrap();
    assert_eq!(theirs.as_deref(), Some("go-task"));

    assert_eq!(world.ferro.brew_twin("git-delta").unwrap(), None);
    let mut package = InstalledPackage {
        name: "delta".to_owned(),
        version: "0.18.2".to_owned(),
        description: String::new(),
        license: None,
        homepage: None,
        registry: "mine".to_owned(),
        source_url: String::new(),
        sha256: String::new(),
        explicit: true,
        installed_at: 0,
        bins: Vec::new(),
        dependencies: Vec::new(),
        formula: None,
        built: false,
        signed_by: None,
        attestation: None,
        made_with: None,
        files: Vec::new(),
    };
    world.ferro.db.record_installed(&package).unwrap();
    assert_eq!(world.ferro.brew_twin("git-delta").unwrap(), None);
    package.registry = "official".to_owned();
    world.ferro.db.record_installed(&package).unwrap();
    let warning = world.ferro.brew_twin("git-delta").unwrap().unwrap();
    assert!(warning.contains("delta 0.18.2"), "{warning}");
    assert_eq!(world.ferro.brew_twin("jq").unwrap(), None);
    // FERRO's own stays the one it takes care of under that name.
    assert_eq!(world.ferro.brew_takes("delta").unwrap(), None);
}
