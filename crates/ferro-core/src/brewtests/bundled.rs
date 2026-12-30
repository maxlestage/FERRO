//! What a Brewfile asks for, and what follows from it.

use ferro_brew::brewfile::Brewfile;

use super::*;

fn brewfile(ferro: &Ferro, world: &World, text: &str) -> Brewfile {
    let path = world.dir.path().join("Brewfile");
    std::fs::write(&path, text).unwrap();
    ferro.brewfile(&path).unwrap()
}

fn whats(ferro: &Ferro, file: &Brewfile) -> Vec<String> {
    let needs = ferro.brew_bundle_needs(file, |_| true).unwrap();
    needs.gaps.into_iter().map(|gap| gap.what).collect()
}

/// What `ferro brew bundle` does.
fn follow(ferro: &mut Ferro, file: &Brewfile) -> Result<Vec<crate::BundleGap>, Error> {
    let needs = ferro.brew_bundle_needs(file, |_| true)?;
    let plan = ferro.brew_bundle_plan(file, &needs)?;
    let done = ferro.brew_install(&plan, false, &mut Silent)?;
    let changed: Vec<String> = done.into_iter().map(|d| d.name).collect();
    Ok(ferro.brew_bundle_settle(file, &changed)?.1)
}

#[test]
fn a_bundle_cleanup_keeps_what_a_keepme_says_is_needed() {
    assert!(ready());
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    world.publish("free", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app", "free"], Mode::Install).unwrap();
    let needing = world.dir.path().join("venv");
    std::fs::write(&needing, "").unwrap();
    let keepme = world.root().join("Cellar/app/1.0/.keepme");
    std::fs::write(keepme, format!("{}\n", needing.display())).unwrap();
    let file = brewfile(&ferro, &world, "");
    let [packages, _] = ferro.brew_bundle_extra(&file).unwrap();
    // Control: the other one goes.
    assert!(packages.contains(&"free".to_owned()));
    assert_eq!(packages, ["free"]);
}

#[test]
fn a_bundle_check_sees_a_package_that_is_not_linked() {
    assert!(ready());
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    let file = brewfile(&ferro, &world, "brew \"app\"\n");
    // Control: linked, all is there.
    assert_eq!(whats(&ferro, &file), [] as [String; 0]);
    ferro.brew_link("app", false, false).unwrap();
    assert!(!whats(&ferro, &file).is_empty(), "nothing is said");
}

#[test]
fn a_bundle_check_sees_a_link_that_is_not_as_written() {
    assert!(ready());
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    let file = brewfile(&ferro, &world, "brew \"app\", link: false\n");
    assert!(!whats(&ferro, &file).is_empty(), "nothing is said");
}

#[test]
fn a_bundle_links_a_package_that_is_not_linked() {
    assert!(ready());
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    ferro.brew_link("app", false, false).unwrap();
    // Control: written, it is done.
    let file = brewfile(&ferro, &world, "brew \"app\", link: true\n");
    follow(&mut ferro, &file).unwrap();
    assert!(world.root().join("bin/app").is_symlink());
    ferro.brew_link("app", false, false).unwrap();
    let file = brewfile(&ferro, &world, "brew \"app\"\n");
    follow(&mut ferro, &file).unwrap();
    assert!(world.root().join("bin/app").is_symlink());
}

#[test]
fn a_bundle_pins_the_version_that_is_there() {
    assert!(ready());
    for pinned in [true, false] {
        let mut world = World::new();
        world.publish("app", "1.0", &[]);
        let mut ferro = world.ferro();
        install(&mut ferro, &["app"], Mode::Install).unwrap();
        if pinned {
            // Control: pinned already, it stays.
            ferro.brew_pin("app", true).unwrap();
        }
        drop(ferro);
        world.publish("app", "2.0", &[]);
        let mut ferro = world.ferro();
        let file = brewfile(&ferro, &world, "brew \"app\", pin: true\n");
        follow(&mut ferro, &file).unwrap();
        let app = ferro.brew_installed("app").unwrap().unwrap();
        assert!(app.pinned.is_some());
        assert_eq!(app.keg.version, "1.0", "pinned before: {pinned}");
    }
}

#[test]
fn a_bundle_goes_on_when_one_cannot_be_linked() {
    assert!(ready());
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    world.publish("other", "1.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["app", "other"], Mode::Install).unwrap();
    ferro.brew_link("app", false, false).unwrap();
    std::fs::write(world.root().join("bin/app"), "written by hand").unwrap();
    let text = "brew \"app\", link: true\nbrew \"other\", pin: true\n";
    let file = brewfile(&ferro, &world, text);
    let left = follow(&mut ferro, &file).unwrap();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].line == 1 && left[0].what.starts_with("app is not linked"));
    let other = ferro.brew_installed("other").unwrap().unwrap();
    assert!(other.pinned.is_some(), "the line after was left out");
}

#[test]
fn a_bundle_installs_what_is_not_to_be_linked_beside_what_it_conflicts_with() {
    assert!(ready());
    let mut world = World::new();
    world.publish("one", "1.0", &[]);
    world.publish("app", "1.0", &[]);
    world.catalog.formulas.last_mut().unwrap().conflicts = vec![("one".into(), "both".into())];
    let mut ferro = world.ferro();
    install(&mut ferro, &["one"], Mode::Install).unwrap();
    // Control: to be linked, it is refused.
    let file = brewfile(&ferro, &world, "brew \"app\"\n");
    let needs = ferro.brew_bundle_needs(&file, |_| true).unwrap();
    assert_eq!(needs.packages, [] as [String; 0]);
    let file = brewfile(&ferro, &world, "brew \"app\", link: false\n");
    let needs = ferro.brew_bundle_needs(&file, |_| true).unwrap();
    assert_eq!(needs.packages, ["app"], "{:?}", needs.gaps);
    let left = follow(&mut ferro, &file).unwrap();
    assert_eq!(left, []);
    let app = ferro.brew_installed("app").unwrap().unwrap();
    assert!(!app.linked && ferro.brew_installed("one").unwrap().unwrap().linked);
    assert_eq!(whats(&ferro, &file), [] as [String; 0]);
}

/// Whether one that is not linked by default is linked is for its user to say.
#[test]
fn a_bundle_leaves_the_links_of_what_is_not_linked_by_default() {
    assert!(ready());
    let mut world = World::new();
    world.publish("tool", "1.0", &[]);
    let formula = world.catalog.formulas.last_mut().unwrap();
    formula.keg_only = Some("it conflicts with something".to_owned());
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], Mode::Install).unwrap();
    let file = brewfile(&ferro, &world, "brew \"tool\"\n");
    for linked in [false, true] {
        ferro.brew_link("tool", linked, false).unwrap();
        assert_eq!(whats(&ferro, &file), [] as [String; 0]);
        follow(&mut ferro, &file).unwrap();
        let here = ferro.brew_installed("tool").unwrap().unwrap();
        assert_eq!(here.linked, linked);
    }
}
