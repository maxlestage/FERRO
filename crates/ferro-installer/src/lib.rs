//! Transactional installation and removal of packages.
//!
//! A package is never installed in place. It is downloaded (or taken from the cache),
//! verified, extracted into a staging directory, checked, and only then moved to its
//! final place and linked into `bin/`:
//!
//! ```text
//! download → verify → extract (staging) → validate → commit → record
//! ```
//!
//! If any step fails, what was done is undone: the staging directory is removed, the
//! links and the previous version are put back, and the history says why.
//!
//! The machine itself may stop at any moment. The files are on the disk before they are
//! put in place, the previous version stays in its own until the new one is recorded,
//! and [`recover`] finishes, or undoes, what was interrupted.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};

use ferro_archive::{ArchiveError, Options as ExtractOptions, extract_beside};
use ferro_cache::{ArtifactCache, CacheError};
use ferro_config::Paths;
use ferro_db::{Cloned, Database, DbError, now};
use ferro_downloader::{DownloadError, Downloader};
use ferro_formula::command_name;
use ferro_model::{
    ArchiveFormat, Formula, InstalledPackage, PackageState, Platform, Snapshot, TransactionStatus,
};
use ferro_platform::Twins;
use ferro_security::{SecurityError, Sha256Hex, verify_file};

mod recover;
mod source;

pub use recover::{Recovered, compiled_by_python, is_displaced, is_mark, recover};
use recover::{Room, Settled, commands_of, point, settle};
pub use source::{Trial, Tried};

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("{error}. Besides, {}", notes.join("; "))]
    NotPutBack {
        #[source]
        error: Box<InstallError>,
        notes: Vec<String>,
    },
    #[error("{name} {version} is already installed (use --force to install it again)")]
    AlreadyInstalled { name: String, version: String },
    #[error("{name} is not installed")]
    NotInstalled { name: String },
    #[error("{name} {version} is not kept side by side (`ferro versions {name}`)")]
    NotKept { name: String, version: String },
    #[error("{name} {version} cannot be switched to: {reason}")]
    CannotSwitch {
        name: String,
        version: String,
        reason: String,
    },
    #[error(
        "{name} has nothing to install on {platform}: its formula has neither a binary nor a build for it"
    )]
    NoBinary { name: String, platform: Platform },
    #[error("{name} cannot be installed: the command `{command}` already belongs to {owner}")]
    CommandConflict {
        name: String,
        command: String,
        owner: String,
    },
    #[error(
        "{name} cannot be installed: {path} exists and was not put there by FERRO (use --force to replace it)"
    )]
    UnmanagedFile { name: String, path: String },
    #[error(
        "{name} is needed by {}: uninstall {} first, or use --force",
        by.iter().map(|by| needing(by)).collect::<Vec<_>>().join(", "),
        if by.len() == 1 { "it" } else { "them" }
    )]
    Needed { name: String, by: Vec<String> },
    #[error(
        "the archive of {name} does not contain `{bin}`, which its formula declares in install.bin"
    )]
    MissingCommand { name: String, bin: String },
    #[error("the formula of {name} is not usable: {problem}")]
    Formula { name: String, problem: String },
    #[error(transparent)]
    Build(#[from] ferro_build::BuildError),
    #[error(transparent)]
    Download(#[from] DownloadError),
    #[error(transparent)]
    Integrity(#[from] SecurityError),
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    #[error(transparent)]
    Cache(#[from] CacheError),
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("cannot {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: io::Error,
    },
}

fn io_error(action: &'static str, path: &Path, source: io::Error) -> InstallError {
    InstallError::Io {
        action,
        path: path.display().to_string(),
        source,
    }
}

/// The steps of an installation, as they start.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Download,
    /// The artifact was in the cache: nothing to download.
    Cached,
    Verify,
    Extract,
    /// Building from source.
    Build,
    Install,
}

/// Told what the installer is doing, to show it.
pub trait Progress {
    fn step(&mut self, package: &str, step: Step);
    /// Bytes received so far, and the total when the server tells it.
    fn downloading(&mut self, package: &str, received: u64, total: Option<u64>);
    /// `count` artifacts are about to be downloaded, `parallel` at a time.
    fn prefetching(&mut self, _count: usize, _parallel: usize) {}
    /// The artifact of `package` was downloaded ahead and verified (`true`), or not.
    fn prefetched(&mut self, _package: &str, _verified: bool) {}
    /// Of one of those downloaded ahead, several at a time: what
    /// [`downloading`](Self::downloading) says of one that is alone.
    fn receiving(&mut self, _package: &str, _received: u64, _total: Option<u64>) {}
}

/// A [`Progress`] that shows nothing.
#[derive(Debug, Default)]
pub struct Silent;

/// What the threads that download ahead say of a package.
enum Said {
    Bytes(u64, Option<u64>),
    /// Verified, or not.
    Ended(bool),
}

/// Tells the bytes of one of them.
struct Ahead<'a> {
    name: &'a str,
    sender: Sender<(&'a str, Said)>,
}

impl Progress for Ahead<'_> {
    fn step(&mut self, _: &str, _: Step) {}
    fn downloading(&mut self, _: &str, received: u64, total: Option<u64>) {
        let _ = self.sender.send((self.name, Said::Bytes(received, total)));
    }
}

impl Progress for Silent {
    fn step(&mut self, _: &str, _: Step) {}
    fn downloading(&mut self, _: &str, _: u64, _: Option<u64>) {}
}

/// What to install.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    pub formula: &'a Formula,
    /// The registry the formula comes from.
    pub registry: &'a str,
    /// Asked for by the user (as opposed to a dependency).
    pub explicit: bool,
    /// Replace an installed version, and files FERRO does not know.
    pub force: bool,
    /// Replace the installed version (an upgrade), but not files FERRO does not know.
    pub upgrade: bool,
    /// The operation this installation undoes (`ferro rollback`).
    pub reverts: Option<i64>,
    /// Build it from source instead of installing a precompiled artifact. The caller
    /// decides (and has the user accept it): the installer never builds on its own.
    pub build: bool,
    /// The key the registry of the formula is signed with, when it is: recorded as
    /// the provenance of the package.
    pub signed_by: Option<&'a str>,
    /// The build attestation of its artifact, verified by the caller (JSON):
    /// recorded as the provenance of the package.
    pub attestation: Option<&'a str>,
}

