//! The cache of artifacts: files that were downloaded and verified, kept under their
//! SHA-256 digest so that installing them again needs no download.
//!
//! A file is only served after its digest has been checked again: a damaged or
//! modified cache entry is discarded, never installed.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferro_security::{Sha256Hex, verify_file};

#[derive(Debug, thiserror::Error)]
#[error("cache error at {path}: {source}")]
pub struct CacheError {
    path: String,
    #[source]
    source: io::Error,
}

fn error(path: &Path, source: io::Error) -> CacheError {
    CacheError {
        path: path.display().to_string(),
        source,
    }
}

/// How much the cache holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Usage {
    pub files: u64,
    pub bytes: u64,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ArtifactCache {
    root: PathBuf,
}

impl ArtifactCache {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        ArtifactCache { root: root.into() }
    }

    /// Where it is, or would be: `<root>/<first two characters>/<digest>`.
    pub fn path(&self, digest: &Sha256Hex) -> PathBuf {
        self.root.join(&digest.as_str()[..2]).join(digest.as_str())
    }

    /// The cached file with that digest, if there is an intact one.
    pub fn lookup(&self, digest: &Sha256Hex) -> Option<PathBuf> {
        let path = self.path(digest);
        if !path.is_file() {
            return None;
        }
        match verify_file(&path, digest) {
            Ok(()) => {
                touch(&path);
                Some(path)
            }
            Err(problem) => {
                tracing::warn!("discarding a damaged cache entry: {problem}");
                let _ = fs::remove_file(&path);
                None
            }
        }
    }

    /// Whether there is a file of that digest, which is not read.
    pub fn has(&self, digest: &Sha256Hex) -> bool {
        self.path(digest).is_file()
    }

    /// Keeps a copy of `file`, whose digest the caller has verified.
    pub fn store(&self, file: &Path, digest: &Sha256Hex) -> Result<PathBuf, CacheError> {
        let path = self.path(digest);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| error(parent, e))?;
        }
        // Copied under another name first: a cache entry is always a whole file.
        let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
        let copied = fs::copy(file, &temporary).map_err(|e| error(&temporary, e));
        let copied =
            copied.and_then(|_| fs::rename(&temporary, &path).map_err(|e| error(&path, e)));
        if copied.is_err() {
            // The disk may be full: what came of it only takes room.
            let _ = fs::remove_file(&temporary);
        }
        copied?;
        touch(&path);
        Ok(path)
    }

    /// Removes the artifacts not in `keep`, least recently used first, until the
    /// cache holds at most `limit` bytes. What is in `keep` stays, even above the
    /// limit. Returns what was removed.
    pub fn trim(&self, limit: u64, keep: &[Sha256Hex]) -> Result<Usage, CacheError> {
        let mut removed = self.sweep();
        let mut total = self.usage().bytes;
        if total <= limit {
            return Ok(removed);
        }
        let mut candidates: Vec<(std::time::SystemTime, Sha256Hex)> = self
            .entries()
            .into_iter()
            .filter(|(digest, _, _)| !keep.contains(digest))
            .map(|(digest, path, _)| (last_use(&path), digest))
            .collect();
        candidates.sort_by(|x, y| x.0.cmp(&y.0).then_with(|| x.1.as_str().cmp(y.1.as_str())));
        for (_, digest) in candidates {
            if total <= limit {
                break;
            }
            let bytes = self.remove(&digest)?;
            total = total.saturating_sub(bytes);
            removed.files += 1;
            removed.bytes += bytes;
        }
        Ok(removed)
    }

    /// Removes what a FERRO that was killed left of its copies: they are done in minutes.
    pub fn sweep(&self) -> Usage {
        let mut removed = Usage::default();
        for path in self.files() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let old = last_use(&path)
                .elapsed()
                .is_ok_and(|elapsed| elapsed > std::time::Duration::from_secs(24 * 3600));
            if name.contains(".tmp-") && old {
                let bytes = fs::metadata(&path).map_or(0, |m| m.len());
                if fs::remove_file(&path).is_ok() {
                    removed.files += 1;
                    removed.bytes += bytes;
                }
            }
        }
        removed
    }

    /// Every cached artifact: its digest, its path and its size, by digest.
    pub fn entries(&self) -> Vec<(Sha256Hex, PathBuf, u64)> {
        let mut entries: Vec<_> = self
            .files()
            .into_iter()
            .filter_map(|path| {
                let digest = Sha256Hex::parse(path.file_name()?.to_str()?).ok()?;
                let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                Some((digest, path, size))
            })
            .collect();
        entries.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
        entries
    }

    /// Removes one artifact; returns the bytes freed (0 when it was not cached).
    pub fn remove(&self, digest: &Sha256Hex) -> Result<u64, CacheError> {
        let path = self.path(digest);
        let size = match fs::metadata(&path) {
            Ok(meta) => meta.len(),
            Err(_) => return Ok(0),
        };
        fs::remove_file(&path).map_err(|e| error(&path, e))?;
        if let Some(bucket) = path.parent() {
            let _ = fs::remove_dir(bucket);
        }
        Ok(size)
    }

    pub fn usage(&self) -> Usage {
        let mut usage = Usage::default();
        for file in self.files() {
            usage.files += 1;
            usage.bytes += fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        }
        usage
    }

    /// Removes every cached file; returns what was freed.
    pub fn clear(&self) -> Result<Usage, CacheError> {
        let usage = self.usage();
        if self.root.is_dir() {
            for entry in fs::read_dir(&self.root).map_err(|e| error(&self.root, e))? {
                let path = entry.map_err(|e| error(&self.root, e))?.path();
                if path.is_dir() {
                    fs::remove_dir_all(&path).map_err(|e| error(&path, e))?;
                } else {
                    fs::remove_file(&path).map_err(|e| error(&path, e))?;
                }
            }
        }
        Ok(usage)
    }

    /// The files of the artifacts, each in the directory of the start of its digest. What
    /// other parts of FERRO keep here is not counted: it could not be removed to make room.
    fn files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let Ok(buckets) = fs::read_dir(&self.root) else {
            return files;
        };
        let is_bucket = |name: &std::ffi::OsStr| {
            name.len() == 2 && name.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
        };
        for bucket in buckets.flatten().filter(|b| is_bucket(&b.file_name())) {
            if let Ok(entries) = fs::read_dir(bucket.path()) {
                files.extend(entries.flatten().map(|e| e.path()).filter(|p| p.is_file()));
            }
        }
        files
    }
}

