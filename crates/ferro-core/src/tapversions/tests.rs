use std::time::{Instant, SystemTime};

use ferro_config::Paths;
use ferro_testkit::{TempDir, TestServer};
use serde_json::{Value, json};

use super::*;

struct World {
    dir: TempDir,
    server: TestServer,
}

const ALL: Look<'static> = Look {
    wanted: &|_, _| true,
    greedy: Greedy {
        latest: false,
        auto_updates: false,
    },
    ask: true,
};

impl World {
    fn new() -> World {
        let world = World {
            dir: TempDir::new("tap-versions"),
            server: TestServer::start(),
        };
        std::fs::create_dir_all(world.prefix().join("Library/Homebrew")).unwrap();
        world.tapped(
            "acme/homebrew-tools",
            "https://github.com/acme/homebrew-tools",
        );
        world
    }

    /// The copy of a tap that Homebrew has, and where it took it from.
    fn tapped(&self, directory: &str, address: &str) {
        let git = self.prefix().join("Library/Taps").join(directory);
        let git = git.join(".git");
        std::fs::create_dir_all(&git).unwrap();
        let remote = format!("[remote \"origin\"]\n\turl = {address}\n");
        std::fs::write(git.join("config"), remote).unwrap();
    }

    fn prefix(&self) -> PathBuf {
        self.dir.path().join("prefix")
    }

    fn ferro(&self) -> Ferro {
        let mut ferro = Ferro::open(Paths::at(self.dir.path().join("ferro"))).unwrap();
        for (key, value) in [
            ("homebrew.prefix", self.prefix().to_str().unwrap()),
            ("homebrew.taps", &self.server.url("/raw")),
            ("download.timeout_secs", "2"),
        ] {
            ferro.set_config(key, value).unwrap();
        }
        ferro
    }

    fn keg(&self, name: &str, version: &str, source: Value) {
        let keg = self.prefix().join("Cellar").join(name).join(version);
        std::fs::create_dir_all(&keg).unwrap();
        let receipt = json!({ "installed_on_request": true, "source": source });
        std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
    }

    /// A package of `acme/tools`.
    fn package(&self, name: &str, version: &str) {
        self.keg(
            name,
            version,
            json!({ "tap": "acme/tools", "spec": "stable" }),
        );
    }

