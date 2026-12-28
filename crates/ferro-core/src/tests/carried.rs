//! The policy that a signed registry carries, followed by all the profiles of a home.

use std::time::Duration;

use ferro_registry::carried::PLACE;
use ferro_registry::manifest;
use ferro_security::SecretKey;

use super::rules::{alone, broken, refused, rule};
use super::*;
use crate::{Followed, InForce, PolicyUpdate, delegate_registry, rotate_registry};

const DAY: i64 = 86_400;
const NO_TOOL: &str =
    "# too old\ncontact = \"it@acme.example\"\n[versions]\ndeny = [\"tool <2\"]\n";
const NO_OTHER: &str = "[versions]\ndeny = [\"tool <2\", \"other@1\"]\n";

/// A registry whose owner has the key, published where its address says.
struct Company<'a> {
    world: &'a World,
    directory: PathBuf,
    key: PathBuf,
}

impl<'a> Company<'a> {
    fn new(world: &'a World, name: &str) -> Company<'a> {
        let directory = world.dir.path().join(format!("published-{name}"));
        std::fs::create_dir_all(directory.join("formulas")).unwrap();
        // Something else than a policy: an archive has no empty directory.
        std::fs::write(directory.join("formulas/NOTES.txt"), "ours\n").unwrap();
        let key = new_key(world, &format!("{name}.key"));
        Company {
            world,
            directory,
            key,
        }
    }

    fn rules(&self, text: &str) -> &Self {
        std::fs::write(self.directory.join(PLACE), text).unwrap();
        self
    }

    fn sign(&self) -> &Self {
        sign_registry(&self.directory, &self.key, 30).unwrap();
        self
    }

    /// Signed as it would have been that many days ago, for 30 days.
    fn signed_ago(&self, days: i64) -> &Self {
        let key = SecretKey::parse(&std::fs::read_to_string(&self.key).unwrap()).unwrap();
        let then = ferro_db::now() - days * DAY;
        manifest::sign(&self.directory, &key, 30, then).unwrap();
        self
    }

    /// Without looking at what is signed, as somebody else's program would.
    fn sign_by_hand(&self) -> &Self {
        self.signed_ago(0)
    }

    /// Puts it at its address.
    fn publish(&self) -> String {
        let mut entries = Vec::new();
        let mut pending = vec![self.directory.clone()];
        while let Some(directory) = pending.pop() {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                let name = path.strip_prefix(&self.directory).unwrap().display();
                let text = std::fs::read_to_string(&path).unwrap();
                let name = format!("registry/{name}");
                entries.push(ferro_testkit::Entry::file(&name, &text));
            }
        }
        let archive = ferro_testkit::tar_gz(&entries);
        self.world.server.serve(&self.path(), archive)
    }

    fn path(&self) -> String {
        let name = self.directory.file_name().unwrap().to_str().unwrap();
        format!("/{name}.tar.gz")
    }

    fn public(&self) -> String {
        public_key(&self.key).unwrap().to_string()
    }

    fn add(&self, ferro: &mut Ferro) {
        let key = self.public();
        ferro
            .tap_add("company", &self.publish(), Some(&key))
            .unwrap();
    }

    /// How often it was downloaded.
    fn asked(&self) -> usize {
        self.world.server.hits(&self.path())
    }

