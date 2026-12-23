//! Keeping an installation in shape: searching the registries, finding and applying
//! upgrades, pins, removing what is no longer needed, and cleaning up files.

use std::fs;
use std::path::Path;

use ferro_cache::{ArtifactCache, Usage};
use ferro_db::Cloned;
use ferro_installer::InstallError;
use ferro_model::{
    InstalledPackage, PackageName, PackageSpec, TransactionStatus, Version, parse_version,
};
use ferro_registry::Found;
use ferro_security::Sha256Hex;
use serde::Serialize;

use crate::{Error, Ferro};

/// How many of the last operations the cache keeps what a rollback needs for.
const ROLLBACK_DEPTH: u32 = 20;

/// A package of a registry, and its installed version if it is installed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SearchResult {
    pub found: Found,
    pub installed: Option<String>,
}

/// An installed package with a newer version available.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Outdated {
    pub name: String,
    pub installed: String,
    pub available: String,
    pub registry: String,
    /// The version it is pinned at: `ferro upgrade` leaves it alone.
    pub pinned: Option<String>,
    /// The major version changes: the upgrade may not be compatible.
    pub major: bool,
}

/// What `ferro cleanup` removed (or would remove).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Cleanup {
    /// Staging directories left by interrupted operations.
    pub leftovers: u64,
    /// Downloads that never finished.
    pub partial_downloads: u64,
    /// Cached artifacts removed.
    pub cache_files: u64,
    /// Interrupted operations closed in the history.
    pub interrupted: u64,
    /// Those that could not be put right or closed yet, and that the next command tries
    /// again.
    pub waiting: u64,
    /// Space freed, in bytes.
    pub bytes: u64,
}

/// An artifact of the cache, and the installed package it belongs to.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct CacheEntry {
    pub sha256: String,
    pub bytes: u64,
    pub package: Option<String>,
}

impl Ferro {
    // ----- Search ------------------------------------------------------------------------

    /// The packages of every registry matching `query` (and `category`).
    pub fn search(&self, query: &str, category: Option<&str>) -> Result<Vec<SearchResult>, Error> {
        self.registries
            .search(query, category)
            .into_iter()
            .map(|found| {
                let installed = self
                    .db
                    .installed(&found.formula.package.name)?
                    .map(|package| package.version);
                Ok(SearchResult { found, installed })
            })
            .collect()
    }

    // ----- Upgrades ----------------------------------------------------------------------

    /// The newest formula of an installed package, from the registry it came from
    /// (any registry, when that one is gone); `None` for a formula file.
    pub(crate) fn newest(
        &self,
        package: &InstalledPackage,
    ) -> Result<Option<(Found, Version)>, Error> {
        let known = self
            .registries
            .registries()
            .iter()
            .any(|(name, _)| *name == package.registry);
        if package.registry == "file" {
            return Ok(None);
        }
        let spec = PackageSpec {
            registry: known.then(|| package.registry.clone()),
            name: PackageName::new(&package.name)?,
            version: None,
        };
        match self.registries.find(&spec) {
            Ok(found) => {
                let version = parse_version(&found.formula.package.version)?;
                Ok(Some((found, version)))
            }
            Err(ferro_registry::RegistryError::NotFound { .. }) => Ok(None),
            Err(other) => Err(other.into()),
        }
    }

    /// The installed packages that have a newer version.
    pub fn outdated(&self) -> Result<Vec<Outdated>, Error> {
        let mut outdated = Vec::new();
        for package in self.db.all_installed()? {
            let Ok(installed) = parse_version(&package.version) else {
                continue;
            };
            let Some((found, available)) = self.newest(&package)? else {
                continue;
            };
            if available > installed {
                outdated.push(Outdated {
                    pinned: self.db.pinned(&package.name)?,
                    major: available.major > installed.major,
                    name: package.name,
                    installed: package.version,
                    available: found.formula.package.version,
                    registry: found.registry,
                });
            }
        }
        Ok(outdated)
    }

    // ----- Pins --------------------------------------------------------------------------

