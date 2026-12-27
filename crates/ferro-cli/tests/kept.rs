//! The commands about a package of Homebrew that Homebrew's catalog no longer describes as
//! it is installed, or at all.

#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

use ferro_core::homebrew::{Bottle, BrewFormula, Catalog, Index, Tag, store::Store};
use ferro_testkit::{Entry, TempDir, TestServer, sha256, tar_gz};
use serde_json::{Value, json};

struct World {
    dir: TempDir,
    server: TestServer,
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The managers of services, systemd's and launchd's: a service runs once it was started.
const SYSTEMD: &str = r#"#!/bin/sh
on="$(dirname "$0")/on"
case "$2" in
  is-system-running) echo running ;;
  restart | start) : > "$on" ;;
  disable | stop) rm -f "$on" ;;
  is-active) [ -e "$on" ] && echo active ;;
  show) if [ -e "$on" ]; then echo ActiveState=active; echo MainPID=42
        else echo ActiveState=inactive; fi ;;
esac
"#;
const LAUNCHD: &str = r#"#!/bin/sh
on="$(dirname "$0")/on"
case "$1 $2" in
  "bootstrap "*) : > "$on" ;;
  "bootout "*) rm "$on" ;;
  "print gui/"*/*) [ -e "$on" ] && echo "	state = running" ;;
esac
"#;

impl World {
    /// `server`, which needs `library`, installed at their first version. `None` on a system
    /// whose C library is too old for the packages of Homebrew.
    fn new() -> Option<World> {
        if cfg!(target_os = "linux") && ferro_core::homebrew::runtime::missing_runtime().any() {
            return None;
        }
        let world = World {
            dir: TempDir::new("cli-kept"),
            server: TestServer::start(),
        };
        let bin = world.dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for (name, script) in [("systemctl", SYSTEMD), ("launchctl", LAUNCHD)] {
            std::fs::write(bin.join(name), script).unwrap();
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(bin.join(name), mode).unwrap();
        }
        std::fs::create_dir_all(world.home()).unwrap();
        let config = format!(
            "[homebrew]\nprefix = \"{}\"\napi = \"http://127.0.0.1:9\"\nbottles = \"{}\"\n\
             [download]\nretries = 0\n",
            world.dir.path().join("prefix").display(),
            world.server.url(""),
        );
        std::fs::write(world.home().join("config.toml"), config).unwrap();
        world.publish(1, &["1"]);
        world.ok("brew install server");
        Some(world)
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("ferro")
    }

    fn index(&self) -> (PathBuf, Tag) {
        let ferro = ferro_core::Ferro::open(ferro_config::Paths::at(self.home())).unwrap();
        let macos = Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .map(|output| text(&output.stdout).trim().to_owned());
        let tag = Tag::of(ferro.platform(), macos.ok().as_deref()).unwrap();
        let store = Store::new(&self.home().join("homebrew"), &tag);
        (store.index_file(), tag)
    }

    /// The catalog of this day of December 2026: both packages at the version there is, if
    /// there is one. Those of the second version need one more.
    fn publish(&self, day: i64, versions: &[&str]) {
        let formula = |name: &str, version: &str, needs: &[&str]| {
            let command = Entry::bin(&format!("{name}/{version}/bin/{name}"), "#!/bin/sh\n");
            let bottle = tar_gz(&[command]);
            let sha256 = sha256(&bottle);
            let path = format!("/{name}/blobs/sha256:{sha256}");
            self.server.serve(&path, bottle);
            BrewFormula {
                name: name.into(),
                version: version.into(),
                dependencies: needs.iter().map(|&need| need.into()).collect(),
                bottle: Some(Bottle {
                    sha256,
                    cellar: ":any".into(),
                    tag: None,
                }),
                ..BrewFormula::default()
            }
        };
        let mut formulas = Vec::new();
        for version in versions {
            let needs: &[&str] = match *version {
                "1" => &["library"],
                _ => &["library", "more"],
            };
            formulas.push(BrewFormula {
                service: Some(
                    json!({ "service_run_args": [["$HOMEBREW_PREFIX/opt/server/bin/server"]] }),
                ),
                ..formula("server", version, needs)
            });
            formulas.push(formula("library", version, &[]));
            formulas.push(formula("more", version, &[]));
        }
        let catalog = Catalog {
            generated_at: 1_796_083_200 + (day - 1) * 24 * 3600,
            homebrew_version: "7.0.0".into(),
            formulas,
            ..Catalog::default()
        };
        let (file, tag) = self.index();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        Index::write(&file, &catalog, &tag).unwrap();
        std::fs::write(file.with_extension("etag"), "").unwrap();
    }

    fn no_catalog(&self) {
        let (file, _) = self.index();
        std::fs::remove_file(file.with_extension("etag")).unwrap();
        std::fs::remove_file(file).unwrap();
    }

    /// Whether it went well, what it answered and what it said.
    fn ferro(&self, args: &str) -> (bool, String, String) {
        let path = std::env::var("PATH").unwrap_or_default();
        let bin = self.dir.path().join("bin");
        let output = Command::new(env!("CARGO_BIN_EXE_ferro"))
            .args(args.split_whitespace())
            .env("FERRO_HOME", self.home())
            .env("HOME", self.dir.path())
            .env("PATH", format!("{}:{path}", bin.display()))
            .env("NO_COLOR", "1")
            .env_remove("FERRO_HOMEBREW")
            .env("HOMEBREW_PREFIX", self.dir.path().join("prefix"))
            .output()
            .unwrap();
        (
            output.status.success(),
            text(&output.stdout),
            text(&output.stderr),
        )
    }

    fn ok(&self, args: &str) -> String {
        let (good, out, err) = self.ferro(args);
        assert!(good, "ferro {args}: {out}{err}");
        out
    }

    fn json(&self, args: &str) -> Value {
        serde_json::from_str(&self.ok(args)).unwrap()
    }
}

#[test]
fn every_command_knows_the_version_that_is_installed() {
    let Some(world) = World::new() else { return };
    let days: [fn(&World); 3] = [
        |world| world.publish(2, &["2"]),
        |world| world.publish(3, &[]),
        World::no_catalog,
    ];
    for (at, day) in days.iter().enumerate() {
        day(&world);
        let from = "1, as Homebrew's catalog of 2026-12-01 described it";
        // What each needs is what it was installed with.
        assert_eq!(
            world.json("brew deps --installed --json"),
            json!({ "server": ["library"], "library": [] }),
            "{at}"
        );
        assert_eq!(world.json("brew missing --json"), json!({}), "{at}");

        let said = world.ok("brew postinstall server");
        assert!(said.contains(from), "{at}: {said}");
        assert!(world.ok("brew services").contains("server"), "{at}");
        for command in ["start", "restart", "stop"] {
            let said = world.ok(&format!("services {command} server"));
            assert_eq!(said.contains(from), command != "stop", "{at}: {said}");
        }

        // The two ways to install it again that FERRO advises.
        let program = world.dir.path().join("prefix/Cellar/server/1/bin/server");
        for again in ["brew reinstall server", "install --force homebrew/server"] {
            std::fs::write(&program, "damaged").unwrap();
            let (good, out, err) = world.ferro(again);
            assert!(good, "{at}, {again}: {out}{err}");
            assert!(err.contains(&format!("put back at {from}")), "{err}");
            assert_eq!(std::fs::read_to_string(&program).unwrap(), "#!/bin/sh\n");
        }
        let done = world.json("brew reinstall server --json");
        assert_eq!(done["plan"][0]["version"], "1", "{done}");
        assert_eq!(done["plan"][0]["described_on"], "2026-12-01", "{done}");
        if at == 0 {
            continue;
        }

        // No longer in the catalog: described as it was.
        let info = world.ok("info server");
        assert!(info.contains("catalog of 2026-12-01"), "{at}: {info}");
        let info = world.json("brew info server --json");
        assert_eq!(info["described_on"], "2026-12-01", "{at}: {info}");
        assert_eq!(world.ok("brew deps server"), "library\n", "{at}");
        let tree = world.json("brew deps --tree server --json");
        assert_eq!(tree["dependencies"][0]["name"], "library", "{at}: {tree}");
    }
    world.ok("brew uninstall server");
    let entries = world.home().join("homebrew/entries/formula");
    let left = std::fs::read_dir(entries).unwrap().flatten();
    let left: Vec<_> = left.map(|entry| entry.file_name()).collect();
    assert_eq!(left, ["library"]);
}

#[test]
fn what_homebrew_installed_is_kept_once_it_is_aside() {
    let Some(world) = World::new() else { return };
    let prefix = world.dir.path().join("prefix");
    std::fs::create_dir_all(prefix.join("Library/Homebrew")).unwrap();
    std::fs::write(prefix.join("bin/brew"), "#!/bin/sh\n").unwrap();
    // As if Homebrew had installed them: FERRO was not asked to take care of them.
    std::fs::remove_dir_all(world.home().join("homebrew")).unwrap();
    let config = "[homebrew]\napi = \"http://127.0.0.1:9\"\n[download]\nretries = 0\n";
    std::fs::write(world.home().join("config.toml"), config).unwrap();
    world.publish(1, &["1"]);
    let entries = world.home().join("homebrew/entries/formula");
    world.ok("brew info server");
    assert!(!entries.exists());
    world.ok("brew retire --yes");
    for name in ["server", "library"] {
        assert!(entries.join(name).join("1").is_file(), "{name}");
    }
}
