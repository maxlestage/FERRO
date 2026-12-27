//! The policy of the machine beside that of an environment: neither loosens the other, and one
//! that cannot be read lifts no rule.

use std::collections::BTreeMap;
use std::os::unix::fs::{PermissionsExt, symlink};

use super::rules::{alone, broken, planned, refused, rule};
use super::*;
use crate::InForce;
use crate::policy::Asked;

impl World {
    fn machine(&self) -> PathBuf {
        self.paths().machine_policy.unwrap()
    }

    /// What the administrator puts there.
    fn on_machine(&self, text: impl AsRef<[u8]>) {
        let file = self.machine();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn copy(&self) -> PathBuf {
        self.paths().machine_policy_copy()
    }
}

/// Always the same numbers, so that what fails fails again.
struct Draw(u64);

impl Draw {
    fn below(&mut self, n: usize) -> usize {
        self.0 = (self.0)
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from((self.0 >> 33) % n as u64).unwrap()
    }

    /// A policy with some of these rules.
    fn policy(&mut self, other_arch: &str) -> String {
        let arch = format!("arch = [\"{other_arch}\"]");
        let sections: [(&str, usize, &[&str]); 9] = [
            ("security", 4, &["require_signed_registry = true"]),
            (
                "security",
                4,
                &[
                    "require_attestation = true",
                    "require_vendor_checksum = true",
                ],
            ),
            (
                "registries",
                3,
                &[
                    "allow = [\"test\"]",
                    "allow = [\"official\", \"homebrew\", \"file\"]",
                    "deny = [\"company\"]",
                    "deny = [\"home*\"]",
                ],
            ),
            (
                "packages",
                2,
                &[
                    "allow = [\"tool\"]",
                    "allow = [\"tool\"]\nallow_needed = true",
                    "allow = [\"node\", \"lib*\"]\nallow_needed = true",
                    "allow = [\"test/*\", \"homebrew/cask/*\"]",
                    "allow_needed = true",
                    "deny = [\"tool\"]",
                    "deny = [\"lib*\", \"homebrew/core/*\"]",
                    "deny = [\"node\"]",
                ],
            ),
            (
                "versions",
                2,
                &[
                    "allow_prerelease = false",
                    "deny = [\"tool <2\"]",
                    "deny = [\"node@22\", \"lib9@1.0.0\"]",
                ],
            ),
            ("platforms", 12, &[&arch]),
            ("builds", 3, &["allow = false"]),
            ("services", 5, &["allow = false"]),
            (
                "services",
                4,
                &["hardening = \"full\"", "hardening = \"basic\""],
            ),
        ];
        let mut text = String::from("# drawn\n");
        if self.below(3) == 0 {
            text.push_str("contact = \"it@acme.example\"\n");
        }
        let mut last = "";
        for (section, one_in, rules) in sections {
            if section != last && self.below(one_in) == 0 {
                let rule = rules[self.below(rules.len())];
                text.push_str(&format!("[{section}]\n{rule}\n"));
                last = section;
            }
        }
        text
    }
}

/// Every question a policy is asked, with its answer: why not, if not.
fn answers(ferro: &Ferro, installed: &InstalledPackage) -> BTreeMap<String, Option<String>> {
    let mut all = BTreeMap::new();
    for name in ["tool", "lib9", "node", "node@22"] {
        for version in ["1.0.0", "2.0.0-rc.1", "22.4", "latest"] {
            for needed in [false, true] {
                for registry in ["test", "official", "company", "file"] {
                    let asked = Asked {
                        registry,
                        needed,
                        ..Asked::brewed(name, version, needed)
                    };
                    let about = format!("{registry}/{name} {version} {needed}");
                    let binary = ferro.policy_file_refusal(asked, false);
                    all.insert(format!("package: {about}"), binary);
                    let built = ferro.policy_file_refusal(asked, true);
                    all.insert(format!("built: {about}"), built);
                    let by_name = ferro.policy_name_refusal(asked);
                    all.insert(format!("name: {about}"), by_name);
                    let asking = ferro.policy_asking_refusal(asked);
                    all.insert(format!("asking: {about}"), asking);
                }
                for asked in [
                    Asked::brewed(name, version, needed),
                    Asked::application(name, version, needed),
                ] {
                    let about = format!("{name} {version} {needed} {}", asked.application);
                    all.insert(format!("homebrew: {about}"), ferro.brew_refusal(asked));
                }
            }
        }
    }
    for registry in ["test", "company", "home"] {
        for signed in [false, true] {
            let refused = ferro.registry_refusal(registry, signed);
            all.insert(format!("registry: {registry} {signed}"), refused);
        }
    }
    let (mode, by) = ferro.attestations();
    let required = (mode == ferro_config::Attestations::Required).then_some(by);
    all.insert("attestations: ".to_owned(), required);
    all.insert("unattested: ".to_owned(), ferro.unattested(installed));
    all.insert("vendor: ".to_owned(), ferro.vendor_refusal());
    all.insert("service: ".to_owned(), ferro.policy_service_refusal());
    all.insert("hardened: ".to_owned(), ferro.policy_not_hardened());
    all.insert("brew service: ".to_owned(), ferro.brew_service_refusal());
    all
}

#[test]
fn two_policies_refuse_all_that_either_refuses() {
    let world = World::new();
    world.publish("plain", "1.0.0", &[]);
    let mut ferro = alone(&world);
    ferro.set_config("services.hardening", "basic").unwrap();
    install(&mut ferro, &["plain"], InstallOptions::default()).unwrap();
    let installed = ferro.installed("plain").unwrap().unwrap();
    let other_arch = match ferro.platform.to_string().ends_with("aarch64") {
        true => "x86_64",
        false => "aarch64",
    };
    let mut told = |machine: Option<&str>, environment: Option<&str>| {
        for (file, text) in [
            (world.machine(), machine),
            (ferro.policy_file(), environment),
        ] {
            let _ = std::fs::remove_file(&file);
            if let Some(text) = text {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, text).unwrap();
            }
        }
        ferro.policy_again();
        ferro.policy_usable().unwrap();
        answers(&ferro, &installed)
    };
    assert!(told(None, None).values().all(Option::is_none));

