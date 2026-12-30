//! An older version that leaves for a new one, and what is left when it is interrupted.

use super::*;

/// The uninstallation of `x`, killed at the first call that `at` finds; what the next command
/// tells. `reply`: what the system answers until then.
fn killed(
    world: &mut World,
    at: impl Fn(&Call) -> bool + 'static,
    reply: impl Fn(&Call) -> Option<Answer> + 'static,
) -> Vec<String> {
    let cask = installed(&world.prefix, "x").unwrap();
    let (staging, copy) = (world.prefix.staging(), world.path("copy"));
    let (from, to) = (staging.clone(), copy.clone());
    world.mac.reply = Box::new(move |call| {
        if at(call) {
            crate::fs::copy_all(&from, &to).unwrap();
            panic!("killed here");
        }
        reply(call)
    });
    let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = uninstall(&world.context(), &cask);
    }));
    assert!(killed.is_err());
    let _ = fs::remove_dir_all(&staging);
    crate::fs::copy_all(&copy, &staging).unwrap();
    let recovered = crate::pour::recover(&world.prefix).unwrap();
    recovered
        .into_iter()
        .flat_map(|found| found.notes)
        .collect()
}

fn vendor(world: &World) -> (PathBuf, PathBuf, PathBuf, Vec<Value>) {
    let vendor = world.library.join("Vendor");
    close(&vendor);
    let (one, two) = (vendor.join("one"), vendor.join("two"));
    let kept = world.home.join("Library/Kept");
    let artifacts = vec![
        json!({"uninstall": [{"delete": [one, two], "trash": "~/Library/Kept"}]}),
        json!({"app": ["X.app"]}),
    ];
    world
        .install(&order("x", "1", &artifacts), &bundle("1", "com.x"))
        .unwrap();
    for file in [&one, &two] {
        fs::write(file, "").unwrap();
    }
    fs::create_dir_all(&kept).unwrap();
    (one, two, kept, artifacts)
}

/// Nobody may use `sudo`: both commands are left to type, and the trash comes after.
#[test]
fn what_is_left_to_type_is_told_after_an_interruption() {
    let mut world = closed_mac();
    let (one, two, _, _) = vendor(&world);
    world.administrator = false;
    let trash = |call: &Call| call.shown().contains("trashItemAtURL");
    let notes = killed(&mut world, trash, as_root).join("\n");
    for file in [&one, &two] {
        assert!(file.exists());
        assert!(
            notes.contains(&file.display().to_string()),
            "{} is not told: {notes}",
            file.display()
        );
    }
}

/// The first one failed, as the command would have said at its end.
#[test]
fn what_failed_is_told_after_an_interruption() {
    let mut world = closed_mac();
    let (one, _, _, _) = vendor(&world);
    let failing = one.clone();
    let second = |call: &Call| call.root && call.shown().ends_with("/two");
    let notes = killed(&mut world, second, move |call| {
        match call.root && call.shown().ends_with(&failing.display().to_string()) {
            true => fails(""),
            false => as_root(call),
        }
    });
    let notes = notes.join("\n");
    assert!(one.exists());
    assert!(notes.contains(&one.display().to_string()), "{notes}");
}

/// The older version has something only the administrator removes (`more`), and its files of
/// the user go to the trash: what the new version writes there is not to follow them.
fn writes_after(more: Value, administrator: bool, steps: Value) -> (World, PathBuf) {
    let mut world = closed_mac();
    let support = world.home.join("Library/Support/X");
    let (made, gone) = (support.clone(), support.clone());
    world.mac.reply = Box::new(move |call| {
        let line = call.shown();
        if line.ends_with("MacOS/X") {
            fs::create_dir_all(&made).unwrap();
            fs::write(made.join("new"), "new").unwrap();
            return says("printed");
        }
        if line.contains("trashItemAtURL") {
            assert_eq!(Path::new(call.args.last().unwrap()), gone);
            fs::remove_dir_all(&gone).unwrap();
            return says("");
        }
        if line.contains("launchctl print system/com.x.helper") {
            return says("");
        }
        as_root(call)
    });
    let mut uninstall = json!({"trash": "~/Library/Support/X"});
    for (key, value) in more.as_object().unwrap() {
        uninstall[key] = value.clone();
    }
    let artifacts = [
        json!({"uninstall": [uninstall]}),
        json!({"app": ["X.app"]}),
        json!({"postflight_steps": [{"steps": steps}]}),
    ];
    world
        .install(&order("x", "1", &artifacts), &bundle("1", "com.x"))
        .unwrap();
    assert!(support.join("new").exists());
    fs::write(support.join("old"), "").unwrap();
    world.administrator = administrator;
    let done = world.upgrade(&order("x", "2", &artifacts), &bundle("2", "com.x"));
    done.unwrap();
    (world, support)
}

