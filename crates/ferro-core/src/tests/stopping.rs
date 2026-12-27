//! Stopping on request: what is in place stays, what was downloaded serves again.

use super::*;

/// Asks to stop while the package of this name is being put in place.
pub(crate) struct StopAt {
    pub stop: Stop,
    pub name: &'static str,
    pub steps: Vec<String>,
}

impl Progress for StopAt {
    fn step(&mut self, package: &str, step: Step) {
        if step == Step::Install {
            self.steps.push(package.to_owned());
            if package == self.name {
                self.stop.ask();
            }
        }
    }

    fn downloading(&mut self, _: &str, _: u64, _: Option<u64>) {}
}

/// Asks to stop once `path` was asked for.
pub(crate) fn once_asked(server: &TestServer, path: &str, stop: &Stop) {
    while server.hits(path) == 0 {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    stop.ask();
}

fn installed(ferro: &Ferro) -> Vec<String> {
    let all = ferro.list().unwrap().into_iter();
    all.map(|p| p.name).collect()
}

const FIVE: [&str; 5] = ["a", "b", "c", "d", "e"];

#[test]
fn what_is_in_place_stays_and_the_rest_is_not_begun() {
    let world = World::new();
    for name in FIVE {
        world.publish(name, "1.0.0", &[]);
    }
    let mut ferro = world.ferro();
    ferro.start_batch();
    let plan = ferro.plan_install(&targets(&FIVE), InstallOptions::default());
    let plan = plan.unwrap();
    let stop = Stop::default();
    ferro.set_stop(stop.clone());
    let name = "b";
    let mut progress = StopAt {
        stop,
        name,
        steps: Vec::new(),
    };
    let error = ferro.install(&plan, &mut progress).unwrap_err();
    assert!(
        matches!(error, Error::Stopped { done: 2, of: 5 }),
        "{error}"
    );
    assert_eq!(error.to_string(), "stopped, as asked: 2 of 5 packages done");
    // The one that was being put in place is, and the third was not begun.
    assert_eq!(progress.steps, ["a", "b"]);
    drop(ferro);

    let mut ferro = world.ferro();
    assert_eq!(installed(&ferro), ["a", "b"]);
    let history = ferro.history(10).unwrap();
    let done = |r: &TransactionRecord| r.status == TransactionStatus::Committed;
    assert!(
        history.len() == 2 && history.iter().all(done),
        "{history:?}"
    );
    assert!(ferro.verify(&[], true, &mut Silent).unwrap().intact());
    // Neither what was prepared for the others, nor an operation to put right, is left.
    let left = ferro.cleanup(false, true).unwrap();
    assert_eq!((left.leftovers, left.interrupted), (0, 0), "{left:?}");

    // They are one command, which can be undone.
    ferro.rollback_batch(None, false, &mut Silent).unwrap();
    assert!(installed(&ferro).is_empty());

    // The same command does it all, without downloading anything again.
    ferro.install(&plan, &mut Silent).unwrap();
    assert_eq!(installed(&ferro), FIVE);
    for name in FIVE {
        assert_eq!(world.server.hits(&format!("/{name}-1.0.0.tar.gz")), 1);
    }
}

#[test]
fn a_download_that_is_stopped_is_continued_the_next_time() {
    // Several packages are downloaded ahead, one is by its own operation.
    for names in [&["a", "b", "c"][..], &["b"]] {
        let world = World::new();
        for name in names {
            world.publish(name, "1.0.0", &[]);
        }
        let path = "/b-1.0.0.tar.gz";
        world.server.hold_after(path, 100);
        let mut ferro = world.ferro();
        let plan = ferro.plan_install(&targets(names), InstallOptions::default());
        let plan = plan.unwrap();
        let stop = Stop::default();
        ferro.set_stop(stop.clone());
        let stopped = std::thread::scope(|scope| {
            scope.spawn(|| {
                let received = || {
                    let parts = std::fs::read_dir(world.paths().downloads());
                    let mut parts = parts.into_iter().flatten().flatten();
                    parts.any(|part| part.metadata().is_ok_and(|m| m.len() == 100))
                };
                while !received() {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                stop.ask();
            });
            ferro.install(&plan, &mut Silent)
        });
        let of = names.len();
        assert!(
            matches!(stopped, Err(Error::Stopped { done: 0, of: n }) if n == of),
            "{stopped:?}"
        );
        // Not once more by its operation, which finds nothing ready.
        assert_eq!(world.server.hits(path), 1);
        assert!(installed(&ferro).is_empty());
        drop(ferro);

        world.server.release(path);
        let mut ferro = world.ferro();
        ferro.install(&plan, &mut Silent).unwrap();
        assert_eq!(installed(&ferro), names);
        assert_eq!(world.server.ranges(path), ["bytes=100-"]);
    }
}

#[test]
fn a_version_beside_and_what_it_needs_are_counted_together() {
    let world = World::new();
    world.publish("base", "1.0.0", &[]);
    world.publish("tool", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    drop(ferro);
    world.publish("tool", "2.0.0", &["base"]);
    let mut ferro = world.ferro();
    let plan = ferro.plan_side_by_side("tool@2.0.0").unwrap();
    let stop = Stop::default();
    ferro.set_stop(stop.clone());
    let name = "base";
    let mut progress = StopAt {
        stop,
        name,
        steps: Vec::new(),
    };
    let stopped = ferro.install_side_by_side(&plan, &mut progress);
    assert!(
        matches!(stopped, Err(Error::Stopped { done: 1, of: 2 })),
        "{stopped:?}"
    );
    assert_eq!(installed(&ferro), ["base", "tool"]);
    assert!(ferro.versions("tool").unwrap().1.is_empty());
}

#[test]
fn asked_for_during_the_last_package_nothing_is_stopped() {
    let world = World::new();
    world.publish("a", "1.0.0", &[]);
    let mut ferro = world.ferro();
    let plan = ferro.plan_install(&targets(&["a"]), InstallOptions::default());
    let plan = plan.unwrap();
    let stop = Stop::default();
    ferro.set_stop(stop.clone());
    let mut progress = StopAt {
        stop,
        name: "a",
        steps: Vec::new(),
    };
    assert_eq!(ferro.install(&plan, &mut progress).unwrap().len(), 1);
    // Nor when there is nothing to do.
    let plan = ferro.plan_install(&targets(&["a"]), InstallOptions::default());
    assert_eq!(ferro.install(&plan.unwrap(), &mut Silent).unwrap(), []);
}