    /// Until another thread has asked for it so many times. If it never does, what is held is
    /// released, so that the test ends.
    fn wait_until_asked(&self, times: usize) {
        for _ in 0..2_000 {
            if self.asked() >= times {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.world.server.release(&self.path());
        panic!("it was asked {} time(s)", self.asked());
    }
}

impl World {
    fn followed(&self) -> PathBuf {
        self.paths().followed_policy().unwrap()
    }

    /// The same home, in an isolated profile.
    fn profile(&self, name: &str) -> Ferro {
        let machine = self.paths().machine_policy.unwrap();
        let paths = Paths::profile(&self.paths().base, name).with_machine_policy(machine);
        let mut ferro = Ferro::open(paths).unwrap();
        ferro.set_config("homebrew.enabled", "false").unwrap();
        ferro
    }

    /// Changes one thing in what is kept, as time or a hand would.
    fn change(&self, name: &str, value: serde_json::Value) {
        let text = std::fs::read_to_string(self.followed()).unwrap();
        let mut kept: serde_json::Value = serde_json::from_str(&text).unwrap();
        kept[name] = value;
        std::fs::write(self.followed(), kept.to_string()).unwrap();
    }
}

fn new_key(world: &World, name: &str) -> PathBuf {
    let key = world.dir.path().join(name);
    generate_key(&key).unwrap();
    key
}

fn follow(ferro: &mut Ferro) {
    let shown = ferro.policy_to_follow("company").unwrap();
    ferro.policy_follow(&shown).unwrap();
}

fn here(ferro: &Ferro) -> Followed {
    ferro
        .followed_policy()
        .0
        .expect("a policy is followed")
        .clone()
}

fn update(ferro: &mut Ferro) -> PolicyUpdate {
    let mut report = ferro.update(Some("company")).unwrap();
    assert_eq!(report.len(), 1, "{report:?}");
    report.remove(0).policy.expect("its policy was looked at")
}

/// What `ferro update` says when it takes nothing, the policy of before being whole.
fn not_taken(world: &World, ferro: &mut Ferro) -> String {
    let before = std::fs::read(world.followed()).unwrap();
    let update = update(ferro);
    assert_eq!(std::fs::read(world.followed()).unwrap(), before);
    assert!(update.changes.is_empty(), "{update:?}");
    assert!(refused(ferro, "tool").contains("the policy of company"));
    update.error.expect("a problem")
}

/// A home where `tool` 1.0.0 is refused by the policy of its company.
fn followed_one(world: &World) -> (Company<'_>, Ferro) {
    world.publish("tool", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    let company = Company::new(world, "company");
    company.rules(NO_TOOL).sign();
    let mut ferro = alone(world);
    company.add(&mut ferro);
    follow(&mut ferro);
    (company, ferro)
}

#[test]
fn the_policy_of_a_registry_holds_for_every_profile_once_it_is_followed() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let company = Company::new(&world, "company");
    company.rules(NO_TOOL).sign();
    let mut ferro = alone(&world);
    let before = world.profile("before");
    drop(before);
    company.add(&mut ferro);
    // A registry that is added brings no rule.
    assert_eq!(*ferro.followed_policy().1, InForce::Absent);
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();

    let shown = ferro.policy_to_follow("company").unwrap();
    assert_eq!(shown.check.names(), ["tool"]);
    assert_eq!(shown.changes.added.len(), 2, "{:?}", shown.changes);
    assert!(shown.before.is_none() && !shown.refuses_itself);
    assert!(!world.followed().exists());
    ferro.policy_follow(&shown).unwrap();
    let expected = "tool 1.0.0 is denied by the policy of company (`tool <2`). Ask it@acme.example";
    // What is installed stays, and is told of.
    assert_eq!(broken(&ferro)[0].2, expected);
    assert_eq!(
        ferro.policy_check(None).unwrap().violations[0].policy,
        "company"
    );
    assert!(ferro.installed("tool").unwrap().is_some());

    // In a profile that was there, and in one made afterwards.
    for name in ["before", "after"] {
        let profile = world.profile(name);
        std::fs::create_dir_all(profile.paths().registries()).unwrap();
        let (of, held) = profile.followed_policy();
        assert_eq!(of.unwrap().version, 1);
        assert!(matches!(held, InForce::Read(_)));
        let asked = crate::policy::Asked::brewed("tool", "1.0.0", false);
        assert_eq!(
            profile.policy_file_refusal(asked, false).as_deref(),
            Some(expected)
        );
    }
    let history = ferro.history(20).unwrap();
    assert!(history.iter().any(|line| line.action == "policy-follow"));
    assert!(ferro.policy_unfollow().unwrap());
    assert!(!ferro.policy_unfollow().unwrap());
    assert!(broken(&ferro).is_empty() && !world.followed().exists());
}

#[test]
fn neither_the_machine_nor_the_environment_loosens_it() {
    let world = World::new();
    let (_company, mut ferro) = followed_one(&world);
    rule(&mut ferro, "[packages]\nallow = [\"tool\"]\n");
    assert!(refused(&ferro, "tool").contains("the policy of company"));
    // Nor does it loosen that of the environment.
    assert!(refused(&ferro, "other").contains("packages.allow"));
    let machine = world.paths().machine_policy.unwrap();
    std::fs::create_dir_all(machine.parent().unwrap()).unwrap();
    std::fs::write(&machine, "[packages]\ndeny = [\"tool\"]\n").unwrap();
    drop(ferro);
    let mut ferro = alone(&world);
    let said = refused(&ferro, "tool");
    assert!(said.contains(&machine.display().to_string()), "{said}");
    // The other two stay when that of the environment, then that of the machine, goes.
    ferro.policy_clear().unwrap();
    std::fs::remove_file(&machine).unwrap();
    drop(ferro);
    let ferro = alone(&world);
    assert!(refused(&ferro, "tool").contains("the policy of company"));
    let lists = "[packages]\nallow = [\"node\"]\n";
    let mut ferro = ferro;
    rule(&mut ferro, lists);
    std::fs::write(&machine, "[packages]\nallow = [\"jq\"]\n").unwrap();
    world.change("policy", "[packages]\nallow = [\"xz\"]\n".into());
    drop(ferro);
    // Each pair that nothing passes is told of.
    assert_eq!(alone(&world).policies_apart().len(), 3);
}

#[test]
fn a_plan_is_asked_about_again_when_a_policy_is_followed_meanwhile() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    let company = Company::new(&world, "company");
    company.rules(NO_TOOL).sign();
    let mut ferro = alone(&world);
    company.add(&mut ferro);
    drop(ferro);
    let mut ferro = alone(&world);
    let plan = ferro.plan_install(&targets(&["tool"]), InstallOptions::default());
    let plan = plan.unwrap();
    let mut other = world.profile("other");
    company.add(&mut other);
    follow(&mut other);
    drop(other);
    let error = ferro.install(&plan, &mut Silent).unwrap_err().to_string();
    assert!(error.contains("the policy of company"), "{error}");
}

#[test]
fn what_is_shown_is_what_is_followed() {
    let world = World::new();
    let company = Company::new(&world, "company");
    company.rules(NO_TOOL).sign();
    let mut ferro = alone(&world);
    company.add(&mut ferro);
    let shown = ferro.policy_to_follow("company").unwrap();
    company.rules(NO_OTHER).sign().publish();
    ferro.update(Some("company")).unwrap();
    let error = ferro.policy_follow(&shown).unwrap_err().to_string();
    assert!(error.contains("changed since it was shown"), "{error}");
    assert!(!world.followed().exists());
}

#[test]
fn only_a_signed_registry_that_was_added_is_followed() {
    let world = World::new();
    let company = Company::new(&world, "company");
    company.rules(NO_TOOL).sign();
    let mut ferro = alone(&world);
    // Put there by hand, under any name.
    for name in ["placed", "official", "homebrew"] {
        let place = ferro.paths().registries().join(name);
        std::fs::create_dir_all(place.join("formulas")).unwrap();
        std::fs::copy(company.directory.join(PLACE), place.join(PLACE)).unwrap();
        assert!(ferro.policy_to_follow(name).is_err(), "{name}");
    }
    ferro.tap_add("plain", &company.publish(), None).unwrap();
    assert!(matches!(
        ferro.policy_to_follow("plain"),
        Err(Error::TapNotSigned(_))
    ));
    let empty = Company::new(&world, "empty");
    let none = empty.sign().publish();
    ferro
        .tap_add("empty", &none, Some(&empty.public()))
        .unwrap();
    let error = ferro.policy_to_follow("empty").unwrap_err().to_string();
    assert!(error.contains("carries no policy"), "{error}");
    // Changed since it was signed.
    company.add(&mut ferro);
    let place = ferro.paths().registries().join("company").join(PLACE);
    std::fs::write(place, "# nothing\n").unwrap();
    assert!(matches!(
        ferro.policy_to_follow("company"),
        Err(Error::Untrusted { .. })
    ));
    assert!(!world.followed().exists());
}

#[test]
fn an_update_takes_the_newer_rules_and_says_what_changed() {
    let world = World::new();
    let (company, mut ferro) = followed_one(&world);
    company.rules(NO_OTHER).sign().publish();
    let before = company.asked();
    let update = update(&mut ferro);
    assert_eq!((update.version, &update.error), (Some(2), &None));
    assert_eq!(update.changes.added, ["versions.deny: other@1"]);
    assert_eq!(update.changes.removed.len(), 1, "the contact: {update:?}");
    assert!(refused(&ferro, "other").contains("the policy of company"));
    // Once for its formulas and its policy.
    assert_eq!(company.asked(), before + 1);
    assert_eq!(update.name.as_deref(), Some("company"));
    // The same registry under another name is that one.
    ferro.tap_remove("company", false).unwrap();
    let key = company.public();
    ferro
        .tap_add("renamed", &company.publish(), Some(&key))
        .unwrap();
    company.rules(NO_TOOL).sign().publish();
    let report = ferro.update(Some("renamed")).unwrap();
    let update = report[0].policy.as_ref().unwrap();
    assert_eq!(update.version, Some(3));
    assert_eq!(update.name.as_deref(), Some("company"));
    let before = company.asked() - 1;
    // Another registry, or the official one, is not asked about it.
    for name in ["official", "nope"] {
        let _ = ferro.update(Some(name));
    }
    assert_eq!(company.asked(), before + 1);
}

/// The registry is one of another profile, of none, or of the same name elsewhere: its policy is
/// read where it was followed from.
#[test]
fn an_update_from_any_profile_reads_the_address_that_was_followed() {
    let world = World::new();
    let (company, ferro) = followed_one(&world);
    drop(ferro);
    company.rules(NO_OTHER).sign().publish();
    let mut other = world.profile("other");
    let update_ = update(&mut other);
    assert_eq!((update_.version, update_.error), (Some(2), None));
    assert!(other.taps().unwrap().len() == 1, "it is not added");
    assert!(!other.paths().tmp().join("tap-company").exists());
    // One of the same name, that somebody else signs, says nothing of it.
    let stranger = Company::new(&world, "stranger");
    stranger.rules("# all is allowed\n").sign().sign().sign();
    let address = stranger.publish();
    let key = stranger.public();
    other.tap_add("company", &address, Some(&key)).unwrap();
    company.rules(NO_TOOL).sign().publish();
    let report = other.update(None).unwrap();
    let policies: Vec<_> = report.iter().filter_map(|r| r.policy.as_ref()).collect();
    assert_eq!(
        (policies.len(), policies[0].version),
        (1, Some(3)),
        "{report:?}"
    );
    assert_eq!(here(&other).keys, company.public());
    assert!(other.update(Some("nope")).is_err());
}

#[test]
fn whatever_an_update_finds_wrong_the_policy_stays_and_it_says_why() {
    let world = World::new();
    let (company, mut ferro) = followed_one(&world);
    let path = company.path();
    let whole = company.publish();
    // Gone.
    world.server.refuse(&path, 404);
    let mut other = world.profile("other");
    for ferro in [&mut ferro, &mut other] {
        let before = company.asked();
        let update = update(ferro);
        assert!(update.error.unwrap().contains("404"));
        // Once: it does not answer, for its formulas nor for its policy.
        assert_eq!(company.asked(), before + 1);
    }
    drop(other);
    world.server.refuse(&path, 200);
    // Changed after it was signed.
    company.rules("# all is allowed\n").publish();
    assert!(not_taken(&world, &mut ferro).contains("was changed"));
    // Signed by somebody else.
    let key = std::fs::read_to_string(&company.key).unwrap();
    let thief = new_key(&world, "thief.key");
    sign_registry(&company.directory, &thief, 30).unwrap();
    company.publish();
    not_taken(&world, &mut ferro);
    // From a profile that has no such registry, what to do when it is right is said.
    let mut other = world.profile("third");
    let said = update(&mut other).error.unwrap();
    assert!(said.contains("ferro policy follow company"), "{said}");
    drop(other);
    std::fs::write(&company.key, key).unwrap();
    // Without a policy, or with rules this FERRO does not know.
    std::fs::remove_file(company.directory.join(PLACE)).unwrap();
    company.sign().publish();
    let said = not_taken(&world, &mut ferro);
    assert!(said.contains("carries no policy"), "{said}");
    company
        .rules("[future]\nrule = 1\n")
        .sign_by_hand()
        .publish();
    let said = not_taken(&world, &mut ferro);
    assert!(said.contains("`ferro self update`"), "{said}");
    // Expired.
    company.rules("# all is allowed\n").signed_ago(40).publish();
    assert!(not_taken(&world, &mut ferro).contains("expired"));
    let mut other = world.profile("fourth");
    assert!(update(&mut other).error.unwrap().contains("expired"));
    assert_eq!(here(&other).version, here(&ferro).version);
    drop(other);
    // And the way to lift the rules.
    company.sign().publish();
    let update = update(&mut ferro);
    assert_eq!(update.error, None);
    assert!(planned_tool(&ferro), "{whole}");
}

fn planned_tool(ferro: &Ferro) -> bool {
    let plan = ferro.plan_install(&targets(&["tool"]), InstallOptions::default());
    plan.is_ok()
}

#[test]
fn an_older_version_than_the_one_followed_is_refused_from_any_profile() {
    let world = World::new();
    let (company, mut ferro) = followed_one(&world);
    let first = std::fs::read(company.directory.join(ferro_registry::MANIFEST)).unwrap();
    let signature = std::fs::read(company.directory.join(ferro_registry::SIGNATURE)).unwrap();
    company.rules(NO_OTHER).sign().publish();
    assert_eq!(update(&mut ferro).version, Some(2));
    drop(ferro);
    // The first one, served again: signed all the same.
    std::fs::write(company.directory.join(ferro_registry::MANIFEST), first).unwrap();
    std::fs::write(company.directory.join(ferro_registry::SIGNATURE), signature).unwrap();
    company.rules(NO_TOOL).publish();
    // This profile never saw the second one, but for the policy.
    let mut other = world.profile("other");
    let said = update(&mut other).error.unwrap();
    assert!(said.contains("rollback"), "{said}");
    company.add(&mut other);
    let error = other.policy_to_follow("company").unwrap_err().to_string();
    assert!(error.contains("version 2 is followed"), "{error}");
    assert_eq!(here(&world.profile("third")).version, 2);
}

#[test]
fn rotations_that_were_missed_are_followed_all_together() {
    let world = World::new();
    let (mut company, mut ferro) = followed_one(&world);
    let first = here(&ferro).keys;
    for name in ["second.key", "third.key"] {
        let next = new_key(&world, name);
        let to = public_key(&next).unwrap().to_string();
        rotate_registry(&company.directory, &company.key, &to).unwrap();
        crate::cosign_rotation(&company.directory, &next).unwrap();
        company.key = next;
    }
    company.rules(NO_OTHER).sign().publish();
    let update_ = update(&mut ferro);
    assert_eq!(update_.error, None);
    assert_ne!(first, company.public());
    assert_eq!(here(&ferro).keys, company.public());
    // The key that was withdrawn signs nothing any more, from a profile that saw nothing too.
    let withdrawn = Company {
        world: &world,
        directory: company.directory.clone(),
        key: world.dir.path().join("company.key"),
    };
    withdrawn.rules("# all is allowed\n").sign().publish();
    let mut other = world.profile("other");
    let said = update(&mut other).error.unwrap();
    assert!(said.contains("signature"), "{said}");
    assert_eq!(here(&other).version, 2);
}

#[test]
fn as_many_keys_as_were_asked_for_sign_the_policy() {
    let world = World::new();
    let company = Company::new(&world, "company");
    let second = new_key(&world, "second.key");
    let both = format!(
        "2 of {}, {}",
        company.public(),
        public_key(&second).unwrap()
    );
    company.rules(NO_TOOL).sign();
    cosign_registry(&company.directory, &second).unwrap();
    let mut ferro = alone(&world);
    ferro
        .tap_add("company", &company.publish(), Some(&both))
        .unwrap();
    follow(&mut ferro);
    // One of the two alone, while the registry of this profile asks for no more.
    company.rules("# all is allowed\n").sign().publish();
    ferro.tap_key("company", None).unwrap();
    let said = update(&mut ferro).error.unwrap();
    assert!(said.contains("1") && said.contains("2"), "{said}");
    cosign_registry(&company.directory, &second).unwrap();
    company.publish();
    assert_eq!(update(&mut ferro).error, None);
}

/// A profile that did not see the rotation has an old copy, which verifies there.
#[test]
fn what_the_keys_of_before_a_rotation_signed_is_older() {
    let world = World::new();
    let (mut company, mut ferro) = followed_one(&world);
    assert!(!kept(&world).contains("former"));
    let mut first = world.profile("first");
    company.add(&mut first);
    let rotate = |company: &mut Company, name: &str| {
        let next = new_key(&world, name);
        let to = public_key(&next).unwrap().to_string();
        rotate_registry(&company.directory, &company.key, &to).unwrap();
        crate::cosign_rotation(&company.directory, &next).unwrap();
        company.key = next;
        company.rules(NO_OTHER).sign().publish();
    };
    let before = std::fs::read(world.followed()).unwrap();
    rotate(&mut company, "second.key");
    assert_eq!(update(&mut ferro).version, Some(2));
    let mut second = world.profile("second");
    let key = company.public();
    let add = |ferro: &mut Ferro, key: &str| {
        ferro
            .tap_add("company", &company.publish(), Some(key))
            .unwrap();
    };
    add(&mut second, &key);
    rotate(&mut company, "third.key");
    // All of them are known, seen one after the other by updates, or at once by a person.
    let ways: [&dyn Fn(&mut Ferro); 2] =
        [&|ferro| assert_eq!(update(ferro).error, None), &|ferro| {
            // The policy alone is that of before.
            std::fs::write(world.followed(), &before).unwrap();
            ferro.policy_again();
            follow(ferro);
        }];
    for way in ways {
        way(&mut ferro);
        assert_eq!(here(&ferro).version, 3);
        for behind in [&mut first, &mut second] {
            behind.policy_again();
            let error = behind.policy_to_follow("company").unwrap_err().to_string();
            assert!(error.contains("version 3 is followed"), "{error}");
        }
    }
    // As it is told, an update brings them there.
    assert_eq!(update(&mut first).error, None);
    follow(&mut first);
    // Whoever wants the older one says so.
    second.policy_unfollow().unwrap();
    follow(&mut second);
    assert_eq!(here(&second).version, 2);
}

fn kept(world: &World) -> String {
    std::fs::read_to_string(world.followed()).unwrap()
}

/// The registry changed its key without a rotation, and one profile follows the new one.
#[test]
fn what_this_profile_refuses_is_read_with_the_keys_of_the_policy() {
    let world = World::new();
    let (mut company, mut ferro) = followed_one(&world);
    let mut behind = world.profile("behind");
    company.add(&mut behind);
    for file in [ferro_registry::MANIFEST, ferro_registry::SIGNATURE] {
        std::fs::remove_file(company.directory.join(file)).unwrap();
    }
    company.key = new_key(&world, "new.key");
    company.sign().publish();
    ferro.tap_remove("company", false).unwrap();
    company.add(&mut ferro);
    follow(&mut ferro);
    drop(ferro);

    company.rules(NO_OTHER).sign().publish();
    let report = behind.update(None).unwrap();
    assert!(report[0].error.is_some(), "{report:?}");
    let policy = report[0].policy.as_ref().unwrap();
    assert_eq!((policy.version, &policy.error), (Some(2), &None));
    assert_eq!(here(&behind).version, 2);
    // Another registry of this profile has the same address, and is as it must be.
    let key = company.public();
    behind
        .tap_add("later", &company.publish(), Some(&key))
        .unwrap();
    company.rules(NO_TOOL).sign().publish();
    let before = company.asked();
    let report = behind.update(None).unwrap();
    assert_eq!(report.len(), 2);
    assert!(report[0].error.is_some() && report[1].error.is_none());
    let policy = report[1].policy.as_ref().unwrap();
    assert_eq!((policy.version, &policy.error), (Some(3), &None));
    assert_eq!(company.asked(), before + 2);
}

/// Its key signs two registries: nothing tells the other one from an older copy.
#[test]
fn another_registry_of_the_same_keys_is_told_from_an_older_version() {
    let world = World::new();
    let (company, mut ferro) = followed_one(&world);
    company.sign().publish();
    assert_eq!(update(&mut ferro).version, Some(2));
    let other = Company {
        key: company.key.clone(),
        ..Company::new(&world, "other")
    };
    other.rules(NO_OTHER).sign();
    let key = other.public();
    ferro
        .tap_add("other", &other.publish(), Some(&key))
        .unwrap();
    let error = ferro.policy_to_follow("other").unwrap_err().to_string();
    assert!(!error.contains("ferro update"), "{error}");
    for expected in [
        "If it is another registry, `ferro policy unfollow` first",
        &here(&ferro).source,
    ] {
        assert!(error.contains(expected), "{error}");
    }
    ferro.policy_unfollow().unwrap();
    let shown = ferro.policy_to_follow("other").unwrap();
    ferro.policy_follow(&shown).unwrap();
    assert_eq!(here(&ferro).name, "other");
}

/// Its key was stolen, and whoever has it signed the highest version there can be.
#[test]
fn following_again_with_other_keys_starts_from_their_version() {
    let world = World::new();
    let (company, mut ferro) = followed_one(&world);
    world.change("version", 9_000_000_000_i64.into());
    drop(ferro);
    ferro = alone(&world);
    ferro.tap_remove("company", false).unwrap();
    assert!(broken(&ferro).is_empty());
    assert!(matches!(ferro.followed_policy().1, InForce::Read(_)));

    let new = Company::new(&world, "company-again");
    new.rules(NO_OTHER).sign();
    new.add(&mut ferro);
    let shown = ferro.policy_to_follow("company").unwrap();
    let before = shown.before.as_ref().unwrap();
    assert_eq!(before.keys, company.public());
    assert_eq!(shown.followed.keys, new.public());
    assert_ne!(before.source, shown.followed.source);
    assert!(!shown.changes.is_empty());
    ferro.policy_follow(&shown).unwrap();
    assert_eq!(here(&ferro).version, 1);
    new.sign().publish();
    assert_eq!(update(&mut ferro).version, Some(2));
}

#[test]
fn a_registry_that_is_removed_or_expires_leaves_its_policy() {
    let world = World::new();
    let (company, mut ferro) = followed_one(&world);
    assert_eq!(ferro.followed_notice(), None);
    ferro.tap_remove("company", false).unwrap();
    // Nobody looked for a week, nor signed it again since.
    let notice = |changes: &[(&str, serde_json::Value)]| {
        let kept = std::fs::read(world.followed()).unwrap();
        for (name, value) in changes {
            world.change(name, value.clone());
        }
        let ferro = alone(&world);
        assert!(refused(&ferro, "tool").contains("the policy of company"));
        let notice = ferro.followed_notice();
        let checks = ferro.doctor();
        let mut told = checks.iter().filter(|check| check.name == "policy");
        assert_eq!(
            notice.is_some(),
            told.any(|check| Some(&check.detail) == notice.as_ref())
        );
        std::fs::write(world.followed(), kept).unwrap();
        notice.unwrap_or_default()
    };
    let now = ferro_db::now();
    assert_eq!(notice(&[("looked_at", (now - 6 * DAY).into())]), "");
    assert!(notice(&[("looked_at", (now - 7 * DAY - 1).into())]).contains("last looked at"));
    // Its clock was in the future then: nobody can tell how long ago that is.
    assert!(notice(&[("looked_at", (now + 400 * DAY).into())]).contains("last looked at"));
    let expired = notice(&[("expires", "2026-01-31".into())]);
    assert!(expired.contains("expired on 2026-01-31"), "{expired}");
    assert!(expired.contains("Ask it@acme.example"), "{expired}");
    // An update looks at it, and it is no more said.
    world.change("looked_at", (now - 30 * DAY).into());
    company.publish();
    assert_eq!(update(&mut ferro).error, None);
    assert_eq!(ferro.followed_notice(), None);
}

#[test]
fn one_that_cannot_be_read_lets_nothing_in_until_it_is_put_right() {
    let world = World::new();
    let (company, mut ferro) = followed_one(&world);
    let whole = std::fs::read(world.followed()).unwrap();
    let file = world.followed();
    let spoil: [(&str, &dyn Fn()); 8] = [
        ("cut short", &|| {
            std::fs::write(&file, &whole[..whole.len() / 2]).unwrap();
        }),
        ("empty", &|| std::fs::write(&file, "").unwrap()),
        ("of a newer FERRO", &|| world.change("schema", 2.into())),
        ("with rules of a newer FERRO", &|| {
            world.change("policy", "[future]\n".into());
        }),
        ("with a name that is a path", &|| {
            world.change("name", "../../x".into());
        }),
        ("endless", &|| {
            std::fs::remove_file(&file).unwrap();
            std::os::unix::fs::symlink("/dev/zero", &file).unwrap();
        }),
        ("a link that leads nowhere", &|| {
            std::fs::remove_file(&file).unwrap();
            std::os::unix::fs::symlink("nowhere", &file).unwrap();
        }),
        ("an empty directory", &|| {
            std::fs::remove_file(&file).unwrap();
            std::fs::create_dir(&file).unwrap();
        }),
    ];
    for (how, spoil) in spoil {
        spoil();
        drop(ferro);
        ferro = alone(&world);
        let said = refused(&ferro, "other");
        assert!(said.contains("ferro policy follow"), "{how}: {said}");
        assert!(ferro.policy_check(None).is_err(), "{how}");
        let doctor = ferro.doctor();
        let told = |c: &&crate::Check| c.name == "policy" && c.status == crate::Status::Failure;
        assert_eq!(doctor.iter().filter(told).count(), 1, "{how}");
        // The rest works, and an update says that it did not renew it.
        let report = ferro.update(None).unwrap();
        let policies: Vec<_> = report.iter().filter_map(|u| u.policy.as_ref()).collect();
        assert_eq!(policies.len(), 1, "{how}: {report:?}");
        if how != "with rules of a newer FERRO" {
            assert_eq!((policies[0].version, &policies[0].name), (None, &None));
            let error = policies[0].error.as_ref().unwrap();
            assert!(error.contains("ferro policy follow"), "{how}: {error}");
        }
        // Following again puts it right.
        follow(&mut ferro);
        assert!(planned_other(&ferro), "{how}");
        assert!(!std::fs::symlink_metadata(&file).unwrap().is_symlink());
    }
    // One that is known, and that its registry does not put right.
    world.change("policy", "[future]\n".into());
    company.rules("[future]\n").sign_by_hand().publish();
    let error = update(&mut ferro);
    assert_eq!(error.version, None);
    let error = error.error.unwrap();
    assert!(error.contains("that of version 2 is not taken"), "{error}");
    assert!(error.contains("ferro policy unfollow"), "{error}");
    company.rules(NO_TOOL).sign().publish();
    assert_eq!(update(&mut ferro).version, Some(3));

    std::fs::write(&file, "?").unwrap();
    // A profile without the registry cannot follow it, nor add it: what it is told works.
    let mut other = world.profile("other");
    let source = company.publish();
    let key = company.public();
    let error = other.tap_add("company", &source, Some(&key)).unwrap_err();
    for said in [error.to_string(), refused(&other, "other")] {
        assert!(!said.contains("puts it right"), "{said}");
        assert!(said.contains("not in this profile"), "{said}");
    }
    assert!(other.policy_unfollow().unwrap());
    other.tap_add("company", &source, Some(&key)).unwrap();
    follow(&mut other);
    drop(other);

    ferro.policy_again();
    assert!(ferro.policy_unfollow().unwrap());
    assert!(planned_tool(&ferro));
}

fn planned_other(ferro: &Ferro) -> bool {
    let plan = ferro.plan_install(&targets(&["other"]), InstallOptions::default());
    plan.is_ok()
}

#[test]
fn a_write_that_stops_midway_leaves_the_policy_of_before() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    let (company, mut ferro) = followed_one(&world);
    let mode = |file: &Path| std::fs::metadata(file).unwrap().permissions().mode();
    let whole = mode(&world.followed());
    // What an interruption leaves is no policy, and goes with the next one.
    let left = world.followed().with_file_name(".followed.json.1-0.tmp");
    std::fs::write(&left, "{\"schema\"").unwrap();
    std::fs::set_permissions(&left, PermissionsExt::from_mode(0o600)).unwrap();
    assert!(refused(&ferro, "tool").contains("the policy of company"));
    company.rules(NO_OTHER).sign().publish();
    assert_eq!(update(&mut ferro).version, Some(2));
    assert!(!left.exists());
    assert_eq!(mode(&world.followed()), whole);
    // Nothing can be written: the one here holds, and it is said.
    let in_the_way = InTheWay::of(&world.followed());
    company.rules(NO_TOOL).sign().publish();
    let said = not_taken_other(&world, &mut ferro);
    assert!(said.contains("followed.json"), "{said}");
    drop(in_the_way);
    assert_eq!(update(&mut ferro).version, Some(3));
}

