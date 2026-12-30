use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::time::Instant;

use ferro_testkit::{Entry, TempDir, tar_gz, zip};
use serde_json::json;

use super::*;

type Reply = Box<dyn Fn(&Call) -> Option<Answer>>;

/// A Mac that does what little it can, and remembers what it was asked.
struct Mac {
    calls: RefCell<Vec<Call>>,
    reply: Reply,
    /// When it is, for who asks.
    begun: Instant,
    /// Whether what is asked to close takes all the time it is given.
    silent: Cell<bool>,
}

fn is_quit(call: &Call) -> bool {
    let mut args = call.args.iter().map(|a| a.to_string_lossy());
    args.any(|arg| arg.contains("app.quit()"))
}

impl std::fmt::Debug for Mac {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Mac")
    }
}

fn says(stdout: &str) -> Option<Answer> {
    Some(Answer {
        success: true,
        stdout: stdout.to_owned(),
        stderr: String::new(),
    })
}

fn fails(stdout: &str) -> Option<Answer> {
    Some(Answer {
        success: false,
        stdout: stdout.to_owned(),
        stderr: "no".to_owned(),
    })
}

impl Mac {
    fn new(reply: impl Fn(&Call) -> Option<Answer> + 'static) -> Mac {
        Mac {
            calls: RefCell::default(),
            reply: Box::new(reply),
            begun: Instant::now(),
            silent: Cell::default(),
        }
    }

    /// The commands that were run with a program.
    fn ran(&self, program: &str) -> Vec<String> {
        let calls = self.calls.borrow();
        let own = calls.iter().filter(|call| call.program.ends_with(program));
        own.map(Call::shown).collect()
    }
}

impl Runner for Mac {
    fn run(&self, call: &Call) -> std::io::Result<Answer> {
        self.calls.borrow_mut().push(call.clone());
        if let Some(answer) = (self.reply)(call) {
            return Ok(answer);
        }
        let args: Vec<&Path> = call.args.iter().map(Path::new).collect();
        let name = call.program.file_name().unwrap().to_str().unwrap();
        Ok(match (name, args.as_slice()) {
            ("ditto", [x, k, archive, to]) if *x == Path::new("-x") && *k == Path::new("-k") => {
                let format = ferro_model::ArchiveFormat::Zip;
                ferro_archive::extract(archive, format, to, &ferro_archive::Options::default())
                    .unwrap();
                says("").unwrap()
            }
            ("ditto", [from, to]) => {
                crate::fs::copy_all(from, to)?;
                says("").unwrap()
            }
            ("xargs" | "true", _) => says("").unwrap(),
            _ => fails("").unwrap(),
        })
    }

    fn now(&self) -> Instant {
        // Each request to close that is not answered lasts as long as it may.
        let calls = self.calls.borrow();
        let asked = calls.iter().filter(|call| is_quit(call));
        let spent: Duration = asked.filter_map(|call| call.limit).sum();
        self.begun
            + if self.silent.get() {
                spent
            } else {
                Duration::ZERO
            }
    }

    fn wait(&self, _: Duration) {}
}

/// A machine: a home, a prefix, a place for applications.
struct World {
    dir: TempDir,
    prefix: Prefix,
    home: PathBuf,
    places: Places,
    linux: bool,
    mac: Mac,
    library: PathBuf,
    administrator: bool,
    leave_open: bool,
    no_commands: bool,
    zap: bool,
    vendor_programs: bool,
}

impl World {
    fn new(linux: bool) -> World {
        World::with(linux, |_| None)
    }

    fn with(linux: bool, reply: impl Fn(&Call) -> Option<Answer> + 'static) -> World {
        let dir = TempDir::new("caskroom");
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let prefix = Prefix::new(&dir.path().join("brew"));
        prefix.prepare().unwrap();
        let apps = dir.path().join("Applications");
        fs::create_dir(&apps).unwrap();
        let places =
            Places::new(&home, linux, None).options(&format!("--appdir={}", apps.display()));
        let library = dir.path().join("Library");
        World {
            dir,
            prefix,
            home,
            places,
            linux,
            mac: Mac::new(reply),
            library,
            administrator: false,
            leave_open: false,
            no_commands: false,
            zap: false,
            vendor_programs: false,
        }
    }

    fn context(&self) -> Context<'_> {
        Context {
            prefix: &self.prefix,
            places: &self.places,
            home: &self.home,
            user: "ada",
            linux: self.linux,
            library: &self.library,
            runner: &self.mac,
            administrator: self.administrator,
            vendor_programs: self.vendor_programs,
            leave_open: self.leave_open,
            no_commands: self.no_commands,
            zap: self.zap,
            host: Some("com.example.terminal"),
        }
    }

    fn path(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn download(&self, bytes: &[u8]) -> PathBuf {
        let path = self.path("download");
        fs::write(&path, bytes).unwrap();
        path
    }

    fn install(&self, order: &Order<'_>, bytes: &[u8]) -> Result<Done, BrewError> {
        let archive = self.download(bytes);
        let context = self.context();
        check(&context, order)?;
        self.told(self.runs(order), || {
            install(&context, order, stage(&context, order, &archive)?)
        })
    }

    fn upgrade(&self, order: &Order<'_>, bytes: &[u8]) -> Result<Done, BrewError> {
        let archive = self.download(bytes);
        let context = self.context();
        self.told(self.runs(order), || {
            upgrade(&context, order, stage(&context, order, &archive)?)
        })
    }

    fn uninstall(&self, token: &str) -> Result<Done, BrewError> {
        let cask = installed(&self.prefix, token).unwrap();
        self.told(self.removal(&cask), || uninstall(&self.context(), &cask))
    }

    /// What the user is told that installing `order` runs.
    fn runs(&self, order: &Order<'_>) -> Vec<String> {
        self.unseen(|| {
            let (before, new) = foresee(&self.context(), order);
            [before.commands(), new.commands()].concat()
        })
    }

    fn removal(&self, cask: &Cask) -> Vec<String> {
        self.unseen(|| foresee_removal(&self.context(), cask).commands())
    }

    /// Without what it asks the system.
    fn unseen<T>(&self, work: impl FnOnce() -> T) -> T {
        let before = self.mac.calls.borrow().len();
        let done = work();
        self.mac.calls.borrow_mut().truncate(before);
        done
    }

    /// Does `work`, that must not run a program of a vendor, nor anything as the
    /// administrator, that `told` does not have.
    fn told(
        &self,
        told: Vec<String>,
        work: impl FnOnce() -> Result<Done, BrewError>,
    ) -> Result<Done, BrewError> {
        let before = self.mac.calls.borrow().len();
        let done = work();
        // A failure is undone, which is not told before.
        let Ok(done) = done else { return done };
        let whole = told;
        let told: Vec<&str> = whole
            .iter()
            .filter_map(|line| line.split("   #").next())
            .collect();
        let aside = self.prefix.staging();
        for call in &self.mac.calls.borrow()[before..] {
            let of_a_vendor = call.program.starts_with(self.dir.path());
            // One that writes its completions is given nothing of the user's.
            let of_a_vendor = of_a_vendor && !call.clean;
            if !(call.root || of_a_vendor) || call.program == Path::new("/usr/bin/true") {
                continue;
            }
            let mut call = call.clone();
            for arg in &mut call.args {
                let path = Path::new(arg);
                if path.ends_with("choices.xml") {
                    *arg = "choices.xml".into();
                } else if path.starts_with(&aside) {
                    *arg = aside.clone().into();
                }
            }
            let mut line = self.context().line(&call);
            // What is given too many paths to be read says how many.
            let count = call.input.iter().filter(|byte| **byte == 0).count();
            call.input.clear();
            let short = format!("{}   # given {count} paths", self.context().line(&call));
            if whole.iter().any(|told| told.starts_with(&short)) {
                line = self.context().line(&call);
            }
            assert!(told.contains(&&*line), "{line}\nis not among {told:#?}");
        }
        for left in &done.remaining {
            assert!(told.contains(&&**left), "{left}\nis not among {told:#?}");
        }
        Ok(done)
    }

    /// Everything but what was downloaded: paths, links, and contents.
    fn state(&self) -> BTreeMap<String, String> {
        let mut state = BTreeMap::new();
        let mut left = vec![self.dir.path().to_path_buf()];
        while let Some(path) = left.pop() {
            let name = path.strip_prefix(self.dir.path()).unwrap();
            let meta = path.symlink_metadata().unwrap();
            let what = if meta.is_symlink() {
                format!("-> {}", fs::read_link(&path).unwrap().display())
            } else if meta.is_dir() {
                left.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
                "/".to_owned()
            } else {
                String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned()
            };
            let kept = [Path::new("download"), Path::new("brew/Cellar/.ferro")];
            if !kept.contains(&name) {
                state.insert(name.display().to_string(), what);
            }
        }
        state
    }
}

const NOW: Duration = Duration::from_millis(1_766_485_285_048);

fn order<'a>(token: &'a str, version: &'a str, artifacts: &'a [Value]) -> Order<'a> {
    Order {
        token,
        version,
        artifacts,
        file_name: "download",
        tap: "homebrew/cask",
        homebrew_version: "5.0.0",
        on_request: true,
        arch: "arm64",
        now: NOW,
        ..Order::default()
    }
}

fn tool(version: &str) -> Vec<u8> {
    zip(&[
        Entry::file("tool-1/bin/tool", &format!("tool {version}")),
        Entry::file("tool-1/tool.1", "page"),
        Entry::file("tool-1/tool.bash-completion", "complete"),
        Entry::file("tool-1/tool.zsh", "compdef"),
    ])
}

fn tool_artifacts() -> Vec<Value> {
    vec![
        json!({"binary": ["tool-1/bin/tool"], "target": "$HOMEBREW_PREFIX/bin/tool"}),
        json!({"manpage": ["tool-1/tool.1"]}),
        json!({"bash_completion": ["tool-1/tool.bash-completion"]}),
        json!({"zsh_completion": ["tool-1/tool.zsh"]}),
        json!({"zap": [{"trash": "~/.tool"}]}),
    ]
}

#[test]
fn commands_are_linked_and_written_as_homebrew_does() {
    let world = World::new(true);
    let before = world.state();
    let artifacts = tool_artifacts();
    let formulas = [("jq".to_owned(), "1.8.1_2".to_owned(), true)];
    let order = Order {
        formulas: &formulas,
        ..order("tool", "1.0", &artifacts)
    };
    let done = world.install(&order, &tool("1")).unwrap();
    assert_eq!(done, Done::default());

    let staged = world.path("brew/Caskroom/tool/1.0");
    for (link, source) in [
        ("bin/tool", "bin/tool"),
        ("share/man/man1/tool.1", "tool.1"),
        ("etc/bash_completion.d/tool", "tool.bash-completion"),
        ("share/zsh/site-functions/_tool", "tool.zsh"),
    ] {
        let link = world.path("brew").join(link);
        assert_eq!(
            fs::read_link(link).unwrap(),
            staged.join("tool-1").join(source)
        );
    }
    assert!(crate::fs::is_executable(&world.path("brew/bin/tool")));

    let metadata = world.path("brew/Caskroom/tool/.metadata");
    let read = |path: &str| fs::read_to_string(metadata.join(path)).unwrap();
    assert_eq!(read("1.0/20251223102125.048/Casks/tool.json"), "{}");
    assert_eq!(
        read("INSTALL_RECEIPT.json"),
        r#"{
  "homebrew_version": "5.0.0",
  "loaded_from_api": true,
  "loaded_from_internal_api": false,
  "uninstall_flight_blocks": false,
  "installed_on_request": true,
  "time": 1766485285,
  "runtime_dependencies": {
    "formula": [
      {
        "full_name": "jq",
        "version": "1.8.1",
        "revision": 2,
        "pkg_version": "1.8.1_2",
        "declared_directly": true
      }
    ]
  },
  "source": {
    "tap": "homebrew/cask",
    "tap_git_head": null,
    "version": "1.0",
    "path": null
  },
  "arch": "arm64",
  "uninstall_artifacts": [
    {
      "binary": [
        "tool-1/bin/tool"
      ]
    },
    {
      "manpage": [
        "tool-1/tool.1"
      ]
    },
    {
      "bash_completion": [
        "tool-1/tool.bash-completion"
      ]
    },
    {
      "zsh_completion": [
        "tool-1/tool.zsh"
      ]
    },
    {
      "zap": [
        {
          "trash": "~/.tool"
        }
      ]
    }
  ],
  "built_on": null
}"#
    );
    let home = world.home.display();
    let apps = world.path("Applications");
    assert_eq!(
        read("config.json"),
        format!(
            "{{\"default\":{{\"languages\":[],\"vst_plugindir\":\"{home}/.vst\",\
             \"vst3_plugindir\":\"{home}/.vst3\",\"fontdir\":\"{home}/.local/share/fonts\",\
             \"appdir\":\"{home}/.config/apps\",\"appimagedir\":\"{home}/Applications\"}},\
             \"env\":{{\"appdir\":\"{}\"}},\"explicit\":{{}}}}",
            apps.display()
        )
    );

    let cask = installed(&world.prefix, "tool").unwrap();
    assert_eq!(cask.version.as_deref(), Some("1.0"));
    assert_eq!(cask.dependencies, ["jq"]);
    assert!(matches!(
        world.install(&order, &tool("1")),
        Err(BrewError::Occupied { .. } | BrewError::Refused(_))
    ));

    assert_eq!(
        world.uninstall("tool").unwrap().previous.as_deref(),
        Some("1.0")
    );
    assert!(installed(&world.prefix, "tool").is_none());
    let mut after = world.state();
    // The directories of the prefix stay.
    after.retain(|path, what| before.contains_key(path) || what != "/");
    assert_eq!(after, before);
}

/// As a Homebrew that was stopped leaves them: the receipt comes last.
#[test]
fn what_was_left_halfway_is_made_whole() {
    let is_own = |call: &Call| call.program.ends_with("bin/tool");
    let mut world = World::with(true, move |call| is_own(call).then(|| says("")).flatten());
    world.vendor_programs = true;
    let empty = world.state();
    let mut artifacts = tool_artifacts();
    artifacts.push(json!({"uninstall": [{"script": {"executable": "tool-1/bin/tool"}}]}));
    let whole = order("tool", "2.0", &artifacts);
    world.install(&whole, &tool("2")).unwrap();
    assert!(!installed(&world.prefix, "tool").unwrap().halfway);
    let room = world.path("brew/Caskroom/tool");
    let receipt = room.join(".metadata/INSTALL_RECEIPT.json");
    let stamped = fs::read_dir(room.join(".metadata/2.0")).unwrap().next();
    let saved = stamped.unwrap().unwrap().path().join("Casks/tool.json");
    let good = world.state();
    let written = fs::read_to_string(&receipt).unwrap();

    // Before its receipt. What it removes is told before, as for any other.
    fs::remove_file(&receipt).unwrap();
    fs::write(&saved, "{}").unwrap();
    let cask = installed(&world.prefix, "tool").unwrap();
    assert!(cask.halfway && cask.artifacts.is_empty());
    assert!(
        world
            .runs(&whole)
            .iter()
            .any(|run| run.contains("tool-1/bin/tool"))
    );
    world.upgrade(&whole, &tool("2")).unwrap();
    assert_eq!(world.state(), good);

    // All of the definition, and no receipt: it is of an older Homebrew.
    fs::remove_file(&receipt).unwrap();
    let old = json!({"token": "tool", "artifacts": [{"binary": ["tool-1/bin/tool"]}]});
    fs::write(&saved, old.to_string()).unwrap();
    assert!(!installed(&world.prefix, "tool").unwrap().halfway);

    // In an upgrade: the receipt is the one of the version before, which was put aside.
    fs::write(&saved, "{}").unwrap();
    fs::write(&receipt, written.replace("\"2.0\"", "\"1.0\"")).unwrap();
    for aside in [
        "1.0.upgrading/tool-1",
        ".metadata/1.0.upgrading/20250101000000.000/Casks",
    ] {
        fs::create_dir_all(room.join(aside)).unwrap();
        fs::write(room.join(aside).join("tool.json"), "{}").unwrap();
    }
    assert!(installed(&world.prefix, "tool").unwrap().halfway);
    world.upgrade(&whole, &tool("2")).unwrap();
    assert_eq!(world.state(), good);

    // The directory of the next version was made, and nothing was written there.
    fs::create_dir_all(room.join(".metadata/3.0/20990101000000.000/Casks")).unwrap();
    let cask = installed(&world.prefix, "tool").unwrap();
    assert_eq!(
        (cask.version.as_deref(), cask.halfway),
        (Some("2.0"), false)
    );

    // Removed with what the catalog says of it.
    fs::remove_file(&receipt).unwrap();
    let mut cask = installed(&world.prefix, "tool").unwrap();
    complete(&world.context(), &mut cask, &artifacts);
    uninstall(&world.context(), &cask).unwrap();
    let mut left = world.state();
    left.retain(|path, what| empty.contains_key(path) || what != "/");
    assert_eq!(left, empty);
}

