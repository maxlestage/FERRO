//! The checks of `ferro doctor` that look beyond FERRO itself: the `PATH` and the
//! commands other tools installed, files FERRO does not know, broken dependencies,
//! permissions, disk space, leftovers and binaries built for another machine. Each
//! problem comes with the correction FERRO proposes; `ferro doctor --fix` applies
//! them, after showing them, and never deletes what it did not install.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ferro_model::{Arch, InstalledPackage, Os};

use crate::doctor::{Check, Status};
use crate::graph::kept_id;
use crate::plan::Asking;
use crate::{Error, Ferro, InstallOptions, Target};

/// A correction `ferro doctor --fix` can apply.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Fix {
    /// Create the directories of FERRO that are missing.
    CreateDirectories,
    /// What `ferro cleanup` does: leftovers of interrupted operations.
    Cleanup,
    /// Install these packages again, at their version.
    Reinstall(Vec<String>),
    /// Install these missing dependencies.
    InstallMissing(Vec<String>),
    /// Take write access away from group and others, and the set-user and
    /// set-group bits, on these files of FERRO.
    Permissions(Vec<PathBuf>),
    /// Remove these leftovers of FERRO (directories of packages it no longer has,
    /// service files of packages that are gone).
    Remove(Vec<PathBuf>),
}

impl Fix {
    /// What it does, in a few words.
    pub fn describe(&self) -> String {
        let list = |items: &[String]| items.join(", ");
        let paths = |items: &[PathBuf]| {
            items
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };
        match self {
            Fix::CreateDirectories => "create the missing directories of FERRO".to_owned(),
            Fix::Cleanup => {
                "remove the leftovers of interrupted operations (`ferro cleanup`)".to_owned()
            }
            Fix::Reinstall(names) => format!("install again, at their version: {}", list(names)),
            Fix::InstallMissing(names) => {
                format!("install the missing dependencies: {}", list(names))
            }
            Fix::Permissions(items) => format!(
                "take write access away from group and others on {} file(s): {}",
                items.len(),
                paths(&items[..items.len().min(5)])
            ),
            Fix::Remove(items) => format!("remove these leftovers of FERRO: {}", paths(items)),
        }
    }
}

impl Check {
    fn proposing(mut self, fix: Fix) -> Check {
        self.fix = Some(fix.describe());
        self.action = Some(fix);
        self
    }

    fn advising(mut self, advice: impl Into<String>) -> Check {
        self.fix = Some(advice.into());
        self
    }
}

impl Ferro {
    /// The policy of the machine, the one followed, then that of the environment: whether each can be used, and
    /// what is here follows them.
    fn check_policies(&self) -> Vec<Check> {
        let mut checks = Vec::new();
        let machine = self.machine_unusable();
        for unusable in machine
            .into_iter()
            .chain(self.followed_unusable())
            .chain(self.environment_policy_usable().err())
        {
            checks.push(
                Check::new("policy", Status::Failure, unusable.to_string())
                    .advising("until then, nothing is installed and no service is started"),
            );
        }
        let warnings = [self.policy_warning(), self.followed_notice()];
        for warning in warnings.into_iter().flatten() {
            checks.push(Check::new("policy", Status::Warning, warning));
        }
        // What nobody knows is not said to be followed.
        if checks.iter().all(|c| c.status != Status::Failure) && !self.policies().is_empty() {
            checks.push(self.check_policy());
        }
        checks
    }

    fn check_policy(&self) -> Check {
        let files: Vec<_> = (self.policies().iter().map(|p| p.called())).collect();
        let (file, is) = (
            files.join(" and "),
            if files.len() == 1 { "is" } else { "are" },
        );
        let check = match self.policy_check(None) {
            Ok(check) => check,
            Err(error) => {
                let said = format!("nobody can tell whether {file} {is} followed: {error}");
                return Check::new("policy", Status::Warning, said);
            }
        };
        let unknown = match check.not_judged.len() {
            0 => String::new(),
            n => format!("; {n} could not be judged (`ferro policy test`)"),
        };
        let names = check.names();
        if names.is_empty() {
            let said = format!("{file} {is} followed{unknown}");
            return Check::new("policy", Status::Ok, said);
        }
        // A policy that refuses Homebrew refuses hundreds: they are all in `policy test`.
        let told = match &check.violations[..] {
            few @ ([_] | [_, _] | [_, _, _]) => {
                let told = few.iter().map(|v| format!("{} ({})", v.package, v.reason));
                told.collect::<Vec<_>>().join("; ")
            }
            _ => match names.len() {
                n @ 6.. => format!("{} and {} more", names[..5].join(", "), n - 5),
                _ => names.join(", "),
            },
        };
        let said = format!("what is installed breaks it: {told}{unknown}");
        Check::new("policy", Status::Warning, said)
            .advising("`ferro policy test` says why; uninstall or stop them, or change the policy")
    }

