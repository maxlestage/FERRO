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
//!
//! An interface that is another program has the same session through two [pipes](Pipe).

mod act;
mod lists;
mod pipe;
mod plan;
mod trouble;

use std::panic::resume_unwind;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use ferro_config::Paths;
use ferro_core::{AGAIN, BrewAccess, Stop};
use ferro_logging::Listening;
pub use ferro_messages as messages;
use ferro_messages::{Ask, Hello, PROTOCOL, Tell, Want};

use crate::act::Worker;
pub use crate::pipe::{Leave, Pipe};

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
    /// The directory of the installation.
    home: String,
    to: Sender<Tell>,
    threads: Vec<JoinHandle<()>>,
    _warnings: Listening,
}

/// What the engine warns of is told, instead of written over the interface.
fn warnings(to: Sender<Tell>) -> Listening {
    ferro_logging::listen(move |target, text| {
        drop(to.send(match target {
            AGAIN => Tell::Again(text),
            _ => Tell::Warning(text),
        }));
    })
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
            home: paths.root.display().to_string(),
            to: to.clone(),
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
            Ask::Hello => self.hello(),
            Ask::Lists => self.read(Read::Lists),
            Ask::Search { number, text } => self.read(Read::Search { number, text }),
            Ask::Retry => self.access.retry(),
            Ask::Plan(want) => self.change(Change::Plan(want)),
            Ask::Go { plan } => self.change(Change::Go(plan)),
            Ask::Follow => self.change(Change::Follow),
            Ask::Stop => self.stop(),
        }
    }

    fn hello(&self) {
        let _ = self.to.send(Tell::Hello(Hello {
            protocol: PROTOCOL,
            version: ferro_core::VERSION.to_owned(),
            home: self.home.clone(),
            languages: ferro_core::user_languages(),
        }));
    }

    fn read(&self, read: Read) {
        // Nobody answers once its thread has panicked: `end` tells it.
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

    /// Ends it, as dropping it does. Panics if one of its threads did: dropped, it would not
    /// be known.
    pub fn end(mut self) {
        self.close();
        let ended: Vec<_> = self.threads.drain(..).map(JoinHandle::join).collect();
        if let Some(panicked) = ended.into_iter().find_map(Result::err) {
            resume_unwind(panicked);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_that_panicked_is_not_passed_over_in_silence() {
        let session = Session {
            read: None,
            change: None,
            stops: Mutex::default(),
            reading: Stop::default(),
            access: BrewAccess::default(),
            home: String::new(),
            to: channel().0,
            threads: vec![
                std::thread::spawn(|| {}),
                std::thread::spawn(|| panic!("of the test")),
            ],
            _warnings: warnings(channel().0),
        };
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| session.end()));
        let why = *ended.unwrap_err().downcast_ref::<&str>().unwrap();
        assert_eq!(why, "of the test");
    }
}
