//! `ferro mirror`: a copy of one's own of what packages are installed from, for when the
//! servers of Homebrew, or those of a vendor, no longer answer.
//!
//! It is a directory of plain files, which any disk can hold and any static server give:
//!
//! - `sha256/<ab>/<digest>`: the files of the packages, as they were published;
//! - `attestations/<digest>.json`: the build attestations of those that have some;
//! - `homebrew/internal/packages.<system>.jws.json`: the catalog of Homebrew, as it is signed;
//! - `ferro/`: FERRO and its catalog, under the names they are published with;
//! - `mirror.json`: what was asked for, and what is there. It serves whoever keeps the mirror:
//!   nothing is installed from what it says.
//!
//! Nothing there is trusted for being there: see [`ferro_downloader::Mirror`]. A file is only
//! seen under its name once it is whole and on the disk, and a catalog once the files it gives
//! are: at any moment, what is there can be used. What was not finished is by the next
//! `ferro mirror update`.

mod fill;
mod plan;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ferro_downloader::{Downloader, Mirror};
use ferro_model::Formula;
use ferro_security::{Sha256Hex, printable};
use serde::{Deserialize, Serialize};

pub use fill::{MirrorCheck, MirrorDone};
pub use plan::{MirrorAsk, MirrorPlan};

use crate::{Error, Ferro};

/// Where a mirror has what `homebrew.api` gives.
pub(crate) const HOMEBREW: &str = "homebrew";
/// Where it has what is published with FERRO.
pub(crate) const FERRO: &str = "ferro";

const DOCUMENT: &str = "mirror.json";
const LOCK: &str = "mirror.lock";
/// Where files are until they are whole.
const PARTIAL: &str = "partial";
const FORMAT: u32 = 1;
/// The largest `mirror.json` that is read.
const LARGEST: usize = 64 * 1024 * 1024;
/// The largest other file that is read whole: a catalog, or FERRO.
const MOST: u64 = 512 * 1024 * 1024;

/// A catalog, or FERRO: its name in a mirror, and what it holds.
type Named = (String, Vec<u8>);

/// What a file of a mirror holds: anybody may have put something else there.
fn content(path: &Path) -> std::io::Result<Vec<u8>> {
    ferro_platform::read_ordinary(path, MOST)
}

fn refused(problem: impl Into<String>) -> Error {
    Error::Mirror(problem.into())
}

fn io_error(action: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> Error {
    let path = path.display().to_string();
    move |source| Error::Io {
        action,
        path,
        source,
    }
}

/// `mirror.json`. No path of the machine that made it, no address, no name of anyone.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
struct Document {
    format: u32,
    asked: Asked,
    /// `None`: it was never finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    made: Option<Made>,
}

/// What a mirror is to have.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Asked {
    /// What is installed where it is made, at that time.
    installed: bool,
    /// `official/ripgrep`, `homebrew/cmake`, `homebrew/cask/firefox`.
    packages: Vec<String>,
    /// As Homebrew calls them: `arm64_tahoe`.
    systems: Vec<String>,
}

/// What a mirror has.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Made {
    /// The day (`2026-12-27`).
    on: String,
    /// The FERRO that made it.
    by: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    official: Option<OfficialThere>,
    systems: Vec<MirrorSystem>,
    /// By their SHA-256.
    files: BTreeMap<String, FileThere>,
}

/// The catalog of FERRO in a mirror.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OfficialThere {
    pub version: u64,
    /// The day after which no FERRO takes it.
    pub expires: String,
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct FileThere {
    bytes: u64,
    /// `cmake 4.2.1`
    of: String,
}

/// What a mirror has for a system.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MirrorSystem {
    /// As Homebrew calls it: `x86_64_linux`.
    pub system: String,
    /// The day of the catalog of Homebrew.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub homebrew: Option<String>,
    /// The version of FERRO itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ferro: Option<String>,
    /// Those asked for; what they need is there too.
    pub packages: Vec<MirrorPackage>,
    /// Those asked for that are not there.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<LeftOut>,
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MirrorPackage {
    /// `homebrew/cmake`
    pub name: String,
    pub version: String,
    /// Its files and those of what it needs, by their SHA-256.
    #[serde(skip)]
    files: Vec<String>,
}

/// What a mirror does not have, and why.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LeftOut {
    pub name: String,
    pub why: String,
}

/// Files, and what they weigh.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Counted {
    pub files: usize,
    pub bytes: u64,
    /// Those among them whose size is not known.
    pub unknown: usize,
}

impl Counted {
    fn add(&mut self, bytes: Option<u64>) {
        self.files += 1;
        match bytes {
            Some(bytes) => self.bytes += bytes,
            None => self.unknown += 1,
        }
    }
}

/// What a mirror says it has (`ferro mirror show`).
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct MirrorInfo {
    pub place: String,
    /// The day it was last finished; `None`: it never was.
    pub made_on: Option<String>,
    pub official: Option<OfficialThere>,
    /// What is asked of it, when that is not what is installed where it is made.
    pub asked: Vec<String>,
    pub installed: bool,
    pub systems: Vec<MirrorSystem>,
    pub files: Counted,
}