#[test]
fn an_upgrade_that_fails_puts_the_old_version_back() {
    let world = World::new(true);
    let artifacts = tool_artifacts();
    world
        .install(&order("tool", "1.0", &artifacts), &tool("1"))
        .unwrap();
    let before = world.state();

    let mut more = artifacts.clone();
    more.insert(1, json!({"binary": ["tool-1/bin/other"]}));
    let error = world
        .upgrade(&order("tool", "2.0", &more), &tool("2"))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "tool cannot be installed: the command `tool-1/bin/other` is not in what was downloaded"
    );
    assert_eq!(world.state(), before);

    // Who asked for it does not change, whatever the caller says.
    let next = Order {
        on_request: false,
        ..order("tool", "2.0", &artifacts)
    };
    let done = world.upgrade(&next, &tool("2")).unwrap();
    assert_eq!(done.previous.as_deref(), Some("1.0"));
    assert_eq!(
        fs::read_to_string(world.path("brew/bin/tool")).unwrap(),
        "tool 2"
    );
    assert!(!world.path("brew/Caskroom/tool/1.0").exists());
    assert!(!world.path("brew/Caskroom/tool/.metadata/1.0").exists());
    let cask = installed(&world.prefix, "tool").unwrap();
    assert_eq!(cask.version.as_deref(), Some("2.0"));
    assert!(cask.on_request);
    assert_eq!(fs::read_dir(world.prefix.staging()).unwrap().count(), 0);

    // The same version again.
    world.upgrade(&next, &tool("3")).unwrap();
    assert_eq!(
        fs::read_to_string(world.path("brew/bin/tool")).unwrap(),
        "tool 3"
    );
}

#[test]
fn what_the_user_has_is_never_replaced() {
    let world = World::new(true);
    let artifacts = [
        json!({"font": ["a.ttf"]}),
        json!({"font": ["Sub/b[wght].ttf"], "target": "b[wght].ttf"}),
    ];
    let font = order("font-a", "1", &artifacts);
    let archive = zip(&[
        Entry::file("a.ttf", "A"),
        Entry::file("Sub/b[wght].ttf", "B"),
    ]);
    let fonts = world.home.join(".local/share/fonts");
    fs::create_dir_all(&fonts).unwrap();
    fs::write(fonts.join("b[wght].ttf"), "mine").unwrap();
    let before = world.state();
    let path = fonts.join("b[wght].ttf").display().to_string();
    let occupied = |error: BrewError| {
        assert!(matches!(&error, BrewError::Occupied { path: p, owner: None, .. } if *p == path));
    };
    occupied(world.install(&font, &archive).unwrap_err());

    // Nor taken over when it is something else.
    let adopting = Order {
        adopt: true,
        ..font
    };
    let error = world.install(&adopting, &archive).unwrap_err();
    assert!(error.to_string().contains("is not the same"), "{error}");
    assert_eq!(world.state(), before);

    fs::write(fonts.join("b[wght].ttf"), "B").unwrap();
    world.install(&adopting, &archive).unwrap();
    let staged = world.path("brew/Caskroom/font-a/1");
    assert_eq!(
        fs::read_link(staged.join("a.ttf")).unwrap(),
        fonts.join("a.ttf")
    );

    // The next version can have them, wherever they are in what was downloaded.
    world
        .upgrade(&order("font-a", "2", &artifacts), &archive)
        .unwrap();

    // Another cask cannot have it.
    let other = Order {
        adopt: true,
        ..order("font-b", "1", &artifacts)
    };
    let error = world.install(&other, &archive).unwrap_err();
    assert!(matches!(&error, BrewError::Occupied { owner: Some(o), .. } if o == "font-a"));

    // Neither is what the user put there since removed.
    fs::remove_file(fonts.join("a.ttf")).unwrap();
    let done = world.uninstall("font-a").unwrap();
    assert_eq!(
        done.notes,
        [format!(
            "{} was not there any more",
            fonts.join("a.ttf").display()
        )]
    );
    assert!(fonts.read_dir().unwrap().next().is_none());
}

#[test]
fn the_commands_of_others_stay() {
    let world = World::new(true);
    let artifacts = tool_artifacts();
    let bin = world.path("brew/bin/tool");
    let keg = world.path("brew/Cellar/tool/1/bin");
    fs::create_dir_all(&keg).unwrap();
    fs::write(keg.join("tool"), "formula").unwrap();
    symlink("../Cellar/tool/1/bin/tool", &bin).unwrap();
    let done = world
        .install(&order("tool-app", "1", &artifacts), &tool("1"))
        .unwrap();
    assert_eq!(
        done.notes,
        [format!(
            "the command {} stays the one of tool",
            bin.display()
        )]
    );
    world.uninstall("tool-app").unwrap();
    assert_eq!(fs::read_to_string(&bin).unwrap(), "formula");

    fs::remove_file(&bin).unwrap();
    world
        .install(&order("tool", "1", &artifacts), &tool("1"))
        .unwrap();
    let error = world
        .install(&order("tool@beta", "1", &artifacts), &tool("1"))
        .unwrap_err();
    assert!(
        matches!(&error, BrewError::Occupied { owner: Some(o), .. } if o == "tool"),
        "{error}"
    );
}

fn bundle_info(version: &str, id: &str) -> String {
    format!(
        "<plist version=\"1.0\"><dict>\n<key>CFBundleIdentifier</key>\n<string>{id}</string>\n\
         <key>CFBundleShortVersionString</key>\n<string>{version}</string>\n\
         <key>CFBundleVersion</key>\n<string>{version}.7</string></dict></plist>"
    )
}

fn bundle(version: &str, id: &str) -> Vec<u8> {
    zip(&[
        Entry::file("X.app/Contents/Info.plist", &bundle_info(version, id)),
        Entry::bin("X.app/Contents/MacOS/x", &format!("x {version}")),
        Entry::file(&format!("X.app/Contents/only-{version}"), ""),
        Entry::symlink("X.app/Contents/Current", "MacOS"),
    ])
}

#[test]
fn an_application_that_is_there_is_told_apart_by_a_build_that_is_a_number() {
    let world = World::new(false);
    let app = |build: &str| {
        let info = bundle_info("3.0", "com.example.x");
        let info = info.replace("<string>3.0.7</string>", build);
        zip(&[
            Entry::file("X.app/Contents/Info.plist", &info),
            Entry::bin("X.app/Contents/MacOS/x", "x"),
        ])
    };
    let artifacts = [json!({"app": ["X.app"], "target": "/Applications/X.app"})];
    let there = world.path("Applications/X.app/Contents");
    fs::create_dir_all(there.join("MacOS")).unwrap();
    let info = bundle_info("3.0", "com.example.x");
    let info = info.replace("<string>3.0.7</string>", "<integer>41</integer>");
    fs::write(there.join("Info.plist"), info).unwrap();
    fs::write(there.join("MacOS/x"), "x").unwrap();
    let adopting = Order {
        adopt: true,
        ..order("x", "3.0", &artifacts)
    };
    for (other, number) in [
        ("<integer>42</integer>", "42"),
        ("<real>41.5</real>", "41.5"),
    ] {
        let error = world.install(&adopting, &app(other)).unwrap_err();
        let said = format!("it is build 41 of version 3.0, not build {number}");
        assert!(error.to_string().ends_with(&said), "{error}");
    }
    world
        .install(&adopting, &app("<integer> 41 </integer>"))
        .unwrap();
}

fn app_artifacts() -> Vec<Value> {
    vec![
        json!({"uninstall": [{"quit": "com.example.x"}]}),
        json!({"app": ["X.app"], "target": "/Applications/X.app"}),
        json!({"binary": ["$APPDIR/X.app/Contents/MacOS/x", {"target": "xx"}]}),
        json!({"command_wrapper": ["xw", {
            "executable": "$APPDIR/X.app/Contents/MacOS/x", "args": ["--a b"], "env": {"K": "v"},
        }]}),
    ]
}

#[test]
fn an_application_that_updated_itself_does_not_go_back() {
    let world = World::new(false);
    let artifacts = app_artifacts();
    let order = Order {
        auto_updates: true,
        ..order("x", "1.9.0,77", &artifacts)
    };
    world
        .install(&order, &bundle("1.9.0", "com.example.x"))
        .unwrap();
    let file = world.path("Applications/X.app/Contents/Info.plist");
    let info = fs::read_to_string(&file).unwrap();
    let ahead = |shown: &str, version: &str| {
        fs::write(&file, info.replace(">1.9.0<", &format!(">{shown}<"))).unwrap();
        let cask = installed(world.context().prefix, "x").unwrap();
        super::ahead(&world.context(), &cask, version)
    };
    let behind = || {
        let cask = installed(world.context().prefix, "x").unwrap();
        super::behind(&world.context(), &cask, "1.10.0,80")
    };
    let moved = || {
        let cask = installed(world.context().prefix, "x").unwrap();
        super::moved_to(&world.context(), &cask)
    };
    // As it was installed.
    assert_eq!(ahead("1.9.0", "1.10.0,80"), None);
    assert_eq!(moved(), None);
    assert!(behind());
    // It brought itself to the one Homebrew has, or further.
    assert_eq!(ahead("1.10.0", "1.10.0,80").as_deref(), Some("1.10.0"));
    assert!(!behind());
    assert_eq!(ahead("1.11.0", "1.10.0,80").as_deref(), Some("1.11.0"));
    assert_eq!(moved().as_deref(), Some("1.11.0"));
    assert_eq!(ahead("1.9.5", "1.10.0,80"), None);
    assert_eq!(ahead("2026.1", "1.10.0").as_deref(), Some("2026.1"));
    // Versions one cannot compare say nothing.
    assert_eq!(ahead("1.11.0-beta", "1.10.0"), None);
    fs::remove_file(&file).unwrap();
    assert!(!behind());
    let cask = installed(world.context().prefix, "x").unwrap();
    assert_eq!(super::ahead(&world.context(), &cask, "1.9.0"), None);
}

/// Signed by a team, as `codesign` tells it: the file `team` of the bundle.
fn signed(
    approved: std::rc::Rc<std::cell::Cell<Option<bool>>>,
) -> impl Fn(&Call) -> Option<Answer> {
    move |call| {
        let args: Vec<_> = call.args.iter().map(|a| a.to_string_lossy()).collect();
        let team = || {
            let application = Path::new(call.args.last().unwrap());
            fs::read_to_string(application.join("Contents/team")).unwrap_or_default()
        };
        match (call.program.file_name()?.to_str()?, args[0].as_ref()) {
            ("codesign", "-d") if team().is_empty() => fails(""),
            ("codesign", "-d") => says(&format!("designated => anchor apple and {}\n", team())),
            ("codesign", "--verify") => {
                let wanted = args.iter().find_map(|a| a.strip_prefix("-R="))?;
                match wanted == format!("anchor apple and {}", team()) {
                    true => says(""),
                    false => fails(""),
                }
            }
            ("xattr", "-p") if args[2].ends_with(".app") => says(match approved.get() {
                Some(true) => "01c1;694a6d25;FERRO;ID\n",
                _ => "0181;694a6d25;FERRO;ID\n",
            }),
            ("xattr", path) if path.ends_with(".app") => says(match approved.get() {
                None => "com.apple.provenance\n",
                Some(_) => "com.apple.provenance\ncom.apple.quarantine\n",
            }),
            ("open", _) => says(""),
            _ => None,
        }
    }
}

#[test]
fn what_the_user_allowed_stays_with_the_same_author() {
    let artifacts = app_artifacts();
    let of = |team: &str| {
        zip(&[
            Entry::file("X.app/Contents/team", team),
            Entry::bin("X.app/Contents/MacOS/x", "x"),
        ])
    };
    let (yes, no, unmarked) = (Some(true), Some(false), None);
    for (approved, old, new, inherits, warns) in [
        (yes, "A", "A", true, false),
        // It has no mark since it replaced itself.
        (unmarked, "A", "A", true, false),
        (yes, "A", "B", false, true),
        (yes, "A", "", false, true),
        // Never opened: macOS asks, as it did.
        (no, "A", "A", false, false),
        (no, "", "", false, false),
        (yes, "", "", false, true),
    ] {
        let state = std::rc::Rc::new(std::cell::Cell::new(approved));
        let world = World::with(false, signed(state.clone()));
        world
            .install(&order("x", "1.0", &artifacts), &of(old))
            .unwrap();
        // The new one has a mark, whatever the old one had.
        world.mac.calls.borrow_mut().clear();
        let next = order("x", "2.0", &artifacts);
        let staged = stage(&world.context(), &next, &world.download(&of(new))).unwrap();
        let done = upgrade(&world.context(), &next, staged).unwrap();
        let case = format!("{approved:?} {old} {new}");
        let marks = world.mac.ran("xargs");
        let given = marks.iter().filter(|mark| mark.contains(" '01c1;"));
        assert_eq!(given.count(), usize::from(inherits), "{case}: {marks:?}");
        let warned = done
            .notes
            .iter()
            .any(|note| note.contains("macOS asks again"));
        assert_eq!(warned, warns, "{case}: {:?}", done.notes);
    }
}

#[test]
fn what_an_application_brought_itself_to_is_known_when_it_is_sure() {
    // Shown, recorded at the installation, version of the cask then, and now.
    type Case<'a> = (
        (&'a str, &'a str),
        Option<(&'a str, &'a str)>,
        &'a str,
        &'a str,
    );
    let ahead = |(shown, recorded, installed, published): Case<'_>| {
        let recorded = recorded.map_or((None, None), |(short, build)| (Some(short), Some(build)));
        record::is_ahead((shown.0, Some(shown.1)), recorded, installed, published)
    };
    for case in [
        (("1.2", "9"), Some(("1.0", "7")), "1.0", "1.2"),
        (
            ("1.0", "1790"),
            Some(("1.0", "1700")),
            "1.0,1700",
            "1.0,1790",
        ),
        (
            ("1.0", "1800"),
            Some(("1.0", "1700")),
            "1.0,1700",
            "1.0,1790",
        ),
        // One number more, or less.
        (("9.7.2", "3"), Some(("9.7", "1")), "9.7", "9.7.1"),
        (("5.0", "3"), Some(("4.9.1", "1")), "4.9.1", "4.9.2"),
        // Brave, which updated itself: only the build is the one of Homebrew.
        (
            ("159.1.101.68", "201.68"),
            Some(("158.1.100.90", "200.90")),
            "1.100.90.0,200.90",
            "1.101.68.0,201.68",
        ),
        (
            ("2025.3.1", "IU-253.29346.138"),
            Some(("2025.3", "IU-253.28294.334")),
            "2025.3,253.28294.334",
            "2025.3.1,253.29346.138",
        ),
        // Without what an older Homebrew did not write.
        (("1.11.0", "3"), None, "1.9.0", "1.10.0"),
    ] {
        assert!(ahead(case), "{case:?}");
    }
    for case in [
        // Untouched, and only the build is new.
        (
            ("1.0", "1700"),
            Some(("1.0", "1700")),
            "1.0,1700",
            "1.0,1790",
        ),
        (("1.0", "1700"), None, "1.0,1700", "1.0,1790"),
        (
            ("164.0a1", "16426.12.1"),
            Some(("164.0a1", "16426.12.1")),
            "164.0a1,2026-12-01-09-42-46",
            "164.0a1,2026-12-22-21-42-46",
        ),
        // Untouched, and numbered in its own way, written at the installation or not.
        (
            ("158.1.100.90", "200.90"),
            Some(("158.1.100.90", "200.90")),
            "1.100.90.0,200.90",
            "1.101.68.0,201.68",
        ),
        (
            ("158.1.100.90", "200.90"),
            None,
            "1.100.90.0,200.90",
            "1.101.68.0,201.68",
        ),
        // Another one than at the installation, but which.
        (
            ("164.0a1", "16426.12.9"),
            Some(("164.0a1", "16426.12.1")),
            "164.0a1,2026-12-01-09-42-46",
            "164.0a1,2026-12-22-21-42-46",
        ),
        // It updated itself, but not as far.
        (("1.1", "8"), Some(("1.0", "7")), "1.0", "1.2"),
        (
            ("1.0", "1750"),
            Some(("1.0", "1700")),
            "1.0,1700",
            "1.0,1790",
        ),
        // Nothing one can compare.
        (("1.2-beta", "8"), Some(("1.0", "7")), "1.0", "1.1"),
        (("0.0", "0"), None, "1.0", "1.1"),
    ] {
        assert!(!ahead(case), "{case:?}");
    }
}

/// Each of these is what Homebrew itself answers.
#[test]
fn an_application_that_did_not_update_itself_is_known_by_the_rules_of_homebrew() {
    type Shown<'a> = (&'a str, &'a str);
    let behind = |shown: Shown<'_>, recorded: Option<Shown<'_>>, installed, published| {
        let both = |(short, build)| (Some(short), Some(build));
        let recorded = recorded.map_or((None, None), both);
        record::is_behind(both(shown), recorded, installed, published)
    };
    for (shown, recorded, installed, published) in [
        // As it was installed.
        (("1.0", "7"), Some(("1.0", "7")), "1.0", "1.1"),
        (("1.0", "7"), Some(("1.0", "7")), "1.0,7", "1.0,8"),
        // Without what an older Homebrew did not write.
        (("1.9.0", "3"), None, "1.9.0", "1.10.0"),
        // It updated itself, but not as far.
        (("1.1", "8"), Some(("1.0", "7")), "1.0", "1.2"),
        (
            ("1.0", "1750"),
            Some(("1.0", "1700")),
            "1.0,1700",
            "1.0,1790",
        ),
        // Numbered in its own way, and untouched.
        (
            ("158.1.100.90", "200.90"),
            Some(("158.1.100.90", "200.90")),
            "1.100.90.0,200.90",
            "1.101.68.0,201.68",
        ),
        (
            ("2025.3", "IU-253.28294.334"),
            None,
            "2025.3,253.28294.334",
            "2025.3.1,253.29346.138",
        ),
    ] {
        let case = format!("{shown:?} {installed} {published}");
        assert!(behind(shown, recorded, installed, published), "{case}");
    }
    for (shown, recorded, installed, published) in [
        // Already there, or further.
        (("1.1", "8"), Some(("1.0", "7")), "1.0", "1.1"),
        (("1.2", "9"), Some(("1.0", "7")), "1.0", "1.1"),
        (
            ("1.0", "1800"),
            Some(("1.0", "1700")),
            "1.0,1700",
            "1.0,1790",
        ),
        (
            ("2025.3.1", "IU-253.29346.138"),
            None,
            "2025.3,253.28294.334",
            "2025.3.1,253.29346.138",
        ),
        // One number for both.
        (("2.61", "2057"), None, "2.60-2000", "2.61-2057"),
        // It shows none, or none one can compare.
        (("0.0", "0"), None, "1.0", "1.1"),
        (("", ""), Some(("", "")), "1.0", "1.1"),
        (("7", "x"), None, "1.0", "1.1"),
    ] {
        let case = format!("{shown:?} {installed} {published}");
        assert!(!behind(shown, recorded, installed, published), "{case}");
    }
}

