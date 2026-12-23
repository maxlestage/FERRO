//! The local copy of Homebrew's catalog, and how it is refreshed.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ferro_downloader::{Answer, Ask, Downloader};

use crate::api::catalog_url;
use crate::fs::{failed, write_atomically};
use crate::{BrewError, Catalog, Index, Tag, jws};

/// Far more than the catalog, which is 4 MB compressed and 40 MB read.
const LARGEST: u64 = 512 * 1024 * 1024;

/// What a refresh did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refreshed {
    /// It was the current one already.
    Same,
    New,
}

/// Where the catalog of a system is kept.
#[derive(Clone, Debug)]
pub struct Store {
    directory: PathBuf,
    tag: Tag,
}

impl Store {
    pub fn new(directory: &Path, tag: &Tag) -> Store {
        Store {
            directory: directory.to_path_buf(),
            tag: tag.clone(),
        }
    }

    fn file(&self, extension: &str) -> PathBuf {
        self.directory.join(format!("{}.{extension}", self.tag))
    }

    /// The database read by [`Index`].
    pub fn index_file(&self) -> PathBuf {
        self.file("db")
    }

    /// The catalog; `None` when it was never downloaded.
    pub fn open(&self) -> Result<Option<Index>, BrewError> {
        Index::open(&self.index_file(), &self.tag)
    }

    /// How long ago it was compared with the published one.
    pub fn age(&self) -> Option<Duration> {
        let checked = fs::metadata(self.file("etag")).ok()?.modified().ok()?;
        // A date to come (the clock was changed): as if never.
        SystemTime::now().duration_since(checked).ok()
    }

    /// Takes the published catalog, if it is another one. Nothing changes unless it is
    /// signed by Homebrew, for this system, and not older than the one there is.
    pub fn refresh(&self, downloader: &Downloader, api: &str) -> Result<Refreshed, BrewError> {
        let current = self.open()?;
        let record = self.file("etag");
        let known = current
            .is_some()
            .then(|| fs::read_to_string(&record).ok())
            .flatten()
            .filter(|etag| !etag.is_empty());
        let url = catalog_url(api, &self.tag);
        let received = self.file(&format!("{}.download", std::process::id()));
        let ask = Ask {
            etag: known.as_deref(),
            gzip: true,
            ..Ask::default()
        };
        let answer = downloader
            .ask(&url, &ask, &received, &mut |_, _| {})
            .map_err(|e| BrewError::Catalog(e.to_string()))?;
        let (etag, compressed) = match answer {
            Answer::Unchanged => {
                write_atomically(&record, known.unwrap_or_default().as_bytes())?;
                return Ok(Refreshed::Same);
            }
            Answer::File {
                etag, compressed, ..
            } => (etag, compressed),
        };
        let document = read(&received, compressed);
        let _ = fs::remove_file(&received);
        let catalog = Catalog::read(&jws::open(&document?)?, &self.tag)?;
        if let Some(current) = &current
            && catalog.generated_at < current.generated_at()
        {
            return Err(BrewError::Catalog(
                "the one published is older than the one here: it is not taken".to_owned(),
            ));
        }
        Index::write(&self.index_file(), &catalog, &self.tag)?;
        write_atomically(&record, etag.unwrap_or_default().as_bytes())?;
        Ok(Refreshed::New)
    }
}

fn read(path: &Path, compressed: bool) -> Result<Vec<u8>, BrewError> {
    let file = fs::File::open(path).map_err(failed("read", path))?;
    let mut document = Vec::new();
    let read = if compressed {
        flate2::read::MultiGzDecoder::new(file)
            .take(LARGEST)
            .read_to_end(&mut document)
    } else {
        file.take(LARGEST).read_to_end(&mut document)
    };
    read.map_err(failed("read", path))?;
    Ok(document)
}

#[cfg(test)]
mod tests {
    use ferro_downloader::Options;
    use ferro_model::{Arch, Os, Platform};
    use ferro_testkit::{TempDir, TestServer};

    use super::*;

    #[test]
    fn what_homebrew_did_not_sign_changes_nothing() {
        let dir = TempDir::new("brew-store");
        let server = TestServer::start();
        let tag = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
        let store = Store::new(dir.path(), &tag);
        assert!(store.open().unwrap().is_none());
        assert_eq!(store.age(), None);
        let catalog = Catalog {
            generated_at: 5,
            ..Catalog::default()
        };
        Index::write(&store.index_file(), &catalog, &tag).unwrap();

        // Signed, but not a catalog of this system; then not signed at all.
        let signed = include_bytes!("../tests/fixtures/formula_tap_migrations.jws.json");
        for document in [&signed[..], b"{}", b""] {
            server.serve("/internal/packages.x86_64_linux.jws.json", document);
            let downloader = Downloader::new(Options::default()).unwrap();
            let api = server.url("");
            assert!(store.refresh(&downloader, &api).is_err());
            assert_eq!(store.open().unwrap().unwrap().generated_at(), 5);
            assert_eq!(store.age(), None);
        }
        // Nothing left behind.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
