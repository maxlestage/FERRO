//! `ferro reproduce`: does a source always give the same package, and is the installed
//! one what its source gives? The package is built twice from the same verified source,
//! aside, in conditions that differ where they should not matter, and the two results
//! are compared file by file; then the installed one, when it was built from that
//! source, with the new build.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use ferro_build::{Change, Difference, Record, Side};
use ferro_cache::ArtifactCache;
use ferro_installer::{InstallError, Installer, Progress, Trial, Tried};
use ferro_model::{Formula, InstalledPackage};
use serde::Serialize;

use crate::pack::Archived;
use crate::{Error, Ferro, Target, plan};

/// What `ferro reproduce` is about to build.
#[derive(Clone, Debug)]
pub struct Subject {
    pub formula: Formula,
    pub registry: String,
    /// The installed package it is compared with: this version, built from this source.
    pub installed: Option<InstalledPackage>,
    /// Why the installed package is not compared, when there is one.
    pub apart: Option<String>,
}

/// A condition of the two builds.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Condition {
    pub what: &'static str,
    pub first: String,
    pub second: String,
}

/// The installed package, compared with a new build.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct InstalledCheck {
    /// `modified` (since it was installed, or in quarantine), before anything else;
    /// `same`; `unstable` (it differs only by what two builds of today differ by too);
    /// `toolchain` (what FERRO wrote down of its build is not the same); `undecided` (two
    /// builds of today differ in the same files, and not only by that); `different`.
    pub verdict: &'static str,
    pub differences: Vec<Difference>,
    /// The files that are no longer what was installed, their permissions included.
    pub modified: Vec<String>,
    /// FERRO took the permission to execute its files.
    pub quarantined: bool,
    /// What is not the same in what both were built with.
    pub changes: Vec<Change>,
    /// What the installed package was built with, when FERRO wrote it down.
    pub made_with: Option<Record>,
}

/// The report of `ferro reproduce`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Reproduction {
    pub name: String,
    pub version: String,
    pub registry: String,
    pub source_url: String,
    pub sha256: String,
    /// Both builds gave the same files.
    pub reproducible: bool,
    pub files: usize,
    /// What was made to differ between the two builds.
    pub conditions: Vec<Condition>,
    pub differences: Vec<Difference>,
    /// What this comparison does not show, and that is worth knowing.
    pub notes: Vec<String>,
    pub made_with: Record,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed: Option<InstalledCheck>,
    /// Where the logs of the builds are.
    pub logs: Vec<PathBuf>,
    /// The archive that was asked for: there is one when both builds gave the same files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub packed: Option<Archived>,
}

impl Reproduction {
    /// The source gives one package, and the installed one is it.
    pub fn proved(&self) -> bool {
        self.reproducible && self.installed.as_ref().is_none_or(|i| i.verdict == "same")
    }
}