/// Undoes what a transaction did, in reverse order, unless it is committed.
#[derive(Default)]
struct Undo {
    actions: Vec<Box<dyn FnOnce()>>,
}

impl Undo {
    fn push(&mut self, action: impl FnOnce() + 'static) {
        self.actions.push(Box::new(action));
    }

    fn commit(mut self) {
        self.actions.clear();
    }
}

impl Drop for Undo {
    fn drop(&mut self) {
        while let Some(action) = self.actions.pop() {
            action();
        }
    }
}

#[derive(Debug)]
pub struct Installer<'a> {
    paths: &'a Paths,
    downloader: &'a Downloader,
    /// `None`: artifacts are not kept.
    cache: Option<ArtifactCache>,
    platform: Platform,
    /// Parallel jobs of a build.
    jobs: usize,
    /// How builds are isolated; `None`: they are not.
    isolation: Option<ferro_build::Isolation>,
    /// Directories an isolated build may read besides the system and FERRO's tools.
    readable: Vec<PathBuf>,
    /// Packages extracted ahead (see [`Installer::prefetch`]), by name.
    prepared: Mutex<HashMap<String, Prepared>>,
    /// Where files may already be, to be cloned.
    twins: fn(Vec<PathBuf>, &str) -> Twins,
}

/// The files of a precompiled package, extracted and digested ahead of its
/// transaction, in a directory of `tmp/` of its own.
#[derive(Debug)]
struct Prepared {
    version: String,
    /// The digest of the artifact they come from.
    digest: Sha256Hex,
    directory: PathBuf,
    files: Vec<ferro_model::InstalledFile>,
    cloned: Cloned,
}

impl Drop for Installer<'_> {
    fn drop(&mut self) {
        // Prepared for a transaction that did not take place (an earlier one failed).
        let prepared = self
            .prepared
            .get_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        for (_, prepared) in prepared {
            let _ = fs::remove_dir_all(prepared.directory);
        }
    }
}

impl<'a> Installer<'a> {
    pub fn new(
        paths: &'a Paths,
        downloader: &'a Downloader,
        cache: Option<ArtifactCache>,
        platform: Platform,
    ) -> Self {
        Installer {
            paths,
            downloader,
            cache,
            platform,
            jobs: ferro_build::default_jobs(),
            isolation: None,
            readable: Vec::new(),
            prepared: Mutex::new(HashMap::new()),
            twins: Twins::among,
        }
    }

    /// Lets isolated builds read these directories too (`build.readable`).
    pub fn with_readable(mut self, readable: Vec<PathBuf>) -> Self {
        self.readable = readable;
        self
    }

    /// Isolates builds this way (`None`: they are not isolated).
    pub fn with_isolation(mut self, isolation: Option<ferro_build::Isolation>) -> Self {
        self.isolation = isolation;
        self
    }

    /// Builds with `jobs` parallel jobs (0: the processors of the machine).
    pub fn with_jobs(mut self, jobs: usize) -> Self {
        if jobs > 0 {
            self.jobs = jobs;
        }
        self
    }

    /// Installs a package; every change is undone if a step fails.
    pub fn install(
        &self,
        db: &mut Database,
        request: Request<'_>,
        progress: &mut dyn Progress,
    ) -> Result<InstalledPackage, InstallError> {
        let formula = request.formula;
        let name = formula.package.name.as_str();
        let version = formula.package.version.as_str();
        let previous = db.installed(name)?;
        if let Some(previous) = &previous
            && !request.force
            && !request.upgrade
        {
            return Err(InstallError::AlreadyInstalled {
                name: name.to_owned(),
                version: previous.version.clone(),
            });
        }
        // Refused before anything is downloaded.
        let commands = self.commands(db, request)?;

        let transaction = db.begin("install", name, version)?;
        let result = self.perform(
            db,
            request,
            Placement::Active {
                previous: previous.as_ref(),
            },
            &commands,
            transaction,
            progress,
        );
        let result = self.end(db, transaction, result);
        match &result {
            Ok(package) => {
                tracing::info!(package = name, version, "installed {}", package.name);
            }
            // The caller reports the error; the log file keeps it.
            Err(error) => {
                tracing::info!(package = name, version, "installation failed: {error}");
            }
        }
        result
    }

    /// Closes an operation. One that failed leaves everything as the database says; if
    /// that fails too, it stays open for the next FERRO, and nothing of it is removed.
    fn end<T>(
        &self,
        db: &Database,
        transaction: i64,
        result: Result<T, InstallError>,
    ) -> Result<T, InstallError> {
        let error = match result {
            Ok(value) => {
                // What it had never outlives the operation, but for what was not its own.
                let room = self.room(transaction);
                let name = db.transaction(transaction)?.map(|record| record.package);
                match room.keep_displaced(self.paths, &name.unwrap_or_default()) {
                    Ok(notes) => notes.iter().for_each(|note| tracing::warn!("{note}")),
                    Err(error) => tracing::warn!("{error}"),
                }
                room.clear();
                db.finish(transaction, TransactionStatus::Committed, None)?;
                return Ok(value);
            }
            Err(error) => error,
        };
        let settled = db
            .transaction(transaction)
            .map_err(InstallError::from)
            .and_then(|record| match record {
                Some(record) => settle(self.paths, db, &record),
                None => Ok(Settled::default()),
            });
        let notes = match settled {
            Ok(settled) => {
                let detail = std::iter::once(error.to_string()).chain(settled.notes.clone());
                let detail = detail.collect::<Vec<_>>().join("; ");
                db.finish(transaction, TransactionStatus::Failed, Some(&detail))?;
                settled.notes
            }
            Err(again) => vec![format!(
                "it could not be put back as it was ({again}): the next command tries again"
            )],
        };
        Err(match notes.is_empty() {
            true => error,
            false => InstallError::NotPutBack {
                error: Box::new(error),
                notes,
            },
        })
    }

