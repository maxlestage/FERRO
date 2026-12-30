//! One application that fails, or that Homebrew renamed, among others.

use serde_json::json;

use super::*;

fn one(world: &World, token: &str, version: &str) -> CaskEntry {
    let archive = tar_gz(&[Entry::file("Test.ttf", &format!("{token} {version}"))]);
    CaskEntry {
        token: token.into(),
        version: version.into(),
        sha256: Some(sha256(&archive)),
        urls: vec![
            world
                .server
                .serve(&format!("/{token}-{version}.tar.gz"), archive),
        ],
        artifacts: vec![json!({ "font": ["Test.ttf", {"target": format!("{token}.ttf")}] })],
        ..CaskEntry::default()
    }
}

fn fonts(world: &World) -> CaskOptions {
    CaskOptions {
        places: vec![(
            "fontdir".to_owned(),
            world.dir.path().join("fonts").display().to_string(),
        )],
        ..CaskOptions::default()
    }
}

fn put(
    ferro: &mut Ferro,
    names: &[&str],
    mode: Mode,
    options: &CaskOptions,
) -> Result<Vec<String>, Error> {
    let names: Vec<String> = names.iter().map(|&n| n.to_owned()).collect();
    let plan = ferro.cask_plan(&names, mode, options)?;
    let done = ferro.cask_install(&plan, options, &mut Silent)?;
    Ok(done.into_iter().map(|d| d.name).collect())
}

fn version(ferro: &Ferro, token: &str) -> String {
    ferro
        .cask_installed(token)
        .unwrap()
        .unwrap()
        .version
        .unwrap()
}

/// What failed, and what did not.
fn partly(result: Result<Vec<String>, Error>) -> (Vec<String>, Vec<String>) {
    let Err(Error::CasksPartly { done, failed, .. }) = result else {
        panic!("{result:?}");
    };
    let done = done.into_iter().map(|done| done.name).collect();
    (failed.into_iter().map(|(name, _)| name).collect(), done)
}

/// An upgrade of all of them, of which one cannot be downloaded, or put in place, or needs
/// one that could not: the others are upgraded, and the failures told.
#[test]
fn an_application_that_fails_does_not_keep_the_others_back() {
    for damaged in ["download", "content"] {
        let mut world = World::new();
        let names = ["font-one", "font-three", "font-two"];
        world.catalog.casks = names.map(|t| one(&world, t, "1")).to_vec();
        let options = fonts(&world);
        let mut ferro = world.ferro();
        put(&mut ferro, &names, Mode::Install, &options).unwrap();
        world.catalog.casks = names.map(|t| one(&world, t, "2")).to_vec();
        match damaged {
            "download" => world.catalog.casks[0].sha256 = Some("0".repeat(64)),
            _ => {
                world.catalog.casks[0].artifacts = ["None.ttf", "Nor.ttf"]
                    .map(|name| json!({ "font": [name] }))
                    .to_vec()
            }
        }
        world.catalog.casks[1].depends_on.casks = vec!["font-one".into()];
        world.catalog.generated_at += 1;
        drop(ferro);
        let mut ferro = world.ferro();
        let result = put(&mut ferro, &[], Mode::Upgrade, &options);
        let said = result.as_ref().unwrap_err().to_string();
        let (failed, done) = partly(result);
        assert_eq!(failed, ["font-one", "font-three"], "{damaged}");
        assert_eq!(done, ["font-two"]);
        assert!(said.contains("font-one was not upgraded: "), "{said}");
        assert!(said.ends_with("upgraded all the same: font-two"), "{said}");
        let there = names.map(|name| version(&ferro, name));
        assert_eq!(there, ["1", "1", "2"]);
    }
}

/// Homebrew renamed it since: it takes this name, and the former one leads to it.
#[test]
fn a_renamed_application_is_upgraded() {
    for (mode, named, same_files) in [
        (Mode::Upgrade, vec![], true),
        (Mode::Upgrade, vec!["font-old"], false),
        (Mode::Upgrade, vec!["font-new"], true),
    ] {
        let mut world = World::new();
        world.catalog.casks = ["font-old", "font-z"].map(|t| one(&world, t, "1")).to_vec();
        let options = fonts(&world);
        let mut ferro = world.ferro();
        put(&mut ferro, &["font-old", "font-z"], Mode::Install, &options).unwrap();
        let mut newer = one(&world, "font-new", "2");
        if same_files {
            newer.artifacts = one(&world, "font-old", "1").artifacts;
        }
        newer.old_tokens = vec!["font-old".into()];
        world.catalog.casks = vec![newer, one(&world, "font-z", "2")];
        world.catalog.cask_renames = [("font-old".to_owned(), "font-new".to_owned())].into();
        world.catalog.generated_at += 1;
        drop(ferro);
        let mut ferro = world.ferro();
        let done = put(&mut ferro, &named, mode, &options).unwrap();
        let all: &[&str] = if named.is_empty() {
            &["font-new", "font-z"]
        } else {
            &["font-new"]
        };
        assert_eq!(done, all, "{mode:?} {named:?}");
        let here: Vec<_> = ferro
            .cask_list()
            .unwrap()
            .into_iter()
            .map(|c| c.token)
            .collect();
        assert_eq!(here, ["font-new", "font-z"]);
        assert_eq!(
            [version(&ferro, "font-new"), version(&ferro, "font-old")],
            ["2", "2"]
        );
        let room = ferro
            .brew_place()
            .unwrap()
            .prefix
            .root()
            .join("Caskroom/font-old");
        assert_eq!(std::fs::read_link(room).unwrap(), Path::new("font-new"));
        let font = |name: &str| world.dir.path().join("fonts").join(name);
        let (now, gone) = match same_files {
            true => ("font-old.ttf", "font-new.ttf"),
            false => ("font-new.ttf", "font-old.ttf"),
        };
        assert_eq!(std::fs::read_to_string(font(now)).unwrap(), "font-new 2");
        assert!(!font(gone).exists());
        // Its former name goes with it.
        ferro
            .cask_uninstall(&["font-old".to_owned()], false, false, &options)
            .unwrap();
        assert!(!font(now).exists());
        let caskroom = ferro.brew_place().unwrap().prefix.root().join("Caskroom");
        assert_eq!(std::fs::read_dir(caskroom).unwrap().count(), 1);
    }
}

/// The others are removed, then what failed is told; what is still needed stays.
#[test]
fn one_that_cannot_be_removed_does_not_keep_the_others() {
    let mut world = World::new();
    let names = ["font-a", "font-b", "font-c", "font-d"];
    world.catalog.casks = names.map(|t| one(&world, t, "1")).to_vec();
    world.catalog.casks[1].artifacts.insert(
        0,
        json!({"uninstall": [{"script": {"executable": "/usr/bin/false"}}]}),
    );
    world.catalog.casks[1].depends_on.casks = vec!["font-d".into()];
    let options = CaskOptions {
        vendor_programs: true,
        ..fonts(&world)
    };
    let mut ferro = world.ferro();
    put(&mut ferro, &names, Mode::Install, &options).unwrap();
    let result = ferro.cask_uninstall(&names.map(str::to_owned), false, false, &options);
    let result = result.map(|done| done.into_iter().map(|done| done.name).collect());
    let (failed, done) = partly(result);
    assert_eq!(failed, ["font-b", "font-d"]);
    assert_eq!(done, ["font-a", "font-c"]);
    let here: Vec<_> = ferro
        .cask_list()
        .unwrap()
        .into_iter()
        .map(|c| c.token)
        .collect();
    assert_eq!(here, ["font-b", "font-d"]);
}
