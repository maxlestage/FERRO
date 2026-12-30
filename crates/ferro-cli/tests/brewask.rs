//! What scripts ask of `brew`, with its options: what is installed, what needs what, and what
//! the catalog has. Nothing is installed here: the packages are only as a receipt says it.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::Command;

use ferro_core::homebrew::cask::CaskEntry;
use ferro_core::homebrew::published::Published;
use ferro_core::homebrew::{Bottle, BrewFormula, Catalog, Index, Tag, store::Store};
use ferro_testkit::{TempDir, TestServer};
use serde_json::{Value, json};

struct World {
    dir: TempDir,
    /// Without the programs of this machine: one can have `go`, and another not.
    alone: bool,
}

impl World {
    /// In the catalog, `app` needs `lib`, which needs `base`; `viewer` is an application that
    /// needs `app`, and `suite` one that needs `viewer`. `app` is installed with all it needs,
    /// `old` came for another one, `theirs` is of another tap, and so is `viewer`.
    fn new() -> World {
        let world = World {
            dir: TempDir::new("cli-brewask"),
            alone: false,
        };
        std::fs::create_dir_all(world.home()).unwrap();
        let server = TestServer::start();
        let config = format!(
            "[homebrew]\nprefix = \"{}\"\napi = \"{}\"\ntaps = \"off\"\n[download]\nretries = 0\n",
            world.prefix().display(),
            server.url("")
        );
        std::fs::write(world.home().join("config.toml"), config).unwrap();
        world.catalog();
        world.keg(
            "base",
            "1",
            json!({ "installed_on_request": false, "time": 30 }),
        );
        let lib = json!([{ "full_name": "base", "declared_directly": true }]);
        world.keg(
            "lib",
            "1",
            json!({ "installed_on_request": false, "time": 20, "runtime_dependencies": lib }),
        );
        let app = json!([
            { "full_name": "lib", "declared_directly": true },
            { "full_name": "base", "declared_directly": false },
        ]);
        world.keg(
            "app",
            "1",
            json!({ "installed_on_request": true, "time": 10, "runtime_dependencies": app }),
        );
        world.keg(
            "old",
            "1",
            json!({ "installed_on_request": false, "time": 1 }),
        );
        world.keg(
            "old",
            "2",
            json!({ "installed_on_request": false, "time": 2 }),
        );
        let theirs = json!({ "tap": "acme/tools", "spec": "stable" });
        world.keg(
            "theirs",
            "1",
            json!({ "poured_from_bottle": false, "source": theirs, "time": 40 }),
        );
        world.cask("viewer", &["app"]);
        world
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("ferro")
    }

    fn prefix(&self) -> PathBuf {
        self.dir.path().join("prefix")
    }

    fn keg(&self, name: &str, version: &str, said: Value) {
        let keg = self.prefix().join("Cellar").join(name).join(version);
        std::fs::create_dir_all(keg.join("bin")).unwrap();
        let mut receipt = json!({
            "homebrew_version": "7.0.0",
            "installed_on_request": true,
            "poured_from_bottle": true,
            "runtime_dependencies": [],
            "source": { "tap": "homebrew/core", "spec": "stable" },
        });
        let receipt = receipt.as_object_mut().unwrap();
        receipt.extend(said.as_object().unwrap().clone());
        let text = serde_json::to_string(receipt).unwrap();
        std::fs::write(keg.join("INSTALL_RECEIPT.json"), text).unwrap();
        let opt = self.prefix().join("opt");
        std::fs::create_dir_all(&opt).unwrap();
        let _ = std::fs::remove_file(opt.join(name));
        std::os::unix::fs::symlink(keg, opt.join(name)).unwrap();
    }

    fn cask(&self, token: &str, needs: &[&str]) {
        let room = self.prefix().join("Caskroom").join(token);
        std::fs::create_dir_all(room.join("3")).unwrap();
        let casks = room.join(".metadata/3/20260101000000.000/Casks");
        std::fs::create_dir_all(&casks).unwrap();
        let entry = json!({ "token": token, "version": "3" });
        std::fs::write(casks.join(format!("{token}.json")), entry.to_string()).unwrap();
        let needs = needs.iter();
        let needs = needs.map(|name| json!({ "full_name": name, "declared_directly": true }));
        let receipt = json!({
            "source": { "version": "3", "tap": "homebrew/cask" },
            "installed_on_request": true,
            "runtime_dependencies": { "formula": needs.collect::<Vec<_>>() },
            "uninstall_artifacts": [],
        });
        let file = room.join(".metadata/INSTALL_RECEIPT.json");
        std::fs::write(file, receipt.to_string()).unwrap();
    }

    fn catalog(&self) {
        let formula = |name: &str, description: &str, needs: &[&str]| BrewFormula {
            name: name.into(),
            version: "1".into(),
            description: description.into(),
            dependencies: needs.iter().map(|&need| need.into()).collect(),
            bottle: Some(Bottle {
                sha256: "0".repeat(64),
                cellar: ":any".into(),
                tag: None,
            }),
            ..BrewFormula::default()
        };
        let cask = |token: &str, version: &str, needs: Value| CaskEntry {
            token: token.into(),
            version: version.into(),
            names: vec!["The Look".into()],
            description: "Shows documents".into(),
            urls: vec!["https://example.com/font.zip".into()],
            artifacts: vec![json!({ "font": ["Test.ttf"] })],
            depends_on: serde_json::from_value(needs).unwrap(),
            ..CaskEntry::default()
        };
        let catalog = Catalog {
            generated_at: 1_798_070_400,
            homebrew_version: "7.0.0".into(),
            formulas: vec![
                BrewFormula {
                    service: Some(
                        json!({ "service_run_args": ["$HOMEBREW_PREFIX/opt/old/bin/old"] }),
                    ),
                    executables: vec!["old".into(), "both".into()],
                    ..formula("old", "Not used any more", &[])
                },
                formula("base", "Compression library", &[]),
                formula("lib", "Reads documents", &["base"]),
                formula("app", "Writes documents", &["lib"]),
                BrewFormula {
                    executables: vec!["oo".into(), "both".into()],
                    ..formula("other", "Compression program", &["lib"])
                },
            ],
            // `app` is compiled with `other` and `maker`, and tested with `base`.
            published: [
                (
                    "app",
                    json!(["lib", { "other": ":build" }, { "maker": ":build" }, { "base": ":test" }]),
                ),
                (
                    "other",
                    json!(["lib", { "shaper": [":build", ":test"] }, { "app": ":build" }]),
                ),
            ]
            .map(|(name, needs)| {
                let raw = json!({ "stable_dependencies": needs });
                (name.to_owned(), Published::of(&raw))
            })
            .into(),
            casks: vec![
                cask("viewer", "latest", json!({ "formulas": ["app"] })),
                cask("suite", "3", json!({ "casks": ["viewer"] })),
                CaskEntry {
                    names: Vec::new(),
                    description: "Sits in the bar".into(),
                    ..cask("menu", "3", json!({ "macos": true }))
                },
            ],
            ..Catalog::default()
        };
        let ferro = ferro_core::Ferro::open(ferro_config::Paths::at(self.home())).unwrap();
        let macos = Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
        let tag = Tag::of(ferro.platform(), macos.ok().as_deref()).unwrap();
        let store = Store::new(&self.home().join("homebrew"), &tag);
        std::fs::create_dir_all(store.index_file().parent().unwrap()).unwrap();
        Index::write(&store.index_file(), &catalog, &tag).unwrap();
        // On an Intel Mac, FERRO knows what Homebrew last compiled for them: not here.
        Index::write(&store.last_file(), &Catalog::default(), &tag).unwrap();
        std::fs::write(store.index_file().with_extension("etag"), "\"one\"").unwrap();
    }

    /// What it answered, and what it said beside, when it ended with `code`.
    fn said(&self, args: &str, code: i32) -> [String; 2] {
        self.called(None, args, code)
    }

    /// The same, called under the name `brew` when it is `as_brew`.
    fn called(&self, as_brew: Option<&str>, args: &str, code: i32) -> [String; 2] {
        let output = Command::new(env!("CARGO_BIN_EXE_ferro"))
            .envs(as_brew.map(|one| ("FERRO_AS_BREW", one)))
            .arg("brew")
            .args(args.split_whitespace())
            .env("FERRO_HOME", self.home())
            .env("HOME", self.dir.path())
            .env("NO_COLOR", "1")
            .env("SOME_TOKEN", "hidden")
            // Not the programs of who runs these tests.
            .env(
                "PATH",
                format!(
                    "{}{}",
                    self.dir.path().join("tools").display(),
                    if self.alone { "" } else { ":/usr/bin:/bin" }
                ),
            )
            .env_remove("CPPFLAGS")
            .env_remove("FERRO_HOMEBREW")
            .env_remove("HOMEBREW_PREFIX")
            .output()
            .unwrap();
        let said = [output.stdout, output.stderr].map(|said| String::from_utf8(said).unwrap());
        assert_eq!(output.status.code(), Some(code), "{args}: {said:?}");
        said
    }

    /// The lines of its answer, on one.
    fn brew(&self, args: &str) -> String {
        let [out, _] = self.said(args, 0);
        out.trim_end().replace('\n', ", ")
    }
}

