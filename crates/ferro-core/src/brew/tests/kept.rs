//! What an installed package still needs once Homebrew's catalog describes another version,
//! no longer has it, or is not there.

use ferro_brew::cask::CaskEntry;
use serde_json::json;

use super::*;
use crate::CaskOptions;

/// 1 December 2026, and the days after it.
const FIRST: i64 = 1_796_083_200;

/// The catalog of one day; the same one is never published twice.
fn publish_on(ferro: &Ferro, day: i64, formulas: Vec<BrewFormula>, casks: Vec<CaskEntry>) {
    let catalog = Catalog {
        generated_at: FIRST + (day - 1) * 24 * 3600,
        homebrew_version: format!("7.0.{day}"),
        formulas,
        casks,
        renames: [("former".to_owned(), "now".to_owned())].into(),
        ..Catalog::default()
    };
    let tag = ferro.brew_tag().unwrap();
    let file = ferro.brew_store(&tag).index_file();
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    Index::write(&file, &catalog, &tag).unwrap();
    fs::write(file.with_extension("etag"), "").unwrap();
}

/// The three ways a catalog has of not describing what is installed.
#[derive(Clone, Copy, Debug)]
enum Catalogs {
    Moved,
    Dropped,
    Absent,
}

const ALL: [Catalogs; 3] = [Catalogs::Moved, Catalogs::Dropped, Catalogs::Absent];

impl Catalogs {
    fn come(self, ferro: &Ferro, newer: Vec<BrewFormula>, casks: Vec<CaskEntry>) {
        match self {
            Catalogs::Moved => publish_on(ferro, 2, newer, casks),
            Catalogs::Dropped => publish_on(ferro, 2, Vec::new(), Vec::new()),
            Catalogs::Absent => {
                let tag = ferro.brew_tag().unwrap();
                let file = ferro.brew_store(&tag).index_file();
                fs::remove_file(file.with_extension("etag")).unwrap();
                fs::remove_file(file).unwrap();
            }
        }
    }
}

/// `a`, whose steps make `var/of-<version>`, linked to by `var/link`, which goes with it,
/// and whose service says its version too.
fn a(world: &World, version: &str) -> BrewFormula {
    let place = format!("of-{version}");
    BrewFormula {
        steps: vec![
            json!({ "type": "mkdir_p", "path": { "base": "var", "path": place } }),
            json!({ "type": "symlink", "uninstall": true, "force": true,
                "source": { "base": "var", "path": place },
                "target": { "base": "var", "path": format!("link-{version}") } }),
        ],
        service: Some(json!({
            "service_run_args": [["$HOMEBREW_PREFIX/opt/a/bin/a", version]],
        })),
        ..world.formula("a", version, &["b"])
    }
}

/// `a` and `b` at their first version, asked for and not. The packages come from the cache
/// alone from then on.
fn installed(world: &World) -> Ferro {
    let mut ferro = world.ferro();
    let formulas = vec![a(world, "1"), world.formula("b", "1", &[])];
    publish_on(&ferro, 1, formulas, Vec::new());
    assert_eq!(
        install(&mut ferro, &["a"], Mode::Install).unwrap(),
        ["b 1", "a 1"]
    );
    nowhere(&mut ferro);
    ferro
}

fn nowhere(ferro: &mut Ferro) {
    let closed = "http://127.0.0.1:9";
    ferro.set_config("homebrew.bottles", closed).unwrap();
}

/// The catalog of the next days.
fn newer(world: &World) -> Vec<BrewFormula> {
    vec![a(world, "2"), world.formula("b", "2", &[])]
}

fn entry(ferro: &Ferro, kind: &str, name: &str, version: &str) -> PathBuf {
    let entries = ferro.paths().root.join("homebrew/entries").join(kind);
    entries.join(name).join(version)
}

/// The versions that something is kept of.
fn kept(ferro: &Ferro, kind: &str, name: &str) -> Vec<String> {
    let directory = entry(ferro, kind, name, "x");
    let versions = fs::read_dir(directory.parent().unwrap());
    let versions = versions.into_iter().flatten().flatten();
    let mut versions: Vec<String> = versions
        .map(|v| v.file_name().into_string().unwrap())
        .collect();
    versions.sort();
    versions
}

