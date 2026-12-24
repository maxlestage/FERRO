//! The `[test]` commands of a formula, run. Installing a package runs nothing of it; this
//! is for whoever asks: `ferro verify --run`, `ferro formula check --run` and
//! `ferro formula bump --run`. The programs are those of others: they run with no network,
//! see nothing of the user, and write in a temporary home (`ferro_build::run_isolated`).

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ferro_build::{Contained, Isolation, run_isolated};
use ferro_config::Paths;
use ferro_model::InstalledPackage;
use ferro_registry::Severity;
use ferro_security::printable;
use serde::Serialize;

use crate::diagnose::binary_platform;
use crate::{Error, Ferro, VerifyReport};

/// How test commands run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Trying {
    /// The user accepts that they run with their rights where FERRO cannot isolate them.
    pub without_isolation: bool,
    /// How long each may take.
    pub limit: Duration,
}

impl Default for Trying {
    fn default() -> Self {
        Trying {
            without_isolation: false,
            limit: Duration::from_secs(60),
        }
    }
}

/// A test command, once run.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Tested {
    pub command: String,
    /// The first line it printed.
    pub said: String,
    /// Why it does not pass.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    pub milliseconds: u64,
}

/// The commands of an installed package, run.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct PackageTests {
    pub name: String,
    pub version: String,
    pub tests: Vec<Tested>,
    /// How many of its commands are programs, and not scripts.
    pub programs: usize,
    /// Its programs that are made for another system or processor.
    pub foreign: Vec<String>,
    /// It was not run because it is no longer what was installed.
    pub changed: bool,
    /// It was not run because it, or a package it needs, was withdrawn as dangerous.
    pub withdrawn: bool,
    /// What was withdrawn, of it or of what it needs, and does not keep it from running.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Why nothing was run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_run: Option<String>,
}

impl PackageTests {
    pub fn passed(&self) -> bool {
        !self.changed
            && !self.withdrawn
            && self.foreign.is_empty()
            && self.tests.iter().all(|t| t.problem.is_none())
    }
}

/// Where test commands run: what they find on their `PATH`, what they may read.
pub(crate) struct Bench {
    isolation: Option<Isolation>,
    limit: Duration,
    /// The commands of the packages.
    bin: PathBuf,
    path: Vec<PathBuf>,
    readable: Vec<PathBuf>,
}

impl Bench {
    /// The packages installed in `paths`, and the system.
    pub(crate) fn new(paths: &Paths, isolation: Option<Isolation>, limit: Duration) -> Bench {
        let bin = paths.bin();
        let system = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from);
        Bench {
            isolation,
            limit,
            path: [bin.clone()].into_iter().chain(system).collect(),
            readable: vec![paths.packages(), bin.clone()],
            bin,
        }
    }

    /// Runs `commands`, those of the package that has `own` commands, one after the other
    /// in `home`.
    pub(crate) fn run(&self, own: &[String], commands: &[String], home: &Path) -> Vec<Tested> {
        commands
            .iter()
            .map(|command| self.run_one(own, command, home))
            .collect()
    }

    fn run_one(&self, own: &[String], command: &str, home: &Path) -> Tested {
        let mut tested = Tested {
            command: printable(command, 300),
            said: String::new(),
            problem: None,
            milliseconds: 0,
        };
        let text = command.trim_start();
        let (first, rest) = text.split_at(text.find(char::is_whitespace).unwrap_or(text.len()));
        // The system may have one of the same name, and the shell too (`test`, `time`).
        if !own.iter().any(|name| name == first) {
            tested.problem = Some(format!(
                "`{}` is not a command of the package ({}): it would try another program",
                printable(first, 60),
                own.join(", ")
            ));
            return tested;
        }
        let program = self.bin.join(first).display().to_string();
        let line = format!("'{}'{rest}", program.replace('\'', "'\\''"));
        let args = ["-c".to_owned(), line];
        let what = Contained {
            program: "/bin/sh",
            args: &args,
            home,
            readable: &self.readable,
            path: &self.path,
            limit: self.limit,
        };
        let ended = std::fs::create_dir_all(home)
            .and_then(|()| run_isolated(self.isolation.as_ref(), &what));
        let ended = match ended {
            Ok(ended) => ended,
            Err(error) => {
                tested.problem = Some(format!("it cannot be run: {error}"));
                return tested;
            }
        };
        let lines = || ended.output.lines().map(|line| printable(line, 200));
        let mut lines = lines().filter(|line| !line.is_empty());
        tested.said = lines.next().unwrap_or_default();
        tested.milliseconds = u64::try_from(ended.took.as_millis()).unwrap_or(u64::MAX);
        if !ended.success() {
            let how = match ended.code {
                _ if ended.too_long => format!(
                    "still running after {} seconds: it was ended",
                    self.limit.as_secs()
                ),
                Some(code) => format!("it ended with code {code}"),
                None => "a signal ended it".to_owned(),
            };
            let end: Vec<String> = [tested.said.clone()].into_iter().chain(lines).collect();
            let end = end[end.len().saturating_sub(4)..].join(" / ");
            tested.problem = Some(match end.is_empty() {
                true => format!("{how}, and it printed nothing"),
                false => format!("{how}: {end}"),
            });
        }
        tested
    }
}