    /// Holds an installed package at its version (`node`, or `node@22` to check that
    /// the installed version is a 22.x.y). Returns its name and version.
    pub fn pin(&mut self, spec: &str) -> Result<(String, String), Error> {
        self.lock()?;
        let spec = PackageSpec::parse(spec)?;
        let name = spec.name.as_str();
        let package = self
            .db
            .installed(name)?
            .ok_or_else(|| InstallError::NotInstalled {
                name: name.to_owned(),
            })?;
        if let Some(wanted) = spec.version {
            let matches = parse_version(&package.version).is_ok_and(|v| wanted.matches(&v));
            if !matches {
                return Err(Error::PinMismatch {
                    name: name.to_owned(),
                    installed: package.version,
                    wanted: wanted.to_string(),
                });
            }
        }
        self.db.pin(name, &package.version)?;
        Ok((package.name, package.version))
    }

    /// Releases a pin; `false` when the package was not pinned.
    pub fn unpin(&mut self, name: &str) -> Result<bool, Error> {
        self.lock()?;
        let name = PackageName::new(name)?;
        Ok(self.db.unpin(name.as_str())?)
    }

    /// Every pin: name, version and when.
    pub fn pins(&self) -> Result<Vec<(String, String, i64)>, Error> {
        Ok(self.db.pins()?)
    }

    // ----- Removing what is not needed ---------------------------------------------------

    /// The packages installed as dependencies that nothing needs any more, in an order
    /// that can be removed (what needed another comes before it). Pinned ones stay.
    pub fn plan_autoremove(&self) -> Result<Vec<InstalledPackage>, Error> {
        let mut remaining = self.db.all_installed()?;
        let mut removed = Vec::new();
        loop {
            let needed: std::collections::HashSet<String> = remaining
                .iter()
                .flat_map(|p| p.dependencies.iter().cloned())
                .collect();
            let mut unused = Vec::new();
            for package in &remaining {
                if !package.explicit
                    && !needed.contains(&package.name)
                    && self.db.pinned(&package.name)?.is_none()
                {
                    unused.push(package.name.clone());
                }
            }
            if unused.is_empty() {
                return Ok(removed);
            }
            let (gone, kept): (Vec<_>, Vec<_>) = remaining
                .into_iter()
                .partition(|p| unused.contains(&p.name));
            removed.extend(gone);
            remaining = kept;
        }
    }

    /// Removes what [`plan_autoremove`](Self::plan_autoremove) finds.
    pub fn autoremove(&mut self) -> Result<Vec<InstalledPackage>, Error> {
        let plan = self.plan_autoremove()?;
        let mut removed = Vec::new();
        for package in plan {
            removed.push(self.uninstall(&package.name, false)?);
        }
        Ok(removed)
    }

    // ----- Files -------------------------------------------------------------------------