#[test]
fn the_steps_are_those_of_the_version_that_is_installed() {
    for catalogs in ALL {
        let Some(world) = World::new() else { return };
        let mut ferro = installed(&world);
        let made = world.prefix().join("var/of-1");
        let again = |ferro: &mut Ferro| {
            fs::remove_dir(&made).unwrap();
            let messages = ferro.brew_postinstall("a").unwrap();
            assert!(made.is_dir(), "{catalogs:?}");
            assert!(!world.prefix().join("var/of-2").exists(), "{catalogs:?}");
            messages
        };
        // The catalog of today has this version: nothing to say.
        assert_eq!(again(&mut ferro), [""; 0]);
        catalogs.come(&ferro, newer(&world), Vec::new());
        let messages = again(&mut ferro);
        assert_eq!(
            messages,
            ["a: the steps are those of 1, as Homebrew's catalog of 2026-12-01 described it"],
            "{catalogs:?}"
        );

        // Nothing was kept, by an older FERRO: it is told, and what can be done.
        fs::remove_file(entry(&ferro, "formula", "a", "1")).unwrap();
        fs::remove_dir(&made).unwrap();
        let error = ferro.brew_postinstall("a").unwrap_err().to_string();
        let why = match catalogs {
            Catalogs::Moved => "Homebrew's catalog has 2 now: `ferro upgrade a`",
            Catalogs::Dropped => "Homebrew no longer publishes it",
            Catalogs::Absent => "the catalog of Homebrew cannot be used",
        };
        assert!(error.contains(why), "{error}");
        assert!(!made.exists());
    }
}

#[test]
fn a_service_is_that_of_the_version_that_is_installed() {
    let Some(world) = World::new() else { return };
    let ferro = installed(&world);
    let service = |ferro: &Ferro| {
        let place = ferro.brew_place().unwrap();
        let index = ferro.brew_known().unwrap();
        let keg = place.prefix.active("a").unwrap();
        let (service, from) = ferro
            .brew_service_of(&place, index.as_ref(), &keg)
            .unwrap()
            .unwrap();
        // Its last argument says of which version it is.
        let ends = |version: &str| service.unit().contains(&format!("/a\" \"{version}\""));
        let version = ["1", "2"].into_iter().find(|v| ends(v));
        (
            version.unwrap_or_else(|| panic!("{}", service.unit())),
            from,
        )
    };
    assert_eq!(service(&ferro), ("1", None));
    for catalogs in ALL {
        catalogs.come(&ferro, newer(&world), Vec::new());
        let (runs, from) = service(&ferro);
        assert_eq!(runs, "1", "{catalogs:?}");
        assert!(from.unwrap().contains("catalog of 2026-12-01"));
        let listed = ferro.brew_services().unwrap();
        assert_eq!((listed.len(), &*listed[0].name), (1, "a"), "{catalogs:?}");
    }
    // Nothing kept: that of the version there is now, which is told; then nothing.
    fs::remove_file(entry(&ferro, "formula", "a", "1")).unwrap();
    publish_on(&ferro, 3, newer(&world), Vec::new());
    let (runs, from) = service(&ferro);
    assert_eq!(runs, "2");
    assert!(from.unwrap().contains("nothing is kept"));
    publish_on(&ferro, 4, Vec::new(), Vec::new());
    let mut ferro = ferro;
    let error = ferro.brew_service("a", ServiceAction::Start).unwrap_err();
    assert!(
        error.to_string().contains("does not know whether"),
        "{error}"
    );
}

#[test]
fn what_a_version_did_is_undone_when_it_goes() {
    for catalogs in ALL {
        let Some(world) = World::new() else { return };
        let mut ferro = installed(&world);
        let link = world.prefix().join("var/link-1");
        assert!(link.is_symlink());
        catalogs.come(&ferro, newer(&world), Vec::new());
        ferro.brew_uninstall(&owned(&["a"]), false).unwrap();
        assert!(!link.is_symlink(), "{catalogs:?}");
        assert_eq!(kept(&ferro, "formula", "a"), [""; 0]);
        assert_eq!(kept(&ferro, "formula", "b"), ["1"]);
    }
}

