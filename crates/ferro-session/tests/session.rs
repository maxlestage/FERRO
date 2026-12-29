//! Sessions on real installations: made-up registries and a made-up Homebrew, served by a
//! server of this machine.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime};

use ferro_config::Paths;
use ferro_core::homebrew::api::{Catalog, Retired, catalog_url};
use ferro_core::homebrew::cask::CaskEntry;
use ferro_core::homebrew::plan::Mode;
use ferro_core::homebrew::store::Store;
use ferro_core::homebrew::{Bottle, BrewFormula, Index, Tag, runtime::missing_runtime};
use ferro_core::{
    Ferro, InstallOptions, Silent, Target, WithdrawalRequest, WithdrawalSeverity, withdraw_version,
};
use ferro_session::Session;
use ferro_session::messages::{
    Ask, Card, Change, End, Found, Homebrew, How, Id, Kind, Lists, Reason, Row, Source, Step, Tell,
    Trouble, Want, What,
};
use ferro_testkit::{
    Entry, TempDir, TestServer, publish_source_tool, publish_tool, sha256, tar_gz, zip,
};
use serde_json::json;

/// Longer than anything takes: it is wrong before.
const LONG: Duration = Duration::from_secs(60);

struct World {
    dir: TempDir,
    server: TestServer,
    paths: Paths,
    catalog: Catalog,
}

impl World {
    /// Without any Homebrew, whatever this machine has.
    fn new() -> World {
        World::with("[homebrew]\nenabled = false\n")
    }

    fn with(config: &str) -> World {
        let dir = TempDir::new("session");
        // The policy of the machine is that of the test, whatever this one has.
        let machine = dir.path().join("policy.toml");
        let paths = Paths::at(dir.path().join("ferro")).with_machine_policy(machine);
        paths.ensure().unwrap();
        std::fs::write(paths.config_file(), config).unwrap();
        World {
            dir,
            server: TestServer::start(),
            paths,
            catalog: Catalog {
                // Later than what is installed.
                generated_at: 4_000_000_000,
                homebrew_version: "7.0.0".to_owned(),
                ..Catalog::default()
            },
        }
    }

    /// With the packages of a made-up Homebrew, that FERRO follows; `None` on a system that
    /// lacks what they need.
    fn homebrew() -> Option<World> {
        if cfg!(target_os = "linux") && missing_runtime().any() {
            return None;
        }
        let world = World::with("");
        world.settings(&format!("prefix = \"{}\"\n", world.prefix().display()));
        for directory in ["Cellar", "Library/Homebrew"] {
            std::fs::create_dir_all(world.prefix().join(directory)).unwrap();
        }
        Some(world)
    }

    fn settings(&self, more: &str) {
        let config = format!(
            "[homebrew]\nbottles = \"{}\"\napi = \"{}\"\ntaps = \"{}\"\n{more}[download]\nretries = 0\n",
            self.server.url("/bottles"),
            self.server.url("/api"),
            self.server.url("/taps"),
        );
        std::fs::write(self.paths.config_file(), config).unwrap();
    }

    fn prefix(&self) -> PathBuf {
        self.dir.path().join("homebrew")
    }

    fn ferro(&self) -> Ferro {
        Ferro::open(self.paths.clone()).unwrap()
    }

    fn publish(&self, name: &str, version: &str, needs: &[&str]) {
        let registries = self.paths.registries();
        publish_tool(&self.server, &registries, "test", name, version, needs);
    }

    /// What Homebrew publishes, with a command of its name.
    fn bottle(&mut self, name: &str, version: &str, needs: &[&str]) {
        let archive = tar_gz(&[Entry::bin(
            &format!("{name}/{version}/bin/{name}"),
            &format!("#!/bin/sh\necho {name} {version}\n"),
        )]);
        let digest = sha256(&archive);
        let path = format!("/bottles/{name}/blobs/sha256:{digest}");
        self.server.serve(&path, archive);
        self.catalog.formulas.retain(|f| f.name != name);
        self.catalog.formulas.push(BrewFormula {
            name: name.to_owned(),
            version: version.to_owned(),
            description: format!("The {name} of Homebrew"),
            bottle: Some(Bottle {
                sha256: digest,
                cellar: ":any".to_owned(),
                tag: None,
            }),
            dependencies: needs.iter().map(|&n| n.to_owned()).collect(),
            executables: vec![name.to_owned()],
            ..BrewFormula::default()
        });
        self.write();
    }

    /// An application, with these artifacts.
    fn cask(&mut self, token: &str, version: &str, artifact: serde_json::Value) {
        self.catalog.casks.retain(|c| c.token != token);
        self.catalog.casks.push(CaskEntry {
            token: token.to_owned(),
            version: version.to_owned(),
            description: format!("The application {token}"),
            urls: vec![format!("https://127.0.0.1:1/{token}.zip")],
            sha256: Some("0".repeat(64)),
            artifacts: vec![artifact],
            ..CaskEntry::default()
        });
        self.write();
    }

    /// The catalog, just compared with the published one.
    fn write(&self) {
        let (file, tag) = self.index();
        std::fs::create_dir_all(self.paths.root.join("homebrew")).unwrap();
        Index::write(&file, &self.catalog, &tag).unwrap();
        // On an Intel Mac, FERRO knows what Homebrew last compiled for them: not here.
        let last = Store::new(&self.paths.root.join("homebrew"), &tag).last_file();
        Index::write(&last, &Catalog::default(), &tag).unwrap();
        std::fs::write(file.with_extension("etag"), "x").unwrap();
    }

    /// Where the catalog is, and of which system.
    fn index(&self) -> (PathBuf, Tag) {
        let tag = self.ferro().brew_place().unwrap().tag;
        let store = Store::new(&self.paths.root.join("homebrew"), &tag);
        (store.index_file(), tag)
    }

    /// Two days later: it is to be compared again. The published one is the same, and its
    /// server says so once it is released. Returns its path there.
    fn two_days_later(&self) -> String {
        let (file, tag) = self.index();
        let etag = std::fs::File::options()
            .write(true)
            .open(file.with_extension("etag"));
        let old = SystemTime::now() - Duration::from_secs(2 * 24 * 3600);
        etag.unwrap().set_modified(old).unwrap();
        let path = catalog_url("/api", &tag);
        self.server.serve(&path, "");
        self.server.answer_with(&path, "etag", "x");
        self.server.hold(&path);
        path
    }

    fn talk(&self) -> Talk {
        let (to, told) = channel();
        Talk {
            session: Session::start(&self.paths, &to),
            told,
            heard: Vec::new(),
        }
    }
}

/// A session, and what it told.
struct Talk {
    session: Session,
    told: Receiver<Tell>,
    heard: Vec<Tell>,
}

impl Talk {
    /// Waits for what `wanted` recognises.
    fn until<T>(&mut self, mut wanted: impl FnMut(&Tell) -> Option<T>) -> T {
        let end = Instant::now() + LONG;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let told = self.told.recv_timeout(left);
            let told = told.unwrap_or_else(|_| panic!("nothing: {:#?}", self.heard));
            let found = wanted(&told);
            self.heard.push(told);
            if let Some(found) = found {
                return found;
            }
        }
    }

    fn lists(&mut self) -> Lists {
        self.session.ask(Ask::Lists);
        self.until(|told| match told {
            Tell::Lists(lists) if lists.complete => Some(lists.clone()),
            _ => None,
        })
    }

    /// Those that are told first, whether a catalog is to come or not.
    fn first_lists(&mut self) -> Lists {
        self.session.ask(Ask::Lists);
        self.until(|told| match told {
            Tell::Lists(lists) => Some(lists.clone()),
            _ => None,
        })
    }

    fn search(&mut self, number: u64, text: &str) -> Found {
        let text = text.to_owned();
        self.session.ask(Ask::Search { number, text });
        self.until(|told| match told {
            Tell::Found(found) if found.number == number => Some(found.clone()),
            _ => None,
        })
    }

    fn card(&mut self) -> (u64, Card) {
        self.until(|told| match told {
            Tell::Plan { number, card } => Some((*number, card.clone())),
            Tell::Trouble(_) | Tell::Homebrew { .. } | Tell::End(_) => panic!("{told:?}"),
            _ => None,
        })
    }

    fn plan(&mut self, want: Want) -> (u64, Card) {
        self.session.ask(Ask::Plan(want));
        self.card()
    }

    fn trouble(&mut self) -> Trouble {
        self.until(|told| match told {
            Tell::Trouble(trouble) => Some(trouble.clone()),
            Tell::Plan { .. } | Tell::End(_) => panic!("{told:?}"),
            _ => None,
        })
    }

    fn end(&mut self) -> End {
        self.until(|told| match told {
            Tell::End(end) => Some(end.clone()),
            Tell::Trouble(_) | Tell::Plan { .. } | Tell::Followed => panic!("{told:?}"),
            _ => None,
        })
    }

    /// Plans it, agrees, and waits for the end.
    fn done(&mut self, want: Want) -> End {
        let (plan, _) = self.plan(want);
        self.session.ask(Ask::Go { plan });
        self.end()
    }
}