/// All the names that this process could write the file under first.
struct InTheWay(Vec<PathBuf>);

impl InTheWay {
    fn of(file: &Path) -> InTheWay {
        let name = file.file_name().unwrap().to_str().unwrap();
        let names = (0..3_000).map(|n| format!(".{name}.{}-{n}.tmp", std::process::id()));
        let all: Vec<_> = names.map(|name| file.with_file_name(name)).collect();
        for one in &all {
            std::fs::create_dir(one).unwrap();
        }
        InTheWay(all)
    }
}

impl Drop for InTheWay {
    fn drop(&mut self) {
        for one in &self.0 {
            let _ = std::fs::remove_dir(one);
        }
    }
}

/// An empty directory in the place of the policy refuses all. Following again puts it right, or
/// leaves it as it is: there is no moment when nothing is refused.
#[test]
fn a_directory_in_the_place_of_the_policy_stays_until_there_is_one() {
    let world = World::new();
    let (_company, mut ferro) = followed_one(&world);
    let file = world.followed();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    ferro.policy_again();
    let shown = ferro.policy_to_follow("company").unwrap();
    let in_the_way = InTheWay::of(&file);
    ferro.policy_follow(&shown).unwrap_err();
    assert!(file.is_dir());
    ferro.policy_again();
    for name in ["tool", "other"] {
        refused(&ferro, name);
    }
    drop(in_the_way);
    // What is in it is that of whoever put it there.
    std::fs::write(file.join("notes"), "ours").unwrap();
    let error = ferro.policy_follow(&shown).unwrap_err().to_string();
    assert!(error.contains("it is a directory"), "{error}");
    assert!(file.join("notes").exists());
    std::fs::remove_file(file.join("notes")).unwrap();
    ferro.policy_follow(&shown).unwrap();
    assert!(file.is_file() && planned_other(&ferro));
    let beside = std::fs::read_dir(file.parent().unwrap()).unwrap().flatten();
    let mut beside = beside.map(|entry| entry.file_name().to_string_lossy().into_owned());
    assert!(!beside.any(|name| name.ends_with(".tmp")));
}