#[test]
fn what_packages_need_is_answered_as_homebrew_does() {
    let world = World::new();
    for (asked, answer) in [
        ("deps app", "base, lib"),
        ("deps --topological app", "base, lib"),
        ("deps -n suite", "base, lib, app, viewer"),
        ("deps viewer", "app, base, lib"),
        // What it takes to compile it, and what it takes to compile that.
        (
            "deps --include-build app",
            "base, lib, maker, other, shaper",
        ),
        (
            "deps --include-build --annotate app",
            "base, lib, maker [build], other [build], shaper [build] [test]",
        ),
        ("deps --include-build --direct app", "lib, maker, other"),
        (
            "deps --include-build --topological app",
            "base, lib, shaper, other, maker",
        ),
        // How `other` is tested does not count for `app`.
        ("deps --include-test app", "base, lib"),
        ("deps --include-test other", "base, lib, shaper"),
        ("deps --1 app", "lib"),
        (
            "deps --tree --include-build app",
            "app, ├── lib, │   └── base, ├── other, │   ├── lib, │   │   └── base, \
             │   ├── shaper, │   └── app (CIRCULAR DEPENDENCY), └── maker",
        ),
        (
            "deps --graph --direct --include-build app",
            "digraph {,   \"app\" -> \"lib\",   \"app\" -> \"other\" [style = dotted] # :build,   \
             \"app\" -> \"maker\" [style = dotted] # :build, }",
        ),
        ("deps --direct app", "lib"),
        ("deps -1 suite", "viewer"),
        // Of several: what they share, unless it is said otherwise.
        ("deps app lib", "base"),
        ("deps --union app lib", "base, lib"),
        (
            "deps --for-each lib app base",
            "lib: base, app: base lib, base:",
        ),
        ("deps --installed suite", "app, base, lib, viewer"),
        ("deps --missing other", ""),
        (
            "deps --tree suite",
            "suite, └── viewer,     └── app,         └── lib,             └── base",
        ),
        ("deps --tree lib base", "lib, └── base, , base"),
        // Those that are installed, through others too when it is asked.
        ("uses lib", "app"),
        ("uses base", "lib"),
        ("uses --installed base", "lib"),
        ("uses --recursive base", "app, lib, viewer"),
        ("uses --recursive --cask base", "viewer"),
        ("uses --recursive --formula base", "app, lib"),
        ("uses lib base", ""),
        ("uses --recursive lib base", "app, viewer"),
        ("uses --all lib", "app, other"),
        ("uses --all other", ""),
        ("uses --all --include-build other", "app"),
        ("uses --include-test base", "app, lib"),
        ("uses --eval-all viewer", "suite"),
        ("uses --missing --recursive base", "other, suite"),
        ("uses old", ""),
    ] {
        assert_eq!(world.brew(asked), answer, "{asked}");
    }
    let list = world.dir.path().join("list");
    std::fs::write(&list, "brew \"lib\"\ncask \"viewer\"\n").unwrap();
    let asked = format!("deps --union --brewfile={}", list.display());
    assert_eq!(world.brew(&asked), "app, base, lib");
    let asked = format!("deps --formula --brewfile={}", list.display());
    assert_eq!(world.brew(&asked), "base");
    let [out, _] = world.said("deps --json --for-each app base", 0);
    let said: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(said, json!({ "app": ["base", "lib"], "base": [] }));
    let [_, err] = world.said("uses --all nope", 1);
    assert!(err.contains("nope"), "{err}");
}

#[test]
fn what_is_installed_is_listed_as_it_is_asked() {
    let world = World::new();
    for (asked, answer) in [
        ("list --formula", "app, base, lib, old, theirs"),
        (
            "list -1 --formula --full-name",
            "acme/tools/theirs, app, base, lib, old",
        ),
        ("list --installed-on-request", "app, theirs"),
        ("list --no-installed-on-request", "base, lib, old"),
        ("list --installed-as-dependency --multiple", "old 2 1"),
        ("list --multiple", "old 2 1"),
        ("list --built-from-source", "theirs"),
        ("list --poured-from-bottle", "app, base, lib, old"),
        ("list -t --formula", "theirs, base, lib, app, old"),
        ("list -r --formula", "theirs, old, lib, base, app"),
        ("list --cask", "viewer"),
        ("leaves", "acme/tools/theirs, old"),
        ("leaves -r", "acme/tools/theirs"),
        ("leaves --installed-as-dependency", "old"),
    ] {
        assert_eq!(sorted(asked, world.brew(asked)), answer, "{asked}");
    }
    let long = world.brew("list -l --formula");
    assert!(
        long.starts_with("total ") && long.contains(" theirs"),
        "{long}"
    );
    let [out, _] = world.said("--prefix --installed app", 0);
    assert!(out.ends_with("/opt/app\n"), "{out}");
    let [out, err] = world.said("--prefix --installed app other", 1);
    assert!(
        out.is_empty() && err.contains("other is not installed"),
        "{err}"
    );
    let share = world.dir.path().join("prefix/share");
    std::fs::create_dir_all(share.join("mime")).unwrap();
    for name in ["mine", "mime/types"] {
        std::fs::write(share.join(name), "").unwrap();
    }
    let unbrewed = world.brew("--prefix --unbrewed");
    assert!(unbrewed.contains("share/mine"), "{unbrewed}");
    assert!(!unbrewed.contains("mime"), "{unbrewed}");

    world.said("pin app", 0);
    assert_eq!(world.brew("list --pinned"), "app");
    assert_eq!(world.brew("list --pinned --versions app lib"), "app 1");
    assert_eq!(world.brew("list --pinned lib"), "");

    assert_eq!(world.brew("missing"), "");
    let [out, _] = world.said("missing --hide=base,app", 1);
    assert_eq!(out, "app: base\nlib: base\nviewer: app\n");
    let [out, _] = world.said("missing --hide app viewer", 1);
    assert_eq!(out, "viewer: app\n");

    // An application without a version is behind only for who asks for these.
    assert_eq!(world.brew("outdated --greedy-auto-updates"), "");
    for asked in ["outdated -g", "outdated --greedy-latest"] {
        assert!(world.brew(asked).starts_with("viewer"), "{asked}");
    }
}

/// `leaves` and `--full-name` are in the order of the short names.
fn sorted(asked: &str, answer: String) -> String {
    if !asked.contains("full-name") && !asked.starts_with("leaves") {
        return answer;
    }
    let mut all: Vec<&str> = answer.split(", ").collect();
    all.sort_unstable();
    all.join(", ")
}

#[test]
fn the_catalog_is_searched_as_homebrew_does() {
    let world = World::new();
    for (asked, answer) in [
        (
            "desc --search compression",
            "base: Compression library, other: Compression program",
        ),
        ("desc -s app", "app: Writes documents"),
        (
            "desc -n /^.{3}$/",
            "app: Writes documents, lib: Reads documents, old: Not used any more",
        ),
        ("desc -d /^Reads/", "lib: Reads documents"),
        // The name an application has for people.
        (
            "desc -d the look",
            "suite: Shows documents, viewer: Shows documents",
        ),
        (
            "desc --cask -d documents",
            "suite: Shows documents, viewer: Shows documents",
        ),
        ("desc app", "app: Writes documents"),
        ("desc -s nothing-of-it", ""),
    ] {
        assert_eq!(world.brew(asked), answer, "{asked}");
    }
    // Under its name, in two parts, the second even without anything.
    let [out, _] = world.called(Some("1"), "desc -s app", 0);
    assert_eq!(out, "==> Formulae\napp: Writes documents\n\n==> Casks\n");
    let [out, _] = world.called(Some("1"), "desc lib app", 0);
    assert_eq!(out, "app: Writes documents\nlib: Reads documents\n");
    let names = |asked: &str| {
        let [out, _] = world.said(asked, 0);
        let first = |line: &str| line.split_whitespace().next().unwrap().to_owned();
        out.lines().map(first).collect::<Vec<_>>()
    };
    assert_eq!(names("search /^o/"), ["old", "other"]);
    assert_eq!(names("search --desc documents --formula"), ["app", "lib"]);
    assert_eq!(names("search compression program"), ["other"]);
    let [_, err] = world.said("search /(/", 1);
    assert!(err.contains("/(/ is not a regular expression"), "{err}");
}