/// A file to have, known by its SHA-256.
#[derive(Clone, Debug)]
struct Piece {
    digest: Sha256Hex,
    url: String,
    headers: Vec<(String, String)>,
    /// `cmake 4.2.1`
    of: String,
    /// The formula of FERRO it is of, and where that says its attestation is.
    attested: Option<(Formula, Option<String>)>,
    /// It is an application: what Homebrew says of the kind of its file.
    cask: Option<Option<String>>,
}

/// A temporary directory of FERRO, which goes with this.
#[derive(Debug)]
struct Work(PathBuf);

impl Work {
    fn new(path: PathBuf) -> Result<Work, Error> {
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).map_err(io_error("create", &path))?;
        Ok(Work(path))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn read(text: &[u8], place: &str) -> Result<Document, Error> {
    #[derive(Deserialize)]
    struct First {
        format: u32,
    }
    let unread = |e: serde_json::Error| refused(format!("{place}/{DOCUMENT} cannot be read: {e}"));
    let first: First = serde_json::from_slice(text).map_err(unread)?;
    if first.format != FORMAT {
        return Err(refused(format!(
            "{place} is of another FERRO, whose mirrors this one does not know (format {}): \
             `ferro self update` first",
            first.format
        )));
    }
    let mut document: Document = serde_json::from_slice(text).map_err(unread)?;
    document.made.iter_mut().for_each(Made::clean);
    Ok(document)
}

impl Made {
    /// Others may have written it: it is shown.
    fn clean(&mut self) {
        let clean = |text: &mut String| *text = printable(text, 300);
        clean(&mut self.on);
        clean(&mut self.by);
        self.official
            .iter_mut()
            .for_each(|it| clean(&mut it.expires));
        self.files.values_mut().for_each(|file| clean(&mut file.of));
        for system in &mut self.systems {
            clean(&mut system.system);
            system.homebrew.iter_mut().for_each(clean);
            system.ferro.iter_mut().for_each(clean);
            for package in &mut system.packages {
                clean(&mut package.name);
                clean(&mut package.version);
            }
            for left in &mut system.left_out {
                clean(&mut left.name);
                clean(&mut left.why);
            }
        }
    }
}

/// What the mirror in `directory` says; `None`: there is none.
fn document_in(directory: &Path) -> Result<Option<Document>, Error> {
    let file = directory.join(DOCUMENT);
    match ferro_platform::read_ordinary(&file, LARGEST as u64) {
        Ok(text) => read(&text, &directory.display().to_string()).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_error("read", &file)(e)),
    }
}

/// The digests of the files of a mirror, with where they are and their size.
fn files_in(directory: &Path) -> Vec<(Sha256Hex, PathBuf, u64)> {
    ferro_cache::ArtifactCache::new(directory.join("sha256")).entries()
}

/// `directory`, whole, whatever is there.
fn whole(directory: &Path) -> Result<PathBuf, Error> {
    if directory.to_string_lossy().contains("://") {
        return Err(refused(
            "a mirror is written and checked in its directory, not at its address",
        ));
    }
    std::path::absolute(directory).map_err(io_error("find", directory))
}

impl Ferro {
    /// What a mirror says it has: a directory, or an address.
    pub fn mirror_show(&self, place: &str) -> Result<MirrorInfo, Error> {
        let (place, document) = if place.contains("://") {
            let place = place.trim_end_matches('/');
            let there: Downloader = self.downloader()?.with_mirror(Mirror::new(place, false));
            let file = self
                .paths
                .tmp()
                .join(format!("mirror-{}.json", std::process::id()));
            ferro_security::check_url(place).map_err(ferro_downloader::DownloadError::from)?;
            let found = there.from_mirror(DOCUMENT, LARGEST, &file)?;
            let text = found.map(|_| std::fs::read(&file));
            let _ = std::fs::remove_file(&file);
            let text = text.transpose().map_err(io_error("read", &file))?;
            let document = text.map(|text| read(&text, place)).transpose()?;
            (place.to_owned(), document)
        } else {
            let directory = whole(Path::new(place))?;
            let document = document_in(&directory)?;
            (directory.display().to_string(), document)
        };
        let document =
            document.ok_or_else(|| refused(format!("there is none in {place} (no {DOCUMENT})")))?;
        let made = document.made.unwrap_or_default();
        let mut files = Counted::default();
        made.files.values().for_each(|f| files.add(Some(f.bytes)));
        Ok(MirrorInfo {
            place,
            made_on: Some(made.on).filter(|on| !on.is_empty()),
            official: made.official,
            asked: document
                .asked
                .packages
                .iter()
                .map(|name| printable(name, 300))
                .collect(),
            installed: document.asked.installed,
            systems: made.systems,
            files,
        })
    }
}

#[cfg(test)]
mod tests;