    /// Removes what is left of interrupted operations (staging directories, partial
    /// downloads), closes them in the history, and the cached artifacts no installed
    /// package uses (`all`: every cached artifact). Nothing changes with `dry_run`.
    pub fn cleanup(&mut self, all: bool, dry_run: bool) -> Result<Cleanup, Error> {
        // Holding the lock, no other FERRO has an operation running: whatever is in
        // tmp/ belongs to an operation that died.
        if dry_run {
            self.hold()?;
        } else {
            self.lock()?;
        }
        let mut report = Cleanup::default();
        for (dir, counter) in [
            (self.paths.tmp(), &mut report.leftovers),
            (self.paths.downloads(), &mut report.partial_downloads),
        ] {
            for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                // What an operation still to be put right left is not a leftover: it may
                // be the only copy.
                let name = entry.file_name();
                if (self.open.iter()).any(|id| is_of(&name.to_string_lossy(), *id))
                    || ferro_installer::is_displaced(&path)
                {
                    continue;
                }
                report.bytes += size_of(&path);
                *counter += 1;
                if !dry_run {
                    remove(&path)?;
                }
            }
        }
        let cache = ArtifactCache::new(self.paths.cache());
        let kept = self.kept_digests()?;
        for (digest, _, bytes) in cache.entries() {
            if all || !kept.iter().any(|(d, _)| *d == digest) {
                report.cache_files += 1;
                report.bytes += bytes;
                if !dry_run {
                    cache.remove(&digest)?;
                }
            }
        }
        // Last: on a full disk, there is only room for it once something is removed.
        if dry_run {
            report.interrupted = self.db.interrupted()?.len() as u64;
            return Ok(report);
        }
        report.interrupted = std::mem::take(&mut self.recovered);
        match self.db.close_interrupted(&self.open) {
            Ok(closed) => report.interrupted += closed as u64,
            Err(error) => tracing::warn!("the history could not be written: {error}"),
        }
        report.waiting = self.db.interrupted()?.len() as u64;
        Ok(report)
    }

    /// The artifacts the cache keeps whatever its size: those of the installed
    /// packages (Homebrew's too), and those `ferro rollback` would install again to undo one of the
    /// last operations (the version an installation replaced, a removed package).
    pub(crate) fn kept_digests(&self) -> Result<Vec<(Sha256Hex, String)>, Error> {
        let mut kept: Vec<(Sha256Hex, String)> = self
            .db
            .all_installed()?
            .into_iter()
            .chain(self.db.all_kept()?)
            .filter_map(|p| {
                let label = format!("{} {}", p.name, p.version);
                Some((Sha256Hex::parse(&p.sha256).ok()?, label))
            })
            .chain(self.brew_archives())
            .collect();
        for record in self.db.history(ROLLBACK_DEPTH)? {
            if record.status != TransactionStatus::Committed || record.reverted_by.is_some() {
                continue;
            }
            let Some(snapshot) = self.db.snapshot(record.id)? else {
                continue;
            };
            let state = if record.action == "uninstall" {
                Some(snapshot.package)
            } else {
                snapshot.previous
            };
            let Some(formula) = state
                .and_then(|state| state.formula)
                .and_then(|text| ferro_formula::parse(&text, &record.package).ok())
            else {
                continue;
            };
            let label = format!(
                "{} {} (rollback)",
                formula.package.name, formula.package.version
            );
            let binary = formula.binary_for(self.platform).map(|b| b.sha256.clone());
            let source = formula.source.as_ref().and_then(|s| s.sha256.clone());
            for digest in binary.into_iter().chain(source) {
                if let Ok(digest) = Sha256Hex::parse(&digest)
                    && !kept.iter().any(|(d, _)| *d == digest)
                {
                    kept.push((digest, label.clone()));
                }
            }
        }
        Ok(kept)
    }

    /// Brings the cache back under `cache.max_size_mb`: the artifacts nothing keeps
    /// go, least recently used first. Returns what was removed.
    pub(crate) fn trim_cache(&self) -> Result<Usage, Error> {
        let limit = self.config.cache.max_size_mb;
        if limit == 0 || !self.config.cache.enabled {
            return Ok(Usage::default());
        }
        let keep: Vec<Sha256Hex> = self.kept_digests()?.into_iter().map(|(d, _)| d).collect();
        let removed = ArtifactCache::new(self.paths.cache()).trim(limit * 1024 * 1024, &keep)?;
        if removed.files > 0 {
            tracing::info!(
                "cache above {limit} MB: {} unused artifact(s) removed, {} bytes freed",
                removed.files,
                removed.bytes
            );
        }
        Ok(removed)
    }

    /// The cached artifacts, with the package each belongs to: an installed one, or
    /// a version a rollback would install again.
    pub fn cache_entries(&self) -> Result<Vec<CacheEntry>, Error> {
        let kept = self.kept_digests()?;
        Ok(ArtifactCache::new(self.paths.cache())
            .entries()
            .into_iter()
            .map(|(digest, _, bytes)| CacheEntry {
                package: kept
                    .iter()
                    .find(|(d, _)| *d == digest)
                    .map(|(_, label)| label.clone()),
                sha256: digest.as_str().to_owned(),
                bytes,
            })
            .collect())
    }

    pub fn cache_usage(&self) -> Usage {
        ArtifactCache::new(self.paths.cache()).usage()
    }

    /// What was cloned from files already on the disk, instead of written, when the
    /// packages of FERRO installed here were. Whether the disk still has it only once is
    /// not known: the other copy may be gone, or changed since.
    pub fn cloned(&self) -> Result<Cloned, Error> {
        Ok(self.db.cloned()?)
    }

    /// Empties the cache; returns what was freed.
    pub fn cache_clear(&mut self) -> Result<Usage, Error> {
        self.lock()?;
        Ok(ArtifactCache::new(self.paths.cache()).clear()?)
    }
}

/// The size of a file, or of everything under a directory.
pub(crate) fn size_of(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| size_of(&entry.path()))
            .sum(),
        Ok(meta) => meta.len(),
        Err(_) => 0,
    }
}

pub(crate) fn remove(path: &Path) -> Result<(), Error> {
    let result = if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    result.map_err(|source| Error::Io {
        action: "remove",
        path: path.display().to_string(),
        source,
    })
}

/// Whether something in `tmp/` is of the operation `id`.
fn is_of(name: &str, id: i64) -> bool {
    let rest = name.strip_prefix(&format!("txn-{id}"));
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
}
