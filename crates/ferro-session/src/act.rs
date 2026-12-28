//! The changes, once they were agreed to.

use std::collections::BTreeSet;
use std::io;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use ferro_config::Paths;
use ferro_core::homebrew::caskroom::{Answer, Call, Runner, System};
use ferro_core::{BrewAccess, Error, Ferro, Progress, ServiceAction, Stop};
use ferro_messages::{End, How, Id, Kind, Reason, Source, Step, Tell, Trouble, Want};

use crate::Change;
use crate::plan::{self, Act, Part, Planned, Refusal, is_done, options};
use crate::trouble;

/// How often it is seen whether the other FERRO has finished, and whether to stop.
const AGAIN: Duration = Duration::from_secs(1);
const LOOK: Duration = Duration::from_millis(50);

/// The thread that changes things.
pub(crate) struct Worker {
    paths: Paths,
    access: BrewAccess,
    to: Sender<Tell>,
    /// The last plan that was shown, and its number.
    shown: Option<(u64, Planned)>,
    number: u64,
}

/// The programs that applications need, but for those that only the administrator can run.
/// No plan that has one is agreed to here: nobody would answer `sudo`.
#[derive(Debug)]
struct Unprivileged;

impl Runner for Unprivileged {
    fn run(&self, call: &Call) -> io::Result<Answer> {
        match call.root {
            true => Err(io::ErrorKind::PermissionDenied.into()),
            false => System.run(call),
        }
    }
}

/// What a part comes to.
enum Went {
    /// With what there is to say.
    Well(Vec<String>, Vec<Trouble>),
    /// Asked to.
    Stopped,
    Wrong(Error),
    /// What is left is not what was agreed to any more.
    Changed(Box<Planned>),
    /// There is no plan any more.
    Refused(Refusal),
}

impl Worker {
    pub(crate) fn new(paths: Paths, access: BrewAccess, to: Sender<Tell>) -> Worker {
        Worker {
            paths,
            access,
            to,
            shown: None,
            number: 0,
        }
    }

    pub(crate) fn run(mut self, asked: &Receiver<(Change, Stop)>) {
        while let Ok((change, stop)) = asked.recv() {
            // Many can wait: none of them is worked out for nothing.
            if stop.asked() {
                self.pass_over(&change);
                continue;
            }
            match change {
                Change::Plan(want) => match self.plan(&want, &stop) {
                    Ok(planned) if !stop.asked() => self.show(planned, false),
                    Ok(_) => self.refuse(Error::Stopped { done: 0, of: 0 }.into(), &stop),
                    Err(refusal) => self.refuse(refusal, &stop),
                },
                Change::Go(number) => match self.shown.take() {
                    Some((of, planned)) if of == number => self.go(&planned, &stop),
                    // Another one was shown since.
                    _ => self.tell(Tell::Trouble(trouble::failed(
                        None,
                        "this plan is not the last one that was shown",
                    ))),
                },
                Change::Follow => match self.follow(&stop) {
                    Ok(()) => self.tell(Tell::Followed),
                    Err(error) => self.refuse(Refusal::Error(error), &stop),
                },
            }
        }
    }

    /// Answers what was asked, and stopped before it began.
    fn pass_over(&mut self, change: &Change) {
        let agreed = match change {
            Change::Go(number) => self.shown.take().filter(|(of, _)| of == number),
            Change::Plan(_) | Change::Follow => None,
        };
        let left = agreed.map(|(_, planned)| planned.changes().cloned().collect());
        self.tell(Tell::End(End {
            left: left.unwrap_or_default(),
            stopped: true,
            ..End::default()
        }));
    }

    fn tell(&self, tell: Tell) {
        // Nobody listens any more: what was begun goes on.
        let _ = self.to.send(tell);
    }

    fn open(&self, stop: &Stop) -> Result<Ferro, Error> {
        let mut ferro = Ferro::open(self.paths.clone())?;
        ferro.set_stop(stop.clone());
        ferro.share_brew(self.access.clone());
        ferro.set_runner(Arc::new(Unprivileged));
        Ok(ferro)
    }

    fn plan(&self, want: &Want, stop: &Stop) -> Result<Planned, Refusal> {
        let mut ferro = self.open(stop)?;
        // What an interruption left would not look as it is. Whoever is at work there, or
        // what is in the way, is told when it is done.
        let _ = ferro.brew_put_right();
        plan::plan(&ferro, want)
    }