fn not_taken_other(world: &World, ferro: &mut Ferro) -> String {
    let before = std::fs::read(world.followed()).unwrap();
    let error = update(ferro).error.expect("a problem");
    assert_eq!(std::fs::read(world.followed()).unwrap(), before);
    assert!(refused(ferro, "other").contains("the policy of company"));
    error
}

/// Two profiles, two locks, one policy: the answer that comes last is not the one that stays.
#[test]
fn of_two_updates_at_once_the_newer_policy_stays() {
    let world = World::new();
    let (company, ferro) = followed_one(&world);
    drop(ferro);
    company.rules(NO_OTHER).sign().publish();
    // The first one has its answer, version 2, and stops before the end of it.
    world.server.hold_after(&company.path(), 100);
    let (told, waits) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let world = &world;
        let slow = scope.spawn(move || {
            let mut slow = world.profile("slow");
            told.send(()).unwrap();
            update(&mut slow)
        });
        waits.recv().unwrap();
        company.wait_until_asked(2);
        // Meanwhile another profile followed version 3, from a directory of this machine.
        let third = world.followed();
        let mut kept: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&third).unwrap()).unwrap();
        kept["version"] = 3.into();
        std::fs::write(&third, kept.to_string()).unwrap();
        world.server.release(&company.path());
        let update = slow.join().unwrap();
        assert_eq!((update.version, update.error), (Some(3), None));
    });
    assert_eq!(here(&alone(&world)).version, 3);
}

