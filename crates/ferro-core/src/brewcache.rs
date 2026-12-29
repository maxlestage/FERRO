//! What Homebrew downloaded before FERRO worked in its place.

use std::path::PathBuf;

use ferro_brew::downloads::{self, Kept, Known, MAX_AGE, Rules};
use ferro_model::Os;

use crate::brew::home;
use crate::brewcask::wanted_languages;
use crate::{Error, Ferro};

impl Ferro {
    /// Removes the downloads of Homebrew that serve nothing any more, and says which; or which
    /// ones it would, with `dry_run`. `scrub`: those of what is not installed too. `prune`: all
    /// that is older, in days, and nothing else. `only`: those of these alone.
    pub fn brew_clear_downloads(
        &mut self,
        scrub: bool,
        prune: Option<u64>,
        only: Option<&[String]>,
        dry_run: bool,
    ) -> Result<Vec<Kept>, Error> {
        if dry_run {
            self.hold_to_look()?;
        } else {
            self.lock_to_clean()?;
        }
        let Some(cache) = self.brew_cache().filter(|cache| cache.is_dir()) else {
            return Ok(Vec::new());
        };
        let place = self.brew_place()?;
        let logs = match (self.brew_settings().get("LOGS"), cfg!(target_os = "macos")) {
            (Some(logs), _) => PathBuf::from(logs),
            (None, true) => home().join("Library/Logs/Homebrew"),
            (None, false) => cache.join("Logs"),
        };
        let days = self.brew_settings().get("CLEANUP_MAX_AGE_DAYS");
        let rules = Rules {
            scrub,
            prune,
            max_age: days.and_then(|days| days.parse().ok()).unwrap_or(MAX_AGE),
            only,
        };
        // Without a catalog, they go by their age alone.
        let index = self.brew_known().ok().flatten();
        let casks = self.cask_list()?;
        let languages = wanted_languages(self.brew_settings(), self.platform.os == Os::Linux, None);
        let mut known = |name: &str, is_cask: bool| {
            let index = index.as_ref()?;
            if is_cask {
                let cask = index.cask(name).ok()??.localised(&languages).ok()?;
                let here = casks.iter().find(|here| here.token == name);
                return Some(Known {
                    installed: here
                        .and_then(|here| here.version.clone())
                        .into_iter()
                        .collect(),
                    latest: Some(cask.version),
                });
            }
            let kegs = place.prefix.kegs(name).into_iter();
            Some(Known {
                installed: kegs.map(|keg| keg.version).collect(),
                latest: Some(index.get(name).ok()??.version),
            })
        };
        let found = downloads::stale(&cache, &logs, &rules, &mut known);
        if dry_run || found.is_empty() {
            return Ok(found);
        }
        // Homebrew may be downloading.
        let _alone = self.brew_settle(&place)?;
        let mut removed = Vec::new();
        for one in found {
            match downloads::remove(&one) {
                Ok(()) => removed.push(one),
                Err(error) => tracing::warn!("{} stays: {error}", one.path.display()),
            }
        }
        Ok(removed)
    }
}