#[test]
fn an_application_that_changes_its_name_stays_allowed() {
    let state = std::rc::Rc::new(std::cell::Cell::new(Some(true)));
    let world = World::with(false, signed(state));
    let of = |name: &str| {
        zip(&[
            Entry::file(&format!("{name}/Contents/team"), "A"),
            Entry::bin(&format!("{name}/Contents/MacOS/x"), "x"),
        ])
    };
    let artifacts = |name: &str| vec![json!({"app": [name]})];
    let (five, six) = (artifacts("X 5.app"), artifacts("X 6.app"));
    world
        .install(&order("x", "5.0", &five), &of("X 5.app"))
        .unwrap();
    world.mac.calls.borrow_mut().clear();
    let next = order("x", "6.0", &six);
    let staged = stage(&world.context(), &next, &world.download(&of("X 6.app"))).unwrap();
    let done = upgrade(&world.context(), &next, staged).unwrap();
    assert_eq!(done.notes, Vec::<String>::new());
    assert!(!world.path("Applications/X 5.app").exists());
    assert!(world.path("Applications/X 6.app").exists());
    let marks = world.mac.ran("xargs");
    assert!(
        marks.iter().any(|mark| mark.contains(" '01c1;")),
        "{marks:?}"
    );
}

/// UTM, after its command was started on a machine where nobody accepts its first question:
/// it is there, and answers nothing.
#[test]
fn an_application_that_does_not_answer_is_not_waited_for() {
    let world = World::with(false, |call| match call.program.file_name()?.to_str()? {
        "who" => says("ada console Dec 23 10:21\n"),
        "osascript" if is_quit(call) => fails(""),
        "osascript" => says(""),
        _ => None,
    });
    world.mac.silent.set(true);
    let artifacts = app_artifacts();
    world
        .install(
            &order("x", "1.0", &artifacts),
            &bundle("1.0", "com.example.x"),
        )
        .unwrap();
    let done = world.uninstall("x").unwrap();
    let calls = world.mac.calls.borrow();
    let asked: Duration = calls
        .iter()
        .filter(|c| is_quit(c))
        .filter_map(|c| c.limit)
        .sum();
    assert!(asked <= Duration::from_secs(10), "{asked:?}");
    assert!(
        done.notes.concat().contains("com.example.x did not close"),
        "{:?}",
        done.notes
    );
    assert!(!world.path("Applications/X.app").exists());
}

#[test]
fn an_application_is_moved_and_keeps_its_directory() {
    // Open once, then closed.
    let open = std::cell::Cell::new(true);
    let mut world = World::with(false, move |call| {
        let args: Vec<_> = call.args.iter().map(|a| a.to_string_lossy()).collect();
        match call.program.file_name()?.to_str()? {
            "who" => says("ada console Dec 23 10:21\n"),
            "osascript" if args.iter().any(|a| a.contains("app.quit()")) => {
                open.set(false);
                says("")
            }
            "osascript" if open.get() => says(""),
            "open" => says(""),
            _ => None,
        }
    });
    let artifacts = app_artifacts();
    let first = Order {
        auto_updates: true,
        ..order("x", "1.0", &artifacts)
    };
    world
        .install(&first, &bundle("1.0", "com.example.x"))
        .unwrap();
    let app = world.path("Applications/X.app");
    let inode = fs::metadata(&app).unwrap().ino();
    let staged = world.path("brew/Caskroom/x/1.0");
    assert_eq!(fs::read_link(staged.join("X.app")).unwrap(), app);
    assert_eq!(
        fs::read_to_string(world.path("brew/bin/xx")).unwrap(),
        "x 1.0"
    );
    let wrapper = staged.join(".homebrew-command-wrappers/xw");
    assert_eq!(fs::read_link(world.path("brew/bin/xw")).unwrap(), wrapper);
    assert_eq!(
        fs::read_to_string(&wrapper).unwrap(),
        format!(
            "#!/bin/bash\nK=\"v\" exec \"{}/Contents/MacOS/x\" --a\\ b \"$@\"\n",
            app.display()
        )
    );
    assert_eq!(
        fs::metadata(&wrapper).unwrap().permissions().mode() & 0o777,
        0o555
    );
    // Everything is marked before it is in place.
    let marks = world.mac.ran("xargs");
    assert_eq!(marks.len(), 1);
    assert!(
        marks[0].starts_with(
            "/usr/bin/xargs -0 -- /usr/bin/xattr -w com.apple.quarantine '0181;694a6d25;FERRO;"
        ),
        "{marks:?}"
    );
    let receipt = fs::read_to_string(staged.with_file_name(".metadata/INSTALL_RECEIPT.json"));
    let receipt: Value = serde_json::from_str(&receipt.unwrap()).unwrap();
    assert_eq!(receipt["source"]["bundle_short_version"], "1.0");
    assert_eq!(receipt["source"]["bundle_version"], "1.0.7");

    let done = world
        .upgrade(
            &order("x", "2.0", &artifacts),
            &bundle("2.0", "com.example.x"),
        )
        .unwrap();
    assert_eq!(done.notes, Vec::<String>::new());
    assert_eq!(fs::metadata(&app).unwrap().ino(), inode);
    assert_eq!(
        fs::read_to_string(world.path("brew/bin/xx")).unwrap(),
        "x 2.0"
    );
    assert!(!app.join("Contents/only-1.0").exists());
    assert_eq!(world.mac.ran("open"), ["/usr/bin/open -g -b com.example.x"]);

    // It stays open when that is asked for, and closes all the same when it is removed.
    let closed = world.mac.ran("osascript").len();
    world.leave_open = true;
    world
        .upgrade(
            &order("x", "2.1", &artifacts),
            &bundle("2.1", "com.example.x"),
        )
        .unwrap();
    assert_eq!(world.mac.ran("osascript").len(), closed);
    assert_eq!(world.mac.ran("open").len(), 1);

    // Back as it was, the content of the bundle too.
    let before = world.state();
    let mut broken = artifacts.clone();
    broken.push(json!({"binary": ["$APPDIR/X.app/none"]}));
    world
        .upgrade(&order("x", "3.0", &broken), &bundle("3.0", "com.example.x"))
        .unwrap_err();
    assert_eq!(world.state(), before);

    // What the user put instead of it stays.
    let mine = world.path("Applications/Y.app");
    fs::rename(&app, &mine).unwrap();
    fs::remove_file(world.path("brew/Caskroom/x/2.1/X.app")).unwrap();
    fs::rename(&mine, &app).unwrap();
    let done = world.uninstall("x").unwrap();
    assert!(
        done.notes[0].ends_with("it is not what x put there"),
        "{:?}",
        done.notes
    );
    assert!(app.join("Contents").is_dir());
    assert!(!world.path("brew/Caskroom/x").exists());

    // Installed by hand: taken over if it is the same version.
    let adopting = |version| Order {
        adopt: true,
        ..order("x", version, &artifacts)
    };
    let error = world
        .install(&adopting("3.0"), &bundle("3.0", "com.example.x"))
        .unwrap_err();
    assert!(
        error.to_string().ends_with("it is version 2.1, not 3.0"),
        "{error}"
    );
    let error = world
        .install(&adopting("2.1"), &bundle("2.1", "com.other"))
        .unwrap_err();
    assert!(
        error.to_string().ends_with("it is another application"),
        "{error}"
    );
    world
        .install(&adopting("2.1"), &bundle("2.1", "com.example.x"))
        .unwrap();
    assert_eq!(fs::metadata(&app).unwrap().ino(), inode);
    world.uninstall("x").unwrap();
    assert!(!app.exists());
}

/// What `hdiutil` opens: anything that ends as an image of a disk does.
fn image() -> Vec<u8> {
    let mut bytes = b"BZh9".to_vec();
    bytes.resize(1024, 0);
    bytes[512..516].copy_from_slice(b"koly");
    bytes
}

#[test]
fn a_disk_image_with_a_licence_is_opened_and_let_go() {
    let world = World::with(false, |call| {
        let args: Vec<_> = call.args.iter().map(|a| a.to_string_lossy()).collect();
        match call.program.file_name()?.to_str()? {
            "hdiutil" if args[0] == "convert" => says(""),
            "hdiutil" if !args[6].ends_with(".cdr") => fails("You must agree to the terms"),
            "hdiutil" => {
                assert_eq!(call.input, b"qn\n");
                let volume = Path::new(args[5].as_ref()).join("vol");
                fs::create_dir_all(volume.join("X.app/Contents")).unwrap();
                fs::write(volume.join(".DS_Store"), "").unwrap();
                fs::create_dir(volume.join(".background")).unwrap();
                symlink("/Applications", volume.join("Applications")).unwrap();
                says(&format!(
                    "<plist><key>mount-point</key>\n\t<string>{}</string></plist>",
                    volume.display()
                ))
            }
            "diskutil" => says(""),
            _ => None,
        }
    });
    let artifacts = [json!({"app": ["X.app"]})];
    let order = order("x", "1", &artifacts);
    let archive = world.download(&image());
    let staged = stage(&world.context(), &order, &archive).unwrap();
    assert!(staged.notes[0].contains("licence"), "{:?}", staged.notes);
    let names = fs::read_dir(&staged.path).unwrap();
    let names: Vec<_> = names.map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, ["X.app"]);
    assert_eq!(world.mac.ran("diskutil").len(), 1);
    install(&world.context(), &order, staged).unwrap();
    assert!(world.path("Applications/X.app/Contents").is_dir());

    let linux = World::new(true);
    let error = stage(&linux.context(), &order, &linux.download(&image())).unwrap_err();
    assert!(error.to_string().contains("only macOS opens"), "{error}");
}

#[test]
fn an_archive_writes_nothing_outside() {
    let artifacts = [json!({"app": ["X.app"]})];
    let order = order("x", "1", &artifacts);
    for (linux, entries) in [
        (true, vec![Entry::file("../evil", "")]),
        (
            true,
            vec![
                Entry::symlink("X.app", "../../../../home"),
                Entry::file("X.app/evil", ""),
            ],
        ),
        (false, vec![Entry::file("X.app/../../evil", "")]),
        (
            false,
            vec![
                Entry::symlink("X.app/a", "/tmp"),
                Entry::file("X.app/A/evil", ""),
            ],
        ),
        (true, vec![Entry::symlink("X.app/up", "../../..")]),
    ] {
        let world = World::new(linux);
        let before = world.state();
        for bytes in [zip(&entries), tar_gz(&entries)] {
            let archive = world.download(&bytes);
            let error = stage(&world.context(), &order, &archive).unwrap_err();
            assert!(matches!(error, BrewError::Bottle { .. }), "{error}");
        }
        assert_eq!(world.mac.ran("ditto"), [""; 0]);
        assert_eq!(world.state(), before);
    }
    // A link to the user's own files, that the archive only has.
    let world = World::new(true);
    let home = world.home.display().to_string();
    let archive = world.download(&zip(&[Entry::symlink("X.app/keys", &home)]));
    let error = stage(&world.context(), &order, &archive).unwrap_err();
    assert!(error.to_string().contains("leads out of it"), "{error}");
}

#[test]
fn archives_are_told_by_their_content() {
    let world = World::new(true);
    let names = |order: &Order<'_>, bytes: &[u8]| -> Vec<String> {
        let staged = stage(&world.context(), order, &world.download(bytes)).unwrap();
        let entries = fs::read_dir(&staged.path).unwrap();
        let mut names: Vec<_> = entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    let artifacts = [json!({"binary": ["tool"]})];
    let base = Order {
        file_name: "tool-1.gz",
        ..order("tool", "1", &artifacts)
    };
    // A file alone, called as the cask says.
    assert_eq!(names(&base, b"\x7fELF"), ["tool"]);
    let two = [json!({"binary": ["a"]}), json!({"binary": ["b"]})];
    let two = Order {
        artifacts: &two,
        ..base
    };
    assert_eq!(names(&two, b"\x7fELF"), ["tool-1.gz"]);
    let inner = zip(&[Entry::file("a", ""), Entry::file("b", "")]);
    let gz = |bytes: &[u8]| {
        use std::io::Write;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    };
    assert_eq!(names(&two, &gz(b"\x7fELF")), ["tool-1"]);
    assert_eq!(names(&two, &gz(&inner)), ["a", "b"]);
    assert_eq!(
        names(&two, &tar_gz(&[Entry::file("a", ""), Entry::file("b", "")])),
        ["a", "b"]
    );
    // Not opened, although it could be.
    let naked = Order {
        container_type: Some("naked"),
        ..two
    };
    assert_eq!(names(&naked, &inner), ["tool-1.gz"]);
    let java = zip(&[
        Entry::file("META-INF/MANIFEST.MF", ""),
        Entry::file("b", ""),
    ]);
    assert_eq!(names(&two, &java), ["tool-1.gz"]);
    // One the cask says.
    let outer = |inner: Vec<u8>| {
        zip(&[
            Entry::File {
                path: "in/x.zip".into(),
                data: inner,
                mode: 0o644,
            },
            Entry::file("readme", ""),
        ])
    };
    let nested = Order {
        container_nested: Some("in/x.zip"),
        ..two
    };
    assert_eq!(names(&nested, &outer(inner)), ["a", "b"]);
    let nested = Order {
        container_nested: Some("../x.zip"),
        ..two
    };
    let error = stage(&world.context(), &nested, &world.download(&outer(vec![]))).unwrap_err();
    assert!(
        error.to_string().contains("is not in what was downloaded"),
        "{error}"
    );

    let rename = |from: &str, to: &str| vec![(from.to_owned(), to.to_owned())];
    let bytes = zip(&[
        Entry::file("b-1.app/x", ""),
        Entry::file("b-0", ""),
        Entry::file("c", ""),
    ]);
    let new = rename("b*/", "d/b.app");
    assert_eq!(
        names(
            &Order {
                rename: &new,
                ..two
            },
            &bytes
        ),
        ["b-0", "c", "d"]
    );
    let new = rename("c", "../../c");
    let out = Order {
        rename: &new,
        ..two
    };
    stage(&world.context(), &out, &world.download(&bytes)).unwrap_err();

    // Opened by a program that is not here: one no system comes with.
    let error = stage(
        &world.context(),
        &two,
        &world.download(b"\x20\x00-lh5-\x00"),
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("which the formula `lha` opens"),
        "{error}"
    );
    assert_eq!(
        needs(&world.context(), &world.path("download"), None),
        Some("lha")
    );
}

#[test]
fn what_is_not_understood_or_allowed_is_refused_before() {
    let world = World::new(false);
    let refusal = |artifact: Value| {
        let artifacts = [artifact];
        check(&world.context(), &order("x", "1", &artifacts))
            .unwrap_err()
            .to_string()
    };
    for (artifact, reason) in [
        (json!({"hologram": ["x"]}), "it has a `hologram`"),
        (json!({"postflight": null}), "code only Homebrew can run"),
        (json!({"app": ["../X.app"]}), "is not one it may use"),
        (
            json!({"artifact": ["x", {"target": "~/Library"}]}),
            "it would replace",
        ),
        (json!({"pkg": ["x.pkg"]}), "/usr/sbin/installer -pkg"),
        (
            json!({"installer": [{"script": {"executable": "i"}}]}),
            "a program of its own",
        ),
        (
            json!({"preflight_steps": [{"steps": [{"type": "run", "command": {"path": "x"}}]}]}),
            "it runs a program",
        ),
        (
            json!({"preflight_steps": [{"steps": [{"type": "dance"}]}]}),
            "`dance`",
        ),
        (
            json!({"preflight_steps": [{"steps": [
            {"type": "touch", "path": {"path": "/etc/{{token}}"}}]}]}),
            "it changes /etc/x",
        ),
    ] {
        let text = refusal(artifact);
        assert!(text.contains(reason), "{text}");
    }
    let bad = order("x", "../1", &[]);
    assert!(check(&world.context(), &bad).is_err());
    assert!(stage(&world.context(), &bad, Path::new("/none")).is_err());
}

/// By a file in `/tmp`, some installers are told to ask nothing. Anybody can write there.
#[test]
fn a_file_in_tmp_is_made_and_nothing_else_there() {
    let world = World::new(false);
    let name = format!("/tmp/.ferro-test-silent-{}", std::process::id());
    let file = Path::new(&name);
    let step = json!({"type": "touch", "path": {"path": name}});
    let artifacts = [
        json!({"stage_only": true}),
        json!({"preflight_steps": [{"steps": [step]}]}),
    ];
    let order = order("x", "1", &artifacts);
    fs::create_dir(file).unwrap();
    let refused = check(&world.context(), &order).unwrap_err().to_string();
    fs::remove_dir(file).unwrap();
    assert!(refused.contains("is not a file"), "{refused}");
    std::os::unix::fs::symlink("/none", file).unwrap();
    let refused = check(&world.context(), &order);
    fs::remove_file(file).unwrap();
    assert!(refused.is_err());
    let done = world.install(&order, &bundle("1", "com.x"));
    let made = fs::remove_file(file);
    assert!(done.is_ok() && made.is_ok(), "{done:?}");
}