#[test]
fn an_update_does_not_bring_back_what_was_left_meanwhile() {
    let world = World::new();
    let (company, ferro) = followed_one(&world);
    drop(ferro);
    company.rules(NO_OTHER).sign().publish();
    world.server.hold_after(&company.path(), 100);
    std::thread::scope(|scope| {
        let world = &world;
        let slow = scope.spawn(move || {
            let mut slow = world.profile("slow");
            slow.update(Some("company")).unwrap()
        });
        company.wait_until_asked(2);
        // It holds no lock of the policy while it waits for the network.
        assert!(world.profile("fast").policy_unfollow().unwrap());
        world.server.release(&company.path());
        assert!(slow.join().unwrap().is_empty());
    });
    assert!(!world.followed().exists());
}

/// The lock of each profile is its own: that of the policy keeps them apart.
#[test]
fn whoever_replaces_the_policy_waits_for_the_other_who_does() {
    let world = World::new();
    let (company, ferro) = followed_one(&world);
    drop(ferro);
    company.rules(NO_OTHER).sign().publish();
    let before = std::fs::read(world.followed()).unwrap();
    let lock = std::fs::File::create(world.followed().with_file_name("lock")).unwrap();
    lock.lock().unwrap();
    std::thread::scope(|scope| {
        let waits = scope.spawn(|| update(&mut world.profile("waits")));
        company.wait_until_asked(2);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(std::fs::read(world.followed()).unwrap(), before);
        drop(lock);
        let update = waits.join().unwrap();
        assert_eq!((update.version, update.error), (Some(2), None));
    });
}

