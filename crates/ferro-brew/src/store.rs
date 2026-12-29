//! The local copy of Homebrew's catalog, and how it is refreshed.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ferro_downloader::{Answer, Ask, DownloadError, Downloader};

use crate::api::catalog_url;
use crate::fs::{alone, failed, write_atomically};
use crate::{BrewError, Catalog, Index, Tag, jws, lastintel};

/// Far more than the catalog, which is 4 MB compressed and 40 MB read.
const LARGEST: u64 = 512 * 1024 * 1024;
/// Recorded instead of an `ETag`, which is quoted, when only a mirror was asked.
const MIRROR: &str = "mirror";
/// Recorded before the `ETag` of the one here, when none was published the last time.
const GONE: &str = "gone ";

/// What a refresh did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refreshed {
    /// The same, and the one of the mirror is not newer than the one here, which stays.
    NotNewer,
    /// The published one could not be had, or was not to be asked for: this is the one of the
    /// mirror.
    Mirrored,
    /// It was the current one already.
    Same,
    New,
    /// An older one was served, as happens for a while after a publication: the one here
    /// stays.
    Older,
    /// None is published for this system, an Intel Mac: for good, or while a server is
    /// mistaken. The one here stays, or an empty one, beside the last one for these Macs.
    Gone,
}

/// Where the catalog of a system is kept.
#[derive(Clone, Debug)]
pub struct Store {
    directory: PathBuf,
    tag: Tag,
    /// `None`: that of Homebrew.
    key: Option<jws::Key>,
}

impl Store {
    pub fn new(directory: &Path, tag: &Tag) -> Store {
        Store {
            directory: directory.to_path_buf(),
            tag: tag.clone(),
            key: None,
        }
    }

    /// Takes catalogs signed with this key, instead of that of Homebrew.
    #[must_use]
    pub fn signed_with(mut self, key: Option<jws::Key>) -> Store {
        self.key = key;
        self
    }

    fn file(&self, extension: &str) -> PathBuf {
        self.directory.join(format!("{}.{extension}", self.tag))
    }

    /// The database read by [`Index`].
    pub fn index_file(&self) -> PathBuf {
        self.file("db")
    }

    /// The database of the last catalog for Intel Macs.
    pub fn last_file(&self) -> PathBuf {
        lastintel::file(&self.directory, &self.tag)
    }

    /// The catalog, and beside it the last one for Intel Macs on one of them; `None` when it
    /// was never downloaded.
    pub fn open(&self) -> Result<Option<Index>, BrewError> {
        let index = Index::open(&self.index_file(), &self.tag)?;
        Ok(index.map(|index| {
            let last = lastintel::beside(index.generated_at(), &self.directory, &self.tag);
            index.with_last(last)
        }))
    }

    /// How long ago it was compared with the published one.
    pub fn age(&self) -> Option<Duration> {
        let checked = fs::metadata(self.file("etag")).ok()?.modified().ok()?;
        // A date to come (the clock was changed): as if never.
        SystemTime::now().duration_since(checked).ok()
    }

    /// Why it could not be had, when who asked waited for nothing less than `within` ago.
    pub fn missed(&self, within: Duration) -> Option<String> {
        let file = self.file("missed");
        let at = fs::metadata(&file).ok()?.modified().ok()?;
        let age = SystemTime::now().duration_since(at).ok()?;
        (age < within).then(|| fs::read_to_string(&file).ok())?
    }

    /// Records it for the next commands, which are not to wait as long for the same answer.
    pub fn miss(&self, why: &str) {
        // Without it, they wait.
        let _ = write_atomically(&self.file("missed"), why.as_bytes());
    }