    let mut draw = Draw(43);
    // By kind of question, how often the one of the machine alone refuses, the other alone,
    // and both: a kind that no case is about would show nothing.
    let mut seen: BTreeMap<String, [usize; 3]> = BTreeMap::new();
    for _ in 0..250 {
        let (one, other) = (draw.policy(other_arch), draw.policy(other_arch));
        let machine = told(Some(&one), None);
        let environment = told(None, Some(&other));
        let both = told(Some(&one), Some(&other));
        let swapped = told(Some(&other), Some(&one));
        for (question, answer) in &both {
            let alone = (&machine[question], &environment[question]);
            // Whoever refuses, it is refused, and by the one that does.
            let expected = alone.0.as_ref().or(alone.1.as_ref());
            let place = || format!("{question}\n{one}\n{other}");
            assert_eq!(answer.as_ref(), expected, "{}", place());
            assert_eq!(swapped[question].is_some(), answer.is_some(), "{}", place());
            let kind = question.split(": ").next().unwrap().to_owned();
            let seen = seen.entry(kind).or_default();
            match alone {
                (Some(_), None) => seen[0] += 1,
                (None, Some(_)) => seen[1] += 1,
                (Some(_), Some(_)) => seen[2] += 1,
                (None, None) => {}
            }
        }
    }
    assert_eq!(seen.len(), 12, "{seen:?}");
    for (kind, seen) in seen {
        assert!(seen.iter().all(|n| *n > 0), "{kind}: {seen:?}");
    }
}

