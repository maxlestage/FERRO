//! What a policy asks of the packages and the applications of Homebrew.

use super::graph::{font, publish_all};
use super::*;
use crate::{CaskOptions, Policy};

fn rule(ferro: &mut Ferro, text: &str) {
    let policy = Policy::parse(text, "test").unwrap();
    ferro.policy_apply(&policy).unwrap();
}

fn planned(ferro: &Ferro, name: &str) -> Result<Vec<String>, String> {
    let plan = ferro.brew_plan(&owned(&[name]), Mode::Install);
    let plan = plan.map_err(|error| error.to_string())?;
    Ok(plan.steps.into_iter().map(|s| s.formula.name).collect())
}

fn application(ferro: &Ferro, name: &str) -> Result<usize, String> {
    let plan = ferro.cask_plan(&owned(&[name]), Mode::Install, &CaskOptions::default());
    let plan = plan.map_err(|error| error.to_string())?;
    Ok(plan.packages.steps.len() + plan.steps.len())
}

fn denied(said: Result<impl std::fmt::Debug, String>, why: &str) {
    let said = said.unwrap_err();
    assert!(said.contains(why), "{said}");
}

#[test]
fn a_rule_means_the_same_for_the_packages_of_homebrew() {
    let Some(world) = World::new() else { return };
    let mut ferro = world.ferro();
    let versions = [
        ("argtable3", "3.3.1_1"),
        ("ca-certificates", "2026-12-03"),
        ("node", "25.2.1"),
        ("node@22", "22.22.3"),
        ("node@21", "21.7.3"),
        ("openssl@3", "3.4.1"),
        ("early", "1.4rc5"),
        ("node-build", "5.4.7"),
    ];
    let formulas = versions.map(|(name, version)| world.formula(name, version, &[]));
    let catalog = Catalog {
        formulas: formulas.to_vec(),
        casks: vec![font("font-new", "latest", &[], &[])],
        ..Catalog::default()
    };
    publish_all(&ferro, catalog);
    for (text, refused) in [
        (
            "[versions]\ndeny = [\"argtable3 <99999999\"]",
            &["argtable3"][..],
        ),
        ("[versions]\ndeny = [\"argtable3@3.3.1\"]", &["argtable3"]),
        ("[versions]\ndeny = [\"node@21\"]", &["node@21"]),
        ("[versions]\ndeny = [\"node <25\"]", &["node@22", "node@21"]),
        ("[versions]\ndeny = [\"openssl@3 <3.5\"]", &["openssl@3"]),
        ("[versions]\ndeny = [\"openssl@3 <3.4\"]", &[]),
        ("[versions]\nallow_prerelease = false", &["early"]),
        (
            "[packages]\ndeny = [\"node\"]",
            &["node", "node@22", "node@21"],
        ),
        (
            "[packages]\ndeny = [\"homebrew/node\"]",
            &["node", "node@22", "node@21"],
        ),
        ("[packages]\ndeny = [\"company/*\"]", &[]),
        (
            "[packages]\nallow = [\"node\", \"homebrew/[a-z]\"]",
            &[
                "argtable3",
                "ca-certificates",
                "node@22",
                "node@21",
                "openssl@3",
                "early",
                "node-build",
                "font-new",
            ],
        ),
        ("[packages]\nallow = [\"homebrew/*\"]", &[]),
        (
            "[packages]\ndeny = [\"homebrew/cask/font-new\"]",
            &["font-new"],
        ),
        // Nobody can tell which version `latest` is.
        ("[versions]\ndeny = [\"font-new <3\"]", &["font-new"]),
    ] {
        rule(&mut ferro, text);
        let named = ferro.policy_file().display().to_string();
        for (name, _) in versions {
            match refused.contains(&name) {
                true => denied(planned(&ferro, name), &named),
                false => assert_eq!(planned(&ferro, name).unwrap(), [name], "{text}"),
            }
        }
        match refused.contains(&"font-new") {
            true => denied(application(&ferro, "font-new"), &named),
            false => assert_eq!(application(&ferro, "font-new"), Ok(1), "{text}"),
        }
    }
}