#[test]
fn steps_are_done_with_the_paths_of_the_cask() {
    let world = World::new(false);
    let artifacts = [
        json!({"preflight_steps": [{"steps": [
            {"type": "move_contents", "source": {"base": "staged_path", "path": "."},
                "target": {"base": "staged_path", "path": "X.app"}},
            {"type": "write", "path": {"base": "staged_path", "path": "X.app/{{version.major}}"},
                "content": "{{appdir}} {{staged_path}} {{token}} {{version.major_minor}}"},
        ]}]}),
        json!({"app": ["X.app"]}),
        json!({"postflight_steps": [{"steps": [
            {"type": "symlink", "source": {"path": "{{appdir}}/X.app/1"}, "uninstall": true,
                "target": {"path": "{{HOMEBREW_PREFIX}}/lib/x"}},
            {"type": "set_permissions", "paths": [{"base": "appdir", "path": "X.app/*"}],
                "permissions": "0600"},
            {"type": "terminate_process", "name": "x", "attempts": 3, "failure_message": "still there"},
        ]}]}),
    ];
    let order = order("x", "1.2.3", &artifacts);
    let done = world
        .install(&order, &zip(&[Entry::file("a", ""), Entry::file("b", "")]))
        .unwrap();
    assert_eq!(done.notes, ["still there"]);
    assert_eq!(world.mac.ran("killall").len(), 3);
    let apps = world.path("Applications");
    let link = world.path("brew/lib/x");
    assert_eq!(
        fs::read_to_string(&link).unwrap(),
        format!(
            "{} {} x 1.2",
            apps.display(),
            world.path("brew/Caskroom/x/1.2.3").display()
        )
    );
    let mode = fs::metadata(apps.join("X.app/a"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    world.uninstall("x").unwrap();
    assert!(!present(&link) && !apps.join("X.app").exists());

    // What they made elsewhere goes away with a failure.
    let mut broken = artifacts.to_vec();
    broken.push(json!({"binary": ["none"]}));
    let broken = Order {
        artifacts: &broken,
        ..order
    };
    let before = world.state();
    world
        .install(&broken, &zip(&[Entry::file("a", ""), Entry::file("b", "")]))
        .unwrap_err();
    let mut after = world.state();
    after.retain(|path, what| before.contains_key(path) || what != "/");
    assert_eq!(after, before);
}

#[test]
fn directives_stop_and_remove_what_the_application_left() {
    let world = World::with(false, |call| {
        let args: Vec<_> = call.args.iter().map(|a| a.to_string_lossy()).collect();
        match (
            call.program.file_name()?.to_str()?,
            args.first().map(AsRef::as_ref),
        ) {
            ("launchctl", Some("list")) if args.len() == 1 => says(
                "PID\tStatus\tLabel\n42\t0\tapplication.com.example.x.1.2\n-\t0\tcom.off\n7\t0\tcom.on.a\n",
            ),
            ("launchctl", Some("list" | "remove")) => says(""),
            ("launchctl", Some("print")) if args[1] == "system/com.example.root" => says(""),
            ("osascript", _) if args.iter().any(|a| a.contains("trashItem")) => {
                fs::remove_dir_all(args.last()?.as_ref()).unwrap();
                says("")
            }
            ("osascript", _) if args.iter().any(|a| a.contains("login item")) => says(""),
            ("kill", _) => says(""),
            _ => None,
        }
    });
    let library = world.home.join("Library");
    for dir in [
        "X/keep",
        "Caches/x-1",
        "Caches/x-2",
        "Empty/in/side",
        "LaunchAgents",
        "Trashed",
    ] {
        fs::create_dir_all(library.join(dir)).unwrap();
    }
    fs::write(library.join("Empty/in/.DS_Store"), "").unwrap();
    fs::write(library.join("LaunchAgents/com.on.a.plist"), "").unwrap();
    fs::write(library.join("X/keep/file"), "").unwrap();
    let artifacts = [
        json!({"uninstall": [{
            "launchctl": ["com.example.root", "com.on.*", "com.off*"],
            "quit": "com.example.x",
            "signal": ["TERM", "com.example.x"],
            "login_item": "X",
            "delete": ["~/Library/Caches/x-*", "~/Library", "~", "x", "~/a/../b", "~/Library/Keychains/k"],
            "trash": "~/Library/Trashed",
            "rmdir": ["~/Library/Empty", "~/Library/X"],
        }]}),
        json!({"app": ["X.app"]}),
        json!({"zap": [{"trash": ["~/Library/X", "~/Library/Preferences"]}]}),
    ];
    fs::create_dir_all(library.join("Keychains/k")).unwrap();
    world
        .install(
            &order("x", "1.0", &artifacts),
            &bundle("1.0", "com.example.x"),
        )
        .unwrap();

    // An upgrade does not end it by a signal, nor forget that it is opened at login.
    world
        .upgrade(
            &order("x", "1.1", &artifacts),
            &bundle("1.1", "com.example.x"),
        )
        .unwrap();
    assert_eq!(world.mac.ran("kill"), [""; 0]);
    fs::create_dir_all(library.join("Caches/x-1")).unwrap();

    let done = world.uninstall("x").unwrap();
    assert_eq!(world.mac.ran("kill"), ["/bin/kill -TERM 42"]);
    let calls = world.mac.ran("osascript");
    assert!(
        calls.iter().any(|c| c.contains("path is "))
            && calls.iter().any(|c| c.contains("name is "))
    );
    assert_eq!(
        done.remaining,
        ["sudo /bin/launchctl remove com.example.root"]
    );
    for gone in [
        "Caches/x-1",
        "Caches/x-2",
        "Empty",
        "LaunchAgents/com.on.a.plist",
        "Trashed",
    ] {
        assert!(!library.join(gone).exists(), "{gone}");
    }
    assert!(library.join("X/keep/file").exists() && library.join("Keychains/k").exists());
    let kept = done
        .notes
        .iter()
        .filter(|n| n.ends_with("it is not only for x"))
        .count();
    assert_eq!((kept, done.notes.len()), (3, 5), "{:?}", done.notes);
}

#[test]
fn a_package_of_macos_needs_the_administrator() {
    let mut world = World::with(false, |call| {
        let args: Vec<_> = call.args.iter().map(|a| a.to_string_lossy()).collect();
        match call.program.file_name()?.to_str()? {
            "installer" => says(""),
            "pkgutil" if args[0].starts_with("--pkgs=") => says("com.example.pkg\n"),
            "pkgutil" if args[0] == "--pkg-info-plist" => says(
                "<key>volume</key><string>/</string><key>install-location</key><string></string>",
            ),
            "pkgutil" if args[0] == "--files" => says("Library\nLibrary/None\netc\n"),
            "pkgutil" => says(""),
            _ => None,
        }
    });
    let artifacts = [
        json!({"uninstall": [{"pkgutil": "com.example.*"}]}),
        json!({"pkg": ["x.pkg", {"choices": [{"choiceIdentifier": "a&b", "attributeSetting": 1}]}]}),
    ];
    let order = Order {
        file_name: "x.pkg",
        ..order("x", "1", &artifacts)
    };
    world.administrator = true;
    world.install(&order, b"xar!").unwrap();
    let calls = world.mac.ran("installer");
    assert!(
        calls[0].starts_with("sudo /usr/sbin/installer -pkg "),
        "{calls:?}"
    );
    assert!(calls[0].contains("-applyChoiceChangesXML"));

    world.administrator = false;
    let error = world.uninstall("x").unwrap_err();
    assert!(
        error
            .to_string()
            .contains("only an administrator can remove"),
        "{error}"
    );
    assert!(installed(&world.prefix, "x").is_some());
    world.administrator = true;
    world.uninstall("x").unwrap();
    // The directories of the system are not in question.
    let rooted: Vec<_> = world
        .mac
        .ran("pkgutil")
        .into_iter()
        .filter(|c| c.starts_with("sudo"))
        .collect();
    assert_eq!(rooted, ["sudo /usr/sbin/pkgutil --forget com.example.pkg"]);
}

#[test]
fn completions_come_from_the_program() {
    let artifacts = [
        json!({"binary": ["tool"]}),
        json!({"generate_completions_from_executable": ["tool", "gen",
            {"base_name": null, "shell_parameter_format": "cobra", "shells": ["bash", "zsh"]}]}),
        json!({"generate_completions_from_executable": ["none",
            {"base_name": "none", "shell_parameter_format": null, "shells": ["fish"]}]}),
    ];
    let world = World::with(true, |call| {
        let args: Vec<_> = call.args.iter().map(|a| a.to_string_lossy()).collect();
        assert!(call.clean && call.limit.is_some());
        call.program
            .ends_with("1/tool")
            .then(|| says(&args.join(" ")))?
    });
    let done = world
        .install(&order("tool", "1", &artifacts), b"#!/bin/sh")
        .unwrap();
    assert_eq!(done.notes, ["no completion for fish for `none`: no"]);
    let bash = world.path("brew/etc/bash_completion.d/tool");
    let zsh = world.path("brew/share/zsh/site-functions/_tool");
    assert_eq!(fs::read_to_string(&bash).unwrap(), "gen completion bash");
    assert_eq!(fs::read_to_string(&zsh).unwrap(), "gen completion zsh");
    world.uninstall("tool").unwrap();
    assert!(!bash.exists() && !zsh.exists());
}

/// `--no-binaries`: the application is there, its command is not, and nothing of the user's
/// that has its name is touched.
#[test]
fn an_application_can_come_without_its_commands() {
    let artifacts = tool_artifacts();
    let mut world = World::new(true);
    world.no_commands = true;
    let command = world.path("brew/bin/tool");
    fs::write(&command, "mine").unwrap();
    world
        .install(&order("tool", "1", &artifacts), &tool("1"))
        .unwrap();
    assert_eq!(fs::read_to_string(&command).unwrap(), "mine");
    assert!(is_link(&world.path("brew/share/man/man1/tool.1")));
    // The next version brings it, when it is wanted again.
    fs::remove_file(&command).unwrap();
    world.no_commands = false;
    world
        .upgrade(&order("tool", "2", &artifacts), &tool("2"))
        .unwrap();
    assert!(is_link(&command));
    world.no_commands = true;
    world
        .upgrade(&order("tool", "3", &artifacts), &tool("3"))
        .unwrap();
    assert!(command.symlink_metadata().is_err());
    fs::write(&command, "mine").unwrap();
    world.uninstall("tool").unwrap();
    assert_eq!(fs::read_to_string(&command).unwrap(), "mine");
}

#[test]
fn an_interruption_is_undone_and_damage_is_not_guessed_about() {
    let world = World::new(true);
    let artifacts = tool_artifacts();
    world
        .install(&order("tool", "1.0", &artifacts), &tool("1"))
        .unwrap();
    let room = world.path("brew/Caskroom/tool");
    let mut journal =
        Journal::open(&crate::pour::operation(&world.prefix, "tool"), "tool").unwrap();
    journal.remove(&room.join("1.0")).unwrap();
    journal.remove(&world.path("brew/bin/tool")).unwrap();
    drop(journal);
    let recovered = crate::pour::recover(&world.prefix).unwrap();
    assert_eq!(recovered[0].version.as_deref(), Some("1.0"));
    assert_eq!(
        fs::read_to_string(world.path("brew/bin/tool")).unwrap(),
        "tool 1"
    );

    let pins = world.path("brew/var/homebrew/pinned_casks");
    fs::create_dir_all(&pins).unwrap();
    symlink(room.join("1.0"), pins.join("tool")).unwrap();
    assert!(
        world
            .uninstall("tool")
            .unwrap_err()
            .to_string()
            .contains("unpin it first")
    );
    fs::remove_file(pins.join("tool")).unwrap();

    fs::remove_dir_all(room.join(".metadata/1.0")).unwrap();
    let error = world.uninstall("tool").unwrap_err();
    assert!(error.to_string().contains("is damaged"), "{error}");
    assert!(room.join("1.0").exists());
}

#[test]
fn places_are_those_of_homebrew_and_of_the_user() {
    let home = Path::new("/Users/ada");
    let places = Places::new(home, false, None)
        .languages(&["fr-CH".to_owned(), "en".to_owned()])
        .options("--no-quarantine --fontdir=~/F --language=de,en --nowhere=/x");
    assert_eq!(places.get("fontdir").unwrap(), Path::new("/Users/ada/F"));
    assert_eq!(places.get("appdir").unwrap(), Path::new("/Applications"));
    let json: Value = serde_json::from_str(&places.json()).unwrap();
    assert_eq!(json["default"]["languages"], json!(["fr-CH", "en"]));
    assert_eq!(json["default"].as_object().unwrap().len(), 17);
    assert_eq!(
        json["env"],
        json!({"fontdir": "/Users/ada/F", "languages": ["de", "en"]})
    );
    let places = places.choose("appdir", "~/Applications").unwrap();
    assert_eq!(
        places.get("appdir").unwrap(),
        Path::new("/Users/ada/Applications")
    );
    assert!(places.choose("bindir", "/x").is_err());
}

#[test]
fn protected_places_are_known_by_all_their_names() {
    let world = World::new(false);
    let context = world.context();
    symlink(world.home.join("Library"), world.path("alias")).unwrap();
    fs::create_dir_all(world.home.join("Library/Caches/x")).unwrap();
    for path in [
        "/",
        "/Applications",
        "/applications",
        "/Library/LaunchDaemons",
        "/usr/local/bin",
    ] {
        assert!(context.protected(Path::new(path)), "{path}");
    }
    for path in [
        "home",
        "",
        "home/Library/Caches",
        "home/Library/Keychains/x",
        "alias/Caches",
        "brew",
        "brew/Cellar",
        "brew/bin",
    ] {
        assert!(context.protected(&world.path(path)), "{path}");
    }
    for path in [
        "home/Library/Caches/x",
        "home/.tool",
        "Applications/X.app",
        "brew/anaconda3",
    ] {
        assert!(!context.protected(&world.path(path)), "{path}");
    }
}

#[test]
fn programs_are_run_with_what_they_are_given() {
    let shell = |text: &str| Call::new("/bin/sh").args(["-c", text]);
    let answer = System
        .run(&shell("cat; echo err >&2; exit 3").input("in"))
        .unwrap();
    assert_eq!(
        (
            answer.success,
            answer.stdout.as_str(),
            answer.stderr.as_str()
        ),
        (false, "in", "err\n")
    );
    // One that stays in the background is not waited for.
    let begun = std::time::Instant::now();
    assert!(System.run(&shell("sleep 5 & echo done")).unwrap().success);
    // One that Ctrl+C ended is run again: the application is being put in place.
    ferro_testkit::hear_ctrl_c();
    let room = TempDir::new("cask-again");
    let marker = room.path().join("begun");
    let script = format!(
        "[ -e '{0}' ] || {{ : > '{0}'; kill -INT $$; }}; echo again",
        marker.display()
    );
    let answer = System.run(&shell(&script)).unwrap();
    assert_eq!((answer.success, &*answer.stdout), (true, "again\n"));
    let slow = shell("exec sleep 5").within(Duration::from_millis(100));
    let error = System.run(&slow).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    assert!(begun.elapsed() < Duration::from_secs(4));
    let mut clean = shell("echo $HOME$A");
    clean.clean = true;
    clean.env.push(("A".to_owned(), "b".to_owned()));
    assert_eq!(System.run(&clean).unwrap().stdout, "b\n");
    assert_eq!(clean.root(true).shown(), "sudo /bin/sh -c 'echo $HOME$A'");
    // What is told to the user before it runs says all that it is given.
    let mut call = Call::new("/usr/bin/xargs").args(["-0", "/bin/rm"]);
    assert_eq!(call.typed(), "/usr/bin/xargs -0 /bin/rm");
    call = call.input("/a b\0/c\0").root(true);
    assert_eq!(
        call.typed(),
        "printf '%s\\0' '/a b' /c | sudo /usr/bin/xargs -0 /bin/rm"
    );
    call.input = b"yes\n".to_vec();
    call.env.push(("A".to_owned(), "b c".to_owned()));
    assert_eq!(
        call.typed(),
        "printf %s $'yes\\n' | sudo /usr/bin/env A='b c' /usr/bin/xargs -0 /bin/rm"
    );
}

/// Makes a directory one that only an administrator can change, for whoever runs this.
fn close(directory: &Path) {
    fs::create_dir_all(directory.join(".ferro-write-test")).unwrap();
}

#[test]
fn a_package_leaves_before_the_next_one_arrives() {
    let system = TempDir::new("caskroom-system");
    let root = system.path().to_path_buf();
    let volume = root.display().to_string();
    let mut world = World::with(false, move |call| {
        let args: Vec<_> = call.args.iter().map(|a| a.to_string_lossy()).collect();
        match call.program.file_name()?.to_str()? {
            // The vendor puts the same file in the same place.
            "installer" => {
                fs::write(root.join("helper"), "installed").unwrap();
                says("")
            }
            "pkgutil" if args[0].starts_with("--pkgs=") => says("com.example.pkg\n"),
            "pkgutil" if args[0] == "--pkg-info-plist" => says(&format!(
                "<key>volume</key><string>{volume}</string>\
                 <key>install-location</key><string>/</string>"
            )),
            "pkgutil" if args[0] == "--files" => says("helper\n"),
            "xargs" if args.iter().any(|a| a == "/bin/rm") => {
                let expected = root.join("helper").display().to_string() + "\0";
                assert_eq!(call.input, expected.as_bytes());
                fs::remove_file(root.join("helper")).unwrap();
                says("")
            }
            "pkgutil" | "true" => says(""),
            _ => None,
        }
    });
    world.administrator = true;
    let artifacts = [
        json!({"uninstall": [{"pkgutil": "com.example.pkg"}]}),
        json!({"pkg": ["x.pkg"]}),
    ];
    let package = |version| Order {
        file_name: "x.pkg",
        ..order("x", version, &artifacts)
    };
    world.install(&package("1"), b"xar!").unwrap();
    world.upgrade(&package("2"), b"xar!").unwrap();
    assert!(system.path().join("helper").exists());

    // Without the password, nothing is forgotten.
    let known = std::mem::replace(&mut world.mac.reply, Box::new(|_| None));
    world.mac.reply = Box::new(move |call| if call.root { fails("") } else { known(call) });
    world.uninstall("x").unwrap_err();
    assert!(installed(&world.prefix, "x").is_some());
}

/// What was accepted stays so when what is there changes by itself, and only then.
#[test]
fn a_shorter_list_was_accepted_with_the_whole() {
    let system = TempDir::new("caskroom-system");
    let vendor = system.path().join("Vendor");
    for count in [3, 20] {
        let volume = system.path().display().to_string();
        let mut world = World::with(false, move |call| {
            let args: Vec<_> = call.args.iter().map(|a| a.to_string_lossy()).collect();
            match call.program.file_name()?.to_str()? {
                "pkgutil" if args[0].starts_with("--pkgs=") => says("com.example.pkg\n"),
                "pkgutil" if args[0] == "--pkg-info-plist" => says(&format!(
                    "<key>volume</key><string>{volume}</string>\
                     <key>install-location</key><string>/</string>"
                )),
                "pkgutil" if args[0] == "--files" => {
                    let files = (0..count).map(|n| format!("Vendor/{n}\n"));
                    says(&format!("Vendor\n{}", files.collect::<String>()))
                }
                "installer" | "pkgutil" | "true" => says(""),
                "xargs" if args.iter().any(|a| a == "/bin/rm") => {
                    for path in call
                        .input
                        .split(|byte| *byte == 0)
                        .filter(|p| !p.is_empty())
                    {
                        let _ = fs::remove_file(std::str::from_utf8(path).unwrap());
                    }
                    says("")
                }
                "xargs" => says(""),
                _ => None,
            }
        });
        world.administrator = true;
        let artifacts = [
            json!({"uninstall": [{"pkgutil": "com.example.pkg"}]}),
            json!({"pkg": ["x.pkg"]}),
        ];
        let package = Order {
            file_name: "x.pkg",
            ..order("x", "1", &artifacts)
        };
        fs::create_dir_all(&vendor).unwrap();
        for file in 1..count {
            fs::write(vendor.join(file.to_string()), "").unwrap();
        }
        world.install(&package, b"xar!").unwrap();
        let cask = installed(&world.prefix, "x").unwrap();
        let consent = || crate::cask::removal(&world.context(), &cask).unwrap();
        let accepted = consent();
        let beyond = || consent().beyond([&accepted].into_iter());
        fs::write(vendor.join(".DS_Store"), "").unwrap();
        assert_eq!(beyond(), None);
        fs::remove_file(vendor.join("1")).unwrap();
        assert_eq!(beyond(), None);
        // As many as before, but not the same.
        fs::write(vendor.join("0"), "").unwrap();
        assert!(beyond().unwrap().contains("/bin/rm"));
        assert!(consent().beyond([].into_iter()).is_some());
        world.uninstall("x").unwrap();
        assert_eq!(fs::read_dir(&vendor).unwrap().count(), 0);
    }
}

/// macOS watches what is written in an application.
#[test]
fn nothing_is_written_in_an_application_to_foresee() {
    use std::os::unix::fs::MetadataExt;
    let world = World::new(false);
    let artifacts = [
        json!({"app": ["X.app"]}),
        json!({"uninstall": [{"delete": "$APPDIR/X.app/Contents/MacOS/x"}]}),
    ];
    let first = order("x", "1", &artifacts);
    let content = bundle("1", "com.example.x");
    world.install(&first, &content).unwrap();
    let app = world.path("Applications/X.app");
    let directories = [
        app.clone(),
        app.join("Contents"),
        app.join("Contents/MacOS"),
    ];
    // The time it changed cannot be set back.
    let times = || {
        directories
            .each_ref()
            .map(|dir| dir.metadata().map(|m| (m.ctime(), m.ctime_nsec())).unwrap())
    };
    let before = times();
    std::thread::sleep(Duration::from_millis(20));
    let cask = installed(&world.prefix, "x").unwrap();
    let next = order("x", "2", &artifacts);
    world.runs(&next);
    world.removal(&cask);
    check(&world.context(), &next).unwrap();
    can_be_removed(&world.context(), &cask).unwrap();
    assert_eq!(times(), before);
}

#[test]
fn what_the_new_version_brings_is_not_thrown_away() {
    let mut world = World::new(true);
    let nvs = world.home.join(".nvs");
    let made = nvs.clone();
    world.mac.reply = Box::new(move |call| {
        if !call.program.ends_with("install.sh") {
            return None;
        }
        fs::create_dir_all(&made).unwrap();
        fs::write(made.join("nvs.sh"), "new").unwrap();
        says("")
    });
    world.vendor_programs = true;
    let artifacts = [
        json!({"uninstall": [{"trash": "~/.nvs"}]}),
        json!({"installer": [{"script": {"executable": "install.sh"}}]}),
    ];
    let archive = zip(&[Entry::file("install.sh", ""), Entry::file("x", "")]);
    let first = order("nvs", "1", &artifacts);
    world.install(&first, &archive).unwrap();
    let second = order("nvs", "2", &artifacts);
    world.upgrade(&second, &archive).unwrap();
    assert!(nvs.join("nvs.sh").exists());

    // Nor an application that its cask also names there.
    let artifacts = [
        json!({"uninstall": [{"trash": "$APPDIR/X.app"}]}),
        json!({"app": ["X.app"]}),
    ];
    let first = order("x", "1.0", &artifacts);
    world
        .install(&first, &bundle("1.0", "com.example.x"))
        .unwrap();
    let second = order("x", "2.0", &artifacts);
    world
        .upgrade(&second, &bundle("2.0", "com.example.x"))
        .unwrap();
    let app = world.path("Applications/X.app");
    assert!(app.join("Contents/only-2.0").exists());
}

/// What nobody can allow is refused by the plan, and not once other things are done.
#[test]
fn what_only_an_administrator_can_replace_is_known_before() {
    let mut world = World::new(false);
    let first = [json!({"app": ["X.app"]})];
    let first = order("x", "1.0", &first);
    world
        .install(&first, &bundle("1.0", "com.example.x"))
        .unwrap();
    let app = world.path("Applications/X.app");
    let mode = |mode| fs::set_permissions(&app, fs::Permissions::from_mode(mode)).unwrap();
    let second = [json!({"app": ["X.app"]})];
    let second = order("x", "2.0", &second);
    let there = installed(&world.prefix, "x").unwrap();
    check(&world.context(), &second).unwrap();
    mode(0o555);
    // Nothing is closed to `root`.
    if !ferro_platform::may_write(&app) {
        for error in [
            check(&world.context(), &second).unwrap_err(),
            can_be_removed(&world.context(), &there).unwrap_err(),
        ] {
            let said = error.to_string();
            assert!(said.contains("X.app, which was not allowed"), "{said}");
        }
        world.administrator = true;
        check(&world.context(), &second).unwrap();
        can_be_removed(&world.context(), &there).unwrap();
        world.administrator = false;
    }
    mode(0o755);
    world.uninstall("x").unwrap();

    // What the older version deletes, where the next one goes.
    let closed = world.path("vendor");
    let deleting = |place: &str| {
        let target = closed.join("suite/x").display().to_string();
        [
            json!({"uninstall": [{"delete": closed.join(place).display().to_string()}]}),
            json!({"binary": ["x", {"target": target}]}),
        ]
    };
    let archive = zip(&[Entry::bin("x", "x"), Entry::file("y", "y")]);
    for (place, refused) in [("suite", true), ("other", false)] {
        fs::create_dir_all(closed.join(place)).unwrap();
        let artifacts = deleting(place);
        world
            .install(&order("tool", "1", &artifacts), &archive)
            .unwrap();
        close(&closed);
        let next = order("tool", "2", &artifacts);
        let checked = check(&world.context(), &next).map_err(|error| error.to_string());
        let said = checked.err().unwrap_or_default();
        assert_eq!(
            said.contains("suite, which was not allowed"),
            refused,
            "{said}"
        );
        assert_eq!(said.is_empty(), !refused, "{said}");
        world.administrator = true;
        check(&world.context(), &next).unwrap();
        world.administrator = false;
        fs::remove_dir(closed.join(".ferro-write-test")).unwrap();
        world.uninstall("tool").unwrap();
    }

    // Where no right that is given would help, none is asked for.
    let artifacts = [
        json!({"uninstall": [{"delete": "$APPDIR/X.app"}]}),
        json!({"app": ["X.app"]}),
    ];
    let first = order("x", "1.0", &artifacts);
    world
        .install(&first, &bundle("1.0", "com.example.x"))
        .unwrap();
    close(&world.path("Applications"));
    let error = check(&world.context(), &order("x", "2.0", &artifacts)).unwrap_err();
    assert!(
        error.to_string().contains("its application goes in"),
        "{error}"
    );
}

#[test]
fn a_link_of_the_administrator_stays_when_it_is_the_same() {
    let world = World::new(false);
    let local = world.path("local/bin");
    fs::create_dir_all(&local).unwrap();
    let target = local.join("x").display().to_string();
    let linking = |source: &str| {
        [
            json!({"app": ["X.app"]}),
            json!({"binary": [format!("$APPDIR/X.app/Contents/{source}"), {"target": target}]}),
        ]
    };
    let same = linking("MacOS/x");
    let first = order("x", "1.0", &same);
    world
        .install(&first, &bundle("1.0", "com.example.x"))
        .unwrap();
    close(&local);
    let second = order("x", "2.0", &same);
    let done = world.upgrade(&second, &bundle("2.0", "com.example.x"));
    assert_eq!(done.unwrap().remaining, [""; 0]);

    // One that leads elsewhere is made again.
    let other = linking("Info.plist");
    let third = order("x", "3.0", &other);
    let done = world.upgrade(&third, &bundle("3.0", "com.example.x"));
    let remaining = done.unwrap().remaining;
    let commands: Vec<_> = remaining
        .iter()
        .filter_map(|c| c.split(' ').nth(1))
        .collect();
    assert_eq!(commands, ["/bin/rm", "/bin/ln"]);
}

#[test]
fn what_steps_move_comes_back() {
    let mut world = World::new(true);
    let broken = std::rc::Rc::new(std::cell::Cell::new(false));
    let base = world.path("brew/Caskroom/conda/base");
    let (fail, made) = (broken.clone(), base.clone());
    world.mac.reply = Box::new(move |call| {
        if !call.program.ends_with("conda.sh") {
            return None;
        }
        fs::create_dir_all(made.join("envs")).unwrap();
        if fail.get() { fails("") } else { says("") }
    });
    world.vendor_programs = true;
    // As `miniconda` does, for the environments the user made.
    let aside = world.home.join("envs").display().to_string();
    let guards = |path: &str| json!([{"path": path, "condition": "if_exists", "id": "1"}]);
    let artifacts = [
        json!({"uninstall_preflight_steps": [{"steps": [
            {"type": "move", "source": {"base": "caskroom_path", "path": "base/envs"},
                "target": {"path": aside}, "overwrite": true,
                "guards": guards("{{caskroom_path}}/base/envs")},
        ]}]}),
        json!({"uninstall": [{"delete": "$HOMEBREW_PREFIX/Caskroom/conda/base"}]}),
        json!({"installer": [{"script": {"executable": "conda.sh"}}]}),
        json!({"postflight_steps": [{"steps": [
            {"type": "remove", "paths": [{"base": "caskroom_path", "path": "base/envs"}],
                "recursive": true, "guards": guards(&aside)},
            {"type": "move", "source": {"path": aside}, "overwrite": true,
                "target": {"base": "caskroom_path", "path": "base/envs"}, "guards": guards(&aside)},
        ]}]}),
    ];
    let archive = zip(&[Entry::file("conda.sh", ""), Entry::file("x", "")]);
    let first = order("conda", "1", &artifacts);
    world.install(&first, &archive).unwrap();
    fs::write(base.join("envs/mine"), "work").unwrap();
    let before = world.state();
    broken.set(true);
    let second = order("conda", "2", &artifacts);
    world.upgrade(&second, &archive).unwrap_err();
    assert_eq!(world.state(), before);
    broken.set(false);
    world.upgrade(&second, &archive).unwrap();
    assert_eq!(fs::read_to_string(base.join("envs/mine")).unwrap(), "work");
}

#[test]
fn a_removal_does_only_what_was_allowed() {
    let world = World::new(false);
    let steps = |step: Value| json!({"uninstall_preflight_steps": [{"steps": [step]}]});
    // As Homebrew installed them, with everything allowed.
    let put = |token: &str, artifact: Value| {
        let artifacts = [artifact];
        let mut context = world.context();
        (context.administrator, context.vendor_programs) = (true, true);
        let order = order(token, "1", &artifacts);
        let staged = stage(&context, &order, &world.download(b"x")).unwrap();
        install(&context, &order, staged).unwrap();
        world.mac.calls.borrow_mut().clear();
    };
    let run = json!({"type": "run", "command": {"path": "/bin/zpool"}, "sudo": true});
    put("zfs", steps(run));
    let error = world.uninstall("zfs").unwrap_err();
    assert!(error.to_string().contains("not allowed"), "{error}");
    assert_eq!(*world.mac.calls.borrow(), []);

    // What names nothing in particular would be about everything.
    let end = json!({"type": "terminate_process", "name": "", "match": "full"});
    put("a", steps(end));
    let forget = json!({"type": "delete_keychain_certificate", "name": ""});
    put("b", steps(forget));
    put(
        "c",
        json!({"uninstall": [{"pkgutil": ".*", "launchctl": "*", "quit": "*"}]}),
    );
    for token in ["a", "b", "c"] {
        world.uninstall(token).unwrap();
        assert_eq!(*world.mac.calls.borrow(), [], "{token}");
    }

    // A file that has something else.
    let mine = world.home.join("mine");
    fs::write(&mine, "text").unwrap();
    let paths = json!([{"path": mine.display().to_string()}]);
    let remove = |text: &str| json!({"type": "remove", "paths": paths, "content_contains": text});
    put("charm", steps(remove("other")));
    world.uninstall("charm").unwrap();
    assert!(mine.exists());
    put("charm", steps(remove("ex")));
    world.uninstall("charm").unwrap();
    assert!(!mine.exists());
}

#[test]
fn only_the_certificate_of_the_cask_goes() {
    let world = World::with(false, |call| match call.program.file_name()?.to_str()? {
        "openssl" => says("sha256 Fingerprint=AA:01\n"),
        "security" => says("SHA-256 hash: AA01\nSHA-256 hash: BB02\n"),
        _ => None,
    });
    let certificate = world.home.join("ca.pem");
    let file = json!({"path": certificate.display().to_string()});
    let artifacts = [json!({"uninstall_postflight_steps": [{"steps": [
        {"type": "delete_keychain_certificate", "name": "127.0.0.1", "matching_certificate": file},
    ]}]})];
    for there in [false, true] {
        world.install(&order("x", "1", &artifacts), b"x").unwrap();
        if there {
            fs::write(&certificate, "").unwrap();
        }
        let remaining = world.uninstall("x").unwrap().remaining;
        let expected = "sudo /usr/bin/security delete-certificate -Z AA01".to_owned();
        assert_eq!(remaining, Vec::from_iter(there.then_some(expected)));
    }
}

#[test]
fn a_file_that_steps_change_comes_back() {
    let world = World::new(true);
    let settings = world.home.join("settings");
    fs::write(&settings, "mine").unwrap();
    let link = world.home.join("link");
    symlink("settings", &link).unwrap();
    let before = world.state();
    let path = |path: &Path| json!({"path": path.display().to_string()});
    let artifacts = [
        json!({"preflight_steps": [{"steps": [
            {"type": "inreplace", "path": path(&settings), "before": "mine", "after": "theirs"},
            {"type": "write", "path": path(&settings), "content": "all", "overwrite": true},
            {"type": "symlink", "source": path(Path::new("/x")), "target": path(&link), "force": true},
        ]}]}),
        json!({"binary": ["none"]}),
    ];
    let archive = zip(&[Entry::file("a", ""), Entry::file("b", "")]);
    let broken = order("x", "1", &artifacts);
    world.install(&broken, &archive).unwrap_err();
    let mut after = world.state();
    after.retain(|path, what| before.contains_key(path) || what != "/");
    assert_eq!(after, before);
    let whole = order("x", "1", &artifacts[..1]);
    world.install(&whole, &archive).unwrap();
    assert_eq!(fs::read_to_string(&settings).unwrap(), "all");
}

#[test]
fn a_file_that_a_step_copies_over_comes_back() {
    let world = World::new(true);
    let (settings, folder) = (world.home.join("settings"), world.home.join("folder"));
    fs::write(&settings, "mine").unwrap();
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("a"), "mine too").unwrap();
    let before = world.state();
    let path = |path: &Path| json!({"path": path.display().to_string()});
    let theirs = |name: &str| json!({"base": "staged_path", "path": name});
    let artifacts = [
        json!({"preflight_steps": [{"steps": [
            {"type": "copy", "source": theirs("a"), "target": path(&settings)},
            {"type": "copy", "source": theirs("a"), "target": path(&folder)},
            {"type": "copy", "source": theirs("b"), "target": path(&folder)},
        ]}]}),
        json!({"binary": ["none"]}),
    ];
    let archive = zip(&[Entry::file("a", "theirs"), Entry::file("b", "theirs")]);
    world
        .install(&order("x", "1", &artifacts), &archive)
        .unwrap_err();
    let mut after = world.state();
    after.retain(|path, what| before.contains_key(path) || what != "/");
    assert_eq!(after, before);
    world
        .install(&order("x", "1", &artifacts[..1]), &archive)
        .unwrap();
    assert_eq!(fs::read_to_string(&settings).unwrap(), "theirs");
    assert_eq!(fs::read_to_string(folder.join("a")).unwrap(), "theirs");
}

/// What the older version throws away leaves before the new one writes there.
#[test]
fn an_upgrade_keeps_what_its_steps_write() {
    let world = World::new(true);
    let support = world.home.join("Library/Application Support/X");
    let place = json!({"path": support.join("new").display().to_string()});
    let artifacts = [
        json!({"uninstall": [{"trash": "~/Library/Application Support/X"}]}),
        json!({"app": ["X.app"]}),
        json!({"postflight_steps": [{"steps": [
            {"type": "write", "path": place, "content": "new", "overwrite": true},
        ]}]}),
    ];
    let first = order("x", "1", &artifacts[..2]);
    world
        .install(&first, &bundle("1", "com.example.x"))
        .unwrap();
    fs::create_dir_all(&support).unwrap();
    fs::write(support.join("old"), "old").unwrap();
    let second = order("x", "2", &artifacts);
    world
        .upgrade(&second, &bundle("2", "com.example.x"))
        .unwrap();
    assert_eq!(fs::read_to_string(support.join("new")).unwrap(), "new");
    assert!(!support.join("old").exists());
}

#[test]
fn names_do_not_lead_elsewhere() {
    let world = World::new(false);
    let artifacts = [json!({"generate_completions_from_executable":
        ["x", {"base_name": "../../../home/x", "shells": ["bash"]}]})];
    check(&world.context(), &order("x", "1", &artifacts)).unwrap_err();

    // The characters of a pattern are only those of a name.
    let artifacts = [
        json!({"preflight_steps": [{"steps": [
            {"type": "move_contents", "source": {"base": "staged_path", "path": "."},
                "target": {"base": "staged_path", "path": "Virtual ]["}},
        ]}]}),
        json!({"suite": ["Virtual ]["]}),
    ];
    let suite = order("v", "1", &artifacts);
    let archive = zip(&[Entry::file("a", ""), Entry::file("b", "")]);
    world.install(&suite, &archive).unwrap();
    assert!(world.path("Applications/Virtual ][/a").exists());

    // A link that climbs out through another one.
    let archive = world.download(&zip(&[
        Entry::file("a/b/c/file", ""),
        Entry::symlink("a/b/c/top", "../../.."),
        Entry::symlink("out", "a/b/c/top/../../.."),
    ]));
    let error = stage(&world.context(), &suite, &archive).unwrap_err();
    assert!(error.to_string().contains("leads out of it"), "{error}");
}

#[test]
fn a_pattern_of_everything_finds_nothing() {
    // Only looked at: nothing is removed here.
    let world = World::new(true);
    for dir in ["home/Library/Caches/x/1", "home/work", "Applications/X.app"] {
        fs::create_dir_all(world.path(dir)).unwrap();
    }
    let context = world.context();
    let found = |pattern: &str| {
        let (paths, _) = uninstall::paths(&context, pattern).unwrap_or_default();
        paths.len()
    };
    for pattern in [
        "",
        "~",
        "~/*",
        "~/.*",
        "~/Library/Caches/*",
        "~/Library/Caches/?",
        "$APPDIR",
        "$APPDIR/",
        "$APPDIR/*",
        "Library",
        "~/work/../Library",
    ] {
        assert_eq!(found(pattern), 0, "{pattern}");
    }
    for pattern in ["~/work", "~/Library/Caches/x*", "~/Library/Caches/x/*"] {
        assert_eq!(found(pattern), 1, "{pattern}");
    }

    // The home directory may be a link, and what is there called by its real name.
    let link = world.path("link");
    symlink(&world.home, &link).unwrap();
    let context = Context {
        home: &link,
        ..context
    };
    for path in ["Library", "Library/Keychains/x", "Library/Caches"] {
        assert!(context.protected(&world.home.join(path)), "{path}");
    }
}

#[test]
fn a_hard_link_is_to_a_file_of_the_archive() {
    let world = World::new(false);
    let artifacts = [json!({"app": ["X.app"]})];
    let archive = world.download(&tar_gz(&[
        Entry::file("X.app/a", ""),
        Entry::Hardlink {
            path: "X.app/b".into(),
            target: "../../../home/key".into(),
        },
    ]));
    let error = stage(&world.context(), &order("x", "1", &artifacts), &archive).unwrap_err();
    assert!(error.to_string().contains("out of it"), "{error}");
    assert_eq!(world.mac.ran("tar"), [""; 0]);
}

#[test]
fn what_holds_the_application_leaves_before_the_next_one_arrives() {
    let world = World::new(true);
    let artifacts = [
        json!({"uninstall": [{"trash": "$APPDIR/Suite"}]}),
        json!({"app": ["X.app", {"target": "Suite/X.app"}]}),
    ];
    let first = order("x", "1.0", &artifacts);
    let bytes = bundle("1.0", "com.example.x");
    world.install(&first, &bytes).unwrap();
    let second = order("x", "2.0", &artifacts);
    let bytes = bundle("2.0", "com.example.x");
    world.upgrade(&second, &bytes).unwrap();
    let app = world.path("Applications/Suite/X.app");
    assert!(app.join("Contents/only-2.0").exists());
}

#[test]
fn a_program_that_removes_is_made_executable() {
    let mut world = World::with(true, |call| {
        call.program.ends_with("remove.sh").then(Answer::default)?;
        let mode = fs::metadata(&call.program).unwrap().permissions().mode();
        if mode & 0o111 == 0 { None } else { says("") }
    });
    world.vendor_programs = true;
    let artifacts = [json!({"uninstall": [{"script": {"executable": "remove.sh"}}]})];
    let archive = zip(&[Entry::file("remove.sh", ""), Entry::file("x", "")]);
    let order = order("x", "1", &artifacts);
    world.install(&order, &archive).unwrap();
    world.uninstall("x").unwrap();
    assert_eq!(world.mac.ran("remove.sh").len(), 1);
}

#[test]
fn an_application_that_is_closed_to_the_user_is_replaced_whole() {
    let world = World::new(false);
    let artifacts = [json!({"app": ["X.app"]})];
    let first = order("x", "1.0", &artifacts);
    let bytes = bundle("1.0", "com.example.x");
    world.install(&first, &bytes).unwrap();
    let app = world.path("Applications/X.app");
    close(&app);
    let second = order("x", "2.0", &artifacts);
    let bytes = bundle("2.0", "com.example.x");
    world.upgrade(&second, &bytes).unwrap();
    assert!(app.join("Contents/only-2.0").exists());
    assert!(!app.join(".ferro-write-test").exists());
}

/// Does for real what the administrator is asked to do to files.
fn as_root(call: &Call) -> Option<Answer> {
    let name = call.program.file_name()?.to_str()?;
    if !call.root || !["mv", "mkdir", "rmdir", "rm", "ln"].contains(&name) {
        return (call.program.ends_with("true") || call.program.ends_with("chown"))
            .then(|| says(""))?;
    }
    let directories = call.args.iter().map(Path::new).filter(|path| path.is_dir());
    if name == "rmdir" {
        for directory in directories.filter(|dir| fs::read_dir(dir).unwrap().count() == 1) {
            let _ = fs::remove_dir_all(directory.join(".ferro-write-test"));
        }
    }
    let done = std::process::Command::new(name).args(&call.args).output();
    let done = done.unwrap();
    assert!(done.status.success(), "{}: {done:?}", call.shown());
    if name == "mkdir" {
        close(Path::new(call.args.last().unwrap()));
    }
    says("")
}

fn driver(version: &str) -> Vec<u8> {
    zip(&[
        Entry::file("X.app/Contents/x", version),
        Entry::file("X.driver/Contents/driver", version),
    ])
}

/// With what `more` says, an application and a driver in `/Library`.
fn with_a_driver(world: &World, more: &[Value]) -> Vec<Value> {
    let target = world.library.join("Audio/Vendor/X.driver");
    let mut all = vec![
        json!({"app": ["X.app"]}),
        json!({"artifact": ["X.driver", {"target": target}]}),
    ];
    all.extend_from_slice(more);
    all
}

/// A Mac where only the administrator changes `/Library`.
fn closed_mac() -> World {
    let mut world = World::with(false, as_root);
    (world.administrator, world.vendor_programs) = (true, true);
    close(&world.library.join("Audio"));
    world
}

#[test]
fn what_is_for_all_the_users_is_put_by_the_administrator() {
    let mut world = closed_mac();
    let before = world.state();
    let artifacts = with_a_driver(&world, &[]);
    let first = order("x", "1", &artifacts);
    let target = world.library.join("Audio/Vendor/X.driver");
    let read = || fs::read_to_string(target.join("Contents/driver")).unwrap();

    world.administrator = false;
    let error = world.install(&first, &driver("1")).unwrap_err().to_string();
    assert!(
        error.contains("only an administrator can change") && error.contains("not allowed"),
        "{error}"
    );
    assert_eq!(world.state(), before);
    world.administrator = true;

    // Nothing of what the user has there is replaced.
    fs::create_dir_all(&target).unwrap();
    let error = world.install(&first, &driver("1")).unwrap_err();
    assert!(matches!(error, BrewError::Occupied { .. }), "{error}");
    fs::remove_dir_all(target.parent().unwrap()).unwrap();

    world.install(&first, &driver("1")).unwrap();
    assert_eq!(read(), "1");
    // What Homebrew finds it by.
    let link = world.path("brew/Caskroom/x/1/X.driver");
    assert_eq!(fs::read_link(&link).unwrap(), target);
    let (parent, target) = (target.parent().unwrap().display(), target.display());
    let ran = [world.mac.ran("mkdir"), world.mac.ran("mv")].concat();
    assert_eq!(
        ran,
        [
            format!("sudo /bin/mkdir -p -- {parent}"),
            format!("sudo /bin/mv -- {} {target}", link.display()),
        ]
    );

    // The directory of the older version is filled again, as for an application: its files
    // are the user's.
    world
        .upgrade(&order("x", "2", &artifacts), &driver("2"))
        .unwrap();
    assert_eq!((read().as_str(), world.mac.ran("mv").len()), ("2", 1));

    world.administrator = false;
    let installed = world.state();
    let error = world.uninstall("x").unwrap_err().to_string();
    assert!(error.contains("not allowed"), "{error}");
    assert_eq!(world.state(), installed);
    world.administrator = true;
    let done = world.uninstall("x").unwrap();
    assert_eq!((done.notes.len(), done.remaining.len()), (0, 0), "{done:?}");
    // Its directory could be of the system: it stays, as with Homebrew.
    assert_eq!(world.mac.ran("rmdir"), [""; 0]);
    fs::remove_dir_all(world.library.join("Audio/Vendor")).unwrap();
    let mut after = world.state();
    after.retain(|path, what| before.contains_key(path) || what != "/" || path.contains("Library"));
    assert_eq!(after, before);

    // What somebody took away already needs nobody.
    world.install(&first, &driver("1")).unwrap();
    fs::remove_dir_all(world.library.join("Audio/Vendor")).unwrap();
    world.administrator = false;
    let done = world.uninstall("x").unwrap();
    assert!(done.notes[0].contains("was not there any more"), "{done:?}");
}

#[test]
fn what_the_administrator_did_is_undone_with_the_rest() {
    let mut world = closed_mac();
    let before = world.state();
    let target = world.library.join("Audio/Vendor/X.driver");
    let steps = |step: Value| json!({"postflight_steps": [{"steps": [step]}]});
    let given = steps(
        json!({"type": "set_ownership", "user": "root", "group": "wheel",
                             "paths": [{"path": target}]}),
    );
    let broken = steps(json!({"type": "run", "command": {"base": "appdir", "path": "X.app/none"}}));
    let good = with_a_driver(&world, std::slice::from_ref(&given));
    let bad = with_a_driver(&world, &[given, broken]);
    let error = world
        .install(&order("x", "1", &bad), &driver("1"))
        .unwrap_err();
    // Told as a failure of the whole, whose cause is said.
    let error = error.to_string();
    assert!(
        error.starts_with("x, step 1 (`run`): ") && error.ends_with("X.app/none` failed: no"),
        "{error}"
    );
    let mut after = world.state();
    after.retain(|path, what| before.contains_key(path) || what != "/" || path.contains("Library"));
    assert_eq!(after, before);
    let owners = world.mac.ran("chown");
    let place = target.display();
    assert_eq!(
        owners,
        [
            format!("sudo /usr/sbin/chown -R -- root:wheel {place}"),
            format!("sudo /usr/sbin/chown -R -- ada {place}"),
        ]
    );

    // The older version comes back, whoever its files belong to.
    world
        .install(&order("x", "1", &good), &driver("1"))
        .unwrap();
    close(&target);
    let before = world.state();
    world
        .upgrade(&order("x", "2", &bad), &driver("2"))
        .unwrap_err();
    assert_eq!(world.state(), before);
    world
        .upgrade(&order("x", "2", &good), &driver("2"))
        .unwrap();
    let read = || fs::read_to_string(target.join("Contents/driver")).unwrap();
    assert_eq!(read(), "2");
    assert!(!target.join(".ferro-write-test").exists());

    // Interrupted, the journal knows what had been moved.
    let operation = crate::pour::operation(&world.prefix, "x");
    let mut journal = Journal::open(&operation, "x").unwrap();
    let aside = operation.join("root-0");
    journal
        .rename_by(&target, &aside, || fs::rename(&target, &aside))
        .unwrap();
    drop(journal);
    assert!(!target.exists());
    let recovered = crate::pour::recover(&world.prefix).unwrap();
    assert_eq!((&*recovered[0].problems, &*read()), (&[][..], "2"));
    let before = world.state();

    // The password refused, nothing changes.
    world.mac.reply = Box::new(|call| if call.root { fails("") } else { None });
    world.uninstall("x").unwrap_err();
    assert_eq!(world.state(), before);
}

#[test]
fn a_program_of_the_vendor_finishes_an_installation() {
    let mut world = World::with(false, |call| {
        call.program.ends_with("finish").then(|| says(""))?
    });
    let run = |command: Value, more: Value| {
        let mut step = json!({"type": "run", "command": command});
        let more = more.as_object().unwrap().clone();
        step.as_object_mut().unwrap().extend(more);
        json!({"postflight_steps": [{"steps": [step]}]})
    };
    let finish = json!({"base": "appdir", "path": "X.app/finish"});
    let put = |world: &World, step: Value| {
        let artifacts = [json!({"app": ["X.app"]}), step];
        let archive = zip(&[Entry::file("X.app/finish", "")]);
        world.install(&order("x", "1.2.3", &artifacts), &archive)
    };
    let before = world.state();
    let error = put(&world, run(finish.clone(), json!({}))).unwrap_err();
    assert!(error.to_string().contains("was not allowed"), "{error}");
    world.vendor_programs = true;
    let error = put(&world, run(finish.clone(), json!({"sudo": true}))).unwrap_err();
    assert!(
        error.to_string().contains("only an administrator"),
        "{error}"
    );

    let step = run(
        finish.clone(),
        json!({"args": ["{{version.major}}", "$(id) *", "{{HOMEBREW_PREFIX}}/bin", "{{staged_path}}"],
               "env": {"A": "{{token}}"}}),
    );
    put(&world, step).unwrap();
    let brew = world.path("brew").display().to_string();
    let call = world.mac.calls.borrow().last().unwrap().clone();
    let staged = format!("{brew}/Caskroom/x/1.2.3");
    // As they are: no shell reads them.
    assert_eq!(call.args, ["1", "$(id) *", &format!("{brew}/bin"), &staged]);
    assert_eq!(call.program, world.path("Applications/X.app/finish"));
    let path = format!("{brew}/bin:{brew}/sbin:/usr/bin:/bin:/usr/sbin:/sbin");
    let set =
        [("A", "x"), ("PATH", &path)].map(|(name, value)| (name.to_owned(), value.to_owned()));
    assert_eq!((call.env, call.root), (set.to_vec(), false));
    world.uninstall("x").unwrap();

    // Where it runs, what it reads, and where what it prints goes.
    let input = world.path("home/input");
    let at = json!({
        "chdir": {"base": "staged_path", "path": "."},
        "stdin_path": {"path": input},
        "stdout_path": {"base": "home", "path": "made/by/it.txt"},
    });
    put(&world, run(finish.clone(), at)).unwrap();
    let call = world.mac.calls.borrow().last().unwrap().clone();
    let directory = call.directory.clone().unwrap();
    assert_eq!(
        directory.components().collect::<PathBuf>(),
        Path::new(&staged)
    );
    assert_eq!(call.reads.as_deref(), Some(&*input));
    assert!(call.typed().contains("cd "), "{}", call.typed());
    assert_eq!(fs::read(world.path("home/made/by/it.txt")).unwrap(), b"");
    world.uninstall("x").unwrap();
    let out = json!({"stdout_path": {"path": "/etc/it.txt"}});
    let error = put(&world, run(finish.clone(), out)).unwrap_err();
    assert!(
        error.to_string().contains("not a place for casks"),
        "{error}"
    );

    // With `sudo`, what it is shown to be is all it is given.
    world.administrator = true;
    let step = run(finish.clone(), json!({"sudo": true, "env": {"A": "b"}}));
    put(&world, step).unwrap();
    let call = world.mac.calls.borrow().last().unwrap().typed();
    let program = world.path("Applications/X.app/finish");
    assert_eq!(call, format!("sudo /usr/bin/env A=b {}", program.display()));
    world.uninstall("x").unwrap();

    // One of the system, by its name.
    put(&world, run(json!({"path": "true"}), json!({}))).unwrap();
    assert!(
        world
            .mac
            .calls
            .borrow()
            .last()
            .unwrap()
            .program
            .is_absolute()
    );
    world.uninstall("x").unwrap();

    let mut empty = world.state();
    empty.retain(|path, what| before.contains_key(path) || what != "/");
    let none = json!({"base": "appdir", "path": "X.app/none"});
    let error = put(&world, run(none.clone(), json!({}))).unwrap_err();
    assert!(error.to_string().contains("(`run`)"), "{error}");
    let mut after = world.state();
    after.retain(|path, what| before.contains_key(path) || what != "/");
    assert_eq!(after, empty);
    // Unless its failure does not matter.
    let done = put(&world, run(none, json!({"allow_failure": true}))).unwrap();
    assert!(done.notes[0].ends_with("failed: no"), "{done:?}");
}

#[test]
fn only_the_owner_of_what_is_its_own_changes() {
    let mut world = World::with(false, as_root);
    (world.administrator, world.vendor_programs) = (true, true);
    let owned = |world: &World, token: &str, step: Value| {
        let artifacts = [
            json!({"app": ["X.app"]}),
            json!({"postflight_steps": [{"steps": [step]}]}),
        ];
        let archive = zip(&[Entry::file("X.app/x", "")]);
        world.install(&order(token, "1", &artifacts), &archive)
    };
    let step = |path: &str| json!({"type": "set_ownership", "paths": [{"path": path}]});
    // What the user has already is not asked for, nor what is not there.
    owned(&world, "a", step("{{appdir}}/X.app")).unwrap();
    world.uninstall("a").unwrap();
    owned(&world, "a", step("/usr/local/none")).unwrap();
    world.uninstall("a").unwrap();
    assert_eq!(world.mac.ran("chown"), [""; 0]);

    let mut given = step("{{appdir}}/X.app");
    given["user"] = json!("root");
    owned(&world, "a", given).unwrap();
    let app = world.path("Applications/X.app").display().to_string();
    assert_eq!(
        world.mac.ran("chown"),
        [format!("sudo /usr/sbin/chown -R -- root:staff {app}")]
    );
    world.uninstall("a").unwrap();

    // A directory of all, alone or not; and what leads to one.
    let lead = world.home.join("lead");
    symlink("/usr/lib", &lead).unwrap();
    for (path, alone, allowed) in [
        ("/usr/local/lib", true, true),
        ("/usr/local/lib", false, false),
        ("/usr/lib", true, false),
        ("/usr/local", true, false),
        ("~/lead", false, false),
        ("{{HOMEBREW_PREFIX}}/bin", false, false),
    ] {
        // Some Macs have nothing there.
        if path.starts_with('/') && !Path::new(path).is_dir() {
            continue;
        }
        let mut step = step(path);
        step["non_recursive"] = json!(alone);
        step["user"] = json!("root");
        let done = owned(&world, "a", step);
        assert_eq!(done.is_ok(), allowed, "{path}: {done:?}");
        match done {
            Ok(_) => drop(world.uninstall("a").unwrap()),
            Err(error) => {
                assert!(error.to_string().contains("is not only for it"), "{error}");
                // Before anything is downloaded.
                assert!(matches!(error, BrewError::Unavailable { .. }), "{error}");
            }
        }
    }
    let ran = world.mac.ran("chown");
    if Path::new("/usr/local/lib").is_dir() {
        let one = "sudo /usr/sbin/chown -- root:staff /usr/local/lib";
        assert_eq!(ran[1..], [one]);
    }
}

#[test]
fn what_is_added_to_a_directory_goes_with_a_failure() {
    let mut world = World::new(true);
    world.vendor_programs = true;
    let sdk = world.path("brew/share/sdk");
    let copying = |more: &[Value]| {
        let mut all = vec![json!({"preflight_steps": [{"steps": [
            {"type": "copy", "source": {"base": "staged_path", "path": "sdk/."}, "recursive": true,
                "target": {"base": "homebrew_prefix", "path": "share/sdk"}},
        ]}]})];
        all.extend_from_slice(more);
        all
    };
    let archive = |version: &str| {
        zip(&[
            Entry::file("sdk/bin/x", version),
            Entry::file(&format!("sdk/only-{version}"), ""),
        ])
    };
    let good = copying(&[]);
    world
        .install(&order("sdk", "1", &good), &archive("1"))
        .unwrap();
    // What its user added to it.
    fs::write(sdk.join("mine"), "work").unwrap();
    let before = world.state();
    let bad = copying(&[json!({"binary": ["none"]})]);
    world
        .upgrade(&order("sdk", "2", &bad), &archive("2"))
        .unwrap_err();
    assert_eq!(world.state(), before);
    world
        .upgrade(&order("sdk", "2", &good), &archive("2"))
        .unwrap();
    let read = |path: &str| fs::read_to_string(sdk.join(path)).unwrap();
    assert_eq!((read("bin/x"), read("mine")), ("2".into(), "work".into()));
}

fn after(steps: &[Value]) -> Value {
    json!({"postflight_steps": [{ "steps": steps }]})
}

/// What fails, once all that is before it is done.
fn failing() -> Value {
    json!({"type": "run", "command": {"base": "appdir", "path": "X.app/none"}})
}

fn application(version: &str) -> Vec<u8> {
    zip(&[Entry::bin("X.app/bye", version)])
}

#[test]
fn what_takes_the_older_version_away_is_told_too() {
    let mut world = closed_mac();
    let artifacts = [
        json!({"app": ["X.app"]}),
        json!({"uninstall": [{
            "script": {"executable": "$APPDIR/X.app/bye", "args": ["a b"]},
            "early_script": {"executable": "bye", "sudo": true},
            "delete": world.library.join("Audio/left"),
        }]}),
        json!({"uninstall_preflight_steps": [{"steps": [{
            "type": "run", "sudo": true, "command": {"path": "/bin/export"}, "args": ["-af"],
            "guards": [{"path": "/dev/{{token}}", "condition": "unless_exists"}],
        }]}]}),
        after(&[json!({"type": "run", "command": {"path": "/bin/hello"}})]),
    ];
    world.mac = Mac::new(|call| {
        let own = ["export", "hello", "bye"];
        let own = own.iter().any(|name| call.program.ends_with(name));
        if own { says("") } else { as_root(call) }
    });
    let first = order("x", "1", &artifacts);
    assert_eq!(world.runs(&first), ["/bin/hello"]);
    world.install(&first, &application("1")).unwrap();
    let left = world.library.join("Audio/left");
    fs::create_dir(&left).unwrap();
    close(&left);

    let app = world.path("Applications/X.app/bye").display().to_string();
    let removal = [
        "sudo /bin/export -af   # if /dev/x is not there".to_owned(),
        format!("{app} 'a b'"),
        format!("sudo /bin/rm -r -f -- {}", left.display()),
    ];
    let next = order("x", "2", &artifacts);
    let cask = installed(&world.prefix, "x").unwrap();
    assert_eq!(world.removal(&cask), removal);
    // Whatever is allowed: it is what is asked.
    (world.administrator, world.vendor_programs) = (false, false);
    let told = foresee(&world.context(), &next);
    assert!(told.0.programs && told.0.needed && told.1.needed);
    assert_eq!(told.0.commands(), removal);
    assert_eq!(told.1.commands(), ["/bin/hello"]);
    (world.administrator, world.vendor_programs) = (true, true);
    world.mac.calls.borrow_mut().clear();
    world.upgrade(&next, &application("2")).unwrap();
    let ran = |name: &str| world.mac.ran(name).len();
    assert_eq!((ran("export"), ran("bye"), ran("hello")), (1, 1, 1));
    assert!(!left.exists());
    world.uninstall("x").unwrap();
    assert_eq!((ran("export"), ran("bye")), (2, 2));
}

#[test]
fn a_chosen_directory_for_all_the_users_is_told() {
    let mut world = closed_mac();
    let fonts = world.library.join("Fonts");
    close(&fonts);
    let artifacts = [
        json!({"font": ["a.ttf"]}),
        json!({"keyboard_layout": ["b.keylayout"]}),
    ];
    let elsewhere = world.path("layouts");
    let options = format!(
        "--fontdir={} --keyboard_layoutdir={}",
        fonts.display(),
        elsewhere.display()
    );
    world.places = world.places.clone().options(&options);
    let order = order("font-a", "1", &artifacts);
    let from = world.path("brew/Caskroom/font-a/1/a.ttf");
    let told = [format!(
        "sudo /bin/mv -- {} {}/a.ttf",
        from.display(),
        fonts.display()
    )];
    assert_eq!(world.runs(&order), told);
    let archive = zip(&[Entry::file("a.ttf", "x"), Entry::file("b.keylayout", "x")]);
    world.install(&order, &archive).unwrap();
    assert!(fonts.join("a.ttf").exists() && elsewhere.join("b.keylayout").exists());

    let cask = installed(&world.prefix, "font-a").unwrap();
    let told = world.removal(&cask);
    let aside = world.prefix.staging();
    assert_eq!(
        told,
        [format!(
            "sudo /bin/mv -- {}/a.ttf {}   # aside, and removed once all is done",
            fonts.display(),
            aside.display()
        )]
    );
    world.uninstall("font-a").unwrap();
    assert!(!fonts.join("a.ttf").exists());
}

#[test]
fn links_where_only_the_administrator_puts_them_are_told() {
    let mut world = closed_mac();
    let bin = world.library.join("Audio");
    let artifacts = [
        json!({"app": ["X.app"]}),
        json!({"binary": ["$APPDIR/X.app/bye", {"target": bin.join("bye")}]}),
        after(&[
            json!({"type": "symlink", "sudo": "if_needed", "uninstall": true,
            "source": {"path": "{{appdir}}/X.app"}, "target": {"path": bin.join("app")}}),
        ]),
    ];
    let first = order("x", "1", &artifacts);
    let app = world.path("Applications/X.app").display().to_string();
    let bin = bin.display();
    let told = [
        format!("sudo /bin/ln -n -s -- {app}/bye {bin}/bye"),
        format!("sudo /bin/ln -n -s -- {app} {bin}/app"),
    ];
    let (_, seen) = foresee(&world.context(), &first);
    // The rest does without.
    assert!(seen.links && !seen.needed);
    assert_eq!(seen.commands(), told);
    world.administrator = false;
    let done = world.install(&first, &application("1")).unwrap();
    assert_eq!(done.remaining, told);
    world.uninstall("x").unwrap();

    // One that is as it is to be stays.
    world.administrator = true;
    symlink(format!("{app}/bye"), world.library.join("Audio/bye")).unwrap();
    assert_eq!(world.runs(&first), told[1..]);
    world.install(&first, &application("1")).unwrap();
    let ln = world.mac.ran("ln");
    assert_eq!(ln, told[1..]);
    world.uninstall("x").unwrap();
    let left = ["bye", "app"].map(|name| world.library.join("Audio").join(name));
    assert!(left.iter().all(|link| !present(link)));
}

/// The owner of what was there before is not the user.
#[test]
fn what_was_there_goes_back_to_its_owner() {
    let world = closed_mac();
    let target = world.library.join("Audio/Vendor/X.driver");
    let given = json!({"type": "set_ownership", "user": "nobody", "group": "wheel",
        "paths": [{"path": target}]});
    let artifacts = with_a_driver(&world, &[after(&[given, failing()])]);
    fs::create_dir_all(target.join("Contents")).unwrap();
    fs::write(target.join("Contents/driver"), "1").unwrap();
    close(target.parent().unwrap());
    let before = world.state();
    let order = Order {
        adopt: true,
        ..order("x", "1", &artifacts)
    };
    let put = || {
        world.mac.calls.borrow_mut().clear();
        let error = world.install(&order, &driver("1")).unwrap_err().to_string();
        assert_eq!(world.state(), before);
        error
    };
    let chown = |owner: &str| format!("sudo /usr/sbin/chown -R -- {owner} {}", target.display());
    let meta = target.metadata().unwrap();
    let owner = format!("{}:{}", meta.uid(), meta.gid());
    let error = put();
    assert_eq!(
        world.mac.ran("chown"),
        [chown("nobody:wheel"), chown(&owner)]
    );
    assert!(!error.contains("could not be undone"), "{error}");

    // What cannot be put back is told.
    let file = target.join("Contents/driver");
    if std::os::unix::fs::chown(&file, Some(meta.uid() + 1), None).is_ok() {
        let error = put();
        assert_eq!(world.mac.ran("chown"), [chown("nobody:wheel")]);
        let told = format!("{} belongs to nobody:wheel now", target.display());
        assert!(error.contains(&told), "{error}");
    }
}

#[test]
fn what_cannot_be_given_back_is_told() {
    let mut world = closed_mac();
    world.mac = Mac::new(|call| {
        let back = call.program.ends_with("chown") && call.args.iter().any(|arg| arg == "ada");
        if back { fails("") } else { as_root(call) }
    });
    let given = json!({"type": "set_ownership", "user": "root",
        "paths": [{"base": "staged_path", "path": "dir"}]});
    let artifacts = [json!({"app": ["X.app"]}), after(&[given, failing()])];
    let archive = zip(&[Entry::file("X.app/x", "x"), Entry::file("dir/a", "x")]);
    let error = world.install(&order("x", "1", &artifacts), &archive);
    let error = error.unwrap_err();
    assert!(matches!(error, BrewError::NotUndone { .. }), "{error}");
    let dir = world.path("brew/Caskroom/x/1/dir").display().to_string();
    // What the version has is to be removed by the user.
    let back = format!("sudo /usr/sbin/chown -R -- ada {dir}");
    assert!(error.to_string().contains(&back), "{error}");
    let given = format!("sudo /usr/sbin/chown -R -- root:staff {dir}");
    assert_eq!(world.mac.ran("chown"), [given, back]);
}

#[test]
fn nothing_of_the_others_is_given_away() {
    let world = closed_mac();
    let owned = |token: &str, step: Value| {
        let artifacts = [json!({"app": [format!("{token}.app")]}), after(&[step])];
        let archive = zip(&[Entry::file(&format!("{token}.app/x"), "x")]);
        world.install(&order(token, "1", &artifacts), &archive)
    };
    let to =
        |path: &str| json!({"type": "set_ownership", "user": "root", "paths": [{"path": path}]});
    // Nothing is there: neither is a command without a file.
    owned("a", to("{{staged_path}}/none-*/x")).unwrap();
    for path in ["{{appdir}}/a.app", "{{appdir}}/*.app"] {
        let error = owned("b", to(path)).unwrap_err().to_string();
        assert!(error.contains("a.app is of a"), "{error}");
    }
    assert_eq!(world.mac.ran("chown"), [""; 0]);
    // `killall -uada` ends all that ada runs.
    owned("c", json!({"type": "terminate_process", "name": "-uada"})).unwrap();
    assert_eq!(world.mac.ran("killall"), [""; 0]);
}

/// What `gcloud-cli` does: its installer comes after the older version is gone, and what
/// fails is after that.
#[test]
fn a_failure_after_an_installer_puts_back_what_it_can_and_tells_the_rest() {
    let mut world = closed_mac();
    let latest = |path: &str| {
        json!({"type": "symlink", "force": true,
        "source": {"path": "{{staged_path}}"}, "target": {"path": path}})
    };
    let of = |more: Value, last: Option<Value>| {
        let mut steps = vec![latest("{{caskroom_path}}/latest")];
        steps.extend(last);
        vec![
            json!({"app": ["X.app"]}),
            json!({ "uninstall": [more] }),
            json!({"installer": [{"script": {"executable": "install.sh"}}]}),
            after(&steps),
        ]
    };
    let archive = zip(&[
        Entry::file("X.app/x", "x"),
        Entry::bin("install.sh", "#!/bin/sh\n"),
    ]);
    world.mac = Mac::new(|call| {
        if call.program.ends_with("osascript") {
            let path = Path::new(call.args.last().unwrap());
            if path.is_absolute() {
                crate::fs::remove_any(path).unwrap();
            }
            return says("");
        }
        // `launchctl print` says that it is there.
        if call.program.ends_with("install.sh") || call.program.ends_with("launchctl") {
            return says("PID Status Label\n");
        }
        as_root(call)
    });
    let room = "$HOMEBREW_PREFIX/Caskroom/x/latest";
    let (cache, held) = (
        world.home.join(".cache-x"),
        world.library.join("Audio/held"),
    );
    let (link, target) = (world.library.join("Audio/link"), world.path("a"));
    for (directive, gone) in [
        (json!({ "trash": room }), None),
        (
            json!({"trash": [room, "~/.cache-x"]}),
            Some(".cache-x was removed already"),
        ),
        (json!({ "delete": link }), None),
        (
            json!({ "delete": held }),
            Some("gone already: install x again"),
        ),
        (
            json!({"launchctl": "com.example.x"}),
            Some("`sudo /bin/launchctl remove com.example.x` was run already"),
        ),
    ] {
        fs::write(&cache, "").unwrap();
        fs::create_dir_all(&held).unwrap();
        let _ = symlink(&target, &link);
        let services = directive.get("launchctl").is_some();
        let good = of(directive.clone(), None);
        let first = order("x", "1", &good);
        world.install(&first, &archive).unwrap();
        let before = world.state();
        let bad = of(directive.clone(), Some(failing()));
        let next = order("x", "2", &bad);
        let error = world.upgrade(&next, &archive).unwrap_err().to_string();
        let after = world.state();
        let lost: Vec<_> = before
            .iter()
            .filter(|(k, v)| after.get(*k) != Some(v))
            .collect();
        match gone {
            None => {
                assert_eq!(after, before, "{directive}: {error}");
                assert!(!error.contains("already"), "{error}");
                assert!(!error.contains("could not be undone"), "{error}");
            }
            Some(gone) => {
                assert!(error.contains(gone), "{directive}: {error}");
                assert!(services || lost.len() == 1, "{lost:?}");
                let all = gone.contains("install x again");
                assert_eq!(error.contains("install x again"), all, "{error}");
            }
        }
        world.uninstall("x").unwrap();
    }
}

#[test]
fn sudo_is_not_given_what_the_catalog_sets() {
    let mut call = Call::new("/bin/x").args(["a"]);
    call.env = vec![("SUDO_ASKPASS".to_owned(), "/x".to_owned())];
    let of = |call: &Call| {
        let command = run::command(call);
        let set: Vec<_> = command
            .get_envs()
            .map(|(name, _)| name.to_owned())
            .collect();
        let args: Vec<_> = command.get_args().map(|arg| arg.to_owned()).collect();
        (set, args)
    };
    assert_eq!(of(&call).0, ["SUDO_ASKPASS"]);
    let (set, args) = of(&call.root(true));
    assert_eq!(set, [""; 0]);
    let args: Vec<_> = args.iter().filter_map(|arg| arg.to_str()).collect();
    assert!(
        args.ends_with(&["/usr/bin/env", "SUDO_ASKPASS=/x", "/bin/x", "a"]),
        "{args:?}"
    );
}

/// The one of the system is what was told, before anything was downloaded.
#[test]
fn an_installer_is_not_named_as_a_program_of_the_system() {
    let world = closed_mac();
    let artifacts = [json!({"installer": [{"script": {"executable": "ls"}}]})];
    let order = order("x", "1", &artifacts);
    let archive = zip(&[Entry::bin("ls", "#!/bin/sh\n"), Entry::file("b", "")]);
    let error = world.install(&order, &archive).unwrap_err().to_string();
    assert!(
        error.contains("the name of a program of this system"),
        "{error}"
    );
    assert_eq!(world.mac.ran("ls"), [""; 0]);
}

#[test]
fn a_word_is_read_as_it_is() {
    for (word, shown) in [
        ("/a-b_c.d=e", "/a-b_c.d=e"),
        ("", "''"),
        ("a b", "'a b'"),
        ("it's $A", r"'it'\''s $A'"),
        ("été", "'été'"),
        ("a\r\u{1b}[2Kb", r"$'a\x0d\x1b[2Kb'"),
        ("a\nb'c\\", r"$'a\nb\'c\\'"),
        ("a\u{202e}\u{e0041}", r"$'a\u202e\U000e0041'"),
    ] {
        assert_eq!(run::word(word), shown);
        // The one of macOS is too old for `\u`, which zsh knows.
        if cfg!(target_os = "linux") {
            let bash = std::process::Command::new("bash")
                .env("LC_ALL", "C.UTF-8")
                .args(["-c", &format!("printf %s {shown}")])
                .output();
            assert_eq!(String::from_utf8(bash.unwrap().stdout).unwrap(), word);
        }
    }
    assert_eq!(plain("a\n\u{1b}é\u{200b}"), "a\\u{a}\\u{1b}é\\u{200b}");
}

/// Parallels Desktop: its `inittool` (postflight, with sudo) puts `/usr/local/bin/prlctl`,
/// which its `uninstall delete:` names.
#[test]
fn what_the_program_of_the_new_version_puts_stays() {
    let mut world = closed_mac();
    let bin = world.library.join("bin");
    close(&bin);
    let command = bin.join("prlctl");
    let made = command.clone();
    world.mac.reply = Box::new(move |call| {
        // `env …/inittool init`
        if call.shown().contains("inittool") {
            fs::write(&made, "of the version just installed").unwrap();
            return says("");
        }
        as_root(call)
    });
    let artifacts = [
        json!({"uninstall": [{"delete": [command]}]}),
        json!({"app": ["X.app"]}),
        json!({"postflight_steps": [{"steps": [
            {"type": "run", "sudo": true, "args": ["init"],
             "command": {"base": "appdir", "path": "X.app/Contents/MacOS/inittool"}}]}]}),
    ];
    world
        .install(&order("x", "1", &artifacts), &bundle("1", "com.x"))
        .unwrap();
    assert!(command.exists());
    let done = world.upgrade(&order("x", "2", &artifacts), &bundle("2", "com.x"));
    for call in world.mac.calls.borrow().iter() {
        if call.root {
            eprintln!("{}", call.shown());
        }
    }
    eprintln!("{done:?}");
    done.unwrap();
    assert!(
        command.exists(),
        "the upgrade removed the command it had just installed"
    );
}

/// The same with a service of the system.
#[test]
fn the_service_of_the_new_version_is_not_unloaded() {
    let mut world = closed_mac();
    let loaded = std::rc::Rc::new(Cell::new(false));
    let state = loaded.clone();
    world.mac.reply = Box::new(move |call| {
        let line = call.shown();
        if line.contains("/keybase install-auto") {
            state.set(true);
            return says("");
        }
        if line.contains("launchctl print system/keybase.Helper") {
            return if state.get() { says("") } else { fails("") };
        }
        if call.root && line.contains("launchctl remove keybase.Helper") {
            state.set(false);
            return says("");
        }
        as_root(call)
    });
    let artifacts = [
        json!({"uninstall": [{"launchctl": "keybase.Helper"}]}),
        json!({"app": ["X.app"]}),
        json!({"postflight_steps": [{"steps": [
            {"type": "run", "args": ["install-auto"],
             "command": {"base": "appdir", "path": "X.app/Contents/SharedSupport/bin/keybase"}}]}]}),
    ];
    world
        .install(&order("x", "1", &artifacts), &bundle("1", "com.x"))
        .unwrap();
    assert!(loaded.get());
    world
        .upgrade(&order("x", "2", &artifacts), &bundle("2", "com.x"))
        .unwrap();
    for call in world.mac.calls.borrow().iter() {
        eprintln!("{}", call.shown());
    }
    assert!(
        loaded.get(),
        "the upgrade stopped the service it had just installed"
    );
}

#[test]
fn the_options_of_homebrew_are_read_as_a_shell_does() {
    let home = Path::new("/Users/ada");
    let at = |set: &str| {
        Places::new(home, false, None)
            .options(set)
            .get("appdir")
            .unwrap()
    };
    let wrong: Vec<_> = [
        (
            r#"--appdir="/Applications/My Apps""#,
            "/Applications/My Apps",
        ),
        (r"--appdir=/Applications/My\ Apps", "/Applications/My Apps"),
        (
            "--appdir='/Users/ada/Applications'",
            "/Users/ada/Applications",
        ),
        (
            "'--appdir=/Users/ada/Applications'",
            "/Users/ada/Applications",
        ),
    ]
    .into_iter()
    .map(|(set, wanted)| (set, wanted, at(set)))
    .filter(|(_, wanted, got)| got != Path::new(wanted))
    .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Killed while the administrator's commands of an uninstallation run: what is left is told.
#[test]
fn an_uninstallation_that_is_interrupted_says_what_is_left() {
    let mut world = closed_mac();
    let vendor = world.library.join("Vendor");
    close(&vendor);
    let (daemon, kept) = (vendor.join("daemon"), world.home.join("Library/Kept"));
    let artifacts = [
        json!({"uninstall": [{"delete": [daemon], "trash": "~/Library/Kept"}]}),
        json!({"app": ["X.app"]}),
    ];
    world
        .install(&order("x", "1", &artifacts), &bundle("1", "com.x"))
        .unwrap();
    fs::write(&daemon, "running").unwrap();
    fs::create_dir_all(&kept).unwrap();
    let cask = installed(&world.prefix, "x").unwrap();
    let (staging, copy) = (world.prefix.staging(), world.path("copy"));
    let (from, to) = (staging.clone(), copy.clone());
    world.mac.reply = Box::new(move |call| {
        if call.shown().contains("/bin/rm") {
            // Only what is on the disk is left of a program that is killed.
            crate::fs::copy_all(&from, &to).unwrap();
            panic!("killed here");
        }
        as_root(call)
    });
    let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = uninstall(&world.context(), &cask);
    }));
    assert!(killed.is_err());
    let _ = fs::remove_dir_all(&staging);
    crate::fs::copy_all(&copy, &staging).unwrap();
    let recovered = crate::pour::recover(&world.prefix).unwrap();
    let [found] = recovered.as_slice() else {
        panic!("{recovered:?}");
    };
    assert_eq!((found.name.as_str(), &found.version), ("x", &None));
    assert!(found.problems.is_empty());
    let [commands, trash] = found.notes.as_slice() else {
        panic!("{found:?}");
    };
    let command = format!("sudo /bin/rm -r -f -- {}", daemon.display());
    assert!(commands.ends_with(&command), "{commands}");
    assert!(trash.starts_with(&kept.display().to_string()), "{trash}");
    // Told once.
    assert!(crate::pour::recover(&world.prefix).unwrap().is_empty());
}

