//! `ferro tap` and `ferro update`: registries beyond the official one.
//!
//! A registry is a directory laid out as `formulas/<package>/<file>.toml`. It can be:
//!
//! - a **Git repository**, cloned over HTTPS (`git` must be installed);
//! - an **archive** (`.tar.gz`, `.tar.xz`, `.zip`) downloaded over HTTPS and extracted
//!   with the same safe extraction as packages;
//! - a **directory** of this machine, read where it is (linked, never copied or
//!   deleted).
//!
//! Fetching always happens in a staging directory, checked, then swapped in: a
//! registry is never half updated.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ferro_archive::{Options as ExtractOptions, extract};
use ferro_model::{ArchiveFormat, PackageName, Tap, TapKind};
use ferro_registry::{OFFICIAL_REGISTRY, is_registry, read_registry};
use ferro_security::check_url;
use serde::Serialize;

use crate::{Error, Ferro};

/// Names that cannot be given to a registry.
const RESERVED: [&str; 2] = [OFFICIAL_REGISTRY, "file"];

/// A registry, with what it holds.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct TapInfo {
    pub tap: Tap,
    /// Formulas that can be used.
    pub formulas: usize,
    /// Formulas that cannot, and why.
    pub warnings: Vec<String>,
    /// Installed packages that came from it.
    pub installed: Vec<String>,
}

/// How refreshing one registry went.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct TapUpdate {
    pub name: String,
    pub kind: TapKind,
    /// Formulas after the refresh; `None` when it failed.
    pub formulas: Option<usize>,
    pub error: Option<String>,
}

impl Ferro {
    fn tap_dir(&self, name: &str) -> PathBuf {
        self.paths.registries().join(name)
    }

    /// Every registry: the official one, then those added, by name.
    pub fn taps(&self) -> Result<Vec<TapInfo>, Error> {
        let official_count = self
            .registries
            .registries()
            .iter()
            .find(|(name, _)| *name == OFFICIAL_REGISTRY)
            .map_or(0, |(_, count)| *count);
        let mut taps = vec![TapInfo {
            tap: Tap {
                name: OFFICIAL_REGISTRY.to_owned(),
                kind: TapKind::Embedded,
                source: format!("built into ferro {}", crate::VERSION),
                added_at: 0,
                updated_at: 0,
            },
            formulas: official_count,
            warnings: Vec::new(),
            installed: self.db.installed_from(OFFICIAL_REGISTRY)?,
        }];
        for tap in self.db.taps()? {
            taps.push(self.describe(tap)?);
        }
        Ok(taps)
    }

    fn describe(&self, tap: Tap) -> Result<TapInfo, Error> {
        let (formulas, warnings) = read_registry(&self.tap_dir(&tap.name));
        Ok(TapInfo {
            installed: self.db.installed_from(&tap.name)?,
            formulas: formulas.len(),
            warnings,
            tap,
        })
    }

    /// What is known about one registry.
    pub fn tap_info(&self, name: &str) -> Result<TapInfo, Error> {
        self.taps()?
            .into_iter()
            .find(|info| info.tap.name == name)
            .ok_or_else(|| Error::UnknownTap(name.to_owned()))
    }

    /// Adds a registry from an HTTPS address (a Git repository, or an archive) or a
    /// directory of this machine.
    pub fn tap_add(&mut self, name: &str, source: &str) -> Result<TapInfo, Error> {
        self.lock()?;
        let name = PackageName::new(name)?.as_str().to_owned();
        if RESERVED.contains(&name.as_str()) {
            return Err(Error::TapReserved(name));
        }
        let destination = self.tap_dir(&name);
        if self.db.tap(&name)?.is_some() || fs::symlink_metadata(&destination).is_ok() {
            return Err(Error::TapExists(name));
        }
        let (kind, source) = classify(source)?;
        match kind {
            TapKind::Local => {
                let path = PathBuf::from(&source);
                if !is_registry(&path) {
                    return Err(Error::NotARegistry { origin: source });
                }
                ferro_platform::symlink(&path, &destination)
                    .map_err(|e| io("link", &destination, e))?;
            }
            _ => {
                let staging = self.fetch(&name, kind, &source)?;
                fs::rename(&staging, &destination).map_err(|e| io("install", &destination, e))?;
            }
        }
        self.db.add_tap(&name, kind, &source)?;
        self.reload_registries();
        let tap = self
            .db
            .tap(&name)?
            .ok_or_else(|| Error::UnknownTap(name.clone()))?;
        tracing::info!(tap = name, source, "registry added");
        self.describe(tap)
    }

