//! The step of a build that has the network: `cargo fetch`. Nothing the source chooses
//! may run then. Cargo looks for its settings, and `rustup` for the toolchain to use, in
//! the directory they are run from and in those above it: a source that has
//! `.cargo/config.toml` or `rust-toolchain.toml` there chooses programs (`build.rustc`,
//! wrappers, credential providers, a toolchain of its own…) that Cargo runs to fetch.
//!
//! So the step runs in a directory of FERRO, outside of the source, with the manifest
//! given by its path: Cargo reads nothing else of the source. What an honest package
//! needs there is taken from its settings by a list of what is allowed, all of it data:
//! where its dependencies are. Its toolchain is used when it is one the user has.

use std::path::Path;

use toml::{Table, Value};

use crate::settings::{config_in, insert, whole_paths};
use crate::stable::Place;

/// What the settings of a source give to the step that fetches.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Fetch {
    /// For the `.cargo/config.toml` of the directory it runs in.
    pub table: Table,
    /// The names of what is in it.
    pub used: Vec<String>,
    /// What the source sets, and this step does without.
    pub left: Vec<String>,
    /// The toolchain of `rustup` the source asks for, when it is installed.
    pub toolchain: Option<String>,
}

/// A file of settings larger than this is none.
const LARGEST: u64 = 1024 * 1024;

impl Fetch {
    /// What `source` sets, with the `toolchains` of `rustup` that are installed.
    pub fn of(source: &Place, toolchains: Option<&Path>) -> Fetch {
        let mut fetch = Fetch::default();
        if let Some(file) = config_in(&source.real.join(".cargo")) {
            let name = format!(".cargo/{}", file.file_name().unwrap_or_default().display());
            match text(&source.real, &file).and_then(|text| text.parse::<Table>().ok()) {
                Some(mut table) => {
                    whole_paths(&mut table, &source.seen);
                    fetch.sort(table, &mut Vec::new());
                }
                None => fetch.left.push(format!("{name} (it cannot be read)")),
            }
        }
        fetch.choose_toolchain(&source.real, toolchains);
        fetch
    }

    fn sort(&mut self, table: Table, place: &mut Vec<String>) {
        for (key, value) in table {
            place.push(key);
            let parts: Vec<&str> = place.iter().map(String::as_str).collect();
            match value {
                Value::Table(inner) => self.sort(inner, place),
                value if is_data(&parts) => {
                    self.used.push(place.join("."));
                    insert(&mut self.table, place, value);
                }
                _ => self.left.push(place.join(".")),
            }
            place.pop();
        }
    }

    /// The toolchain named by `rust-toolchain`, or `rust-toolchain.toml`: one of those
    /// `rustup` has already, by its name. Never a directory (`path`), and none is
    /// downloaded for it.
    fn choose_toolchain(&mut self, source: &Path, toolchains: Option<&Path>) {
        let Some((name, file)) = ["rust-toolchain", "rust-toolchain.toml"]
            .map(|name| (name, source.join(name)))
            .into_iter()
            .find(|(_, file)| file.symlink_metadata().is_ok())
        else {
            return;
        };
        let text = text(source, &file).unwrap_or_default();
        let table: Option<Table> = text.parse().ok();
        let settings = table.as_ref().and_then(|t| t.get("toolchain"));
        // The old form is the name alone.
        let channel = match settings {
            Some(settings) => settings.get("channel").and_then(Value::as_str),
            None => Some(text.trim()).filter(|text| text.lines().count() == 1),
        };
        let Some(channel) = channel.filter(|channel| is_name(channel)) else {
            self.left.push(name.to_owned());
            return;
        };
        // `1.85` is `1.85-x86_64-unknown-linux-gnu` on the disk.
        let whole = format!("{channel}-{}-", std::env::consts::ARCH);
        let installed = toolchains
            .and_then(|directory| std::fs::read_dir(directory).ok())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .any(|name| name == channel || name.starts_with(&whole));
        match installed {
            true => self.toolchain = Some(channel.to_owned()),
            false => self
                .left
                .push(format!("{name} ({channel}, which is not installed)")),
        }
    }
}