#[test]
fn an_option_that_ferro_does_not_have_is_answered() {
    let world = World::new();
    for (asked, why) in [
        ("install --HEAD other", "compiles none"),
        ("install -s other", "compiles none"),
        ("reinstall --build-from-source app", "compiles none"),
        ("install --cc=gcc-9 other", "compiles none"),
        ("deps --include-optional app", "without options"),
        ("search --debian app", "no other place"),
        ("vulns --fix-type=patch", "only in the sources"),
        ("reinstall --zap viewer", "ferro brew uninstall --zap"),
    ] {
        let [_, err] = world.said(asked, 1);
        let words: Vec<&str> = asked.split([' ', '=']).collect();
        let named = format!(
            "`brew {} {}` is not something FERRO does; ",
            words[0], words[1]
        );
        assert!(err.contains(&named) && err.contains(why), "{asked}: {err}");
    }
    // What says nothing more than what FERRO does goes on.
    let [out, _] = world.said("install -n --force-bottle --no-ask --display-times app", 0);
    assert!(!out.contains("unexpected"), "{out}");
    world.said("cleanup -n -s --prune=all", 0);
    world.said("cleanup -n --prune 30", 0);
    assert_eq!(world.brew("cleanup -n"), "old 1  would go");
    let bin = world.dir.path().join("prefix/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink("nowhere", bin.join("lost")).unwrap();
    let would = world.brew("cleanup -n --prune-prefix");
    assert!(would.starts_with("Would remove (broken link): ") && would.ends_with("/bin/lost"));
    assert!(world.brew("cleanup --prune-prefix").starts_with("Pruned "));
    assert!(bin.join("lost").symlink_metadata().is_err());
    assert_eq!(world.brew("cleanup -n old app"), "old 1  would go");
    assert_eq!(world.brew("cleanup -n app"), "");
    assert_eq!(world.brew("cleanup -n viewer"), "");
    world.said("cleanup -n nope", 1);

    let plan = |asked: &str| {
        let [out, _] = world.said(asked, 0);
        let said: Value = serde_json::from_str(&out).unwrap();
        let steps = said["plan"].as_array().unwrap().iter();
        let steps = steps.map(|step| step["name"].as_str().unwrap().to_owned());
        steps.collect::<Vec<_>>()
    };
    assert_eq!(plan("install --json -n other"), ["other"]);
    assert!(plan("install --json -n --only-dependencies other").is_empty());
    let [_, err] = world.said("install -n --only-dependencies suite", 1);
    assert!(err.contains("suite is an application"), "{err}");
    let [_, err] = world.said("install -n --require-sha suite", 1);
    assert!(err.contains("--require-sha asks for one"), "{err}");
}

#[test]
fn services_are_told_as_homebrew_does() {
    let world = World::new();
    let (directory, file) = match cfg!(target_os = "macos") {
        true => ("Library/LaunchAgents", "sh.brew.old.plist"),
        false => (".config/systemd/user", "sh.brew.old.service"),
    };
    let json = |asked: &str| {
        let [out, _] = world.said(asked, 0);
        serde_json::from_str::<Value>(&out).unwrap()
    };
    let service = &json("services info --json old")[0];
    assert_eq!([&service["name"], &service["status"]], ["old", "none"]);
    assert_eq!([&service["user"], &service["file"]], [&Value::Null; 2]);

    let file = world.dir.path().join(directory).join(file);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "").unwrap();
    let service = &json("services --json")[0];
    assert_eq!(service["file"], json!(file));
    assert!(
        world
            .brew("services info --all")
            .contains("At login      started")
    );
    // Before it is started, Homebrew gives the file of the package.
    let own = world
        .prefix()
        .join("opt/old")
        .join(file.file_name().unwrap());
    std::fs::write(&own, "").unwrap();
    let moved = file.with_extension("aside");
    std::fs::rename(&file, &moved).unwrap();
    let [out, _] = world.called(Some("1"), "services list --json", 0);
    let service = &serde_json::from_str::<Value>(&out).unwrap()[0];
    assert_eq!(service["file"], json!(own));
    assert_eq!(service["service_name"], "sh.brew.old");
    assert_eq!(service["registered"], false);
    assert_eq!(json("services --json")[0]["file"], Value::Null);
    std::fs::rename(&moved, &file).unwrap();
    // The columns that scripts cut, under the name of `brew` alone.
    let [out, _] = world.called(Some("1"), "services list", 0);
    let lines: Vec<Vec<&str>> = out
        .lines()
        .map(|l| l.split_whitespace().collect())
        .collect();
    assert_eq!(lines[0], ["Name", "Status", "User", "File"]);
    assert_eq!(lines[1][0], "old");
    assert_eq!(lines[1].last().unwrap(), &file.to_str().unwrap());
    assert!(!world.brew("services list").contains("Status"));

    let [_, err] = world.said("services info app", 1);
    assert!(err.contains("app does not run in the background"), "{err}");
    let [_, err] = world.said("services run app", 1);
    assert!(err.contains("app does not run in the background"), "{err}");
    world.said("services kill app --all", 2);
}

/// Without `--installed`, Homebrew answers for its whole catalog.
#[test]
fn under_the_name_of_brew_the_catalog_answers() {
    let world = World::new();
    let uses = |args: &str| world.called(Some("1"), args, 0)[0].replace('\n', " ");
    assert_eq!(uses("uses lib"), "app other ");
    assert_eq!(uses("uses --installed lib"), "app ");
    // Through others, but for the applications.
    assert_eq!(uses("uses --installed base"), "app lib ");
    assert_eq!(uses("uses --installed --recursive base"), "app lib viewer ");
    assert_eq!(uses("search documents"), "app lib suite viewer ");
}

/// A Brewfile that is changed keeps all the rest of what its owner wrote.
#[test]
fn a_brewfile_is_changed_where_it_has_to_be() {
    let world = World::new();
    let file = world.dir.path().join("Brewfile");
    let of = |args: &str| format!("bundle --file={} {args}", file.display());
    let text = || std::fs::read_to_string(&file).unwrap();

    // It is made, and says what each is.
    world.brew(&of("add app"));
    assert_eq!(text(), "# Writes documents\nbrew \"app\"\n");
    world.brew(&of("add --cask --no-describe viewer"));
    world.brew(&of("add --tap acme/tools"));
    world.brew(&of("add --vscode rust-lang.rust-analyzer"));
    let [out, _] = world.said(&of("add app lib"), 0);
    assert!(out.contains("app is already there"), "{out}");
    let all = "# Writes documents\nbrew \"app\"\ncask \"viewer\"\ntap \"acme/tools\"\n\
               vscode \"rust-lang.rust-analyzer\"\n# Reads documents\nbrew \"lib\"\n";
    assert_eq!(text(), all);
    // Nothing is written of what does not exist.
    world.said(&of("add nothing"), 1);
    world.said(&of("add --tap one"), 1);
    world.said(&of("add --mas Xcode"), 1);
    assert_eq!(text(), all);

    // What is listed, by kind.
    let listed = |args: &str| world.brew(&of(args)).replace(", ", " ");
    assert_eq!(listed("list"), "app viewer lib");
    assert_eq!(listed("list --formula"), "app lib");
    assert_eq!(
        listed("list --all"),
        "app viewer acme/tools rust-lang.rust-analyzer lib"
    );
    assert_eq!(
        listed("list --tap --vscode"),
        "acme/tools rust-lang.rust-analyzer"
    );
    let [out, _] = world.called(Some("1"), &of("list"), 0);
    assert_eq!(out, "app\nlib\n");

    // The rest of the file is its owner's.
    let own = "# Mine\nif OS.mac?\n  brew \"lib\", link: true, # why\n    pin: true\nend\n\
               # Writes documents\nbrew \"app\"\n\n# Not said by the catalog\nbrew \"old\"\ncask \"viewer\"\n";
    std::fs::write(&file, own).unwrap();
    world.brew(&of("remove app lib old"));
    let left = "# Mine\nif OS.mac?\nend\n\n# Not said by the catalog\ncask \"viewer\"\n";
    assert_eq!(text(), left);
    world.said(&of("remove --formula viewer"), 1);
    assert_eq!(text(), left);
    // Not alone where it is: nothing is guessed.
    let shared = "brew \"app\"; brew \"lib\"\n";
    std::fs::write(&file, shared).unwrap();
    let [_, err] = world.said(&of("remove app"), 1);
    assert!(err.contains("not alone on its line"), "{err}");
    assert_eq!(text(), shared);
    world.brew(&of("remove app lib"));
    assert_eq!(text(), "");
}

/// What is left out of a Brewfile is told with what can be done about it.
#[test]
fn what_a_brewfile_leaves_to_its_owner_is_told_with_what_to_do() {
    let world = World {
        alone: true,
        ..World::new()
    };
    let file = world.dir.path().join("Brewfile");
    let lines = "brew \"oo\"\nbrew \"base\"\ncask \"viewr\"\n\
                 vscode \"rust-lang.rust-analyzer\"\ngo \"example.com/tool\"\n\
                 npm \"a b\"\ncargo \"x\", git: \"y\"\ncask \"base\"\n";
    std::fs::write(&file, lines).unwrap();
    let args = format!("bundle check --verbose --file={}", file.display());
    let [out, _] = world.said(&args, 1);
    let left = "  (left to you)";
    let said = [
        "line 1: oo: no package of Homebrew has this name. `oo` is a command of other, in Homebrew.",
        "line 3: viewr: no application of Homebrew has this name. Did you mean viewer?",
        "line 4: vscode rust-lang.rust-analyzer: none of `code`, `codium` and `cursor` is on the PATH",
        "line 5: go example.com/tool: go, which installs it, cannot be: \
         Homebrew's catalog does not have `go`",
        "line 6: npm a b: this is not a name",
        "line 7: cargo x: FERRO does not know its option `git`",
        "line 8: base: it is a package, not an application: `brew \"base\"`",
    ];
    for line in said {
        assert!(out.contains(&format!("{line}{left}")), "{line}\n{out}");
    }
    let lines = out.lines().map(|line| line.trim().get(..6));
    assert!(lines.is_sorted(), "{out}");

    // Options: only those that compile, and of what is not there yet.
    world.brew("link app lib");
    let lines = "brew \"app\", args: [\"HEAD\"]\nbrew \"lib\", args: [\"force\"]\n";
    std::fs::write(&file, lines).unwrap();
    world.said(&args, 0);
    let lines = "brew \"other\", args: [\"force\", \"overwrite\"]\n";
    std::fs::write(&file, lines).unwrap();
    let [out, _] = world.said(&args, 1);
    assert!(
        out.contains("other is not installed") && !out.contains(left),
        "{out}"
    );
    let lines = "brew \"other\", args: [\"force\", \"HEAD\"]\n";
    std::fs::write(&file, lines).unwrap();
    let [out, _] = world.said(&args, 1);
    assert!(
        out.contains("line 1: other: compiled with HEAD, and"),
        "{out}"
    );
}

