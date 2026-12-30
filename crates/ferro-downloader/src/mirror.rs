//! A mirror (`ferro mirror`): a copy of one's own of what is downloaded elsewhere, in a
//! directory or on a static server.
//!
//! Whoever asks for a file gives the address where it is published, as without a mirror: that
//! is the one rules are about. A file whose SHA-256 is known is looked for in the mirror
//! first, since nothing else can have its place. A catalog is asked for where it is published,
//! and the copy only serves when that fails. What comes from a mirror is checked by whoever
//! asks, as what comes from the network is.

use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ferro_security::{Hasher, Sha256Hex, check_url};
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, CONTENT_RANGE, RANGE};

use crate::{
    Answer, Ask, DownloadError, Downloaded, Downloader, NotMirrored, client, io_error, part_path,
    public_token, secure,
};

/// How long a mirror is waited for when what it has can be had elsewhere: a disk that sleeps
/// takes some seconds to answer.
const PATIENCE: Duration = Duration::from_secs(15);
/// How long one that did not answer is no longer asked: more than a command takes, less than
/// an interface stays open.
const LOST: Duration = Duration::from_secs(5 * 60);
/// The largest file that is taken from a mirror: more than any package or application. One
/// of any size could be there, and what it is is only known once it is read.
const LARGEST: usize = 32 << 30;

/// What is known of a mirror, by all those of a command who ask it: its clones are the same.
#[derive(Clone, Debug, Default)]
pub struct MirrorState(Arc<Mutex<Option<Instant>>>);

impl MirrorState {
    /// It did not answer a moment ago.
    fn is_lost(&self) -> bool {
        let lost = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        lost.is_some_and(|at| at.elapsed() < LOST)
    }

    /// It does not answer. Whether that was not known.
    fn lose(&self) -> bool {
        let known = self.is_lost();
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        !known
    }
}

/// Where a mirror is, and what it has under a name.
#[derive(Clone, Debug)]
pub struct Mirror {
    place: Place,
    /// Nothing else is asked.
    only: bool,
    /// An address, and the directory of the mirror that has what is published under it.
    names: Vec<(String, &'static str)>,
    state: MirrorState,
}

#[derive(Clone, Debug)]
enum Place {
    Directory(PathBuf),
    Address(String),
    /// None is set, and nothing may be asked.
    Nowhere,
}

impl std::fmt::Display for Mirror {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.place {
            Place::Directory(path) => write!(f, "{}", path.display()),
            Place::Address(address) => f.write_str(address),
            Place::Nowhere => f.write_str("(none is set)"),
        }
    }
}

impl Mirror {
    /// `place`: an absolute path or an address; empty, there is none. `only`: nothing else is
    /// asked, which without a mirror is nothing at all.
    pub fn new(place: &str, only: bool) -> Option<Mirror> {
        let place = match place.trim_end_matches('/') {
            "" if place.is_empty() && !only => return None,
            "" if place.is_empty() => Place::Nowhere,
            _ if place.starts_with('/') => Place::Directory(PathBuf::from(place)),
            address => Place::Address(address.to_owned()),
        };
        Some(Mirror {
            place,
            only,
            names: Vec::new(),
            state: MirrorState::default(),
        })
    }

    /// Whether it answers is known by all those who share `state`.
    #[must_use]
    pub fn sharing(mut self, state: &MirrorState) -> Mirror {
        self.state = state.clone();
        self
    }

    /// The same, and nothing else is asked.
    #[must_use]
    pub fn alone(mut self) -> Mirror {
        self.only = true;
        self
    }

    /// Whether it can be asked, and what to say of it when something is not there.
    fn lacks(&self) -> (bool, &'static str) {
        match &self.place {
            Place::Directory(directory) if !directory.is_dir() => (false, "is not there"),
            Place::Address(_) if self.state.is_lost() => (false, "does not answer"),
            _ => (true, "does not have it"),
        }
    }

    /// What is published under `address` is in its `directory`, under the same names.
    pub fn with(mut self, address: &str, directory: &'static str) -> Mirror {
        let address = address.trim_end_matches('/').to_owned();
        self.names.push((address, directory));
        self
    }

    /// Where a file is, by its SHA-256. No name there differs from another by its case alone,
    /// nor has a character that some disks refuse.
    pub fn file(digest: &Sha256Hex) -> String {
        let digest = digest.as_str();
        format!("sha256/{}/{digest}", &digest[..2])
    }

