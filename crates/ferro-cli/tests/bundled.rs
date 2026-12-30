//! `ferro brew bundle` in a script.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::{Command, Output};

use ferro_testkit::TempDir;

/// A prefix with `app` in it, linked or not.
fn prefix(root: &Path, linked: bool) {
    let (home, prefix) = (root.join("ferro"), root.join("prefix"));
    std::fs::create_dir_all(&home).unwrap();
    let config = format!("[homebrew]\nprefix = \"{}\"\n", prefix.display());
    std::fs::write(home.join("config.toml"), config).unwrap();
    let keg = prefix.join("Cellar/app/1.2");
    std::fs::create_dir_all(keg.join("bin")).unwrap();
    std::fs::write(keg.join("bin/app"), "of the package").unwrap();
    let receipt =
        r#"{"installed_on_request":true,"source":{"tap":"homebrew/core","spec":"stable"}}"#;
    std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt).unwrap();
    for dir in ["opt", "bin", "var/homebrew/linked"] {
        std::fs::create_dir_all(prefix.join(dir)).unwrap();
    }
    std::fs::create_dir_all(root.join("project/config")).unwrap();
    std::os::unix::fs::symlink(&keg, prefix.join("opt/app")).unwrap();
    if linked {
        std::os::unix::fs::symlink(&keg, prefix.join("var/homebrew/linked/app")).unwrap();
        std::os::unix::fs::symlink("../Cellar/app/1.2/bin/app", prefix.join("bin/app")).unwrap();
    }
}

fn ferro(root: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ferro"))
        .args(arguments)
        .current_dir(root.join("project"))
        .env("FERRO_HOME", root.join("ferro"))
        .env("HOME", root)
        .env("FERRO_OFFLINE", "1")
        .output()
        .unwrap()
}

#[test]
fn check_fails_when_a_package_is_not_linked() {
    for linked in [true, false] {
        let dir = TempDir::new("cli-bundle-check");
        prefix(dir.path(), linked);
        let file = dir.path().join("project/Brewfile");
        std::fs::write(file, "brew \"app\", link: true\n").unwrap();
        let ran = ferro(dir.path(), &["brew", "bundle", "check"]);
        assert_eq!(ran.status.success(), linked, "linked: {linked}, {ran:?}");
    }
}

#[test]
fn a_version_file_is_written_where_the_command_runs() {
    for (file, option) in [
        ("Brewfile", None),
        ("config/Brewfile", Some("--file=config/Brewfile")),
    ] {
        let dir = TempDir::new("cli-bundle-version");
        prefix(dir.path(), true);
        let project = dir.path().join("project");
        let text = "brew \"app\", version_file: \".app-version\"\n";
        std::fs::write(project.join(file), text).unwrap();
        let mut arguments = vec!["brew", "bundle", "install"];
        arguments.extend(option);
        let ran = ferro(dir.path(), &arguments);
        let version = std::fs::read_to_string(project.join(".app-version"));
        assert_eq!(version.ok().as_deref(), Some("1.2\n"), "{file}: {ran:?}");
    }
}
