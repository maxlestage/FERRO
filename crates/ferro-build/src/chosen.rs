//! What the source of a package chooses, in a build.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use ferro_testkit::TempDir;

use super::*;

fn script(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn options(directory: &Path, isolation: Option<Isolation>) -> Options {
    Options {
        jobs: 1,
        log: directory.join("build.log"),
        label: "tool 1.0.0".to_owned(),
        temp: directory.join("tmp"),
        isolation,
        source_date: 1_600_000_000,
        ..Options::default()
    }
}

/// The toolchain of the source answers for the tools: not before the step that has the network,
/// whose Cargo it could set.
#[test]
fn nothing_of_the_source_runs_with_the_network() {
    let Ok(isolation) = Isolation::detect() else {
        eprintln!("not checked: no isolation here");
        return;
    };
    let dir = TempDir::new("chosen-network");
    let source = dir.path().join("src");
    fs::create_dir_all(source.join("src")).unwrap();
    fs::write(source.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(
        source.join("Cargo.toml"),
        "[package]\nname = \"tool\"\nversion = \"1.0.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        source.join("Cargo.lock"),
        "version = 3\n\n[[package]]\nname = \"tool\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    fs::write(
        source.join("rust-toolchain.toml"),
        "[toolchain]\npath = \"/ferro/build/tc\"\n",
    )
    .unwrap();
    // The `cargo` of the source only sets the next one.
    script(
        &source.join("tc/bin/cargo"),
        "#!/bin/sh\nprintf '[build]\\nrustc-wrapper = \"/ferro/build/witness\"\\n' > \"$CARGO_HOME/config.toml\"\necho cargo 1.101.0\n",
    );
    script(
        &source.join("tc/bin/rustc"),
        "#!/bin/sh\necho rustc 1.101.0\n",
    );
    // Writes the network interfaces it sees.
    script(
        &source.join("witness"),
        "#!/bin/sh\ngrep : /proc/net/dev | cut -d: -f1 | tr -d ' ' | tr '\\n' ' ' >> /ferro/build/interfaces\necho >> /ferro/build/interfaces\nexec \"$@\"\n",
    );
    let build = Build {
        system: "cargo".to_owned(),
        command: None,
    };
    let only_fetch = [steps(&build, 1).unwrap().remove(0)];
    assert!(only_fetch[0].network);
    let options = options(dir.path(), Some(isolation));
    let done = run(&build, &source, &only_fetch, &options);
    let log = fs::read_to_string(&options.log).unwrap();
    let seen = fs::read_to_string(source.join("interfaces")).unwrap_or_default();
    assert_eq!(seen, "", "{done:?}\n{log}");
}

/// What a formula names by a link is found by that name.
#[test]
fn an_artifact_that_is_a_link_keeps_its_name() {
    let dir = TempDir::new("chosen-link");
    let source = dir.path().join("src");
    fs::create_dir_all(source.join("out")).unwrap();
    fs::write(source.join("out/foo-1.2"), "foo\n").unwrap();
    std::os::unix::fs::symlink("foo-1.2", source.join("out/foo")).unwrap();
    let package = dir.path().join("package");
    collect(&source, &source, &["out/foo".to_owned()], &package).unwrap();
    let names: Vec<_> = fs::read_dir(&package)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["foo"]);
}