/// What other programs install is installed by them, with a Brewfile, and written down.
#[test]
fn what_other_programs_install_is_asked_of_them() {
    let world = World::new();
    let tools = world.dir.path().join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    // Each knows what it was given, and refuses one.
    let program = "#!/bin/sh\nname=${0##*/}\n[ \"$PWD\" = \"$HOME\" ] || exit 9\n\
        case \"$*\" in\n\
        'root -g') echo \"$HOME/modules\" ;;\n\
        'install --list') cat \"$HOME/cargo.list\" 2>/dev/null; exit 0 ;;\n\
        --list-extensions) cat \"$HOME/code.list\" 2>/dev/null; exit 0 ;;\n\
        *bad*) echo \"$name $*\" >> \"$HOME/log\"; exit 1 ;;\n\
        *) echo \"$name $*\" >> \"$HOME/log\"; echo working; for last; do :; done\n\
           case $name in\n\
           npm) mkdir -p \"$HOME/modules/$last\"; echo '{}' > \"$HOME/modules/$last/package.json\" ;;\n\
           cargo) echo \"$last v1.0.0:\" >> \"$HOME/cargo.list\" ;;\n\
           code) echo \"$2\" >> \"$HOME/code.list\" ;;\n\
           esac ;;\nesac\n";
    // Written by another process: nothing here has them open when they run.
    for name in ["npm", "cargo", "code"] {
        let file = tools.join(name);
        let made = Command::new("sh")
            .args([
                "-c",
                "printf %s \"$1\" > \"$2\" && chmod 755 \"$2\"",
                "sh",
                program,
            ])
            .arg(&file)
            .status();
        assert!(made.unwrap().success());
    }
    let file = world.dir.path().join("Brewfile");
    let of = |args: &str| format!("bundle --file={} {args}", file.display());
    let log = || {
        let log = world.dir.path().join("log");
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(log);
        text
    };
    let lines =
        "brew \"app\"\nnpm \"@acme/tool\"\ncargo \"bad\"\ncargo \"ripgrep\"\nvscode \"A.b\"\n";
    std::fs::write(&file, lines).unwrap();
    let [out, _] = world.said(&of("check"), 1);
    for line in ["line 2: npm @acme/tool is not", "line 5: vscode A.b is not"] {
        assert!(out.contains(line) && !out.contains("left to you"), "{out}");
    }
    assert_eq!(log(), "");

    let [out, _] = world.said(&of("--json"), 1);
    let said: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(said["others"].as_array().unwrap().len(), 3, "{said}");
    assert_eq!(said["left"].as_array().unwrap().len(), 1, "{said}");
    let line = "npm install --min-release-age=1 --ignore-scripts -g @acme/tool\n";
    let all = format!(
        "{line}cargo install --locked bad\ncargo install --locked ripgrep\n\
         code --install-extension A.b\n"
    );
    assert_eq!(log(), all);
    let [out, _] = world.said(&of(""), 1);
    assert!(
        out.contains("this command failed: cargo install --locked bad"),
        "{out}"
    );
    assert_eq!(log(), "cargo install --locked bad\n");

    // All is there. They are only brought up to date when it is asked for.
    std::fs::write(&file, lines.replace("cargo \"bad\"\n", "")).unwrap();
    world.said(&of("check"), 0);
    world.said(&of(""), 0);
    assert_eq!(log(), "");
    world.said(&of("upgrade"), 0);
    let all =
        format!("{line}cargo install --locked ripgrep\ncode --install-extension A.b --force\n");
    assert_eq!(log(), all);

    let [out, _] = world.said("bundle dump --file=- --no-describe --no-cargo", 0);
    assert!(
        out.ends_with("vscode \"a.b\"\nnpm \"@acme/tool\"\n"),
        "{out}"
    );
    let [out, _] = world.said("bundle dump --file=- --cargo", 0);
    assert_eq!(out, "cargo \"ripgrep\"\n");
}

/// A program of `world`, which notes in `log` what it is asked, but for what `answers` does.
fn program(world: &World, name: &str, answers: &str) {
    let tools = world.dir.path().join("tools");
    std::fs::create_dir_all(&tools).unwrap_or_else(|e| panic!("{e}"));
    let text = format!(
        "#!/bin/sh\ncase \"$*\" in\n{answers}\n*) echo \"{name} $*\" >> \"$HOME/log\" ;;\nesac\n"
    );
    // Written by another process: nothing here has it open when it runs.
    let made = Command::new("sh")
        .args([
            "-c",
            "printf %s \"$1\" > \"$2\" && chmod 755 \"$2\"",
            "sh",
            &text,
        ])
        .arg(tools.join(name))
        .status();
    assert!(made.is_ok_and(|status| status.success()));
}

#[test]
fn what_other_programs_say_is_followed_to_the_letter() {
    let world = World::new();
    let file = world.dir.path().join("Brewfile");
    let of = |args: &str| format!("bundle --file={} {args}", file.display());
    let log = || {
        let log = world.dir.path().join("log");
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(log);
        text
    };
    let write = |text: &str| std::fs::write(&file, text).unwrap();
    let dumped = |kind: &str| {
        let [out, _] = world.said(&format!("bundle dump --file=- --{kind}"), 0);
        write(&out);
        world.said(&of("check"), 0);
        world.said(&of(""), 0);
        assert_eq!(log(), "", "{kind}");
        out
    };

    // One that does not answer: nothing is written over, nor said to be missing.
    let lines = "brew \"app\"\ncargo \"ripgrep\"\ncargo \"fd-find\"\n";
    write(lines);
    program(&world, "cargo", "*list) echo 'no toolchain' >&2; exit 1 ;;");
    let [_, err] = world.said(&of("dump --force"), 1);
    assert!(
        err.contains("(no toolchain)") && err.contains("--no-cargo"),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), lines);
    let [out, _] = world.said(&of("check"), 1);
    assert!(
        out.contains("ripgrep: what cargo has here is not known"),
        "{out}"
    );
    world.said(&of(""), 1);
    assert_eq!(log(), "");

    let remotes = "'remote-list --columns=name,url') printf \
                   'acme\\thttps://acme.org/repo/\\norg.x.One-origin\\thttps://x.org/repo/\\n' ;;\n\
                   'remote-list --columns=name') printf 'acme\\norg.x.One-origin\\n' ;;";
    let here = "list*) printf 'org.acme.App\\tacme\\norg.x.One\\torg.x.One-origin\\n' ;;\n";
    program(&world, "flatpak", &format!("{here}{remotes}"));
    let lines = "flatpak \"org.acme.App\", remote: \"acme\", url: \"https://acme.org/repo/\"\n\
                 flatpak \"org.x.One\", remote: \"https://x.org/repo/\"\n";
    match cfg!(target_os = "linux") {
        true => {
            assert_eq!(dumped("flatpak"), lines);
            world.said(&of("upgrade"), 0);
            let update = "flatpak update -y --noninteractive";
            assert_eq!(
                log(),
                format!("{update} org.acme.App\n{update} org.x.One\n")
            );
            // Where the source is, and not the application.
            program(&world, "flatpak", &format!("list*) ;;\n{remotes}"));
            let [out, _] = world.said(&of(""), 1);
            assert!(
                out.contains("org.x.One: its source does not say who signs it"),
                "{out}"
            );
            assert_eq!(log(), "flatpak install -y --system acme org.acme.App\n");
        }
        // It has none.
        false => {
            write(lines);
            world.said(&of("check"), 0);
        }
    }

    program(&world, "kubectl-krew", "list) printf 'mine/ctx\\nns\\n' ;;");
    assert_eq!(dumped("krew"), "krew \"mine/ctx\"\nkrew \"ns\"\n");
    write("krew \"mine/ctx\"\nkrew \"default/ns\"\n");
    world.said(&of("upgrade"), 0);
    assert_eq!(log(), "kubectl-krew upgrade ctx\nkubectl-krew upgrade ns\n");

    let with = "'black v1 [with: foo https://acme.org/foo.whl, barfile:///x/bar.whl, baz>=1, <2]'";
    program(&world, "uv", &format!("*list*) echo {with} ;;"));
    let line = "uv \"black\", with: [\"bar @ file:///x/bar.whl\", \"baz>=1, <2\", \
                \"foo @ https://acme.org/foo.whl\"]\n";
    assert_eq!(dumped("uv"), line);

    program(&world, "npm", "'root -g') echo \"$HOME/modules\" ;;");
    for name in ["corepack", "eslint", "npm"] {
        let module = world.dir.path().join("modules").join(name);
        std::fs::create_dir_all(&module).unwrap();
        std::fs::write(module.join("package.json"), "{}").unwrap();
    }
    assert_eq!(dumped("npm"), "npm \"eslint\"\n");
    // One list for all the machines: what is for another system is not missing.
    if cfg!(target_os = "linux") {
        write("cask \"menu\"\nmas \"Xcode\", id: 497799835\n");
        let [out, _] = world.said(&of("check"), 0);
        assert!(
            out.contains("line 1: menu is only for macOS: left out"),
            "{out}"
        );
        world.said(&of("exec --check -- true"), 0);
        world.said(&of(""), 0);
        let [out, _] = world.said(&of("check --json"), 0);
        let said: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            (&said["satisfied"], &said["skipped"][0]["line"]),
            (&json!(true), &json!(1))
        );
    }
    // As a list made by Homebrew has it.
    write("npm \"corepack\"\nwinget \"Git\", id: \"Git.Git\"\n");
    world.said(&of("check"), 0);
}

