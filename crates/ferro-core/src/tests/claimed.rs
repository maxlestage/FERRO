//! The registry a bundle names for a formula it holds is a claim: without anything here that
//! shows it, the formula is that of a file, and the registry can still refuse it.

use super::*;

/// The registry `company`, signed, with `tool` 1.0.0: its directory and its two keys.
struct Company {
    directory: PathBuf,
    secret: PathBuf,
    public: String,
}

impl Company {
    fn new(world: &World) -> Company {
        let secret = world.dir.path().join("company.key");
        let company = Company {
            public: generate_key(&secret).unwrap().to_string(),
            directory: world.dir.path().join("company"),
            secret,
        };
        company.publish(world, "1.0.0");
        company
    }

    fn publish(&self, world: &World, version: &str) -> PathBuf {
        let root = world.dir.path();
        let file = publish_tool(&world.server, root, "company", "tool", version, &[]);
        self.sign();
        file
    }

    fn sign(&self) {
        sign_registry(&self.directory, &self.secret, 30).unwrap();
    }

    fn add(&self, ferro: &mut Ferro) {
        let directory = self.directory.to_str().unwrap();
        let key = Some(self.public.as_str());
        ferro.tap_add("company", directory, key).unwrap();
    }
}

/// Another machine, which has nothing yet.
fn elsewhere(world: &World) -> Ferro {
    Ferro::open(Paths::at(world.dir.path().join("elsewhere"))).unwrap()
}

/// A bundle that holds `formula`, and says it comes from `registry`.
fn claims(registry: &str, formula: &Formula) -> Bundle {
    Bundle {
        schema: BUNDLE_SCHEMA,
        created: "2026-12-24".to_owned(),
        taps: Vec::new(),
        packages: vec![BundlePackage {
            name: formula.package.name.clone(),
            version: formula.package.version.clone(),
            registry: registry.to_owned(),
            explicit: true,
            pinned: false,
            formula_sha256: formula_digest(formula),
            formula: Some(ferro_formula::to_toml(formula)),
            built: false,
        }],
        platform: None,
        ferro: None,
        services: Vec::new(),
        homebrew: None,
    }
}

fn mine(world: &World, version: &str) -> Formula {
    ferro_formula::parse(&served_formula(world, "tool", version), "tool").unwrap()
}

fn rule(ferro: &mut Ferro, text: &str) {
    let policy = Policy::parse(text, "test").unwrap();
    ferro.policy_apply(&policy).unwrap();
}

fn refused(ferro: &Ferro, bundle: &Bundle, why: &str) {
    let refused = ferro.plan_bundle(bundle).unwrap_err().to_string();
    assert!(refused.contains(why), "{refused}");
}

fn registry_of(ferro: &Ferro) -> String {
    ferro.installed("tool").unwrap().unwrap().registry
}

#[test]
fn a_bundle_does_not_choose_the_registry_of_what_it_holds() {
    let world = World::new();
    let mut ferro = world.ferro();
    let bundle = claims("official", &mine(&world, "1.0.0"));
    for policy in [
        "[registries]\nallow = [\"official\"]\n",
        "[security]\nrequire_signed_registry = true\n",
    ] {
        rule(&mut ferro, policy);
        refused(
            &ferro,
            &bundle,
            "it is said to come from registry `official`, and nothing here shows it (the one here does not have it, `ferro update official` may bring it). It counts as a formula file: ",
        );
    }
    assert!(ferro.bundle_sync(&bundle, false, &mut Silent).is_err());
    assert!(ferro.list().unwrap().is_empty());

    // Without a policy, it is installed for what it is, which is told.
    ferro.policy_clear().unwrap();
    let synced = ferro.bundle_sync(&bundle, false, &mut Silent).unwrap();
    assert_eq!(synced.installed, ["tool 1.0.0"]);
    assert!(
        synced.notes[0].starts_with(
            "nothing here shows that tool comes from registry `official`, as the bundle says"
        ),
        "{:?}",
        synced.notes
    );
    assert_eq!(registry_of(&ferro), "file");
    // As the bundle says, all the same: there is nothing more to do.
    assert!(ferro.bundle_diff(&bundle).unwrap().is_empty());
    let mut named = bundle.clone();
    named.packages[0].formula = None;
    for bundle in [&bundle, &named] {
        let again = ferro.bundle_sync(bundle, false, &mut Silent).unwrap();
        assert_eq!(again, Synced::default());
    }
    // The next bundle does not repeat the claim.
    let next = ferro.bundle_export().unwrap();
    assert_eq!(next.packages[0].registry, "file");
    assert!(next.packages[0].formula.is_some());
}

