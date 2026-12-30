//! `brew link --force` is not `--overwrite`, which keeps what it replaces.

#![allow(clippy::unwrap_used)]

use std::process::Command;

use ferro_testkit::TempDir;

/// Whether a file of the user, in the way of a command, is still there after `arguments`.
fn stays(arguments: &[&str]) -> bool {
    let dir = TempDir::new("cli-force");
    let (home, prefix) = (dir.path().join("ferro"), dir.path().join("prefix"));
    std::fs::create_dir_all(&home).unwrap();
    let config = format!("[homebrew]\nprefix = \"{}\"\n", prefix.display());
    std::fs::write(home.join("config.toml"), config).unwrap();
    let keg = prefix.join("Cellar/app/1");
    std::fs::create_dir_all(keg.join("bin")).unwrap();
    std::fs::write(keg.join("bin/app"), "of the package").unwrap();
    let receipt =
        r#"{"installed_on_request":true,"source":{"tap":"homebrew/core","spec":"stable"}}"#;
    std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt).unwrap();
    std::fs::create_dir_all(prefix.join("opt")).unwrap();
    std::os::unix::fs::symlink(&keg, prefix.join("opt/app")).unwrap();
    std::fs::create_dir_all(prefix.join("bin")).unwrap();
    std::fs::write(prefix.join("bin/app"), "written by hand").unwrap();
    let ran = Command::new(env!("CARGO_BIN_EXE_ferro"))
        .args(arguments)
        .env("FERRO_HOME", &home)
        .env("HOME", dir.path())
        .env("FERRO_OFFLINE", "1")
        .output()
        .unwrap();
    let stayed = std::fs::read(prefix.join("bin/app")).unwrap() == b"written by hand";
    // What leaves its place is kept, and it is said where.
    let said = String::from_utf8(ran.stderr).unwrap();
    let kept = said.split(" was moved to ").nth(1);
    assert_eq!(kept.is_none(), stayed, "{said}");
    if let Some(kept) = kept {
        let kept = std::fs::read(kept.lines().next().unwrap().trim()).unwrap();
        assert_eq!(kept, b"written by hand");
    }
    stayed
}

#[test]
fn force_does_not_replace_the_files_of_the_user() {
    // Controls.
    assert!(stays(&["brew", "link", "app"]));
    assert!(!stays(&["brew", "link", "--overwrite", "app"]));
    assert!(stays(&["brew", "link", "--force", "app"]));
}