    fn show(&mut self, planned: Planned, changed: bool) {
        self.number += 1;
        let (number, card) = (self.number, planned.card(changed));
        self.shown = Some((number, planned));
        self.tell(Tell::Plan { number, card });
    }

    fn refuse(&self, refusal: Refusal, stop: &Stop) {
        self.tell(match refusal {
            // It ended because of that, whatever it says.
            _ if stop.asked() => Tell::End(End {
                stopped: true,
                ..End::default()
            }),
            Refusal::Homebrew(prefix) => Tell::Homebrew { prefix },
            Refusal::Trouble(trouble) => Tell::Trouble(trouble),
            Refusal::Error(error) => Tell::Trouble(trouble::failed(None, trouble::text(&error))),
        });
    }

    fn follow(&self, stop: &Stop) -> Result<(), Error> {
        let mut waiting = Waiting::default();
        loop {
            let mut ferro = self.open(stop)?;
            if stop.asked() {
                return Err(Error::Stopped { done: 0, of: 0 });
            }
            match ferro.brew_adopt() {
                Err(error) if trouble::is_busy(&error) && waiting.go_on(self, stop) => {}
                followed => return followed.map(drop),
            }
        }
    }

    /// Does what was agreed to, and nothing else.
    fn go(&mut self, planned: &Planned, stop: &Stop) {
        let mut end = End::default();
        let mut telling = Telling::new(self.to.clone(), planned);
        // How many parts are done whole.
        let mut whole = 0;
        for part in &planned.parts {
            match self.part(planned, part, stop, &mut telling) {
                Went::Well(notes, troubles) => {
                    end.notes.extend(notes);
                    end.troubles.extend(troubles);
                    whole += 1;
                    continue;
                }
                Went::Stopped => end.stopped = true,
                Went::Wrong(error) => end.troubles.push(self.wrong(&error, planned, part)),
                Went::Changed(planned) if !telling.began => return self.show(*planned, true),
                Went::Refused(refusal) if !telling.began => return self.refuse(refusal, stop),
                Went::Changed(_) | Went::Refused(_) => end.troubles.push(trouble::failed(
                    None,
                    "the rest changed meanwhile, and was left as it was",
                )),
            }
            break;
        }
        end.notes.extend(telling.unexpected());
        // What is there says it: a failure can come after some of them.
        let opened = self.open(&Stop::default());
        for (at, part) in planned.parts.iter().enumerate() {
            for change in &part.changes {
                let done = match change.how {
                    How::Keep | How::Start | How::Stop => at < whole,
                    _ => match &opened {
                        Ok(ferro) => is_done(ferro, change).unwrap_or(false),
                        Err(_) => at < whole,
                    },
                };
                let list = if done { &mut end.done } else { &mut end.left };
                list.push(change.clone());
            }
        }
        self.tell(Tell::End(end));
    }

    fn wrong(&self, error: &Error, planned: &Planned, part: &Part) -> Trouble {
        match &part.act {
            Act::Service { id, .. } => trouble::of_service(error, &id.name),
            _ if planned.parts.len() > 1 => trouble::of(error, None, "ferro upgrade"),
            _ => trouble::of(error, None, &planned.card(false).command),
        }
    }

    /// Does one part, once nobody else is changing this installation.
    fn part(&self, planned: &Planned, shown: &Part, stop: &Stop, telling: &mut Telling) -> Went {
        let mut waiting = Waiting::default();
        loop {
            // The installation as it is now, that others may just have changed.
            let mut ferro = match self.open(stop) {
                Ok(ferro) => ferro,
                Err(error) => return Went::Wrong(error),
            };
            let _ = ferro.brew_put_right();
            let now = plan::plan(&ferro, &planned.want);
            // Whatever there is to do now, it is not done.
            if stop.asked() {
                return Went::Stopped;
            }
            let now = match now {
                Ok(now) => now,
                Err(refusal) => return Went::Refused(refusal),
            };
            let part = if telling.began {
                // What is left can only be less than what was agreed to.
                match now.parts.iter().find(|part| shown.covers(part)) {
                    Some(part) => part,
                    // Someone else did it.
                    None if now.changes().next().is_none() => {
                        return Went::Well(Vec::new(), Vec::new());
                    }
                    None => return Went::Changed(Box::new(now)),
                }
            } else if now == *planned {
                shown
            } else {
                return Went::Changed(Box::new(now));
            };
            // `ferro rollback --all` undoes one agreement at once.
            ferro.start_batch();
            match act(&mut ferro, &part.act, telling) {
                Ok((notes, troubles)) => return Went::Well(notes, troubles),
                Err(Error::Stopped { .. }) => return Went::Stopped,
                Err(error) if trouble::is_busy(&error) => {
                    // What it was reading is read again.
                    drop(ferro);
                    // It said that it began, and it did not.
                    waiting.told &= !std::mem::take(&mut telling.stepped);
                    if !waiting.go_on(self, stop) {
                        return Went::Stopped;
                    }
                }
                Err(error) => return Went::Wrong(error),
            }
        }
    }
}

