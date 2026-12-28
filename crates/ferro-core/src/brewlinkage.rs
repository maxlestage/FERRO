//! `brew linkage`: the libraries that the programs of the installed packages load.

use std::sync::atomic::{AtomicUsize, Ordering};

use ferro_brew::BrewError;
use ferro_brew::linkage::Linkage;
use ferro_brew::prefix::Installed;

use crate::{Error, Ferro};

impl Ferro {
    /// Of these packages, or of all those installed when none is named.
    pub fn brew_linkage(&self, names: &[String]) -> Result<Vec<(Installed, Linkage)>, Error> {
        let prefix = self.brew_place()?.prefix;
        let one = |name: &String| {
            let found = self.brew_installed(name)?;
            found.ok_or_else(|| BrewError::NotInstalled { name: name.clone() }.into())
        };
        let packages = match names.is_empty() {
            true => prefix.all(),
            false => names.iter().map(one).collect::<Result<Vec<_>, Error>>()?,
        };
        // Every file is read: several packages at once.
        let next = AtomicUsize::new(0);
        let workers = std::thread::available_parallelism().map_or(1, usize::from);
        let mut read: Vec<(usize, Linkage)> = std::thread::scope(|scope| {
            let work = || {
                let mut done = Vec::new();
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(package) = packages.get(at) else {
                        return done;
                    };
                    done.push((at, Linkage::of(&prefix, package)));
                }
            };
            let workers: Vec<_> = (0..workers.min(packages.len()))
                .map(|_| scope.spawn(work))
                .collect();
            let done = workers.into_iter().map(|worker| worker.join());
            done.flat_map(|done| done.unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
                .collect()
        });
        read.sort_by_key(|(at, _)| *at);
        let linkages = read.into_iter().map(|(_, linkage)| linkage);
        Ok(packages.into_iter().zip(linkages).collect())
    }
}