fn own(name: &str) -> Id {
    id(name, Source::Ferro, Kind::Package)
}

fn theirs(name: &str) -> Id {
    id(name, Source::Homebrew, Kind::Package)
}

fn application(name: &str) -> Id {
    id(name, Source::Homebrew, Kind::Application)
}

fn id(name: &str, source: Source, kind: Kind) -> Id {
    Id {
        name: name.to_owned(),
        source,
        kind,
    }
}

/// `base 1.0.0`, `app 1.0.0 → 1.1.0`: what changes, in a few words.
fn told(changes: &[Change]) -> Vec<String> {
    let one = |change: &Change| {
        let name = &change.id.name;
        match &change.how {
            How::Install { version } => format!("{name} {version}"),
            How::Replace { from, to } => format!("{name} {from} → {to}"),
            How::Remove { version } => format!("no {name} {version}"),
            other => format!("{name} {other:?}"),
        }
    };
    changes.iter().map(one).collect()
}

fn row<'a>(rows: &'a [Row], name: &str) -> &'a Row {
    let row = rows.iter().find(|row| row.id.name == name);
    row.unwrap_or_else(|| panic!("no {name} in {rows:#?}"))
}

fn names(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|row| row.id.name.as_str()).collect()
}

/// Installs beside the session, as another command does.
fn install(ferro: &mut Ferro, name: &str) {
    let target = [Target::parse(name).unwrap()];
    let plan = ferro.plan_install(&target, InstallOptions::default());
    ferro.install(&plan.unwrap(), &mut Silent).unwrap();
}

#[test]
fn a_plan_is_shown_then_done() {
    let world = World::new();
    world.publish("base", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["base"]);
    let mut talk = world.talk();
    let lists = talk.lists();
    assert_eq!(lists.installed, []);
    assert_eq!(lists.homebrew, Homebrew::None);

    let (plan, card) = talk.plan(Want::Install(own("app")));
    assert_eq!(told(&card.changes), ["base 1.0.0", "app 1.0.0"]);
    assert_eq!(
        card.changes.iter().map(|c| c.asked).collect::<Vec<_>>(),
        [false, true]
    );
    assert_eq!(card.command, "ferro install app");
    // It was only shown.
    assert_eq!(talk.lists().installed, []);

    talk.session.ask(Ask::Go { plan });
    let end = talk.end();
    assert_eq!(told(&end.done), ["base 1.0.0", "app 1.0.0"]);
    assert!(end.left.is_empty() && end.troubles.is_empty() && !end.stopped);
    let steps = |of: &str| -> Vec<Step> {
        let steps = talk.heard.iter().filter_map(|told| match told {
            Tell::Step { package, step } if package == of => Some(*step),
            _ => None,
        });
        steps.collect()
    };
    assert_eq!(steps("app"), [Step::Ready, Step::Install]);
    let bytes = |told: &Tell| matches!(told, Tell::Bytes { package, .. } if package == "app");
    assert!(talk.heard.iter().any(bytes));

    let lists = talk.lists();
    assert_eq!(names(&lists.installed), ["app", "base"]);
    // One agreement is undone at once.
    assert_eq!(world.ferro().plan_rollback_batch(None).unwrap().len(), 2);
    assert_eq!(row(&lists.installed, "base").needed_by, 1);
    // The same agreement is not used twice.
    talk.session.ask(Ask::Go { plan });
    assert!(talk.trouble().text.contains("not the last one"));

    // What is needed stays; what is not goes.
    talk.session.ask(Ask::Plan(Want::Remove(own("base"))));
    let trouble = talk.trouble();
    assert!(trouble.text.contains("needed by app"), "{trouble:?}");
    let end = talk.done(Want::Remove(own("app")));
    assert_eq!(told(&end.done), ["no app 1.0.0"]);
    assert_eq!(names(&talk.lists().installed), ["base"]);
}

#[test]
fn everything_is_brought_up_to_date_but_what_is_pinned_or_built() {
    let world = World::new();
    let all = ["one", "two", "held", "made", "bad"];
    for name in all {
        world.publish(name, "1.0.0", &[]);
    }
    let mut ferro = world.ferro();
    for name in all {
        install(&mut ferro, name);
    }
    ferro.pin("held").unwrap();
    drop(ferro);
    for name in ["one", "two", "held"] {
        world.publish(name, "1.1.0", &[]);
    }
    let mut talk = world.talk();
    let lists = talk.lists();
    let held = row(&lists.installed, "held");
    assert_eq!(held.newer.as_deref(), Some("1.1.0"));
    assert_eq!(held.notes[0].what, What::Pinned);
    assert_eq!(row(&lists.installed, "made").newer, None);
    let (_, card) = talk.plan(Want::UpgradeAll);
    assert_eq!(
        told(&card.changes),
        ["one 1.0.0 → 1.1.0", "two 1.0.0 → 1.1.0"]
    );
    assert_eq!(card.warnings, ["held is pinned at 1.0.0: left alone"]);
    assert_eq!(card.command, "ferro upgrade");

    // Withdrawn, and nothing else to have: it is said whatever becomes of the others.
    let withdrawal = WithdrawalRequest {
        name: "bad",
        version: Some("1.0.0"),
        severity: WithdrawalSeverity::Dangerous,
        reason: "it sends your files away",
        instead: None,
    };
    withdraw_version(&world.paths.registries().join("test"), &withdrawal).unwrap();
    let warned = |card: &Card| {
        let [held, bad] = &card.warnings[..] else {
            panic!("{card:?}")
        };
        let both = [held, bad];
        assert!(
            both.contains(&&"held is pinned at 1.0.0: left alone".to_owned())
                && both.iter().any(|w| w.contains("sends your files away")),
            "{both:?}"
        );
    };
    warned(&talk.plan(Want::UpgradeAll).1);

    // One that is built is left out, and does not keep the others away.
    publish_source_tool(
        &world.server,
        &world.paths.registries(),
        "test",
        "made",
        "2.0.0",
    );
    let (plan, card) = talk.plan(Want::UpgradeAll);
    assert_eq!(
        told(&card.changes),
        ["one 1.0.0 → 1.1.0", "two 1.0.0 → 1.1.0"]
    );
    warned(&card);
    assert_eq!(card.command, "ferro upgrade one two");
    let [left] = &card.elsewhere[..] else {
        panic!("{card:?}")
    };
    assert_eq!(
        (left.reason, &left.commands[..]),
        (Reason::Build, &["ferro upgrade made".to_owned()][..])
    );
    talk.session.ask(Ask::Go { plan });
    assert_eq!(talk.end().done.len(), 2);
    // Alone, it is refused with the command too.
    talk.session.ask(Ask::Plan(Want::Upgrade(own("made"))));
    let trouble = talk.trouble();
    assert_eq!(
        (trouble.reason, trouble.text.as_str(), &trouble.commands[..]),
        (
            Reason::Build,
            "made is built from source",
            &["ferro upgrade made".to_owned()][..]
        )
    );
}

