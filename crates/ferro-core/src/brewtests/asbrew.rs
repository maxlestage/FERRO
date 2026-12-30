//! What a Brewfile asks for as Homebrew understands it, and what a package needs of another.

use ferro_brew::brewfile::Brewfile;

use super::*;

fn brewfile(ferro: &Ferro, world: &World, text: &str) -> Brewfile {
    let path = world.dir.path().join("Brewfile");
    std::fs::write(&path, text).unwrap();
    ferro.brewfile(&path).unwrap()
}

/// What `ferro brew bundle` does; returns the commands it asks to run.
fn follow(ferro: &mut Ferro, file: &Brewfile) -> Result<Vec<String>, Error> {
    let needs = ferro.brew_bundle_needs(file, |_| true)?;
    let plan = ferro.brew_bundle_plan(file, &needs)?;
    let done = ferro.brew_install(&plan, false, &mut Silent)?;
    // Those of the command line, when it can ask.
    let options = CaskOptions {
        administrator: true,
        vendor_programs: true,
        ..CaskOptions::default()
    };
    for cask in &needs.casks {
        let (plan, options) = ferro.brew_bundle_cask(cask, &options)?;
        ferro.cask_install(&plan, &options, &mut Silent)?;
    }
    let changed: Vec<String> = done.into_iter().map(|d| d.name).collect();
    ferro.brew_bundle_settle(file, &changed)?;
    Ok(needs.commands.into_iter().map(|(_, _, c)| c).collect())
}

/// The font of these tests in a Brewfile, in a directory of the test.
fn font_line(world: &World, options: &str) -> String {
    let fonts = world.dir.path().join("fonts");
    let fonts = fonts.display();
    format!("cask \"font-test\", args: {{ fontdir: \"{fonts}\" }}{options}\n")
}

/// `bundle/brew/installation.rb` writes the version without the revision of the package.
#[test]
fn a_version_file_has_the_whole_version() {
    assert!(ready());
    // Control: a revision is not part of it.
    for (version, written) in [("1.0_2", "1.0\n"), ("3.0_beta5", "3.0_beta5\n")] {
        let mut world = World::new();
        world.publish("app", version, &[]);
        let mut ferro = world.ferro();
        let path = world.dir.path().join(".app-version");
        let text = format!("brew \"app\", version_file: \"{}\"\n", path.display());
        let file = brewfile(&ferro, &world, &text);
        follow(&mut ferro, &file).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            written,
            "{version}"
        );
    }
}

/// A command is for a package that was just installed or upgraded: what is held was not.
#[test]
fn the_command_of_a_package_that_is_held_is_not_run_again() {
    assert!(ready());
    for held in ["nothing", "before", "by the file"] {
        let mut world = World::new();
        world.publish("app", "1.0", &[]);
        let mut ferro = world.ferro();
        install(&mut ferro, &["app"], Mode::Install).unwrap();
        if held == "before" {
            ferro.brew_pin("app", true).unwrap();
        }
        drop(ferro);
        world.publish("app", "2.0", &[]);
        let mut ferro = world.ferro();
        let pin = if held == "by the file" {
            ", pin: true"
        } else {
            ""
        };
        let text = format!("brew \"app\", postinstall: \"reset-it\"{pin}\n");
        let file = brewfile(&ferro, &world, &text);
        let commands = follow(&mut ferro, &file).unwrap();
        let version = ferro.brew_installed("app").unwrap().unwrap().keg.version;
        // Control: upgraded, its command is run.
        if held == "nothing" {
            assert_eq!((version.as_str(), commands.len()), ("2.0", 1));
            continue;
        }
        assert_eq!(version, "1.0");
        assert_eq!(commands, [] as [String; 0], "held {held}");
    }
}

#[test]
fn a_bundle_pins_an_application() {
    let mut world = World::new();
    font(&mut world, "1.0", true);
    let mut ferro = world.ferro();
    let file = brewfile(&ferro, &world, &font_line(&world, ", pin: true"));
    follow(&mut ferro, &file).unwrap();
    let here = ferro.cask_installed("font-test").unwrap().unwrap();
    assert_eq!(here.version.as_deref(), Some("1.0"));
    let needs = ferro.brew_bundle_needs(&file, |_| true).unwrap();
    assert!(
        here.pinned.is_some(),
        "it is not pinned, and the check says {:?}",
        needs.gaps
    );
}

/// `pin: true` holds the version that is there.
#[test]
fn a_bundle_does_not_upgrade_an_application_to_pin() {
    let mut world = World::new();
    font(&mut world, "1.0", true);
    let mut ferro = world.ferro();
    let file = brewfile(&ferro, &world, &font_line(&world, ""));
    follow(&mut ferro, &file).unwrap();
    drop(ferro);
    font(&mut world, "2.0", true);
    let mut ferro = world.ferro();
    let file = brewfile(&ferro, &world, &font_line(&world, ", pin: true"));
    follow(&mut ferro, &file).unwrap();
    let here = ferro.cask_installed("font-test").unwrap().unwrap();
    assert_eq!(here.version.as_deref(), Some("1.0"));
}

