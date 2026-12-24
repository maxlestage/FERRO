//! The versions a directory asks for.
//!
//! A `ferro.toml` names packages and the version of each that the directory, and
//! those under it, use:
//!
//! ```toml
//! [tools]
//! go = "1.26"
//! ripgrep = "latest"
//! ```
//!
//! `ferro use go@1.26` writes it. The versions themselves are installed like any
//! other: the active one, whose commands are in `bin/`, and versions kept beside it.
//! Where a directory asks for a version that is not the active one, its commands are
//! linked into a directory of their own (`tools/<key>/`), which the shell hook
//! (`ferro activate`) puts on the `PATH` ahead of `bin/`: nothing runs between the
//! shell and the command.
//!
//! Everything here reads files and links only: no database, no registry. It runs at
//! every prompt.

mod env;
mod file;
mod hook;
mod known;
mod withdrawn;

pub use env::{Env, Installed, InstalledVersion, Resolved, path_with};
pub use file::{PROJECT_FILE, Tool, Want, nearest_with, set, tools, unset};
pub use hook::{Hook, hook};
pub use known::{known, remember};
pub use withdrawn::{WithdrawnVersion, note_withdrawn};

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("cannot {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{file} is not valid TOML: {problem}")]
    Syntax { file: String, problem: String },
    #[error("{file}: `[tools]` must be a table of versions, like `go = \"1.26\"`")]
    NotATable { file: String },
    #[error(
        "{file}: the version of `{name}` must be in quotes, like `{name} = \"1.26\"` or `{name} = \"latest\"`"
    )]
    NotAString { file: String, name: String },
    #[error("{file}: `{name}`: {problem}")]
    Tool {
        file: String,
        name: String,
        problem: ferro_model::NameError,
    },
    #[error(
        "{file} could not be changed safely: write its `[tools]` as a section of its own, one `name = \"version\"` per line"
    )]
    CannotEdit { file: String },
}
