//! What going back does when it is not alone, or not whole.

use std::fmt::Write;
use std::sync::{Arc, Mutex};

use serde_json::json;

use super::*;

fn command(ferro: &Ferro) {
    ferro.db.end_batch();
    ferro.db.start_batch();
}

fn uninstall(ferro: &mut Ferro, names: &[&str]) {
    let names: Vec<String> = names.iter().map(|&n| n.to_owned()).collect();
    ferro.brew_uninstall(&names, false).unwrap();
}

fn there(ferro: &Ferro) -> Vec<String> {
    let all = ferro.brew_list().unwrap().into_iter();
    all.map(|p| format!("{} {}", p.keg.name, p.keg.version))
        .collect()
}

fn one(world: &World, token: &str, version: &str, more: &[&str]) -> CaskEntry {
    let mut files = vec![Entry::file("Test.ttf", &format!("{token} {version}"))];
    files.extend(more.iter().map(|name| Entry::file(name, version)));
    let archive = tar_gz(&files);
    let mut artifacts = vec![json!({ "font": ["Test.ttf", {"target": format!("{token}.ttf")}] })];
    artifacts.extend(more.iter().map(|name| json!({ "font": [name] })));
    CaskEntry {
        token: token.into(),
        version: version.into(),
        sha256: Some(sha256(&archive)),
        urls: vec![
            world
                .server
                .serve(&format!("/{token}-{version}.tar.gz"), archive),
        ],
        artifacts,
        ..CaskEntry::default()
    }
}

fn fonts(world: &World) -> CaskOptions {
    let fonts = world.dir.path().join("fonts").display().to_string();
    CaskOptions {
        places: vec![("fontdir".to_owned(), fonts)],
        ..CaskOptions::default()
    }
}

fn put(ferro: &mut Ferro, names: &[&str], mode: Mode, options: &CaskOptions) -> Result<(), Error> {
    let names: Vec<String> = names.iter().map(|&n| n.to_owned()).collect();
    let plan = ferro.cask_plan(&names, mode, options)?;
    ferro.cask_install(&plan, options, &mut Silent).map(drop)
}

/// `a` and `b` need `x`; `a` needs `y` too, which nobody publishes any more: `a` stays, and
/// `b` is not to come back without `x`.
#[test]
fn what_two_need_comes_though_the_first_one_does_not() {
    assert!(ready());
    let mut world = World::new();
    world.publish("x", "1.0", &[]);
    world.publish("y", "1.0", &[]);
    world.publish("a", "1.0", &["x", "y"]);
    world.publish("b", "1.0", &["x"]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["a", "b"], Mode::Install).unwrap();
    command(&ferro);
    uninstall(&mut ferro, &["a", "b"]);
    let id = ferro.history(1).unwrap()[0].id;
    command(&ferro);
    uninstall(&mut ferro, &["x", "y"]);
    drop(ferro);
    world.catalog.formulas.retain(|f| f.name != "y");
    world.catalog.generated_at += 1;
    let mut ferro = world.ferro();
    let back = ferro.brew_plan_rollback(&BrewUndo::Command(id)).unwrap();
    let steps: Vec<&str> = back.steps.iter().map(|s| s.name.as_str()).collect();
    ferro.brew_go_back(&back, &mut Silent).unwrap();
    assert_eq!(steps, ["x", "b"]);
    assert_eq!(there(&ferro), ["b 1.0", "x 1.0"]);
}

/// What one brings can need, today, one that comes back at its own version.
#[test]
fn one_that_comes_back_is_put_once() {
    assert!(ready());
    let mut world = World::new();
    world.publish("x", "1.0", &[]);
    world.publish("z", "1.0", &[]);
    world.publish("a", "1.0", &["x"]);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["a", "z"], Mode::Install).unwrap();
    command(&ferro);
    uninstall(&mut ferro, &["a", "z"]);
    let id = ferro.history(1).unwrap()[0].id;
    command(&ferro);
    uninstall(&mut ferro, &["x"]);
    drop(ferro);
    world.publish("z", "2.0", &[]);
    world.publish("x", "2.0", &["z"]);
    let mut ferro = world.ferro();
    let back = ferro.brew_plan_rollback(&BrewUndo::Command(id)).unwrap();
    let steps: Vec<_> = back
        .steps
        .iter()
        .map(|s| (s.name.as_str(), s.then.as_deref().unwrap()))
        .collect();
    ferro.brew_go_back(&back, &mut Silent).unwrap();
    assert_eq!(
        steps.iter().filter(|(name, _)| *name == "z").count(),
        1,
        "{steps:?}"
    );
}

