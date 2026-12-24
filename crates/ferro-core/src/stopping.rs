//! Stopping on request, between two packages: those that are in place stay, and what was
//! downloaded is kept.

use ferro_brew::BrewError;
use ferro_build::BuildError;
use ferro_downloader::{DownloadError, Stop};
use ferro_installer::InstallError;

use crate::{Error, Ferro};

impl Ferro {
    /// Installations and upgrades look at `stop` during the downloads and before each
    /// package, never while one is being put in place. They then end with
    /// [`Error::Stopped`].
    pub fn set_stop(&mut self, stop: Stop) {
        self.stop = stop;
    }

    /// Whether to go on, with `done` packages of `of` in place. With all of them, there is
    /// nothing left to stop.
    pub(crate) fn go_on(&self, done: usize, of: usize) -> Result<(), Error> {
        match self.stop.asked() && done < of {
            true => Err(Error::Stopped { done, of }),
            false => Ok(()),
        }
    }

    /// What the failure of the package after the `done` first ones comes to. When it was
    /// asked to stop, a failure is most often how that ends: the same Ctrl+C reached the
    /// programs that were at work. It is told all the same.
    pub(crate) fn or_stopped(&self, error: Error, done: usize, of: usize) -> Error {
        // What could not be undone is not to be missed.
        let grave = |error: &Error| match error {
            Error::Install(InstallError::NotPutBack { .. }) => true,
            Error::Homebrew(error) => matches!(
                **error,
                BrewError::NotUndone { .. } | BrewError::OlderGone { .. }
            ),
            _ => false,
        };
        if !self.stop.asked() || grave(&error) {
            return error;
        }
        match &error {
            Error::Stopped { .. }
            | Error::Download(DownloadError::Stopped)
            | Error::Install(InstallError::Download(DownloadError::Stopped)) => {}
            // A build that Ctrl+C ended: the history says so.
            Error::Install(InstallError::Build(BuildError::Failed { code, .. }))
                if code == "signal" => {}
            _ => tracing::warn!("{error}"),
        }
        Error::Stopped { done, of }
    }
}