/// What a Brewfile does not list goes, and nothing that something it lists needs.
#[test]
fn what_a_brewfile_does_not_list_is_removed_once_accepted() {
    let world = World::new();
    let file = world.dir.path().join("Brewfile");
    let of = |args: &str| format!("bundle --file={} {args}", file.display());
    std::fs::write(&file, "cask \"viewer\"\nbrew \"base\"\n").unwrap();
    let here = || world.brew("list").replace(", ", " ");
    let before = here();

    // Nobody to ask: what would go is told.
    let [out, _] = world.said(&of("cleanup"), 1);
    assert!(out.contains("  old\n  theirs\n"), "{out}");
    assert!(!out.contains("app") && !out.contains("viewer"), "{out}");
    let [out, _] = world.said(&of("cleanup --json"), 1);
    let out: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        out["would_uninstall"],
        json!({ "packages": ["old", "theirs"], "casks": [] })
    );
    world.said(&of("cleanup --cask"), 0);
    world.said(&of("cleanup --npm"), 1);
    assert_eq!(here(), before);

    world.brew(&of("cleanup --force"));
    assert_eq!(here(), "app base lib viewer");
    // What it lists was asked for from then on, and does not go with the one it came with.
    assert_eq!(world.brew("list --installed-on-request"), "app, base");
    world.said(&of("cleanup"), 0);
}

/// A command finds what the Brewfile lists before anything else.
#[test]
fn a_command_runs_with_what_a_brewfile_lists() {
    let world = World::new();
    let file = world.dir.path().join("Brewfile");
    let of = |args: &str| format!("bundle --file={} {args}", file.display());
    std::fs::write(&file, "brew \"app\"\n").unwrap();
    let opt = world.prefix().join("opt/app");
    std::fs::create_dir_all(opt.join("include")).unwrap();
    let tool = opt.join("bin/tool");
    std::fs::write(
        &tool,
        "#!/bin/sh\necho \"$CPPFLAGS\" \"$SOME_TOKEN\" \"$@\"\n",
    )
    .unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&tool, mode).unwrap();

    let flag = format!("-I{}", opt.join("include").display());
    // The options after the command are its own, those FERRO knows included.
    assert_eq!(
        world.brew(&of("exec tool --verbose --no-go --services")),
        format!("{flag} hidden --verbose --no-go --services")
    );
    assert_eq!(world.brew(&of("exec --no-secrets -- tool")), flag);
    let env = world.brew(&of("env"));
    assert!(env.contains(&format!("export CPPFLAGS='{flag}'")), "{env}");
    assert!(
        env.starts_with(&format!("export PATH='{}/bin:", opt.display())),
        "{env}"
    );
    let [_, err] = world.said(&of("exec --services tool"), 1);
    assert!(
        err.contains("`brew bundle --services` is not something FERRO does"),
        "{err}"
    );
    let [_, err] = world.said(&of("exec nothing-of-this-name"), 1);
    assert!(err.contains("no such command"), "{err}");

    // `--check` counts one whose commands are not linked as missing.
    std::fs::write(&file, "brew \"app\"\nbrew \"other\"\n").unwrap();
    world.brew(&of("exec tool"));
    let [_, err] = world.said(&of("exec --check tool"), 1);
    assert!(err.contains("line 1: app is not linked"), "{err}");
    world.brew("link app");
    let [_, err] = world.said(&of("exec --check tool"), 1);
    assert!(err.contains("line 2: other is not installed"), "{err}");
}

#[test]
fn after_an_unknown_name_comes_what_was_meant() {
    let world = World::new();
    let after = |args: &str, code: i32| {
        let [_, said] = world.said(args, code);
        let (error, advice) = said.trim_end().split_once('\n').unwrap_or((&said, ""));
        assert!(error.contains("does not have"), "{said}");
        advice.to_owned()
    };
    assert_eq!(after("info othre", 1), "Did you mean other?");
    assert_eq!(
        after("deps oo", 1),
        "`oo` is a command of other, in Homebrew."
    );
    assert_eq!(after("deps base@3", 1), "Homebrew has base.");
    assert_eq!(after("info nowhere-near", 1), "");
    // A script reads the error alone.
    let [_, said] = world.said("--json info othre", 1);
    let said: serde_json::Value = serde_json::from_str(&said).unwrap();
    assert!(said["error"].as_str().unwrap().contains("othre"));
}

/// What is not installed is looked for among what is.
#[test]
fn after_what_is_not_installed_comes_what_is() {
    let world = World::new();
    let after = |args: &str| {
        let [_, said] = world.said(args, 1);
        let (error, advice) = said.trim_end().split_once('\n').unwrap_or((&said, ""));
        assert!(error.contains("is not installed"), "{said}");
        advice.to_owned()
    };
    assert_eq!(after("uninstall viewr"), "Did you mean viewer?");
    assert_eq!(after("pin libb"), "Did you mean lib?");
    assert_eq!(after("link base@3"), "base is installed.");
    // `other` has it too, and is not there.
    let command = "`both` is a command of old, which is installed.";
    assert_eq!(after("uninstall both"), command);
    let install = "To install it: `ferro brew install other`";
    assert_eq!(after("upgrade other"), install);
    // Said of an upgrade alone.
    assert_eq!(after("uninstall other"), "");

    // A search that finds nothing, and a name nothing can need.
    let [out, err] = world.said("search othre", 0);
    assert_eq!(out, "");
    assert!(err.ends_with("matches.\nDid you mean other?\n"), "{err}");
    let [out, err] = world.said("uses othre", 1);
    assert_eq!(out, "");
    assert!(err.ends_with("Did you mean other?\n"), "{err}");
}

#[test]
fn all_that_keeps_an_installation_from_being_done_is_told_at_once() {
    let world = World::new();
    let after = |args: &str| {
        let [_, said] = world.said(args, 1);
        let (_, advice) = said.trim_end().split_once('\n').unwrap_or((&said, ""));
        advice.to_owned()
    };
    assert_eq!(
        after("install other nowhere-near oo base"),
        "These cannot be installed either:\n  \
         Homebrew's catalog does not have `oo`\n    \
         `oo` is a command of other, in Homebrew.\n\
         The rest can be installed: `ferro brew install other base`"
    );
    let rest = "The rest can be installed: `ferro brew install --formula base`";
    assert_eq!(after("install --formula nowhere-near base"), rest);
    // Nothing of the rest: there is no command to give.
    assert!(!after("install nowhere-near nor-there").contains("rest"));
    assert_eq!(after("install nowhere-near"), "");
}

#[test]
fn links_and_sizes_are_shown_before_anything_is_changed() {
    let world = World::new();
    let bin = world.prefix().join("bin");
    let program = world.prefix().join("Cellar/app/1/bin/app");
    std::fs::write(&program, "x".repeat(3000)).unwrap();
    let place = bin.join("app").display().to_string();
    let would = format!("Would link:, {place}");
    assert_eq!(world.brew("link -n app"), would);
    assert!(!bin.join("app").exists());
    // What is not of a package is in the way, and is not touched.
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("app"), "mine").unwrap();
    let way = format!("In the way (`--overwrite` replaces it):, {place}");
    assert_eq!(world.brew("link --dry-run app"), way);
    let replaced = format!("Would remove:, {place}");
    assert_eq!(world.brew("link --dry-run --overwrite app"), replaced);
    // The command that settles it is told.
    let [_, said] = world.said("link app", 1);
    assert!(said.contains("`ferro brew link --overwrite app`"), "{said}");
    assert_eq!(std::fs::read(bin.join("app")).unwrap(), b"mine");
    std::fs::remove_file(bin.join("app")).unwrap();

    world.brew("link app");
    assert_eq!(world.brew("link -n app"), "app is linked already.");
    assert_eq!(world.brew("unlink --dry-run app"), replaced);
    assert!(bin.join("app").exists());
    world.brew("unlink app");
    assert!(!bin.join("app").exists());
    assert_eq!(world.brew("unlink -n app"), "app is unlinked already.");

    let said = world.brew("info");
    assert!(said.starts_with("6 kegs, "), "{said}");
    // Under the name of `brew`, by its words.
    let brew = |asked: &str| world.called(Some("1"), asked, 0)[0].clone();
    let said = brew("info");
    assert!(
        said.starts_with("5 kegs, ") && said.contains(" files, "),
        "{said}"
    );
    let said = brew("info --sizes base app");
    let rows: Vec<&str> = said.lines().map(|l| l.split(' ').next().unwrap()).collect();
    assert_eq!(rows, ["==>", "app", "base", "Total"], "{said}");
    assert_eq!(brew("list --multiple"), "old 1 2\n");
    let said = brew("deps --installed");
    let app = said.lines().find(|line| line.starts_with("app:"));
    assert_eq!(app, Some("app: base lib"), "{said}");
    let said = world.brew("info --sizes base app");
    let names: Vec<&str> = said
        .split(", ")
        .filter_map(|l| l.split(' ').next())
        .collect();
    assert_eq!(names, ["app", "base", "Total"], "{said}");
    let [said, _] = world.said("info --sizes --json", 0);
    let all: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(all["sizes"][0]["name"], "app");
    assert!(all["sizes"][0]["bytes"].as_u64().unwrap() >= 3000, "{all}");
    let named = all["sizes"].as_array().unwrap().iter();
    let mut named: Vec<&str> = named.map(|one| one["name"].as_str().unwrap()).collect();
    named.sort_unstable();
    assert!(
        named.contains(&"viewer") && named.contains(&"theirs"),
        "{all}"
    );
}