/// What a policy refuses is told of once, also when others are built from source.
#[test]
fn what_the_policy_refuses_is_told_of_once() {
    let world = World::new();
    for name in ["one", "made", "bad"] {
        world.publish(name, "1.0.0", &[]);
        install(&mut world.ferro(), name);
    }
    for name in ["one", "bad"] {
        world.publish(name, "1.1.0", &[]);
    }
    let rules = "[packages]\ndeny = [\"bad\"]\n";
    std::fs::write(world.paths.machine_policy.clone().unwrap(), rules).unwrap();
    let times = |card: &Card| {
        let elsewhere = card.elsewhere.iter().map(|trouble| &trouble.text);
        let said = card.warnings.iter().chain(elsewhere);
        said.filter(|text| text.contains("bad")).count()
    };
    let mut talk = world.talk();
    let (_, card) = talk.plan(Want::UpgradeAll);
    assert_eq!((told(&card.changes).len(), times(&card)), (1, 1));
    let registries = world.paths.registries();
    publish_source_tool(&world.server, &registries, "test", "made", "2.0.0");
    let (_, card) = talk.plan(Want::UpgradeAll);
    assert_eq!(told(&card.changes), ["one 1.0.0 → 1.1.0"]);
    assert_eq!(times(&card), 1, "{card:#?}");
    let [left] = &card.elsewhere[..] else {
        panic!("{card:#?}")
    };
    assert_eq!(left.reason, Reason::Build);
}

#[test]
fn what_changed_since_it_was_shown_is_shown_again() {
    let world = World::new();
    world.publish("base", "1.0.0", &[]);
    world.publish("app", "1.0.0", &["base"]);
    let mut talk = world.talk();
    let (plan, _) = talk.plan(Want::Install(own("app")));
    // Published since.
    world.publish("app", "1.2.0", &["base"]);
    talk.session.ask(Ask::Go { plan });
    let (plan, card) = talk.card();
    assert!(card.changed);
    assert_eq!(told(&card.changes), ["base 1.0.0", "app 1.2.0"]);
    assert_eq!(talk.lists().installed, []);
    // Installed since, by another command.
    install(&mut world.ferro(), "base");
    talk.session.ask(Ask::Go { plan });
    let (plan, card) = talk.card();
    assert!(card.changed);
    assert_eq!(told(&card.changes), ["app 1.2.0"]);
    talk.session.ask(Ask::Go { plan });
    assert_eq!(told(&talk.end().done), ["app 1.2.0"]);

    // Asked to stop, it ends: what changed is not a question any more.
    world.publish("base", "1.1.0", &[]);
    let (plan, _) = talk.plan(Want::Upgrade(own("base")));
    world.publish("base", "1.2.0", &[]);
    talk.session.ask(Ask::Go { plan });
    talk.session.ask(Ask::Stop);
    let end = talk.end();
    assert!(end.stopped && end.done.is_empty(), "{end:?}");
}

/// Another FERRO that changes `world` until it is dropped, waiting for a download.
struct Other<'a> {
    world: &'a World,
    path: String,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl World {
    fn busy(&self) -> Other<'_> {
        self.publish("slow", "1.0.0", &[]);
        let path = "/slow-1.0.0.tar.gz".to_owned();
        self.server.hold(&path);
        let mut ferro = self.ferro();
        let thread = std::thread::spawn(move || install(&mut ferro, "slow"));
        let begun = Instant::now();
        while self.server.hits(&path) == 0 {
            assert!(begun.elapsed() < LONG);
            std::thread::sleep(Duration::from_millis(5));
        }
        Other {
            world: self,
            path,
            thread: Some(thread),
        }
    }
}

impl Drop for Other<'_> {
    fn drop(&mut self) {
        self.world.server.release(&self.path);
        self.thread.take().unwrap().join().unwrap();
    }
}

#[test]
fn it_waits_for_another_one_and_can_give_up() {
    let world = World::new();
    world.publish("app", "1.0.0", &[]);
    let waiting = |told: &Tell| matches!(told, Tell::Waiting).then_some(());
    let other = world.busy();
    let mut talk = world.talk();
    let (plan, _) = talk.plan(Want::Install(own("app")));
    talk.session.ask(Ask::Go { plan });
    talk.until(waiting);
    // The lists answer meanwhile.
    assert_eq!(talk.lists().installed, []);
    talk.session.ask(Ask::Stop);
    let end = talk.end();
    assert!(end.stopped && end.done.is_empty(), "{end:?}");
    assert_eq!(told(&end.left), ["app 1.0.0"]);

    let (plan, _) = talk.plan(Want::Install(own("app")));
    talk.session.ask(Ask::Go { plan });
    talk.until(waiting);
    drop(other);
    let end = talk.end();
    assert_eq!(told(&end.done), ["app 1.0.0"]);
    let waits = talk.heard.iter().filter(|t| waiting(t).is_some());
    assert_eq!(waits.count(), 2, "said once each time");
    assert_eq!(names(&talk.lists().installed), ["app", "slow"]);
}

/// Waits for longer than between two attempts, then has it stop: until then it only waits.
fn gives_up(talk: &mut Talk, want: Want) {
    let (plan, _) = talk.plan(want);
    talk.session.ask(Ask::Go { plan });
    talk.until(|told| matches!(told, Tell::Waiting).then_some(()));
    std::thread::sleep(Duration::from_millis(2500));
    // The journal is the one of the process: what the other tests warn of is heard here too.
    let journal = |told: &Tell| matches!(told, Tell::Again(_) | Tell::Warning(_));
    let said: Vec<Tell> = talk.told.try_iter().filter(|t| !journal(t)).collect();
    // An attempt may be going on at this very moment: it says that it waits, too.
    if said.last().is_some_and(|last| last != &Tell::Waiting) {
        talk.until(|told| matches!(told, Tell::Waiting).then_some(()));
    }
    talk.session.ask(Ask::Stop);
    let end = talk.end();
    assert!(end.stopped && end.done.is_empty(), "{end:?}");
}

#[test]
fn a_removal_that_waits_does_not_say_that_it_removes() {
    let world = World::new();
    world.publish("app", "1.0.0", &[]);
    install(&mut world.ferro(), "app");
    let other = world.busy();
    let mut talk = world.talk();
    let removal = Want::Remove(own("app"));
    gives_up(&mut talk, removal.clone());
    let removes = |told: &Tell| matches!(told, Tell::Step { .. });
    assert!(!talk.heard.iter().any(removes), "{:?}", talk.heard);
    drop(other);
    assert_eq!(names(&talk.lists().installed), ["app", "slow"]);
    assert_eq!(told(&talk.done(removal).done), ["no app 1.0.0"]);
    assert!(talk.heard.iter().any(removes));

    // Homebrew itself is at work on it.
    let Some(mut world) = World::homebrew() else {
        return;
    };
    world.bottle("jq", "1.7", &[]);
    let mut talk = world.talk();
    talk.done(Want::Install(theirs("jq")));
    let locks = world.prefix().join("var/homebrew/locks");
    let lock = std::fs::File::create(locks.join("jq.formula.lock")).unwrap();
    lock.lock().unwrap();
    gives_up(&mut talk, Want::Remove(theirs("jq")));
    drop(lock);
    assert_eq!(names(&talk.lists().installed), ["jq"]);
}

#[test]
fn it_stops_between_two_packages_and_says_which_are_there() {
    let world = World::new();
    world.publish("one", "1.0.0", &[]);
    world.publish("two", "1.0.0", &["one"]);
    let path = "/two-1.0.0.tar.gz";
    world.server.hold_after(path, 100);
    // One at a time: the first is in place when the second one is still coming.
    let config = "[homebrew]\nenabled = false\n[download]\nparallel = 1\n";
    std::fs::write(world.paths.config_file(), config).unwrap();
    let mut talk = world.talk();
    let (plan, _) = talk.plan(Want::Install(own("two")));
    talk.session.ask(Ask::Go { plan });
    talk.until(|told| match told {
        Tell::Bytes {
            package, received, ..
        } => (package == "two" && *received > 0).then_some(()),
        _ => None,
    });
    // What is installed is read while the rest comes.
    assert_eq!(names(&talk.lists().installed), ["one"]);
    talk.session.ask(Ask::Stop);
    let end = talk.end();
    assert!(end.stopped && end.troubles.is_empty(), "{end:?}");
    assert_eq!(
        (told(&end.done), told(&end.left)),
        (vec!["one 1.0.0".to_owned()], vec!["two 1.0.0".to_owned()])
    );
    world.server.release(path);
    let end = talk.done(Want::Install(own("two")));
    assert_eq!(told(&end.done), ["two 1.0.0"]);

    // Asked before it began, it does not begin.
    world.publish("three", "1.0.0", &[]);
    let (plan, _) = talk.plan(Want::Install(own("three")));
    talk.session.ask(Ask::Go { plan });
    talk.session.ask(Ask::Stop);
    let end = talk.end();
    assert!(end.stopped && end.done.is_empty(), "{end:?}");
}