#[test]
fn a_package_is_put_back_at_its_version_from_the_cache() {
    for catalogs in ALL {
        let Some(world) = World::new() else { return };
        let mut ferro = installed(&world);
        ferro.brew_pin("a", true).unwrap();
        ferro.brew_link("b", false, false).unwrap();
        let before = world.prefix().join("Cellar/a/1/INSTALL_RECEIPT.json");
        let needs = |text: String| {
            let receipt: serde_json::Value = serde_json::from_str(&text).unwrap();
            receipt["runtime_dependencies"].clone()
        };
        let before = needs(fs::read_to_string(before).unwrap());
        catalogs.come(&ferro, newer(&world), Vec::new());
        let program = world.prefix().join("Cellar/a/1/bin/a");
        let lost = world.prefix().join("Cellar/b/1/bin/b");
        fs::write(&program, "damaged").unwrap();
        fs::remove_file(&lost).unwrap();

        let plan = ferro
            .brew_plan(&owned(&["a", "b"]), Mode::Reinstall)
            .unwrap();
        let why = match catalogs {
            Catalogs::Moved => "Homebrew has 2 now (`ferro upgrade a`)",
            Catalogs::Dropped => "Homebrew no longer publishes it",
            Catalogs::Absent => "the catalog of Homebrew cannot be used",
        };
        let said = "a is put back at 1, as Homebrew's catalog of 2026-12-01 described it";
        let warning = plan.warnings.iter().find(|w| w.starts_with(said)).unwrap();
        assert!(warning.contains(why), "{warning}");
        assert!(plan.steps.iter().all(|s| s.replaces.is_none()), "{plan:?}");
        assert_eq!(
            install(&mut ferro, &["a", "b"], Mode::Reinstall).unwrap(),
            ["b 1", "a 1"],
            "{catalogs:?}"
        );
        assert!(fs::read_to_string(&program).unwrap().contains("echo 1"));
        assert!(lost.is_file());
        // As they were: asked for or not, pinned, linked, and with the same needs.
        let there = ferro.brew_list().unwrap();
        assert!(there[0].receipt.on_request() && !there[1].receipt.on_request());
        assert_eq!(there[0].pinned.as_deref(), Some("1"));
        assert!(there[0].linked && !there[1].linked);
        let after = there[0].keg.path.join("INSTALL_RECEIPT.json");
        assert_eq!(needs(fs::read_to_string(after).unwrap()), before);
        assert_eq!(kept(&ferro, "formula", "a"), ["1"]);

        let report = ferro.brew_verify(&[], true, &mut Silent).unwrap();
        assert!(report.intact(), "{report:?}");
        let notes: Vec<&String> = report.packages.iter().flat_map(|p| &p.notes).collect();
        assert!(notes.iter().all(|n| n.contains("Homebrew signed")));
    }
}

#[test]
fn what_is_put_back_is_checked_against_its_digest() {
    let Some(world) = World::new() else { return };
    let mut ferro = installed(&world);
    publish_on(&ferro, 2, newer(&world), Vec::new());
    let digest = world.formula("b", "1", &[]).bottle.unwrap().sha256;
    let cache = ArtifactCache::new(ferro.paths().cache());
    let archive = cache.lookup(&Sha256Hex::parse(&digest).unwrap()).unwrap();
    let another = tar_gz(&[Entry::bin("b/1/bin/b", "#!/bin/sh\necho other\n")]);
    fs::write(&archive, &another).unwrap();
    // The one of the cache is another file: it is not used, and there is no other here.
    let program = world.prefix().join("Cellar/b/1/bin/b");
    assert!(install(&mut ferro, &["b"], Mode::Reinstall).is_err());
    assert!(fs::read_to_string(&program).unwrap().contains("echo 1"));
    // Nor when it is what the server of the packages answers.
    let path = format!("/bottles/b/blobs/sha256:{digest}");
    world.server.serve(&path, another);
    let bottles = world.server.url("/bottles");
    ferro.set_config("homebrew.bottles", &bottles).unwrap();
    let error = install(&mut ferro, &["b"], Mode::Reinstall).unwrap_err();
    assert!(error.to_string().contains("SHA-256"), "{error}");
    assert!(fs::read_to_string(&program).unwrap().contains("echo 1"));
}

