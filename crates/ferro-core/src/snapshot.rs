//! `ferro snapshot`: the whole software environment of a machine, written down to
//! be restored there or rebuilt elsewhere: the packages at their exact versions,
//! the registries they come from (with their keys), the pins, which packages were
//! asked for and which were built from source, the services that were running, the
//! machine and the FERRO that took it. A snapshot is a bundle with those extras:
//! `ferro bundle import` reads it too.

use std::fs;
use std::path::PathBuf;

use ferro_model::{PackageName, format_date};
use serde::Serialize;

use crate::{Bundle, Error, Ferro, Progress, Synced};

/// A saved snapshot.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct SnapshotInfo {
    pub name: String,
    pub path: PathBuf,
    pub created: String,
    pub platform: Option<String>,
    pub packages: usize,
    pub services: usize,
}

/// What a restoration did.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Restored {
    pub synced: Synced,
    /// Services started again, as they were running.
    pub services_started: Vec<String>,
    /// What deserves attention (another machine, a service that could not start).
    pub warnings: Vec<String>,
}

impl Ferro {
    fn snapshots_dir(&self) -> PathBuf {
        self.paths.root.join("snapshots")
    }

    fn snapshot_file(&self, name: &str) -> Result<PathBuf, Error> {
        let name = PackageName::new(name)?;
        Ok(self.snapshots_dir().join(format!("{}.toml", name.as_str())))
    }

    /// The environment as it is now, as a snapshot (not saved).
    pub fn snapshot_take(&self) -> Result<Bundle, Error> {
        let mut bundle = self.bundle_export()?;
        bundle.platform = Some(self.platform.to_string());
        bundle.ferro = Some(crate::VERSION.to_owned());
        bundle.services = self
            .services()
            .unwrap_or_default()
            .into_iter()
            .filter(|service| service.state == "running")
            .map(|service| service.package)
            .collect();
        Ok(bundle)
    }

    /// Takes a snapshot and saves it under `name` (by default `snapshot-<date>-<time>`),
    /// never over another one. Snapshots beyond `snapshots.keep` are not removed
    /// here: `ferro clean` does it, after asking.
    pub fn snapshot_create(&self, name: Option<&str>) -> Result<(String, PathBuf, Bundle), Error> {
        let name = match name {
            Some(name) => name.to_owned(),
            None => {
                let now = ferro_db::now();
                let seconds = now.rem_euclid(86_400);
                format!(
                    "snapshot-{}-{:02}{:02}{:02}",
                    format_date(now),
                    seconds / 3600,
                    seconds % 3600 / 60,
                    seconds % 60
                )
            }
        };
        let file = self.snapshot_file(&name)?;
        if file.exists() {
            return Err(Error::SnapshotExists(name));
        }
        let bundle = self.snapshot_take()?;
        let directory = self.snapshots_dir();
        fs::create_dir_all(&directory).map_err(|source| Error::Io {
            action: "create",
            path: directory.display().to_string(),
            source,
        })?;
        let text = bundle.to_toml().replacen(
            "# A FERRO bundle:",
            "# A FERRO snapshot (`ferro snapshot restore` brings it back). As a bundle:",
            1,
        );
        fs::write(&file, text).map_err(|source| Error::Io {
            action: "write",
            path: file.display().to_string(),
            source,
        })?;
        Ok((name, file, bundle))
    }

    /// The saved snapshots, the most recent first.
    pub fn snapshots(&self) -> Result<Vec<SnapshotInfo>, Error> {
        let mut snapshots = Vec::new();
        for entry in fs::read_dir(self.snapshots_dir())
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            let Some(name) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".toml"))
                .map(str::to_owned)
            else {
                continue;
            };
            let bundle = Bundle::load(&path)?;
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            snapshots.push((
                modified,
                SnapshotInfo {
                    name,
                    created: bundle.created.clone(),
                    platform: bundle.platform.clone(),
                    packages: bundle.packages.len(),
                    services: bundle.services.len(),
                    path,
                },
            ));
        }
        snapshots.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.name.cmp(&a.1.name)));
        Ok(snapshots.into_iter().map(|(_, info)| info).collect())
    }

    /// A saved snapshot by name, or a snapshot (or bundle) file.
    pub fn snapshot(&self, name_or_file: &str) -> Result<(PathBuf, Bundle), Error> {
        let path = if name_or_file.contains('/') || name_or_file.ends_with(".toml") {
            PathBuf::from(name_or_file)
        } else {
            let file = self.snapshot_file(name_or_file)?;
            if !file.is_file() {
                return Err(Error::UnknownSnapshot(name_or_file.to_owned()));
            }
            file
        };
        let bundle = Bundle::load(&path)?;
        Ok((path, bundle))
    }

    /// Forgets a saved snapshot (the installed packages stay).
    pub fn snapshot_remove(&self, name: &str) -> Result<PathBuf, Error> {
        let file = self.snapshot_file(name)?;
        if !file.is_file() {
            return Err(Error::UnknownSnapshot(name.to_owned()));
        }
        fs::remove_file(&file).map_err(|source| Error::Io {
            action: "remove",
            path: file.display().to_string(),
            source,
        })?;
        Ok(file)
    }

    /// The snapshots beyond the `snapshots.keep` most recent (none when it is 0).
    pub fn snapshots_expired(&self) -> Result<Vec<SnapshotInfo>, Error> {
        let keep = self.config.snapshots.keep as usize;
        if keep == 0 {
            return Ok(Vec::new());
        }
        Ok(self.snapshots()?.into_iter().skip(keep).collect())
    }

    /// Makes the environment what the snapshot says: its registries added, its
    /// packages installed at their versions, pins set, the packages it does not have
    /// removed, then its services started again. Builds from source must have been
    /// accepted by the caller (see [`plan_bundle`](Self::plan_bundle)).
    pub fn snapshot_restore(
        &mut self,
        snapshot: &Bundle,
        progress: &mut dyn Progress,
    ) -> Result<Restored, Error> {
        let mut restored = Restored::default();
        if let Some(platform) = &snapshot.platform
            && *platform != self.platform.to_string()
        {
            restored.warnings.push(format!(
                "taken on {platform}, restored on {}: packages built for it are installed for this machine",
                self.platform
            ));
        }
        restored.synced = self.bundle_sync(snapshot, true, progress)?;
        if !snapshot.services.is_empty() {
            let manager = self.service_manager();
            match manager.available() {
                Err(error) => restored.warnings.push(format!(
                    "its services were not started ({}): {error}",
                    snapshot.services.join(", ")
                )),
                Ok(()) => {
                    for service in &snapshot.services {
                        match self.service_start(service) {
                            Ok(_) => restored.services_started.push(service.clone()),
                            Err(error) => restored
                                .warnings
                                .push(format!("the service of {service} did not start: {error}")),
                        }
                    }
                }
            }
        }
        Ok(restored)
    }
}

/// A snapshot as JSON (`ferro snapshot export --format json`).
pub fn snapshot_json(bundle: &Bundle) -> String {
    serde_json::to_string_pretty(bundle).unwrap_or_default()
}
