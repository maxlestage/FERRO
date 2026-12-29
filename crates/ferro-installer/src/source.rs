//! Building a package from its sources: for an installation, or aside, to compare what
//! the same sources give twice (`ferro reproduce`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use ferro_archive::{Options as ExtractOptions, extract};
use ferro_db::Database;
use ferro_formula::command_name;
use ferro_model::{ArchiveFormat, Dependency, Formula};
use ferro_security::{Hasher, Sha256Hex, digest_tree};

use crate::recover::Room;
use crate::{InstallError, Installer, Progress, Step, io_error};

/// Where a build takes place, and what is particular to it.
struct Workshop {
    sources: PathBuf,
    temp: PathBuf,
    log: PathBuf,
    jobs: usize,
    /// The files of the sources listed in another order, where the disk allows it.
    reordered: bool,
}

/// What a build gave.
pub(crate) struct Compiled {
    /// The commands of the package, inside it.
    pub bins: Vec<String>,
    pub url: String,
    pub digest: Sha256Hex,
    /// What it was made with.
    pub record: ferro_build::Record,
    /// The files of its sources were listed in another order.
    reordered: bool,
}

/// What `ferro reproduce` changes between two builds, and should change nothing.
#[derive(Clone, Debug)]
pub struct Trial {
    /// The directory of this build, removed by the caller.
    pub directory: PathBuf,
    /// Of its log: `build`, `reproduce-1`…
    pub log: String,
    pub jobs: usize,
    pub reordered: bool,
}

/// The package a trial made.
#[derive(Clone, Debug)]
pub struct Tried {
    /// The files of the package, as an installation would place them.
    pub package: PathBuf,
    pub record: ferro_build::Record,
    /// Where its sources were, on the disk.
    pub sources: PathBuf,
    /// The files of its sources were really listed in another order.
    pub reordered: bool,
    /// The texts of its licence, which its sources hold.
    pub notices: Vec<PathBuf>,
}

/// The texts of the licence of a source, copied into `to`.
fn notices(sources: &Path, to: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(single_directory(sources))? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let name = name.to_uppercase();
        let starts = [
            "LICENSE",
            "LICENCE",
            "COPYING",
            "COPYRIGHT",
            "NOTICE",
            "UNLICENSE",
        ];
        let is_one = starts.iter().any(|start| name.starts_with(start));
        if is_one && path.symlink_metadata()?.is_file() {
            found.push(path);
        }
    }
    found.sort();
    std::fs::create_dir_all(to)?;
    for path in &mut found {
        let copy = to.join(path.file_name().unwrap_or_default());
        std::fs::copy(&*path, &copy)?;
        *path = copy;
    }
    Ok(found)
}