/// The same promise as `what_is_left_of_a_command_is_kept_whatever_comes_after`, when what was
/// undone first is an application that goes.
#[test]
fn what_is_left_of_a_command_that_removed_first_is_kept() {
    assert!(ready());
    let mut world = World::new();
    world.publish("x", "1.0", &[]);
    world.catalog.casks = vec![one(&world, "font-a", "1", &[])];
    let options = fonts(&world);
    let mut ferro = world.ferro();
    command(&ferro);
    put(&mut ferro, &["font-a"], Mode::Install, &options).unwrap();
    drop(ferro);
    world.catalog.casks = vec![
        one(&world, "font-a", "2", &[]),
        one(&world, "font-b", "1", &[]),
    ];
    world.catalog.generated_at += 1;
    let mut ferro = world.ferro();
    command(&ferro);
    put(&mut ferro, &["font-a", "font-b"], Mode::Install, &options).unwrap();
    let id = ferro.history(1).unwrap()[0].id;
    command(&ferro);
    let back = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
    assert_eq!(back.steps.len(), 2, "{back:?}");
    // As a kill between the two would leave it.
    let removed = ["font-b".to_owned()];
    ferro
        .cask_uninstall_with(&removed, (false, false), &options, back.undoes())
        .unwrap();
    for _ in 0..11 {
        command(&ferro);
        install(&mut ferro, &["x"], Mode::Install).unwrap();
        uninstall(&mut ferro, &["x"]);
    }
    ferro.cleanup(false, false).unwrap();
    ferro.brew_sweep(&ferro.brew_place().unwrap());
    let back = ferro.brew_plan_rollback(&BrewUndo::Command(id)).unwrap();
    assert!(back.left.is_empty(), "{:?}", back.left);
    assert_eq!(back.steps.len(), 1);
}

/// What was said while it worked.
struct Said(Arc<Mutex<String>>);

impl tracing::Subscriber for Said {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::WARN
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Text<'a>(&'a mut String);
        impl tracing::field::Visit for Text<'_> {
            fn record_debug(&mut self, _: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                let _ = writeln!(self.0, "{value:?}");
            }
        }
        event.record(&mut Text(&mut self.0.lock().unwrap()));
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// A command upgraded a package and two applications; when it is undone, the second one cannot
/// be: what there is to know of the first one, and that the package went back, is told.
#[test]
fn what_went_back_before_a_failure_is_told() {
    assert!(ready());
    went_back(false);
    went_back(true);
}