    /// The commands the package provides, after checking that it may take them.
    fn commands(&self, db: &Database, request: Request<'_>) -> Result<Vec<String>, InstallError> {
        let name = request.formula.package.name.as_str();
        let mut commands = Vec::new();
        for bin in &request.formula.install.bin {
            let command = command_name(bin).ok_or_else(|| InstallError::Formula {
                name: name.to_owned(),
                problem: format!("`{bin}` is not a path inside the package"),
            })?;
            let link = self.paths.bin().join(command);
            match db.command_owner(command)? {
                Some(owner) if owner != name => {
                    return Err(InstallError::CommandConflict {
                        name: name.to_owned(),
                        command: command.to_owned(),
                        owner,
                    });
                }
                Some(_) => {}
                None if fs::symlink_metadata(&link).is_ok() && !request.force => {
                    return Err(InstallError::UnmanagedFile {
                        name: name.to_owned(),
                        path: link.display().to_string(),
                    });
                }
                None => {}
            }
            commands.push(command.to_owned());
        }
        Ok(commands)
    }

    fn room(&self, transaction: i64) -> Room {
        Room::new(self.paths, transaction)
    }

    fn perform(
        &self,
        db: &mut Database,
        request: Request<'_>,
        placement: Placement<'_>,
        commands: &[String],
        transaction: i64,
        progress: &mut dyn Progress,
    ) -> Result<InstalledPackage, InstallError> {
        let (previous, side_by_side) = match placement {
            Placement::Active { previous } => (previous, false),
            Placement::Beside => (None, true),
        };
        let formula = request.formula;
        let name = formula.package.name.as_str();
        let version = formula.package.version.as_str();
        let room = self.room(transaction);
        let staging = room.staging.clone();
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging).map_err(|e| io_error("create", &staging, e))?;

        // 1 to 2. The files of the package, in a staging directory, never in place:
        // a precompiled artifact extracted, or a build from source.
        let started = std::time::Instant::now();
        let mut digested = None;
        let mut made_with = None;
        let mut cloned = Cloned::default();
        let (bin_paths, source_url, digest) = if request.build {
            let built = self.build(db, formula, &room, progress)?;
            made_with = serde_json::to_string(&built.record).ok();
            (built.bins, built.url, built.digest)
        } else if let Some(prepared) = self.take_prepared(formula) {
            // Extracted ahead: its directory becomes the staging one.
            fs::remove_dir(&staging).map_err(|e| io_error("replace", &staging, e))?;
            fs::rename(&prepared.directory, &staging)
                .map_err(|e| io_error("move", &prepared.directory, e))?;
            digested = Some(prepared.files);
            cloned = prepared.cloned;
            let binary =
                formula
                    .binary_for(self.platform)
                    .ok_or_else(|| InstallError::NoBinary {
                        name: name.to_owned(),
                        platform: self.platform,
                    })?;
            (
                formula.install.bin.clone(),
                binary.url.clone(),
                prepared.digest,
            )
        } else {
            let mut twins = (self.twins)(copies(self.paths, name), version);
            let unpacked = self.unpack(formula, &staging, &mut twins, progress)?;
            cloned = counted(&twins);
            unpacked
        };

        // 3. Validated: every declared command is there, inside the package.
        check_commands(name, &bin_paths, &formula.install.files, &staging)?;

        // What each file holds, for `ferro audit`: taken before the package moves into
        // place, once nothing changes it any more.
        tracing::debug!(package = name, "files ready in {:?}", started.elapsed());
        let started = std::time::Instant::now();
        let mark = room.mark(&staging);
        fs::write(&mark, "").map_err(|e| io_error("write", &mark, e))?;
        let digest_them = || match digested {
            Some(files) => Ok(files),
            None => installed_files(&staging),
        };
        // On the disk while nothing leads to them: a power cut leaves them whole, or not
        // installed. Both only read them.
        let (files, flushed) = std::thread::scope(|scope| {
            let flushed = scope.spawn(|| ferro_platform::flush(&[&staging], &[]));
            (digest_them(), flushed.join())
        });
        let files = files?;
        if let Ok(Err(error)) = flushed {
            return Err(io_error("write to the disk", &staging, error));
        }

        tracing::debug!(
            package = name,
            "files digested and flushed in {:?}",
            started.elapsed()
        );
        let started = std::time::Instant::now();
        // 4. Committed: from here on, each change registers how to undo it.
        progress.step(name, Step::Install);
        let mut undo = Undo::default();
        let destination = self.paths.package_dir(name, version);
        put(&room, &destination)?;

        // The commands, linked into bin/. Each takes the place of the one of the previous
        // version, whose directory is still there.
        let bin_dir = self.paths.bin();
        fs::create_dir_all(&bin_dir).map_err(|e| io_error("create", &bin_dir, e))?;
        for (bin, command) in bin_paths.iter().zip(commands) {
            let link = bin_dir.join(command);
            room.displace(self.paths, &link)?;
            relink(&link, Some(&destination.join(bin)), &mut undo)?;
        }
        ferro_platform::flush_alone(destination.parent().into_iter().chain([&*bin_dir]))
            .map_err(|e| io_error("write to the disk", &destination, e))?;