impl Ferro {
    /// How the programs of others will be isolated. Without isolation, the user has to have
    /// accepted it: `Ok(None)` then.
    pub fn trying(&self, how: Trying) -> Result<Option<Isolation>, Error> {
        match Isolation::detect() {
            Ok(isolation) => Ok(Some(isolation)),
            Err(_) if how.without_isolation => Ok(None),
            Err(reason) => Err(Error::TestsNotIsolated { reason }),
        }
    }

    /// Runs the test commands of the installed packages `names` (all of them when it is
    /// empty), several packages at a time, and looks at what their programs are made for.
    /// One that `report` found changed is not run, nor is one that was withdrawn as
    /// dangerous, or that needs such a one.
    pub fn verify_tests(
        &mut self,
        names: &[String],
        report: &VerifyReport,
        how: Trying,
    ) -> Result<Vec<PackageTests>, Error> {
        let isolation = self.trying(how)?;
        self.hold()?;
        let installed = self.db.all_installed()?;
        let mut packages = installed.clone();
        packages.retain(|package| names.is_empty() || names.contains(&package.name));
        let withdrawn: Vec<Withdrawn> = (packages.iter())
            .map(|package| self.withdrawn_with(package, &installed))
            .collect();
        let work = Work::new(
            self.paths
                .tmp()
                .join(format!("test-{}", std::process::id())),
        )?;
        let bench = Bench::new(&self.paths, isolation, how.limit);
        let changed = |package: &InstalledPackage| {
            let checks = report.packages.iter();
            let mut checks = checks.filter(|check| check.name == package.name);
            checks.any(|check| check.quarantined || check.verdict == "modified")
        };
        // In the order of their names, whichever ends first.
        let results = Mutex::new(vec![None; packages.len()]);
        let next = AtomicUsize::new(0);
        let platform = self.platform;
        let at_a_time = std::thread::available_parallelism().map_or(2, usize::from);
        std::thread::scope(|scope| {
            for _ in 0..at_a_time.min(packages.len()) {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(package) = packages.get(index) else {
                            break;
                        };
                        let home = work.0.join(index.to_string());
                        let gone = &withdrawn[index];
                        let tested = match (changed(package), &gone.dangerous) {
                            (false, Some(why)) => PackageTests {
                                withdrawn: true,
                                not_run: Some(why.clone()),
                                ..named(package)
                            },
                            (changed, _) => {
                                test_installed(package, changed, &bench, platform, &home)
                            }
                        };
                        let tested = PackageTests {
                            notes: gone.others.clone(),
                            ..tested
                        };
                        let _ = ferro_platform::remove_tree(&home);
                        if let Ok(mut results) = results.lock() {
                            results[index] = Some(tested);
                        }
                    }
                });
            }
        });
        let mut results: Vec<PackageTests> = (results.into_inner())
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .into_iter()
            .flatten()
            .collect();
        for name in names {
            if !results.iter().any(|tests| tests.name == *name) {
                results.push(PackageTests {
                    name: name.clone(),
                    not_run: Some("it is not a package of FERRO's registries".to_owned()),
                    ..PackageTests::default()
                });
            }
        }
        Ok(results)
    }

    /// What was withdrawn among `package` and all it needs, which its commands may run.
    fn withdrawn_with(
        &self,
        package: &InstalledPackage,
        installed: &[InstalledPackage],
    ) -> Withdrawn {
        let mut found = Withdrawn::default();
        let mut seen = BTreeSet::from([package.name.as_str()]);
        let mut pending = VecDeque::from([package]);
        while let Some(one) = pending.pop_front() {
            if let Some(withdrawal) = self.withdrawal_of(one) {
                let told = withdrawal.told(&one.registry);
                let told = match one.name == package.name {
                    true => told,
                    false => format!("it needs {} {}, and {told}", one.name, one.version),
                };
                match withdrawal.severity {
                    Severity::Dangerous if found.dangerous.is_none() => {
                        found.dangerous = Some(told);
                    }
                    _ => found.others.push(told),
                }
            }
            for name in &one.dependencies {
                if seen.insert(name) {
                    pending.extend(installed.iter().find(|other| other.name == *name));
                }
            }
        }
        found
    }
}

