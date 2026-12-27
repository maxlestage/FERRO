//! The catalog of Homebrew for several [`Ferro`] of one program: an interface opens one for
//! each thing it is asked.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use ferro_brew::BrewError;
use ferro_brew::store::Store;

use crate::brew::{FRESH, made_on};
use crate::{Error, Ferro};

/// How long a catalog that could not be had is not asked for again.
const PAUSE: Duration = Duration::from_secs(5 * 60);
/// How often it is seen whether another one has finished, and whether to stop.
const LOOK: Duration = Duration::from_millis(20);

/// What those that share it know of the catalog of Homebrew: one of them downloads it at a
/// time, for all, and nobody waits again for a network that was just missing.
#[derive(Clone, Debug, Default)]
pub struct BrewAccess(Arc<Access>);

#[derive(Debug, Default)]
struct Access {
    one: Mutex<()>,
    /// When it could not be had, and why.
    failed: Mutex<Option<(Instant, String)>>,
}

impl BrewAccess {
    fn failed(&self) -> MutexGuard<'_, Option<(Instant, String)>> {
        self.0.failed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Why it could not be had just now.
    pub(crate) fn problem(&self) -> Option<String> {
        let failed = self.failed();
        let (at, why) = failed.as_ref()?;
        (at.elapsed() < PAUSE).then(|| why.clone())
    }

    pub(crate) fn note(&self, why: String) {
        *self.failed() = Some((Instant::now(), why));
    }

    /// It is asked for again, whatever happened just now.
    pub fn retry(&self) {
        *self.failed() = None;
    }
}

impl Ferro {
    /// Shares with others what is known of the catalog of Homebrew.
    pub fn share_brew(&mut self, access: BrewAccess) {
        self.brew_access = access;
    }

    /// From now on Homebrew's catalog is used as it is here: nothing waits for the network.
    pub fn brew_as_it_is(&mut self) {
        self.brew_waits = false;
    }

    /// Whether what needs Homebrew's catalog would download it first: there is none, or an
    /// old one, and nothing says yet that it cannot be had.
    pub fn brew_to_download(&self) -> Result<bool, Error> {
        let store = self.brew_store(&self.brew_tag()?);
        let there = store.open()?.is_some() && self.brew_is_fresh(&store);
        Ok(!there && self.brew_access.problem().is_none())
    }

    /// Why Homebrew's catalog, which is there, is not the one of today: it could not be
    /// refreshed just now. It still serves, and does not know the newest versions.
    pub fn brew_left_old(&self) -> Result<Option<String>, Error> {
        let store = self.brew_store(&self.brew_tag()?);
        if self.brew_is_fresh(&store) {
            return Ok(None);
        }
        let old = store.age().map(|age| {
            let days = age.as_secs() / FRESH.as_secs();
            let s = if days == 1 { "" } else { "s" };
            format!("is {days} day{s} old, and ")
        });
        let old = old.unwrap_or_default();
        let problem = self.brew_access.problem();
        Ok(problem.map(|why| format!("Homebrew's catalog {old}could not be refreshed: {why}")))
    }

    /// Whether it was compared not long ago with the published one, or with that of the only
    /// mirror that may be asked.
    pub(crate) fn brew_is_fresh(&self, store: &Store) -> bool {
        store.age().is_some_and(|age| age < FRESH)
            && (self.config.download.mirror_only || !store.is_mirrored())
    }

    /// The day of the catalog of Homebrew here, when only a mirror was asked for it: there may
    /// be a newer one.
    pub fn brew_mirrored(&self) -> Option<String> {
        let store = self.brew_store(&self.brew_tag().ok()?);
        let index = store.is_mirrored().then(|| store.open().ok()).flatten()?;
        index.as_ref().map(made_on)
    }

    /// Waits for its turn to download the catalog.
    pub(crate) fn brew_turn(&self) -> Result<MutexGuard<'_, ()>, Error> {
        loop {
            match self.brew_access.0.one.try_lock() {
                Ok(turn) => return Ok(turn),
                Err(TryLockError::Poisoned(turn)) => return Ok(turn.into_inner()),
                Err(TryLockError::WouldBlock) => {}
            }
            self.go_on(0, 1)?;
            std::thread::sleep(LOOK);
        }
    }
}

pub(crate) fn unusable(why: impl Into<String>) -> Error {
    BrewError::Catalog(why.into()).into()
}