        // 5. Recorded. Only then is the transaction final.
        let package = InstalledPackage {
            name: name.to_owned(),
            version: version.to_owned(),
            description: formula.package.description.clone(),
            license: formula.package.license.clone(),
            homepage: formula.package.homepage.clone(),
            registry: request.registry.to_owned(),
            source_url,
            sha256: digest.as_str().to_owned(),
            // Reinstalling a package the user asked for keeps it "asked for".
            // What undoes an operation says what it was before.
            explicit: request.explicit
                || request.reverts.is_none() && previous.is_some_and(|p| p.explicit),
            installed_at: now(),
            formula: Some(ferro_formula::to_toml(formula)),
            built: request.build,
            signed_by: request.signed_by.map(str::to_owned),
            attestation: request.attestation.map(str::to_owned),
            made_with,
            files,
            bins: {
                let mut bins = commands.to_vec();
                bins.sort();
                bins
            },
            dependencies: {
                // Names only: the requirements live in the formula.
                let mut dependencies: Vec<String> = formula
                    .dependencies
                    .packages
                    .iter()
                    .map(|d| {
                        ferro_model::Dependency::parse(d)
                            .map_or_else(|_| d.clone(), |d| d.name.as_str().to_owned())
                    })
                    .collect();
                dependencies.sort();
                dependencies
            },
        };
        tracing::debug!(
            package = name,
            "moved and linked in {:?}",
            started.elapsed()
        );
        let started = std::time::Instant::now();
        let was_beside = !side_by_side && db.kept(name, version)?.is_some();
        db.together(|db| {
            db.record_cloned(transaction, (name, version), cloned)?;
            if side_by_side {
                return db.record_kept(&package);
            }
            db.record_installed(&package)?;
            // No longer beside, when it was.
            db.forget_kept(name, version)?;
            // Its files replaced by those just verified: a quarantine ends.
            if db.quarantine_remove(name)? {
                tracing::info!(package = name, "installed again: out of quarantine");
            }
            // What it changed, to undo it later.
            db.set_snapshot(
                transaction,
                &Snapshot {
                    package: state(&package),
                    previous: previous.map(state),
                },
            )?;
            match request.reverts {
                Some(reverted) => db.mark_reverted(reverted, transaction),
                None => Ok(()),
            }
        })?;
        undo.commit();
        room.unmark(&destination);
        tracing::debug!(package = name, "recorded in {:?}", started.elapsed());