    /// Where the build attestations of a file are.
    pub fn attestation(sha256: &str) -> String {
        format!("attestations/{}.json", sha256.to_ascii_lowercase())
    }

    /// Its name for what is published at `url`.
    fn named(&self, url: &str) -> Option<String> {
        self.names.iter().find_map(|(address, directory)| {
            let name = url.strip_prefix(address.as_str())?.strip_prefix('/')?;
            let plain = |c: char| c.is_ascii_alphanumeric() || "-_./".contains(c);
            let inside = name.split('/').all(|part| !matches!(part, "" | "." | ".."));
            (inside && name.chars().all(plain)).then(|| format!("{directory}/{name}"))
        })
    }
}

const ALONE: &str = "and nothing else is asked (`download.mirror_only`)";

fn not_mirrored(
    url: &str,
    mirror: &Mirror,
    (reached, has): (bool, &'static str),
    instead: String,
) -> DownloadError {
    DownloadError::NotMirrored(Box::new(NotMirrored {
        adding: String::new(),
        url: url.to_owned(),
        mirror: mirror.to_string(),
        has,
        reached,
        instead,
        gone: false,
    }))
}

/// An error of one's own server is not one of the file: the others are still looked for
/// elsewhere.
fn passes(error: &DownloadError) -> bool {
    !matches!(error, DownloadError::Stopped | DownloadError::Io { .. })
}

impl Downloader {
    /// Looks in this mirror too.
    pub fn with_mirror(mut self, mirror: Option<Mirror>) -> Self {
        let spared = |it: &Mirror| !it.only && matches!(it.place, Place::Address(_));
        self.hurried = (mirror.as_ref().filter(|it| spared(it)))
            .and_then(|_| client(self.timeout.min(PATIENCE), secure(), &self.proxies).ok());
        self.mirror = mirror;
        self
    }

    /// Whether a mirror is asked first.
    pub fn has_mirror(&self) -> bool {
        self.mirror.is_some()
    }

    /// Whether nothing but the mirror may be asked.
    pub fn is_mirror_only(&self) -> bool {
        self.mirror.as_ref().is_some_and(|mirror| mirror.only)
    }

    /// Refuses what is asked of someone else, when only the mirror may be.
    pub fn allowed(&self, url: &str) -> Result<(), DownloadError> {
        match &self.mirror {
            Some(mirror) if mirror.only => Err(DownloadError::MirrorOnly {
                url: url.to_owned(),
                mirror: mirror.to_string(),
            }),
            _ => Ok(()),
        }
    }

    /// The file published at `url`, whose SHA-256 is known: that of the mirror if it is this
    /// one, else that of its address, which is still to be checked.
    pub fn known(
        &self,
        url: &str,
        digest: &Sha256Hex,
        destination: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<Downloaded, DownloadError> {
        let ask = Ask {
            resume: true,
            ..Ask::default()
        };
        self.ask_known(url, digest, &ask, destination, progress)?
            .file(url)
    }

    /// The same, with the conditions of `ask`.
    pub fn ask_known(
        &self,
        url: &str,
        digest: &Sha256Hex,
        ask: &Ask<'_>,
        destination: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<Answer, DownloadError> {
        check_url(url)?;
        let Some(mirror) = &self.mirror else {
            return self.fetch(url, ask, destination, progress);
        };
        // What came of one is not continued with the other.
        let aside = destination.with_added_extension("mirror");
        let limited = Ask {
            limit: Some(ask.limit.unwrap_or(LARGEST)),
            resume: ask.resume || *ask == Ask::default(),
            ..Ask::default()
        };
        let mut lies = false;
        if let Some(Answer::File { file, .. }) =
            self.take(&Mirror::file(digest), &limited, &aside, progress)?
        {
            if file.sha256 == *digest {
                fs::rename(&aside, destination).map_err(|e| io_error(destination, e))?;
                let _ = fs::remove_file(part_path(destination));
                return Ok(Answer::File {
                    file: Downloaded {
                        path: destination.to_path_buf(),
                        ..file
                    },
                    etag: None,
                    compressed: false,
                    from: url.to_owned(),
                    disposition: None,
                    mirrored: true,
                });
            }
            let _ = fs::remove_file(&aside);
            tracing::warn!(
                "the mirror {mirror} has something else under the SHA-256 {digest}: it is not used"
            );
            lies = true;
        }
        let has = match lies {
            true => (true, "has a wrong one"),
            false => mirror.lacks(),
        };
        let missing = |instead: String, gone| not_mirrored(url, mirror, has, instead).gone(gone);
        if mirror.only {
            return Err(missing(ALONE.to_owned(), false));
        }
        match self.fetch(url, ask, destination, progress) {
            Err(error) if passes(&error) => Err(missing(format!("and {error}"), error.is_gone())),
            answer => answer,
        }
    }

    /// The file `name` of the mirror, for what neither has an address of its own there nor a
    /// digest. `None`: there is no mirror, or it has none.
    pub fn from_mirror(
        &self,
        name: &str,
        limit: usize,
        destination: &Path,
    ) -> Result<Option<Downloaded>, DownloadError> {
        let ask = Ask {
            limit: Some(limit),
            ..Ask::default()
        };
        Ok(match self.take(name, &ask, destination, &mut |_, _| {})? {
            Some(Answer::File { file, .. }) => Some(file),
            _ => None,
        })
    }

    /// What is published at `url`, or the copy the mirror has of it when that cannot be had.
    pub(crate) fn published(
        &self,
        url: &str,
        ask: &Ask<'_>,
        destination: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<Answer, DownloadError> {
        let named = self.mirror.as_ref().and_then(|mirror| mirror.named(url));
        let (Some(mirror), Some(name)) = (&self.mirror, named) else {
            self.allowed(url)?;
            return self.fetch(url, ask, destination, progress);
        };
        let error = if mirror.only {
            None
        } else {
            match self.fetch(url, ask, destination, progress) {
                Err(error) if passes(&error) => Some(error),
                answer => return answer,
            }
        };
        // Its `ETag` would be that of another server.
        let ask = Ask {
            gzip: ask.gzip,
            limit: ask.limit,
            ..Ask::default()
        };
        match self.take(&name, &ask, destination, progress)? {
            Some(Answer::File {
                file, compressed, ..
            }) => {
                // It may be older: it never serves without a word.
                if let Some(error) = error
                    && !self.told.swap(true, Ordering::Relaxed)
                {
                    tracing::warn!("{error}: the mirror {mirror} is asked instead");
                }
                Ok(Answer::File {
                    file,
                    etag: None,
                    compressed,
                    from: url.to_owned(),
                    disposition: None,
                    mirrored: true,
                })
            }
            _ => Err(error
                .unwrap_or_else(|| not_mirrored(url, mirror, mirror.lacks(), ALONE.to_owned()))),
        }
    }

    /// The file `name` of the mirror, as it is there; `None` when it cannot be had. A mirror
    /// that does not answer is told once, and no longer asked.
    fn take(
        &self,
        name: &str,
        ask: &Ask<'_>,
        destination: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<Option<Answer>, DownloadError> {
        let Some(mirror) = &self.mirror else {
            return Ok(None);
        };
        let lost = |why: String| {
            if mirror.state.lose() {
                tracing::warn!("the mirror {mirror} cannot be used: {why}");
            }
        };
        let taken = match &mirror.place {
            Place::Nowhere => return Ok(None),
            Place::Directory(directory) if !directory.is_dir() => {
                lost("the directory is not there".to_owned());
                return Ok(None);
            }
            Place::Directory(directory) => self
                .copy(&directory.join(name), ask.limit, destination, progress)
                .map(|file| {
                    file.map(|file| Answer::File {
                        file,
                        etag: None,
                        compressed: false,
                        from: name.to_owned(),
                        disposition: None,
                        mirrored: true,
                    })
                }),
            Place::Address(_) if mirror.state.is_lost() => return Ok(None),
            Place::Address(address) => {
                let by = match &self.hurried {
                    Some(client) => (client, 0),
                    None => (&self.client, self.retries),
                };
                let url = format!("{address}/{name}");
                self.fetch_by(by, &url, ask, destination, progress)
                    .map(Some)
            }
        };
        match taken {
            Err(DownloadError::Status {
                status: 403 | 404 | 410,
                ..
            }) => Ok(None),
            Err(error @ DownloadError::TooLarge { .. }) => {
                tracing::warn!("the mirror {mirror} has something too large: {error}");
                Ok(None)
            }
            // Too large for the disk, for instance: the right one may not be.
            Err(error @ DownloadError::Io { .. }) if !mirror.only => {
                tracing::warn!("what the mirror {mirror} has could not be received: {error}");
                Ok(None)
            }
            Err(error) if passes(&error) => {
                lost(error.to_string());
                Ok(None)
            }
            taken => taken,
        }
    }

    /// Copies a file of a directory; `None` when there is none that can be read.
    fn copy(
        &self,
        from: &Path,
        limit: Option<usize>,
        destination: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<Option<Downloaded>, DownloadError> {
        let unread = |error: std::io::Error| {
            if error.kind() != ErrorKind::NotFound {
                tracing::warn!("{} cannot be read: {error}", from.display());
            }
            Ok(None)
        };
        let (mut file, meta) = match fs::metadata(from) {
            // Not a pipe, which would never end.
            Ok(meta) if meta.is_file() => match File::open(from) {
                Ok(file) => (file, meta),
                Err(error) => return unread(error),
            },
            Ok(_) => return Ok(None),
            Err(error) => return unread(error),
        };
        if limit.is_some_and(|limit| meta.len() > limit as u64) {
            tracing::warn!("{} is too large: it is not used", from.display());
            return Ok(None);
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|e| io_error(parent, e))?;
        }
        let part = part_path(destination);
        let mut to = File::create(&part).map_err(|e| io_error(&part, e))?;
        let (mut hasher, mut bytes) = (Hasher::new(), 0);
        let mut buffer = vec![0; 256 * 1024];
        loop {
            if self.stop.asked() {
                return Err(DownloadError::Stopped);
            }
            let read = match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => {
                    let _ = fs::remove_file(&part);
                    return unread(error);
                }
            };
            bytes += read as u64;
            // It may be longer than it was.
            if limit.is_some_and(|limit| bytes > limit as u64) {
                let _ = fs::remove_file(&part);
                return Ok(None);
            }
            hasher.update(&buffer[..read]);
            if let Err(error) = to.write_all(&buffer[..read]) {
                // It takes the room of the right one.
                let _ = fs::remove_file(&part);
                return Err(io_error(&part, error));
            }
            progress(bytes, Some(meta.len()));
        }
        fs::rename(&part, destination).map_err(|e| io_error(destination, e))?;
        Ok(Some(Downloaded {
            path: destination.to_path_buf(),
            bytes,
            sha256: hasher.finish(),
        }))
    }

    /// The size of each of these files, at most `parallel` at a time, when their server tells
    /// it: the address, and what to say with it. Nothing of them is downloaded, and nothing is
    /// tried again: a size is only told.
    pub fn sizes(
        &self,
        wanted: Vec<(String, Vec<(String, String)>)>,
        parallel: usize,
    ) -> Vec<Option<u64>> {
        let mut sizes = vec![None; wanted.len()];
        if self.is_mirror_only() {
            return sizes;
        }
        self.runtime.block_on(async {
            let mut waiting = wanted.into_iter().enumerate();
            let mut running = tokio::task::JoinSet::new();
            loop {
                while running.len() < parallel.max(1)
                    && let Some((place, (url, headers))) = waiting.next()
                {
                    let client = self.client.clone();
                    running.spawn(async move { (place, size(&client, &url, &headers).await) });
                }
                if self.stop.asked() || running.is_empty() {
                    return;
                }
                if let Ok(Some(Ok((place, size)))) =
                    tokio::time::timeout(crate::LOOK, running.join_next()).await
                {
                    sizes[place] = size;
                }
            }
        });
        sizes
    }
}

/// The size of a file, from its first byte: many servers do not answer `HEAD` as they do `GET`.
async fn size(client: &reqwest::Client, url: &str, headers: &[(String, String)]) -> Option<u64> {
    check_url(url).ok()?;
    let mut request = client.get(url).header(RANGE, "bytes=0-0");
    if let Some(token) = public_token(url) {
        request = request.header(AUTHORIZATION, token);
    }
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let response = request.send().await.ok()?;
    match response.status() {
        StatusCode::PARTIAL_CONTENT => {
            let range = response.headers().get(CONTENT_RANGE)?.to_str().ok()?;
            range.rsplit_once('/')?.1.parse().ok()
        }
        StatusCode::OK => response.content_length(),
        _ => None,
    }
}

#[cfg(test)]
#[path = "mirrortests.rs"]
mod tests;
