//! What Homebrew does at the same moment.

use ferro_brew::{Bottle, Catalog};
use ferro_testkit::{Entry, TempDir, tar_gz};

use super::super::*;

/// A FERRO that knows `library` and `tool`, which needs it; their archives are in
/// its cache, as if they had been downloaded.
fn world(dir: &Path) -> (Ferro, Vec<BrewFormula>) {
    let mut ferro = Ferro::open(ferro_config::Paths::at(dir.join("ferro"))).unwrap();
    let prefix = dir.join("prefix").display().to_string();
    ferro.set_config("homebrew.prefix", &prefix).unwrap();
    let cache = ArtifactCache::new(ferro.paths.cache());
    let formula = |name: &str, needs: &[&str]| {
        let archive = dir.join("archive");
        let script = Entry::bin(&format!("{name}/1.0/bin/{name}"), "#!/bin/sh\n");
        std::fs::write(&archive, tar_gz(&[script])).unwrap();
        let digest = ferro_security::hash_file(&archive).unwrap();
        cache.store(&archive, &digest).unwrap();
        BrewFormula {
            name: name.to_owned(),
            version: "1.0".to_owned(),
            dependencies: needs.iter().map(|n| (*n).to_owned()).collect(),
            bottle: Some(Bottle {
                sha256: digest.as_str().to_owned(),
                cellar: ":any".to_owned(),
                tag: None,
            }),
            ..BrewFormula::default()
        }
    };
    let formulas = vec![formula("library", &[]), formula("tool", &["library"])];
    let catalog = Catalog {
        homebrew_version: "7.0.0".to_owned(),
        formulas: formulas.clone(),
        ..Catalog::default()
    };
    let tag = ferro.brew_tag().unwrap();
    Index::write(&ferro.brew_store(&tag).index_file(), &catalog, &tag).unwrap();
    (ferro, formulas)
}

fn plan(formula: &BrewFormula) -> Plan {
    Plan {
        steps: vec![plan::Step {
            formula: formula.clone(),
            replaces: None,
            on_request: true,
            linking: pour::Linking::Full,
            unlink: Vec::new(),
            kept: None,
        }],
        ..Plan::default()
    }
}

#[test]
fn what_a_package_needs_cannot_go_while_it_is_installed() {
    let dir = TempDir::new("core-brew-needs");
    let (mut ferro, formulas) = world(dir.path());
    let mut install = |formula| {
        let done = ferro.brew_install(&plan(formula), false, &mut ferro_installer::Silent);
        done.map(|done| done.len()).map_err(|e| e.to_string())
    };
    // Removed between the plan and now.
    let error = install(&formulas[1]).unwrap_err();
    assert!(error.starts_with("library, which is needed"), "{error}");
    assert_eq!(install(&formulas[0]), Ok(1));

    // Homebrew is removing it.
    let prefix = Prefix::new(&dir.path().join("prefix"));
    let homebrew = survey::locked(&prefix, &["library".to_owned()]).unwrap();
    let error = install(&formulas[1]).unwrap_err();
    assert!(error.contains("working on library"), "{error}");
    drop(homebrew);
    assert_eq!(install(&formulas[1]), Ok(1));
    assert!(prefix.root().join("bin/tool").is_file());
}

#[test]
fn what_homebrew_installed_again_is_not_said_to_be_modified() {
    let dir = TempDir::new("core-brew-again");
    let (mut ferro, formulas) = world(dir.path());
    let silent = &mut ferro_installer::Silent;
    ferro
        .brew_install(&plan(&formulas[0]), false, silent)
        .unwrap();
    let verdict = || {
        let report = ferro.brew_verify(&[], false, &mut ferro_installer::Silent);
        report.unwrap().packages[0].verdict
    };
    assert_eq!(verdict(), "verified");
    let keg = Prefix::new(&dir.path().join("prefix")).keg("library", "1.0");
    std::fs::write(keg.path.join("bin/library"), "#!/bin/dash\n").unwrap();
    assert_eq!(verdict(), "modified");
    let origin = Origin {
        time: 12,
        ..Origin::default()
    };
    let receipt = ferro_brew::Receipt::poured(&formulas[0], &origin);
    receipt.write(&keg.path).unwrap();
    assert_eq!(verdict(), "attention");
}

/// What an interrupted installation had left to do waits for Homebrew too.
#[test]
fn an_unfinished_installation_waits_for_homebrew() {
    let dir = TempDir::new("core-brew-waits");
    let (mut ferro, formulas) = world(dir.path());
    let silent = &mut ferro_installer::Silent;
    ferro
        .brew_install(&plan(&formulas[0]), false, silent)
        .unwrap();
    let prefix = Prefix::new(&dir.path().join("prefix"));
    let task = Task {
        name: "library".to_owned(),
        version: "1.0".to_owned(),
        steps: Vec::new(),
        url: String::new(),
        sha256: String::new(),
    };
    drop(unfinished::Unfinished::begin(&prefix, vec![task]).unwrap());
    let homebrew = survey::locked(&prefix, &["library".to_owned()]).unwrap();
    ferro.brew_cleanup(false).unwrap();
    assert!(unfinished::left(&prefix).is_some());
    // Another installation would take its place in the only file there is for it.
    let error = ferro.brew_install(&plan(&formulas[1]), false, silent);
    let error = error.map(|_| ()).unwrap_err().to_string();
    assert!(error.contains("working on library"), "{error}");
    assert!(unfinished::left(&prefix).is_some());
    drop(homebrew);
    ferro.brew_cleanup(false).unwrap();
    assert!(unfinished::left(&prefix).is_none());
}

/// A name that is not installed is refused as such, and nothing is made in a prefix which
/// may be of someone else, or not be there.
#[test]
fn what_is_not_installed_is_said_before_anything_is_written() {
    let dir = TempDir::new("core-brew-absent");
    let (mut ferro, _) = world(dir.path());
    let absent = || "absent".to_owned();
    let mut errors = vec![
        ferro.brew_pin("absent", true).map(drop).unwrap_err(),
        ferro.brew_pin("absent", false).map(drop).unwrap_err(),
        ferro
            .brew_link("absent", true, false)
            .map(drop)
            .unwrap_err(),
        ferro
            .brew_link("absent", false, false)
            .map(drop)
            .unwrap_err(),
        ferro.brew_switch("absent", "1.0").map(drop).unwrap_err(),
        ferro.brew_postinstall("absent").map(drop).unwrap_err(),
    ];
    let removed = ferro.brew_uninstall(&[absent()], false);
    errors.push(removed.map(drop).unwrap_err());
    for error in errors {
        assert!(error.to_string().contains("not installed"), "{error}");
    }
    assert!(!dir.path().join("prefix").exists());
}
