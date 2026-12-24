//! Where the checks meet the files that nobody reads and the reasons that nobody signs.

use std::os::unix::fs::symlink;

use super::*;

fn check(world: &World, file: &Path) -> Vec<FormulaCheck> {
    let mut ferro = world.ferro();
    let files = [file.to_path_buf()];
    ferro
        .check_formulas(&files, &CheckOptions::default(), &mut Silent)
        .unwrap()
}

fn problems(checks: &[FormulaCheck]) -> Vec<String> {
    let all = checks.iter().flat_map(|check| &check.problems);
    all.cloned().collect()
}

/// Whoever adds a registry reads no link in it and no file beyond a megabyte: the check and
/// the signature say so, and read none either.
#[test]
fn what_nobody_would_read_is_refused_by_the_check_and_the_signature() {
    let world = World::new();
    let file = world.write("tool", "", &[], &[]);
    let registry = world.registry();
    let key = world.dir.path().join("key");
    crate::generate_key(&key).unwrap();
    let sign = || crate::sign_registry(&registry, &key, 30);
    let refused = |what: &str| {
        let said = problems(&world.check(&CheckOptions::default()));
        assert!(said.len() == 1 && said[0].contains(what), "{said:?}");
        let error = sign().unwrap_err().to_string();
        assert!(error.contains(what), "{error}");
    };
    let text = std::fs::read_to_string(&file).unwrap();
    let filled = "# more\n".repeat(200_000);
    std::fs::write(&file, format!("{text}{filled}")).unwrap();
    refused("larger than");
    let bumps = bump(&world, std::slice::from_ref(&file), &BumpOptions::default());
    let reason = bumps[0].reason.as_deref().unwrap();
    assert!(bumps[0].status == "error" && reason.contains("larger than"));
    std::fs::write(&file, &text).unwrap();
    let withdrawal = file.with_file_name("0.9.0.withdrawn");
    let said = "schema = 1\nname = \"tool\"\nversion = \"0.9.0\"\ndate = \"2026-01-01\"\nseverity = \"broken\"\nreason = \"it is\"\n";
    std::fs::write(&withdrawal, format!("{said}{filled}")).unwrap();
    refused("larger than");
    std::fs::remove_file(&withdrawal).unwrap();

    // A link of the registry, named itself; and one that no registry has.
    let elsewhere = world.dir.path().join("elsewhere.toml");
    std::fs::write(&elsewhere, &text).unwrap();
    let link = file.with_file_name("link.toml");
    symlink(&elsewhere, &link).unwrap();
    let said = problems(&check(&world, &link));
    assert!(said.len() == 1 && said[0].contains("is a link"), "{said:?}");
    let same = CheckOptions {
        against: Some(registry.display().to_string()),
        ..deep()
    };
    std::fs::rename(&file, world.dir.path().join("aside")).unwrap();
    let against = (world.ferro())
        .check_formulas(std::slice::from_ref(&elsewhere), &same, &mut Silent)
        .unwrap();
    assert!(!against[0].unchanged, "{against:?}");
    std::fs::rename(world.dir.path().join("aside"), &file).unwrap();
    std::fs::remove_file(&link).unwrap();
    let alone = world.dir.path().join("alone.toml");
    symlink(&elsewhere, &alone).unwrap();
    assert!(check(&world, &alone)[0].valid);

    // What says how the registry is maintained, and what it signed.
    for name in ["registry.toml", "ferro-registry.toml"] {
        let settings = world.dir.path().join("settings");
        std::fs::write(&settings, "").unwrap();
        symlink(&settings, registry.join(name)).unwrap();
        let said = problems(&world.check(&CheckOptions::default()));
        assert!(
            said.len() == 1 && said[0].contains(name) && said[0].contains("it is a link"),
            "{said:?}"
        );
        assert_eq!(sign().is_ok(), name == "registry.toml");
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "");
        for file in [name, "ferro-registry.toml", "ferro-registry.sig"] {
            let _ = std::fs::remove_file(registry.join(file));
        }
    }
    // Nor is anything written where a link leads.
    let kept = world.dir.path().join("kept");
    std::fs::write(&kept, "of the user").unwrap();
    symlink(&kept, registry.join("ferro-registry.sig")).unwrap();
    assert!(sign().unwrap_err().to_string().contains("is a link"));
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "of the user");
}

/// The check says of a reason what whoever signs it is told, word for word.
#[test]
fn a_reason_that_cannot_be_signed_does_not_pass_the_check() {
    let world = World::new();
    let file = world.write("tool", "", &[], &[]);
    let key = world.dir.path().join("key");
    crate::generate_key(&key).unwrap();
    let withdrawal = file.with_file_name("0.9.0.withdrawn");
    for (reason, valid) in [
        ("it writes in /etc".to_owned(), true),
        ("run `ferro update` now".to_owned(), false),
        ("the \u{201c}fast\u{201d} mode is wrong".to_owned(), false),
        (
            "the \u{2018}fast\u{2019} mode\u{202e} is wrong".to_owned(),
            false,
        ),
        ("see https://example.org".to_owned(), false),
        ("see example.org/fix".to_owned(), false),
        ("two\nlines".to_owned(), false),
        ("  ".to_owned(), false),
        ("long ".repeat(200), false),
    ] {
        let text = format!(
            "schema = 1\nname = \"tool\"\nversion = \"0.9.0\"\ndate = \"2026-01-01\"\nseverity = \"broken\"\nreason = {reason:?}\n"
        );
        // As TOML writes them.
        let text = text.replace("\\u{202e}", "\\u202e");
        std::fs::write(&withdrawal, text).unwrap();
        let said = problems(&world.check(&CheckOptions::default()));
        let signed = crate::sign_registry(&world.registry(), &key, 30);
        assert_eq!(
            (said.is_empty(), signed.is_ok()),
            (valid, valid),
            "{reason}: {said:?}"
        );
        if let Err(error) = signed {
            let (_, why) = said[0].split_once(".withdrawn: ").unwrap();
            assert!(error.to_string().contains(why), "{error}\n{why}");
        }
        for file in ["ferro-registry.toml", "ferro-registry.sig"] {
            let _ = std::fs::remove_file(world.registry().join(file));
        }
    }
}