    /// The checks beyond FERRO itself.
    pub(crate) fn diagnose(&self) -> Vec<Check> {
        let installed = self.db.all_installed().unwrap_or_default();
        let kept = self.db.all_kept().unwrap_or_default();
        let commands: BTreeSet<String> = installed
            .iter()
            .chain(&kept)
            .flat_map(|p| p.bins.iter().cloned())
            .collect();
        let mut checks = vec![
            self.check_conflicts(&commands),
            self.check_unmanaged(&commands),
            self.check_dependencies(&installed, &kept),
            self.check_architecture(&installed),
            self.check_permissions(),
            self.check_leftovers(&installed, &kept),
        ];
        checks.extend(self.check_policies());
        if let Ok(quarantined) = self.db.quarantined()
            && !quarantined.is_empty()
        {
            let again = quarantined.iter().any(|q| {
                let package = self.db.installed(&q.name).ok().flatten();
                package.is_none_or(|package| self.withdrawal_of(&package).is_none())
            });
            let (mut held, mut loose) = (Vec::new(), Vec::new());
            for q in &quarantined {
                let (links, files) = self.still_runs(q);
                match links.is_empty() && files.is_empty() {
                    true => held.push(format!("{} ({})", q.name, q.reason)),
                    false => loose.push(format!(
                        "{} ({}; `ferro quarantine {}` ends what was begun)",
                        q.name, q.reason, q.name
                    )),
                }
            }
            let mut said = Vec::new();
            if !loose.is_empty() {
                said.push(format!(
                    "in quarantine, and can still be run: {}",
                    loose.join(", ")
                ));
            }
            if !held.is_empty() {
                said.push(format!("kept from running: {}", held.join(", ")));
            }
            checks.push(
                Check::new("quarantine", Status::Warning, said.join("; "))
                // One that was withdrawn is not installed again.
                .advising(match again {
                    true => "`ferro quarantine inspect <package>`, then `ferro install --force <package>` or `ferro quarantine restore <package>`",
                    false => "`ferro quarantine inspect <package>`, then `ferro quarantine restore <package>`",
                }),
            );
        }
        if let Some(check) = self.check_disk() {
            checks.push(check);
        }
        checks
    }

    /// Commands of FERRO that another program of the `PATH` hides, or that are
    /// installed twice.
    fn check_conflicts(&self, commands: &BTreeSet<String>) -> Check {
        let bin = self.paths.bin();
        let ours = bin.canonicalize().unwrap_or_else(|_| bin.clone());
        let path: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        let mut shadowed = Vec::new();
        let mut duplicates = Vec::new();
        for command in commands {
            let found: Vec<PathBuf> = path
                .iter()
                .filter(|dir| ferro_platform::is_executable(&dir.join(command)))
                .map(|dir| dir.canonicalize().unwrap_or_else(|_| dir.clone()))
                .collect();
            let mut seen = BTreeSet::new();
            let found: Vec<PathBuf> = found
                .into_iter()
                .filter(|d| seen.insert(d.clone()))
                .collect();
            let Some(first) = found.first() else {
                continue;
            };
            let others: Vec<String> = found
                .iter()
                .filter(|dir| **dir != ours)
                .map(|dir| dir.join(command).display().to_string())
                .collect();
            if *first != ours && found.contains(&ours) {
                shadowed.push(format!(
                    "`{command}` runs {}",
                    first.join(command).display()
                ));
            } else if !others.is_empty() && found.contains(&ours) {
                duplicates.push(format!("`{command}` also at {}", others.join(", ")));
            }
        }
        if shadowed.is_empty() && duplicates.is_empty() {
            return Check::new(
                "conflicts",
                Status::Ok,
                "no command of FERRO is hidden or installed twice on the PATH",
            );
        }
        let mut parts = Vec::new();
        if !shadowed.is_empty() {
            parts.push(format!(
                "hidden by an earlier directory of the PATH: {}",
                shadowed.join("; ")
            ));
        }
        if !duplicates.is_empty() {
            parts.push(format!("installed twice: {}", duplicates.join("; ")));
        }
        Check::new("conflicts", Status::Warning, parts.join(". ")).advising(format!(
            "put {} first on your PATH, or uninstall the other copy with the tool that installed it",
            bin.display()
        ))
    }