#[test]
fn the_policy_also_judges_what_is_put_back() {
    let Some(world) = World::new() else { return };
    let mut ferro = installed(&world);
    publish_on(&ferro, 2, newer(&world), Vec::new());
    deny(&mut ferro, "b");
    let error = ferro.brew_plan(&owned(&["b"]), Mode::Reinstall);
    let error = error.unwrap_err().to_string();
    assert!(error.contains("policy"), "{error}");
}

#[test]
fn the_catalog_of_today_comes_first_for_the_version_it_has() {
    let Some(world) = World::new() else { return };
    let mut ferro = installed(&world);
    let again = BrewFormula {
        steps: vec![json!({ "type": "mkdir_p", "path": { "base": "var", "path": "corrected" } })],
        ..world.formula("a", "1", &["b"])
    };
    publish_on(
        &ferro,
        2,
        vec![again, world.formula("b", "1", &[])],
        Vec::new(),
    );
    assert_eq!(ferro.brew_postinstall("a").unwrap(), [""; 0]);
    assert!(world.prefix().join("var/corrected").is_dir());
    let plan = ferro.brew_plan(&owned(&["a"]), Mode::Reinstall).unwrap();
    assert!(plan.warnings.is_empty() && plan.steps[0].kept.is_none());
}

#[test]
fn what_was_changed_by_hand_is_not_used() {
    let Some(world) = World::new() else { return };
    let mut ferro = installed(&world);
    publish_on(&ferro, 2, newer(&world), Vec::new());
    let bottles = world.server.url("/bottles");
    ferro.set_config("homebrew.bottles", &bottles).unwrap();
    let file = entry(&ferro, "formula", "a", "1");
    let text = fs::read_to_string(&file).unwrap();
    let other = fs::read_to_string(entry(&ferro, "formula", "b", "1")).unwrap();
    let changed = [
        text.replace("of-1", "of-9"),
        text[..text.len() / 2].to_owned(),
        text.replacen("entry 1", "entry 9", 1),
        other,
        String::new(),
    ];
    for changed in changed {
        fs::write(&file, changed).unwrap();
        let error = ferro.brew_postinstall("a").unwrap_err().to_string();
        assert!(error.contains("nothing is kept"), "{error}");
        // The newer version is what there is, and never in silence.
        let plan = ferro.brew_plan(&owned(&["a"]), Mode::Reinstall).unwrap();
        let step = plan.steps.iter().find(|s| s.formula.name == "a").unwrap();
        assert_eq!(step.replaces.as_deref(), Some("1"));
        let told = "a: nothing is kept of what Homebrew said of 1, so 2 takes its place";
        assert!(plan.warnings.iter().any(|w| w == told), "{plan:?}");
    }
    fs::write(&file, text).unwrap();
    assert!(ferro.brew_postinstall("a").is_ok());
}

#[test]
fn an_entry_goes_with_its_version() {
    let Some(world) = World::new() else { return };
    let mut ferro = installed(&world);
    let bottles = world.server.url("/bottles");
    ferro.set_config("homebrew.bottles", &bottles).unwrap();
    for (day, version) in [(2, "2"), (3, "3")] {
        let formulas = vec![a(&world, version), world.formula("b", version, &[])];
        publish_on(&ferro, day, formulas, Vec::new());
        install(&mut ferro, &["a", "b"], Mode::Upgrade).unwrap();
    }
    // One version back is kept, and what is known of it too.
    assert_eq!(kept(&ferro, "formula", "a"), ["2", "3"]);
    ferro.brew_switch("a", "2").unwrap();
    let messages = ferro.brew_postinstall("a").unwrap();
    assert!(
        messages[0].contains("catalog of 2026-12-02"),
        "{messages:?}"
    );
    ferro.brew_switch("a", "3").unwrap();
    // Homebrew removes one meanwhile.
    fs::remove_dir_all(world.prefix().join("Cellar/b/2")).unwrap();
    ferro.brew_cleanup(false).unwrap();
    assert_eq!(kept(&ferro, "formula", "a"), ["3"]);
    assert_eq!(kept(&ferro, "formula", "b"), ["3"]);
    ferro.brew_uninstall(&owned(&["a"]), false).unwrap();
    ferro.brew_autoremove().unwrap();
    let entries = ferro.paths().root.join("homebrew/entries/formula");
    assert_eq!(fs::read_dir(entries).unwrap().count(), 0);
}

