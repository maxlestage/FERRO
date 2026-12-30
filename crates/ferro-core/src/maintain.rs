//! Keeping an installation in shape: searching the registries, finding and applying
//! upgrades, pins, removing what is no longer needed, and cleaning up files.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use ferro_cache::{ArtifactCache, Usage};
use ferro_db::{Cloned, Database};
use ferro_installer::InstallError;
use ferro_model::{
    InstalledPackage, PackageName, PackageSpec, TransactionStatus, Version, parse_version,
};
use ferro_registry::{Found, RegistryError, Withdrawal};
use ferro_security::Sha256Hex;
use serde::Serialize;

use crate::ended::Ended;
use crate::{Error, Ferro, Retirement};

/// How many of the last operations the cache keeps what a rollback needs for.
pub(crate) const ROLLBACK_DEPTH: u32 = 20;

/// A package of a registry, and its installed version if it is installed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SearchResult {
    pub found: Found,
    pub installed: Option<String>,
    /// Its project is archived, or is not found any more.
    pub retired: Option<Retirement>,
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
    /// Why the installed version must not stay: its registry withdrew it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub withdrawn: Option<Withdrawal>,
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

/// What `ferro autoremove` removes (or would remove), and what it leaves.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Autoremove {
    pub removed: Vec<InstalledPackage>,
    pub left: Vec<Left>,
}

/// A dependency nothing needs any more, that stays.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Left {
    pub name: String,
    pub version: String,
    pub reason: String,
    /// It was to be removed, and could not be.
    pub failed: bool,
}

impl Left {
    fn new(package: &InstalledPackage, reason: String) -> Left {
        Left {
            name: package.name.clone(),
            version: package.version.clone(),
            reason,
            failed: false,
        }
    }
}

pub(crate) fn kept_versions(name: &str, versions: Vec<String>) -> Error {
    Error::KeptVersions {
        name: name.to_owned(),
        versions,
    }
}

/// An artifact of the cache, and the installed package it belongs to.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct CacheEntry {
    pub sha256: String,
    pub bytes: u64,
    pub package: Option<String>,
}

/// The artifacts the cache keeps, each with the package that needs it.
#[derive(Debug)]
pub(crate) struct Kept {
    digests: Vec<(Sha256Hex, String)>,
    /// What an environment needs is not known: everything stays.
    unread: bool,
}

impl Kept {
    pub(crate) fn lets_go(&self, digest: &Sha256Hex) -> bool {
        !self.unread && !self.digests.iter().any(|(kept, _)| kept == digest)
    }
}

impl Ferro {
    // ----- Search ------------------------------------------------------------------------

    /// The packages of every registry matching `query` (and `category`).
    pub fn search(&self, query: &str, category: Option<&str>) -> Result<Vec<SearchResult>, Error> {
        let mut ended = Ended::new(self);
        self.registries
            .search(query, category)
            .into_iter()
            .map(|found| {
                let installed = self
                    .db
                    .installed(&found.formula.package.name)?
                    .map(|package| package.version);
                Ok(SearchResult {
                    retired: ended.of(&found.registry, &found.formula),
                    found,
                    installed,
                })
            })
            .collect()
    }

    // ----- Upgrades ----------------------------------------------------------------------

    /// The newest formula of an installed package, from the registry it came from; `None`
    /// when that one is gone or offers it no more, and for a formula file.
    pub(crate) fn newest(
        &self,
        package: &InstalledPackage,
    ) -> Result<Option<(Found, Version)>, Error> {
        let known = self
            .registries
            .registries()
            .iter()
            .any(|(name, _)| *name == package.registry);
        if !known || package.registry == "file" {
            return Ok(None);
        }
        let spec = PackageSpec {
            registry: Some(package.registry.clone()),
            name: PackageName::new(&package.name)?,
            version: None,
        };
        match self.registries.find(&spec) {
            Ok(found) => {
                let version = parse_version(&found.formula.package.version)?;
                Ok(Some((found, version)))
            }
            Err(RegistryError::NotFound { .. } | RegistryError::Withdrawn { .. }) => Ok(None),
            Err(other) => Err(other.into()),
        }
    }