    /// Files in `bin/` that no package of FERRO put there.
    fn check_unmanaged(&self, commands: &BTreeSet<String>) -> Check {
        let bin = self.paths.bin();
        let theirs = ["Cellar", "Caskroom"].map(|name| self.paths.root.join(name));
        let theirs = theirs.map(std::fs::canonicalize);
        let unknown: Vec<String> = std::fs::read_dir(&bin)
            .map(|entries| {
                entries
                    .flatten()
                    // Those of Homebrew's packages and applications, when they live here.
                    .filter(|e| {
                        !std::fs::canonicalize(e.path())
                            .is_ok_and(|to| theirs.iter().flatten().any(|at| to.starts_with(at)))
                    })
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|name| {
                        !commands.contains(name) && !name.starts_with('.') && name != "ferro"
                    })
                    .collect()
            })
            .unwrap_or_default();
        if unknown.is_empty() {
            Check::new(
                "unmanaged",
                Status::Ok,
                format!("everything in {} belongs to a package", bin.display()),
            )
        } else {
            Check::new(
                "unmanaged",
                Status::Warning,
                format!(
                    "not installed by FERRO, in {}: {}",
                    bin.display(),
                    unknown.join(", ")
                ),
            )
            .advising(
                "they are yours: FERRO leaves them; remove them yourself if you do not need them",
            )
        }
    }

    /// Installed packages whose dependencies are not installed.
    fn check_dependencies(
        &self,
        installed: &[InstalledPackage],
        kept: &[InstalledPackage],
    ) -> Check {
        let names: BTreeSet<&str> = installed.iter().map(|p| p.name.as_str()).collect();
        let mut missing: BTreeMap<String, Vec<String>> = BTreeMap::new();
        // What only a version kept beside misses does not break the one in use.
        let mut status = Status::Warning;
        for (at, package) in installed.iter().chain(kept).enumerate() {
            for dependency in &package.dependencies {
                if !names.contains(dependency.as_str()) {
                    let needer = match at < installed.len() {
                        true => {
                            status = Status::Failure;
                            package.name.clone()
                        }
                        false => format!("{} (kept beside)", kept_id(package)),
                    };
                    missing.entry(dependency.clone()).or_default().push(needer);
                }
            }
        }
        if missing.is_empty() {
            return Check::new("dependencies", Status::Ok, "every dependency is installed");
        }
        let detail = missing
            .iter()
            .map(|(dependency, needers)| format!("{dependency} (needed by {})", needers.join(", ")))
            .collect::<Vec<_>>()
            .join("; ");
        // One that was withdrawn does not keep the others from being installed.
        let (mut names, mut detail) = (Vec::new(), format!("missing: {detail}"));
        for name in missing.into_keys() {
            match self.not_to_be_had(&name) {
                Some(why) => detail.push_str(&format!("; {name}: {why}")),
                None => names.push(name),
            }
        }
        let check = Check::new("dependencies", status, detail);
        match names.is_empty() {
            true => check,
            false => check.proposing(Fix::InstallMissing(names)),
        }
    }

    /// Commands built for another system or processor than this machine.
    fn check_architecture(&self, installed: &[InstalledPackage]) -> Check {
        let mut wrong = Vec::new();
        let mut names = Vec::new();
        for package in installed {
            let directory = self.paths.package_dir(&package.name, &package.version);
            for command in &package.bins {
                let link = self.paths.bin().join(command);
                let target = std::fs::read_link(&link)
                    .map(|t| {
                        if t.is_absolute() {
                            t
                        } else {
                            directory.join(t)
                        }
                    })
                    .unwrap_or(link);
                if let Some(built_for) = binary_platform(&target)
                    && !built_for.runs_on(self.platform.os, self.platform.arch)
                {
                    wrong.push(format!(
                        "{} (`{command}`: {})",
                        package.name,
                        built_for.describe()
                    ));
                    // What was withdrawn cannot be installed again.
                    if self.withdrawal_of(package).is_none() {
                        names.push(package.name.clone());
                    }
                }
            }
        }
        names.dedup();
        if wrong.is_empty() {
            Check::new(
                "architecture",
                Status::Ok,
                format!("every command is built for {}", self.platform),
            )
        } else {
            let check = Check::new(
                "architecture",
                Status::Failure,
                format!(
                    "built for another machine than {}: {}",
                    self.platform,
                    wrong.join("; ")
                ),
            );
            match names.is_empty() {
                true => check,
                false => check.proposing(Fix::Reinstall(names)),
            }
        }
    }

    /// Files of FERRO that others can write, or that run with other rights.
    fn check_permissions(&self) -> Check {
        let mut loose = Vec::new();
        let roots = [
            self.paths.root.clone(),
            self.paths.bin(),
            self.paths.packages(),
            self.paths.root.join("registries"),
            self.paths.catalog(),
        ];
        for directory in &roots {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = std::fs::symlink_metadata(directory)
                && meta.permissions().mode() & 0o022 != 0
            {
                loose.push(directory.clone());
            }
        }
        for directory in roots.iter().skip(1) {
            walk(directory, &mut |path, mode| {
                if mode & 0o022 != 0 || mode & 0o6000 != 0 {
                    loose.push(path.to_path_buf());
                }
            });
        }
        if loose.is_empty() {
            Check::new(
                "permissions",
                Status::Ok,
                "no file of FERRO can be written by others or runs with other rights",
            )
        } else {
            Check::new(
                "permissions",
                Status::Warning,
                format!(
                    "{} file(s) writable by others or set-user/set-group: {}",
                    loose.len(),
                    loose
                        .iter()
                        .take(3)
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
            .proposing(Fix::Permissions(loose))
        }
    }

    /// Directories of packages FERRO no longer has, and service files of packages
    /// that are gone.
    fn check_leftovers(&self, installed: &[InstalledPackage], kept: &[InstalledPackage]) -> Check {
        let known: BTreeSet<(String, String)> = installed
            .iter()
            .chain(kept)
            .map(|p| (p.name.clone(), p.version.clone()))
            .collect();
        let names: BTreeSet<&str> = installed.iter().map(|p| p.name.as_str()).collect();
        let mut leftovers = Vec::new();
        if let Ok(packages) = std::fs::read_dir(self.paths.packages()) {
            for package in packages.flatten().filter(|e| e.path().is_dir()) {
                let name = package.file_name().to_string_lossy().into_owned();
                let versions: Vec<_> = std::fs::read_dir(package.path())
                    .map(|v| v.flatten().collect())
                    .unwrap_or_default();
                for version in &versions {
                    let v = version.file_name().to_string_lossy().into_owned();
                    if !known.contains(&(name.clone(), v)) {
                        leftovers.push(version.path());
                    }
                }
                if versions.is_empty() && !known.iter().any(|(known, _)| *known == name) {
                    leftovers.push(package.path());
                }
            }
        }
        let manager = self.service_manager();
        if let Some(directory) = manager.file("x").parent()
            && let Ok(entries) = std::fs::read_dir(directory)
        {
            for entry in entries.flatten() {
                let file = entry.file_name().to_string_lossy().into_owned();
                let package = file
                    .strip_prefix("ferro-")
                    .and_then(|f| f.strip_suffix(".service"))
                    .or_else(|| {
                        file.strip_prefix("ferro.")
                            .and_then(|f| f.strip_suffix(".plist"))
                    });
                // Only the services of this environment: `<profile>-<package>` in a
                // profile, never another profile's in the default one.
                let package = match (&self.paths.profile, package) {
                    (Some(profile), Some(p)) => p.strip_prefix(&format!("{profile}-")),
                    (None, p) => p,
                    (Some(_), None) => None,
                };
                // Another FERRO of this user has its services there too, with the same names.
                let is_ours = || {
                    let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
                    let from = |directory: &Path| manager.starts_from(&text, directory);
                    from(&self.paths.root)
                        && (self.paths.profile.is_some() || !from(&self.paths.envs()))
                };
                if let Some(package) = package
                    && !names.contains(package)
                    && is_ours()
                {
                    leftovers.push(entry.path());
                }
            }
        }
        if leftovers.is_empty() {
            Check::new(
                "leftovers",
                Status::Ok,
                "no file of a package FERRO no longer has",
            )
        } else {
            Check::new(
                "leftovers",
                Status::Warning,
                format!(
                    "left by packages FERRO no longer has: {}",
                    leftovers
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
            .proposing(Fix::Remove(leftovers))
        }
    }

    /// The space left where FERRO lives.
    fn check_disk(&self) -> Option<Check> {
        let output = std::process::Command::new("df")
            .args(["-Pk"])
            .arg(&self.paths.root)
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        let available_kb: u64 = text
            .lines()
            .nth(1)?
            .split_whitespace()
            .nth(3)?
            .parse()
            .ok()?;
        let mb = available_kb / 1024;
        let shown = if mb >= 10_240 {
            format!("{:.0} GB", mb as f64 / 1024.0)
        } else {
            format!("{mb} MB")
        };
        let cache = ferro_cache::ArtifactCache::new(self.paths.cache())
            .usage()
            .bytes
            / 1_048_576;
        Some(if mb < 200 {
            Check::new(
                "disk",
                Status::Failure,
                format!("{shown} left where FERRO lives: installations may fail"),
            )
            .advising(format!(
                "`ferro cleanup --all` frees the cache ({cache} MB)"
            ))
        } else if mb < 1024 {
            Check::new(
                "disk",
                Status::Warning,
                format!("{shown} left where FERRO lives"),
            )
            .advising(format!(
                "`ferro cleanup --all` frees the cache ({cache} MB)"
            ))
        } else {
            Check::new("disk", Status::Ok, format!("{shown} free"))
        })
    }

    /// Whether `path` is the directory of a package that is installed or kept, or of its
    /// version.
    fn holds_package(&self, path: &Path) -> Result<bool, Error> {
        let packages = self.db.all_installed()?.into_iter();
        let mut packages = packages.chain(self.db.all_kept()?);
        Ok(packages.any(|p| {
            self.paths
                .package_dir(&p.name, &p.version)
                .starts_with(path)
        }))
    }

    /// Installs a package at its version, over the one there with `force`. Nobody asked for
    /// one that is not installed: it is a dependency.
    fn install_again(
        &mut self,
        name: &str,
        force: bool,
        accept_builds: bool,
        progress: &mut dyn ferro_installer::Progress,
    ) -> Result<Vec<InstalledPackage>, Error> {
        self.policy_usable()?;
        let here = self.db.installed(name)?;
        let asking = Asking {
            needed: here.as_ref().is_none_or(|package| !package.explicit),
            ..Asking::REALLY
        };
        let spec = match here.filter(|_| force) {
            Some(package) => format!("{name}@{}", package.version),
            None => name.to_owned(),
        };
        let options = InstallOptions {
            force,
            ..InstallOptions::default()
        };
        let mut plan = self.install_plan(&[Target::parse(&spec)?], options, asking)?;
        for step in &mut plan.steps {
            let installed = self.db.installed(&step.formula.package.name)?;
            step.explicit = installed.is_some_and(|p| p.explicit);
        }
        plan.now_asked.clear();
        if plan.builds().next().is_some() && !accept_builds {
            return Err(Error::BuildNotAccepted);
        }
        self.install(&plan, progress)
    }

    /// Applies a correction. `accept_builds`: packages that must be built from
    /// source may be (their commands are not shown here: refused otherwise).
    pub fn apply_fix(
        &mut self,
        fix: &Fix,
        accept_builds: bool,
        progress: &mut dyn ferro_installer::Progress,
    ) -> Result<String, Error> {
        let io = |action: &'static str, path: &Path, source| Error::Io {
            action,
            path: path.display().to_string(),
            source,
        };
        match fix {
            Fix::CreateDirectories => {
                for (_, directory) in self.paths.directories() {
                    std::fs::create_dir_all(&directory).map_err(|e| io("create", &directory, e))?;
                }
                Ok("directories created".to_owned())
            }
            Fix::Cleanup => {
                let report = self.cleanup(false, false)?;
                Ok(format!(
                    "{} leftover(s) removed",
                    report.leftovers + report.partial_downloads
                ))
            }
            Fix::Reinstall(names) | Fix::InstallMissing(names) => {
                let force = matches!(fix, Fix::Reinstall(_));
                let (mut done, mut left) = (Vec::new(), Vec::new());
                for name in names {
                    // Each on its own: one that cannot be does not keep the others from it.
                    match self.install_again(name, force, accept_builds, progress) {
                        Ok(installed) => {
                            let named = |p: InstalledPackage| format!("{} {}", p.name, p.version);
                            done.extend(installed.into_iter().map(named));
                        }
                        Err(error) if names.len() == 1 => return Err(error),
                        Err(error) => left.push(format!("{name}: {error}")),
                    }
                }
                match left.is_empty() {
                    true => Ok(format!("installed: {}", done.join(", "))),
                    false => Err(Error::NotAllPutBack { done, left }),
                }
            }
            Fix::Permissions(paths) => {
                use std::os::unix::fs::PermissionsExt;
                self.lock()?;
                for path in paths {
                    let meta = match std::fs::symlink_metadata(path) {
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                        meta => meta.map_err(|e| io("read", path, e))?,
                    };
                    let mode = meta.permissions().mode() & !0o022 & !0o6000;
                    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
                        .map_err(|e| io("change the permissions of", path, e))?;
                }
                Ok(format!("{} file(s) corrected", paths.len()))
            }
            Fix::Remove(paths) => {
                // What another FERRO is installing is not in the database yet: once it is done,
                // it is.
                self.lock()?;
                for path in paths {
                    // Only what FERRO owns: its packages, its service files.
                    let ours = path.starts_with(self.paths.packages())
                        || path.file_name().is_some_and(|f| {
                            let f = f.to_string_lossy();
                            f.starts_with("ferro-") || f.starts_with("ferro.")
                        });
                    // Installed since it was found.
                    if !ours || self.holds_package(path)? {
                        continue;
                    }
                    let removed = if path.is_dir() {
                        std::fs::remove_dir_all(path)
                    } else {
                        std::fs::remove_file(path)
                    };
                    match removed {
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        removed => removed.map_err(|e| io("remove", path, e))?,
                    }
                    // The directory of the package, once it holds no version.
                    if let Some(parent) = path.parent()
                        && parent != self.paths.packages()
                        && parent.starts_with(self.paths.packages())
                        && std::fs::read_dir(parent).is_ok_and(|mut d| d.next().is_none())
                    {
                        let _ = std::fs::remove_dir(parent);
                    }
                }
                Ok(format!("{} leftover(s) removed", paths.len()))
            }
        }
    }
}

/// Every file and directory under `directory` (links not followed), with its mode.
fn walk(directory: &Path, visit: &mut dyn FnMut(&Path, u32)) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        visit(&path, meta.permissions().mode());
        if meta.is_dir() {
            walk(&path, visit);
        }
    }
}