#[test]
fn the_places_of_an_application_are_chosen() {
    let world = World::new();
    let [_, err] = world.said("install -n --language=french suite", 2);
    assert!(err.contains("a language is written `fr`"), "{err}");
    let [_, err] = world.said("install -n --fontdir=fonts suite", 1);
    assert!(err.contains("fontdir"), "{err}");
    let options = "--fontdir=~/F --keyboard-layoutdir=/K --vst3-plugindir=/V --language=pt-BR,fr";
    world.said(&format!("install -n --yes {options} suite"), 0);
    let commands = world.brew("commands --include-aliases");
    assert!(
        commands.split(", ").any(|l| l == "rm") && commands.split(", ").any(|l| l == "uninstall")
    );
    assert!(!world.brew("commands").split(", ").any(|line| line == "rm"));
}

#[test]
fn the_files_of_the_settings_of_homebrew_are_read() {
    let world = World::new();
    let file = world.prefix().join("etc/homebrew/brew.env");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    world.said("install -n --yes suite", 0);
    let text = "# Of the school\nHOMEBREW_FORBIDDEN_CASKS=\"suite\"\nHOMEBREW_CURL_VERBOSE=1\n\
                HOMEBREW_BOTTLE_DOMAIN=https://me:secret@example.com/b\n";
    std::fs::write(&file, text).unwrap();
    let [_, err] = world.said("install -n --yes suite", 1);
    assert!(
        err.contains("HOMEBREW_FORBIDDEN_CASKS") && err.contains("brew.env"),
        "{err}"
    );
    let said = world.brew("status");
    assert!(said.contains("HOMEBREW_FORBIDDEN_CASKS=suite,"), "{said}");
    assert!(
        said.contains("HOMEBREW_CURL_VERBOSE=1  (for Homebrew only)"),
        "{said}"
    );
    assert!(!said.contains("secret"), "{said}");
    let [said, _] = world.said("status --json", 0);
    let said: Value = serde_json::from_str(&said).unwrap();
    let told = said["told"].as_array().unwrap();
    assert!(
        told.contains(&json!("HOMEBREW_FORBIDDEN_CASKS")),
        "{told:?}"
    );
}

/// The aliases are the files of Homebrew: each one reads those of the other.
#[test]
fn the_words_added_to_brew_go_on() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    let script = |path: PathBuf, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(path, PermissionsExt::from_mode(0o744)).unwrap();
    };
    let aliases = world.dir.path().join(".brew-aliases");
    // One that Homebrew wrote.
    let theirs = "#! /bin/sh\n# alias: brew say-it\n#:  * `say-it` [args...]\n\
                  #:    `brew say-it` is an alias for `echo said`\necho said $HOMEBREW_CELLAR $*\n";
    script(aliases.join("say_it"), theirs);
    assert_eq!(
        world.brew("alias"),
        "brew alias say-it='!echo said $HOMEBREW_CELLAR'"
    );
    let said = format!("said {} --json a", world.prefix().join("Cellar").display());
    assert_eq!(world.brew("say-it --json a"), said);
    // The commands of FERRO, and those of Homebrew alone, are not replaced.
    script(
        aliases.join("list"),
        "#! /bin/sh\n# alias: brew list\necho no\n",
    );
    assert!(world.brew("list").contains("app"));
    std::fs::remove_file(aliases.join("list")).unwrap();
    for taken in [
        "list=info",
        "up=info",
        "style=info",
        "say-it=info",
        "a/b=info",
        "-x",
    ] {
        let output = world.said(&format!("alias {taken}"), if taken == "-x" { 2 } else { 1 });
        assert!(!output[1].is_empty(), "{taken}");
    }

    std::fs::create_dir_all(world.prefix().join("bin")).unwrap();
    assert_eq!(world.brew("alias hey=!echo"), "");
    let file = std::fs::read_to_string(aliases.join("hey")).unwrap();
    assert!(file.starts_with("#! /"), "{file}");
    assert!(file.contains("\n# alias: brew hey\n"), "{file}");
    assert!(
        file.ends_with("is an alias for `echo`\necho $*\n"),
        "{file}"
    );
    assert_eq!(world.brew("hey you"), "you");
    let link = world.prefix().join("bin/brew-hey");
    assert_eq!(std::fs::read_link(&link).unwrap(), aliases.join("hey"));
    world.brew("alias twice=deps");
    assert_eq!(world.brew("alias twice"), "brew alias twice='deps'");
    let commands = world.brew("commands");
    assert!(
        commands.contains("hey, ") && commands.contains("say-it"),
        "{commands}"
    );
    // None goes when one is not an alias.
    world.said("unalias hey list", 1);
    world.brew("unalias hey twice");
    assert!(!link.exists() && !aliases.join("hey").exists());
    let [_, err] = world.said("hey", 2);
    assert!(err.contains("unrecognized subcommand 'hey'"), "{err}");
}

fn script(path: PathBuf, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    std::fs::set_permissions(path, PermissionsExt::from_mode(0o755)).unwrap();
}

#[test]
fn what_is_wanted_for_itself_can_be_changed() {
    let world = World::new();
    assert_eq!(world.brew("autoremove --dry-run").matches("old").count(), 1);
    let done = world.brew("tab --installed-on-request old viewer");
    assert!(
        done.contains("old") && done.contains("installed on request"),
        "{done}"
    );
    assert!(done.contains("installed on request already"), "{done}");
    assert!(!world.brew("autoremove --dry-run").contains("old"));
    world.brew("tab --no-installed-on-request old viewer");
    assert!(world.brew("autoremove --dry-run").contains("old"));
    let receipt = world
        .prefix()
        .join("Caskroom/viewer/.metadata/INSTALL_RECEIPT.json");
    let receipt: Value = serde_json::from_slice(&std::fs::read(receipt).unwrap()).unwrap();
    assert_eq!(receipt["installed_on_request"], false);
    assert_eq!(receipt["source"]["tap"], "homebrew/cask");
    world.said("tab old", 2);
    world.said("tab --installed-on-request other", 1);
}

#[test]
fn a_command_is_run_with_the_packages_it_takes() {
    let world = World::new();
    let bin = |name: &str| world.prefix().join("Cellar").join(name).join("1/bin");
    // Neither is linked in the prefix.
    script(bin("lib").join("tool"), "#!/bin/sh\necho lib $*\n");
    script(bin("base").join("tool"), "#!/bin/sh\necho base $*\n");
    script(
        bin("app").join("app"),
        "#!/bin/sh\ntool --in \"$@\"; exit 7\n",
    );
    // What the package needs is found too, the nearest first.
    let [out, _] = world.said("exec app --json -- a", 7);
    assert_eq!(out, "lib --in --json -- a\n");
    let [out, _] = world.said("x --formulae=base,app -- app", 7);
    assert_eq!(out, "base --in\n");
    let [out, _] = world.said("exec --formulae app tool", 0);
    assert_eq!(out, "lib\n");
    for (asked, why) in [
        (
            "exec none-such",
            "no package of Homebrew has the command none-such",
        ),
        ("exec ./app", "say which packages a script takes"),
        ("exec --formulae=app, app", "the name of a package is empty"),
        ("exec --formulae=base app", "`app` is not in base"),
        ("exec --sandbox=. app", "with other packages"),
    ] {
        let [_, err] = world.said(asked, 1);
        assert!(err.contains(why), "{asked}: {err}");
    }
    // Its download fails here: the command is not run, and its output has nothing of it.
    let [out, err] = world.said("exec oo", 1);
    assert_eq!(out, "");
    assert!(err.contains("Installing other, for `oo`."), "{err}");
    assert!(err.contains("other could not be installed"), "{err}");
}