/// Waiting for whoever changes the installation.
#[derive(Default)]
struct Waiting {
    told: bool,
}

impl Waiting {
    /// Waits before the next time; `false` when it was asked to stop.
    fn go_on(&mut self, worker: &Worker, stop: &Stop) -> bool {
        if !self.told {
            worker.tell(Tell::Waiting);
            self.told = true;
        }
        let mut left = AGAIN;
        while !stop.asked() && !left.is_zero() {
            std::thread::sleep(LOOK);
            left = left.saturating_sub(LOOK);
        }
        !stop.asked()
    }
}

/// Does it; returns what there is to say, and what is left to do by hand.
fn act(
    ferro: &mut Ferro,
    act: &Act,
    telling: &mut Telling,
) -> Result<(Vec<String>, Vec<Trouble>), Error> {
    let mut notes = Vec::new();
    let mut troubles = Vec::new();
    let mut applications = |done: Vec<ferro_core::CaskDone>, notes: &mut Vec<String>| {
        for cask in done {
            notes.extend(cask.notes.iter().map(|n| format!("{}: {n}", cask.name)));
            notes.extend(cask.caveats.map(|text| caveats(&cask.name, &text)));
            if !cask.remaining.is_empty() {
                troubles.push(Trouble {
                    reason: Reason::Administrator,
                    text: format!("{} is not finished", cask.name),
                    name: Some(cask.name),
                    commands: cask.remaining,
                });
            }
        }
    };
    match act {
        Act::Own(plan) => drop(ferro.install(plan, telling)?),
        Act::Packages(plan) => {
            let done = ferro.brew_install(plan, false, telling)?;
            for package in &done {
                let of = package.notes.iter();
                notes.extend(of.map(|note| format!("{}: {note}", package.name)));
                let text = package.caveats.as_ref().filter(|_| package.on_request);
                notes.extend(text.map(|text| caveats(&package.name, text)));
            }
            if ferro.brew_hidden(&done)? {
                notes.push(
                    "to run them by their name, put `eval \"$(ferro brew shellenv)\"` in the file \
                     of your shell (fish: `ferro brew shellenv fish | source`)"
                        .to_owned(),
                );
            }
        }
        Act::Applications(plan) => {
            let done = ferro.cask_install(plan, &options(), telling)?;
            applications(done, &mut notes);
        }
        Act::Remove(id) => {
            ferro.alone()?;
            telling.step_of(&id.name, Step::Remove);
            let names = std::slice::from_ref(&id.name);
            match (id.source, id.kind) {
                (Source::Ferro, _) => drop(ferro.uninstall(&id.name, false)?),
                (_, Kind::Package) => drop(ferro.brew_uninstall(names, false)?),
                _ => {
                    let done = ferro.cask_uninstall(names, false, false, &options())?;
                    applications(done, &mut notes);
                }
            }
        }
        Act::Service { id, start } => notes.extend(service(ferro, id, *start)?),
    }
    Ok((notes, troubles))
}

fn caveats(name: &str, text: &str) -> String {
    format!("{name}: {}", text.trim())
}

fn service(ferro: &mut Ferro, id: &Id, start: bool) -> Result<Vec<String>, Error> {
    let name = &id.name;
    let messages = match (id.source, start) {
        (Source::Ferro, true) => ferro
            .service_start(name)
            .map(|service| Some(vec![format!("{name}: {}", service.state)])),
        (Source::Ferro, false) => ferro.service_stop(name).map(|_| None),
        (_, true) => ferro.brew_service(name, ServiceAction::Start),
        (_, false) => ferro.brew_service(name, ServiceAction::Stop),
    };
    Ok(messages?.unwrap_or_default())
}