#[test]
fn what_is_done_stops_whatever_was_asked_after_it() {
    // Otherwise it fails, once the server said nothing for that long.
    let world =
        World::with("[homebrew]\nenabled = false\n[download]\ntimeout_secs = 5\nretries = 0\n");
    world.publish("one", "1.0.0", &[]);
    world.publish("two", "1.0.0", &[]);
    let path = "/one-1.0.0.tar.gz";
    world.server.hold(path);
    let mut talk = world.talk();
    let (plan, _) = talk.plan(Want::Install(own("one")));
    talk.session.ask(Ask::Go { plan });
    talk.session.ask(Ask::Plan(Want::Install(own("two"))));
    talk.session.ask(Ask::Stop);
    let end = talk.end();
    assert!(end.stopped && end.done.is_empty(), "{end:?}");
    assert_eq!(told(&end.left), ["one 1.0.0"]);
    // The plan as well.
    let end = talk.end();
    assert!(end.stopped && end.left.is_empty(), "{end:?}");
    world.server.release(path);
}

#[test]
fn what_fails_says_why_and_what_is_there() {
    let world = World::new();
    world.publish("one", "1.0.0", &[]);
    world.publish("two", "1.0.0", &["one"]);
    world.server.serve("/two-1.0.0.tar.gz", "something else");
    let mut talk = world.talk();
    let end = talk.done(Want::Install(own("two")));
    assert_eq!(told(&end.done), ["one 1.0.0"]);
    assert_eq!(told(&end.left), ["two 1.0.0"]);
    let [trouble] = &end.troubles[..] else {
        panic!("{end:?}")
    };
    assert_eq!(trouble.reason, Reason::Failed);
    assert!(
        trouble.text.contains("integrity check failed"),
        "{trouble:?}"
    );
    talk.session.ask(Ask::Plan(Want::Install(own("neither"))));
    assert!(talk.trouble().text.contains("neither"));
}

#[test]
fn left_it_stops_what_it_does() {
    let world = World::new();
    world.publish("app", "1.0.0", &[]);
    let path = "/app-1.0.0.tar.gz";
    world.server.hold(path);
    let mut talk = world.talk();
    let (plan, _) = talk.plan(Want::Install(own("app")));
    talk.session.ask(Ask::Go { plan });
    talk.until(|told| matches!(told, Tell::Step { .. }).then_some(()));
    let Talk { session, told, .. } = talk;
    drop(session);
    // It ended before that, and the installation is free.
    assert!(
        told.try_iter()
            .any(|t| matches!(t, Tell::End(e) if e.stopped))
    );
    world.server.release(path);
    install(&mut world.ferro(), "app");
}

#[test]
fn the_packages_of_homebrew_are_beside_the_others() {
    let Some(mut world) = World::homebrew() else {
        return;
    };
    world.publish("mine", "1.0.0", &[]);
    world.bottle("base", "1.0", &[]);
    world.bottle("app", "1.0", &["base"]);
    world.bottle("old", "1.0", &[]);
    let mut talk = world.talk();
    let (plan, card) = talk.plan(Want::Install(theirs("app")));
    assert_eq!(told(&card.changes), ["base 1.0", "app 1.0"]);
    assert_eq!(card.prefix.as_deref(), world.prefix().to_str());
    assert_eq!(card.command, "ferro install app");
    talk.session.ask(Ask::Go { plan });
    let end = talk.end();
    assert_eq!(told(&end.done), ["base 1.0", "app 1.0"]);
    // Its commands are not on the PATH of this test.
    assert!(end.notes.iter().any(|n| n.contains("shellenv")), "{end:?}");
    world.bottle("kept", "1.0", &[]);
    talk.done(Want::Install(theirs("old")));
    talk.done(Want::Install(theirs("kept")));
    talk.done(Want::Install(own("mine")));

    world.bottle("app", "1.1", &["base"]);
    world.bottle("base", "1.1", &[]);
    world.bottle("kept", "1.1", &[]);
    world.bottle("old", "1.1", &[]);
    world.catalog.formulas.iter_mut().for_each(|formula| {
        let retired = Retired {
            date: "2020-01-01".to_owned(),
            because: "is unmaintained".to_owned(),
            replacement: None,
        };
        formula.disabled = (formula.name == "old").then_some(retired);
    });
    world.write();
    world.ferro().brew_pin("kept", true).unwrap();
    let lists = talk.lists();
    let prefix = world.prefix().display().to_string();
    assert_eq!(lists.homebrew, Homebrew::Followed { prefix });
    assert_eq!(
        names(&lists.installed),
        ["mine", "app", "base", "kept", "old"]
    );
    let what = |name| -> Vec<What> {
        let row = row(&lists.installed, name);
        row.notes.iter().map(|note| note.what).collect()
    };
    assert_eq!(what("kept"), [What::Pinned]);
    assert_eq!(what("old"), [What::Leaving]);
    let app = row(&lists.installed, "app");
    assert_eq!(app.newer.as_deref(), Some("1.1"));
    assert_eq!(app.about, "The app of Homebrew");
    assert_eq!(row(&lists.installed, "base").needed_by, 1);

    let (_, card) = talk.plan(Want::UpgradeAll);
    assert_eq!(told(&card.changes), ["base 1.0 → 1.1", "app 1.0 → 1.1"]);
    let said = card.warnings.join("\n");
    assert!(
        said.contains("kept is pinned at 1.0") && said.contains("old stays as it is"),
        "{said}"
    );
    talk.session.ask(Ask::Plan(Want::Remove(theirs("base"))));
    assert!(talk.trouble().text.contains("needed by app"));
    let end = talk.done(Want::Remove(theirs("app")));
    assert_eq!(told(&end.done), ["no app 1.0"]);
}

/// A plan is not made of what an interruption left, which would seem not to be installed.
#[test]
fn what_was_interrupted_is_put_right_before_a_plan() {
    // It warns, which another test of this program would hear.
    elsewhere("an_interruption", &[]);
}

#[test]
#[ignore = "run by what_was_interrupted_is_put_right_before_a_plan"]
fn an_interruption() {
    let Some(mut world) = World::homebrew() else {
        return;
    };
    world.bottle("app", "1.0", &[]);
    let mut talk = world.talk();
    talk.done(Want::Install(theirs("app")));
    world.bottle("app", "1.1", &[]);
    let prefix = ferro_core::homebrew::Prefix::new(&world.prefix());
    let directory = prefix.staging().join("app-1-0");
    let mut journal = ferro_core::homebrew::fs::Journal::open(&directory, "app").unwrap();
    journal.remove(&prefix.keg("app", "1.0").path).unwrap();
    drop(journal);
    let (_, card) = talk.plan(Want::Upgrade(theirs("app")));
    assert_eq!(told(&card.changes), ["app 1.0 → 1.1"]);
}

