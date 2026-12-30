use super::*;

/// Homebrew replaces the links that a cask made, not those of the user into an application.
#[test]
fn a_link_of_the_user_into_an_application_is_not_one_of_a_cask() {
    let dir = TempDir::new("brew-link-user");
    let prefix = prefix(&dir);
    let app = dir.path().join("Applications/Edit.app");
    fill(&app, &["Contents/MacOS/edit"]);
    // What is left in the Caskroom once an application is in its place.
    fs::create_dir_all(prefix.root().join("Caskroom/edit-app/1")).unwrap();
    symlink(&app, prefix.root().join("Caskroom/edit-app/1/Edit.app")).unwrap();
    let mine = prefix.root().join("bin/edit");
    let package = keg(&prefix, "edit", &["bin/edit"]);

    // Control: a link of the user to any other place is in the way.
    fill(dir.path(), &["elsewhere/edit"]);
    symlink(dir.path().join("elsewhere/edit"), &mine).unwrap();
    assert_eq!(conflicts(&prefix, &package).unwrap().len(), 1);
    assert!(attempt(&prefix, &package, None, false).is_err());
    fs::remove_file(&mine).unwrap();

    let program = app.join("Contents/MacOS/edit");
    symlink(&program, &mine).unwrap();
    let said = conflicts(&prefix, &package).unwrap().len();
    let done = attempt(&prefix, &package, None, false);
    assert_eq!(fs::read_link(&mine).unwrap(), program, "{done:?}");
    assert_eq!(said, 1);

    // Control: that of the cask gives its place.
    let records = prefix.root().join("Caskroom/edit-app/.metadata");
    fs::create_dir_all(&records).unwrap();
    let receipt = r#"{"uninstall_artifacts":[{"app":["Edit.app"]},{"binary":["Edit.app/Contents/MacOS/edit"]}]}"#;
    fs::write(records.join("INSTALL_RECEIPT.json"), receipt).unwrap();
    assert_eq!(conflicts(&prefix, &package).unwrap(), []);
    attempt(&prefix, &package, None, false).unwrap();
    assert_ne!(fs::read_link(&mine).unwrap(), program);
}
