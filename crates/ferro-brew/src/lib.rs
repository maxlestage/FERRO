//! The packages of Homebrew, without Homebrew: its catalog, signed, read and kept
//! ([`api`], [`jws`], [`index`]), and what it takes to make its precompiled packages
//! ("bottles") work.

pub mod api;
pub mod brewfile;
pub mod cask;
pub mod caskroom;
pub mod defaults;
pub mod discover;
pub mod downloads;
pub mod elsewhere;
pub mod fs;
mod glob;
pub mod halfway;
pub mod index;
pub mod jws;
pub mod lastintel;
pub mod leaving;
pub mod left;
pub mod link;
pub mod linkage;
pub mod look;
pub mod plan;
pub mod pour;
pub mod prefix;
pub mod published;
pub mod receipt;
pub mod relocate;
pub mod retire;
pub mod runtime;
pub mod service;
pub mod settings;
pub mod shellenv;
pub mod steps;
pub mod store;
pub mod survey;
pub mod tag;
pub mod tapfiles;
pub mod tapversion;
pub mod unfinished;
pub mod version;
pub mod written;
pub mod xcode;

pub use api::{Bottle, BrewFormula, Catalog, Retired};
pub use brewfile::{Brewfile, BrewfileError};
pub use cask::{CaskEntry, CaskSystem, Consent};
pub use discover::Homebrew;
pub use index::{CaskLookup, Hit, Index, Lookup};
pub use prefix::{Installed, Keg, Prefix, valid_name, valid_version};
pub use receipt::{Need, Origin, Receipt};
pub use survey::{Fate, Survey};
pub use tag::Tag;

#[derive(Debug, thiserror::Error)]
pub enum BrewError {
    #[error("the catalog of Homebrew is refused: {0}")]
    Signature(String),
    #[error("the catalog of Homebrew cannot be used: {0}")]
    Catalog(String),
    #[error("the local copy of Homebrew's catalog: {0}")]
    Index(String),
    #[error(
        "Homebrew's catalog does not have `{name}`{}", needed_by.as_ref().map(|n| format!(", which {n} needs")).unwrap_or_default()
    )]
    Missing {
        name: String,
        needed_by: Option<String>,
    },
    #[error("cannot {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{name}: {problem}")]
    Relocation { name: String, problem: String },
    #[error(
        "{name} works only where it was built for ({built}: `ferro brew setup` prepares it), or in a path of at most {limit} characters: {prefix} is longer"
    )]
    PrefixTooLong {
        name: String,
        prefix: String,
        built: String,
        limit: usize,
    },
    #[error("the package of {name} is refused: {problem}")]
    Bottle { name: String, problem: String },
    #[error("{name} cannot be installed: {reason}")]
    Unavailable { name: String, reason: String },
    /// It is installed, and what comes after an installation cannot be done again.
    #[error("the installation of {name} cannot be finished: {reason}")]
    Unfinished { name: String, reason: String },
    #[error(
        "{of} cannot be installed, because of {name}, which {}: {reason}",
        if of.contains(", ") { "they need" } else { "it needs" }
    )]
    Dependency {
        name: String,
        of: String,
        reason: String,
    },
    #[error("{name} is an application for macOS (a \"cask\" of Homebrew), not a package")]
    Cask { name: String },
    #[error("{name} is not installed")]
    NotInstalled { name: String },
    /// Installed from elsewhere, or no longer published.
    #[error(
        "{name} {version} is installed, but Homebrew's catalog does not have it: it stays as it is"
    )]
    Gone { name: String, version: String },
    #[error("{name} {version} is the version in use")]
    InUse { name: String, version: String },
    #[error(
        "{name} cannot be linked: {path} is in the way{}", owner.as_ref().map(|o| format!(" (it belongs to {o})")).unwrap_or_default()
    )]
    Occupied {
        name: String,
        path: String,
        owner: Option<String>,
    },
    #[error("{error}. What was done could not be undone entirely: {}", problems.join("; "))]
    NotUndone {
        error: String,
        problems: Vec<String>,
    },
    /// An application whose older version was removed for good before the new one failed.
    #[error("{error}. The files of the older version are gone already: install {name} again")]
    OlderGone { name: String, error: String },
    #[error("the packages of Homebrew cannot run on this system: {0}")]
    Runtime(String),
    #[error("{0}")]
    Service(String),
    #[error("{reason}; FERRO never does it by itself. The commands to type:\n  {}", commands.join("\n  "))]
    NeedsRoot {
        reason: String,
        commands: Vec<String>,
    },
    /// What installs an application runs programs that the user has to accept, and nobody
    /// was there to be asked.
    #[error("{reason}. FERRO asks first, and nobody can be asked here (`--yes` accepts). What would be run:\n  {}", commands.join("\n  "))]
    NeedsConsent {
        reason: String,
        commands: Vec<String>,
    },
    /// Homebrew holds the lock of something FERRO wants to change.
    #[error("Homebrew is working on {0}: try again when it has finished")]
    Busy(String),
    /// What was asked cannot be done to this Homebrew; the text says why.
    #[error("{0}")]
    Refused(String),
    #[error("another FERRO is changing the packages of Homebrew: try again when it is done")]
    Working,
}