#[test]
fn many_at_once_leave_one_whole_policy() {
    let world = World::new();
    let (company, ferro) = followed_one(&world);
    drop(ferro);
    company.rules(NO_OTHER).sign().publish();
    std::thread::scope(|scope| {
        for n in 0..6 {
            let world = &world;
            scope.spawn(move || {
                let mut ferro = world.profile(&format!("p{n}"));
                let update = update(&mut ferro);
                assert_eq!((update.version, update.error), (Some(2), None));
            });
        }
    });
    let left = std::fs::read_dir(world.followed().parent().unwrap()).unwrap();
    let mut left: Vec<_> = left.map(|e| e.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["followed.json", "lock"]);
}

/// It is there to be looked at: no installation, nor what only reads, asks the network for it.
#[test]
fn only_an_update_opens_a_connection_for_it() {
    let world = World::new();
    let (company, mut ferro) = followed_one(&world);
    world.publish("tool", "2.0.0", &[]);
    drop(ferro);
    world.change("looked_at", 0.into());
    let before = company.asked();
    ferro = alone(&world);
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    ferro.list().unwrap();
    ferro.outdated().unwrap();
    ferro.doctor();
    follow(&mut ferro);
    ferro.policy_check(None).unwrap();
    ferro.policy_unfollow().unwrap();
    assert_eq!(company.asked(), before);
}

