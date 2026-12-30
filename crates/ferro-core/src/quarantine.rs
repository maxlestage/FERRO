//! `ferro quarantine`: a package that is no longer what was installed is kept from
//! running until someone looks at it. What FERRO can do with the rights of the user,
//! and nothing more: its commands are taken off the PATH (their links in `bin/`), the
//! execute permission is taken away from its files, its service is stopped; an
//! incident report is written. A copy of the program run by its full path, or by a
//! user who gives the permission back, is not stopped: the quarantine is a guard,
//! not a prison. `ferro quarantine restore` puts everything back; installing the
//! package again (`ferro install --force`) replaces its files and ends it.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use ferro_db::QuarantineRecord;
use serde::Serialize;

use crate::{Error, Ferro, VerifyReport};

/// A package put in quarantine, or taken out.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Quarantine {
    pub name: String,
    pub version: String,
    pub reason: String,
    /// When it was put in quarantine (seconds since 1970).
    pub at: i64,
    /// The commands taken off the PATH.
    pub commands: Vec<String>,
    /// How many files lost their execute permission.
    pub files: usize,
    /// Its service was stopped.
    pub service_stopped: bool,
    /// The incident report, as a file.
    pub report_file: Option<PathBuf>,
}

/// What was changed, to put it back.
#[derive(serde::Deserialize, Serialize)]
struct Saved {
    modes: BTreeMap<String, u32>,
    links: BTreeMap<String, String>,
}

impl Ferro {
    /// What `ferro quarantine inspect` reports: the package verified against what
    /// was installed and its registry (deep), with its provenance.
    pub fn quarantine_inspect(
        &mut self,
        name: &str,
        progress: &mut dyn ferro_installer::Progress,
    ) -> Result<VerifyReport, Error> {
        self.verify(&[name.to_owned()], true, progress)
    }

    /// Puts a package in quarantine. `report`: the verification that led to it,
    /// kept as the incident report.
    pub fn quarantine(
        &mut self,
        name: &str,
        reason: &str,
        report: &VerifyReport,
    ) -> Result<Quarantine, Error> {
        self.lock()?;
        let package = self.db.installed(name)?.ok_or_else(|| {
            Error::Install(ferro_installer::InstallError::NotInstalled {
                name: name.to_owned(),
            })
        })?;
        if let Some(record) = self.db.quarantine(name)? {
            return self.quarantine_again(record);
        }
        let io = |action: &'static str, path: &Path, source| Error::Io {
            action,
            path: path.display().to_string(),
            source,
        };
        let directory = self.paths.package_dir(&package.name, &package.version);

        // Its service first: it would keep running.
        let service_stopped = self
            .service_manager()
            .file(&self.service_name(name))
            .is_file();
        if service_stopped {
            self.stop_service_of(name)?;
        }
        // What it had is recorded before anything of it changes: wherever this stops, it can be
        // given back.
        //
        // Its commands off the PATH: only links that lead into the package.
        let mut links = BTreeMap::new();
        for command in &package.bins {
            let link = self.paths.bin().join(command);
            if let Ok(target) = std::fs::read_link(&link)
                && crate::is_inside(&target, &directory)
            {
                links.insert(command.clone(), target.display().to_string());
            }
        }
        // The execute permission taken away from its files.
        let mut modes = BTreeMap::new();
        let mut files = Vec::new();
        walk_files(&directory, &mut files);
        for file in &files {
            let mode = std::fs::metadata(file)
                .map_err(|e| io("read", file, e))?
                .permissions()
                .mode();
            if mode & 0o111 != 0 {
                modes.insert(file.display().to_string(), mode);
            }
        }

        // The incident report.
        let at = ferro_db::now();
        let incident = serde_json::json!({
            "package": package.name,
            "version": package.version,
            "quarantined_at": at,
            "reason": reason,
            "commands_removed": links.keys().collect::<Vec<_>>(),
            "files_not_executable": modes.len(),
            "service_stopped": service_stopped,
            "verification": report,
        });
        let report_dir = self.paths.root.join("quarantine");
        std::fs::create_dir_all(&report_dir).map_err(|e| io("create", &report_dir, e))?;
        let report_file = report_dir.join(format!("{}-{at}.json", package.name));
        let text = serde_json::to_string_pretty(&incident).unwrap_or_default();
        std::fs::write(&report_file, &text).map_err(|e| io("write", &report_file, e))?;