/// One that is in the catalog here is from there, whoever brings it.
#[test]
fn a_formula_the_registry_here_has_is_its_own() {
    let world = World::new();
    let company = Company::new(&world);
    let mut ferro = world.ferro();
    company.add(&mut ferro);
    let strict = "[security]\nrequire_signed_registry = true\n";
    rule(&mut ferro, strict);
    let formulas = ferro.registries.formulas();
    let known: Vec<(String, Formula)> = formulas
        .filter(|(from, formula)| {
            *from == "company" || unusable_here(&ferro, formula).is_none() && *from == "official"
        })
        .map(|(from, formula)| (from.to_owned(), formula.clone()))
        .filter(|(_, formula)| formula.dependencies.packages.is_empty())
        .collect();
    assert!(known.iter().any(|(from, _)| from == "company") && known.len() > 10);
    for (from, formula) in &known {
        let plan = ferro.plan_bundle(&claims(from, formula)).unwrap();
        assert_eq!(plan.steps[0].registry, *from);
        assert!(plan.notes.is_empty(), "{:?}", plan.notes);
    }
    // With one letter of it changed, it is not.
    let mut changed = known[0].1.clone();
    changed.package.description.push('.');
    refused(&ferro, &claims(&known[0].0, &changed), "formula file");
}

fn unusable_here(ferro: &Ferro, formula: &Formula) -> Option<String> {
    crate::plan::unusable(formula, ferro.platform)
}

/// It would be a way round a withdrawal: a registry that withdrew a version has its formula
/// no more, so the claim of the bundle is one that nothing shows.
#[test]
fn a_version_withdrawn_since_stays_refused_under_the_name_claimed() {
    let world = World::new();
    let company = Company::new(&world);
    let mut ferro = world.ferro();
    company.add(&mut ferro);
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let file = world.dir.path().join("env.tar.gz");
    ferro.bundle_pack(&file, false).unwrap();
    company.publish(&world, "1.0.1");
    let request = WithdrawalRequest {
        name: "tool",
        version: Some("1.0.0"),
        severity: WithdrawalSeverity::Dangerous,
        reason: "it sends the environment away",
        instead: None,
    };
    withdraw_version(&company.directory, &request).unwrap();
    company.sign();

    let mut other = elsewhere(&world);
    company.add(&mut other);
    let bundle = other.bundle_unpack(&file).unwrap();
    let why = "tool cannot be installed: registry `company` withdrew 1.0.0 on";
    refused(&other, &bundle, why);
    assert!(other.bundle_sync(&bundle, false, &mut Silent).is_err());
    assert!(other.list().unwrap().is_empty());
    // Whatever a policy says of formula files.
    rule(&mut other, "[security]\nrequire_signed_registry = true\n");
    refused(&other, &bundle, why);
}

#[test]
fn a_policy_is_asked_about_the_registry_claimed_too() {
    let world = World::new();
    let mut ferro = world.ferro();
    let bundle = claims("company", &mine(&world, "1.0.0"));
    rule(&mut ferro, "[registries]\ndeny = [\"company\"]\n");
    refused(&ferro, &bundle, "its registry `company` is denied");
    rule(&mut ferro, "[registries]\nallow = [\"company\"]\n");
    refused(
        &ferro,
        &bundle,
        "from registry `company`, and nothing here shows it (it is not here, `ferro tap add` adds it). It counts as a formula file: its registry `file` is not allowed",
    );
}

