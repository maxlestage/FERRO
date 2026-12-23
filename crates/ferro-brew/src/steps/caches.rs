//! The caches that packages share in the prefix: compiled settings, icons, types of
//! files. Homebrew makes them again for each package; for thirty that are installed
//! together, once is enough, since each time it is made from the whole directory.

use super::{Action, Base, Context, Location, Runner};

/// The caches to make once the packages that want them are in place.
#[derive(Debug, Default)]
pub struct Caches {
    wanted: Vec<(Action, Vec<String>)>,
    unmade: Vec<(Action, Unmade)>,
}

/// A cache that could not be made.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Unmade {
    /// The packages that want it.
    pub packages: Vec<String>,
    pub problem: String,
}

/// The order they are made in: a program that makes one may read those before.
/// `None`: not a cache, or not one of the whole prefix.
fn rank(action: &Action) -> Option<usize> {
    let shared = |path: &Location, rank| (path.base == Some(Base::HomebrewPrefix)).then_some(rank);
    match action {
        Action::GdkPixbufQueryLoaders {} => Some(0),
        Action::UpdateMimeDatabase { path } => shared(path, 1),
        Action::GioQuerymodules { path } => shared(path, 2),
        Action::CompileGsettingsSchemas { path } => shared(path, 3),
        Action::UpdateDesktopDatabase { path } => shared(path, 4),
        // Its images are read with the loaders of the first.
        Action::GtkUpdateIconCache { path } => shared(path, 5),
        _ => None,
    }
}

pub(super) fn is_shared(action: &Action) -> bool {
    rank(action).is_some()
}

/// Whether a step runs a program that may read a cache: it must find those Homebrew
/// would have made by then.
pub(super) fn may_read(action: &Action) -> bool {
    matches!(action, Action::Run { .. } | Action::InitDataDir { .. })
}

impl Caches {
    pub(super) fn want(&mut self, action: Action, package: &str) {
        let package = package.to_owned();
        match self.wanted.iter_mut().find(|(known, _)| *known == action) {
            Some((_, packages)) if packages.contains(&package) => {}
            Some((_, packages)) => packages.push(package),
            None => self.wanted.push((action, vec![package])),
        }
    }

    /// Whether a cache `package` wants is still to be made.
    pub fn wants(&self, package: &str) -> bool {
        let mut packages = self.wanted.iter().flat_map(|(_, packages)| packages);
        packages.any(|name| name == package)
    }

    /// Makes those that are wanted. `context` is of any package: they are about none.
    /// What fails does not keep the others back: see [`Caches::finish`].
    pub fn make(&mut self, context: &Context<'_>) {
        if self.wanted.is_empty() {
            return;
        }
        let mut wanted = std::mem::take(&mut self.wanted);
        wanted.sort_by_key(|(action, _)| rank(action));
        let mut runner = Runner::new(context);
        for (action, mut packages) in wanted {
            // Made this time, it has the files of those it could not be made for before.
            if let Some(at) = self.unmade.iter().position(|(known, _)| *known == action) {
                let (_, before) = self.unmade.remove(at);
                packages.retain(|package| !before.packages.contains(package));
                packages.splice(0..0, before.packages);
            }
            if let Err(problem) = runner.perform(action.clone()) {
                self.unmade.push((action, Unmade { packages, problem }));
            }
        }
    }

    /// Makes what is left to make; returns what could not be, now or before.
    pub fn finish(mut self, context: &Context<'_>) -> Vec<Unmade> {
        self.make(context);
        self.unmade.into_iter().map(|(_, unmade)| unmade).collect()
    }
}
