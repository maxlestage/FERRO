use super::*;

/// The scripts of Perl itself are run by it, not by the Perl of macOS, whose modules are others.
#[test]
fn the_scripts_of_perl_are_run_by_it() {
    let prefix = Prefix::new(Path::new("/opt/homebrew"));
    let tag = Tag::parse("arm64_tahoe").unwrap();
    let first = |name: &str, dependencies: &[&str]| {
        let formula = BrewFormula {
            name: name.to_owned(),
            version: "5.42.0".to_owned(),
            bottle: Some(crate::Bottle {
                sha256: String::new(),
                cellar: ":any".to_owned(),
                tag: None,
            }),
            dependencies: dependencies.iter().map(|&d| d.to_owned()).collect(),
            ..BrewFormula::default()
        };
        let recipe = Recipe::new(&formula, &[], &prefix, &tag).unwrap();
        String::from_utf8(recipe.text(b"#!@@HOMEBREW_PERL@@\n").unwrap()).unwrap()
    };
    // Controls: one that asks for it has it, and any other has that of the system.
    assert_eq!(
        first("ack", &["perl"]),
        "#!/opt/homebrew/opt/perl/bin/perl\n"
    );
    assert!(first("ack", &[]).starts_with("#!/usr/bin/perl5"));
    assert_eq!(first("perl", &[]), "#!/opt/homebrew/opt/perl/bin/perl\n");
}