        // What is left of the previous version goes, with the commands the new one no
        // longer has, and those it had beside the other.
        let beside: Vec<String> = match was_beside {
            true => commands.iter().map(|c| format!("{c}@{version}")).collect(),
            false => Vec::new(),
        };
        if let Some(previous) = previous {
            let gone = previous.bins.iter().filter(|c| !commands.contains(c));
            let gone = gone.chain(&beside);
            // An older FERRO left it recorded as kept too: it stays.
            let stays = previous.version == version
                || !matches!(db.kept(name, &previous.version), Ok(None));
            let old = (!stays).then(|| self.paths.package_dir(name, &previous.version));
            if let Err(error) = self.take_away(name, gone, old.as_deref(), &room) {
                tracing::warn!("something of {name} {} is left: {error}", previous.version);
            }
        } else if was_beside && let Err(error) = self.take_away(name, &beside, None, &room) {
            tracing::warn!("a command of {name} {version} is left beside: {error}");
        }
        Ok(package)
    }

    /// The files a package holds once installed from the precompiled artifact of
    /// `formula`: the artifact verified with the digest of the formula (from the
    /// cache, or downloaded again), extracted into a directory of its own, digested,
    /// and thrown away (`ferro audit --deep`).
    pub fn reference_files(
        &self,
        formula: &Formula,
        progress: &mut dyn Progress,
    ) -> Result<Vec<ferro_model::InstalledFile>, InstallError> {
        let staging = self.paths.tmp().join(format!(
            "audit-{}-{}-{}",
            std::process::id(),
            formula.package.name,
            formula.package.version
        ));
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging).map_err(|e| io_error("create", &staging, e))?;
        // Nothing of it comes from the package it is compared with.
        let files = self
            .unpack(formula, &staging, &mut Twins::none(), progress)
            .and_then(|_| installed_files(&staging));
        let _ = fs::remove_dir_all(&staging);
        files
    }

    /// The precompiled artifact of the package for this platform, extracted into
    /// `staging`. Returns the paths of the commands, the address and the digest.
    fn unpack(
        &self,
        formula: &Formula,
        staging: &Path,
        twins: &mut Twins,
        progress: &mut dyn Progress,
    ) -> Result<(Vec<String>, String, Sha256Hex), InstallError> {
        let name = formula.package.name.as_str();
        let binary = formula
            .binary_for(self.platform)
            .ok_or_else(|| InstallError::NoBinary {
                name: name.to_owned(),
                platform: self.platform,
            })?;
        let formula_problem = |problem: String| InstallError::Formula {
            name: name.to_owned(),
            problem,
        };
        let digest =
            Sha256Hex::parse(&binary.sha256).map_err(|e| formula_problem(e.to_string()))?;
        let format = binary
            .format()
            .ok_or_else(|| formula_problem("the format of its artifact is unknown".to_owned()))?;
        // The artifact: from the cache, or downloaded and verified.
        let started = std::time::Instant::now();
        let artifact = self.artifact(name, &binary.url, &digest, progress)?;
        tracing::debug!(package = name, "artifact ready in {:?}", started.elapsed());
        progress.step(name, Step::Extract);
        let placed = place_artifact(formula, binary, format, &artifact.path, staging, twins);
        artifact.discard();
        placed?;
        Ok((formula.install.bin.clone(), binary.url.clone(), digest))
    }

    /// The verified artifact of a package.
    /// The artifact `formula` needs: its binary for this platform, or its source
    /// archive when it is built. `None` when the formula does not say (the
    /// installation reports why).
    fn wanted(&self, formula: &Formula, build: bool) -> Option<(String, Sha256Hex)> {
        let (url, digest) = if build {
            let source = formula.source.as_ref()?;
            (source.url.clone()?, source.sha256.clone()?)
        } else {
            let binary = formula.binary_for(self.platform)?;
            (binary.url.clone(), binary.sha256.clone())
        };
        Some((url, Sha256Hex::parse(&digest).ok()?))
    }

    /// Prepares ahead, `parallel` at a time, the packages about to be installed (a
    /// formula, and whether it is built): their artifacts downloaded into the cache
    /// and verified and, for the precompiled ones, their files extracted and
    /// digested. Their transactions, one after the other, then only have to move,
    /// link and record them. What failed here is done again by its transaction,
    /// which reports the error. Does nothing without a cache, or for fewer than two
    /// packages. Asked to stop, it says nothing of it: the caller looks before it goes
    /// on. Returns how many artifacts were downloaded.
    pub fn prefetch(
        &self,
        packages: &[(&Formula, bool)],
        parallel: usize,
        progress: &mut dyn Progress,
    ) -> usize {
        let Some(cache) = &self.cache else {
            return 0;
        };
        // Each artifact once, and whether its package is to be extracted ahead.
        let mut work: Vec<(&Formula, String, Sha256Hex, bool)> = Vec::new();
        for (formula, build) in packages {
            let Some((url, digest)) = self.wanted(formula, *build) else {
                continue;
            };
            if !work.iter().any(|(_, _, d, _)| *d == digest) {
                work.push((formula, url, digest, !*build));
            }
        }
        let parallel = parallel.clamp(1, work.len().max(1));
        if work.len() < 2 || parallel < 2 {
            return 0;
        }
        let missing = work
            .iter()
            .filter(|(_, _, digest, _)| cache.lookup(digest).is_none())
            .count();
        if missing > 0 {
            progress.prefetching(missing, parallel);
        }
        let next = AtomicUsize::new(0);
        let (sender, receiver) = mpsc::channel();
        let mut fetched = 0;
        std::thread::scope(|scope| {
            for _ in 0..parallel {
                let sender = sender.clone();
                let (next, work) = (&next, &work);
                scope.spawn(move || {
                    loop {
                        if self.downloader.is_stopped() {
                            break;
                        }
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some((formula, url, digest, extract)) = work.get(index) else {
                            break;
                        };
                        let name = formula.package.name.as_str();
                        let downloaded = cache.lookup(digest).is_none();
                        let mut ahead = Ahead {
                            name,
                            sender: sender.clone(),
                        };
                        match self.artifact(name, url, digest, &mut ahead) {
                            Ok(artifact) => {
                                if downloaded {
                                    let _ = sender.send((name, Said::Ended(true)));
                                }
                                if *extract {
                                    self.prepare(formula, digest, artifact);
                                }
                            }
                            Err(error) => {
                                tracing::info!(package = name, "download ahead failed: {error}");
                                let _ = sender.send((name, Said::Ended(false)));
                            }
                        }
                    }
                });
            }
            drop(sender);
            // Reported here, as they end: `progress` stays on this thread.
            for (name, said) in receiver {
                match said {
                    Said::Bytes(received, total) => progress.receiving(name, received, total),
                    Said::Ended(verified) => {
                        fetched += usize::from(verified);
                        progress.prefetched(name, verified);
                    }
                }
            }
        });
        fetched
    }

    /// Extracts and digests the files of a precompiled package from its verified
    /// artifact, for its transaction to take (a failure is left to it).
    fn prepare(&self, formula: &Formula, digest: &Sha256Hex, artifact: Artifact) {
        let name = formula.package.name.as_str();
        let version = formula.package.version.as_str();
        let directory = self
            .paths
            .tmp()
            .join(format!("ahead-{name}-{version}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let result = (|| {
            let binary = formula
                .binary_for(self.platform)
                .ok_or(InstallError::NoBinary {
                    name: name.to_owned(),
                    platform: self.platform,
                })?;
            let format = binary.format().ok_or_else(|| InstallError::Formula {
                name: name.to_owned(),
                problem: "the format of its artifact is unknown".to_owned(),
            })?;
            let mut twins = (self.twins)(copies(self.paths, name), version);
            place_artifact(
                formula,
                binary,
                format,
                &artifact.path,
                &directory,
                &mut twins,
            )?;
            Ok::<_, InstallError>((installed_files(&directory)?, counted(&twins)))
        })();
        artifact.discard();
        match result {
            Ok((files, cloned)) => {
                let prepared = Prepared {
                    version: version.to_owned(),
                    digest: digest.clone(),
                    directory,
                    files,
                    cloned,
                };
                if let Ok(mut all) = self.prepared.lock()
                    && let Some(replaced) = all.insert(name.to_owned(), prepared)
                    && !all.values().any(|p| p.directory == replaced.directory)
                {
                    let _ = fs::remove_dir_all(replaced.directory);
                }
            }
            Err(error) => {
                tracing::info!(package = name, "extraction ahead failed: {error}");
                let _ = fs::remove_dir_all(&directory);
            }
        }
    }

    /// What was prepared for this formula, when it matches it exactly.
    fn take_prepared(&self, formula: &Formula) -> Option<Prepared> {
        let prepared = self
            .prepared
            .lock()
            .ok()?
            .remove(formula.package.name.as_str())?;
        let expected = self.wanted(formula, false).map(|(_, digest)| digest);
        if prepared.version == formula.package.version
            && expected.as_ref() == Some(&prepared.digest)
        {
            Some(prepared)
        } else {
            let _ = fs::remove_dir_all(&prepared.directory);
            None
        }
    }

    fn artifact(
        &self,
        name: &str,
        url: &str,
        digest: &Sha256Hex,
        progress: &mut dyn Progress,
    ) -> Result<Artifact, InstallError> {
        if let Some(path) = self.cache.as_ref().and_then(|cache| cache.lookup(digest)) {
            progress.step(name, Step::Cached);
            return Ok(Artifact {
                path,
                temporary: false,
            });
        }
        progress.step(name, Step::Download);
        // Named after its digest: two packages never share a download in progress.
        let file = self.paths.downloads().join(digest.as_str());
        let downloaded = self
            .downloader
            .known(url, digest, &file, &mut |received, total| {
                progress.downloading(name, received, total);
            })
            .map_err(|error| error.of(name))?;
        progress.step(name, Step::Verify);
        if &downloaded.sha256 != digest {
            let _ = fs::remove_file(&file);
            return Err(InstallError::Integrity(SecurityError::Mismatch {
                path: url.to_owned(),
                expected: digest.clone(),
                actual: downloaded.sha256,
            }));
        }
        // Read once more from the disk: what is installed is what was verified.
        verify_file(&file, digest)?;
        if let Some(cache) = &self.cache {
            match cache.store(&file, digest) {
                Ok(path) => {
                    let _ = fs::remove_file(&file);
                    return Ok(Artifact {
                        path,
                        temporary: false,
                    });
                }
                // It is there, and verified: it is only not kept for the next time.
                Err(error) => tracing::warn!("{name} is not kept in the cache: {error}"),
            }
        }
        Ok(Artifact {
            path: file,
            temporary: true,
        })
    }

    /// Removes an installed package: its links, its files, its record.
    /// `reverts`: the operation this removal undoes (`ferro rollback`).
    pub fn uninstall(
        &self,
        db: &mut Database,
        name: &str,
        force: bool,
        reverts: Option<i64>,
    ) -> Result<InstalledPackage, InstallError> {
        let package = db
            .installed(name)?
            .ok_or_else(|| InstallError::NotInstalled {
                name: name.to_owned(),
            })?;
        let by = db.dependents(name)?;
        if !by.is_empty() && !force {
            return Err(InstallError::Needed {
                name: name.to_owned(),
                by,
            });
        }
        let transaction = db.begin("uninstall", name, &package.version)?;
        let result = self.remove(db, &package, transaction, reverts);
        self.end(db, transaction, result)?;
        tracing::info!(package = name, "uninstalled");
        Ok(package)
    }

    /// Installs another version of an installed package side by side with the
    /// active one: in its own directory, its commands linked as `<command>@<version>`;
    /// the active version and its commands are not touched.
    pub fn install_side_by_side(
        &self,
        db: &mut Database,
        request: Request<'_>,
        progress: &mut dyn Progress,
    ) -> Result<InstalledPackage, InstallError> {
        let formula = request.formula;
        let name = formula.package.name.as_str();
        let version = formula.package.version.as_str();
        let active = db
            .installed(name)?
            .ok_or_else(|| InstallError::NotInstalled {
                name: name.to_owned(),
            })?;
        if active.version == version || db.kept(name, version)?.is_some() {
            return Err(InstallError::AlreadyInstalled {
                name: name.to_owned(),
                version: version.to_owned(),
            });
        }
        let own = self.paths.packages().join(name);
        let mut commands = Vec::new();
        for bin in &formula.install.bin {
            let command = command_name(bin).ok_or_else(|| InstallError::Formula {
                name: name.to_owned(),
                problem: format!("`{bin}` is not a path inside the package"),
            })?;
            let versioned = format!("{command}@{version}");
            let link = self.paths.bin().join(&versioned);
            let ours = fs::read_link(&link).is_ok_and(|target| target.starts_with(&own));
            if fs::symlink_metadata(&link).is_ok() && !ours && !request.force {
                return Err(InstallError::UnmanagedFile {
                    name: name.to_owned(),
                    path: link.display().to_string(),
                });
            }
            commands.push(versioned);
        }
        let transaction = db.begin("keep", name, version)?;
        let result = self.perform(
            db,
            request,
            Placement::Beside,
            &commands,
            transaction,
            progress,
        );
        self.end(db, transaction, result)
    }

    /// Removes a version kept side by side: its commands `<command>@<version>` and
    /// its directory.
    pub fn remove_kept(
        &self,
        db: &mut Database,
        name: &str,
        version: &str,
    ) -> Result<InstalledPackage, InstallError> {
        let kept = db
            .kept(name, version)?
            .ok_or_else(|| InstallError::NotKept {
                name: name.to_owned(),
                version: version.to_owned(),
            })?;
        let transaction = db.begin("remove-kept", name, version)?;
        // An older FERRO left the version in use recorded as kept too: its files stay.
        let in_use = db.installed(name)?.is_some_and(|p| p.version == version);
        let directory = (!in_use).then(|| self.paths.package_dir(name, version));
        // Forgotten first: at no moment is it said to be there while it is not.
        db.together(|db| db.forget_kept(name, version))?;
        let room = self.room(transaction);
        let result = self.take_away(name, &kept.bins, directory.as_deref(), &room);
        if result.is_err() {
            db.together(|db| db.record_kept(&kept))?;
        }
        self.end(db, transaction, result)?;
        Ok(kept)
    }

    /// Makes a kept version the active one: its commands take the plain names, and
    /// the version active until now is kept side by side (`<command>@<version>`).
    /// Returns the new active version and the one now kept. `upgrades`: the new version
    /// has just been installed in place of the other, whose quarantine ends as with any
    /// installation.
    pub fn switch(
        &self,
        db: &mut Database,
        name: &str,
        version: &str,
        upgrades: bool,
    ) -> Result<(InstalledPackage, InstalledPackage), InstallError> {
        let active = db
            .installed(name)?
            .ok_or_else(|| InstallError::NotInstalled {
                name: name.to_owned(),
            })?;
        let kept = db
            .kept(name, version)?
            .ok_or_else(|| InstallError::NotKept {
                name: name.to_owned(),
                version: version.to_owned(),
            })?;
        let cannot = |reason: String| InstallError::CannotSwitch {
            name: name.to_owned(),
            version: version.to_owned(),
            reason,
        };
        // The paths of the commands, from the formulas the versions were installed
        // from.
        let old = commands_of(&active).map_err(cannot)?;
        let new = commands_of(&kept).map_err(cannot)?;
        for (command, _) in &new {
            if let Some(owner) = db.command_owner(command)?
                && owner != name
            {
                return Err(InstallError::CommandConflict {
                    name: name.to_owned(),
                    command: command.clone(),
                    owner,
                });
            }
        }
        let bin = self.paths.bin();
        let (active_dir, kept_dir) = (
            self.paths.package_dir(name, &active.version),
            self.paths.package_dir(name, version),
        );
        if !new.iter().all(|(_, path)| kept_dir.join(path).is_file()) || !kept_dir.is_dir() {
            return Err(cannot(format!(
                "its files are missing: `ferro uninstall {name}@{version}`, then `ferro install {name}@{version} --side-by-side` if its registry still has it"
            )));
        }
        let beside = |command: &str, version: &str| format!("{command}@{version}");
        // The links that go, and those that come or lead elsewhere.
        let come: Vec<(String, PathBuf)> =
            new.iter()
                .map(|(command, path)| (command.clone(), kept_dir.join(path)))
                .chain(old.iter().map(|(command, path)| {
                    (beside(command, &active.version), active_dir.join(path))
                }))
                .collect();
        let go: Vec<String> = old
            .iter()
            .map(|(command, _)| command.clone())
            .chain(new.iter().map(|(command, _)| beside(command, version)))
            .filter(|command| !come.iter().any(|(kept, _)| kept == command))
            .collect();
        let own = self.paths.packages().join(name);
        for command in come.iter().map(|(command, _)| command).chain(&go) {
            let link = bin.join(command);
            let ours = fs::read_link(&link).is_ok_and(|target| target.starts_with(&own));
            if fs::symlink_metadata(&link).is_ok() && !ours {
                return Err(InstallError::UnmanagedFile {
                    name: name.to_owned(),
                    path: link.display().to_string(),
                });
            }
        }
        // On the disk before the links change.
        let transaction = db.together(|db| db.begin("switch", name, version))?;
        let mut undo = Undo::default();
        let result = (|| {
            for (command, target) in &come {
                relink(&bin.join(command), Some(target), &mut undo)?;
            }
            for command in &go {
                relink(&bin.join(command), None, &mut undo)?;
            }
            ferro_platform::flush_alone([&*bin])
                .map_err(|e| io_error("write to the disk", &bin, e))?;
            let mut now_active = kept.clone();
            now_active.bins = new.iter().map(|(c, _)| c.clone()).collect();
            now_active.bins.sort();
            now_active.explicit = active.explicit;
            let mut now_kept = active.clone();
            now_kept.files = db.files(name)?;
            now_kept.bins = old
                .iter()
                .map(|(c, _)| format!("{c}@{}", active.version))
                .collect();
            now_kept.bins.sort();
            db.together(|db| {
                db.record_installed(&now_active)?;
                db.record_kept(&now_kept)?;
                if upgrades && db.quarantine_remove(name)? {
                    tracing::info!(package = name, "upgraded: out of quarantine");
                }
                db.forget_kept(name, version)
            })?;
            Ok((now_active, now_kept))
        })();
        if result.is_ok() {
            undo.commit();
        }
        self.end(db, transaction, result)
    }

    fn remove(
        &self,
        db: &mut Database,
        package: &InstalledPackage,
        transaction: i64,
        reverts: Option<i64>,
    ) -> Result<(), InstallError> {
        let name = package.name.as_str();
        let mut record = package.clone();
        record.files = db.files(name)?;
        // Forgotten first: at no moment is it said to be there while it is not.
        db.together(|db| {
            db.forget_installed(name)?;
            db.set_snapshot(
                transaction,
                &Snapshot {
                    package: state(package),
                    previous: None,
                },
            )?;
            match reverts {
                Some(reverted) => db.mark_reverted(reverted, transaction),
                None => Ok(()),
            }
        })?;
        let directory = self.paths.package_dir(name, &package.version);
        let room = self.room(transaction);
        let result = self.take_away(name, &package.bins, Some(&directory), &room);
        if result.is_err() {
            db.together(|db| {
                db.record_installed(&record)?;
                db.clear_snapshot(transaction)
            })?;
        }
        result
    }

    /// Takes away commands of a package and the directory of a version, once they are no
    /// longer recorded.
    fn take_away<'b>(
        &self,
        name: &str,
        commands: impl IntoIterator<Item = &'b String>,
        directory: Option<&Path>,
        room: &Room,
    ) -> Result<(), InstallError> {
        // Only the links that lead into the package: a file the user put there under the
        // same name is not FERRO's to delete.
        let (bin, own) = (self.paths.bin(), self.paths.packages().join(name));
        for command in commands {
            let link = bin.join(command);
            if fs::read_link(&link).is_ok_and(|target| target.starts_with(&own)) {
                fs::remove_file(&link).map_err(|e| io_error("remove", &link, e))?;
            }
        }
        if let Some(directory) = directory.filter(|directory| directory.exists()) {
            // Moved away in one step, then deleted: never half a package in place.
            fs::create_dir_all(self.paths.tmp())
                .map_err(|e| io_error("create", &self.paths.tmp(), e))?;
            fs::rename(directory, &room.removed).map_err(|e| io_error("remove", directory, e))?;
        }
        let _ = fs::remove_dir(&own);
        ferro_platform::flush_alone([&*bin, &own, &self.paths.packages()])
            .map_err(|e| io_error("write to the disk", &own, e))
    }
}