/// Records that a cached file was just used (its modification time: the content of
/// a cache entry never changes).
fn touch(path: &Path) {
    if let Ok(file) = fs::File::options().append(true).open(path) {
        let _ = file.set_modified(std::time::SystemTime::now());
    }
}

/// When a cached file was last used.
fn last_use(path: &Path) -> std::time::SystemTime {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(std::time::UNIX_EPOCH)
}

#[cfg(all(test, target_os = "linux"))]
mod full;
#[cfg(test)]
mod tests {
    use ferro_testkit::{TempDir, sha256};

    use super::*;

    #[test]
    fn stores_serves_and_clears_artifacts() {
        let dir = TempDir::new("cache");
        let cache = ArtifactCache::new(dir.path().join("cache"));
        let digest = Sha256Hex::parse(&sha256(b"artifact")).unwrap();
        assert_eq!(cache.lookup(&digest), None);
        assert_eq!(cache.usage(), Usage::default());

        let file = dir.path().join("download");
        fs::write(&file, "artifact").unwrap();
        let stored = cache.store(&file, &digest).unwrap();
        assert!(file.exists(), "the original stays where it is");
        assert_eq!(cache.lookup(&digest), Some(stored.clone()));
        assert_eq!(cache.usage(), Usage { files: 1, bytes: 8 });

        assert_eq!(cache.clear().unwrap(), Usage { files: 1, bytes: 8 });
        assert_eq!(cache.lookup(&digest), None);
        assert_eq!(cache.clear().unwrap(), Usage::default());
    }