impl Ferro {
    /// What `target` means for [`Ferro::reproduce`]: the installed package when it was
    /// built from source, in its version and from the formula it was built with, the one in
    /// use first, then those kept side by side; the formula of the registry otherwise.
    pub fn subject(&self, target: &Target) -> Result<Subject, Error> {
        let named = match target {
            Target::Package(spec) => {
                let fits = |p: &InstalledPackage| {
                    let version = ferro_model::parse_version(&p.version).ok();
                    p.built
                        && spec.registry.as_ref().is_none_or(|r| *r == p.registry)
                        && spec.version.as_ref().is_none_or(|asked| {
                            version.is_some_and(|version| asked.matches(&version))
                        })
                };
                let name = spec.name.as_str();
                let mut kept = self.db.kept_versions(name)?;
                // Without a version, the one in use is meant, however it was installed.
                kept.retain(|p| spec.version.is_some() && fits(p));
                kept.sort_by_key(|p| ferro_model::parse_version(&p.version).ok());
                self.db.installed(name)?.filter(fits).or(kept.pop())
            }
            Target::File(_) => None,
        };
        let kept = named.as_ref().and_then(|package| {
            let text = package.formula.as_deref()?;
            let formula = ferro_formula::parse_kept(text, &package.name).ok()?;
            Some((formula, package.registry.clone()))
        });
        let (formula, registry) = match kept {
            Some(kept) => kept,
            None => self.resolve(target)?,
        };
        let name = formula.package.name.clone();
        if !formula.platform.supports(self.platform) {
            let os = formula.platform.os.iter().map(ToString::to_string);
            let arch = formula.platform.arch.iter().map(ToString::to_string);
            return Err(Error::Unsupported {
                name,
                version: formula.package.version.clone(),
                platform: self.platform,
                supported: os.chain(arch).collect::<Vec<_>>().join(", "),
            });
        }
        if !plan::buildable(&formula) {
            return Err(Error::NotBuildable { name });
        }
        if !self.config.build.enabled {
            return Err(Error::CannotReproduce {
                name,
                reason: "building from source is turned off (`ferro config set build.enabled true` turns it on)".to_owned(),
            });
        }
        let needed = named.as_ref().is_some_and(|package| !package.explicit);
        if let Some(reason) = self.policy_refusal(&registry, &formula, true, needed)? {
            return Err(Error::CannotReproduce { name, reason });
        }
        // Built as an installation would: with what it needs.
        for dependency in &formula.dependencies.packages {
            let Ok(dependency) = ferro_model::Dependency::parse(dependency) else {
                continue;
            };
            let needed = dependency.name.as_str();
            if self.db.installed(needed)?.is_none() {
                return Err(Error::CannotReproduce {
                    name,
                    reason: format!("it needs {needed}, which is not installed"),
                });
            }
        }
        let mut subject = Subject {
            formula,
            registry,
            installed: None,
            apart: None,
        };
        let version = &subject.formula.package.version;
        let kept = self.db.kept(&name, version)?;
        if let Some(package) = kept.or(self.db.installed(&name)?) {
            let source = subject.formula.source.as_ref();
            let digest = source.and_then(|s| s.sha256.as_deref()).unwrap_or("");
            let kept = package.formula.as_deref();
            let kept = kept.and_then(|text| ferro_formula::parse_kept(text, &name).ok());
            if !package.built {
                subject.apart = Some(format!(
                    "the installed {name} {} is the one its project compiled: it is not compared with a build made here",
                    package.version
                ));
            } else if package.version != subject.formula.package.version
                || !package.sha256.eq_ignore_ascii_case(digest)
            {
                subject.apart = Some(format!(
                    "the installed {name} {} comes from another source: it is not compared",
                    package.version
                ));
            } else if package.registry != subject.registry {
                subject.apart = Some(format!(
                    "the installed {name} {} was built by the formula of {}, not by this one ({}): it is not compared",
                    package.version, package.registry, subject.registry
                ));
            } else if !kept.is_some_and(|kept| builds_alike(&kept, &subject.formula)) {
                subject.apart = Some(format!(
                    "the installed {name} {} was not built by this formula (its commands, its files or its dependencies are others): it is not compared",
                    package.version
                ));
            } else {
                subject.installed = Some(package);
            }
        }
        Ok(subject)
    }

    /// Builds the package twice, aside, and compares: nothing is installed. The caller
    /// has the user accept the builds first, as for an installation.
    pub fn reproduce(
        &mut self,
        subject: &Subject,
        progress: &mut dyn Progress,
    ) -> Result<Reproduction, Error> {
        self.reproduce_packed(subject, None, progress)
    }

    /// The same. When both builds agree, the package is written as an archive in `pack`.
    pub fn reproduce_packed(
        &mut self,
        subject: &Subject,
        pack: Option<&std::path::Path>,
        progress: &mut dyn Progress,
    ) -> Result<Reproduction, Error> {
        self.lock()?;
        let (name, registry) = (&subject.formula.package.name, &subject.registry);
        let there = self.db.installed(name)?;
        let needed = there.is_some_and(|package| !package.explicit);
        if let Some(reason) = self.policy_refusal(registry, &subject.formula, true, needed)? {
            let name = name.clone();
            return Err(Error::CannotReproduce { name, reason });
        }
        let directory = self
            .paths
            .tmp()
            .join(format!("reproduce-{}", std::process::id()));
        let result = self.reproduce_in(subject, &directory, pack, progress);
        let _ = ferro_platform::remove_tree(&directory);
        result
    }