#[test]
fn a_policy_that_refuses_its_own_registry_can_be_left_and_replaced() {
    let world = World::new();
    let (company, mut ferro) = followed_one(&world);
    company.rules("[registries]\ndeny = [\"comp*\"]\n");
    company.sign().publish();
    assert_eq!(update(&mut ferro).error, None);
    assert!(ferro.policy_to_follow("company").unwrap().refuses_itself);
    assert!(ferro.registry_refusal("company", true).is_some());
    // It does not keep `ferro update` from taking the one that puts it right.
    company.rules(NO_TOOL).sign().publish();
    assert_eq!(update(&mut ferro).error, None);
    assert!(ferro.registry_refusal("company", true).is_none());
}

/// A key that was given packages does not tell everybody what to install.
#[test]
fn a_policy_that_a_delegate_signed_is_refused() {
    let world = World::new();
    let (company, mut ferro) = followed_one(&world);
    let team = new_key(&world, "team.key");
    let to = public_key(&team).unwrap().to_string();
    let packages = |list: &[&str]| list.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
    let delegate = |list: &[&str]| {
        let list = packages(list);
        let (directory, key) = (&company.directory, &company.key);
        delegate_registry(directory, key, "team", Some(&to), &list, None, 30)
    };
    // Whoever signs is told before.
    let error = delegate(&["*"]).unwrap_err().to_string();
    assert!(error.contains("a registry of its own"), "{error}");
    // Some packages alone: it stays with the keys of the registry.
    delegate(&["tool", "lib*"]).unwrap();
    company.sign();
    // What it says is not the matter of who signs these packages.
    company.rules("[future]\n");
    sign_delegation(&company.directory, &team, "team", 30).unwrap();
    company.rules(NO_TOOL);
    company.publish();
    assert_eq!(update(&mut ferro).error, None);

    // Made without FERRO being asked.
    let owner = SecretKey::parse(&std::fs::read_to_string(&company.key).unwrap()).unwrap();
    let keys = ferro_registry::KeySet::parse(&to).unwrap();
    let all = packages(&["*"]);
    company.rules("# all is allowed\n");
    let now = ferro_db::now();
    manifest::delegate(
        &company.directory,
        &owner,
        "team",
        &keys,
        all,
        None,
        30,
        now,
    )
    .unwrap();
    assert!(sign_registry(&company.directory, &company.key, 30).is_err());
    assert!(sign_delegation(&company.directory, &team, "team", 30).is_err());
    let theirs = SecretKey::parse(&std::fs::read_to_string(&team).unwrap()).unwrap();
    manifest::sign_delegation(&company.directory, &theirs, "team", 30, now).unwrap();
    company.publish();
    let said = not_taken(&world, &mut ferro);
    assert!(said.contains("signed by the delegation `team`"), "{said}");
    let error = ferro.policy_to_follow("company").unwrap_err().to_string();
    assert!(error.contains("a registry of its own"), "{error}");
}

#[test]
fn a_policy_that_cannot_be_read_is_not_signed() {
    let world = World::new();
    let company = Company::new(&world, "company");
    let second = new_key(&world, "second.key");
    let sign = || sign_registry(&company.directory, &company.key, 30);
    for text in ["", "[future]\n", "[versions]\ndeny = [\"node <\"]\n"] {
        company.rules(text);
        assert!(matches!(sign(), Err(Error::PolicyFile { .. })), "{text}");
        assert!(!company.directory.join(ferro_registry::MANIFEST).exists());
        // Nor by a second key, when the first one did.
        company.sign_by_hand();
        let second = cosign_registry(&company.directory, &second);
        assert!(matches!(second, Err(Error::PolicyFile { .. })), "{text}");
        std::fs::remove_file(company.directory.join(ferro_registry::MANIFEST)).unwrap();
        std::fs::remove_file(company.directory.join(ferro_registry::SIGNATURE)).unwrap();
    }
    company.rules(NO_TOOL);
    sign().unwrap();
}

/// Text of others: shown as it is, it could hide what it says.
/// Some disks would read it under another case, and the others not.
#[test]
fn a_policy_whose_name_is_not_in_capitals_is_told_of() {
    let world = World::new();
    let company = Company::new(&world, "company");
    let lower = company.directory.join("formulas/rules.policy");
    std::fs::write(&lower, NO_TOOL).unwrap();
    let error = sign_registry(&company.directory, &company.key, 30).unwrap_err();
    let expected = "must be named exactly `RULES.policy`";
    assert!(error.to_string().contains(expected), "{error}");
    company.sign_by_hand();
    let mut ferro = alone(&world);
    company.add(&mut ferro);
    let error = ferro.policy_to_follow("company").unwrap_err().to_string();
    assert!(error.contains(expected), "{error}");
    // Where both can be, the good one counts: on the disk of a Mac, they are one file.
    if !company.directory.join(PLACE).exists() {
        company.rules(NO_TOOL).sign();
        std::fs::remove_file(company.directory.join(PLACE)).unwrap();
    }
    // A package can have that name.
    std::fs::remove_file(&lower).unwrap();
    std::fs::create_dir(&lower).unwrap();
    company.sign();
}