/// Homebrew: `next if artifact.is_a?(Artifact::Binary) && !binaries?`, and `CommandWrapper < Binary`.
#[test]
fn without_the_commands_there_is_no_wrapper_either() {
    let mut world = World::new(false);
    world.no_commands = true;
    world
        .install(&order("x", "1", &app_artifacts()), &bundle("1", "com.x"))
        .unwrap();
    let there: Vec<_> = ["xx", "xw"]
        .into_iter()
        .filter(|name| present(&world.path("brew/bin").join(name)))
        .collect();
    assert!(there.is_empty(), "{there:?}");
}

/// `--zap` does all that the cask says, not only what goes to the trash; without it, nothing.
#[test]
fn zap_does_all_that_its_cask_says() {
    let mut world = closed_mac();
    let vendor = world.library.join("Vendor");
    close(&vendor);
    let helper = vendor.join("helper");
    let library = world.home.join("Library");
    let artifacts = [
        json!({"uninstall": [{"launchctl": "com.google.agent"}]}),
        json!({"app": ["X.app"]}),
        json!({"zap": [{"launchctl": "com.google.agent",
                        "script": {"executable": "/usr/bin/true", "sudo": true},
                        "delete": [helper, "~/Library/X"],
                        "trash": ["~/Library/X", "~/Library/Y", "~/Library/Preferences"],
                        "rmdir": "~/Library/Google/Empty"}]}),
    ];
    let make = |world: &World| {
        fs::write(&helper, "").unwrap();
        for dir in ["X", "Y", "Preferences", "Google/Empty"] {
            fs::create_dir_all(library.join(dir)).unwrap();
        }
        world
            .install(&order("x", "1", &artifacts), &bundle("1", "com.x"))
            .unwrap();
        world.mac.calls.borrow_mut().clear();
    };
    let ran = |world: &World, what: &str| {
        let calls = world.mac.calls.borrow();
        calls.iter().filter(|c| c.shown().contains(what)).count()
    };

    make(&world);
    world.uninstall("x").unwrap();
    assert!(helper.exists() && library.join("X").exists());
    assert!(library.join("Google/Empty").exists());
    assert_eq!(ran(&world, "/usr/bin/true"), 0);

    make(&world);
    world.zap = true;
    // Refused before anything is touched when its program is not allowed.
    let cask = installed(&world.prefix, "x").unwrap();
    world.vendor_programs = false;
    assert!(can_be_removed(&world.context(), &cask).is_err());
    world.vendor_programs = true;
    let done = world.uninstall("x").unwrap();
    assert!(!helper.exists());
    assert!(!library.join("Google/Empty").exists());
    assert!(library.join("Preferences").exists());
    assert_eq!(ran(&world, "/usr/bin/true"), 2);
    for name in ["X", "Y"] {
        let path = library.join(name).display().to_string();
        assert_eq!(ran(&world, &path), 1, "{name} once, to the trash");
        assert!(done.notes.iter().any(|note| note.starts_with(&path)));
    }
}