    fn cask(&self, token: &str, version: &str) {
        let room = self.prefix().join("Caskroom").join(token);
        std::fs::create_dir_all(room.join(version)).unwrap();
        let metadata = room.join(".metadata");
        let casks = metadata.join(version).join("20260101000000.000/Casks");
        std::fs::create_dir_all(&casks).unwrap();
        std::fs::write(casks.join(format!("{token}.json")), "{}").unwrap();
        let receipt = json!({ "source": { "version": version, "tap": "acme/tools" } });
        std::fs::write(metadata.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
    }

    fn serve(&self, file: &str, content: &str) -> String {
        let path = format!("/raw/acme/homebrew-tools/HEAD/{file}");
        self.server.serve(&path, content);
        path
    }

    /// Publishes a formula of `acme/tools`.
    fn formula(&self, name: &str, said: &str) -> String {
        let class = name.replace('-', "").to_uppercase();
        let text = format!("class {class} < Formula\n{said}\nend\n");
        self.serve(&format!("Formula/{name}.rb"), &text)
    }

    /// No other file of a tap answers, as GitHub does.
    fn others_are_not_there(&self, names: &[&str]) {
        for name in names {
            let first = &name[..1];
            for file in [
                format!("Formula/{name}.rb"),
                format!("{name}.rb"),
                format!("HomebrewFormula/{name}.rb"),
                format!("Formula/{first}/{name}.rb"),
                format!("Casks/{name}.rb"),
                format!("Casks/{first}/{name}.rb"),
            ] {
                let path = format!("/raw/acme/homebrew-tools/HEAD/{file}");
                self.server.refuse(&path, 404);
            }
        }
    }
}

/// `name installed > available`.
fn newer(elsewhere: &Elsewhere) -> Vec<String> {
    let newer = elsewhere.newer.iter();
    newer
        .map(|one| format!("{} {} > {}", one.full_name(), one.installed, one.available))
        .collect()
}

fn why(elsewhere: &Elsewhere, name: &str) -> String {
    let mut rest = elsewhere.rest.iter();
    let one = rest.find(|one| one.name == name);
    one.unwrap_or_else(|| panic!("{name}: {elsewhere:?}"))
        .why
        .clone()
}

#[test]
fn versions_compare_as_those_of_homebrew_do() {
    let world = World::new();
    for (name, here, said) in [
        ("behind", "1.9", "version \"1.10\""),
        ("same", "1.0", "version \"1.0\""),
        // Installed from a file that was newer.
        ("ahead", "2.0", "version \"1.0\""),
        ("revised", "1.0", "version \"1.0\"\nrevision 2"),
        ("known", "1.0_2", "version \"1.0\"\nrevision 2"),
        ("scheme", "2026.1", "version \"1.0\"\nversion_scheme 1"),
    ] {
        world.package(name, here);
        world.formula(name, said);
    }
    for (token, here, said) in [
        ("comma", "1.0,5", "version \"1.0,6\""),
        ("equal", "1.0,5", "version \"1.0,5\""),
        ("alone", "1.0", "version \"1.1\"\nauto_updates true"),
        ("none", "latest", "version :latest"),
    ] {
        world.cask(token, here);
        let text = format!("cask \"{token}\" do\n{said}\nend\n");
        world.serve(&format!("Casks/{token}.rb"), &text);
    }
    let ferro = world.ferro();
    let found = ferro.brew_elsewhere(&ALL).unwrap();
    assert_eq!(
        newer(&found),
        [
            "acme/tools/behind 1.9 > 1.10",
            "acme/tools/revised 1.0 > 1.0_2",
            "acme/tools/scheme 2026.1 > 1.0",
            "acme/tools/comma 1.0,5 > 1.0,6",
        ]
    );
    assert!(found.rest.is_empty() && found.notes.is_empty(), "{found:?}");
    let greedy = Look {
        greedy: true.into(),
        wanted: &|kind, _| kind == Kind::Cask,
        ..ALL
    };
    let found = ferro.brew_elsewhere(&greedy).unwrap();
    assert_eq!(
        newer(&found),
        [
            "acme/tools/alone 1.0 > 1.1",
            "acme/tools/comma 1.0,5 > 1.0,6",
            "acme/tools/none latest > latest",
        ]
    );
}

#[test]
fn a_file_is_asked_for_once_a_day_and_when_all_is_looked_at_again() {
    let world = World::new();
    world.package("app", "1.0");
    let path = world.formula("app", "version \"1.1\"");
    let ferro = world.ferro();
    assert!(ferro.brew_taps_to_ask().unwrap());
    // Without asking, nothing is known yet.
    let known = Look { ask: false, ..ALL };
    let found = ferro.brew_elsewhere(&known).unwrap();
    assert!(why(&found, "app").contains("only Homebrew can install from"));
    assert_eq!(world.server.asked(), [""; 0]);
    for _ in 0..3 {
        assert_eq!(newer(&ferro.brew_elsewhere(&ALL).unwrap()).len(), 1);
    }
    assert_eq!(world.server.asked(), [path.as_str()]);
    // It serves what does not ask.
    assert_eq!(newer(&ferro.brew_elsewhere(&known).unwrap()).len(), 1);
    assert!(!ferro.brew_taps_to_ask().unwrap());
    // Nothing says who asks.
    for header in ["authorization", "cookie", "referer"] {
        assert!(world.server.asked_with(&path, header).is_empty());
    }

    let file = ferro.brew_directory().join("taps.json");
    let age = |seconds: i64| {
        let mut all: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        for one in all.as_object_mut().unwrap().values_mut() {
            one["at"] = json!(ferro_db::now() - seconds);
        }
        std::fs::write(&file, all.to_string()).unwrap();
    };
    age(3600);
    ferro.brew_elsewhere(&ALL).unwrap();
    assert_eq!(world.server.hits(&path), 1);
    // `ferro update` looked at the catalog just now, and this was read before.
    let etag = ferro.brew_store(&ferro.brew_tag().unwrap()).index_file();
    let etag = std::fs::File::create(etag.with_extension("etag")).unwrap();
    etag.set_modified(SystemTime::now()).unwrap();
    assert!(ferro.brew_taps_to_ask().unwrap());
    ferro.brew_elsewhere(&ALL).unwrap();
    assert_eq!(world.server.hits(&path), 2);
    // Older than a day, or of a day to come.
    etag.set_modified(SystemTime::now() - 3 * FRESH).unwrap();
    for seconds in [90_000, -90_000] {
        let before = world.server.hits(&path);
        age(seconds);
        ferro.brew_elsewhere(&ALL).unwrap();
        assert_eq!(world.server.hits(&path), before + 1, "{seconds}");
    }
    // What was kept is not believed more than a file.
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("1.1", "1.1\\u001b[2J")).unwrap();
    assert!(ferro.brew_elsewhere(&ALL).unwrap().newer.is_empty());
    std::fs::write(&file, "{").unwrap();
    assert_eq!(newer(&ferro.brew_elsewhere(&ALL).unwrap()).len(), 1);
}