/// Each policy knows its own `allow_needed`: what one lets in as needed, the other refuses, and
/// the list of the first is still asked when somebody asks for it.
#[test]
fn what_is_needed_is_asked_of_each_policy_by_itself() {
    let world = World::new();
    world.publish("app", "1.0.0", &["lib9"]);
    world.publish("lib9", "1.0.0", &[]);
    let needs = "[packages]\nallow = [\"app\"]\nallow_needed = true\n";
    let list = "[packages]\nallow = [\"app\"]\n";
    let any = "[packages]\ndeny = [\"none\"]\n";
    let denied = "[packages]\ndeny = [\"lib9\"]\n";
    let mut ferro = alone(&world);
    // The machine, the environment, and which refuses `lib9` for `app`.
    for (machine, environment, refuses) in [
        (needs, needs, None),
        (needs, any, None),
        (any, needs, None),
        (needs, list, Some("environment")),
        (list, needs, Some("machine")),
        (needs, denied, Some("environment")),
        (denied, needs, Some("machine")),
    ] {
        world.on_machine(machine);
        rule(&mut ferro, environment);
        ferro.policy_again();
        let files = [world.machine(), ferro.policy_file()].map(|f| f.display().to_string());
        let Some(refuses) = refuses else {
            assert_eq!(planned(&ferro, "app"), ["lib9 1.0.0", "app 1.0.0"]);
            continue;
        };
        let said = refused(&ferro, "app");
        let by = usize::from(refuses == "environment");
        assert!(said.contains("it needs lib9, and lib9 is"), "{said}");
        assert!(said.contains(&files[by]), "{said}");
        assert!(!said.contains(&files[1 - by]), "{said}");
    }
    // Here for `app`, it does not become asked for although the other policy allows it.
    for (machine, environment) in [(needs, any), (any, needs)] {
        world.on_machine(machine);
        rule(&mut ferro, environment);
        ferro.policy_again();
        install(&mut ferro, &["app"], InstallOptions::default()).unwrap();
        let said = ferro.ask_for("lib9").unwrap_err().to_string();
        assert!(said.contains("it is here because others need it"), "{said}");
        assert_eq!(broken(&ferro), []);
        ferro.uninstall("app", true).unwrap();
        ferro.uninstall("lib9", true).unwrap();
    }
}

/// What asks, for one rule: each command as somebody runs it, whichever policy has the rule.
#[test]
fn a_rule_holds_whichever_policy_has_it() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("tool", "2.0.0", &[]);
    world.publish("gone", "1.0.0", &[]);
    world.publish("early", "1.0.0-rc.1", &[]);
    let registries = world.paths().registries();
    ferro_testkit::publish_source_tool(&world.server, &registries, "test", "made", "1.0.0");
    publish_tool(&world.server, world.dir.path(), "extra", "x", "1.0.0", &[]);
    let mut ferro = alone(&world);
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    beside(&mut ferro, "tool@1.0.0");
    install(&mut ferro, &["gone"], InstallOptions::default()).unwrap();
    ferro.uninstall("gone", false).unwrap();
    let before = ferro.list().unwrap();
    drop(ferro);

    type Does = fn(&mut Ferro, &World) -> Result<(), Error>;
    let new: Does = |ferro, _| install(ferro, &["gone"], InstallOptions::default()).map(drop);
    let cases: [(&str, Does); 10] = [
        ("[packages]\ndeny = [\"gone\"]", new),
        ("[registries]\nallow = [\"official\"]", new),
        ("[security]\nrequire_signed_registry = true", new),
        ("[security]\nrequire_attestation = true", new),
        ("[versions]\nallow_prerelease = false", |ferro, _| {
            ferro
                .plan_install(&targets(&["early"]), InstallOptions::default())
                .map(drop)
        }),
        ("[builds]\nallow = false", |ferro, _| {
            ferro
                .plan_install(&targets(&["made"]), InstallOptions::default())
                .map(drop)
        }),
        ("[versions]\ndeny = [\"tool <2\"]", |ferro, _| {
            ferro.switch("tool", "1.0.0").map(drop)
        }),
        ("[packages]\ndeny = [\"gone\"]", |ferro, _| {
            let back = ferro.plan_rollback(None)?;
            ferro.rollback(&back, &mut Silent).map(drop)
        }),
        ("[registries]\ndeny = [\"extra\"]", |ferro, world| {
            let source = world.dir.path().join("extra").display().to_string();
            ferro.tap_add("extra", &source, None).map(drop)
        }),
        ("[services]\nallow = false", |ferro, _| {
            ferro.service_start("tool").map(drop)
        }),
    ];
    for (text, does) in cases {
        for (rules, other) in [
            (world.machine(), world.paths().policy_file()),
            (world.paths().policy_file(), world.machine()),
        ] {
            std::fs::create_dir_all(world.machine().parent().unwrap()).unwrap();
            // The other one lets in all that can be.
            let loose = "[versions]\nallow_prerelease = true\n[builds]\nallow = true\n\
                         [services]\nallow = true\n[packages]\nallow = [\"*\"]\n";
            std::fs::write(&other, loose).unwrap();
            std::fs::write(&rules, format!("contact = \"it@acme.example\"\n{text}\n")).unwrap();
            let mut ferro = alone(&world);
            let error = does(&mut ferro, &world).unwrap_err().to_string();
            let named = format!("the policy {}", rules.display());
            assert!(error.contains(&named), "{text}: {error}");
            assert!(error.contains(". Ask it@acme.example"), "{text}: {error}");
            assert_eq!(ferro.list().unwrap(), before, "{text}");
            assert!(!ferro.registries.has("extra"));
        }
    }
}