#[test]
fn another_environment_serves_too() {
    let Some(world) = World::new() else { return };
    let first = installed(&world);
    let mut paths = Paths::profile(&first.paths().base, "work");
    paths
        .machine_policy
        .clone_from(&first.paths().machine_policy);
    let mut second = Ferro::open(paths).unwrap();
    for (key, value) in [
        ("homebrew.prefix", &*world.prefix().display().to_string()),
        ("homebrew.bottles", "http://127.0.0.1:9"),
        ("homebrew.api", "http://127.0.0.1:9"),
        ("download.retries", "0"),
    ] {
        second.set_config(key, value).unwrap();
    }
    publish_on(&second, 2, newer(&world), Vec::new());
    assert!(second.brew_postinstall("a").is_ok());
    assert_eq!(kept(&second, "formula", "a"), [""; 0]);
    install(&mut second, &["a"], Mode::Reinstall).unwrap();
    assert_eq!(kept(&second, "formula", "a"), ["1"]);
}

#[test]
fn what_homebrew_installed_is_kept_before_another_catalog_comes() {
    let Some(world) = World::new() else { return };
    let mut ferro = installed(&world);
    // By Homebrew itself, or by a FERRO that kept nothing.
    let entries = ferro.paths().root.join("homebrew/entries");
    fs::remove_dir_all(&entries).unwrap();
    // The new one cannot be had: what there is of the old one is kept first.
    assert!(ferro.brew_update().is_err());
    assert_eq!(kept(&ferro, "formula", "a"), ["1"]);
    assert_eq!(kept(&ferro, "formula", "b"), ["1"]);

    // The same when a command looks at a catalog that is a day old.
    fs::remove_dir_all(&entries).unwrap();
    let tag = ferro.brew_tag().unwrap();
    let etag = ferro.brew_store(&tag).index_file().with_extension("etag");
    let old = SystemTime::now() - Duration::from_secs(3 * 24 * 3600);
    let etag = fs::File::options().write(true).open(etag).unwrap();
    etag.set_modified(old).unwrap();
    drop(ferro);
    ferro = Ferro::open(world.paths()).unwrap();
    ferro.brew_index().unwrap();
    assert_eq!(kept(&ferro, "formula", "a"), ["1"]);
}

#[test]
fn what_is_missing_comes_back_with_a_package() {
    let Some(world) = World::new() else { return };
    let mut ferro = installed(&world);
    ferro.brew_uninstall(&owned(&["b"]), true).unwrap();
    // Without a catalog the package comes back all the same, and it is told.
    let formulas = vec![a(&world, "2"), world.formula("b", "1", &[])];
    Catalogs::Absent.come(&ferro, Vec::new(), Vec::new());
    let plan = ferro.brew_plan(&owned(&["a"]), Mode::Reinstall).unwrap();
    assert_eq!(plan.steps.len(), 1);
    let told = "a needs b, which is not installed";
    assert!(plan.warnings.iter().any(|w| w == told), "{plan:?}");
    publish_on(&ferro, 2, formulas, Vec::new());
    assert_eq!(
        install(&mut ferro, &["a"], Mode::Reinstall).unwrap(),
        ["b 1", "a 1"]
    );
    assert!(!ferro.brew_need("b").unwrap().receipt.on_request());
}