    fn reproduce_in(
        &self,
        subject: &Subject,
        directory: &std::path::Path,
        pack: Option<&std::path::Path>,
        progress: &mut dyn Progress,
    ) -> Result<Reproduction, Error> {
        let formula = &subject.formula;
        let downloader = self.downloader()?;
        self.attest(formula, true, &downloader)?;
        let isolation = self.build_isolation()?;
        let cache = self.config.cache.enabled;
        let cache = cache.then(|| ArtifactCache::new(self.paths.cache()));
        let installer = Installer::new(&self.paths, &downloader, cache, self.platform)
            .with_jobs(self.config.build.jobs as usize)
            .with_isolation(isolation)
            .with_readable(
                self.config
                    .build
                    .readable
                    .iter()
                    .map(PathBuf::from)
                    .collect(),
            );
        let jobs = installer.jobs();
        // As long as each other: a path that ends up in a program then moves nothing
        // else in it, and can be shown to be the only difference.
        let trial = |number: usize, jobs: usize| Trial {
            directory: directory.join(["build-a", "build-b"][number - 1]),
            log: format!("reproduce-{number}"),
            jobs,
            reordered: number == 2,
        };
        let first = installer.try_build(&self.db, formula, &trial(1, jobs), progress)?;
        // Not the same moment, however it is written: a `.zip` counts by two seconds, and
        // some formats keep only whether a second is odd. Three seconds at most, unless the
        // clock was set back: then it is not waited for.
        for _ in 0..80 {
            if apart(&first.record, now()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let other = if jobs == 1 { 2 } else { jobs.div_ceil(2) };
        let second = installer.try_build(&self.db, formula, &trial(2, other), progress)?;

        let io = |source| Error::Io {
            action: "compare the builds in",
            path: directory.display().to_string(),
            source,
        };
        let differences = ferro_build::compare(side(&first), side(&second)).map_err(io)?;
        let mut notes = ferro_build::hidden(side(&first)).map_err(io)?;
        match first.record.isolation.as_deref() {
            Some(how) if how.starts_with("bubblewrap") => {}
            Some(_) => notes.push(
                "the second build could find what the first one left in the private directories macOS gives to the user (/var/folders)".to_owned(),
            ),
            None => notes.push(
                "nothing kept the second build from finding what the first one left on the disk: they were not isolated".to_owned(),
            ),
        }
        notes.extend(subject.apart.clone());
        let installed = match &subject.installed {
            Some(package) => {
                Some(self.compare_installed(package, [&first, &second], &differences)?)
            }
            None => None,
        };
        let source = formula.source.as_ref();
        let text = |value: Option<&String>| value.cloned().unwrap_or_default();
        let files = ferro_build::count(&first.package).map_err(io)?;
        let packed = match pack.filter(|_| differences.is_empty()) {
            Some(pack) => Some(self.pack(formula, &first, pack)?),
            None => None,
        };
        Ok(Reproduction {
            name: formula.package.name.clone(),
            version: formula.package.version.clone(),
            registry: subject.registry.clone(),
            source_url: text(source.and_then(|s| s.url.as_ref())),
            sha256: text(source.and_then(|s| s.sha256.as_ref())),
            reproducible: differences.is_empty(),
            files,
            packed,
            conditions: conditions(&first, &second),
            differences,
            notes,
            installed,
            logs: [1, 2]
                .map(|n| {
                    let package = &formula.package;
                    let name = format!("reproduce-{n}-{}-{}.log", package.name, package.version);
                    self.paths.logs().join(name)
                })
                .to_vec(),
            made_with: first.record,
        })
    }

    /// The installed package against two new builds of its source. `unstable`: what these
    /// do not agree on.
    fn compare_installed(
        &self,
        package: &InstalledPackage,
        [first, second]: [&Tried; 2],
        unstable: &[Difference],
    ) -> Result<InstalledCheck, Error> {
        let directory = self.paths.package_dir(&package.name, &package.version);
        let io = |source| Error::Io {
            action: "read",
            path: directory.display().to_string(),
            source,
        };
        let record: Option<Record> = package
            .made_with
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok());
        let mine = Side {
            directory: &directory,
            record: record.as_ref(),
        };
        let mut differences = ferro_build::compare(mine, side(first)).map_err(io)?;
        // Left by an installation that was cut short, and not of the package.
        let empty = ferro_security::Hasher::new().finish();
        differences.retain(|d| !ferro_installer::is_mark(d.path(), empty.as_str()));
        let modified = self.modified(package, record.as_ref(), &directory)?;
        let quarantined = self.db.quarantine(&package.name)?;
        let quarantined = quarantined.is_some_and(|q| q.version == package.version);
        let changes = record
            .as_ref()
            .map(|record| record.changes(&first.record))
            .unwrap_or_default();
        let known: BTreeSet<&str> = unstable.iter().map(Difference::path).collect();
        // A file that is what the second build gave is one the source gives.
        let others = match differences.is_empty() {
            true => Vec::new(),
            false => ferro_build::compare(mine, side(second)).map_err(io)?,
        };
        let mode = |d: &Difference| matches!(d, Difference::Mode { .. });
        let content = |d: &Difference| matches!(d, Difference::Content { .. });
        let mut only_unstable = true;
        for difference in &differences {
            // The content of a file and its permissions are looked at each on its own.
            let apart = |other: &Difference| {
                mode(difference) && content(other) || content(difference) && mode(other)
            };
            let path = difference.path();
            let given = !others.iter().any(|d| d.path() == path && !apart(d));
            only_unstable = only_unstable
                && known.contains(path)
                && (given
                    || content(difference)
                        && ferro_build::only_unstable(mine, side(first), side(second), path)
                            .map_err(io)?);
        }
        // Both new builds agree with another number of jobs: when it is that of the
        // installed package, it explains nothing.
        let tried = record
            .as_ref()
            .is_some_and(|r| r.jobs == second.record.jobs);
        let explains = |change: &Change| change.what != ferro_build::JOBS || !tried;
        let verdict = if !modified.is_empty() || quarantined {
            "modified"
        } else if differences.is_empty() {
            "same"
        } else if only_unstable {
            "unstable"
        } else if changes.iter().any(explains) {
            "toolchain"
        } else if differences.iter().any(|d| known.contains(d.path())) {
            "undecided"
        } else {
            "different"
        };
        Ok(InstalledCheck {
            verdict,
            differences,
            modified,
            quarantined,
            changes,
            made_with: record,
        })
    }

    /// The files of an installed package that are not what was installed: what they
    /// hold, or their permissions, which say nothing of its build.
    fn modified(
        &self,
        package: &InstalledPackage,
        record: Option<&Record>,
        directory: &std::path::Path,
    ) -> Result<Vec<String>, Error> {
        // A version kept side by side comes with its own.
        let kept = self.db.kept(&package.name, &package.version)?;
        let files = match kept {
            Some(kept) => kept.files,
            None => self.db.files(&package.name)?,
        };
        let recorded: BTreeMap<String, String> =
            files.into_iter().map(|f| (f.path, f.digest)).collect();
        let present: BTreeMap<String, String> = ferro_security::digest_tree(directory)
            .map_err(InstallError::from)?
            .into_iter()
            .filter(|e| !ferro_installer::is_mark(&e.path, &e.digest))
            .map(|e| (e.path, e.digest))
            .collect();
        let executables = record.and_then(|r| r.executables.as_ref());
        let names: BTreeSet<&String> = recorded.keys().chain(present.keys()).collect();
        let mut modified = Vec::new();
        for name in names {
            let path = directory.join(name);
            let mode = std::fs::symlink_metadata(&path)
                .ok()
                .filter(std::fs::Metadata::is_file)
                .map(|meta| meta.permissions().mode() & 0o7777);
            // FERRO gives a file it built one of two, and makes the commands executable.
            // That of a version kept side by side is called `tool@1.0.0`.
            let command = package.bins.iter().any(|bin| {
                bin == name || bin.strip_suffix(&package.version) == Some(&format!("{name}@"))
            });
            let executable = match executables {
                Some(executables) => Some(command || executables.contains(name)),
                None => command.then_some(true),
            };
            let expected = mode.is_none_or(|mode| match executable {
                Some(true) => mode == 0o755,
                Some(false) => mode == 0o644,
                None => mode == 0o755 || mode == 0o644,
            });
            // FERRO 0.7 and older did not write down what the files hold.
            if !recorded.is_empty() && recorded.get(name) != present.get(name) {
                modified.push(name.clone());
            } else if !expected {
                modified.push(format!("{name} (permissions)"));
            }
        }
        // A package that was built holds no directory but those of its files.
        let holds = |directory: &str| {
            let files = recorded.keys().chain(present.keys());
            files.into_iter().any(|name| name.starts_with(directory))
        };
        let mut pending = vec![String::new()];
        while let Some(inside) = pending.pop() {
            for entry in std::fs::read_dir(directory.join(&inside))
                .into_iter()
                .flatten()
                .flatten()
            {
                if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    continue;
                }
                let path = format!("{inside}{}/", entry.file_name().to_string_lossy());
                if holds(&path) {
                    pending.push(path);
                } else {
                    modified.push(path);
                }
            }
        }
        Ok(modified)
    }
}