/// What was installed here from a registry is still its own once it offers it no more.
#[test]
fn what_was_installed_here_keeps_its_registry() {
    let world = World::new();
    let company = Company::new(&world);
    let mut ferro = world.ferro();
    company.add(&mut ferro);
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let file = world.dir.path().join("env.tar.gz");
    ferro.bundle_pack(&file, false).unwrap();
    ferro.uninstall("tool", false).unwrap();
    let only = |version: &str| {
        std::fs::remove_dir_all(company.directory.join("formulas/tool")).unwrap();
        company.publish(&world, version);
    };
    only("2.0.0");
    drop(ferro);

    let mut ferro = world.ferro();
    rule(&mut ferro, "[security]\nrequire_signed_registry = true\n");
    let bundle = ferro.bundle_unpack(&file).unwrap();
    let synced = ferro.bundle_sync(&bundle, false, &mut Silent).unwrap();
    assert_eq!((synced.installed.len(), synced.notes.len()), (1, 0));
    assert_eq!(registry_of(&ferro), "company");
    // On a machine that never had it, nothing shows it.
    let mut other = elsewhere(&world);
    company.add(&mut other);
    let bundle = other.bundle_unpack(&file).unwrap();
    other.bundle_sync(&bundle, false, &mut Silent).unwrap();
    assert_eq!(registry_of(&other), "file");
    // It is upgraded all the same, from the only registry that has its name.
    assert!(other.outdated().unwrap().is_empty());
    let plan = other.plan_upgrade(&[]).unwrap();
    assert_eq!(plan.steps[0].formula.package.version, "2.0.0");
    assert_eq!(plan.steps[0].registry, "company");

    // Kept beside another version, it is known too.
    let mut third = Ferro::open(Paths::at(world.dir.path().join("third"))).unwrap();
    only("1.0.0");
    company.publish(&world, "2.0.0");
    company.add(&mut third);
    install(&mut third, &["tool"], InstallOptions::default()).unwrap();
    let plan = third.plan_side_by_side("tool@1.0.0").unwrap();
    third.install_side_by_side(&plan, &mut Silent).unwrap();
    only("2.0.0");
    drop(third);
    let third = Ferro::open(Paths::at(world.dir.path().join("third"))).unwrap();
    let plan = third.plan_bundle(&bundle).unwrap();
    assert_eq!(plan.steps[0].registry, "company");
}

/// The history of a FERRO that believed the bundles says the same thing as they did, but
/// credits no key.
#[test]
fn what_an_older_ferro_believed_shows_nothing_of_a_signed_registry() {
    let world = World::new();
    let company = Company::new(&world);
    let mut ferro = world.ferro();
    company.add(&mut ferro);
    let formula = mine(&world, "7.0.0");
    let recorded = |ferro: &Ferro, registry: &str, signed_by: Option<&str>| {
        let id = ferro.db.begin("install", "tool", "7.0.0").unwrap();
        let package = ferro_model::PackageState {
            version: "7.0.0".to_owned(),
            formula: Some(ferro_formula::to_toml(&formula)),
            registry: registry.to_owned(),
            explicit: true,
            signed_by: signed_by.map(str::to_owned),
            built: false,
        };
        let snapshot = ferro_model::Snapshot {
            package,
            previous: None,
        };
        ferro.db.set_snapshot(id, &snapshot).unwrap();
        ferro
            .db
            .finish(id, TransactionStatus::Committed, None)
            .unwrap();
    };
    let from = |ferro: &Ferro| {
        let plan = ferro.plan_bundle(&claims("company", &formula)).unwrap();
        plan.steps[0].registry.clone()
    };
    recorded(&ferro, "other", None);
    recorded(&ferro, "company", None);
    assert_eq!(from(&ferro), "file");
    recorded(&ferro, "company", Some(&company.public));
    assert_eq!(from(&ferro), "company");
}