#[test]
fn a_check_names_the_policy_that_refuses() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = alone(&world);
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let deny = "[packages]\ndeny = [\"tool\"]\n";
    let (machine, own) = (world.machine(), ferro.policy_file());
    let files = [&machine, &own].map(|file| file.display().to_string());

    world.on_machine(deny);
    rule(&mut ferro, "# nothing\n");
    ferro.policy_again();
    let by = |ferro: &Ferro| -> Vec<String> {
        let found = ferro.policy_check(None).unwrap().violations;
        found.into_iter().map(|v| v.policy).collect()
    };
    assert_eq!(by(&ferro), files[..1]);
    let audit = &ferro.audit(&[]).unwrap()[0];
    assert!(audit.notes.iter().any(|note| note.contains(&files[0])));
    let policy = |ferro: &Ferro| {
        let checks = ferro.doctor().into_iter();
        let checks = checks.filter(|check| check.name == "policy");
        checks.map(|c| (c.status, c.detail)).collect::<Vec<_>>()
    };
    let told = policy(&ferro);
    assert_eq!((told.len(), told[0].0), (1, Status::Warning));
    assert!(told[0].1.contains(&files[0]), "{told:?}");

    // Hidden by no other: each says what it refuses.
    rule(&mut ferro, deny);
    assert_eq!(by(&ferro), files);
    // One to be given to others is judged alone, whatever holds here.
    let candidate = Policy::parse("[builds]\nallow = false\n", "team.toml").unwrap();
    assert_eq!(ferro.policy_check(Some(&candidate)).unwrap().violations, []);
    world.on_machine("# nothing\n");
    ferro.policy_clear().unwrap();
    ferro.policy_again();
    let told = policy(&ferro);
    assert_eq!(told, [(Status::Ok, format!("{} is followed", files[0]))]);
}

/// Nothing says that a rule is lifted: not another profile, not another home, whether they were
/// there before or not.
#[test]
fn it_holds_for_every_profile_and_every_home() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let file = world.dir.path().join("file.toml");
    std::fs::copy(world.publish("tool", "1.0.0", &[]), &file).unwrap();
    let before = alone(&world);
    before.environment_create("work", "").unwrap();
    drop(before);
    world.on_machine("[packages]\ndeny = [\"tool\"]\n");
    alone(&world).environment_create("new", "").unwrap();
    let base = world.paths();
    let of = |paths: Paths| paths.with_machine_policy(world.machine());
    for paths in [
        base.clone(),
        of(Paths::profile(&base.base, "work")),
        of(Paths::profile(&base.base, "new")),
        of(Paths::at(world.dir.path().join("elsewhere"))),
    ] {
        let mut ferro = Ferro::open(paths.clone()).unwrap();
        ferro.set_config("homebrew.enabled", "false").unwrap();
        let said = refused(&ferro, file.to_str().unwrap());
        let named = format!("tool is denied by the policy {}", world.machine().display());
        assert!(said.contains(&named), "{paths:?}: {said}");
        // Neither command of an environment changes anything to it.
        rule(&mut ferro, "[packages]\nallow = [\"tool\"]\n");
        assert!(refused(&ferro, file.to_str().unwrap()).contains(&named));
        ferro.policy_clear().unwrap();
        assert!(refused(&ferro, file.to_str().unwrap()).contains(&named));
        assert!(paths.machine_policy_copy().is_file());
    }
    // One copy for all the profiles, which does not go with one of them.
    alone(&world).environment_delete("work").unwrap();
    assert!(world.copy().is_file());
    let kept = [Paths::profile(&base.base, "work"), base].map(|p| p.machine_policy_copy());
    assert_eq!(kept[0], kept[1]);
    assert!(world.machine().is_file());
}