#[test]
fn a_shell_says_which_package_has_a_command_that_is_not_there() {
    let world = World::new();
    assert_eq!(
        world.brew("which-formula --explain oo"),
        "`oo` is not installed. To install it:,   ferro install other"
    );
    // The package that is here has it: it is only not found.
    assert_eq!(world.said("which-formula --explain old", 1), ["", ""]);
    assert_eq!(world.said("which-formula --explain nothing", 1)[0], "");
    let [_, err] = world.said("command-not-found-init tcsh", 1);
    assert!(err.contains("bash, zsh and fish"), "{err}");
    let fish = world.said("command-not-found-init fish", 0)[0].clone();
    assert!(
        fish.contains("ferro brew which-formula --explain"),
        "{fish}"
    );

    let handler = world.said("command-not-found-init bash", 0)[0].clone();
    // In a pipe, as here, it only says what the shell would, and asks nobody.
    let shell = |command: &str| {
        let text = format!("ferro() {{ echo asked; }}\n{handler}\n{command} -x; echo $?\n");
        let said = Command::new("bash").args(["-c", &text]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&said.stdout), "127\n");
        String::from_utf8_lossy(&said.stderr).into_owned()
    };
    let expected = "none-such: command not found\n";
    assert_eq!(shell("command_not_found_handle none-such"), expected);
    // The bash of macOS, 3.2, does not know this function: it says it itself, with the line.
    let mut version = Command::new("bash");
    let version = version.args(["-c", "echo $BASH_VERSINFO"]).output();
    let version = version.unwrap().stdout;
    let version: u32 = String::from_utf8_lossy(&version).trim().parse().unwrap();
    let said = shell("none-such");
    match version {
        4.. => assert_eq!(said, expected),
        _ => assert!(said.ends_with(expected), "{said}"),
    }
}

#[test]
fn the_tools_of_versions_find_those_of_homebrew() {
    let world = World::new();
    let set = |version: &str| {
        world.keg("python@3.13", version, json!({}));
        let bin = world
            .prefix()
            .join("Cellar/python@3.13")
            .join(version)
            .join("bin");
        script(bin.join("python3.13"), "#!/bin/sh\necho 3.13\n");
        bin
    };
    let old = set("3.13.1");
    let bin = set("3.13.3_1");
    let versions = world.dir.path().join(".pyenv/versions");
    // One that pyenv installed stays.
    std::fs::create_dir_all(versions.join("3.13.2")).unwrap();
    let gone = world.prefix().join("Cellar/python@3.9/3.9.1");
    std::os::unix::fs::symlink(gone, versions.join("3.9.1")).unwrap();
    std::os::unix::fs::symlink("/nowhere", versions.join("mine")).unwrap();
    world.brew("pyenv-sync");
    let leads = |version: &str| std::fs::read_link(versions.join(version)).ok();
    assert_eq!(leads("3.13.0").as_deref(), bin.parent());
    assert_eq!(leads("3.13.1").as_deref(), old.parent());
    assert_eq!(leads("3.13.2"), None);
    assert_eq!(leads("3.13.3").as_deref(), bin.parent());
    assert_eq!(leads("3.9.1"), None);
    assert!(leads("mine").is_some());
    let ran = Command::new(versions.join("3.13.3/bin/python3"))
        .output()
        .unwrap();
    assert_eq!(ran.stdout, b"3.13\n");
    // Twice is as once.
    world.brew("pyenv-sync");
    assert_eq!(leads("3.13.3").as_deref(), bin.parent());
    let [_, err] = world.said("nodenv-sync", 0);
    assert!(err.contains("No version of node is installed."), "{err}");
}

#[test]
fn tab_proposes_the_packages_that_can_come_there() {
    let world = World::new();
    world.keg("app", "1.0", json!({}));
    world.brew("alias mine=list");
    assert_eq!(world.brew("complete-words install su"), "suite");
    assert_eq!(world.brew("complete-words uninstall su"), "");
    assert_eq!(world.brew("complete-words uninstall ap"), "app");
    assert_eq!(world.brew("complete-words uninstall --cask ap"), "");
    assert_eq!(world.brew("complete-words upgrade --formula ap"), "app");
    assert_eq!(world.brew("complete-words min"), "mine");
}

/// What Ansible, Salt and topgrade ask before they do anything, and what they look for.
#[test]
fn programs_that_call_brew_have_the_answers_they_wait_for() {
    let world = World::new();
    let brew = |args: &str, code: i32| world.called(Some("1"), args, code);
    let read = |args: &str| -> Value { serde_json::from_str(&brew(args, 0)[0]).unwrap() };
    brew("update", 0);
    assert_eq!(brew("update", 0)[0], "Already up-to-date.\n");
    // Whatever is printed is a change.
    world.keg("base", "1.0", json!({}));
    let [out, err] = brew("upgrade base", 0);
    assert_eq!(out, "", "{err}");
    assert!(world.brew("upgrade base").contains("up to date"));

    // A source that is not here has a place too, where there is nothing.
    let place = brew("--repository Buo/homebrew-cask-upgrade", 0)[0].clone();
    assert!(place.ends_with("/Library/Taps/buo/homebrew-cask-upgrade\n"));
    assert!(!std::path::Path::new(place.trim()).exists());
    let taps = brew("--taps", 0)[0].clone();
    assert_eq!(
        taps.trim(),
        place.trim().trim_end_matches("/buo/homebrew-cask-upgrade")
    );
    for wrong in ["buo", "buo/", "a/b/c", "a/.."] {
        brew(&format!("--repository {wrong}"), 1);
    }
    let tap = &read("tap-info --json=v1 acme/tools")[0];
    assert_eq!(
        [&tap["name"], &tap["user"], &tap["repo"]],
        ["acme/tools", "acme", "tools"]
    );
    assert_eq!([&tap["installed"], &tap["official"]], [false, false]);
    assert_eq!(read("tap-info --json=v1 --installed"), json!([]));
    assert_eq!(read("tap-info --json homebrew/core")[0]["official"], true);
    brew("tap homebrew/cask", 0);
    let [_, err] = brew("tap acme/tools https://example.com/tools", 1);
    assert!(err.contains("is not on GitHub"), "{err}");

    assert_eq!(read("trust --json=v1 --tap"), json!([]));
    assert_eq!(read("trust --json=v1")["formulae"], json!([]));
    let [out, _] = brew("trust acme/tools", 0);
    assert!(out.contains("Nothing to trust in acme/tools"), "{out}");
    let [_, err] = brew("trust --command acme/tools/x", 1);
    assert!(err.contains("runs no command"), "{err}");

    // One that never runs in the background is not an error for whoever asks if it does.
    let service = &read("services info app --json")[0];
    assert_eq!([&service["running"], &service["loaded"]], [false, false]);
    // An error is read by a person.
    let [_, err] = brew("info --json=v2 no-such", 1);
    assert!(err.starts_with("Error: "), "{err}");
}

/// One that cannot be removed is told, once those that could be are shown; and it is an error.
#[test]
fn an_application_that_stays_does_not_hide_those_that_went() {
    let world = World::new();
    for token in ["alpha", "beta"] {
        world.cask(token, &[]);
    }
    let receipt = world
        .prefix()
        .join("Caskroom/alpha/.metadata/INSTALL_RECEIPT.json");
    let mut said: Value = serde_json::from_slice(&std::fs::read(&receipt).unwrap()).unwrap();
    said["uninstall_artifacts"] =
        json!([{ "uninstall": [{ "script": { "executable": "/usr/bin/false" } }] }]);
    std::fs::write(&receipt, said.to_string()).unwrap();
    let [out, error] = world.said("uninstall --yes alpha beta", 1);
    assert!(out.contains("beta") && !out.contains("alpha 3"), "{out}");
    assert!(error.contains("alpha was not removed: "), "{error}");
    assert!(error.contains("removed all the same: beta"), "{error}");
    let there = |token: &str| world.prefix().join("Caskroom").join(token).exists();
    assert!(there("alpha") && !there("beta"));
}

#[test]
fn an_application_is_held_at_its_version() {
    let world = World::new();
    let record = world.prefix().join("var/homebrew/pinned_casks/viewer");
    assert!(world.brew("pin --cask viewer").contains("3 pinned"));
    // As Homebrew writes it, which holds it too.
    let leads = std::fs::read_link(&record).unwrap();
    assert_eq!(leads.to_str(), Some("../../../Caskroom/viewer/3"));
    assert_eq!(world.brew("list --pinned"), "viewer");
    let [_, err] = world.said("uninstall --cask viewer", 1);
    assert!(err.contains("viewer is kept at version 3"), "{err}");
    // With a package, in one answer.
    let pinned = world.brew("pin app viewer --json").replace(", ", "");
    let pinned: Value = serde_json::from_str(&pinned).unwrap();
    assert_eq!([&pinned[0]["name"], &pinned[1]["name"]], ["app", "viewer"]);
    world.brew("unpin app viewer");
    assert!(!record.exists() && record.symlink_metadata().is_err());
    assert_eq!(world.brew("list --pinned"), "");
    let [_, err] = world.said("pin --cask suite", 1);
    assert!(err.contains("suite is not installed"), "{err}");

    // `--force` removes it all the same, as Homebrew does.
    world.brew("pin --cask viewer");
    world.said("uninstall --cask --dry-run --force viewer", 0);
    assert!(record.symlink_metadata().is_ok());
    world.said("uninstall --cask --force --yes viewer", 0);
    assert!(record.symlink_metadata().is_err());
    assert_eq!(world.brew("list --cask"), "");
}

