//! The catalog of Homebrew for several [`Ferro`] of one program: an interface opens one for
//! each thing it is asked.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use ferro_brew::store::Store;
use ferro_brew::{BrewError, Index};
use ferro_downloader::Options;

use crate::brew::{FRESH, made_on};
use crate::{Error, Ferro};

/// How long a catalog that could not be had is not asked for again.
const PAUSE: Duration = Duration::from_secs(5 * 60);
/// How long a server may say nothing before the catalog that is here serves: all but the newest
/// versions is in it.
const SHORT: Duration = Duration::from_secs(5);
/// The same when there is none, or when a newer one is what is asked for, unless the settings
/// say another time.
const PATIENT: Duration = Duration::from_secs(20);
/// What is long for who waits.
pub(crate) const LONG: Duration = Duration::from_secs(3);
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
    /// Somebody wants it asked for again.
    again: AtomicBool,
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

    /// The same for a command before this one, which waited for it.
    pub(crate) fn missed(&self, store: &Store) -> Option<String> {
        let again = self.0.again.load(Ordering::Relaxed);
        (!again).then(|| store.missed(PAUSE))?
    }

    /// It is asked for again, whatever happened just now.
    pub fn retry(&self) {
        self.0.again.store(true, Ordering::Relaxed);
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
        if store.is_gone()
            && let Some(index) = store.open()?
        {
            return Ok(Some(without_catalog(&index)?));
        }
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

    /// Whether nothing here says what Homebrew has today: it gives no catalog for this
    /// system, an Intel Mac, and gave none before.
    pub fn brew_is_void(&self) -> bool {
        let index = self.brew_known().ok().flatten();
        index.is_some_and(|index| index.is_void().unwrap_or_default())
    }

    /// How patient to be for the catalog, `here`: with one that serves meanwhile.
    pub(crate) fn brew_patience(&self, here: bool) -> Options {
        let (mut patience, usual) = (self.patience(), Options::default());
        if here {
            patience.timeout = patience.timeout.min(SHORT);
            patience.retries = 0;
        } else if patience == usual {
            patience.timeout = PATIENT;
            patience.retries = 2;
        }
        patience
    }

    /// Whether it was compared not long ago with the published one, or with that of the only
    /// mirror that may be asked. That none is published may be for a moment only.
    pub(crate) fn brew_is_fresh(&self, store: &Store) -> bool {
        let fresh = if store.is_gone() || store.is_dated() && !store.is_mirrored() {
            PAUSE
        } else {
            FRESH
        };
        // `HOMEBREW_NO_AUTO_UPDATE`: only `update` asks for another one.
        let still = self.brew_settings().is_set("NO_AUTO_UPDATE");
        store.age().is_some_and(|age| still || age < fresh)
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

/// Why nothing says what Homebrew has now.
pub(crate) const NO_CATALOG: &str =
    "Homebrew publishes no catalog for Intel Macs any more, or did not give it just now";

/// What to say of the catalog here, `index`, when none is published.
pub(crate) fn without_catalog(index: &Index) -> Result<String, BrewError> {
    Ok(match index.is_void()? {
        true => format!("{NO_CATALOG}: nothing says which versions it has now"),
        false => format!("{NO_CATALOG}: the one here is of {}", made_on(index)),
    })
}

pub(crate) fn unusable(why: impl Into<String>) -> Error {
    BrewError::Catalog(why.into()).into()
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;

    #[test]
    fn the_catalog_is_waited_for_as_long_as_it_is_worth() {
        let dir = TempDir::new("patience");
        let paths = ferro_config::Paths::at(dir.path().join("ferro"));
        let mut ferro = Ferro::open(paths).unwrap();
        let of = |ferro: &Ferro, here| {
            let patience = ferro.brew_patience(here);
            (patience.timeout.as_secs(), patience.retries)
        };
        assert_eq!((of(&ferro, true), of(&ferro, false)), ((5, 0), (20, 2)));
        // Who set a time means it, but not for a catalog that is here.
        ferro.set_config("download.timeout_secs", "90").unwrap();
        assert_eq!((of(&ferro, true), of(&ferro, false)), ((5, 0), (90, 3)));
        ferro.set_config("download.timeout_secs", "2").unwrap();
        assert_eq!(of(&ferro, true), (2, 0));
    }
}