/// Homebrew: `return :link unless target.exist?`, then `ln -h -f -s`.
#[test]
fn a_link_that_leads_nowhere_is_not_in_the_way() {
    let world = World::new(false);
    symlink("/Applications/Gone.app/xx", world.path("brew/bin/xx")).unwrap();
    let order = order("x", "1", &[]);
    let artifacts = app_artifacts();
    let order = Order {
        artifacts: &artifacts,
        ..order
    };
    world.install(&order, &bundle("1", "com.x")).unwrap();
}

/// Without the administrator, a program of the new version does not run before what only the
/// administrator removes of the older one: typed afterwards, it would take away the new files.
#[test]
fn what_is_left_to_type_does_not_undo_a_program_of_the_new_version() {
    let mut world = closed_mac();
    world.mac.reply = Box::new(|call| match call.shown().ends_with("MacOS/X") {
        true => says(""),
        false => as_root(call),
    });
    let vendor = world.library.join("Vendor");
    close(&vendor);
    let helper = vendor.join("helper");
    let artifacts = [
        json!({"uninstall": [{"delete": [helper]}]}),
        json!({"app": ["X.app"]}),
        json!({"postflight_steps": [{"steps": [
            {"type": "run", "command": {"base": "appdir", "path": "X.app/Contents/MacOS/X"}}]}]}),
    ];
    world
        .install(&order("x", "1", &artifacts), &bundle("1", "com.x"))
        .unwrap();
    fs::write(&helper, "").unwrap();
    world.administrator = false;
    let next = order("x", "2", &artifacts);
    let error = world.upgrade(&next, &bundle("2", "com.x")).unwrap_err();
    let command = format!("sudo /bin/rm -r -f -- {}", helper.display());
    assert!(error.to_string().contains(&command), "{error}");
    let version = || installed(&world.prefix, "x").unwrap().version.unwrap();
    assert_eq!(version(), "1");
    // Typed, as told.
    fs::remove_file(&helper).unwrap();
    world.upgrade(&next, &bundle("2", "com.x")).unwrap();
    assert_eq!(version(), "2");
}