/// Raycast shows what would be done from these lines.
#[test]
fn what_would_be_done_is_said_as_homebrew_does() {
    let world = World::new();
    let brew = |args: &str| world.called(Some("1"), args, 0)[0].clone();
    let other = brew("install --dry-run other");
    assert_eq!(other, "==> Would install 1 formula:\nother 1\n");
    // Under its own name, FERRO has its own words.
    assert!(
        world
            .brew("install --dry-run other")
            .contains("Dry run: 1 package")
    );
    let gone = |name: &str| std::fs::remove_dir_all(world.prefix().join("Cellar").join(name));
    gone("lib").unwrap();
    gone("base").unwrap();
    let other = brew("install --dry-run other");
    let needs = "==> Would install 2 dependencies for other:\nbase  1\nlib   1\n";
    assert_eq!(
        other,
        format!("==> Would install 1 formula:\nother 1\n{needs}")
    );

    let config = Command::new(env!("CARGO_BIN_EXE_ferro"))
        .args(["brew", "config"])
        .env("FERRO_AS_BREW", "1")
        .env("FERRO_HOME", world.home())
        .env("HOME", world.dir.path())
        .env("HOMEBREW_CASK_OPTS", "--appdir=~/Apps --fontdir=/x")
        .output()
        .unwrap();
    let config = String::from_utf8_lossy(&config.stdout).into_owned();
    let prefix = format!("HOMEBREW_PREFIX: {}", world.prefix().display());
    let opts = r#"HOMEBREW_CASK_OPTS: ["--appdir=~/Apps", "--fontdir=/x"]"#;
    for line in ["HOMEBREW_VERSION: 7.0.0", &prefix, opts] {
        assert!(config.lines().any(|one| one == line), "{line}: {config}");
    }
}

/// Cork, Applite and WailBrew look for these words.
#[test]
fn applications_that_call_brew_find_the_words_they_look_for() {
    let world = World::new();
    let brew = |args: &str, code: i32| world.called(Some("1"), args, code);
    let [_, err] = brew("nothere", 1);
    assert_eq!(err, "Error: Unknown command: brew nothere\n");
    let [_, err] = brew("services nothere", 1);
    assert!(err.starts_with("Error: unrecognized subcommand"), "{err}");
    brew("--help", 0);

    // Who needs it is between `required by` and `, which`.
    let lib = world.prefix().join("Cellar/lib/1");
    let [_, err] = brew("uninstall lib", 1);
    let expected = format!(
        "Error: Refusing to uninstall {}\nbecause it is required by app, which is currently \
         installed.\nYou can override this and force removal with:\n  brew uninstall \
         --ignore-dependencies lib\n",
        lib.display()
    );
    assert_eq!(err, expected);
    let [_, err] = world.said("uninstall lib", 1);
    assert!(err.starts_with("error: lib is needed by app"), "{err}");

    let [out, _] = brew("autoremove --dry-run", 0);
    assert_eq!(out, "==> Would autoremove 1 unneeded formula:\nold\n");
    let [out, _] = brew("autoremove", 0);
    assert!(out.starts_with("==> Autoremoving 1 unneeded formula:\nold\n"));
    assert_eq!(brew("autoremove", 0)[0], "");

    // What it would free, then what it has.
    let old = world.prefix().join("Cellar/base/0.9");
    world.keg("base", "0.9", json!({}));
    std::fs::write(old.join("bin/base"), "x".repeat(1_500_000)).unwrap();
    world.keg("base", "1", json!({}));
    let [out, _] = brew("cleanup --dry-run", 0);
    let line = format!("Would remove: {} (2 files, 1.5MB)\n", old.display());
    let sum = "==> This operation would free approximately 1.5MB of disk space.\n";
    assert_eq!(out, line + sum);
    assert!(old.exists());
    let [out, _] = brew("cleanup --prune=all", 0);
    assert!(
        out.contains("has freed approximately 1.5MB of disk space"),
        "{out}"
    );
    assert!(!old.exists());

    let [out, _] = brew("untrust --tap acme/tools", 0);
    assert_eq!(out, "Not trusted tap: acme/tools\n");
    let [out, _] = brew("untrust homebrew/cask", 0);
    assert_eq!(out, "Official tap homebrew/cask is always trusted.\n");
    let [out, _] = brew("untrust", 0);
    assert!(out.starts_with("No untrusted taps"), "{out}");
    let [out, _] = brew("tap-info --json=v1 homebrew/core acme/tools", 0);
    let taps: Value = serde_json::from_str(&out).unwrap();
    assert_eq!([&taps[0]["trusted"], &taps[1]["trusted"]], [true, false]);

    // Only what is to be looked at, on the standard error, and it fails.
    let [out, err] = brew("doctor", 1);
    assert!(out.is_empty(), "{out}");
    let unlinked = "Warning: unlinked: their commands are not in the prefix: app, base, lib\n";
    assert!(err.starts_with(unlinked), "{err}");
    let [out, _] = brew("doctor check_access_directories check_user_path_1", 0);
    assert_eq!(out, "Your system is ready to brew.\n");
    let [out, _] = brew("doctor --json check_for_unlinked_but_not_keg_only", 1);
    let said: Value = serde_json::from_str(&out).unwrap();
    let (finding, tier) = (&said["findings"][0], &said["tier"]);
    assert_eq!(
        (said["findings"].as_array().unwrap().len(), tier),
        (1, &json!(1))
    );
    let command = finding["remediation"]["commands"][0].as_str().unwrap();
    assert_eq!(command, "ferro brew link app base lib");
    let [out, _] = brew("doctor --json check_access_directories", 0);
    let said: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(said, json!({ "tier": 1, "findings": [] }));
    let [out, _] = brew("doctor --list-checks", 0);
    assert!(out.contains("check_links\n") && !out.contains(' '), "{out}");
    let [_, err] = brew("doctor check_nothing", 1);
    assert!(err.contains("Unknown check 'check_nothing'"), "{err}");
}

/// An option that was not chosen, as Cork gives it.
#[test]
fn brew_upgrades_all_for_an_empty_name() {
    let world = World::new();
    let upgrade = |brew: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(["brew", "upgrade", "--dry-run", ""])
            .env("FERRO_HOME", world.home())
            .env("HOME", world.dir.path());
        if brew {
            command.env("FERRO_AS_BREW", "1");
        }
        command.output().unwrap().status.success()
    };
    assert!(upgrade(true) && !upgrade(false));
}

/// A script asks what uses a package that Homebrew no longer has: `brew` says so, and nothing
/// uses it.
#[test]
fn as_brew_nothing_uses_what_is_not_known() {
    let world = World::new();
    let uses = |brew: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(["brew", "uses", "gone"])
            .env("FERRO_HOME", world.home())
            .env("HOME", world.dir.path());
        if brew {
            command.env("FERRO_AS_BREW", "1");
        }
        let output = command.output().unwrap();
        assert!(output.stdout.is_empty(), "{output:?}");
        let said = String::from_utf8(output.stderr).unwrap();
        assert!(said.contains("gone"), "{said}");
        output.status.success()
    };
    assert!(uses(true) && !uses(false));
}

/// `HOMEBREW_NO_COLOR` is followed by both names, `HOMEBREW_COLOR` for those who call `brew`:
/// it colors what goes to a pipe too.
#[test]
fn the_colors_are_those_that_homebrew_was_told() {
    let world = World::new();
    let colored = |brew: bool, told: &[(&str, &str)]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ferro"));
        command
            .args(["brew", "config"])
            .env("FERRO_HOME", world.home())
            .env("HOME", world.dir.path())
            .env_remove("NO_COLOR")
            .env_remove("HOMEBREW_NO_COLOR")
            .envs(told.iter().copied());
        if brew {
            command.env("FERRO_AS_BREW", "1");
        }
        let output = command.output().unwrap();
        assert!(output.status.success());
        String::from_utf8_lossy(&output.stdout).contains('\x1b')
    };
    let color = ("HOMEBREW_COLOR", "1");
    assert!(colored(true, &[color]));
    assert!(!colored(true, &[]) && !colored(false, &[color]));
    assert!(!colored(true, &[color, ("HOMEBREW_NO_COLOR", "1")]));
    assert!(!colored(true, &[color, ("NO_COLOR", "1")]));
}

#[test]
fn pages_are_shown_or_opened_and_commands_are_known() {
    let world = World::new();
    // `ferro brew` writes the addresses, and opens nothing.
    assert_eq!(world.brew("docs"), "https://docs.brew.sh");
    assert_eq!(world.brew("home"), "https://brew.sh");
    assert_eq!(world.brew("source"), "https://github.com/Homebrew/brew");
    assert_eq!(world.brew("options app"), "");
    world.said("options nope", 1);
    let opened = |args: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_ferro"))
            .args(["brew", args])
            .env("FERRO_AS_BREW", "1")
            .env("FERRO_HOME", world.home())
            .env("HOME", world.dir.path())
            .env("HOMEBREW_BROWSER", "echo")
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(opened("docs"), "https://docs.brew.sh\n");
    assert_eq!(opened("home"), "https://brew.sh\n");

    let program = std::fs::canonicalize(env!("CARGO_BIN_EXE_ferro")).unwrap();
    for known in ["services", "command-not-found-init", "dr", "update-reset"] {
        let [out, _] = world.said(&format!("command {known}"), 0);
        assert_eq!(
            std::fs::canonicalize(out.trim_end()).unwrap(),
            program,
            "{known}"
        );
    }
    for unknown in ["nothere", "livecheck"] {
        let [_, err] = world.said(&format!("command {unknown}"), 1);
        assert!(
            err.contains(&format!("Unknown command: brew {unknown}")),
            "{err}"
        );
    }
    let [out, _] = world.said("migrate -n app viewer", 0);
    assert!(!out.contains("would"), "{out}");
    world.said("migrate nope", 1);
}