    /// Removes a registry. Packages installed from it stay installed; it is refused
    /// while there are some, unless `force`.
    pub fn tap_remove(&mut self, name: &str, force: bool) -> Result<Tap, Error> {
        self.lock()?;
        if name == OFFICIAL_REGISTRY {
            return Err(Error::OfficialTap);
        }
        let tap = self
            .db
            .tap(name)?
            .ok_or_else(|| Error::UnknownTap(name.to_owned()))?;
        let installed = self.db.installed_from(name)?;
        if !installed.is_empty() && !force {
            return Err(Error::TapInUse {
                name: name.to_owned(),
                packages: installed,
            });
        }
        let directory = self.tap_dir(name);
        match fs::symlink_metadata(&directory) {
            // A local registry is the user's directory: only the link goes.
            Ok(meta) if meta.file_type().is_symlink() => {
                fs::remove_file(&directory).map_err(|e| io("remove", &directory, e))?;
            }
            Ok(_) => fs::remove_dir_all(&directory).map_err(|e| io("remove", &directory, e))?,
            Err(_) => {}
        }
        self.db.remove_tap(name)?;
        self.reload_registries();
        Ok(tap)
    }

    /// Refreshes the registries (`name`, or all of them). A registry that cannot be
    /// refreshed keeps its previous formulas; the others are refreshed anyway.
    pub fn update(&mut self, name: Option<&str>) -> Result<Vec<TapUpdate>, Error> {
        self.lock()?;
        let taps: Vec<Tap> = match name {
            Some(OFFICIAL_REGISTRY) => Vec::new(),
            Some(name) => vec![
                self.db
                    .tap(name)?
                    .ok_or_else(|| Error::UnknownTap(name.to_owned()))?,
            ],
            None => self.db.taps()?,
        };
        let mut report = Vec::new();
        for tap in taps {
            let result = self.refresh(&tap);
            report.push(match result {
                Ok(formulas) => TapUpdate {
                    name: tap.name,
                    kind: tap.kind,
                    formulas: Some(formulas),
                    error: None,
                },
                Err(error) => TapUpdate {
                    name: tap.name,
                    kind: tap.kind,
                    formulas: None,
                    error: Some(error.to_string()),
                },
            });
        }
        self.reload_registries();
        Ok(report)
    }

    fn refresh(&self, tap: &Tap) -> Result<usize, Error> {
        let destination = self.tap_dir(&tap.name);
        if tap.kind != TapKind::Local {
            let staging = self.fetch(&tap.name, tap.kind, &tap.source)?;
            // The old version steps aside, the new one takes its place, then the old
            // one goes: there is always a whole registry in place.
            let previous = self.paths.tmp().join(format!("tap-{}-previous", tap.name));
            let _ = fs::remove_dir_all(&previous);
            if destination.exists() {
                fs::rename(&destination, &previous).map_err(|e| io("move", &destination, e))?;
            }
            if let Err(error) = fs::rename(&staging, &destination) {
                let _ = fs::rename(&previous, &destination);
                return Err(io("install", &destination, error));
            }
            let _ = fs::remove_dir_all(&previous);
        } else if !is_registry(&destination) {
            return Err(Error::NotARegistry {
                origin: tap.source.clone(),
            });
        }
        self.db.touch_tap(&tap.name)?;
        Ok(read_registry(&destination).0.len())
    }