/// The example of Homebrew's documentation: `cask_args require_sha: true`.
#[test]
fn a_bundle_that_requires_digests_installs_nothing_without_one() {
    let mut world = World::new();
    let text = format!("cask_args require_sha: true\n{}", font_line(&world, ""));
    // Control: with a digest, it is installed.
    for digest in [true, false] {
        font(&mut world, "1.0", digest);
        let mut ferro = world.ferro();
        let file = brewfile(&ferro, &world, &text);
        assert_eq!(file.casks[0].args["require_sha"], true);
        let done = follow(&mut ferro, &file);
        let here = ferro.cask_installed("font-test").unwrap();
        assert_eq!(here.is_some(), digest, "{done:?}");
        if digest {
            let names = ["font-test".to_owned()];
            ferro
                .cask_uninstall(&names, false, false, &CaskOptions::default())
                .unwrap();
        }
    }
}

/// Homebrew gives `--adopt` to all that a Brewfile installs.
#[test]
fn a_bundle_takes_over_what_is_there_already() {
    let mut world = World::new();
    font(&mut world, "1.0", true);
    let mut ferro = world.ferro();
    let fonts = world.dir.path().join("fonts");
    std::fs::create_dir_all(&fonts).unwrap();
    std::fs::write(fonts.join("Test.ttf"), "1.0").unwrap();
    // Control: asked for, it is taken over.
    let options = CaskOptions {
        adopt: true,
        places: vec![("fontdir".to_owned(), fonts.display().to_string())],
        ..CaskOptions::default()
    };
    let names = ["font-test".to_owned()];
    ferro.cask_plan(&names, Mode::Install, &options).unwrap();
    let file = brewfile(&ferro, &world, &font_line(&world, ""));
    let done = follow(&mut ferro, &file);
    assert!(done.is_ok(), "{done:?}");
    assert!(ferro.cask_installed("font-test").unwrap().is_some());
}

/// A Brewfile goes to other machines, where the home directory has another name.
#[test]
fn a_brewfile_that_is_written_does_not_name_the_home_directory() {
    let mut world = World::new();
    font(&mut world, "1.0", true);
    let mut ferro = world.ferro();
    let file = brewfile(&ferro, &world, &font_line(&world, ""));
    follow(&mut ferro, &file).unwrap();
    // As it would be, had it been put there: nothing is written in the home directory.
    let config = world
        .root()
        .join("Caskroom/font-test/.metadata/config.json");
    let home = crate::brew::home().display().to_string();
    let text = std::fs::read_to_string(&config).unwrap();
    let fonts = world.dir.path().join("fonts").display().to_string();
    // Control: it is where the choice is kept.
    assert!(text.contains(&fonts), "{text}");
    std::fs::write(&config, text.replace(&fonts, &format!("{home}/My Fonts"))).unwrap();
    assert_eq!(
        ferro.brew_bundle_dump(&EVERYTHING).unwrap(),
        "cask \"font-test\", args: { fontdir: \"~/My Fonts\" }\n"
    );
}

/// Homebrew looks for Java among all that a package needs, not only what it names itself.
#[test]
fn a_package_finds_the_java_of_what_it_needs() {
    assert!(ready());
    let mut world = World::new();
    world.publish("openjdk", "25", &[]);
    world.publish("maven", "3", &["openjdk"]);
    // Control: the one that names it has it.
    for (name, needs) in [("direct", "openjdk"), ("indirect", "maven")] {
        world.publish(name, "1.0", &[needs]);
        let script = "#!/bin/sh\nJAVA_HOME=\"@@HOMEBREW_JAVA@@\"\n";
        let archive = tar_gz(&[Entry::bin(&format!("{name}/1.0/bin/{name}"), script)]);
        let digest = sha256(&archive);
        let path = format!("/bottles/{name}/blobs/sha256:{digest}");
        world.server.serve(&path, archive);
        let formula = world.catalog.formulas.last_mut().unwrap();
        formula.bottle.as_mut().unwrap().sha256 = digest;
    }
    let mut ferro = world.ferro();
    install(&mut ferro, &["direct", "indirect"], Mode::Install).unwrap();
    for name in ["direct", "indirect"] {
        let text = std::fs::read_to_string(world.root().join("bin").join(name)).unwrap();
        let java = world.root().join("opt/openjdk/libexec");
        assert!(text.contains(&java.display().to_string()), "{name}: {text}");
    }
}