/// Puts the files of an operation at `destination`. What is there (the same version, or
/// what an old FERRO left) trades places with them, in one step where the disk can.
/// [`settle`] puts it back.
fn put(room: &Room, destination: &Path) -> Result<(), InstallError> {
    if fs::symlink_metadata(destination).is_ok() {
        if ferro_platform::exchange(&room.staging, destination).is_ok() {
            return Ok(());
        }
        fs::rename(destination, &room.replaced).map_err(|e| io_error("move", destination, e))?;
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|e| io_error("create", parent, e))?;
    }
    fs::rename(&room.staging, destination).map_err(|e| io_error("install", destination, e))
}

/// Makes a link lead to `target`, or removes it; what it was comes back if undone.
fn relink(link: &Path, target: Option<&Path>, undo: &mut Undo) -> Result<(), InstallError> {
    let before = fs::read_link(link).ok();
    match target {
        Some(target) => point(link, target)?,
        None if before.is_some() => {
            fs::remove_file(link).map_err(|e| io_error("remove", link, e))?;
        }
        None => return Ok(()),
    }
    let link = link.to_path_buf();
    undo.push(move || match before {
        Some(before) => drop(point(&link, &before)),
        None => drop(fs::remove_file(&link)),
    });
    Ok(())
}

/// How one that needs a package is called in a sentence.
fn needing(by: &str) -> String {
    match by.contains('@') {
        true => format!("{by} (kept beside)"),
        false => by.to_owned(),
    }
}

