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

    /// `<root>/<first two characters>/<digest>`.
    fn path(&self, digest: &Sha256Hex) -> PathBuf {
        self.root.join(&digest.as_str()[..2]).join(digest.as_str())
    }

    /// The cached file with that digest, if there is an intact one.
    pub fn lookup(&self, digest: &Sha256Hex) -> Option<PathBuf> {
        let path = self.path(digest);
        if !path.is_file() {
            return None;
        }
        match verify_file(&path, digest) {
            Ok(()) => Some(path),
            Err(problem) => {
                tracing::warn!("discarding a damaged cache entry: {problem}");
                let _ = fs::remove_file(&path);
                None
            }
        }
    }

    /// Keeps a copy of `file`, whose digest the caller has verified.
    pub fn store(&self, file: &Path, digest: &Sha256Hex) -> Result<PathBuf, CacheError> {
        let path = self.path(digest);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| error(parent, e))?;
        }
        // Copied under another name first: a cache entry is always a whole file.
        let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
        fs::copy(file, &temporary).map_err(|e| error(&temporary, e))?;
        fs::rename(&temporary, &path).map_err(|e| error(&path, e))?;
        Ok(path)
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

    fn files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let Ok(buckets) = fs::read_dir(&self.root) else {
            return files;
        };
        for bucket in buckets.flatten() {
            if let Ok(entries) = fs::read_dir(bucket.path()) {
                files.extend(entries.flatten().map(|e| e.path()).filter(|p| p.is_file()));
            }
        }
        files
    }
}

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
