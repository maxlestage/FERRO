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

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ferro_archive::{ArchiveError, Options as ExtractOptions, extract};
use ferro_cache::{ArtifactCache, CacheError};
use ferro_config::Paths;
use ferro_db::{Database, DbError, now};
use ferro_downloader::{DownloadError, Downloader};
use ferro_formula::command_name;
use ferro_model::{
    ArchiveFormat, Formula, InstalledPackage, PackageState, Platform, Snapshot, TransactionStatus,
};
use ferro_security::{SecurityError, Sha256Hex, verify_file};

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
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
        "{name} has no precompiled binary for {platform}: building from source arrives with the build engine"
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
    #[error("{name} is needed by {}: uninstall {} first, or use --force", by.join(", "), if by.len() == 1 { "it" } else { "them" })]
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
}

/// A [`Progress`] that shows nothing.
#[derive(Debug, Default)]
pub struct Silent;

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
        // Staging and backup directories never outlive the transaction.
        let _ = fs::remove_dir_all(self.staging(transaction));
        let _ = fs::remove_dir_all(self.backup(transaction));
        let _ = fs::remove_dir_all(self.sources(transaction));
        match &result {
            Ok(package) => {
                db.finish(transaction, TransactionStatus::Committed, None)?;
                // What it changed, to undo it later.
                db.set_snapshot(
                    transaction,
                    &Snapshot {
                        package: state(package),
                        previous: previous.as_ref().map(state),
                    },
                )?;
                if let Some(reverted) = request.reverts {
                    db.mark_reverted(reverted, transaction)?;
                }
                tracing::info!(package = name, version, "installed {}", package.name);
            }
            Err(error) => {
                db.finish(
                    transaction,
                    TransactionStatus::Failed,
                    Some(&error.to_string()),
                )?;
                // The caller reports the error; the log file keeps it.
                tracing::info!(package = name, version, "installation failed: {error}");
            }
        }
        result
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

    fn staging(&self, transaction: i64) -> PathBuf {
        self.paths.tmp().join(format!("txn-{transaction}"))
    }

    fn backup(&self, transaction: i64) -> PathBuf {
        self.paths.tmp().join(format!("txn-{transaction}-previous"))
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
        let staging = self.staging(transaction);
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging).map_err(|e| io_error("create", &staging, e))?;

        // 1 to 2. The files of the package, in a staging directory, never in place:
        // a precompiled artifact extracted, or a build from source.
        let started = std::time::Instant::now();
        let mut digested = None;
        let (bin_paths, source_url, digest) = if request.build {
            self.build(request, transaction, &staging, progress)?
        } else if let Some(prepared) = self.take_prepared(formula) {
            // Extracted ahead: its directory becomes the staging one.
            fs::remove_dir(&staging).map_err(|e| io_error("replace", &staging, e))?;
            fs::rename(&prepared.directory, &staging)
                .map_err(|e| io_error("move", &prepared.directory, e))?;
            digested = Some(prepared.files);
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
            self.unpack(formula, &staging, progress)?
        };

        // 3. Validated: every declared command is there, inside the package.
        let root = staging
            .canonicalize()
            .map_err(|e| io_error("open", &staging, e))?;
        for bin in &bin_paths {
            let missing = || InstallError::MissingCommand {
                name: name.to_owned(),
                bin: bin.clone(),
            };
            let path = staging.join(bin).canonicalize().map_err(|_| missing())?;
            if !path.starts_with(&root) || !path.is_file() {
                return Err(missing());
            }
            ferro_platform::make_executable(&path).map_err(|e| io_error("mark", &path, e))?;
        }

        // What each file holds, for `ferro audit`: taken before the package moves into
        // place, once nothing changes it any more.
        tracing::debug!(package = name, "files ready in {:?}", started.elapsed());
        let started = std::time::Instant::now();
        let files = match digested {
            Some(files) => files,
            None => installed_files(&staging)?,
        };

        tracing::debug!(package = name, "files digested in {:?}", started.elapsed());
        let started = std::time::Instant::now();
        // 4. Committed: from here on, each change registers how to undo it.
        progress.step(name, Step::Install);
        let mut undo = Undo::default();
        let destination = self.paths.package_dir(name, version);
        let backup = self.backup(transaction);
        fs::create_dir_all(&backup).map_err(|e| io_error("create", &backup, e))?;
        // The installed version steps aside (the same version, or another one).
        let mut replaced = Vec::new();
        if let Some(previous) = previous {
            replaced.push(self.paths.package_dir(name, &previous.version));
        }
        if !replaced.contains(&destination) && destination.exists() {
            // Left behind by an interrupted FERRO: not recorded, in the way.
            replaced.push(destination.clone());
        }
        for (index, directory) in replaced.iter().enumerate().filter(|(_, d)| d.exists()) {
            let aside = backup.join(index.to_string());
            fs::rename(directory, &aside).map_err(|e| io_error("move", directory, e))?;
            let (from, to) = (aside, directory.clone());
            undo.push(move || {
                let _ = fs::rename(&from, &to);
            });
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|e| io_error("create", parent, e))?;
        }
        fs::rename(&staging, &destination).map_err(|e| io_error("install", &destination, e))?;
        {
            let destination = destination.clone();
            undo.push(move || {
                let _ = fs::remove_dir_all(&destination);
            });
        }

        // The commands, linked into bin/. Links of the previous version go away,
        // including those of commands the new version no longer has.
        let bin_dir = self.paths.bin();
        fs::create_dir_all(&bin_dir).map_err(|e| io_error("create", &bin_dir, e))?;
        let mut stale: Vec<String> = previous.map(|p| p.bins.clone()).unwrap_or_default();
        stale.extend(commands.iter().cloned());
        stale.sort();
        stale.dedup();
        for command in &stale {
            let link = bin_dir.join(command);
            let Ok(meta) = fs::symlink_metadata(&link) else {
                continue;
            };
            let old_target = meta
                .file_type()
                .is_symlink()
                .then(|| fs::read_link(&link).ok())
                .flatten();
            fs::remove_file(&link).map_err(|e| io_error("replace", &link, e))?;
            if let Some(target) = old_target {
                undo.push(move || {
                    let _ = fs::remove_file(&link);
                    let _ = ferro_platform::symlink(&target, &link);
                });
            }
        }
        for (bin, command) in bin_paths.iter().zip(commands) {
            let link = bin_dir.join(command);
            ferro_platform::symlink(&destination.join(bin), &link)
                .map_err(|e| io_error("link", &link, e))?;
            undo.push(move || {
                let _ = fs::remove_file(&link);
            });
        }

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
            explicit: request.explicit || previous.is_some_and(|p| p.explicit),
            installed_at: now(),
            formula: Some(ferro_formula::to_toml(formula)),
            built: request.build,
            signed_by: request.signed_by.map(str::to_owned),
            attestation: request.attestation.map(str::to_owned),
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
        if side_by_side {
            db.record_kept(&package)?;
        } else {
            db.record_installed(&package)?;
        }
        undo.commit();
        tracing::debug!(package = name, "recorded in {:?}", started.elapsed());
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
            "audit-{}-{}",
            formula.package.name, formula.package.version
        ));
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging).map_err(|e| io_error("create", &staging, e))?;
        let files = self
            .unpack(formula, &staging, progress)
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
        let placed = place_artifact(formula, binary, format, &artifact.path, staging);
        artifact.discard();
        placed?;
        Ok((formula.install.bin.clone(), binary.url.clone(), digest))
    }

    /// The package built from its sources: the source archive verified and extracted,
    /// the build run, its artifacts copied into `staging` under their file names.
    fn build(
        &self,
        request: Request<'_>,
        transaction: i64,
        staging: &Path,
        progress: &mut dyn Progress,
    ) -> Result<(Vec<String>, String, Sha256Hex), InstallError> {
        let formula = request.formula;
        let name = formula.package.name.as_str();
        let version = formula.package.version.as_str();
        let formula_problem = |problem: &str| InstallError::Formula {
            name: name.to_owned(),
            problem: problem.to_owned(),
        };
        let build = formula
            .build
            .as_ref()
            .ok_or_else(|| formula_problem("it has no [build]"))?;
        let source = formula
            .source
            .as_ref()
            .ok_or_else(|| formula_problem("it has no [source]"))?;
        let url = source
            .url
            .as_deref()
            .ok_or_else(|| formula_problem("source.url is missing"))?;
        let digest = Sha256Hex::parse(source.sha256.as_deref().unwrap_or(""))
            .map_err(|e| formula_problem(&e.to_string()))?;
        let format = ArchiveFormat::from_url(url)
            .ok_or_else(|| formula_problem("the format of its source archive is unknown"))?;
        ferro_build::tool_available(build)?;
        let steps = ferro_build::steps(build, self.jobs)?;

        // The sources: verified like any artifact, extracted safely.
        let archive = self.artifact(name, url, &digest, progress)?;
        progress.step(name, Step::Extract);
        let sources = self.sources(transaction);
        let _ = fs::remove_dir_all(&sources);
        extract(&archive.path, format, &sources, &ExtractOptions::default())?;
        archive.discard();
        let root = single_directory(&sources);

        progress.step(name, Step::Build);
        let options = ferro_build::Options {
            jobs: self.jobs,
            log: self
                .paths
                .logs()
                .join(format!("build-{name}-{version}.log")),
            label: format!("{name} {version}"),
            temp: self
                .paths
                .tmp()
                .join(format!("txn-{transaction}-build-tmp")),
            // FERRO's own Cargo cache: dependencies fetched once, reused offline.
            cargo_home: Some(self.paths.root.join("build-cache").join("cargo")),
            isolation: self.isolation.clone(),
            // Tools installed by FERRO, which a build may use.
            readable: [self.paths.packages(), self.paths.bin()]
                .into_iter()
                .chain(self.readable.iter().cloned())
                .collect(),
        };
        tracing::info!(
            package = name,
            version,
            isolated = self.isolation.is_some(),
            "building from source"
        );
        ferro_build::run(build, &root, &steps, &options)?;
        ferro_build::collect(&root, &formula.install.artifacts, staging)?;
        let _ = fs::remove_dir_all(&sources);
        // A built package holds its artifacts by file name.
        let bins = formula
            .install
            .bin
            .iter()
            .filter_map(|bin| command_name(bin).map(str::to_owned))
            .collect();
        Ok((bins, url.to_owned(), digest))
    }

    fn sources(&self, transaction: i64) -> PathBuf {
        self.paths.tmp().join(format!("txn-{transaction}-sources"))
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
    /// packages. Returns how many artifacts were downloaded.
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
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut fetched = 0;
        std::thread::scope(|scope| {
            for _ in 0..parallel {
                let sender = sender.clone();
                let (next, work) = (&next, &work);
                scope.spawn(move || {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some((formula, url, digest, extract)) = work.get(index) else {
                            break;
                        };
                        let name = formula.package.name.as_str();
                        let downloaded = cache.lookup(digest).is_none();
                        match self.artifact(name, url, digest, &mut Silent) {
                            Ok(artifact) => {
                                if downloaded {
                                    let _ = sender.send((name, true));
                                }
                                if *extract {
                                    self.prepare(formula, digest, artifact);
                                }
                            }
                            Err(error) => {
                                tracing::info!(package = name, "download ahead failed: {error}");
                                let _ = sender.send((name, false));
                            }
                        }
                    }
                });
            }
            drop(sender);
            // Reported here, as they end: `progress` stays on this thread.
            for (name, verified) in receiver {
                fetched += usize::from(verified);
                progress.prefetched(name, verified);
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
            place_artifact(formula, binary, format, &artifact.path, &directory)?;
            installed_files(&directory)
        })();
        artifact.discard();
        match result {
            Ok(files) => {
                let prepared = Prepared {
                    version: version.to_owned(),
                    digest: digest.clone(),
                    directory,
                    files,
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
            .download(url, &file, &mut |received, total| {
                progress.downloading(name, received, total);
            })?;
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
            let path = cache.store(&file, digest)?;
            let _ = fs::remove_file(&file);
            return Ok(Artifact {
                path,
                temporary: false,
            });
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
        let result = self.remove(db, &package, transaction);
        match &result {
            Ok(()) => {
                db.finish(transaction, TransactionStatus::Committed, None)?;
                db.set_snapshot(
                    transaction,
                    &Snapshot {
                        package: state(&package),
                        previous: None,
                    },
                )?;
                if let Some(reverted) = reverts {
                    db.mark_reverted(reverted, transaction)?;
                }
            }
            Err(error) => db.finish(
                transaction,
                TransactionStatus::Failed,
                Some(&error.to_string()),
            )?,
        }
        result.map(|()| {
            tracing::info!(package = name, "uninstalled");
            package
        })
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
        let _ = fs::remove_dir_all(self.staging(transaction));
        let _ = fs::remove_dir_all(self.backup(transaction));
        let _ = fs::remove_dir_all(self.sources(transaction));
        let error = result.as_ref().err().map(ToString::to_string);
        let status = if error.is_none() {
            TransactionStatus::Committed
        } else {
            TransactionStatus::Failed
        };
        db.finish(transaction, status, error.as_deref())?;
        result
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
        let directory = self.paths.package_dir(name, version);
        let result = (|| {
            for command in &kept.bins {
                let link = self.paths.bin().join(command);
                if fs::read_link(&link).is_ok_and(|target| target.starts_with(&directory)) {
                    fs::remove_file(&link).map_err(|e| io_error("remove", &link, e))?;
                }
            }
            if directory.exists() {
                let trash = self.paths.tmp().join(format!("txn-{transaction}-removed"));
                fs::create_dir_all(self.paths.tmp()).map_err(|e| io_error("create", &trash, e))?;
                fs::rename(&directory, &trash).map_err(|e| io_error("remove", &directory, e))?;
                fs::remove_dir_all(&trash).map_err(|e| io_error("remove", &trash, e))?;
            }
            db.forget_kept(name, version)?;
            Ok(())
        })();
        let error = result.as_ref().err().map(ToString::to_string);
        let status = if error.is_none() {
            TransactionStatus::Committed
        } else {
            TransactionStatus::Failed
        };
        db.finish(transaction, status, error.as_deref())?;
        result.map(|()| kept)
    }

    /// Makes a kept version the active one: its commands take the plain names, and
    /// the version active until now is kept side by side (`<command>@<version>`).
    /// Returns the new active version and the one now kept.
    pub fn switch(
        &self,
        db: &mut Database,
        name: &str,
        version: &str,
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
        let commands_of =
            |package: &InstalledPackage| -> Result<Vec<(String, String)>, InstallError> {
                let text = package.formula.as_deref().ok_or_else(|| {
                    cannot(format!(
                        "{} {} was installed without its formula being kept",
                        package.name, package.version
                    ))
                })?;
                let formula =
                    ferro_formula::parse(text, name).map_err(|e| cannot(e.to_string()))?;
                formula
                    .install
                    .bin
                    .iter()
                    .map(|bin| {
                        command_name(bin)
                            .map(|command| (command.to_owned(), bin.clone()))
                            .ok_or_else(|| {
                                cannot(format!("`{bin}` is not a path inside the package"))
                            })
                    })
                    .collect()
            };
        let old = commands_of(&active)?;
        let new = commands_of(&kept)?;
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
        let transaction = db.begin("switch", name, version)?;
        let bin = self.paths.bin();
        let (active_dir, kept_dir) = (
            self.paths.package_dir(name, &active.version),
            self.paths.package_dir(name, version),
        );
        let mut undo = Undo::default();
        let result = (|| {
            // Every link involved goes, then comes back pointing where it now must.
            let mut gone: Vec<PathBuf> = Vec::new();
            let links = old
                .iter()
                .map(|(c, _)| c.clone())
                .chain(new.iter().map(|(c, _)| format!("{c}@{version}")))
                .chain(new.iter().map(|(c, _)| c.clone()))
                .chain(old.iter().map(|(c, _)| format!("{c}@{}", active.version)));
            for command in links {
                let link = bin.join(&command);
                if gone.contains(&link) {
                    continue;
                }
                let Ok(meta) = fs::symlink_metadata(&link) else {
                    continue;
                };
                let target = fs::read_link(&link).ok();
                let ours = target
                    .as_ref()
                    .is_some_and(|t| t.starts_with(self.paths.packages().join(name)));
                if !meta.file_type().is_symlink() || !ours {
                    return Err(InstallError::UnmanagedFile {
                        name: name.to_owned(),
                        path: link.display().to_string(),
                    });
                }
                fs::remove_file(&link).map_err(|e| io_error("replace", &link, e))?;
                gone.push(link.clone());
                undo.push(move || {
                    let _ = fs::remove_file(&link);
                    if let Some(target) = target {
                        let _ = ferro_platform::symlink(&target, &link);
                    }
                });
            }
            let mut make = |command: String, path: PathBuf| -> Result<(), InstallError> {
                let link = bin.join(command);
                ferro_platform::symlink(&path, &link).map_err(|e| io_error("link", &link, e))?;
                undo.push(move || {
                    let _ = fs::remove_file(&link);
                });
                Ok(())
            };
            for (command, path) in &new {
                make(command.clone(), kept_dir.join(path))?;
            }
            for (command, path) in &old {
                make(
                    format!("{command}@{}", active.version),
                    active_dir.join(path),
                )?;
            }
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
            db.record_installed(&now_active)?;
            db.record_kept(&now_kept)?;
            db.forget_kept(name, version)?;
            Ok((now_active, now_kept))
        })();
        let error = result.as_ref().err().map(ToString::to_string);
        if error.is_none() {
            undo.commit();
        }
        db.finish(
            transaction,
            if error.is_none() {
                TransactionStatus::Committed
            } else {
                TransactionStatus::Failed
            },
            error.as_deref(),
        )?;
        result
    }

    fn remove(
        &self,
        db: &mut Database,
        package: &InstalledPackage,
        transaction: i64,
    ) -> Result<(), InstallError> {
        let directory = self.paths.package_dir(&package.name, &package.version);
        // Only the links that lead into the package: a file the user put there
        // under the same name is not FERRO's to delete.
        let own = self.paths.packages().join(&package.name);
        for command in &package.bins {
            let link = self.paths.bin().join(command);
            if fs::read_link(&link).is_ok_and(|target| target.starts_with(&own)) {
                fs::remove_file(&link).map_err(|e| io_error("remove", &link, e))?;
            }
        }
        if directory.exists() {
            // Moved away in one step, then deleted: never half a package in place.
            let trash = self.paths.tmp().join(format!("txn-{transaction}-removed"));
            fs::create_dir_all(self.paths.tmp()).map_err(|e| io_error("create", &trash, e))?;
            fs::rename(&directory, &trash).map_err(|e| io_error("remove", &directory, e))?;
            fs::remove_dir_all(&trash).map_err(|e| io_error("remove", &trash, e))?;
        }
        let _ = fs::remove_dir(&own);
        db.forget_installed(&package.name)?;
        Ok(())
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

/// The only directory inside `directory`, if that is all it holds (source archives
/// usually wrap everything in one); `directory` otherwise.
fn single_directory(directory: &Path) -> PathBuf {
    let entries: Vec<PathBuf> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    match entries.as_slice() {
        [only] if only.is_dir() => only.clone(),
        _ => directory.to_path_buf(),
    }
}

/// What a package was installed from, for the history.
fn state(package: &InstalledPackage) -> PackageState {
    PackageState {
        version: package.version.clone(),
        formula: package.formula.clone(),
        registry: package.registry.clone(),
        explicit: package.explicit,
    }
}

/// The files of a precompiled package from its verified artifact, into
/// `directory`: an archive extracted, or a bare executable copied under its command.
pub fn place_artifact(
    formula: &Formula,
    binary: &ferro_model::Binary,
    format: ArchiveFormat,
    artifact: &Path,
    directory: &Path,
) -> Result<(), InstallError> {
    if format == ArchiveFormat::Binary {
        let target = directory.join(&formula.install.bin[0]);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| io_error("create", parent, e))?;
        }
        fs::copy(artifact, &target).map_err(|e| io_error("copy", &target, e))?;
    } else {
        let options = ExtractOptions {
            strip_components: binary.strip_components,
            // pnpm has some; they become copies.
            hard_links: true,
            ..ExtractOptions::default()
        };
        extract(artifact, format, directory, &options)?;
    }
    Ok(())
}

/// What each file of a package holds, for `ferro audit`.
fn installed_files(directory: &Path) -> Result<Vec<ferro_model::InstalledFile>, InstallError> {
    Ok(ferro_security::digest_tree(directory)?
        .into_iter()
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