/// `fails`: the second one finds its place taken.
fn went_back(fails: bool) {
    let mut world = World::new();
    world.publish("app", "1.0", &[]);
    world.catalog.casks = vec![
        one(&world, "font-a", "1", &[]),
        one(&world, "font-b", "1", &["Own.ttf"]),
    ];
    let options = fonts(&world);
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &["app"], Mode::Install).unwrap();
    put(&mut ferro, &["font-a", "font-b"], Mode::Install, &options).unwrap();
    drop(ferro);
    world.publish("app", "2.0", &[]);
    world.catalog.casks = vec![
        one(&world, "font-a", "2", &[]),
        one(&world, "font-b", "2", &[]),
    ];
    world.catalog.generated_at += 1;
    let mut ferro = world.ferro();
    command(&ferro);
    install(&mut ferro, &[], Mode::Upgrade).unwrap();
    put(&mut ferro, &[], Mode::Upgrade, &options).unwrap();
    let place = world.dir.path().join("fonts");
    // Something to say of the first one.
    std::fs::remove_file(place.join("font-a.ttf")).unwrap();
    command(&ferro);
    let back = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
    assert_eq!(back.steps.len(), 3, "{back:?}");
    /// The user puts a font of this name when the first one is being put back.
    struct Meanwhile(PathBuf);
    impl Progress for Meanwhile {
        fn step(&mut self, name: &str, step: Step) {
            if name == "font-a" && step == Step::Install {
                std::fs::write(&self.0, "mine").unwrap();
            }
        }
        fn downloading(&mut self, _: &str, _: u64, _: Option<u64>) {}
    }
    if !fails {
        let did = ferro.brew_go_back(&back, &mut Silent).unwrap();
        assert!(
            did.notes
                .iter()
                .any(|(_, note)| note.contains("was not there any more"))
        );
        return;
    }
    let said = Arc::new(Mutex::new(String::new()));
    let mut meanwhile = Meanwhile(place.join("Own.ttf"));
    let error = tracing::subscriber::with_default(Said(said.clone()), || {
        ferro.brew_go_back(&back, &mut meanwhile).unwrap_err()
    });
    let said = format!("{error}\n{}", said.lock().unwrap());
    assert_eq!(there(&ferro), ["app 1.0"]);
    let version = |token: &str| {
        ferro
            .cask_installed(token)
            .unwrap()
            .unwrap()
            .version
            .unwrap()
    };
    assert_eq!([version("font-a"), version("font-b")], ["1", "2"]);
    assert!(said.contains("font-a 1"), "{said}");
    let told = [
        said.contains("app 1.0"),
        said.contains("was not there any more"),
    ];
    assert_eq!(told, [true, true], "{said}");
}

/// Homebrew: `check_dependent_casks` looks at all the installed casks, whatever their tap.
#[test]
fn what_an_application_of_another_tap_needs_stays() {
    assert!(ready());
    let mut world = World::new();
    let mut app = one(&world, "font-app", "1", &[]);
    app.depends_on.casks = vec!["font-lib".into()];
    world.catalog.casks = vec![app, one(&world, "font-lib", "1", &[])];
    let options = fonts(&world);
    let mut ferro = world.ferro();
    put(&mut ferro, &["font-app"], Mode::Install, &options).unwrap();
    let lib = ["font-lib".to_owned()];
    let needed = |ferro: &Ferro| {
        matches!(
            ferro.cask_removal(&lib, false),
            Err(Error::BrewNeeded { .. })
        )
    };
    assert!(needed(&ferro));
    let receipt = world
        .root()
        .join("Caskroom/font-app/.metadata/INSTALL_RECEIPT.json");
    let text = std::fs::read_to_string(&receipt).unwrap();
    assert!(text.contains("homebrew/cask"), "{text}");
    std::fs::write(&receipt, text.replace("homebrew/cask", "acme/tools")).unwrap();
    assert_eq!(
        ferro
            .cask_installed("font-app")
            .unwrap()
            .unwrap()
            .other_tap(),
        Some("acme/tools")
    );
    assert!(
        needed(&ferro),
        "it would be removed under the one that needs it"
    );
}

/// An upgrade that also gave the application its new name is undone as any other.
#[test]
fn an_upgrade_with_a_new_name_is_undone() {
    assert!(ready());
    for renamed in [false, true] {
        let mut world = World::new();
        world.catalog.casks = vec![one(&world, "font-old", "1", &[])];
        let options = fonts(&world);
        let mut ferro = world.ferro();
        command(&ferro);
        put(&mut ferro, &["font-old"], Mode::Install, &options).unwrap();
        drop(ferro);
        let token = if renamed { "font-new" } else { "font-old" };
        let mut newer = one(&world, token, "2", &[]);
        if renamed {
            newer.old_tokens = vec!["font-old".into()];
            world.catalog.cask_renames = [("font-old".to_owned(), "font-new".to_owned())].into();
        }
        world.catalog.casks = vec![newer];
        world.catalog.generated_at += 1;
        let mut ferro = world.ferro();
        command(&ferro);
        put(&mut ferro, &[], Mode::Upgrade, &options).unwrap();
        let back = ferro.brew_plan_rollback(&BrewUndo::Last).unwrap();
        assert!(back.left.is_empty(), "renamed: {renamed}: {:?}", back.left);
    }
}