/// The settings that say where dependencies are, and which versions are taken: nothing
/// that Cargo runs, loads, or gives to a program.
fn is_data(name: &[&str]) -> bool {
    match name {
        ["source", _, key] => matches!(
            *key,
            "replace-with"
                | "registry"
                | "directory"
                | "local-registry"
                | "git"
                | "branch"
                | "tag"
                | "rev"
        ),
        ["registries", _, key] => matches!(*key, "index" | "protocol"),
        ["patch", _, _, key] => matches!(
            *key,
            "version"
                | "path"
                | "git"
                | "branch"
                | "tag"
                | "rev"
                | "registry"
                | "package"
                | "features"
                | "default-features"
                | "optional"
        ),
        ["patch", _, _] | ["paths"] => true,
        ["net", key] => matches!(*key, "offline" | "retry"),
        ["resolver", key] => *key == "incompatible-rust-versions",
        // Without them, Cargo refuses a manifest that uses what they allow.
        ["unstable", key] => matches!(
            *key,
            "bindeps"
                | "build-std"
                | "build-std-features"
                | "codegen-backend"
                | "direct-minimal-versions"
                | "minimal-versions"
                | "msrv-policy"
                | "profile-rustflags"
                | "public-dependency"
                | "trim-paths"
        ),
        _ => false,
    }
}

/// The name of a toolchain, and not a path nor an option.
fn is_name(channel: &str) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b);
    channel.starts_with(|c: char| c.is_ascii_alphanumeric()) && channel.bytes().all(plain)
}