#[test]
fn what_a_step_writes_stays_without_the_administrator() {
    let steps = |world: &str| {
        json!([{"type": "write", "path": {"base": "home", "path": world},
                "content": "new", "overwrite": true}])
    };
    // It does, when there is nothing for the administrator.
    let (_world, support) = writes_after(json!({}), false, steps("Library/Support/X/new"));
    assert!(support.join("new").exists());
    let more = json!({"launchctl": "com.x.helper"});
    let (_world, support) = writes_after(more, false, steps("Library/Support/X/new"));
    assert!(support.join("new").exists(), "it went to the trash");
}

/// What the user is then to delete as the administrator would take away what is written there.
#[test]
fn what_is_left_to_delete_is_not_written_in() {
    let mut world = closed_mac();
    let vendor = world.library.join("Vendor");
    close(&vendor);
    let steps = json!([{"type": "write", "path": {"base": "absolute", "path": vendor.join("x/new")},
        "content": "new", "overwrite": true}]);
    let old = [
        json!({"uninstall": [{"delete": vendor.join("x")}]}),
        json!({"app": ["X.app"]}),
    ];
    let new = [
        json!({"app": ["X.app"]}),
        json!({"postflight_steps": [{"steps": steps}]}),
    ];
    world
        .install(&order("x", "1", &old), &bundle("1", "com.x"))
        .unwrap();
    // It is open, and not the one it is in.
    fs::create_dir(vendor.join("x")).unwrap();
    world.administrator = false;
    let refused = world.upgrade(&order("x", "2", &new), &bundle("2", "com.x"));
    let reason = refused.unwrap_err().to_string();
    assert!(
        reason.contains("only an administrator can remove"),
        "{reason}"
    );
    assert!(!vendor.join("x/new").exists());
}

#[test]
fn what_a_program_that_prints_writes_stays() {
    let run = |more: Value| {
        let mut step = json!({"type": "run",
            "command": {"base": "appdir", "path": "X.app/Contents/MacOS/X"}});
        for (key, value) in more.as_object().unwrap() {
            step[key] = value.clone();
        }
        json!([step])
    };
    let (_world, support) = writes_after(json!({}), false, run(json!({})));
    assert!(support.join("new").exists());
    let printed = json!({"stdout_path": {"base": "staged_path", "path": "printed"}});
    let (_world, support) = writes_after(json!({}), false, run(printed));
    assert!(support.join("new").exists(), "it went to the trash");
}

/// A link for the administrator, then a program: as installed, so upgraded.
#[test]
fn a_link_of_the_new_version_is_not_one_of_the_older_one() {
    let mut world = closed_mac();
    world.mac.reply = Box::new(|call| match call.shown().ends_with("MacOS/X") {
        true => says(""),
        false => as_root(call),
    });
    world.administrator = false;
    let place = world.path("Applications/Closed");
    close(&place);
    let artifacts = [
        json!({"app": ["X.app"]}),
        json!({"postflight_steps": [{"steps": [
            {"type": "symlink", "sudo": true,
             "source": {"base": "appdir", "path": "X.app/Contents/MacOS/X"},
             "target": {"base": "appdir", "path": "Closed/x"}},
            {"type": "run", "command": {"base": "appdir", "path": "X.app/Contents/MacOS/X"}}]}]}),
    ];
    let done = world
        .install(&order("x", "1", &artifacts), &bundle("1", "com.x"))
        .unwrap();
    assert_eq!(done.remaining.len(), 1);
    world
        .upgrade(&order("x", "2", &artifacts), &bundle("2", "com.x"))
        .unwrap();
}