#[test]
fn a_tap_that_does_not_answer_is_only_told_and_not_waited_for_again() {
    let world = World::new();
    for name in ["app", "broken", "silent"] {
        world.package(name, "1.0");
    }
    world.formula("app", "version \"1.1\"");
    let broken = world.formula("broken", "version \"1.1\"");
    let silent = world.formula("silent", "version \"1.1\"");
    world.server.refuse(&broken, 503);
    world.server.hold(&silent);
    let ferro = world.ferro();
    let start = Instant::now();
    let found = ferro.brew_elsewhere(&ALL).unwrap();
    assert!(start.elapsed() < Duration::from_secs(20));
    assert_eq!(newer(&found), ["acme/tools/app 1.0 > 1.1"]);
    assert_eq!(why(&found, "silent"), "acme/tools could not be reached");
    assert!(why(&found, "broken").ends_with("could not be read: the server answered 503"));
    let before = world.server.asked().len();
    assert_eq!(ferro.brew_elsewhere(&ALL).unwrap(), found);
    assert_eq!(world.server.asked().len(), before);
    world.server.release(&silent);

    // What was read before still serves, and it is said.
    let file = ferro.brew_directory().join("taps.json");
    let mut all: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let app = &mut all["acme/homebrew-tools formula app"];
    app["at"] = json!(ferro_db::now() - 90_000);
    let day = ferro_model::format_date(app["at"].as_i64().unwrap());
    std::fs::write(&file, all.to_string()).unwrap();
    world
        .server
        .refuse("/raw/acme/homebrew-tools/HEAD/Formula/app.rb", 429);
    let found = ferro.brew_elsewhere(&ALL).unwrap();
    assert_eq!(newer(&found), ["acme/tools/app 1.0 > 1.1"]);
    assert_eq!(
        found.notes,
        [format!(
            "acme/tools could not be read: the server answered 429; what is said of it was read \
             on {day}"
        )]
    );
}

#[test]
fn many_files_of_a_network_that_is_not_there_take_the_time_of_one() {
    let world = World::new();
    let names: Vec<String> = (0..40).map(|i| format!("app{i}")).collect();
    for name in &names {
        world.package(name, "1.0");
        world.server.hold(&world.formula(name, "version \"1.1\""));
    }
    let ferro = world.ferro();
    let start = Instant::now();
    let found = ferro.brew_elsewhere(&ALL).unwrap();
    assert!(start.elapsed() < Duration::from_secs(20));
    assert_eq!(found.rest.len(), 40);
    let told = |one: &NotCompared| one.why == "acme/tools could not be reached";
    assert!(found.rest.iter().all(told), "{found:?}");
    // Those whose turn did not come are left alone too.
    assert!(!ferro.brew_taps_to_ask().unwrap());
    for name in &names {
        world
            .server
            .release(&format!("/raw/acme/homebrew-tools/HEAD/Formula/{name}.rb"));
    }
}