/// Each way for the file not to be one that can be used, and what is said of it.
fn spoil(world: &World, how: &str) -> &'static str {
    let file = world.machine();
    let place = file.parent().unwrap().to_owned();
    let _ = std::fs::remove_file(&place);
    let _ = std::fs::remove_dir_all(&place);
    std::fs::create_dir_all(&place).unwrap();
    let write = |text: &[u8]| std::fs::write(&file, text).unwrap();
    match how {
        "empty" => {
            write(b"");
            "it is empty"
        }
        "blank" => {
            write(b" \n\n");
            "it is empty"
        }
        "newer" => {
            write(b"# why\n[future]\n");
            "line 2: unknown field `future`"
        }
        "cut" => {
            write(b"[packages]\ndeny = [\"to");
            "line 2: "
        }
        "wrong" => {
            write(b"[versions]\ndeny = [\"one two\"]\n");
            "line 2: versions.deny: `one two` is not"
        }
        "no text" => {
            write(&[0x23, 0xff, 0x0a]);
            "it cannot be read"
        }
        "a directory" => {
            std::fs::create_dir(&file).unwrap();
            "it cannot be read"
        }
        "a pipe" => {
            let made = std::process::Command::new("mkfifo").arg(&file).status();
            assert!(made.unwrap().success());
            "it cannot be read (it is not a file)"
        }
        "endless" => {
            symlink("/dev/zero", &file).unwrap();
            "it cannot be read (it is not a file)"
        }
        "too long" => {
            write("# more\n".repeat(200_000).as_bytes());
            "it is too long for a policy"
        }
        "a link to nothing" => {
            symlink("nowhere", &file).unwrap();
            "it cannot be read"
        }
        "a circle" => {
            symlink("policy.toml", &file).unwrap();
            "it cannot be read"
        }
        "in a link to nothing" => {
            std::fs::remove_dir(&place).unwrap();
            symlink("nowhere", &place).unwrap();
            "it cannot be read"
        }
        "in a file" => {
            std::fs::remove_dir(&place).unwrap();
            std::fs::write(&place, "").unwrap();
            "it cannot be read"
        }
        other => panic!("{other}"),
    }
}

const SPOILT: [&str; 14] = [
    "empty",
    "blank",
    "newer",
    "cut",
    "wrong",
    "no text",
    "a directory",
    "a pipe",
    "endless",
    "too long",
    "a link to nothing",
    "a circle",
    "in a link to nothing",
    "in a file",
];

#[test]
fn one_that_was_never_read_refuses_what_installs_and_nothing_else() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    install(&mut alone(&world), &["other"], InstallOptions::default()).unwrap();
    for how in SPOILT {
        let why = spoil(&world, how);
        let mut ferro = alone(&world);
        assert_eq!(ferro.policy_warning(), None);
        assert!(!world.copy().exists(), "{how}");
        let file = world.machine().display().to_string();
        let check = |ferro: &mut Ferro| {
            for error in [
                ferro
                    .plan_install(&targets(&["tool"]), InstallOptions::default())
                    .map(drop),
                ferro.plan_upgrade(&[]).map(drop),
                ferro.service_start("other").map(drop),
                ferro.tap_add("extra", "/nowhere", None).map(drop),
                ferro.policy_check(None).map(drop),
            ] {
                let said = error.unwrap_err().to_string();
                for expected in [&*file, why, "ask the administrator of this machine"] {
                    assert!(said.contains(expected), "{how}: {said}");
                }
                // Which would change nothing.
                assert!(!said.contains("ferro policy"), "{how}: {said}");
            }
        };
        check(&mut ferro);
        // Nor does a policy of the environment help.
        rule(&mut ferro, "# all is allowed\n");
        check(&mut ferro);
        ferro.policy_clear().unwrap();
        // All the rest works, and says it where that is what is asked.
        assert_eq!(ferro.list().unwrap().len(), 1);
        assert!(
            ferro.audit(&[]).unwrap()[0]
                .notes
                .iter()
                .any(|n| n.contains(why))
        );
        let checks = ferro.doctor().into_iter();
        let checks: Vec<_> = checks.filter(|check| check.name == "policy").collect();
        assert_eq!((checks.len(), checks[0].status), (1, Status::Failure));
        assert!(checks[0].detail.contains(why), "{checks:?}");
    }
    let mut ferro = alone(&world);
    ferro.uninstall("other", false).unwrap();
}