        let saved = Saved {
            modes: modes.clone(),
            links: links.clone(),
        };
        self.db.quarantine_add(&QuarantineRecord {
            name: package.name.clone(),
            version: package.version.clone(),
            at,
            reason: reason.to_owned(),
            modes: serde_json::to_string(&saved.modes).unwrap_or_default(),
            links: serde_json::to_string(&saved.links).unwrap_or_default(),
            report: text,
        })?;
        for command in links.keys() {
            let link = self.paths.bin().join(command);
            std::fs::remove_file(&link).map_err(|e| io("remove", &link, e))?;
        }
        for (file, mode) in &modes {
            let file = Path::new(file);
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode & !0o111))
                .map_err(|e| io("change the permissions of", file, e))?;
        }
        tracing::info!(package = name, reason, "put in quarantine");
        Ok(Quarantine {
            name: package.name,
            version: package.version,
            reason: reason.to_owned(),
            at,
            commands: links.into_keys().collect(),
            files: modes.len(),
            service_stopped,
            report_file: Some(report_file),
        })
    }

    /// What still lets a package in quarantine run, as an interruption leaves it, or somebody
    /// who gave it back: links in `bin/`, by command, and files with their permissions.
    pub(crate) fn still_runs(
        &self,
        record: &QuarantineRecord,
    ) -> (BTreeMap<String, PathBuf>, BTreeMap<PathBuf, u32>) {
        let modes: BTreeMap<String, u32> = serde_json::from_str(&record.modes).unwrap_or_default();
        let links: BTreeMap<String, String> =
            serde_json::from_str(&record.links).unwrap_or_default();
        let bin = self.paths.bin();
        let links = links.into_iter().filter_map(|(command, target)| {
            let link = bin.join(&command);
            let there = std::fs::read_link(&link).ok()?;
            (there == Path::new(&target)).then_some((command, link))
        });
        let files = modes.into_keys().filter_map(|file| {
            let mode = std::fs::metadata(&file).ok()?.permissions().mode();
            (mode & 0o111 != 0).then(|| (PathBuf::from(file), mode))
        });
        (links.collect(), files.collect())
    }

    /// Finishes a quarantine that does not hold.
    fn quarantine_again(&mut self, record: QuarantineRecord) -> Result<Quarantine, Error> {
        let (links, files) = self.still_runs(&record);
        if links.is_empty() && files.is_empty() {
            return Err(Error::AlreadyQuarantined(record.name));
        }
        let io = |action: &'static str, path: &Path, source| Error::Io {
            action,
            path: path.display().to_string(),
            source,
        };
        let service = self
            .service_manager()
            .file(&self.service_name(&record.name));
        let service_stopped = service.is_file();
        if service_stopped {
            self.stop_service_of(&record.name)?;
        }
        for link in links.values() {
            std::fs::remove_file(link).map_err(|e| io("remove", link, e))?;
        }
        for (file, mode) in &files {
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode & !0o111))
                .map_err(|e| io("change the permissions of", file, e))?;
        }
        Ok(Quarantine {
            name: record.name,
            version: record.version,
            reason: record.reason,
            at: record.at,
            commands: links.into_keys().collect(),
            files: files.len(),
            service_stopped,
            report_file: None,
        })
    }

    /// Takes a package out of quarantine: its permissions and commands back as they
    /// were. Its files are not changed: verify it, or install it again.
    pub fn quarantine_restore(&mut self, name: &str) -> Result<Quarantine, Error> {
        self.lock()?;
        let record = self
            .db
            .quarantine(name)?
            .ok_or_else(|| Error::NotQuarantined(name.to_owned()))?;
        let modes: BTreeMap<String, u32> = serde_json::from_str(&record.modes).unwrap_or_default();
        let links: BTreeMap<String, String> =
            serde_json::from_str(&record.links).unwrap_or_default();
        let io = |action: &'static str, path: &Path, source| Error::Io {
            action,
            path: path.display().to_string(),
            source,
        };
        for (file, mode) in &modes {
            let path = Path::new(file);
            if path.exists() {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(*mode))
                    .map_err(|e| io("change the permissions of", path, e))?;
            }
        }
        for (command, target) in &links {
            let link = self.paths.bin().join(command);
            if std::fs::symlink_metadata(&link).is_err() {
                ferro_platform::symlink(Path::new(target), &link)
                    .map_err(|e| io("link", &link, e))?;
            }
        }
        self.db.quarantine_remove(name)?;
        Ok(Quarantine {
            name: record.name,
            version: record.version,
            reason: record.reason,
            at: record.at,
            commands: links.into_keys().collect(),
            files: modes.len(),
            service_stopped: false,
            report_file: None,
        })
    }

    /// The packages in quarantine.
    pub fn quarantined(&self) -> Result<Vec<Quarantine>, Error> {
        Ok(self
            .db
            .quarantined()?
            .into_iter()
            .map(|record| {
                let modes: BTreeMap<String, u32> =
                    serde_json::from_str(&record.modes).unwrap_or_default();
                let links: BTreeMap<String, String> =
                    serde_json::from_str(&record.links).unwrap_or_default();
                Quarantine {
                    name: record.name,
                    version: record.version,
                    reason: record.reason,
                    at: record.at,
                    commands: links.into_keys().collect(),
                    files: modes.len(),
                    service_stopped: false,
                    report_file: None,
                }
            })
            .collect())
    }
}

/// Every regular file under `directory` (links not followed).
fn walk_files(directory: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            walk_files(&path, files);
        } else if meta.is_file() {
            files.push(path);
        }
    }
}