#[test]
fn a_package_homebrew_disabled_since_can_be_put_back() {
    let Some(world) = World::new() else { return };
    let mut ferro = installed(&world);
    let disabled = |formula: BrewFormula| BrewFormula {
        disabled: Some(ferro_brew::Retired {
            date: "2026-12-02".to_owned(),
            because: "is not maintained upstream".to_owned(),
            replacement: None,
        }),
        ..formula
    };
    for version in ["1", "2"] {
        let formulas = vec![
            disabled(a(&world, version)),
            world.formula("b", version, &[]),
        ];
        publish_on(&ferro, 2, formulas, Vec::new());
        let plan = ferro.brew_plan(&owned(&["a"]), Mode::Reinstall).unwrap();
        assert!(plan.warnings[0].contains("disabled it"), "{plan:?}");
        assert_eq!(
            install(&mut ferro, &["a"], Mode::Reinstall).unwrap(),
            ["a 1"]
        );
    }
    // It is only for what is there.
    ferro.brew_uninstall(&owned(&["a"]), false).unwrap();
    assert!(ferro.brew_plan(&owned(&["a"]), Mode::Reinstall).is_err());
}

#[test]
fn a_package_that_is_gone_is_still_described() {
    let Some(world) = World::new() else { return };
    let ferro = installed(&world);
    for catalogs in [Catalogs::Dropped, Catalogs::Absent] {
        catalogs.come(&ferro, Vec::new(), Vec::new());
        let info = ferro.brew_info("a").unwrap();
        assert_eq!(info.kept.as_deref(), Some("2026-12-01"));
        assert_eq!(
            (info.formula.version, info.closure),
            ("1".into(), owned(&["b"]))
        );
        assert_eq!(
            info.refusal.is_some(),
            matches!(catalogs, Catalogs::Dropped)
        );
        // Only what is installed.
        assert!(ferro.brew_info("other").is_err());
    }
}

#[test]
fn a_package_with_another_name_now_keeps_its_own_when_it_is_put_back() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    publish_on(
        &ferro,
        1,
        vec![world.formula("former", "1", &[])],
        Vec::new(),
    );
    install(&mut ferro, &["former"], Mode::Install).unwrap();
    publish_on(&ferro, 2, vec![world.formula("now", "2", &[])], Vec::new());
    let plan = ferro.brew_plan(&owned(&["former"]), Mode::Reinstall);
    let plan = plan.unwrap();
    assert!(plan.warnings[0].contains("called now"), "{plan:?}");
    assert_eq!(
        install(&mut ferro, &["former"], Mode::Reinstall).unwrap(),
        ["former 1"]
    );
    install(&mut ferro, &["former"], Mode::Upgrade).unwrap();
    assert_eq!(kept(&ferro, "formula", "former"), [""; 0]);
    assert_eq!(kept(&ferro, "formula", "now"), ["2"]);
}

/// A font, the same on every system.
fn font(world: &World, version: &str) -> CaskEntry {
    let archive = tar_gz(&[Entry::file("Test.ttf", version)]);
    let sha256 = sha256(&archive);
    CaskEntry {
        token: "font-test".into(),
        version: version.into(),
        urls: vec![world.server.serve(&format!("/{version}.tar.gz"), archive)],
        sha256: Some(sha256),
        artifacts: vec![json!({ "font": ["Test.ttf"] })],
        ..CaskEntry::default()
    }
}