    /// The installed packages that have a newer version. A [withdrawn](Self::withdrawn)
    /// one that has none is not among them.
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
                    withdrawn: self.withdrawal_of(&package).cloned(),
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
    /// that can be removed (what needed another comes before it), and those that stay all
    /// the same: pinned, or with versions kept side by side.
    pub fn plan_autoremove(&self) -> Result<Autoremove, Error> {
        let mut remaining = self.db.all_installed()?;
        let mut kept: BTreeMap<String, Vec<InstalledPackage>> = BTreeMap::new();
        for package in self.db.all_kept()? {
            kept.entry(package.name.clone()).or_default().push(package);
        }
        // What a version kept side by side needs is needed.
        let beside: Vec<String> = kept
            .values()
            .flatten()
            .flat_map(|p| p.dependencies.iter().cloned())
            .collect();
        let mut plan = Autoremove::default();
        loop {
            let needed: HashSet<String> = remaining
                .iter()
                .flat_map(|p| p.dependencies.iter())
                .chain(&beside)
                .cloned()
                .collect();
            let mut unused = Vec::new();
            plan.left.clear();
            for package in &remaining {
                let name = &package.name;
                if package.explicit || needed.contains(name) {
                    continue;
                }
                let reason = match (self.db.pinned(name)?, kept.get(name)) {
                    (Some(_), _) => format!("it is pinned: `ferro unpin {name}` first"),
                    (None, Some(kept)) => {
                        let versions = kept.iter().map(|p| p.version.clone()).collect();
                        kept_versions(name, versions).to_string()
                    }
                    (None, None) => {
                        unused.push(name.clone());
                        continue;
                    }
                };
                plan.left.push(Left::new(package, reason));
            }
            if unused.is_empty() {
                return Ok(plan);
            }
            let (gone, stay): (Vec<_>, Vec<_>) = remaining
                .into_iter()
                .partition(|p| unused.contains(&p.name));
            plan.removed.extend(gone);
            remaining = stay;
        }
    }

    /// Removes what [`plan_autoremove`](Self::plan_autoremove) finds. One that cannot be
    /// removed stays, with the reason, and the others go all the same.
    pub fn autoremove(&mut self) -> Result<Autoremove, Error> {
        self.autoremove_of(None)
    }

    /// The same, of these alone.
    pub(crate) fn autoremove_of(&mut self, names: Option<&[&str]>) -> Result<Autoremove, Error> {
        let plan = self.plan_autoremove()?;
        if plan.removed.is_empty() {
            return Ok(plan);
        }
        self.lock()?;
        // Again: another command may have ended just before.
        let mut plan = self.plan_autoremove()?;
        let wanted = |name: &str| names.is_none_or(|names| names.contains(&name));
        let removed = std::mem::take(&mut plan.removed);
        for package in removed.into_iter().filter(|p| wanted(&p.name)) {
            match self.uninstall(&package.name, false) {
                Ok(package) => plan.removed.push(package),
                Err(error) => plan.left.push(Left {
                    failed: true,
                    ..Left::new(&package, error.to_string())
                }),
            }
        }
        Ok(plan)
    }

    // ----- Files -------------------------------------------------------------------------