#[test]
fn what_cannot_be_read_is_said_and_only_what_is_public_is_asked_for() {
    let world = World::new();
    let names = ["private", "moved", "other", "large", "bytes", "computed"];
    for name in names {
        world.package(name, "1.0");
    }
    world.others_are_not_there(&["private"]);
    world
        .server
        .refuse("/raw/acme/homebrew-tools/HEAD/Formula/moved.rb", 404);
    world.serve("moved.rb", "class Moved < Formula\n version \"2\"\nend\n");
    world.serve(
        "Formula/other.rb",
        "class Another < Formula\n version \"2\"\nend\n",
    );
    world.serve("Formula/large.rb", &" ".repeat(LARGEST + 1));
    let bytes = "/raw/acme/homebrew-tools/HEAD/Formula/bytes.rb";
    world.server.serve(bytes, [0xff, 0xfe, 0x00]);
    world.formula("computed", "version \"1.#{1 + 1}\"");
    world.keg(
        "head",
        "HEAD-abc1234",
        json!({ "tap": "acme/tools", "spec": "head" }),
    );
    world.keg(
        "file",
        "1.0",
        json!({ "tap": null, "path": "/tmp/file.rb" }),
    );
    // The recorded address of the tap is on another host, and holds a secret.
    let address = "https://me:secret@git.example.com/corp/inside.git";
    world.tapped("corp/homebrew-inside", address);
    world.keg(
        "inside",
        "1.0",
        json!({ "tap": "corp/inside", "spec": "stable" }),
    );

    let ferro = world.ferro();
    let found = ferro.brew_elsewhere(&ALL).unwrap();
    assert_eq!(newer(&found), ["acme/tools/moved 1.0 > 2"]);
    for (name, expected) in [
        (
            "private",
            "acme/tools has no public file for it: it is private, or no longer has it",
        ),
        (
            "other",
            "the file acme/tools has for it is about another one",
        ),
        ("large", "its file is too large"),
        ("bytes", "its file is not a text"),
        ("computed", "its version is computed, line 2 of its file"),
        ("head", "it was compiled from its development version"),
        ("file", "it was installed from a file"),
        (
            "inside",
            "corp/inside is not on GitHub, and FERRO only reads the public taps that are",
        ),
    ] {
        assert_eq!(why(&found, name), expected, "{name}");
    }
    assert!(
        !world
            .server
            .asked()
            .iter()
            .any(|path| path.contains("inside"))
    );
    // All of it is known until tomorrow.
    let before = world.server.asked().len();
    ferro.brew_elsewhere(&ALL).unwrap();
    assert_eq!(world.server.asked().len(), before);
}

#[test]
fn nothing_is_asked_when_it_is_off_or_when_nothing_is_from_another_tap() {
    let world = World::new();
    let mut ferro = world.ferro();
    world.keg(
        "own",
        "1.0",
        json!({ "tap": "homebrew/core", "spec": "stable" }),
    );
    assert!(ferro.brew_elsewhere(&ALL).unwrap().is_empty());
    assert!(!ferro.brew_taps_to_ask().unwrap());
    assert!(!ferro.brew_directory().join("taps.json").exists());

    world.package("app", "1.0");
    world.formula("app", "version \"1.1\"");
    let none = Look {
        wanted: &|kind, _| kind == Kind::Cask,
        ..ALL
    };
    assert!(ferro.brew_elsewhere(&none).unwrap().is_empty());
    ferro.set_config("homebrew.taps", "off").unwrap();
    let found = ferro.brew_elsewhere(&ALL).unwrap();
    assert_eq!(
        why(&found, "app"),
        "it comes from acme/tools, which only Homebrew can install from"
    );
    assert!(!ferro.brew_taps_to_ask().unwrap());
    assert_eq!(world.server.asked(), [""; 0]);
}