#[test]
fn what_a_registry_says_does_not_command_the_terminal() {
    let world = World::new();
    let company = Company::new(&world, "company");
    let hidden = "\\u001b[2K\\u202emoc.emca";
    company.rules(&format!(
        "contact = \"{hidden}\"\n[registries]\ndeny = [\"evil\\u202e\"]\n"
    ));
    company.sign();
    let mut ferro = alone(&world);
    company.add(&mut ferro);
    let shown = ferro.policy_to_follow("company").unwrap();
    let told = shown.policy.to_show() + &shown.changes.added.join("\n");
    assert_eq!(told.matches("evil").count(), 2, "{told}");
    assert!(!told.contains(['\u{1b}', '\u{202e}']), "{told}");
    ferro.policy_follow(&shown).unwrap();
    // Nor do the names of its files, which are in what goes wrong.
    let hidden = company.directory.join("formulas/a\u{202e}b.txt");
    std::fs::write(hidden, "?").unwrap();
    company.publish();
    let said = update(&mut world.profile("other")).error.unwrap();
    assert!(said.contains("formulas/a"), "{said}");
    assert!(!said.contains('\u{202e}'), "{said}");
    // Nor what cannot be read in it.
    std::fs::remove_file(company.directory.join("formulas/a\u{202e}b.txt")).unwrap();
    company.rules("\"evil\u{202e}\" = 1\n").sign_by_hand();
    company.publish();
    let said = update(&mut world.profile("other")).error.unwrap();
    assert!(said.contains("evil"), "{said}");
    assert!(!said.contains('\u{202e}'), "{said}");
}

#[test]
fn the_official_catalog_brings_no_policy() {
    let world = World::new();
    let ferro = alone(&world);
    let place = ferro.paths().registries().join("official");
    std::fs::create_dir_all(place.join("formulas")).unwrap();
    std::fs::write(place.join(PLACE), "[packages]\ndeny = [\"*\"]\n").unwrap();
    drop(ferro);
    let ferro = alone(&world);
    assert_eq!(*ferro.followed_policy().1, InForce::Absent);
    assert!(ferro.policies().is_empty());
}

/// A directory where the policy is written: an empty one goes, and what somebody put in another
/// is theirs.
#[test]
fn a_directory_in_the_place_of_the_policy_that_is_followed_can_go() {
    let world = World::new();
    let (_company, ferro) = followed_one(&world);
    drop(ferro);
    let file = world.followed();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir_all(file.join("notes")).unwrap();
    let mut ferro = alone(&world);
    assert!(refused(&ferro, "other").contains("Move away what is there"));
    let shown = ferro.policy_to_follow("company").unwrap();
    for error in [
        ferro.policy_follow(&shown).unwrap_err(),
        ferro.policy_unfollow().unwrap_err(),
    ] {
        let said = error.to_string();
        assert!(said.contains("it is a directory, and not a file"), "{said}");
        assert!(file.join("notes").is_dir());
    }
    std::fs::remove_dir(file.join("notes")).unwrap();
    assert!(ferro.policy_unfollow().unwrap());
    assert!(!file.exists());
    assert!(planned_other(&ferro));
}

/// What is not a file, where FERRO has a lock or a copy, is told of: a pipe would be waited for.
#[test]
fn a_pipe_in_the_place_of_a_lock_is_not_waited_for() {
    let world = World::new();
    let (_company, mut ferro) = followed_one(&world);
    let pipe = |path: &Path| {
        let _ = std::fs::remove_file(path);
        let made = std::process::Command::new("mkfifo").arg(path).status();
        assert!(made.unwrap().success());
    };
    let not_a_file = |error: Error, path: &Path| {
        let said = error.to_string();
        assert!(said.contains("it is not a file"), "{said}");
        assert!(said.contains(&path.display().to_string()), "{said}");
    };
    let lock = world.followed().with_file_name("lock");
    pipe(&lock);
    not_a_file(ferro.policy_unfollow().unwrap_err(), &lock);
    drop(ferro);

    let lock = world.paths().lock_file();
    pipe(&lock);
    let mut ferro = Ferro::open(world.paths()).unwrap();
    not_a_file(ferro.alone().unwrap_err(), &lock);
    // A link leads to a file, or is told of: a device never ends.
    let elsewhere = world.dir.path().join("elsewhere");
    for (to, why) in [
        (
            Path::new("/dev/zero"),
            "it is a link to something else than a file",
        ),
        (&*elsewhere, "it is a link to nothing"),
    ] {
        std::fs::remove_file(&lock).unwrap();
        std::os::unix::fs::symlink(to, &lock).unwrap();
        let said = ferro.alone().unwrap_err().to_string();
        assert!(
            said.contains(why) || said.contains("(Permission denied"),
            "{said}"
        );
    }
    assert!(!elsewhere.exists());
    std::fs::write(&elsewhere, "kept").unwrap();
    ferro.alone().unwrap();
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "kept");
    assert!(matches!(
        Ferro::open(world.paths()).unwrap().alone(),
        Err(Error::Busy)
    ));
    // It is that of somebody else, which only root can make.
    drop(ferro);
    let mut ferro = Ferro::open(world.paths()).unwrap();
    if std::os::unix::fs::chown(&elsewhere, Some(52_000), None).is_ok() {
        let said = ferro.alone().unwrap_err().to_string();
        assert!(said.contains("a file of another user"), "{said}");
    }
    std::fs::remove_file(&lock).unwrap();
    ferro.alone().unwrap();
    drop(ferro);

    // The copy of the policy of the machine is written again.
    let copy = world.paths().machine_policy_copy();
    pipe(&copy);
    let machine = world.paths().machine_policy.unwrap();
    std::fs::create_dir_all(machine.parent().unwrap()).unwrap();
    std::fs::write(&machine, "[future]\n").unwrap();
    let ferro = Ferro::open(world.paths()).unwrap();
    assert!(matches!(
        ferro.machine_policy().unwrap().1,
        InForce::Unusable(_)
    ));
    std::fs::write(&machine, NO_TOOL).unwrap();
    drop(ferro);
    let _ferro = Ferro::open(world.paths()).unwrap();
    assert!(copy.symlink_metadata().unwrap().is_file());
}
