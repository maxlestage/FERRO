//! Keeping an installation in shape: searching the registries, finding and applying
//! upgrades, pins, removing what is no longer needed, and cleaning up files.

use std::fs;
use std::path::Path;

use ferro_cache::{ArtifactCache, Usage};
use ferro_installer::InstallError;
use ferro_model::{InstalledPackage, PackageName, PackageSpec, Version, parse_version};
use ferro_registry::Found;
use ferro_security::Sha256Hex;
use serde::Serialize;

use crate::{Error, Ferro, InstallOptions, Plan, PlanStep};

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
    fn newest(&self, package: &InstalledPackage) -> Result<Option<(Found, Version)>, Error> {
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

    /// What upgrading `names` means (every installed package when empty): the newer
    /// versions, and the new dependencies they need first. Pinned packages are held.
    pub fn plan_upgrade(&self, names: &[String]) -> Result<Plan, Error> {
        let mut plan = Plan {
            upgrade: true,
            ..Plan::default()
        };
        let packages = if names.is_empty() {
            self.db.all_installed()?
        } else {
            names
                .iter()
                .map(|name| {
                    let name = PackageName::new(name)?;
                    self.db.installed(name.as_str())?.ok_or_else(|| {
                        InstallError::NotInstalled {
                            name: name.as_str().to_owned(),
                        }
                        .into()
                    })
                })
                .collect::<Result<Vec<_>, Error>>()?
        };
        for package in packages {
            let Ok(installed) = parse_version(&package.version) else {
                continue;
            };
            let newer = self
                .newest(&package)?
                .filter(|(_, available)| *available > installed);
            let Some((found, _)) = newer else {
                plan.up_to_date.push(package.name);
                continue;
            };
            if let Some(pinned) = self.db.pinned(&package.name)? {
                plan.held.push((package.name, pinned));
                continue;
            }
            // The new version may need packages the old one did not.
            for dependency in &found.formula.dependencies.packages {
                if self.db.installed(dependency)?.is_some()
                    || plan
                        .steps
                        .iter()
                        .any(|s| &s.formula.package.name == dependency)
                {
                    continue;
                }
                let spec = PackageSpec::parse(dependency)?;
                let needed = self
                    .registries
                    .find(&spec)
                    .map_err(|_| Error::MissingDependency {
                        name: package.name.clone(),
                        dependency: dependency.clone(),
                    })?;
                let mut chain = vec![package.name.clone()];
                self.visit(
                    needed.formula,
                    needed.registry,
                    false,
                    InstallOptions::default(),
                    &mut plan,
                    &mut chain,
                )?;
            }
            plan.steps.push(PlanStep {
                formula: found.formula,
                registry: found.registry,
                explicit: package.explicit,
                replaces: Some(package.version),
            });
        }
        Ok(plan)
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
        self.lock()?;
        let mut report = Cleanup::default();
        for (dir, counter) in [
            (self.paths.tmp(), &mut report.leftovers),
            (self.paths.downloads(), &mut report.partial_downloads),
        ] {
            for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                report.bytes += size_of(&path);
                *counter += 1;
                if !dry_run {
                    remove(&path)?;
                }
            }
        }
        report.interrupted = if dry_run {
            self.db.interrupted()?.len() as u64
        } else {
            self.db.close_interrupted()? as u64
        };
        let cache = ArtifactCache::new(self.paths.cache());
        let used = self.used_digests()?;
        for (digest, _, bytes) in cache.entries() {
            if all || !used.contains(&digest) {
                report.cache_files += 1;
                report.bytes += bytes;
                if !dry_run {
                    cache.remove(&digest)?;
                }
            }
        }
        Ok(report)
    }

    /// The digests of the artifacts of the installed packages.
    fn used_digests(&self) -> Result<Vec<Sha256Hex>, Error> {
        Ok(self
            .db
            .all_installed()?
            .into_iter()
            .filter_map(|p| Sha256Hex::parse(&p.sha256).ok())
            .collect())
    }

    /// The cached artifacts, with the installed package each belongs to.
    pub fn cache_entries(&self) -> Result<Vec<CacheEntry>, Error> {
        let installed = self.db.all_installed()?;
        Ok(ArtifactCache::new(self.paths.cache())
            .entries()
            .into_iter()
            .map(|(digest, _, bytes)| CacheEntry {
                package: installed
                    .iter()
                    .find(|p| p.sha256 == digest.as_str())
                    .map(|p| format!("{} {}", p.name, p.version)),
                sha256: digest.as_str().to_owned(),
                bytes,
            })
            .collect())
    }

    pub fn cache_usage(&self) -> Usage {
        ArtifactCache::new(self.paths.cache()).usage()
    }

    /// Empties the cache; returns what was freed.
    pub fn cache_clear(&mut self) -> Result<Usage, Error> {
        self.lock()?;
        Ok(ArtifactCache::new(self.paths.cache()).clear()?)
    }
}

/// The size of a file, or of everything under a directory.
fn size_of(path: &Path) -> u64 {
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

fn remove(path: &Path) -> Result<(), Error> {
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