/// Homebrew renamed it: what was linked under the former name is of the cask all the same.
#[test]
fn a_cask_takes_its_new_name() {
    let world = World::new(false);
    let artifacts = app_artifacts();
    world
        .install(&order("x", "1", &artifacts), &bundle("1", "com.x"))
        .unwrap();
    let room = world.path("brew/Caskroom");
    let saved = survey::installed_version(&room.join("x"), "x").unwrap().1;
    // As Homebrew itself saves them.
    let ruby = saved.with_file_name("x.rb");
    fs::write(&ruby, "cask \"x\" do\n  name \"x\"\nend\n").unwrap();
    fs::write(&saved, r#"{"token": "x", "artifacts": []}"#).unwrap();
    symlink("x", room.join("older")).unwrap();
    rename(&world.prefix, "x", "y").unwrap();
    assert!(installed(&world.prefix, "x").is_none());
    assert_eq!(installed(&world.prefix, "y").unwrap().version.unwrap(), "1");
    for former in ["x", "older"] {
        assert_eq!(current_name(&world.prefix, former), "y");
        assert_eq!(fs::read_link(room.join(former)).unwrap(), Path::new("y"));
    }
    let (_, now) = survey::installed_version(&room.join("y"), "y").unwrap();
    let said = fs::read_to_string(&now).unwrap();
    assert!(said.contains(r#""token":"y""#), "{said}");
    let ruby = fs::read_to_string(now.with_file_name("y.rb")).unwrap();
    assert_eq!(ruby, "cask \"y\" do\n  name \"x\"\nend\n");
    let commands = || ["xx", "xw"].map(|name| world.path("brew/bin").join(name));
    assert!(commands().iter().all(|path| path.exists()));
    let done = world
        .upgrade(&order("y", "2", &artifacts), &bundle("2", "com.x"))
        .unwrap();
    assert_eq!(done.previous.as_deref(), Some("1"));
    for path in commands() {
        let to = fs::read_link(&path).unwrap();
        assert!(!to.starts_with(room.join("x")), "{}", to.display());
        assert!(path.exists());
    }
    world.uninstall("y").unwrap();
    assert!(commands().iter().all(|path| !present(path)));
    assert_eq!(fs::read_dir(&room).unwrap().count(), 0);

    // Not over another one.
    for token in ["x", "y"] {
        let own = [json!({"font": ["X.app", {"target": token}]})];
        world
            .install(&order(token, "1", &own), &bundle("1", "com.x"))
            .unwrap();
    }
    assert!(rename(&world.prefix, "x", "y").is_err());
    assert!(installed(&world.prefix, "x").is_some());
}

mod older;
mod place;
