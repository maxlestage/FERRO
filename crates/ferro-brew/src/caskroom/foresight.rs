//! What putting a cask in place, or taking it away, is going to run: the programs of its
//! vendor, and what only an administrator can do. The user accepts it before anything is
//! done, so each command is made by what runs it, not from what the catalog says.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::artifact::{self, Artifact, Phase, Site};
use super::run::Call;
use super::{Context, Old, Order, read_installed, steps, uninstall};

/// The commands, as the user would type them, and what they are.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Foreseen {
    /// In their order.
    pub(super) now: Vec<String>,
    /// Once all the rest is done.
    pub(super) later: Vec<String>,
    /// A package of macOS is among them,
    pub package: bool,
    /// an installer of the vendor,
    pub installer: bool,
    /// other programs of the vendor,
    pub programs: bool,
    /// something for all the users of the machine,
    pub everyone: bool,
    /// links where only an administrator puts them.
    pub links: bool,
    /// Without them there is nothing. The others are left for the user to type when nobody
    /// allows them.
    pub needed: bool,
    /// What those that are given a list of paths are given.
    pub given: Vec<Given>,
}

/// What a command is given: paths that are there now, of which some can go by themselves.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Given {
    /// The command, as it is among [`Foreseen::commands`].
    pub(crate) shown: String,
    /// The command alone, and the package its paths are of.
    pub(super) to: (String, String),
    pub(super) paths: BTreeSet<Vec<u8>>,
}

impl Given {
    /// Whether `other` is the same command, given nothing that this one is not.
    pub(crate) fn covers(&self, other: &Given) -> bool {
        self.to == other.to && other.paths.is_subset(&self.paths)
    }
}

impl Foreseen {
    /// All the commands, in the order they are run.
    pub fn commands(self) -> Vec<String> {
        [self.now, self.later].concat()
    }
}

/// What an installed cask leaves for the one that replaces it.
#[derive(Debug, Default)]
pub(super) struct Leaving {
    /// The places it had.
    pub places: Vec<PathBuf>,
    /// The directories of bundles that are filled again.
    pub kept: Vec<PathBuf>,
}

impl Context<'_> {
    /// A command as the user is shown it: without the `PATH` that every program of a vendor
    /// is given.
    pub(super) fn line(&self, call: &Call) -> String {
        let mut call = call.clone();
        let usual = self.path();
        call.env
            .retain(|(name, value)| name != "PATH" || *value != usual);
        call.typed()
    }
}

/// What installing `order` runs: to take away the version that is there, then to put the new
/// one in place. Nothing is refused here: see [`super::check`].
pub fn foresee(context: &Context<'_>, order: &Order<'_>) -> (Foreseen, Foreseen) {
    let cask = super::replaced(context, order);
    let old = cask.as_ref().and_then(|cask| Old::of(context, cask).ok());
    let places = match &cask {
        Some(cask) => context.places.keeping(&cask.chosen),
        None => context.places.clone(),
    };
    let new = Context {
        places: &places,
        ..*context
    };
    let site = Site {
        token: order.token,
        version: order.version,
        only_path: order.only_path,
    };
    let artifacts = order.artifacts.iter();
    let artifacts: Vec<Artifact<'_>> = artifacts
        .filter_map(|artifact| Artifact::read(&new, site, artifact).ok())
        .filter(|artifact| artifact::is_wanted(context, artifact))
        .collect();
    let (mut before, leaving) = match &old {
        Some(old) => foresee_leaving(context, old, &artifacts),
        None => Default::default(),
    };
    let mut seen = Foreseen::default();
    let staged = new.staged(order.token, order.version);
    for artifact in &artifacts {
        match artifact {
            Artifact::Steps {
                phase: phase @ (Phase::Preflight | Phase::Postflight),
                steps,
            } => steps::foresee(&new, site, *phase, steps, &mut seen),
            artifact => artifact::foresee(
                &new,
                (order.token, &staged),
                artifact,
                order.adopt,
                (&leaving, &mut before),
                &mut seen,
            ),
        }
    }
    (before, seen)
}

/// What removing an installed cask runs.
pub fn foresee_removal(context: &Context<'_>, cask: &super::Cask) -> Foreseen {
    let old = Old::of(context, cask);
    old.map(|old| foresee_leaving(context, &old, &[]).0)
        .unwrap_or_default()
}

/// What taking a version away for `next` runs, none of it for a removal.
fn foresee_leaving(
    context: &Context<'_>,
    old: &Old<'_>,
    next: &[Artifact<'_>],
) -> (Foreseen, Leaving) {
    let context = &super::before(context, old);
    let site = old.site();
    let (artifacts, _) = read_installed(context, old.cask, old.version, site.only_path);
    let staged = context.staged(site.token, site.version);
    let mut seen = Foreseen::default();
    let leaving = Leaving {
        places: super::targets(&artifacts),
        kept: super::kept(&artifacts, next)
            .into_iter()
            .filter(|target| ferro_platform::may_write(target))
            .collect(),
    };
    for artifact in &artifacts {
        if let Artifact::Steps { phase, steps } = artifact {
            match phase {
                Phase::Preflight => steps::foresee_links(context, site, steps, &mut seen),
                Phase::UninstallPreflight => {
                    steps::foresee(context, site, *phase, steps, &mut seen);
                }
                _ => {}
            }
        }
    }
    for artifact in &artifacts {
        match artifact {
            Artifact::Zap(_) if !context.zap => {}
            Artifact::Uninstall(value) | Artifact::Zap(value) => {
                uninstall::foresee(context, &staged, value, &artifacts, &mut seen);
            }
            _ => {}
        }
    }
    for artifact in &artifacts {
        match artifact {
            Artifact::Steps {
                phase: Phase::Postflight,
                steps,
            } => steps::foresee_links(context, site, steps, &mut seen),
            Artifact::Steps {
                phase: phase @ Phase::UninstallPostflight,
                steps,
            } => steps::foresee(context, site, *phase, steps, &mut seen),
            artifact => {
                artifact::foresee_removal(context, site.token, artifact, &leaving.kept, &mut seen)
            }
        }
    }
    (seen, leaving)
}

/// The rest of the line of a command, for what it cannot say.
pub(super) fn with(command: &str, note: &str) -> String {
    format!("{command}   # {note}")
}

/// What `value` says, on one line.
pub(super) fn written(value: &Value) -> String {
    super::plain(&value.to_string())
}

/// Whether only the administrator moves what is at `path`: its directory is closed, or it is
/// a directory that is.
pub(super) fn is_closed(path: &Path) -> bool {
    !crate::fs::writable(path.parent().unwrap_or(path)) || artifact::is_held(path)
}
