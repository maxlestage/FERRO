//! Building a package from its sources: for an installation, or aside, to compare what
//! the same sources give twice (`ferro reproduce`).

use std::fs;
use std::path::{Path, PathBuf};

use ferro_archive::{Options as ExtractOptions, extract};
use ferro_formula::command_name;
use ferro_model::{ArchiveFormat, Formula};
use ferro_security::Sha256Hex;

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
}

impl Installer<'_> {
    /// The number of parallel jobs of a build.
    pub fn jobs(&self) -> usize {
        self.jobs
    }

    /// The package built for a transaction, into `staging`.
    pub(crate) fn build(
        &self,
        formula: &Formula,
        transaction: i64,
        staging: &Path,
        progress: &mut dyn Progress,
    ) -> Result<Compiled, InstallError> {
        let workshop = Workshop {
            sources: self.sources(transaction),
            temp: self
                .paths
                .tmp()
                .join(format!("txn-{transaction}-build-tmp")),
            log: self.build_log("build", formula),
            jobs: self.jobs,
            reordered: false,
        };
        let compiled = self.compile(formula, &workshop, staging, progress)?;
        let _ = fs::remove_dir_all(&workshop.sources);
        Ok(compiled)
    }

    /// Builds a package aside, as an installation would, and installs nothing.
    pub fn try_build(
        &self,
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
        let _ = fs::remove_dir_all(&package);
        let compiled = self.compile(formula, &workshop, &package, progress)?;
        crate::check_commands(&formula.package.name, &compiled.bins, &package)?;
        let _ = fs::remove_dir_all(&workshop.sources);
        Ok(Tried {
            package,
            record: compiled.record,
            sources: workshop.sources,
            reordered: compiled.reordered,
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

        // The sources: verified like any artifact, extracted safely.
        let archive = self.artifact(name, url, &digest, progress)?;
        progress.step(name, Step::Extract);
        let sources = &workshop.sources;
        let _ = fs::remove_dir_all(sources);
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
            // FERRO's own Cargo cache: dependencies fetched once, reused offline.
            cargo_home: Some(self.paths.root.join("build-cache").join("cargo")),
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
        let record = ferro_build::run(build, &root, &steps, &options)?;
        ferro_build::collect(&root, &formula.install.artifacts, staging)?;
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