/// What an executable was built for, read from its header.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct BuiltFor {
    os: Os,
    /// Several for a universal binary of macOS; `None`: a processor FERRO does not
    /// know.
    archs: Vec<Option<Arch>>,
}

impl BuiltFor {
    pub(crate) fn runs_on(&self, os: Os, arch: Arch) -> bool {
        self.os == os && self.archs.contains(&Some(arch))
    }

    pub(crate) fn describe(&self) -> String {
        let os = match self.os {
            Os::Macos => "macOS",
            Os::Linux => "Linux",
        };
        let archs: Vec<&str> = self
            .archs
            .iter()
            .map(|a| match a {
                Some(Arch::X86_64) => "x86_64",
                Some(Arch::Aarch64) => "ARM64",
                None => "another processor",
            })
            .collect();
        format!("{os} {}", archs.join(" + "))
    }
}

/// The system and processors of an executable (ELF or Mach-O); `None` for a script
/// or a file that is not one.
pub(crate) fn binary_platform(path: &Path) -> Option<BuiltFor> {
    use std::io::Read;
    let mut header = [0u8; 4096];
    let mut file = std::fs::File::open(path).ok()?;
    let read = file.read(&mut header).ok()?;
    let header = &header[..read];
    let u16_le = |at: usize| Some(u16::from_le_bytes(header.get(at..at + 2)?.try_into().ok()?));
    let u16_be = |at: usize| Some(u16::from_be_bytes(header.get(at..at + 2)?.try_into().ok()?));
    let u32_le = |at: usize| Some(u32::from_le_bytes(header.get(at..at + 4)?.try_into().ok()?));
    let u32_be = |at: usize| Some(u32::from_be_bytes(header.get(at..at + 4)?.try_into().ok()?));
    let elf = |machine: u16| match machine {
        62 => Some(Arch::X86_64),
        183 => Some(Arch::Aarch64),
        _ => None,
    };
    let macho = |cpu: u32| match cpu {
        0x0100_0007 => Some(Arch::X86_64),
        0x0100_000c => Some(Arch::Aarch64),
        _ => None,
    };
    match header.get(..4)? {
        [0x7f, b'E', b'L', b'F'] => {
            let machine = if header.get(5) == Some(&2) {
                u16_be(18)?
            } else {
                u16_le(18)?
            };
            Some(BuiltFor {
                os: Os::Linux,
                archs: vec![elf(machine)],
            })
        }
        // 64-bit Mach-O, little endian.
        [0xcf, 0xfa, 0xed, 0xfe] => Some(BuiltFor {
            os: Os::Macos,
            archs: vec![macho(u32_le(4)?)],
        }),
        // A universal binary: a list of architectures (20 bytes each, 32 for 64-bit).
        [0xca, 0xfe, 0xba, 0xbe] | [0xca, 0xfe, 0xba, 0xbf] => {
            let count = u32_be(4)? as usize;
            // Java class files share the magic number: they have a version there.
            if count == 0 || count > 16 {
                return None;
            }
            let size = if header[3] == 0xbf { 32 } else { 20 };
            let archs = (0..count)
                .map(|i| u32_be(8 + i * size).map(macho))
                .collect::<Option<Vec<_>>>()?;
            Some(BuiltFor {
                os: Os::Macos,
                archs,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executables_say_what_they_were_built_for() {
        let dir = ferro_testkit::TempDir::new("headers");
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let mut elf = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0];
        elf.resize(18, 0);
        elf.extend_from_slice(&183u16.to_le_bytes());
        let elf_arm = write("elf", &elf);
        let mut macho = vec![0xcf, 0xfa, 0xed, 0xfe];
        macho.extend_from_slice(&0x0100_0007u32.to_le_bytes());
        let macho_x86 = write("macho", &macho);
        let mut fat = vec![0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 2];
        for cpu in [0x0100_0007u32, 0x0100_000c] {
            fat.extend_from_slice(&cpu.to_be_bytes());
            fat.extend_from_slice(&[0; 16]);
        }
        let universal = write("fat", &fat);
        let script = write("script", b"#!/bin/sh\necho hi\n");

        let arm = binary_platform(&elf_arm).unwrap();
        assert!(arm.runs_on(Os::Linux, Arch::Aarch64));
        assert!(!arm.runs_on(Os::Linux, Arch::X86_64));
        assert!(!arm.runs_on(Os::Macos, Arch::Aarch64));
        let x86 = binary_platform(&macho_x86).unwrap();
        assert!(x86.runs_on(Os::Macos, Arch::X86_64) && !x86.runs_on(Os::Macos, Arch::Aarch64));
        let both = binary_platform(&universal).unwrap();
        assert!(both.runs_on(Os::Macos, Arch::X86_64) && both.runs_on(Os::Macos, Arch::Aarch64));
        assert_eq!(both.describe(), "macOS x86_64 + ARM64");
        assert_eq!(binary_platform(&script), None);
    }
}