    /// Removes what is left of interrupted operations (staging directories, partial
    /// downloads), closes them in the history, and the cached artifacts no installed
    /// package uses (`all`: every cached artifact). Nothing changes with `dry_run`. What
    /// cannot be removed is an error, given at the end: the rest is removed all the same.
    pub fn cleanup(&mut self, all: bool, dry_run: bool) -> Result<Cleanup, Error> {
        // Holding the lock, no other FERRO has an operation running: whatever is in
        // tmp/ belongs to an operation that died.
        if dry_run {
            self.hold_to_look()?;
        } else {
            self.lock_to_clean()?;
        }
        let mut report = Cleanup::default();
        let mut failed = None;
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
                let bytes = size_of(&path);
                if !dry_run {
                    ferro_platform::make_removable(&path);
                    if let Err(error) = remove(&path) {
                        failed.get_or_insert(error);
                        continue;
                    }
                }
                report.bytes += bytes;
                *counter += 1;
            }
        }
        let cache = ArtifactCache::new(self.paths.cache());
        let kept = self.kept_digests()?;
        for (digest, _, bytes) in cache.entries() {
            if all || kept.lets_go(&digest) {
                if !dry_run && let Err(error) = cache.remove(&digest) {
                    failed.get_or_insert(error.into());
                    continue;
                }
                report.cache_files += 1;
                report.bytes += bytes;
            }
        }
        report.bytes += self.let_go_attestations(dry_run, |digest| all || kept.lets_go(digest));
        // Last: on a full disk, there is only room for it once something is removed.
        if dry_run {
            report.interrupted = self.db.interrupted()?.len() as u64;
            return Ok(report);
        }
        self.db.catch_up();
        report.interrupted = std::mem::take(&mut self.recovered);
        match self.db.close_interrupted(&self.open) {
            Ok(closed) => report.interrupted += closed as u64,
            Err(error) => tracing::warn!("the history could not be written: {error}"),
        }
        report.waiting = self.db.interrupted()?.len() as u64;
        failed.map_or(Ok(report), Err)
    }

    /// The artifacts the cache, which every environment shares, keeps whatever its size:
    /// what [`needed_digests`](Self::needed_digests) finds in each of them.
    pub(crate) fn kept_digests(&self) -> Result<Kept, Error> {
        let mut digests = self.needed_digests(&self.db)?;
        digests.extend(self.brew_archives(&self.paths.root));
        digests.extend(self.brew_rollback_files(&self.paths.root, &self.db)?);
        let mut unread = false;
        for other in self.paths.environments() {
            let file = other.db_file();
            if other.root == self.paths.root || !file.exists() {
                continue;
            }
            let needed = Database::open(&file).map_err(Error::from);
            let needed = needed.and_then(|db| {
                let mut needed = self.needed_digests(&db)?;
                needed.extend(self.brew_rollback_files(&other.root, &db)?);
                Ok(needed)
            });
            match needed {
                Ok(needed) => {
                    let name = other.profile.as_deref().unwrap_or("default");
                    let of = |(digest, label)| (digest, format!("{label}, in {name}"));
                    let theirs = self.brew_archives(&other.root);
                    digests.extend(needed.into_iter().chain(theirs).map(of));
                }
                Err(error) => {
                    unread = true;
                    tracing::warn!(
                        "the cache keeps everything, as what the environment in {} needs could not be read: {error}",
                        other.root.display()
                    );
                }
            }
        }
        Ok(Kept { digests, unread })
    }

    /// The artifacts of the packages of an environment, and those `ferro rollback` would
    /// install again to undo one of its last operations (the version an installation
    /// replaced, a removed package).
    fn needed_digests(&self, db: &Database) -> Result<Vec<(Sha256Hex, String)>, Error> {
        let mut kept: Vec<(Sha256Hex, String)> = db
            .all_installed()?
            .into_iter()
            .chain(db.all_kept()?)
            .filter_map(|p| {
                let label = format!("{} {}", p.name, p.version);
                Some((Sha256Hex::parse(&p.sha256).ok()?, label))
            })
            .collect();
        for record in db.history(ROLLBACK_DEPTH)? {
            if record.status != TransactionStatus::Committed || record.reverted_by.is_some() {
                continue;
            }
            let Some(snapshot) = db.snapshot(record.id)? else {
                continue;
            };
            let state = if record.action == "uninstall" {
                Some(snapshot.package)
            } else {
                snapshot.previous
            };
            let Some(formula) = state
                .and_then(|state| state.formula)
                .and_then(|text| ferro_formula::parse_kept(&text, &record.package).ok())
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
        let kept = self.kept_digests()?;
        if kept.unread {
            return Ok(Usage::default());
        }
        let keep: Vec<Sha256Hex> = kept.digests.into_iter().map(|(d, _)| d).collect();
        let cache = ArtifactCache::new(self.paths.cache());
        let removed = cache.trim(limit * 1024 * 1024, &keep)?;
        self.let_go_attestations(false, |digest| !cache.has(digest) && !keep.contains(digest));
        if removed.files > 0 {
            tracing::info!(
                "cache above {limit} MB: {} unused artifact(s) removed, {} bytes freed",
                removed.files,
                removed.bytes
            );
        }
        Ok(removed)
    }

    /// Removes the build attestations kept for artifacts that `lets_go`: each is one small
    /// file, asked for again if it is ever needed. Returns their size.
    fn let_go_attestations(&self, dry_run: bool, lets_go: impl Fn(&Sha256Hex) -> bool) -> u64 {
        let directory = self.paths.cache().join("attestations");
        let mut bytes = 0;
        for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let digest = (name.to_str()).and_then(|name| name.strip_suffix(".json"));
            let Some(Ok(digest)) = digest.map(Sha256Hex::parse) else {
                continue;
            };
            let size = entry.metadata().map_or(0, |meta| meta.len());
            if lets_go(&digest) && (dry_run || fs::remove_file(entry.path()).is_ok()) {
                bytes += size;
            }
        }
        bytes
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
                    .digests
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
        self.lock_to_clean()?;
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