impl Installer<'_> {
    /// The number of parallel jobs of a build.
    pub fn jobs(&self) -> usize {
        self.jobs
    }

    /// The package built for a transaction, into `staging`.
    pub(crate) fn build(
        &self,
        db: &Database,
        formula: &Formula,
        room: &Room,
        progress: &mut dyn Progress,
    ) -> Result<Compiled, InstallError> {
        let workshop = Workshop {
            sources: room.sources.clone(),
            temp: room.build.clone(),
            log: self.build_log("build", formula),
            jobs: self.jobs,
            reordered: false,
        };
        let compiled = self.compile(db, formula, &workshop, &room.staging, progress)?;
        let _ = ferro_platform::remove_tree(&workshop.sources);
        Ok(compiled)
    }

    /// Builds a package aside, as an installation would, and installs nothing.
    pub fn try_build(
        &self,
        db: &Database,
        formula: &Formula,
        trial: &Trial,
        progress: &mut dyn Progress,
    ) -> Result<Tried, InstallError> {
        let workshop = Workshop {
            sources: trial.directory.join("sources"),
            temp: trial.directory.join("tmp"),
            log: self.build_log(&trial.log, formula),
            jobs: trial.jobs,
            reordered: trial.reordered,
        };
        let package = trial.directory.join("package");
        let _ = ferro_platform::remove_tree(&package);
        let compiled = self.compile(db, formula, &workshop, &package, progress)?;
        crate::check_commands(&formula.package.name, &compiled.bins, &[], &package)?;
        let notices = notices(&workshop.sources, &trial.directory.join("notices"))
            .map_err(|e| io_error("read", &workshop.sources, e))?;
        let _ = ferro_platform::remove_tree(&workshop.sources);
        Ok(Tried {
            package,
            record: compiled.record,
            sources: workshop.sources,
            reordered: compiled.reordered,
            notices,
        })
    }

    fn build_log(&self, kind: &str, formula: &Formula) -> PathBuf {
        let package = &formula.package;
        self.paths
            .logs()
            .join(format!("{kind}-{}-{}.log", package.name, package.version))
    }

    /// The package built from its sources: the source archive verified and extracted,
    /// the build run, its artifacts copied into `staging` under their file names.
    fn compile(
        &self,
        db: &Database,
        formula: &Formula,
        workshop: &Workshop,
        staging: &Path,
        progress: &mut dyn Progress,
    ) -> Result<Compiled, InstallError> {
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
        let steps = ferro_build::steps(build, workshop.jobs)?;
        if steps.iter().any(|step| step.network) {
            // Cargo asks its own registry, and no mirror holds what it gives.
            self.downloader
                .allowed(&format!("the registry of Cargo, to build {name},"))?;
        }

        // The sources: verified like any artifact, extracted safely.
        let archive = self.artifact(name, url, &digest, progress)?;
        progress.step(name, Step::Extract);
        let sources = &workshop.sources;
        ferro_platform::remove_tree(sources).map_err(|e| io_error("empty", sources, e))?;
        let options = ExtractOptions {
            dates: true,
            ..ExtractOptions::default()
        };
        let extracted = extract(&archive.path, format, sources, &options)?;
        archive.discard();
        let reordered = workshop.reordered
            && ferro_build::list_otherwise(sources).map_err(|e| io_error("sort", sources, e))?;
        let root = single_directory(sources);

        progress.step(name, Step::Build);
        let options = ferro_build::Options {
            jobs: workshop.jobs,
            log: workshop.log.clone(),
            label: format!("{name} {version}"),
            temp: workshop.temp.clone(),
            // Crates downloaded once, and nothing else that builds share.
            downloads: Some(ferro_build::shared_downloads(&self.paths.root)),
            cargo_homes: ferro_build::cargo_homes(),
            packages: self.used(db, formula)?,
            isolation: self.isolation.clone(),
            // Tools installed by FERRO, which a build may use.
            readable: [self.paths.packages(), self.paths.bin()]
                .into_iter()
                .chain(self.readable.iter().cloned())
                .collect(),
            source_date: ferro_build::source_date(extracted.newest),
        };
        tracing::info!(
            package = name,
            version,
            isolated = self.isolation.is_some(),
            "building from source"
        );
        let mut record = ferro_build::run(build, &root, &steps, &options)?;
        let seen = record.paths.first().map_or(root.clone(), PathBuf::from);
        let artifacts = &formula.install.artifacts;
        record.executables = Some(ferro_build::collect(&root, &seen, artifacts, staging)?);
        // A built package holds its artifacts by file name.
        let bins = formula
            .install
            .bin
            .iter()
            .filter_map(|bin| command_name(bin).map(str::to_owned))
            .collect();
        Ok(Compiled {
            bins,
            url: url.to_owned(),
            digest,
            record,
            reordered,
        })
    }

    /// The installed packages the formula depends on, and those they depend on, with a
    /// digest of what their files hold now.
    fn used(
        &self,
        db: &Database,
        formula: &Formula,
    ) -> Result<Vec<ferro_build::Package>, InstallError> {
        let name = |dependency: &String| {
            let dependency = Dependency::parse(dependency).ok()?;
            Some(dependency.name.as_str().to_owned())
        };
        let mut found = BTreeMap::new();
        let mut left: Vec<String> = formula
            .dependencies
            .packages
            .iter()
            .filter_map(name)
            .collect();
        while let Some(needed) = left.pop() {
            if found.contains_key(&needed) {
                continue;
            }
            let Some(package) = db.installed(&needed)? else {
                continue;
            };
            let directory = self.paths.package_dir(&package.name, &package.version);
            let mut hasher = Hasher::new();
            for file in digest_tree(&directory)? {
                hasher.update(format!("{}\0{}\n", file.path, file.digest).as_bytes());
            }
            left.extend(package.dependencies.iter().filter_map(name));
            found.insert(
                needed,
                ferro_build::Package {
                    name: package.name,
                    version: package.version,
                    digest: hasher.finish().to_string(),
                },
            );
        }
        Ok(found.into_values().collect())
    }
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