/// The catalog and the command line have several names for one of them; what is told has the
/// one that is there.
#[test]
fn a_removal_is_told_under_the_name_of_what_is_there() {
    let Some(mut world) = World::homebrew() else {
        return;
    };
    world.bottle("jq", "1.7", &[]);
    let mut talk = world.talk();
    talk.done(Want::Install(theirs("jq")));
    for want in [Want::Install, Want::Upgrade, Want::Remove] {
        let (_, card) = talk.plan(want(theirs("homebrew/core/jq")));
        let (_, bare) = talk.plan(want(theirs("jq")));
        assert_eq!(card.command, bare.command);
    }

    // Stopped before it began, it is not said to be gone.
    let other = world.busy();
    let (plan, _) = talk.plan(Want::Remove(theirs("homebrew/core/jq")));
    talk.session.ask(Ask::Go { plan });
    talk.until(|told| matches!(told, Tell::Waiting).then_some(()));
    talk.session.ask(Ask::Stop);
    let end = talk.end();
    assert!(end.stopped && end.done.is_empty(), "{end:?}");
    assert_eq!(told(&end.left), ["no jq 1.7"]);
    drop(other);
    let end = talk.done(Want::Remove(theirs("homebrew/core/jq")));
    assert_eq!(told(&end.done), ["no jq 1.7"]);
    assert_eq!(names(&talk.lists().installed), ["slow"]);
}