/// Whether both formulas build the same package from the same source.
fn builds_alike(one: &Formula, other: &Formula) -> bool {
    one.build == other.build
        && one.install == other.install
        && one.dependencies == other.dependencies
}

/// Whether a build that starts at `now` writes other dates than `first`.
pub(crate) fn apart(first: &Record, now: u64) -> bool {
    now >= first.finished_at + 2 && now.saturating_sub(first.started_at) % 2 == 1
}

fn now() -> u64 {
    u64::try_from(ferro_db::now()).unwrap_or(0)
}

fn side(built: &Tried) -> Side<'_> {
    Side {
        directory: &built.package,
        record: Some(&built.record),
    }
}

/// What really was not the same for both builds.
fn conditions(first: &Tried, second: &Tried) -> Vec<Condition> {
    let time = |record: &Record| {
        let at = i64::try_from(record.started_at).unwrap_or(0);
        ferro_model::format_timestamp(at)
    };
    let mut conditions = vec![
        Condition {
            what: "directory",
            first: first.sources.display().to_string(),
            second: second.sources.display().to_string(),
        },
        Condition {
            what: "time",
            first: time(&first.record),
            second: time(&second.record),
        },
        Condition {
            what: "parallel jobs",
            first: first.record.jobs.to_string(),
            second: second.record.jobs.to_string(),
        },
    ];
    if second.reordered {
        conditions.push(Condition {
            what: "order of the files",
            first: "as extracted".to_owned(),
            second: "reversed".to_owned(),
        });
    }
    conditions
}
