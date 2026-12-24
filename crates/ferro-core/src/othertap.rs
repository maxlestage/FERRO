//! What is installed here and is not of Homebrew's own catalog: a package or an application
//! of another tap, one that was a file, one compiled from its development version. The
//! catalog can have another one under the same name, which says nothing of this one.

use ferro_brew::plan::{self, Mode};
use ferro_brew::{BrewError, Index};

use crate::brewcask::CaskPlan;
use crate::{Error, Ferro};

impl Ferro {
    /// Says of an application that is asked for, and is not of Homebrew's catalog, that it
    /// stays as it is: another one of this name does not take its place.
    pub(crate) fn cask_stays(
        &self,
        index: &Index,
        name: &str,
        mode: Mode,
    ) -> Result<Option<CaskPlan>, Error> {
        let here = self.cask_installed(name)?;
        let Some(here) = here.filter(|here| !here.is_published()) else {
            return Ok(None);
        };
        let token = here.token.clone();
        let mut why = here.why_other();
        if index.cask(&token)?.is_some() {
            why = format!("{why}. {}", plan::namesake(&token));
        }
        if mode == Mode::Reinstall {
            let (name, reason) = (token, why);
            return Err(BrewError::Unavailable { name, reason }.into());
        }
        Ok(Some(CaskPlan {
            warnings: vec![format!("{token} stays as it is: {why}")],
            over: match mode {
                Mode::Upgrade => vec![token.clone()],
                _ => Vec::new(),
            },
            already: vec![(token, here.version.unwrap_or_default())],
            ..CaskPlan::default()
        }))
    }
}