#[test]
fn what_another_tap_has_is_not_taken_for_its_namesake() {
    let Some(mut world) = World::homebrew() else {
        return;
    };
    world.bottle("deep", "1.0", &[]);
    world.bottle("app", "2.0", &["deep"]);
    world.bottle("built", "2.0", &[]);
    world.cask("viewer", "3.0", json!({ "font": ["Test.ttf"] }));
    let source = |tap: &str, spec: &str| json!({ "tap": tap, "spec": spec, "version": "1.0" });
    for (name, source) in [
        ("app", source("acme/tools", "stable")),
        ("built", source("homebrew/core", "head")),
    ] {
        let keg = world.prefix().join("Cellar").join(name).join("1.0");
        std::fs::create_dir_all(keg.join("bin")).unwrap();
        let receipt = json!({ "installed_on_request": true, "source": source });
        std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
    }
    let room = world.prefix().join("Caskroom/viewer/.metadata");
    let casks = room.join("1.0/20260101000000.000/Casks");
    std::fs::create_dir_all(&casks).unwrap();
    std::fs::create_dir_all(world.prefix().join("Caskroom/viewer/1.0")).unwrap();
    std::fs::write(casks.join("viewer.json"), "{}").unwrap();
    let receipt = json!({ "source": source("acme/tools", "stable") });
    std::fs::write(room.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();

    let git = world.prefix().join("Library/Taps/acme/homebrew-tools/.git");
    std::fs::create_dir_all(&git).unwrap();
    let remote = "[remote \"origin\"]\n\turl = https://github.com/acme/homebrew-tools\n";
    std::fs::write(git.join("config"), remote).unwrap();
    let file = "/taps/acme/homebrew-tools/HEAD/Formula/app.rb";
    let archive = ferro_testkit::tool_archive("app", "2.2.2");
    let digest = ferro_testkit::sha256(&archive);
    let url = world.server.serve("/files/app-2.2.2.tar.gz", archive);
    let text = format!(
        "class App < Formula\n  version \"2.2.2\"\n  url \"{url}\"\n  sha256 \"{digest}\"\n  \
         def install\n    bin.install \"bin/app\"\n  end\nend\n"
    );
    world.server.serve(file, text);

    let mut talk = world.talk();
    let lists = talk.lists();
    let why = "not compared with a newer version: acme/tools has no public file for it: it is \
               private, or no longer has it";
    let app = row(&lists.installed, "app");
    assert_eq!(app.newer.as_deref(), Some("2.2.2"));
    assert!(app.notes.is_empty(), "{:?}", app.notes);
    let viewer = row(&lists.installed, "viewer");
    assert_eq!((viewer.about.as_str(), &viewer.newer), ("", &None));
    let notes = viewer.notes.iter().map(|n| (n.what, n.text.as_str()));
    assert_eq!(notes.collect::<Vec<_>>(), [(What::Unfollowed, why)]);
    // The same package, compiled here.
    let built = row(&lists.installed, "built");
    assert_eq!(built.about, "The built of Homebrew");
    assert_eq!(built.notes[0].what, What::Unfollowed);

    // The one that a search finds is not the one that is there.
    for (number, name) in [(1, "app"), (2, "viewer")] {
        let found = talk.search(number, name);
        let row = row(&found.rows, name);
        assert!(!row.installed, "{row:?}");
        assert!(
            row.notes[0]
                .text
                .contains("is not this one: it comes from acme/tools")
        );
    }
    let found = talk.search(3, "built");
    assert!(row(&found.rows, "built").installed);

    let (_, card) = talk.plan(Want::UpgradeAll);
    let changes: Vec<_> = card.changes.iter().map(|change| &*change.id.name).collect();
    assert_eq!(changes, ["app"], "{card:?}");
    let said = card.warnings.join("\n");
    assert!(said.contains("not compared: built"), "{said}");
    assert!(
        said.contains("acme/tools/viewer (acme/tools has no"),
        "{said}"
    );
    // The lists had asked for its version, then the plan for all of it.
    assert_eq!(world.server.hits(file), 2);
    let (_, card) = talk.plan(Want::Install(theirs("app")));
    assert!(card.changes.is_empty(), "{card:?}");
    // `homebrew/cask/viewer` would be the other one.
    let (_, card) = talk.plan(Want::Remove(id(
        "viewer",
        Source::Homebrew,
        Kind::Application,
    )));
    assert_eq!(told(&card.changes), ["no viewer 1.0"]);
    assert_eq!(card.command, "ferro uninstall acme/tools/viewer");
}

#[test]
fn a_search_finds_both_and_only_the_last_one_counts() {
    let Some(mut world) = World::homebrew() else {
        return;
    };
    world.publish("json", "1.0.0", &[]);
    world.bottle("json-tool", "2.0", &[]);
    for i in 0..120 {
        world.catalog.formulas.push(BrewFormula {
            name: format!("many{i}"),
            description: String::new(),
            ..world.catalog.formulas[0].clone()
        });
    }
    world.cask("json-viewer", "3.0", json!({ "font": ["Test.ttf"] }));
    let mut talk = world.talk();
    let found = talk.search(1, "json");
    let theirs: Vec<&str> = names(&found.rows)
        .into_iter()
        .filter(|name| name.starts_with("json"))
        .collect();
    assert_eq!(theirs, ["json", "json-tool", "json-viewer"]);
    assert!(!found.more && found.notes.is_empty(), "{found:?}");
    assert_eq!(row(&found.rows, "json").registry.as_deref(), Some("test"));
    // Two registries have one: each says which it is.
    let registries = world.paths.registries();
    publish_tool(&world.server, &registries, "other", "json", "9.0.0", &[]);
    let found = talk.search(100, "json");
    let (one, other) = (
        row(&found.rows, "test/json"),
        row(&found.rows, "other/json"),
    );
    assert_eq!(
        (one.version.as_str(), other.version.as_str()),
        ("1.0.0", "9.0.0")
    );
    let (_, card) = talk.plan(Want::Install(other.id.clone()));
    assert_eq!(told(&card.changes), ["json 9.0.0"]);
    assert_eq!(card.command, "ferro install other/json");
    std::fs::remove_dir_all(registries.join("other")).unwrap();
    // The one of this name first, wherever it is from.
    assert_eq!(names(&talk.search(2, "json-tool").rows)[0], "json-tool");
    assert!(talk.search(3, "many").more);
    // Without any text, those of FERRO: Homebrew has thousands.
    let all = talk.search(4, "");
    assert!(all.rows.iter().all(|row| row.id.source == Source::Ferro));
    assert!(names(&all.rows).contains(&"json"));
    // Typed quickly: those in between are not looked for.
    for number in 5..50 {
        let text = "many".to_owned();
        talk.session.ask(Ask::Search { number, text });
    }
    talk.search(50, "json");
    let found = talk.heard.iter().filter(|t| matches!(t, Tell::Found(_)));
    assert!(found.count() < 40);
}

/// A session has nothing to accept it with: it says how to have it.
#[test]
fn what_was_last_compiled_for_intel_macs_is_told_and_not_installed_from_here() {
    let Some(mut world) = World::homebrew() else {
        return;
    };
    world.bottle("wget", "1.7", &[]);
    let mut last = world.catalog.clone();
    last.generated_at = 1_787_864_664;
    last.formulas[0].last = Some("2026-08-27".to_owned());
    let wget = &mut world.catalog.formulas[0];
    wget.bottle = None;
    wget.version = "1.8".to_owned();
    world.write();
    let (_, tag) = world.index();
    let store = Store::new(&world.paths.root.join("homebrew"), &tag);
    Index::write(&store.last_file(), &last, &tag).unwrap();

    let mut talk = world.talk();
    let found = talk.search(1, "wget");
    let notes = |row: &Row| -> Vec<String> { row.notes.iter().map(|n| n.text.clone()).collect() };
    let wget = row(&found.rows, "wget");
    let how = "the last one compiled for Intel Macs (2026-08-27): `ferro brew install \
               --last-intel wget` installs it";
    assert_eq!(
        (wget.version.as_str(), notes(wget)),
        ("1.7", vec![how.to_owned()])
    );
    talk.session.ask(Ask::Plan(Want::Install(theirs("wget"))));
    let refused = talk.trouble().text;
    assert!(refused.contains("--last-intel wget"), "{refused}");
    drop(talk);

    let mut ferro = world.ferro();
    let plan = ferro.brew_plan_last(&["wget".to_owned()], Mode::Install);
    ferro
        .brew_install(&plan.unwrap(), false, &mut Silent)
        .unwrap();
    let lists = world.talk().lists();
    let wget = row(&lists.installed, "wget");
    let what = "the last one Homebrew compiled for Intel Macs (2026-08-27): it gets no \
                corrections any more";
    // There is a newer version, and none to go to.
    assert_eq!((&wget.newer, notes(wget)), (&None, vec![what.to_owned()]));
    // Which is what `ferro ui` says instead of "up to date".
    assert_eq!(wget.notes[0].what, What::Unfollowed);
}

#[test]
fn what_is_here_does_not_wait_for_the_catalog_of_homebrew() {
    let Some(mut world) = World::homebrew() else {
        return;
    };
    world.publish("mine", "1.0.0", &[]);
    world.publish("zebra", "1.0.0", &[]);
    world.bottle("jq", "1.7", &[]);
    let mut talk = world.talk();
    talk.done(Want::Install(theirs("jq")));
    talk.done(Want::Install(own("mine")));
    world.bottle("jq", "1.8", &[]);
    let path = world.two_days_later();

    // All of it, with the versions of the last catalog.
    let lists = talk.first_lists();
    assert!(!lists.complete && lists.unknown.is_none());
    assert_eq!(names(&lists.installed), ["mine", "jq"]);
    assert_eq!(row(&lists.installed, "jq").newer.as_deref(), Some("1.8"));
    let found = talk.search(1, "zebra");
    assert!(found.partial && found.notes.is_empty(), "{found:?}");
    assert_eq!(names(&found.rows), ["zebra"]);
    let jq = |found: &Found| found.rows.iter().any(|row| row.id == theirs("jq"));
    assert!(jq(&talk.search(2, "jq")));
    // What is changed meanwhile is seen at once.
    talk.done(Want::Remove(own("mine")));
    assert_eq!(names(&talk.first_lists().installed), ["jq"]);
    let begun = Instant::now();
    while world.server.hits(&path) == 0 {
        assert!(begun.elapsed() < LONG);
        std::thread::sleep(Duration::from_millis(5));
    }
    // A plan waits for it, until it is asked to stop.
    talk.session.ask(Ask::Plan(Want::UpgradeAll));
    talk.session.ask(Ask::Stop);
    assert!(talk.end().stopped);

    // Once it is there, the lists and the last search are told again, and the plan is made
    // with what the others brought.
    talk.session.ask(Ask::Plan(Want::UpgradeAll));
    world.server.release(&path);
    let (mut lists, mut found, mut plan) = (None, None, None);
    talk.until(|told| {
        match told {
            Tell::Lists(told) if told.complete => lists = Some(told.clone()),
            Tell::Found(told) if !told.partial => found = Some(told.clone()),
            Tell::Plan { card, .. } => plan = Some(card.clone()),
            _ => {}
        }
        (lists.is_some() && found.is_some() && plan.is_some()).then_some(())
    });
    assert_eq!(names(&lists.unwrap().installed), ["jq"]);
    let found = found.unwrap();
    assert!(found.number == 2 && jq(&found), "{found:?}");
    let plan = plan.unwrap();
    assert_eq!(told(&plan.changes), ["jq 1.7 → 1.8"]);
    assert_eq!(
        (&plan.elsewhere[..], world.server.hits(&path)),
        (&[][..], 1)
    );
}

#[test]
fn a_catalog_that_cannot_be_had_is_said_and_not_asked_for_each_time() {
    let Some(mut world) = World::homebrew() else {
        return;
    };
    world.publish("mine", "1.0.0", &[]);
    world.bottle("jq", "1.7", &[]);
    let mut talk = world.talk();
    talk.done(Want::Install(theirs("jq")));
    let path = world.two_days_later();
    world.server.release(&path);
    world.server.refuse(&path, 403);
    std::fs::remove_file(world.index().0).unwrap();

    let lists = talk.lists();
    let why = lists.unknown.as_deref().unwrap();
    assert!(
        why.contains("cannot be used") && why.contains("403"),
        "{why}"
    );
    assert_eq!(names(&lists.installed), ["jq"]);
    let found = talk.search(1, "mine");
    assert_eq!(names(&found.rows), ["mine"]);
    assert!(
        !found.partial && found.notes[0].contains("403"),
        "{found:?}"
    );
    talk.search(2, "jq");
    talk.session.ask(Ask::Plan(Want::Install(theirs("jq"))));
    assert!(talk.trouble().text.contains("403"));
    let (_, card) = talk.plan(Want::UpgradeAll);
    let left = &card.elsewhere[0].text;
    assert!(left.starts_with("the packages of Homebrew: "), "{left}");
    assert_eq!(world.server.hits(&path), 1);

    talk.session.ask(Ask::Retry);
    assert!(talk.lists().unknown.is_some());
    assert_eq!(world.server.hits(&path), 2);
    // What brings it for a search tells the lists too.
    world.server.hold(&path);
    talk.session.ask(Ask::Retry);
    assert!(talk.search(3, "jq").partial);
    world.write();
    world.server.release(&path);
    talk.until(|told| match told {
        Tell::Lists(lists) if lists.unknown.is_none() => Some(()),
        _ => None,
    });
}

#[test]
fn a_catalog_that_stays_old_says_nothing_of_the_versions_of_now() {
    let Some(mut world) = World::homebrew() else {
        return;
    };
    world.bottle("jq", "1.7", &[]);
    world.bottle("tool", "1.0", &[]);
    let mut talk = world.talk();
    talk.done(Want::Install(theirs("jq")));
    talk.done(Want::Install(theirs("tool")));
    world.bottle("jq", "1.8", &[]);
    let path = world.two_days_later();
    world.server.release(&path);
    world.server.refuse(&path, 403);

    let old = |why: &String| why.contains("2 days old") && why.contains("403");
    let lists = talk.lists();
    assert!(lists.unknown.as_ref().is_some_and(old), "{lists:?}");
    // What it does show is told all the same.
    assert_eq!(row(&lists.installed, "jq").newer.as_deref(), Some("1.8"));
    let (_, card) = talk.plan(Want::UpgradeAll);
    assert_eq!(told(&card.changes), ["jq 1.7 → 1.8"]);
    assert!(card.warnings.iter().any(old), "{card:?}");
    assert_eq!(world.server.hits(&path), 1);

    // A search that brings it tells the lists too.
    world.server.hold(&path);
    talk.session.ask(Ask::Retry);
    assert!(talk.search(1, "jq").partial);
    world.write();
    world.server.release(&path);
    talk.until(|told| match told {
        Tell::Lists(lists) if lists.unknown.is_none() => Some(()),
        _ => None,
    });
}

/// Runs the test `name` of this program with these variables, which cannot be changed in it:
/// other tests run at the same time.
fn elsewhere(name: &str, variables: &[(&str, &Path)]) {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", name, "--ignored", "--nocapture"]);
    let output = command.envs(variables.iter().copied()).output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && said.contains("1 passed"),
        "{said}"
    );
}

