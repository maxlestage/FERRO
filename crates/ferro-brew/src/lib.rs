//! The packages of Homebrew, without Homebrew: its catalog, signed, read and kept
//! ([`api`], [`jws`], [`index`]), and what it takes to make its precompiled packages
//! ("bottles") work.

pub mod api;
pub mod fs;
pub mod index;
pub mod jws;
pub mod prefix;
pub mod receipt;
pub mod relocate;
pub mod tag;
pub mod version;

pub use api::{Bottle, BrewFormula, Catalog, Retired};
pub use index::{Hit, Index, Lookup};
pub use prefix::{Installed, Keg, Prefix, valid_name, valid_version};
pub use receipt::{Origin, Receipt};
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
        "{}`{name}`, which Homebrew's catalog does not have", needed_by.as_ref().map(|n| format!("{n} needs ")).unwrap_or_default()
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
        "{name} works only where it was built for ({built}), or in a path of at most {limit} characters: {prefix} is longer"
    )]
    PrefixTooLong {
        name: String,
        prefix: String,
        built: String,
        limit: usize,
    },
}