#[test]
fn the_last_one_that_could_be_read_holds_while_the_new_one_cannot() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    let rules = "# why\ncontact = \"it@acme.example\"\n[packages]\ndeny = [\"tool\"]\n";
    for how in SPOILT {
        let place = world.machine().parent().unwrap().to_owned();
        let _ = std::fs::remove_file(&place);
        let _ = std::fs::remove_dir_all(&place);
        // One before it, which holds no more.
        world.on_machine("[packages]\ndeny = [\"other\"]\n");
        alone(&world);
        world.on_machine(rules);
        alone(&world);
        assert_eq!(std::fs::read_to_string(world.copy()).unwrap(), rules);
        let mode = std::fs::metadata(world.copy())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        let why = spoil(&world, how);
        // As often as it is asked.
        for _ in 0..2 {
            let mut ferro = alone(&world);
            let file = world.machine().display().to_string();
            let said = refused(&ferro, "tool");
            let named = format!("tool is denied by the policy {file} (`tool`). Ask it@acme");
            assert!(said.contains(&named), "{how}: {said}");
            assert_eq!(planned(&ferro, "other"), ["other 1.0.0"]);
            let warning = ferro.policy_warning().unwrap();
            for expected in [
                &*file,
                why,
                "the administrator of this machine (it@acme.example)",
            ] {
                assert!(warning.contains(expected), "{how}: {warning}");
            }
            let checks = ferro.doctor().into_iter();
            let checks: Vec<_> = checks.filter(|check| check.name == "policy").collect();
            assert_eq!((checks.len(), checks[0].status), (2, Status::Warning));
            assert_eq!(checks[0].detail, warning);
            assert_eq!(checks[1].status, Status::Ok);
            assert_eq!(std::fs::read_to_string(world.copy()).unwrap(), rules);
            // What the environment asks is added to it.
            rule(&mut ferro, "[packages]\ndeny = [\"other\"]\n");
            assert!(refused(&ferro, "other").contains("other is denied by"));
            ferro.policy_clear().unwrap();
        }
    }
    // A copy that is no policy either is none.
    std::fs::write(world.copy(), "").unwrap();
    let said = refused(&alone(&world), "other");
    assert!(said.contains("none that could be read is kept"), "{said}");
}

/// The profiles have the copy of the base; another home has its own, or none.
#[test]
fn a_copy_is_for_all_the_profiles_of_a_home() {
    let world = World::new();
    let file = world.publish("tool", "1.0.0", &[]);
    let file = file.to_str().unwrap();
    world.on_machine("[packages]\ndeny = [\"tool\"]\n");
    alone(&world).environment_create("work", "").unwrap();
    spoil(&world, "cut");
    let of = |paths: Paths| {
        let mut ferro = Ferro::open(paths.with_machine_policy(world.machine())).unwrap();
        ferro.set_config("homebrew.enabled", "false").unwrap();
        ferro
    };
    let said = refused(&of(Paths::profile(&world.paths().base, "work")), file);
    assert!(said.contains("tool is denied by"), "{said}");
    let said = refused(&of(Paths::at(world.dir.path().join("elsewhere"))), file);
    assert!(said.contains("none that could be read is kept"), "{said}");
}

#[test]
fn a_file_that_is_gone_is_no_policy_any_more() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.on_machine("[packages]\ndeny = [\"tool\"]\n");
    refused(&alone(&world), "tool");
    assert!(world.copy().is_file());
    std::fs::remove_dir_all(world.machine().parent().unwrap()).unwrap();
    let ferro = alone(&world);
    assert_eq!(planned(&ferro, "tool"), ["tool 1.0.0"]);
    assert_eq!(ferro.machine_policy().unwrap().1, &InForce::Absent);
    assert!(!world.copy().parent().unwrap().exists());
    // What it said is forgotten with it.
    spoil(&world, "cut");
    let said = refused(&alone(&world), "tool");
    assert!(said.contains("none that could be read is kept"), "{said}");
}