/// What was withdrawn of a package and of what it needs.
#[derive(Default)]
struct Withdrawn {
    /// Why it is not run.
    dangerous: Option<String>,
    others: Vec<String>,
}

fn named(package: &InstalledPackage) -> PackageTests {
    PackageTests {
        name: package.name.clone(),
        version: package.version.clone(),
        ..PackageTests::default()
    }
}

fn test_installed(
    package: &InstalledPackage,
    changed: bool,
    bench: &Bench,
    platform: ferro_model::Platform,
    home: &Path,
) -> PackageTests {
    let mut tests = named(package);
    if changed {
        tests.changed = true;
        tests.not_run = Some("it is no longer what was installed: nothing of it is run".to_owned());
        return tests;
    }
    for command in &package.bins {
        let Some(made_for) = binary_platform(&bench.bin.join(command)) else {
            continue;
        };
        tests.programs += 1;
        if !made_for.runs_on(platform.os, platform.arch) {
            let made_for = made_for.describe();
            tests
                .foreign
                .push(format!("`{command}` is made for {made_for}"));
        }
    }
    let formula = package.formula.as_deref();
    let formula = formula.and_then(|text| ferro_formula::parse(text, &package.name).ok());
    let commands = formula.and_then(|formula| formula.test);
    match commands {
        Some(test) if !test.commands.is_empty() => {
            tests.tests = bench.run(&package.bins, &test.commands, home);
        }
        _ => tests.not_run = Some(NO_TEST.to_owned()),
    }
    tests
}

pub(crate) const NO_TEST: &str = "its formula has no test command";

/// A directory that goes when it is no longer used, whatever is in it.
pub(crate) struct Work(pub(crate) PathBuf);

impl Work {
    /// Makes it, empty, by the name the system knows it by.
    pub(crate) fn new(directory: PathBuf) -> Result<Work, Error> {
        let io = |source| Error::Io {
            action: "create",
            path: directory.display().to_string(),
            source,
        };
        ferro_platform::remove_tree(&directory).map_err(io)?;
        std::fs::create_dir_all(&directory).map_err(io)?;
        Ok(Work(directory.canonicalize().map_err(io)?))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = ferro_platform::remove_tree(&self.0);
    }
}