#[test]
fn a_homebrew_that_is_there_is_asked_about_first() {
    let dir = TempDir::new("session-there");
    let prefix = dir.path().join("homebrew");
    elsewhere(
        "homebrew_is_there",
        &[("HOMEBREW_PREFIX", &prefix), ("HOME", dir.path())],
    );
}

#[test]
#[ignore = "run by a_homebrew_that_is_there_is_asked_about_first"]
fn homebrew_is_there() {
    let prefix = PathBuf::from(std::env::var_os("HOMEBREW_PREFIX").unwrap());
    if cfg!(target_os = "linux") && missing_runtime().any() {
        return;
    }
    let mut world = World::with("");
    // Homebrew as it was installed, with a package of its own.
    world.settings(&format!("prefix = \"{}\"\n", prefix.display()));
    for directory in ["Cellar", "Library/Homebrew", "bin"] {
        std::fs::create_dir_all(prefix.join(directory)).unwrap();
    }
    world.bottle("before", "1.0", &[]);
    world.bottle("jq", "1.8", &[]);
    world.talk().done(Want::Install(theirs("before")));
    world.settings("");
    let place = prefix.display().to_string();
    let mut talk = world.talk();
    let there = Homebrew::There {
        prefix: place.clone(),
    };
    let lists = talk.lists();
    assert_eq!((&lists.homebrew, &lists.installed[..]), (&there, &[][..]));
    assert!(row(&talk.search(1, "before").rows, "before").installed);
    talk.session.ask(Ask::Plan(Want::Install(theirs("jq"))));
    let asked = talk.until(|told| match told {
        Tell::Homebrew { prefix } => Some(prefix.clone()),
        Tell::Plan { .. } | Tell::Trouble(_) => panic!("{told:?}"),
        _ => None,
    });
    assert_eq!(asked, place);
    // Not now: nothing of it is followed, and nothing was installed.
    assert_eq!(talk.lists(), lists);
    assert!(!world.ferro().brew_adopted().unwrap());

    // Nor when what was asked for is stopped before its turn.
    world.publish("mine", "1.0.0", &[]);
    world.server.hold("/mine-1.0.0.tar.gz");
    let (plan, _) = talk.plan(Want::Install(own("mine")));
    talk.session.ask(Ask::Go { plan });
    talk.session.ask(Ask::Follow);
    talk.session.ask(Ask::Stop);
    assert_eq!(told(&talk.end().left), ["mine 1.0.0"]);
    assert!(talk.end().stopped);
    assert!(!world.ferro().brew_adopted().unwrap());
    world.server.release("/mine-1.0.0.tar.gz");

    talk.session.ask(Ask::Follow);
    talk.until(|told| matches!(told, Tell::Followed).then_some(()));
    let lists = talk.lists();
    assert_eq!(lists.homebrew, Homebrew::Followed { prefix: place });
    assert_eq!(names(&lists.installed), ["before"]);
    let end = talk.done(Want::Install(theirs("jq")));
    assert_eq!(told(&end.done), ["jq 1.8"]);
    // It was put aside since: asked again, whatever was shown.
    world.bottle("other", "1.0", &[]);
    let (plan, _) = talk.plan(Want::Install(theirs("other")));
    world.settings("");
    talk.session.ask(Ask::Go { plan });
    talk.until(|told| match told {
        Tell::Homebrew { .. } => Some(()),
        Tell::End(_) => panic!("{told:?}"),
        _ => None,
    });
    assert!(!prefix.join("Cellar/other").exists());
    // Nor does an update of one that is still on the screen make FERRO follow them all.
    world.bottle("jq", "1.9", &[]);
    talk.session.ask(Ask::Plan(Want::Upgrade(theirs("jq"))));
    talk.until(|told| match told {
        Tell::Homebrew { .. } => Some(()),
        Tell::Plan { .. } => panic!("{told:?}"),
        _ => None,
    });
    assert!(!world.ferro().brew_adopted().unwrap());
}

#[test]
fn applications_are_installed_when_nobody_has_to_agree() {
    let dir = TempDir::new("session-applications");
    elsewhere("applications", &[("HOME", dir.path())]);
}

