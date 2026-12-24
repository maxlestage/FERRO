//! A session of FERRO: it answers what an interface asks ([`Ask`]) by what it tells
//! ([`Tell`]), and the interface never waits for it.
//!
//! - The installation is opened for each request, then left: other commands can change it
//!   while the session is there, and what they changed is seen.
//! - One thread reads it, another changes it: the lists and the searches answer while
//!   packages are installed.
//! - Neither the lists nor the searches wait for the network. What is here is told at once,
//!   and again when the catalog of Homebrew, which a third thread downloads, is there.
//! - What was shown is what is done. An agreement is about one plan: it is made again just
//!   before, and when it is not the same, the new one is shown instead.
//! - What another FERRO holds is waited for, until it is asked to stop.
//! - Nothing asks for a password, and no program of a maker is run: what needs one is told,
//!   with the command to type.

mod act;
mod lists;
mod plan;
mod trouble;

use std::panic::resume_unwind;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use ferro_config::Paths;
use ferro_core::{BrewAccess, Stop};
use ferro_logging::Listening;
pub use ferro_messages as messages;
use ferro_messages::{Ask, Tell, Want};

use crate::act::Worker;

/// What the thread that reads is asked.
enum Read {
    Lists,
    Search {
        number: u64,
        text: String,
    },
    /// The catalog of Homebrew was asked for: it is there, or it is known why not.
    Fetched,
    /// Nothing more: the thread that fetches could still answer.
    End,
}

/// What the thread that changes things is asked.
enum Change {
    Plan(Want),
    Go(u64),
    Follow,
}

/// See the crate. Dropped, it stops what is going on at the next moment where nothing is
/// left half done, and waits for that.
#[derive(Debug)]
pub struct Session {
    read: Option<Sender<Read>>,
    change: Option<Sender<(Change, Stop)>>,
    /// Of the changes asked for since the last time they were stopped: one may be going on
    /// while others wait.
    stops: Mutex<Vec<Stop>>,
    /// Of the reading: a catalog may be coming.
    reading: Stop,
    access: BrewAccess,
    threads: Vec<JoinHandle<()>>,
    _warnings: Listening,
}

/// What the engine warns of is told, instead of written over the interface.
fn warnings(to: Sender<Tell>) -> Listening {
    ferro_logging::listen(move |text| drop(to.send(Tell::Warning(text))))
}

impl Session {
    /// A session on the installation of `paths`, which tells `to`.
    pub fn start(paths: &Paths, to: &Sender<Tell>) -> Session {
        let (read, asked) = channel();
        let (change, wanted) = channel();
        let (fetch, needed) = channel();
        let (reading, access) = (Stop::default(), BrewAccess::default());
        let fetcher = lists::Fetcher {
            paths: paths.clone(),
            stop: reading.clone(),
            access: access.clone(),
            to: read.clone(),
        };
        let reader = lists::Reader {
            paths: paths.clone(),
            stop: reading.clone(),
            access: access.clone(),
            to: to.clone(),
            fetch,
            again: lists::Again::default(),
        };
        let worker = Worker::new(paths.clone(), access.clone(), to.clone());
        Session {
            read: Some(read),
            change: Some(change),
            stops: Mutex::default(),
            reading,
            access,
            threads: vec![
                std::thread::spawn(move || reader.run(&asked)),
                std::thread::spawn(move || worker.run(&wanted)),
                std::thread::spawn(move || fetcher.run(&needed)),
            ],
            _warnings: warnings(to.clone()),
        }
    }

    pub fn ask(&self, ask: Ask) {
        match ask {
            Ask::Lists => self.read(Read::Lists),
            Ask::Search { number, text } => self.read(Read::Search { number, text }),
            Ask::Retry => self.access.retry(),
            Ask::Plan(want) => self.change(Change::Plan(want)),
            Ask::Go { plan } => self.change(Change::Go(plan)),
            Ask::Follow => self.change(Change::Follow),
            Ask::Stop => self.stop(),
        }
    }

    fn read(&self, read: Read) {
        // Nobody answers once its thread has panicked: `check` tells it.
        let _ = self.read.as_ref().map(|to| to.send(read));
    }

    /// Each has its own stop, made here: one asked for before the change begins is heard.
    fn change(&self, change: Change) {
        let stop = Stop::default();
        self.stops().push(stop.clone());
        let _ = self.change.as_ref().map(|to| to.send((change, stop)));
    }

    fn stops(&self) -> MutexGuard<'_, Vec<Stop>> {
        self.stops.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Nothing comes of it for those that ended.
    fn stop(&self) {
        self.stops().drain(..).for_each(|stop| stop.ask());
    }

    /// Panics if the session did: it would never answer again.
    pub fn check(&mut self) {
        if let Some(at) = self.threads.iter().position(JoinHandle::is_finished) {
            self.close();
            if let Err(panic) = self.threads.swap_remove(at).join() {
                resume_unwind(panic);
            }
        }
    }

    fn close(&mut self) {
        self.reading.ask();
        self.stop();
        self.read(Read::End);
        (self.read, self.change) = (None, None);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}
