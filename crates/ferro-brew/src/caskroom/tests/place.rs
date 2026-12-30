//! Words for a shell, a command whose place a package takes, and an application that was there.

use super::*;

#[test]
fn a_shell_reads_a_word_as_it_was() {
    for text in ["a b", "$HOME", "~/x y", "a~b"] {
        let quoted = super::super::run::quoted(text);
        let said = std::process::Command::new("/bin/bash")
            .args(["-c", &format!("printf %s {quoted}")])
            .env("HOME", "/elsewhere")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(said.stdout).unwrap(), text, "{quoted}");
    }
}

/// `prefix/bin/tool` leads to `target`; whether the package `tool` takes its place.
fn takes(target: impl Fn(&Path) -> PathBuf) -> bool {
    let dir = ferro_testkit::TempDir::new("brew-place");
    let root = dir.path().join("prefix");
    let prefix = crate::Prefix::new(&root);
    prefix.prepare().unwrap();
    let program = dir.path().join("Applications/Tool.app/Contents/MacOS/tool");
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    fs::write(&program, "of the application").unwrap();
    fs::write(dir.path().join("mine"), "mine").unwrap();
    let version = root.join("Caskroom/tool-app/1");
    fs::create_dir_all(&version).unwrap();
    fs::write(version.join("tool"), "in the Caskroom").unwrap();
    let records = root.join("Caskroom/tool-app/.metadata");
    fs::create_dir_all(&records).unwrap();
    let receipt = r#"{"uninstall_artifacts":[{"binary":["Tool.app/Contents/MacOS/tool"]}]}"#;
    fs::write(records.join("INSTALL_RECEIPT.json"), receipt).unwrap();
    // As Homebrew leaves it: the application moved, and a link in its place.
    symlink(
        dir.path().join("Applications/Tool.app"),
        version.join("Tool.app"),
    )
    .unwrap();
    fs::create_dir_all(root.join("bin")).unwrap();
    symlink(target(dir.path()), root.join("bin/tool")).unwrap();

    let keg = prefix.keg("tool", "1.0");
    fs::create_dir_all(keg.path.join("bin")).unwrap();
    fs::write(keg.path.join("bin/tool"), "of the package").unwrap();
    fs::write(keg.path.join(crate::receipt::FILE), "{}").unwrap();
    let mut journal = crate::fs::Journal::new(prefix.staging().join("journal"));
    let options = crate::link::Options { overwrite: false };
    let backups = root.join("Backup");
    let linked = crate::link::link(&prefix, &keg, None, &options, &backups, &mut journal).unwrap();
    journal.commit();
    linked.is_ok() && fs::read(root.join("bin/tool")).unwrap() == b"of the package"
}

#[test]
fn a_package_takes_the_place_of_a_command_of_an_application() {
    // Controls: one that stays in the Caskroom gives its place, one's own does not.
    assert!(takes(|dir| dir.join("prefix/Caskroom/tool-app/1/tool")));
    assert!(!takes(|dir| dir.join("mine")));
    // `binary "#{appdir}/Tool.app/Contents/MacOS/tool"`
    assert!(takes(
        |dir| dir.join("Applications/Tool.app/Contents/MacOS/tool")
    ));
}

/// `--force`: what the user had put there is kept, elsewhere.
#[test]
fn an_application_that_was_there_is_put_aside_when_asked() {
    let world = World::new(false);
    let place = world.path("Applications/X.app");
    fs::create_dir_all(place.join("Contents")).unwrap();
    fs::write(place.join("Contents/mine"), "mine").unwrap();
    let artifacts = [json!({"app": ["X.app"]})];
    let first = order("x", "1", &artifacts);
    let before = world.state();
    assert!(world.install(&first, &bundle("1", "com.x")).is_err());
    assert_eq!(world.state(), before);
    let forced = Order {
        replace: true,
        ..first
    };
    let done = world.install(&forced, &bundle("1", "com.x")).unwrap();
    assert!(!place.join("Contents/mine").exists() && place.join("Contents").exists());
    let kept = done.notes.iter().find(|note| note.contains("was moved to"));
    let kept = PathBuf::from(kept.unwrap().rsplit(" moved to ").next().unwrap());
    assert_eq!(fs::read(kept.join("Contents/mine")).unwrap(), b"mine");

    // One that another application has stays its own.
    let other = Order {
        token: "y",
        ..forced
    };
    let refused = world.install(&other, &bundle("1", "com.x")).unwrap_err();
    assert!(
        matches!(&refused, BrewError::Occupied { owner: Some(x), .. } if x == "x"),
        "{refused}"
    );
    // The same one again takes nothing aside.
    let again = world
        .upgrade(
            &Order {
                version: "2",
                ..forced
            },
            &bundle("2", "com.x"),
        )
        .unwrap();
    assert!(
        !again.notes.iter().any(|note| note.contains("moved to")),
        "{again:?}"
    );
}

/// `suite staged_path, target: "Vox"`: Homebrew moved the whole version, and left a link.
#[test]
fn what_was_moved_as_a_whole_goes_too() {
    let world = World::new(false);
    let staged = world.path("brew/Caskroom/x/1");
    let suite = json!({"suite": [staged.to_str().unwrap(), {"target": "Vox"}]});
    let artifacts = [suite.clone()];
    let refused = check(&world.context(), &order("x", "1", &artifacts));
    assert!(refused.is_err());

    let place = world.path("Applications/Vox");
    fs::create_dir_all(place.join("Vox.app")).unwrap();
    fs::create_dir_all(staged.parent().unwrap().join(".metadata/1")).unwrap();
    symlink(&place, &staged).unwrap();
    let cask = Cask {
        token: "x".into(),
        version: Some("1".into()),
        artifacts: vec![suite],
        ..Cask::default()
    };
    let done = uninstall(&world.context(), &cask).unwrap();
    assert!(
        !place.exists() && !staged.parent().unwrap().exists(),
        "{} {done:?}",
        place.exists()
    );
    assert!(
        world.path("Applications").exists() && done.notes.is_empty(),
        "{done:?}"
    );
}