/// Two packages of macOS with files in the same directory: it goes once both are gone.
#[test]
fn a_directory_two_packages_share_goes_with_the_second() {
    let system = TempDir::new("caskroom-shared");
    let root = system.path().to_path_buf();
    let volume = root.display().to_string();
    let shared = root.join("Vendor");
    fs::create_dir(&shared).unwrap();
    for file in ["one", "two"] {
        fs::write(shared.join(file), "").unwrap();
    }
    let mut world = World::with(false, move |call| {
        let args: Vec<_> = call.args.iter().map(|a| a.to_string_lossy()).collect();
        let given = call.input.split(|byte| *byte == 0);
        let given = given.filter(|p| !p.is_empty()).map(|p| {
            use std::os::unix::ffi::OsStrExt;
            PathBuf::from(std::ffi::OsStr::from_bytes(p))
        });
        match call.program.file_name()?.to_str()? {
            "pkgutil" if args[0].starts_with("--pkgs=") => {
                says(&format!("{}\n", args[0].strip_prefix("--pkgs=").unwrap()))
            }
            "pkgutil" if args[0] == "--pkg-info-plist" => says(&format!(
                "<key>volume</key><string>{volume}</string>\
                 <key>install-location</key><string>Vendor</string>"
            )),
            "pkgutil" if args[0] == "--files" => {
                says(&format!("{}\n", args[1].rsplit('.').next().unwrap()))
            }
            "xargs" if args.iter().any(|a| a == "/bin/rm") => {
                given.for_each(|path| drop(fs::remove_file(path)));
                says("")
            }
            "xargs" if args.iter().any(|a| a == "/bin/rmdir") => {
                let failed = given.filter(|path| fs::remove_dir(path).is_err());
                match failed.count() {
                    0 => says(""),
                    _ => fails(""),
                }
            }
            "pkgutil" | "true" | "installer" => says(""),
            _ => None,
        }
    });
    world.administrator = true;
    let artifacts = [
        json!({"uninstall": [{"pkgutil": ["com.x.one", "com.x.two"]}]}),
        json!({"pkg": ["x.pkg"]}),
    ];
    let order = Order {
        file_name: "x.pkg",
        ..order("x", "1", &artifacts)
    };
    world.install(&order, b"xar!").unwrap();
    world.uninstall("x").unwrap();
    assert!(!shared.join("one").exists() && !shared.join("two").exists());
    assert!(!shared.exists(), "the empty directory stays");
}

#[test]
fn a_linked_image_goes_under_the_new_name() {
    let world = World::new(true);
    let artifacts = [json!({"app_image": ["x.AppImage"]})];
    let archive = zip(&[Entry::file("x.AppImage", "1"), Entry::file("b", "")]);
    world
        .install(&order("x", "1", &artifacts), &archive)
        .unwrap();
    let source = world.path("brew/Caskroom/x/1/x.AppImage");
    let target = fs::read_link(&source).unwrap();
    fs::remove_file(&source).unwrap();
    fs::rename(&target, &source).unwrap();
    symlink(&source, &target).unwrap();
    rename(&world.prefix, "x", "y").unwrap();
    world.uninstall("y").unwrap();
    assert!(!present(&target), "a link to nothing stays");
}

/// An older Homebrew linked an AppImage: it is of the cask under its new name too.
#[test]
fn a_linked_image_follows_the_new_name() {
    for renamed in [false, true] {
        let world = World::new(true);
        let artifacts = [json!({"app_image": ["x.AppImage"]})];
        let archive = zip(&[Entry::file("x.AppImage", "1"), Entry::file("b", "")]);
        world
            .install(&order("x", "1", &artifacts), &archive)
            .unwrap();
        let source = world.path("brew/Caskroom/x/1/x.AppImage");
        let target = fs::read_link(&source).unwrap();
        fs::remove_file(&source).unwrap();
        fs::rename(&target, &source).unwrap();
        symlink(&source, &target).unwrap();
        let token = if renamed { "y" } else { "x" };
        if renamed {
            rename(&world.prefix, "x", "y").unwrap();
        }
        let done = world.upgrade(&order(token, "2", &artifacts), &archive);
        assert!(done.is_ok(), "renamed: {renamed}: {done:?}");
    }
}