    /// Fetches a Git or archive registry into a staging directory, and checks it.
    /// Returns the directory to move into place.
    fn fetch(&self, name: &str, kind: TapKind, source: &str) -> Result<PathBuf, Error> {
        let staging = self.paths.tmp().join(format!("tap-{name}"));
        let _ = fs::remove_dir_all(&staging);
        let result = match kind {
            TapKind::Git => clone(source, &staging),
            TapKind::Archive => self.download_registry(name, source, &staging),
            TapKind::Embedded | TapKind::Local => Ok(()),
        }
        .and_then(|()| registry_root(&staging, source));
        match result {
            Ok(root) if root == staging => Ok(staging),
            // The registry is one level down (a GitHub archive): that level comes up.
            Ok(root) => {
                let lifted = self.paths.tmp().join(format!("tap-{name}-root"));
                let _ = fs::remove_dir_all(&lifted);
                fs::rename(&root, &lifted).map_err(|e| io("move", &root, e))?;
                let _ = fs::remove_dir_all(&staging);
                fs::rename(&lifted, &staging).map_err(|e| io("move", &lifted, e))?;
                Ok(staging)
            }
            Err(error) => {
                let _ = fs::remove_dir_all(&staging);
                Err(error)
            }
        }
    }

    fn download_registry(&self, name: &str, url: &str, staging: &Path) -> Result<(), Error> {
        let format =
            ArchiveFormat::from_url(url).ok_or_else(|| Error::TapSource(url.to_owned()))?;
        let archive = self
            .paths
            .downloads()
            .join(format!("tap-{name}.{}", format.as_str()));
        let _ = fs::remove_file(&archive);
        self.downloader()?.download(url, &archive, &mut |_, _| {})?;
        let result = extract(&archive, format, staging, &ExtractOptions::default());
        let _ = fs::remove_file(&archive);
        result?;
        Ok(())
    }
}

/// What kind of registry a source is, and the source as it is recorded.
fn classify(source: &str) -> Result<(TapKind, String), Error> {
    if source.contains("://") {
        check_url(source).map_err(|e| Error::TapSource(format!("{source}: {e}")))?;
        let kind = if ArchiveFormat::from_url(source).is_some() {
            TapKind::Archive
        } else {
            TapKind::Git
        };
        return Ok((kind, source.to_owned()));
    }
    let path = Path::new(source);
    match path.canonicalize() {
        Ok(path) if path.is_dir() => Ok((TapKind::Local, path.display().to_string())),
        _ => Err(Error::TapSource(source.to_owned())),
    }
}

/// `git clone --depth 1` into `destination` (a full clone when the server cannot give
/// a shallow one), without its history afterwards.
fn clone(url: &str, destination: &Path) -> Result<(), Error> {
    match run_clone(url, destination, true) {
        Err(Error::Git { message, .. }) if message.contains("shallow") => {
            let _ = fs::remove_dir_all(destination);
            run_clone(url, destination, false)?;
        }
        other => other?,
    }
    let _ = fs::remove_dir_all(destination.join(".git"));
    Ok(())
}

fn run_clone(url: &str, destination: &Path, shallow: bool) -> Result<(), Error> {
    let git = |message: String| Error::Git {
        origin: url.to_owned(),
        message,
    };
    let mut command = Command::new("git");
    command.args(["clone", "--quiet"]);
    if shallow {
        command.args(["--depth", "1"]);
    }
    let output = command
        .args(["--", url])
        .arg(destination)
        // Never wait for a password: a registry is public, or it fails.
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                git("Git is needed for Git registries, and it is not installed".to_owned())
            } else {
                git(e.to_string())
            }
        })?;
    if output.status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Err(git(if message.is_empty() {
        format!("git exited with {}", output.status)
    } else {
        message
    }))
}

/// The directory of a fetched registry: the staging directory itself, or its only
/// subdirectory (archives often put everything in one).
fn registry_root(staging: &Path, source: &str) -> Result<PathBuf, Error> {
    if is_registry(staging) {
        return Ok(staging.to_path_buf());
    }
    let children: Vec<PathBuf> = fs::read_dir(staging)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    match children.as_slice() {
        [only] if only.is_dir() && is_registry(only) => Ok(only.clone()),
        _ => Err(Error::NotARegistry {
            origin: source.to_owned(),
        }),
    }
}

fn io(action: &'static str, path: &Path, source: std::io::Error) -> Error {
    Error::Io {
        action,
        path: path.display().to_string(),
        source,
    }
}