#[test]
fn a_formula_no_registry_signs_is_refused_where_signatures_are_required() {
    let world = World::new();
    let file = world.dir.path().join("tool.toml");
    std::fs::write(&file, served_formula(&world, "tool", "1.0.0")).unwrap();
    let mut ferro = world.ferro();
    install(
        &mut ferro,
        &[file.to_str().unwrap()],
        InstallOptions::default(),
    )
    .unwrap();
    let here = ferro.bundle_export().unwrap();
    ferro.uninstall("tool", false).unwrap();
    ferro
        .set_config("security.require_signatures", "true")
        .unwrap();
    let mut other = elsewhere(&world);
    other
        .set_config("security.require_signatures", "true")
        .unwrap();
    let why = "security.require_signatures is on, and no registry signs it";
    refused(&other, &here, why);
    refused(&other, &claims("official", &mine(&world, "1.0.0")), why);
    // The one that was installed here, by hand, comes back.
    ferro.bundle_sync(&here, false, &mut Silent).unwrap();
    assert_eq!(registry_of(&ferro), "file");
}

#[test]
fn what_is_not_the_name_of_a_registry_is_not_told_as_it_is() {
    let world = World::new();
    let ferro = world.ferro();
    let bundle = claims("\u{1b}[2J", &mine(&world, "1.0.0"));
    let refused = ferro.plan_bundle(&bundle).unwrap_err().to_string();
    assert!(refused.contains("is not the name of a registry"));
    assert!(!refused.contains('\u{1b}'), "{refused:?}");
}

/// A file that brings a registry with its own key would choose what is trusted.
#[test]
fn a_file_adds_no_registry_where_rules_say_which_are_trusted() {
    let world = World::new();
    let company = Company::new(&world);
    let mut bundle = claims("company", &mine(&world, "1.0.0"));
    bundle.packages[0].formula = None;
    bundle.taps = vec![BundleTap {
        name: "company".to_owned(),
        source: company.directory.to_str().unwrap().to_owned(),
        key: Some(company.public.clone()),
    }];
    let mut ferro = world.ferro();
    let refused = |ferro: &mut Ferro, rule: &str| {
        for error in [
            ferro.bundle_taps_missing(&bundle).unwrap_err(),
            ferro.bundle_add_taps(&bundle).unwrap_err(),
            ferro.bundle_sync(&bundle, false, &mut Silent).unwrap_err(),
        ] {
            let said = error.to_string();
            let expected = format!("{rule}: a file cannot add one");
            let missing = said.contains("\"company\" is not here, and ");
            assert!(missing && said.contains(&expected), "{said}");
        }
        assert!(
            ferro
                .taps()
                .unwrap()
                .iter()
                .all(|t| t.tap.name != "company")
        );
    };
    for (policy, why) in [
        (
            "[registries]\nallow = [\"official\", \"company\"]\n",
            "policy.toml says which registries are allowed",
        ),
        (
            "[security]\nrequire_signed_registry = true\n",
            "policy.toml asks for signed registries",
        ),
        (
            "[packages]\nallow = [\"company/*\"]\n",
            "policy.toml allows packages by the name of their registry",
        ),
    ] {
        rule(&mut ferro, policy);
        refused(&mut ferro, why);
        ferro.policy_clear().unwrap();
        // Nor where the policy of the machine says it.
        let machine = world.paths().machine_policy.unwrap();
        std::fs::create_dir_all(machine.parent().unwrap()).unwrap();
        std::fs::write(&machine, policy).unwrap();
        ferro.policy_again();
        refused(&mut ferro, why);
        std::fs::remove_file(&machine).unwrap();
        ferro.policy_again();
    }
    ferro
        .set_config("security.require_signatures", "true")
        .unwrap();
    refused(&mut ferro, "`security.require_signatures` is on");

    // Added by the user, it is the one of the bundle.
    rule(&mut ferro, "[security]\nrequire_signed_registry = true\n");
    company.add(&mut ferro);
    let synced = ferro.bundle_sync(&bundle, false, &mut Silent).unwrap();
    assert_eq!(synced.installed, ["tool 1.0.0"]);

    // Without rules, a bundle brings its registries.
    let mut other = elsewhere(&world);
    // But for the names that are not theirs to take, which a dry run says too.
    let mut named = bundle.clone();
    named.taps[0].name = "homebrew".to_owned();
    let error = other.bundle_taps_missing(&named).unwrap_err();
    assert!(matches!(error, Error::TapReserved(_)), "{error}");
    let synced = other.bundle_sync(&bundle, false, &mut Silent).unwrap();
    assert_eq!(synced.taps_added, ["company"]);
}