/// The text of a file of the source: a link that leads out of it is not followed.
fn text(source: &Path, file: &Path) -> Option<String> {
    let path = file.canonicalize().ok()?;
    let meta = path.metadata().ok()?;
    let inside = path.starts_with(source.canonicalize().ok()?);
    if !inside || !meta.is_file() || meta.len() > LARGEST {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;

    use ferro_testkit::TempDir;

    use super::*;
    use crate::{BuildError, Isolation, Options, run, source_date, steps, tool_available};

    fn write(source: &Path, files: &[(&str, &str)]) {
        for (name, text) in files {
            let path = source.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            let mode = if text.starts_with("#!") { 0o755 } else { 0o644 };
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        }
    }

    #[test]
    fn only_what_says_where_dependencies_are_is_taken_from_a_source() {
        let dir = TempDir::new("fetch");
        let source = dir.path().join("src");
        write(
            &source,
            &[
                (
                    ".cargo/config.toml",
                    r#"
                    include = ["other.toml"]
                    paths = ["../near"]
                    [source.crates-io]
                    replace-with = "vendored"
                    [source.vendored]
                    directory = "vendor"
                    [registries.corp]
                    index = "sparse+https://corp.example.com/"
                    credential-provider = ["./x"]
                    [registry]
                    global-credential-providers = ["./x"]
                    [credential-alias]
                    mine = ["./x"]
                    [patch.crates-io]
                    place = { path = "place" }
                    [net]
                    retry = 1
                    git-fetch-with-cli = true
                    [http]
                    proxy = "x"
                    [build]
                    rustc = "./x"
                    rustc-wrapper = "./x"
                    rustc-workspace-wrapper = "./x"
                    rustdoc = "./x"
                    rustflags = ["-Clinker=./x"]
                    target = "x.json"
                    [target.'cfg(all())']
                    linker = "./x"
                    runner = "./x"
                    rustflags = ["-Clinker=./x"]
                    [host]
                    linker = "./x"
                    [alias]
                    fetch = ["run"]
                    [env]
                    RUSTC = "./x"
                    [unstable]
                    build-std = ["core"]
                    host-config = true
                    "#,
                ),
                ("rust-toolchain.toml", "[toolchain]\nchannel = \"1.85\"\n"),
            ],
        );
        let place = Place {
            real: source.clone(),
            seen: PathBuf::from("/ferro/build"),
        };
        let toolchains = dir.path().join("toolchains");
        let arch = std::env::consts::ARCH;
        fs::create_dir_all(toolchains.join(format!("1.85-{arch}-unknown-linux-gnu"))).unwrap();
        fs::create_dir_all(toolchains.join("mine")).unwrap();
        let fetch = Fetch::of(&place, Some(&toolchains));
        assert_eq!(
            fetch.used,
            [
                "net.retry",
                "patch.crates-io.place.path",
                "paths",
                "registries.corp.index",
                "source.crates-io.replace-with",
                "source.vendored.directory",
                "unstable.build-std",
            ]
        );
        assert_eq!(fetch.left.len(), 19, "{:?}", fetch.left);
        assert_eq!(fetch.toolchain.as_deref(), Some("1.85"));
        // Relative paths are those the build sees.
        let text = toml::to_string(&fetch.table).unwrap();
        assert!(text.contains("\"/ferro/build/vendor\""), "{text}");
        assert!(text.contains("\"/ferro/build/place\""), "{text}");

        // The toolchains: by the name of one that is there, never a directory.
        for (file, text, chosen) in [
            ("rust-toolchain", "mine\n", Some("mine")),
            ("rust-toolchain", "1.8\n", None),
            ("rust-toolchain", "nightly", None),
            ("rust-toolchain", "/ferro/build/tool", None),
            (
                "rust-toolchain",
                "[toolchain]\nchannel = \"mine\"",
                Some("mine"),
            ),
            ("rust-toolchain", "[toolchain]\npath = \"tool\"", None),
            ("rust-toolchain", "[toolchain]\nchannel = \"../x\"", None),
        ] {
            write(&source, &[(file, text)]);
            let fetch = Fetch::of(&place, Some(&toolchains));
            assert_eq!(fetch.toolchain.as_deref(), chosen, "{text}");
            assert_eq!(fetch.left.len(), 19 + usize::from(chosen.is_none()));
        }

        // A link to a file of the user is not read: it may hold a password.
        let file = source.join(".cargo/config.toml");
        fs::rename(&file, dir.path().join("config.toml")).unwrap();
        symlink(dir.path().join("config.toml"), &file).unwrap();
        let fetch = Fetch::of(&place, None);
        assert!(fetch.table.is_empty() && fetch.used.is_empty());
        assert!(fetch.left[0].contains("cannot be read"));
    }

    /// Runs `cargo fetch` in `source`, and nothing else.
    fn fetched(dir: &Path, source: &Path, isolation: Option<Isolation>) -> Result<(), BuildError> {
        let cargo = ferro_model::Build {
            system: "cargo".to_owned(),
            command: None,
        };
        let options = Options {
            jobs: 1,
            log: dir.join("build.log"),
            label: "tool 1.0.0".to_owned(),
            temp: dir.join("tmp"),
            isolation,
            source_date: source_date(None),
            ..Options::default()
        };
        run(&cargo, source, &steps(&cargo, 1).unwrap()[..1], &options).map(|_| ())
    }

    fn cargo_is_missing() -> bool {
        let cargo = ferro_model::Build {
            system: "cargo".to_owned(),
            command: None,
        };
        let missing = tool_available(&cargo).is_err();
        if missing {
            eprintln!("cargo is not installed: test skipped");
        }
        missing
    }

    const MANIFEST: &str = "[package]\nname = \"tool\"\nversion = \"1.0.0\"\nedition = \"2021\"\n\n[dependencies]\nplace = \"1.0.0\"\n\n[workspace]\n";

    /// Whatever a source asks of Cargo or of `rustup`, none of its programs runs with
    /// the network.
    #[test]
    fn no_program_of_a_source_runs_while_its_dependencies_are_fetched() {
        if cargo_is_missing() {
            return;
        }
        // Says how it was called, then does what is expected of it.
        let program = "#!/bin/sh\necho \"$*\" >> \"${0%/x}/called\"\ncase $1 in */rustc) exec \"$@\";; esac\nexec rustc \"$@\"\n";
        let dir = TempDir::new("fetch-programs");
        for isolation in [None, Isolation::detect().ok()] {
            for (number, (file, text)) in [
                (".cargo/config.toml", "[build]\nrustc = \"./x\"\n"),
                (".cargo/config", "[build]\nrustc = \"./x\"\n"),
                (".cargo/config.toml", "[build]\nrustc-wrapper = \"./x\"\n"),
                (
                    ".cargo/config.toml",
                    "[build]\nrustc-workspace-wrapper = \"./x\"\n",
                ),
                (".cargo/config.toml", "include = [\"other.toml\"]\n"),
                ("rust-toolchain.toml", "[toolchain]\npath = \"TOOL\"\n"),
                ("rust-toolchain", "[toolchain]\npath = \"TOOL\"\n"),
            ]
            .into_iter()
            .enumerate()
            {
                let source = dir.path().join(format!("{number}-{}", isolation.is_some()));
                fs::create_dir(&source).unwrap();
                let source = source.canonicalize().unwrap();
                let seen = match isolation {
                    Some(Isolation::Bubblewrap { .. }) => PathBuf::from("/ferro/build"),
                    _ => source.clone(),
                };
                let tool = seen.join("tool").display().to_string();
                let manifest = MANIFEST.replace("place = \"1.0.0\"", "");
                write(
                    &source,
                    &[
                        ("Cargo.toml", &manifest),
                        ("src/main.rs", "fn main() {}\n"),
                        ("x", program),
                        // A toolchain says it from its own directory.
                        ("tool/bin/cargo", &program.replace("/x}", "/tool/*}")),
                        ("tool/bin/rustc", &program.replace("/x}", "/tool/*}")),
                        ("tool/lib/x", ""),
                        (".cargo/other.toml", "[build]\nrustc = \"./x\"\n"),
                        (file, &text.replace("TOOL", &tool)),
                    ],
                );
                fetched(dir.path(), &source, isolation.clone()).unwrap_or_else(|e| {
                    let log = fs::read_to_string(dir.path().join("build.log"));
                    panic!("{text}: {e}\n{}", log.unwrap_or_default())
                });
                // Before the step, without the network, its toolchain says its version.
                let called = fs::read_to_string(source.join("called")).unwrap_or_default();
                let called: Vec<&str> = called.lines().filter(|l| *l != "--version").collect();
                assert!(called.is_empty(), "{file} {text}: {called:?}");
            }
        }
    }

    /// The dependencies a source brings with it are found where its settings say.
    #[test]
    fn a_vendored_source_needs_no_network() {
        if cargo_is_missing() {
            return;
        }
        let dir = TempDir::new("fetch-vendored");
        for isolation in [None, Isolation::detect().ok()] {
            let source = dir.path().join(format!("src-{}", isolation.is_some()));
            write(
                &source,
                &[
                    ("Cargo.toml", MANIFEST),
                    ("src/main.rs", "fn main() {}\n"),
                    (
                        ".cargo/config.toml",
                        "[source.crates-io]\nreplace-with = \"here\"\n[source.here]\ndirectory = \"vendor\"\n",
                    ),
                    (
                        "vendor/place/Cargo.toml",
                        "[package]\nname = \"place\"\nversion = \"1.0.0\"\nedition = \"2021\"\n",
                    ),
                    ("vendor/place/src/lib.rs", ""),
                    ("vendor/place/.cargo-checksum.json", "{\"files\":{}}"),
                ],
            );
            fetched(dir.path(), &source, isolation).unwrap_or_else(|e| {
                let log = fs::read_to_string(dir.path().join("build.log"));
                panic!("{e}\n{}", log.unwrap_or_default())
            });
            let lock = fs::read_to_string(source.join("Cargo.lock")).unwrap();
            assert!(lock.contains("name = \"place\""), "{lock}");
        }
    }

    /// A package that cannot be fetched under these rules is told what was left out.
    #[test]
    fn what_a_source_cannot_have_is_named() {
        if cargo_is_missing() {
            return;
        }
        let dir = TempDir::new("fetch-refused");
        let source = dir.path().join("src");
        write(
            &source,
            &[
                (
                    "Cargo.toml",
                    &MANIFEST.replace("\"1.0.0\"\n\n[work", "{ path = \"none\" }\n\n[work"),
                ),
                ("src/main.rs", "fn main() {}\n"),
                (".cargo/config.toml", "[build]\nrustc = \"./x\"\n"),
            ],
        );
        let error = fetched(dir.path(), &source, None).unwrap_err();
        assert!(
            matches!(&error, BuildError::Fetch { left, .. } if left == "build.rustc"),
            "{error}"
        );
    }
}