#[test]
fn an_application_is_put_back_at_its_version() {
    for catalogs in ALL {
        let Some(world) = World::new() else { return };
        let mut ferro = world.ferro();
        let fonts = world.dir.path().join("fonts");
        let options = CaskOptions {
            places: vec![("fontdir".to_owned(), fonts.display().to_string())],
            ..CaskOptions::default()
        };
        let names = owned(&["font-test"]);
        let again = |ferro: &mut Ferro| -> Result<Vec<String>, Error> {
            let plan = ferro.cask_plan(&names, Mode::Reinstall, &options)?;
            ferro.cask_install(&plan, &options, &mut Silent)?;
            Ok(plan.warnings)
        };
        let read = || fs::read_to_string(fonts.join("Test.ttf")).unwrap();
        publish_on(&ferro, 1, Vec::new(), vec![font(&world, "1")]);
        let plan = ferro.cask_plan(&names, Mode::Install, &options).unwrap();
        ferro.cask_install(&plan, &options, &mut Silent).unwrap();
        assert_eq!(kept(&ferro, "cask", "font-test"), ["1"]);
        assert_eq!(again(&mut ferro).unwrap(), [""; 0]);

        catalogs.come(&ferro, Vec::new(), vec![font(&world, "2")]);
        fs::write(fonts.join("Test.ttf"), "damaged").unwrap();
        // Its file is in the cache: its vendor is not asked.
        world.server.serve("/1.tar.gz", b"other".to_vec());
        let warnings = again(&mut ferro).unwrap();
        assert!(
            warnings[0].contains("put back at 1, as Homebrew's catalog of 2026-12-01"),
            "{warnings:?}"
        );
        assert_eq!(read(), "1", "{catalogs:?}");
        let described = ferro.cask_info("font-test").unwrap();
        let kept_day = (!matches!(catalogs, Catalogs::Moved)).then_some("2026-12-01");
        assert_eq!(described.kept.as_deref(), kept_day);

        // Nothing kept: the newer one, which is told, or a refusal.
        fs::remove_file(entry(&ferro, "cask", "font-test", "1")).unwrap();
        match (catalogs, again(&mut ferro)) {
            (Catalogs::Moved, Ok(warnings)) => {
                assert!(warnings[0].contains("so 2 takes its place"), "{warnings:?}");
                assert_eq!(read(), "2");
                assert_eq!(kept(&ferro, "cask", "font-test"), ["2"]);
            }
            (Catalogs::Moved, Err(error)) => panic!("{error}"),
            (_, again) => assert!(again.is_err(), "{catalogs:?}"),
        }
        ferro
            .cask_uninstall(&names, false, false, &options)
            .unwrap();
        assert_eq!(kept(&ferro, "cask", "font-test"), [""; 0]);
    }
}

#[test]
fn an_application_without_a_digest_is_not_taken_for_its_version() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let fonts = world.dir.path().join("fonts").display().to_string();
    let options = CaskOptions {
        places: vec![("fontdir".to_owned(), fonts)],
        ..CaskOptions::default()
    };
    let names = owned(&["font-test"]);
    let unsigned = CaskEntry {
        sha256: None,
        ..font(&world, "1")
    };
    publish_on(&ferro, 1, Vec::new(), vec![unsigned]);
    let plan = ferro.cask_plan(&names, Mode::Install, &options).unwrap();
    ferro.cask_install(&plan, &options, &mut Silent).unwrap();
    for catalogs in [Catalogs::Dropped, Catalogs::Absent] {
        catalogs.come(&ferro, Vec::new(), Vec::new());
        assert!(ferro.cask_plan(&names, Mode::Reinstall, &options).is_err());
    }
}

#[test]
fn an_application_that_another_needs_does_not_go_without_a_catalog() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let fonts = world.dir.path().join("fonts").display().to_string();
    let options = CaskOptions {
        places: vec![("fontdir".to_owned(), fonts)],
        ..CaskOptions::default()
    };
    let archive = tar_gz(&[Entry::file("Other.ttf", "1")]);
    let mut other = CaskEntry {
        token: "font-other".into(),
        sha256: Some(sha256(&archive)),
        urls: vec![world.server.serve("/other.tar.gz", archive)],
        artifacts: vec![json!({ "font": ["Other.ttf"] })],
        ..font(&world, "1")
    };
    other.depends_on.casks = owned(&["font-test"]);
    publish_on(&ferro, 1, Vec::new(), vec![font(&world, "1"), other]);
    let names = owned(&["font-other"]);
    let plan = ferro.cask_plan(&names, Mode::Install, &options).unwrap();
    ferro.cask_install(&plan, &options, &mut Silent).unwrap();
    for catalogs in [Catalogs::Dropped, Catalogs::Absent] {
        catalogs.come(&ferro, Vec::new(), Vec::new());
        let refused = ferro.cask_removal(&owned(&["font-test"]), false);
        assert!(
            matches!(refused, Err(Error::BrewNeeded { .. })),
            "{refused:?}"
        );
    }
}