/// Where an installation puts a package.
#[derive(Clone, Copy)]
enum Placement<'a> {
    /// As the active version, replacing `previous` if any.
    Active {
        previous: Option<&'a InstalledPackage>,
    },
    /// Beside the active version, its commands as `<command>@<version>`.
    Beside,
}

/// Checks that every declared command is there, inside the package, that it is not a text that
/// the formula adds, and makes it executable.
fn check_commands(
    name: &str,
    bins: &[String],
    texts: &[ferro_model::TextFile],
    package: &Path,
) -> Result<(), InstallError> {
    let root = package
        .canonicalize()
        .map_err(|e| io_error("open", package, e))?;
    for bin in bins {
        let missing = || InstallError::MissingCommand {
            name: name.to_owned(),
            bin: bin.clone(),
        };
        let path = package.join(bin).canonicalize().map_err(|_| missing())?;
        if !path.starts_with(&root) || !path.is_file() {
            return Err(missing());
        }
        // Through a link of the archive too, or in other letters where the disk ignores case.
        let same = |text: &&ferro_model::TextFile| same_file(&package.join(&text.path), &path);
        if let Some(text) = texts.iter().find(same) {
            return Err(InstallError::Formula {
                name: name.to_owned(),
                problem: format!(
                    "install.file: `{}` would be its command `{bin}`: a text cannot be one",
                    text.path
                ),
            });
        }
        ferro_platform::make_executable(&path).map_err(|e| io_error("mark", &path, e))?;
    }
    Ok(())
}

fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let of = |path: &Path| fs::metadata(path).map(|file| (file.dev(), file.ino()));
    matches!((of(a), of(b)), (Ok(a), Ok(b)) if a == b)
}

/// What a package was installed from, for the history.
fn state(package: &InstalledPackage) -> PackageState {
    PackageState {
        version: package.version.clone(),
        formula: package.formula.clone(),
        registry: package.registry.clone(),
        explicit: package.explicit,
        signed_by: package.signed_by.clone(),
        built: package.built,
    }
}

/// The files of a precompiled package from its verified artifact, into
/// `directory`: an archive extracted, or a bare executable copied under its command (the
/// system clones it by itself, where it can). `twins`: where the same files may already be.
pub fn place_artifact(
    formula: &Formula,
    binary: &ferro_model::Binary,
    format: ArchiveFormat,
    artifact: &Path,
    directory: &Path,
    twins: &mut Twins,
) -> Result<(), InstallError> {
    if format == ArchiveFormat::Binary {
        let target = directory.join(&formula.install.bin[0]);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| io_error("create", parent, e))?;
        }
        fs::copy(artifact, &target).map_err(|e| io_error("copy", &target, e))?;
        // A program that acts by the name it is called by (`rustup`, `cargo`).
        for other in &formula.install.bin[1..] {
            let link = directory.join(other);
            let name = target.file_name().unwrap_or_default();
            std::os::unix::fs::symlink(name, &link).map_err(|e| io_error("link", &link, e))?;
        }
    } else {
        let options = ExtractOptions {
            strip_components: binary.strip_components,
            // pnpm has some; they become copies.
            hard_links: true,
            ..ExtractOptions::default()
        };
        ferro_platform::flushing(directory, || {
            extract_beside(artifact, format, directory, &options, twins)
        })?;
    }
    add_files(formula, directory)
}

/// Writes the texts that the formula adds, never in place of what the artifact holds nor
/// through a link that leads out of the package.
fn add_files(formula: &Formula, directory: &Path) -> Result<(), InstallError> {
    if formula.install.files.is_empty() {
        return Ok(());
    }
    let root = directory
        .canonicalize()
        .map_err(|e| io_error("open", directory, e))?;
    for file in &formula.install.files {
        let path = directory.join(&file.path);
        let failed = |action| {
            let path = path.clone();
            move |error| io_error(action, &path, error)
        };
        let parent = path.parent().unwrap_or(directory);
        // Its directory is the vendor's, and is not made: one that moved in a new version is
        // then known.
        let real = parent.canonicalize().map_err(failed("write"))?;
        if !real.starts_with(&root) {
            return Err(InstallError::Formula {
                name: formula.package.name.clone(),
                problem: format!("install.file: `{}` is outside the package", file.path),
            });
        }
        let mut new = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(failed("write"))?;
        std::io::Write::write_all(&mut new, file.text.as_bytes()).map_err(failed("write"))?;
    }
    Ok(())
}

/// Where the files of a package may already be: installed in this environment or in
/// another one. What they hold is not trusted: each is compared with that of the artifact.
fn copies(paths: &Paths, name: &str) -> Vec<PathBuf> {
    let environments = paths.environments().into_iter();
    environments
        .map(|environment| environment.packages().join(name))
        .collect()
}

fn counted(twins: &Twins) -> Cloned {
    Cloned {
        files: twins.files,
        bytes: twins.bytes,
    }
}

/// What each file of a package holds, for `ferro audit`.
fn installed_files(directory: &Path) -> Result<Vec<ferro_model::InstalledFile>, InstallError> {
    Ok(ferro_security::digest_tree(directory)?
        .into_iter()
        // Not of the package.
        .filter(|entry| !is_mark(&entry.path, &entry.digest))
        .map(|entry| ferro_model::InstalledFile {
            path: entry.path,
            digest: entry.digest,
        })
        .collect())
}

/// An artifact ready to be extracted.
#[derive(Debug)]
struct Artifact {
    path: PathBuf,
    /// Not kept in the cache: deleted once used.
    temporary: bool,
}

impl Artifact {
    fn discard(self) {
        if self.temporary {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests;