    /// Takes the published catalog, if it is another one. Nothing changes unless it is
    /// signed by Homebrew, for this system, and not older than the one there is.
    pub fn refresh(&self, downloader: &Downloader, api: &str) -> Result<Refreshed, BrewError> {
        let current = self.open()?;
        let record = self.file("etag");
        let known = current
            .as_ref()
            .is_some_and(|current| !current.is_dated())
            .then(|| fs::read_to_string(&record).ok())
            .flatten()
            .map(|record| record.strip_prefix(GONE).unwrap_or(&record).to_owned())
            .filter(|etag| !etag.is_empty() && etag != MIRROR);
        let url = catalog_url(api, &self.tag);
        let received = self.file(&format!("{}.download", alone()));
        let ask = Ask {
            etag: known.as_deref(),
            gzip: true,
            limit: Some(LARGEST as usize),
            ..Ask::default()
        };
        let answer = downloader.ask(&url, &ask, &received, &mut |_, _| {});
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                // Nobody continues it: the next one has another name.
                let _ = fs::remove_file(received.with_added_extension("part"));
                if is_absent(&error)
                    && let Some(last) = lastintel::open(&self.directory, &self.tag)
                {
                    return self.gone(current.as_ref(), known.as_deref(), &last);
                }
                let system = format!("--system {}", self.tag);
                return Err(BrewError::Catalog(error.of(&system).to_string()));
            }
        };
        let (etag, compressed, mirrored) = match answer {
            Answer::Unchanged => {
                self.checked(known.as_deref())?;
                return Ok(Refreshed::Same);
            }
            Answer::File {
                etag,
                compressed,
                mirrored,
                ..
            } => (etag, compressed, mirrored),
        };
        let document = read(&received, compressed);
        let _ = fs::remove_file(&received);
        let catalog = self.signed(&document?)?;
        if mirrored {
            return self.take_copy(&catalog, current.as_ref(), downloader.is_mirror_only());
        }
        self.take(
            &catalog,
            current.as_ref(),
            known.as_deref(),
            etag.as_deref(),
        )
    }

    /// Whether the last time it was looked at, only a mirror was asked: nobody knows then
    /// that it is the one that is published.
    pub fn is_mirrored(&self) -> bool {
        fs::read_to_string(self.file("etag")).is_ok_and(|record| record == MIRROR)
    }

    /// Whether an earlier FERRO made the one that is here, with less in it.
    pub fn is_dated(&self) -> bool {
        let here = self.open().ok().flatten();
        here.is_some_and(|here| here.is_dated())
    }

    /// Whether none was published the last time it was looked at.
    pub fn is_gone(&self) -> bool {
        fs::read_to_string(self.file("etag")).is_ok_and(|record| record.starts_with(GONE))
    }

    /// The published catalog as it is signed, and what it says: for a copy of it; `None`:
    /// none is published. What is here is not looked at, and does not change. `work`: a
    /// directory for what is received.
    pub fn published(
        &self,
        downloader: &Downloader,
        api: &str,
        work: &Path,
    ) -> Result<Option<(Vec<u8>, Catalog)>, BrewError> {
        let to = work.join(format!("{}.download", self.tag));
        let ask = Ask {
            gzip: true,
            limit: Some(LARGEST as usize),
            ..Ask::default()
        };
        let compressed =
            match downloader.ask(&catalog_url(api, &self.tag), &ask, &to, &mut |_, _| {}) {
                Ok(Answer::File { compressed, .. }) => compressed,
                Ok(Answer::Unchanged) => false,
                Err(error) if is_absent(&error) => return Ok(None),
                Err(error) => return Err(BrewError::Catalog(error.to_string())),
            };
        let document = read(&to, compressed)?;
        let catalog = self.signed(&document)?;
        Ok(Some((document, catalog)))
    }

    /// What a document says, once its signature verified.
    pub fn signed(&self, document: &[u8]) -> Result<Catalog, BrewError> {
        let payload = match &self.key {
            Some(key) => jws::open_with(document, key)?,
            None => jws::open(document)?,
        };
        Catalog::read(&payload, &self.tag)
    }

    /// Puts a catalog signed by Homebrew in place, unless it is older than the one there is.
    fn take(
        &self,
        catalog: &Catalog,
        current: Option<&Index>,
        known: Option<&str>,
        etag: Option<&str>,
    ) -> Result<Refreshed, BrewError> {
        if current.is_some_and(|c| catalog.generated_at < c.generated_at()) {
            self.checked(known)?;
            return Ok(Refreshed::Older);
        }
        Index::write(&self.index_file(), catalog, &self.tag)?;
        self.checked(etag)?;
        Ok(Refreshed::New)
    }

    /// There is none to take any more. Without one here, an empty one has its place, of the day
    /// of the last one: any other that is published one day is newer.
    fn gone(
        &self,
        current: Option<&Index>,
        known: Option<&str>,
        last: &Index,
    ) -> Result<Refreshed, BrewError> {
        if current.is_none() {
            let empty = Catalog {
                generated_at: last.generated_at(),
                homebrew_version: last.homebrew_version().to_owned(),
                ..Catalog::default()
            };
            Index::write(&self.index_file(), &empty, &self.tag)?;
        }
        self.checked(Some(&format!("{GONE}{}", known.unwrap_or_default())))?;
        Ok(Refreshed::Gone)
    }

    /// The same for the copy a mirror has. It is not known to be the published one: that one
    /// is still asked for the next time, whole. `only`: it is not to be, and the mirror is not
    /// read again at each command.
    fn take_copy(
        &self,
        catalog: &Catalog,
        current: Option<&Index>,
        only: bool,
    ) -> Result<Refreshed, BrewError> {
        let record = |refreshed| match only {
            true => self.checked(Some(MIRROR)).map(|()| refreshed),
            false => Ok(refreshed),
        };
        let is_new = |here: &Index| {
            let same = catalog.generated_at == here.generated_at();
            catalog.generated_at > here.generated_at() || same && here.is_dated()
        };
        if !current.is_none_or(is_new) {
            return record(Refreshed::NotNewer);
        }
        // First: what it names would no longer be the one that is here.
        let etag = self.file("etag");
        if let Err(error) = fs::remove_file(&etag)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(failed("remove", &etag)(error));
        }
        Index::write(&self.index_file(), catalog, &self.tag)?;
        record(Refreshed::Mirrored)
    }

    /// Records that the catalog here was compared just now, with what names it.
    fn checked(&self, etag: Option<&str>) -> Result<(), BrewError> {
        let _ = fs::remove_file(self.file("missed"));
        write_atomically(&self.file("etag"), etag.unwrap_or_default().as_bytes())
    }
}