    #[test]
    fn a_copy_that_was_cut_short_goes_away() {
        let dir = TempDir::new("cache-cut");
        let cache = ArtifactCache::new(dir.path().join("cache"));
        let file = dir.path().join("download");
        fs::write(&file, "artifact").unwrap();
        let digest = Sha256Hex::parse(&sha256(b"artifact")).unwrap();
        let stored = cache.store(&file, &digest).unwrap();
        let (cut, now) = (
            stored.with_extension("tmp-1"),
            stored.with_extension("tmp-2"),
        );
        for path in [&cut, &now, &stored] {
            fs::write(path, "artifact").unwrap();
        }
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 24 * 3600);
        for path in [&cut, &stored] {
            fs::File::open(path).unwrap().set_modified(old).unwrap();
        }
        assert_eq!(
            cache.trim(u64::MAX, &[]).unwrap(),
            Usage { files: 1, bytes: 8 }
        );
        // Someone may still be writing the other one.
        assert!(!cut.exists() && now.exists() && stored.exists());
    }

    #[test]
    fn entries_are_listed_and_removed_one_by_one() {
        let dir = TempDir::new("cache-entries");
        let cache = ArtifactCache::new(dir.path().join("cache"));
        let file = dir.path().join("download");
        let mut digests = Vec::new();
        for content in ["first", "second"] {
            fs::write(&file, content).unwrap();
            let digest = Sha256Hex::parse(&sha256(content.as_bytes())).unwrap();
            cache.store(&file, &digest).unwrap();
            digests.push(digest);
        }
        // Something that is not an artifact is not listed.
        fs::write(cache.root.join("stray"), "x").unwrap();
        // Nor counted, as nothing makes room of it; but `clear` removes it.
        let answers = cache.root.join("advisories");
        fs::create_dir_all(&answers).unwrap();
        fs::write(answers.join("answer.json"), "a long answer").unwrap();
        assert_eq!(
            cache.usage(),
            Usage {
                files: 2,
                bytes: 11
            }
        );
        let entries = cache.entries();
        assert_eq!(entries.len(), 2);
        assert!(
            entries
                .iter()
                .any(|(d, _, size)| d == &digests[1] && *size == 6)
        );
        assert_eq!(cache.remove(&digests[0]).unwrap(), 5);
        assert_eq!(cache.remove(&digests[0]).unwrap(), 0);
        assert_eq!(cache.entries().len(), 1);
        cache.clear().unwrap();
        assert!(!answers.exists());
    }

    #[test]
    fn the_least_recently_used_artifacts_go_first_and_kept_ones_stay() {
        let dir = TempDir::new("cache-trim");
        let cache = ArtifactCache::new(dir.path().join("cache"));
        let file = dir.path().join("download");
        let mut digests = Vec::new();
        // Four artifacts of 100 bytes, used an hour apart: a is the oldest.
        for (age, content) in [(4, "a"), (3, "b"), (2, "c"), (1, "d")] {
            fs::write(&file, content.repeat(100)).unwrap();
            let digest = Sha256Hex::parse(&sha256(content.repeat(100).as_bytes())).unwrap();
            let stored = cache.store(&file, &digest).unwrap();
            let when = std::time::SystemTime::now() - std::time::Duration::from_secs(age * 3600);
            fs::File::options()
                .append(true)
                .open(&stored)
                .unwrap()
                .set_modified(when)
                .unwrap();
            digests.push(digest);
        }
        let [a, b, c, d] = [0, 1, 2, 3].map(|i| digests[i].clone());
        // Under the limit: nothing goes.
        assert_eq!(cache.trim(400, &[]).unwrap(), Usage::default());
        // b is used again: it becomes the most recent.
        assert!(cache.lookup(&b).is_some());
        // a is kept whatever its age; c, then d are the least recently used.
        let removed = cache.trim(200, std::slice::from_ref(&a)).unwrap();
        assert_eq!(
            removed,
            Usage {
                files: 2,
                bytes: 200
            }
        );
        assert!(cache.lookup(&a).is_some() && cache.lookup(&b).is_some());
        assert!(cache.lookup(&c).is_none() && cache.lookup(&d).is_none());
        // What is kept stays even above the limit.
        let removed = cache.trim(0, &[a.clone(), b.clone()]).unwrap();
        assert_eq!(removed, Usage::default());
        assert_eq!(
            cache.usage(),
            Usage {
                files: 2,
                bytes: 200
            }
        );
    }

    #[test]
    fn a_damaged_entry_is_discarded_not_served() {
        let dir = TempDir::new("cache-damaged");
        let cache = ArtifactCache::new(dir.path().join("cache"));
        let digest = Sha256Hex::parse(&sha256(b"artifact")).unwrap();
        let file = dir.path().join("download");
        fs::write(&file, "artifact").unwrap();
        let stored = cache.store(&file, &digest).unwrap();
        fs::write(&stored, "tampered").unwrap();
        assert_eq!(cache.lookup(&digest), None);
        assert!(!stored.exists());
    }
}
