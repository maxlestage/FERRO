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

use ferro_security::{Hasher, Sha256Hex, check_url};
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, CONTENT_RANGE, RANGE};

use crate::{
    Answer, Ask, DownloadError, Downloaded, Downloader, io_error, part_path, public_token,
};

/// Where a mirror is, and what it has under a name.
#[derive(Clone, Debug)]
pub struct Mirror {
    place: Place,
    /// Nothing else is asked.
    only: bool,
    /// An address, and the directory of the mirror that has what is published under it.
    names: Vec<(String, &'static str)>,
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
        })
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

/// An error of one's own server is not one of the file: the others are still looked for
/// elsewhere.
fn passes(error: &DownloadError) -> bool {
    !matches!(error, DownloadError::Stopped | DownloadError::Io { .. })
}

impl Downloader {
    /// Looks in this mirror too.
    pub fn with_mirror(mut self, mirror: Option<Mirror>) -> Self {
        self.mirror = mirror;
        self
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
        self.ask_known(url, digest, &Ask::default(), destination, progress)?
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
            limit: ask.limit,
            resume: ask.resume,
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
        let missing = |instead: String| DownloadError::NotMirrored {
            adding: String::new(),
            url: url.to_owned(),
            mirror: mirror.to_string(),
            has: if lies {
                "has a wrong one"
            } else {
                "does not have it"
            },
            instead,
        };
        if mirror.only {
            return Err(missing(ALONE.to_owned()));
        }
        match self.fetch(url, ask, destination, progress) {
            Err(error) if passes(&error) => Err(missing(format!("and {error}"))),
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
            DownloadError::NotMirrored {
                adding: String::new(),
                url: url.to_owned(),
                mirror: mirror.to_string(),
                has: "does not have it",
                instead: ALONE.to_owned(),
            }
        } else {
            match self.fetch(url, ask, destination, progress) {
                Err(error) if passes(&error) => error,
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
                if !mirror.only && !self.told.swap(true, Ordering::Relaxed) {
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
            _ => Err(error),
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
        if self.lost.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let lost = |why: String| {
            if !self.lost.swap(true, Ordering::Relaxed) {
                tracing::warn!("the mirror {mirror} cannot be used: {why}");
            }
        };
        match &mirror.place {
            Place::Nowhere => Ok(None),
            Place::Directory(directory) if !directory.is_dir() => {
                lost("the directory is not there".to_owned());
                Ok(None)
            }
            Place::Directory(directory) => {
                let file = self.copy(&directory.join(name), ask.limit, destination, progress)?;
                Ok(file.map(|file| Answer::File {
                    file,
                    etag: None,
                    compressed: false,
                    from: name.to_owned(),
                    disposition: None,
                    mirrored: true,
                }))
            }
            Place::Address(address) => {
                match self.fetch(&format!("{address}/{name}"), ask, destination, progress) {
                    Ok(answer) => Ok(Some(answer)),
                    Err(DownloadError::Status {
                        status: 403 | 404 | 410,
                        ..
                    }) => Ok(None),
                    Err(error) if passes(&error) => {
                        lost(error.to_string());
                        Ok(None)
                    }
                    Err(error) => Err(error),
                }
            }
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
            hasher.update(&buffer[..read]);
            to.write_all(&buffer[..read])
                .map_err(|e| io_error(&part, e))?;
            bytes += read as u64;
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