/// Another registry that had the same name, with other keys, shows nothing.
#[test]
fn what_another_registry_of_the_same_name_signed_shows_nothing() {
    let world = World::new();
    let other = Company::new(&world);
    let mut ferro = world.ferro();
    other.add(&mut ferro);
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let bundle = claims("company", &mine(&world, "1.0.0"));
    ferro.uninstall("tool", false).unwrap();
    ferro.tap_remove("company", false).unwrap();

    std::fs::remove_file(&other.secret).unwrap();
    let company = Company::new(&world);
    let old = company.publish(&world, "1.0.0");
    std::fs::remove_file(old).unwrap();
    company.publish(&world, "2.0.0");
    company.add(&mut ferro);
    rule(&mut ferro, "[security]\nrequire_signed_registry = true\n");
    refused(&ferro, &bundle, "nothing here shows it");
}

/// A directory placed by hand among the registries is one, whatever letters its name has.
#[test]
fn a_registry_placed_by_hand_is_known() {
    let world = World::new();
    let registries = world.paths().registries();
    let name = "My_Company";
    publish_tool(&world.server, &registries, name, "tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let exported = ferro.bundle_export().unwrap();
    ferro.uninstall("tool", false).unwrap();
    let held = claims(name, &mine(&world, "1.0.0"));
    for bundle in [&exported, &held] {
        let plan = ferro.plan_bundle(bundle).unwrap();
        assert_eq!(plan.steps[0].registry, name);
        assert!(plan.notes.is_empty(), "{:?}", plan.notes);
    }
    // It does not have this version. Neither `tap add` nor `update` would do anything.
    let told = |ferro: &Ferro, version: &str| {
        let plan = ferro.plan_bundle(&claims(name, &mine(&world, version)));
        plan.unwrap().notes.join("\n")
    };
    let why = "as the bundle says (the one here does not have it): installed";
    assert!(told(&ferro, "2.0.0").contains(why));
    // On another machine, it is only a name.
    let why = "from registry `My_Company`, as the bundle says (it is not here, ";
    let said = told(&elsewhere(&world), "1.0.0");
    assert!(said.contains(why), "{said}");
}

#[test]
fn a_signed_registry_that_is_not_here_is_not_said_to_be_unsigned() {
    let world = World::new();
    let company = Company::new(&world);
    let mut ferro = world.ferro();
    company.add(&mut ferro);
    let bundle = claims("company", &mine(&world, "1.0.0"));
    let mut other = elsewhere(&world);
    let strict = "[security]\nrequire_signed_registry = true\n";
    rule(&mut other, strict);
    let why = "requires signed registries, and `company` is not here (`ferro tap add` adds it)";
    refused(&other, &bundle, why);
    // What the refusal says to do is enough.
    company.add(&mut other);
    assert_eq!(
        other.plan_bundle(&bundle).unwrap().steps[0].registry,
        "company"
    );
    // One that is here, and not signed.
    let registries = world.paths().registries();
    publish_tool(&world.server, &registries, "plain", "tool", "3.0.0", &[]);
    drop(ferro);
    let mut ferro = world.ferro();
    rule(&mut ferro, strict);
    let why = "requires signed registries, and `plain` is not signed";
    refused(&ferro, &claims("plain", &mine(&world, "3.0.0")), why);
}