/// Whether nothing is published at this address.
fn is_absent(error: &DownloadError) -> bool {
    matches!(
        error,
        DownloadError::Status {
            status: 404 | 410,
            ..
        }
    )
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

    /// Two threads of an interface: one lists what is installed, the other plans.
    #[test]
    fn two_at_once_do_not_take_the_file_of_the_other() {
        let dir = TempDir::new("brew-together");
        let server = TestServer::start();
        let tag = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
        let path = "/internal/packages.x86_64_linux.jws.json";
        // Homebrew signed it, and it is not a catalog: that is all there is to say of it.
        let signed = include_bytes!("../tests/fixtures/formula_tap_migrations.jws.json");
        server.serve(path, &signed[..]);
        let refresh = || {
            let options = Options {
                retries: 0,
                ..Options::default()
            };
            let downloader = Downloader::new(options).unwrap();
            let refreshed = Store::new(dir.path(), &tag).refresh(&downloader, &server.url(""));
            refreshed.unwrap_err().to_string()
        };
        let alone = refresh();
        assert!(
            !alone.contains("write") && !alone.contains("read "),
            "{alone}"
        );
        server.hold_after(path, 100);
        std::thread::scope(|scope| {
            let both = [scope.spawn(refresh), scope.spawn(refresh)];
            while server.hits(path) < 3 {
                std::thread::sleep(Duration::from_millis(5));
            }
            server.release(path);
            for one in both {
                assert_eq!(one.join().unwrap(), alone);
            }
        });
        // Nor is anything left of one that did not come.
        server.refuse(path, 404);
        refresh();
        server.cut_once_after(path, 100);
        server.refuse(path, 200);
        refresh();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn an_older_catalog_is_not_taken_and_is_no_failure() {
        let dir = TempDir::new("brew-older");
        let tag = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
        let store = Store::new(dir.path(), &tag);
        let made = |generated_at| Catalog {
            generated_at,
            ..Catalog::default()
        };
        let take = |generated_at, known, etag| {
            let current = store.open().unwrap();
            store.take(&made(generated_at), current.as_ref(), known, etag)
        };
        let here = || store.open().unwrap().unwrap().generated_at();
        let etag = || fs::read_to_string(store.file("etag")).unwrap();

        assert_eq!(take(5, None, Some("five")).unwrap(), Refreshed::New);
        // Another server still has the one before.
        assert_eq!(
            take(4, Some("five"), Some("four")).unwrap(),
            Refreshed::Older
        );
        assert_eq!((here(), etag().as_str()), (5, "five"));
        // It is not downloaded again at each command.
        assert!(store.age().unwrap() < Duration::from_secs(60));
        assert_eq!(take(6, Some("five"), Some("six")).unwrap(), Refreshed::New);
        assert_eq!((here(), etag().as_str()), (6, "six"));
    }

    const LAST: i64 = 1_787_864_664;

    #[test]
    fn it_goes_on_when_homebrew_has_none_any_more_for_intel_macs() {
        let dir = TempDir::new("brew-gone");
        let server = TestServer::start();
        let tag = Tag::parse("sonoma").unwrap();
        let store = Store::new(dir.path(), &tag);
        let downloader = Downloader::new(Options::default()).unwrap();
        let refresh = || store.refresh(&downloader, &server.url(""));
        for status in [404, 410] {
            server.refuse("/internal/packages.sonoma.jws.json", status);
            if !store.last_file().is_file() {
                // Another system has nothing to go on with.
                let intel = cfg!(all(target_os = "macos", target_arch = "x86_64"));
                assert_eq!(refresh().is_ok(), intel);
                let last = Catalog {
                    generated_at: LAST,
                    homebrew_version: "6".into(),
                    ..Catalog::default()
                };
                Index::write(&store.last_file(), &last, &tag).unwrap();
            }
            assert_eq!(refresh().unwrap(), Refreshed::Gone);
            assert!(store.age().unwrap() < Duration::from_secs(60));
            let here = store.open().unwrap().unwrap();
            assert!(here.is_empty().unwrap() && here.last().is_some());
            // One that is published again takes its place.
            assert_eq!(here.generated_at(), LAST);
            assert!(here.is_void().unwrap() && store.is_gone());
        }
        let older = Catalog {
            generated_at: 60,
            formulas: vec![crate::BrewFormula::default()],
            ..Catalog::default()
        };
        Index::write(&store.index_file(), &older, &tag).unwrap();
        store.checked(Some("\"one\"")).unwrap();
        assert!(!store.is_gone());
        assert_eq!(refresh().unwrap(), Refreshed::Gone);
        assert_eq!(refresh().unwrap(), Refreshed::Gone);
        // A server that was mistaken has the same one again: it is not downloaded again.
        let record = fs::read_to_string(store.file("etag")).unwrap();
        assert_eq!(record, "gone \"one\"");
        server.answer_with("/internal/packages.sonoma.jws.json", "etag", "\"one\"");
        server.refuse("/internal/packages.sonoma.jws.json", 200);
        assert_eq!(refresh().unwrap(), Refreshed::Same);
        assert!(!store.is_gone());
        // One from before has all these packages itself.
        let here = store.open().unwrap().unwrap();
        assert!(here.len().unwrap() == 1 && here.last().is_none());
        // That it cannot be asked is another thing.
        server.refuse("/internal/packages.sonoma.jws.json", 403);
        assert!(refresh().is_err());
    }
}