/// `sudo ferro` in the home of somebody: what it would write there, its owner could neither
/// read nor replace.
#[test]
fn another_account_leaves_the_copy_to_the_owner_of_the_home() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    alone(&world);
    let base = world.paths().base;
    // Only root can give a directory away.
    if std::os::unix::fs::chown(&base, Some(52_001), Some(53_000)).is_err() {
        return;
    }
    world.on_machine("[packages]\ndeny = [\"tool\"]\n");
    assert!(refused(&alone(&world), "tool").contains("tool is denied by"));
    assert!(!world.copy().parent().unwrap().exists());
    let me = std::fs::metadata(world.dir.path()).unwrap();
    let me = std::os::unix::fs::MetadataExt::uid(&me);
    std::os::unix::fs::chown(&base, Some(me), None).unwrap();
    alone(&world);
    assert!(world.copy().is_file());
}

/// Where the copy cannot be written, the policy holds, and the commands work.
#[test]
fn a_copy_that_cannot_be_written_changes_nothing() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    alone(&world);
    std::fs::write(world.copy().parent().unwrap(), "mine").unwrap();
    world.on_machine("[packages]\ndeny = [\"tool\"]\n");
    let mut ferro = alone(&world);
    assert!(refused(&ferro, "tool").contains("tool is denied by"));
    assert_eq!(planned(&ferro, "other"), ["other 1.0.0"]);
    // Nor is a policy followed there.
    assert!(!ferro.policy_unfollow().unwrap());
    drop(ferro);
    std::fs::remove_file(world.machine()).unwrap();
    assert_eq!(planned(&alone(&world), "tool"), ["tool 1.0.0"]);
    let aside = std::fs::read_to_string(world.copy().parent().unwrap());
    assert_eq!(aside.unwrap(), "mine");
}

#[test]
fn lists_that_allow_nothing_together_are_told_of() {
    let world = World::new();
    let mut ferro = alone(&world);
    for (machine, own, apart) in [
        ("registries", ["\"official\"", "\"company\""], true),
        ("registries", ["\"comp*\"", "\"company\""], false),
        ("registries", ["\"official\"", ""], false),
        ("packages", ["\"git\", \"lib*\"", "\"tool\", \"my*\""], true),
        ("packages", ["\"git\", \"lib*\"", "\"libpng\""], false),
        ("packages", ["\"company/*\"", "\"git\""], false),
        ("packages", ["\"company/*\"", "\"official/git\""], true),
        ("packages", ["\"homebrew/ffmpeg\"", "\"home*/ff*\""], false),
        ("packages", ["\"homebrew/cask/zed\"", "\"zed\""], false),
    ]
    .map(|(list, [one, other], apart)| {
        let text = |names: &str| format!("[{list}]\nallow = [{names}]\n");
        (text(one), text(other), apart)
    }) {
        world.on_machine(&machine);
        rule(&mut ferro, &own);
        ferro.policy_again();
        let told = ferro.policies_apart();
        assert_eq!(told.len(), usize::from(apart), "{machine}{own}{told:?}");
    }
}

/// It is written by the administrator, and shown to everybody.
#[test]
fn whom_to_ask_is_said_without_a_word_to_the_terminal() {
    let hidden = "contact = \"\\u001b[2K\\nit@acme.example \\u202e\\u0007\"\n";
    let policy = Policy::parse(hidden, "test").unwrap();
    assert_eq!(policy.contact.as_deref(), Some("[2K it@acme.example"));
    assert!(!policy.to_toml().contains("\\u"));
    let long = format!("contact = \"{}\"\n", "a".repeat(5000));
    let contact = Policy::parse(&long, "test").unwrap().contact.unwrap();
    assert_eq!(contact.chars().count(), 200);
    for none in ["contact = \"\"\n", "contact = \" \\n\"\n", "# none\n"] {
        assert_eq!(Policy::parse(none, "test").unwrap().contact, None);
    }
    assert!(Policy::parse("contact = 1\n", "test").is_err());
}