/// Tells how it goes.
struct Telling {
    to: Sender<Tell>,
    expected: BTreeSet<String>,
    /// Installed without having been shown.
    others: BTreeSet<String>,
    /// Something of what was agreed to may be in place.
    began: bool,
    /// A step was told, since the last wait.
    stepped: bool,
}

impl Telling {
    fn new(to: Sender<Tell>, planned: &Planned) -> Telling {
        Telling {
            to,
            expected: planned.changes().map(|c| c.id.name.clone()).collect(),
            others: BTreeSet::new(),
            began: false,
            stepped: false,
        }
    }

    fn tell(&self, tell: Tell) {
        let _ = self.to.send(tell);
    }

    fn step_of(&mut self, package: &str, step: Step) {
        self.stepped = true;
        let package = package.to_owned();
        self.tell(Tell::Step { package, step });
    }

    /// Only the archive of an application, once it is there, tells what opens it.
    fn unexpected(&self) -> Option<String> {
        if self.others.is_empty() {
            return None;
        }
        let names: Vec<&str> = self.others.iter().map(String::as_str).collect();
        Some(format!(
            "{} was needed to open what was downloaded, and is installed too",
            names.join(", ")
        ))
    }
}

impl Progress for Telling {
    fn step(&mut self, package: &str, step: ferro_core::Step) {
        let step = match step {
            ferro_core::Step::Download => Step::Download,
            ferro_core::Step::Verify => Step::Verify,
            ferro_core::Step::Cached => Step::Ready,
            ferro_core::Step::Install => {
                self.began = true;
                if !self.expected.contains(package) {
                    self.others.insert(package.to_owned());
                }
                Step::Install
            }
            // No plan that builds is agreed to here.
            ferro_core::Step::Extract | ferro_core::Step::Build => return,
        };
        self.step_of(package, step);
    }

    fn downloading(&mut self, package: &str, received: u64, total: Option<u64>) {
        let package = package.to_owned();
        self.tell(Tell::Bytes {
            package,
            received,
            total,
        });
    }

    fn prefetching(&mut self, count: usize, _: usize) {
        self.tell(Tell::Together(count));
    }

    fn prefetched(&mut self, package: &str, verified: bool) {
        // Otherwise it is downloaded again, and what is wrong is told then.
        if verified {
            self.step_of(package, Step::Ready);
        }
    }

    fn receiving(&mut self, package: &str, received: u64, total: Option<u64>) {
        self.downloading(package, received, total);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_run_as_the_administrator() {
        let call = Call::new("/bin/sh").args(["-c", "echo done"]);
        assert_eq!(Unprivileged.run(&call).unwrap().stdout, "done\n");
        let refused = Unprivileged.run(&call.root(true)).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn what_is_stopped_before_it_begins_is_answered_without_opening_anything() {
        let dir = ferro_testkit::TempDir::new("session-stopped");
        let paths = Paths::at(dir.path().join("ferro"));
        let (to, told) = std::sync::mpsc::channel();
        let mut worker = Worker::new(paths.clone(), BrewAccess::default(), to);
        let start = Want::Start(Id {
            name: "app".to_owned(),
            source: Source::Ferro,
            kind: Kind::Package,
        });
        let planned = worker.plan(&start, &Stop::default()).unwrap();
        let agreed: Vec<_> = planned.changes().cloned().collect();
        worker.show(planned, false);
        let stop = Stop::default();
        stop.ask();
        let (ask, asked) = std::sync::mpsc::channel();
        for change in [
            Change::Plan(start),
            Change::Go(1),
            Change::Go(1),
            Change::Follow,
        ] {
            ask.send((change, stop.clone())).unwrap();
        }
        drop(ask);
        std::fs::remove_dir_all(&paths.root).unwrap();
        worker.run(&asked);
        // Opened, it would be there again.
        assert!(!paths.root.exists());
        let end = |left| {
            Tell::End(End {
                left,
                stopped: true,
                ..End::default()
            })
        };
        let told: Vec<Tell> = told.iter().skip(1).collect();
        assert_eq!(told, [end(vec![]), end(agreed), end(vec![]), end(vec![])]);
    }
}