#[test]
#[ignore = "run by applications_are_installed_when_nobody_has_to_agree"]
fn applications() {
    let Some(mut world) = World::homebrew() else {
        return;
    };
    world.cask("font-test", "1.0", json!({ "font": ["Test.ttf"] }));
    let archive = zip(&[Entry::file("Test.ttf", "a font")]);
    let digest = sha256(&archive);
    let url = world.server.serve("/font.zip", archive);
    let font = world.catalog.casks.last_mut().unwrap();
    (font.urls, font.sha256) = (vec![url], Some(digest));
    let step = |step: serde_json::Value| json!({ "postflight_steps": [{ "steps": [step] }] });
    let by_root = || step(json!({ "type": "terminate_process", "name": "x", "sudo": true }));
    world.cask("rooted", "1.0", by_root());
    let script = json!({ "installer": [{ "script": { "executable": "setup" } }] });
    world.cask("made", "1.0", script);
    let run = json!({ "type": "run", "command": { "base": "staged_path", "path": "setup" } });
    world.cask("finished", "1.0", step(run));
    let mut talk = world.talk();
    let (plan, card) = talk.plan(Want::Install(application("font-test")));
    assert_eq!(told(&card.changes), ["font-test 1.0"]);
    assert_eq!(card.command, "ferro install homebrew/cask/font-test");
    talk.session.ask(Ask::Go { plan });
    let end = talk.end();
    assert_eq!(told(&end.done), ["font-test 1.0"], "{end:?}");
    for (name, reason) in [
        ("rooted", Reason::Administrator),
        ("made", Reason::Maker),
        ("finished", Reason::Maker),
    ] {
        talk.session
            .ask(Ask::Plan(Want::Install(application(name))));
        let trouble = talk.trouble();
        assert_eq!(trouble.reason, reason, "{trouble:?}");
        assert_eq!(
            trouble.commands,
            [format!("ferro install homebrew/cask/{name}")]
        );
    }
    // Its next version asks for the administrator: said on its row, and left out.
    world.cask("font-test", "2.0", by_root());
    let lists = talk.lists();
    let font = row(&lists.installed, "font-test");
    assert_eq!(font.newer.as_deref(), Some("2.0"));
    assert_eq!(font.notes[0].what, What::Elsewhere);
    assert!(font.notes[0].text.contains("needs the administrator"));
    let (_, card) = talk.plan(Want::UpgradeAll);
    assert!(card.changes.is_empty(), "{card:?}");
    assert_eq!(
        card.elsewhere[0].commands,
        ["ferro upgrade homebrew/cask/font-test"]
    );
    let end = talk.done(Want::Remove(application("font-test")));
    assert_eq!(told(&end.done), ["no font-test 1.0"]);

    // One that only a program of its own removes is not shown as if it could be.
    for (name, sudo, reason) in [
        ("font-root", true, Reason::Administrator),
        ("font-own", false, Reason::Maker),
    ] {
        world.cask(name, "1.0", json!({ "font": [format!("{name}.ttf")] }));
        let archive = zip(&[
            Entry::file(&format!("{name}.ttf"), "a font"),
            Entry::bin("remove.sh", "#!/bin/sh\nexit 9\n"),
        ]);
        let digest = sha256(&archive);
        let url = world.server.serve(&format!("/{name}.zip"), archive);
        let font = world.catalog.casks.last_mut().unwrap();
        (font.urls, font.sha256) = (vec![url], Some(digest));
        let script = json!({ "executable": "remove.sh", "sudo": sudo });
        let uninstall = json!({ "uninstall": [{ "script": script }] });
        font.artifacts.push(uninstall);
        world.write();
        let end = talk.done(Want::Install(application(name)));
        assert_eq!(told(&end.done), [format!("{name} 1.0")], "{end:?}");
        talk.session.ask(Ask::Plan(Want::Remove(application(name))));
        let trouble = talk.trouble();
        assert_eq!(trouble.reason, reason, "{trouble:?}");
        let command = format!("ferro uninstall homebrew/cask/{name}");
        assert_eq!(trouble.commands, [command]);
        assert!(names(&talk.lists().installed).contains(&name));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_service_is_started_then_stopped() {
    let dir = TempDir::new("session-services");
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    // The manager of the services: one runs once it was started, until it is disabled.
    let (on, system) = (dir.path().join("on"), bin.join("systemctl"));
    let on = on.display();
    let script = format!(
        "#!/bin/sh\ncase \"$2\" in\n  is-system-running) echo running ;;\n  restart | start) : \
         > {on} ;;\n  disable) /bin/rm -f {on} ;;\n  is-active) if [ -e {on} ]; then echo \
         active; else echo inactive; exit 3; fi ;;\n  show) if [ -e {on} ]; then echo \
         ActiveState=active; echo MainPID=42; else echo ActiveState=inactive; fi ;;\nesac\n"
    );
    std::fs::write(&system, script).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&system, mode).unwrap();
    elsewhere("services", &[("HOME", dir.path()), ("PATH", &bin)]);
    elsewhere(
        "a_service_of_homebrew",
        &[("HOME", dir.path()), ("PATH", &bin)],
    );
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "run by a_service_is_started_then_stopped"]
fn a_service_of_homebrew() {
    let Some(mut world) = World::homebrew() else {
        return;
    };
    world.bottle("redis", "8.0", &[]);
    let run = json!({ "service_run_args": ["$HOMEBREW_PREFIX/opt/redis/bin/redis"] });
    world.catalog.formulas[0].service = Some(run);
    world.write();
    let mut talk = world.talk();
    talk.done(Want::Install(theirs("redis")));
    let (_, card) = talk.plan(Want::Remove(theirs("redis")));
    assert_eq!(card.warnings, [""; 0]);
    let end = talk.done(Want::Start(theirs("redis")));
    assert!(end.troubles.is_empty() && end.done.len() == 1, "{end:?}");
    assert!(talk.lists().services[0].running);
    let (_, card) = talk.plan(Want::Remove(theirs("redis")));
    assert_eq!(card.warnings, ["its service is stopped"]);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "run by a_service_is_started_then_stopped"]
fn services() {
    let world = World::new();
    let registries = world.paths.registries();
    let formula = publish_tool(&world.server, &registries, "test", "daemon", "1.0.0", &[]);
    let mut text = std::fs::read_to_string(&formula).unwrap();
    text.push_str("\n[service]\ncommand = [\"daemon\"]\n");
    std::fs::write(&formula, text).unwrap();
    install(&mut world.ferro(), "daemon");
    let mut talk = world.talk();
    let state = |talk: &mut Talk| {
        let service = talk.lists().services.remove(0);
        assert_eq!(service.id, own("daemon"));
        (service.running, service.state)
    };
    assert_eq!(state(&mut talk), (false, "stopped".to_owned()));
    let (_, card) = talk.plan(Want::Start(own("daemon")));
    assert_eq!(card.changes[0].how, How::Start);
    assert_eq!(card.command, "ferro services start daemon");
    let end = talk.done(Want::Start(own("daemon")));
    assert!(end.troubles.is_empty() && end.done.len() == 1, "{end:?}");
    assert_eq!(state(&mut talk), (true, "running".to_owned()));
    // It is said that a removal stops it.
    let (_, card) = talk.plan(Want::Remove(own("daemon")));
    assert_eq!(card.warnings, ["its service is stopped"]);
    let end = talk.done(Want::Stop(own("daemon")));
    assert!(end.troubles.is_empty(), "{end:?}");
    assert_eq!(state(&mut talk), (false, "stopped".to_owned()));
}

#[test]
fn what_the_engine_warns_of_is_told() {
    let world = World::new();
    let formulas = world.paths.registries().join("broken/formulas/bad");
    std::fs::create_dir_all(&formulas).unwrap();
    std::fs::write(formulas.join("bad-1.0.0.toml"), "schema = ").unwrap();
    ferro_logging::init(
        None,
        ferro_logging::Verbosity::Normal,
        || -> std::io::Sink { panic!("nothing is written to the terminal") },
    );
    // What it only writes to its log is told as well.
    let config = "[homebrew]\nenabled = false\n[download]\ntimeout_secs = 1\nretries = 1\n";
    std::fs::write(world.paths.config_file(), config).unwrap();
    world.publish("app", "1.0.0", &[]);
    world.server.hold_after("/app-1.0.0.tar.gz", 100);
    let mut talk = world.talk();
    talk.lists();
    let warned = |told: &Tell| matches!(told, Tell::Warning(text) if text.contains("bad-1.0.0"));
    assert!(talk.heard.iter().any(warned), "{:#?}", talk.heard);
    let (plan, _) = talk.plan(Want::Install(own("app")));
    talk.session.ask(Ask::Go { plan });
    // That it is tried again is only true for now.
    talk.until(|told| match told {
        Tell::Again(text) => text.contains("download failed").then_some(()),
        Tell::Warning(text) => panic!("{text}"),
        _ => None,
    });
    world.server.release("/app-1.0.0.tar.gz");
    assert_eq!(told(&talk.end().done), ["app 1.0.0"]);
}

/// Whoever is refused knows by which policy and whom to ask, and one that is not up to date
/// is told of with the lists.
#[test]
fn the_policy_of_the_machine_is_told() {
    let world = World::new();
    world.publish("app", "1.0.0", &[]);
    world.publish("other", "1.0.0", &[]);
    let machine = world.paths.machine_policy.clone().unwrap();
    let rules = "contact = \"it@acme.example\"\n[packages]\ndeny = [\"app\"]\n";
    let expected = format!(
        "app is denied by the policy {} (`app`). Ask it@acme.example",
        machine.display()
    );
    let mut talk = world.talk();
    // Put there once the plan was shown: what was agreed to is not done.
    let (plan, _) = talk.plan(Want::Install(own("app")));
    std::fs::write(&machine, rules).unwrap();
    talk.session.ask(Ask::Go { plan });
    let trouble = talk.trouble();
    assert!(trouble.text.contains(&expected), "{trouble:?}");
    talk.session.ask(Ask::Plan(Want::Install(own("app"))));
    let trouble = talk.trouble();
    assert!(trouble.text.contains(&expected), "{trouble:?}");
    let told_of = |talk: &Talk| {
        let kept = |told: &Tell| {
            let holds = "The last one that could be read holds in its place";
            matches!(told, Tell::Warning(text) if text.contains(holds))
        };
        talk.heard.iter().any(kept)
    };
    talk.lists();
    assert!(!told_of(&talk));
    std::fs::write(&machine, "[future]\n").unwrap();
    talk.lists();
    assert!(told_of(&talk), "{:#?}", talk.heard);
    assert_eq!(
        told(&talk.done(Want::Install(own("other"))).done),
        ["other 1.0.0"]
    );
}

/// The one that is followed is told of as well, when nobody renews it.
#[test]
fn the_policy_that_is_followed_is_told() {
    let world = World::new();
    world.publish("app", "1.0.0", &[]);
    let followed = world.paths.followed_policy().unwrap();
    std::fs::create_dir_all(followed.parent().unwrap()).unwrap();
    let key = world.paths.base.join("key");
    let kept = serde_json::json!({
        "schema": 1, "name": "company", "source": "https://acme.example/registry.git",
        "keys": ferro_core::generate_key(&key).unwrap().to_string(), "version": 12,
        "signed_at": "2026-01-01", "expires": "2026-01-31", "looked_at": 1,
        "policy": "contact = \"it@acme.example\"\n[packages]\ndeny = [\"app\"]\n",
    });
    std::fs::write(&followed, kept.to_string()).unwrap();
    let mut talk = world.talk();
    talk.lists();
    let expired = |told: &Tell| {
        let said = "the policy of company is that of a registry that expired on 2026-01-31";
        matches!(told, Tell::Warning(text) if text.contains(said))
    };
    assert!(talk.heard.iter().any(expired), "{:#?}", talk.heard);
    talk.session.ask(Ask::Plan(Want::Install(own("app"))));
    let trouble = talk.trouble();
    let expected = "app is denied by the policy of company (`app`). Ask it@acme.example";
    assert!(trouble.text.contains(expected), "{trouble:?}");
}
