//! What a package of Homebrew was when FERRO put it in place, file by file, so that
//! `ferro verify` can say whether it still is. `--deep` prepares it again from the
//! archive Homebrew signed, and compares with that.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

use ferro_attest::Attestation;
use ferro_brew::plan;
use ferro_brew::unfinished::Task;
use ferro_brew::written::Remote;
use ferro_brew::{BrewError, Installed, Keg, Prefix, Receipt};
use ferro_installer::{Progress, Step};
use ferro_platform::read_ordinary;
use ferro_security::Sha256Hex;
use serde::{Deserialize, Serialize};

use crate::brewattest::Bottle;
use crate::verify::{Issue, PackageCheck, VerifyReport};
use crate::{Error, Ferro, Provenance};

/// Far more than the record of the package that has the most files.
const MOST: u64 = 256 << 20;

/// The files of a package, once in place.
#[derive(Serialize, Deserialize)]
struct Record {
    /// Of its archive.
    sha256: String,
    url: String,
    /// When it was put in place, as its receipt says.
    #[serde(default)]
    time: Option<i64>,
    /// Who made it, when that was verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attestation: Option<Attestation>,
    files: BTreeMap<String, Mark>,
}

impl Record {
    /// Whether it is about the package that is there, and not about one Homebrew has
    /// since replaced by the same version (`brew reinstall`).
    fn is_about(&self, receipt: &Receipt) -> bool {
        self.time.is_none() || self.time == receipt.time()
    }
}

#[derive(Serialize, Deserialize)]
struct Mark {
    digest: String,
    /// Made or changed on this machine (settings, caches): not as in the archive.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    here: bool,
}

/// What changes in a package that is only used: Python writes what it compiles, and
/// the receipt says whether the package was asked for.
fn is_alive(path: &str) -> bool {
    path == "INSTALL_RECEIPT.json"
        || path.ends_with(".pyc")
        || path.split('/').any(|part| part == "__pycache__")
}

fn digests(directory: &Path) -> Result<BTreeMap<String, String>, Error> {
    let entries =
        ferro_security::digest_tree(directory).map_err(ferro_installer::InstallError::from)?;
    Ok(entries
        .into_iter()
        .filter(|e| !is_alive(&e.path))
        .map(|e| (e.path, e.digest))
        .collect())
}

/// Where the records of a package are.
fn records(root: &Path, name: &str) -> PathBuf {
    root.join("homebrew/files").join(name)
}

impl Record {
    fn write(
        root: &Path,
        (keg, task): &(&Keg, &Task),
        attestation: Option<Attestation>,
        since: SystemTime,
    ) -> Result<(), Error> {
        let files = digests(&keg.path)?
            .into_iter()
            .map(|(path, digest)| {
                let changed = std::fs::symlink_metadata(keg.path.join(&path))
                    .and_then(|meta| meta.modified());
                let here = changed.is_ok_and(|changed| changed >= since);
                (path, Mark { digest, here })
            })
            .collect();
        let record = Record {
            sha256: task.sha256.clone(),
            url: task.url.clone(),
            time: Receipt::read(&keg.path).and_then(|receipt| receipt.time()),
            attestation,
            files,
        };
        let directory = records(root, &keg.name);
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&directory)?;
            // Those of the versions that are gone.
            for old in std::fs::read_dir(&directory)?.flatten() {
                if !keg.path.with_file_name(old.file_name()).is_dir() {
                    std::fs::remove_file(old.path())?;
                }
            }
            std::fs::write(directory.join(&keg.version), serde_json::to_vec(&record)?)
        };
        write().map_err(|source| Error::Io {
            action: "write",
            path: directory.display().to_string(),
            source,
        })
    }
}

/// What makes `found` differ from `expected`.
fn differences(
    expected: &BTreeMap<String, String>,
    found: &BTreeMap<String, String>,
) -> Vec<Issue> {
    let mut issues = Vec::new();
    for (path, digest) in expected {
        let actual = found.get(path);
        if actual != Some(digest) {
            issues.push(Issue {
                kind: if actual.is_some() {
                    "modified"
                } else {
                    "missing"
                },
                path: path.clone(),
                expected: Some(digest.clone()),
                actual: actual.cloned(),
            });
        }
    }
    for (path, digest) in found {
        if !expected.contains_key(path) {
            issues.push(Issue {
                kind: "unexpected",
                path: path.clone(),
                expected: None,
                actual: Some(digest.clone()),
            });
        }
    }
    issues
}

impl Ferro {
    /// Remembers the files of the packages just put in place, several at a time: they
    /// are all read again. `since`: when what is done on this machine began. Returns
    /// those it could not be done for.
    pub(crate) fn brew_record(
        &self,
        packages: &[(&Keg, &Task)],
        since: SystemTime,
    ) -> Vec<(String, Error)> {
        let (root, next) = (&self.paths.root, AtomicUsize::new(0));
        let threads = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(packages.len());
        let made: Vec<_> = packages
            .iter()
            .map(|(keg, task)| self.brew_made(keg, &task.sha256))
            .collect();
        let work = || {
            let mut failed = Vec::new();
            loop {
                let at = next.fetch_add(1, Ordering::Relaxed);
                let Some((package, made)) = packages.get(at).zip(made.get(at)) else {
                    break;
                };
                if let Err(error) = Record::write(root, package, made.clone(), since) {
                    failed.push((package.0.name.clone(), error));
                }
            }
            failed
        };
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
            workers
                .into_iter()
                .flat_map(|worker| worker.join().unwrap_or_default())
                .collect()
        })
    }

    /// Who made the archive `sha256` that a package came from, as it was verified when it was
    /// downloaded.
    fn brew_made(&self, keg: &Keg, sha256: &str) -> Option<Attestation> {
        let tap = keg.receipt().and_then(|receipt| receipt.tap());
        let tap = tap.filter(|tap| *tap != "homebrew/core");
        let repository = tap.map(|tap| {
            // Of the first package of a tap, where it is is written once it is there.
            let written = self.brew_tap_repository(&tap).ok();
            written.or_else(|| self.brew_tap_just_read(&tap))
        });
        let repository = match repository {
            Some(None) => return None,
            repository => repository.flatten(),
        };
        let proofs = self.brew_proofs(&self.brew_tag().ok()?);
        let bottle = Bottle {
            name: &keg.name,
            version: &keg.version,
            rebuild: None,
            tag: None,
            sha256,
            tap: repository.as_deref(),
            current: false,
        };
        // Or that Homebrew compiled, and its tap has a formula for.
        let (theirs, own) = (
            proofs.known(&bottle),
            Bottle {
                tap: None,
                ..bottle
            },
        );
        theirs.or_else(|| repository.as_ref().and_then(|_| proofs.known(&own)))
    }

    /// Who made the package that is there, as it was verified when it was installed.
    pub fn brew_made_by(&self, keg: &Keg) -> Option<Attestation> {
        let record = records(&self.paths.root, &keg.name).join(&keg.version);
        let record: Record = serde_json::from_slice(&read_ordinary(&record, MOST).ok()?).ok()?;
        let about = record.is_about(&keg.receipt()?);
        record.attestation.filter(|_| about)
    }

    /// The archives the installed packages of Homebrew came from, for the cache to keep:
    /// their SHA-256, and the package. `root`: of which environment.
    pub(crate) fn brew_archives(&self, root: &Path) -> Vec<(Sha256Hex, String)> {
        #[derive(Deserialize)]
        struct Origin {
            sha256: String,
        }
        // Not known, as for another environment: every record counts.
        let place = (root == self.paths.root).then(|| self.brew_place().ok());
        let prefix = place.flatten().map(|place| place.prefix);
        let inside = |directory: &Path| {
            let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
            entries.filter_map(|entry| entry.file_name().into_string().ok())
        };
        let mut archives = Vec::new();
        for name in inside(&root.join("homebrew/files")) {
            let directory = records(root, &name);
            for version in inside(&directory) {
                let there = |prefix: &Prefix| prefix.keg(&name, &version).path.is_dir();
                if !prefix.as_ref().is_none_or(there) {
                    continue;
                }
                let origin = read_ordinary(&directory.join(&version), MOST)
                    .ok()
                    .and_then(|record| serde_json::from_slice::<Origin>(&record).ok())
                    .and_then(|origin| Sha256Hex::parse(&origin.sha256).ok());
                archives.extend(origin.map(|digest| (digest, format!("{name} {version}"))));
            }
        }
        archives
    }

    /// What an installed package was downloaded from and checked against, if FERRO
    /// installed it.
    pub(crate) fn brew_archive(&self, keg: &Keg, receipt: &Receipt) -> Option<Remote> {
        #[derive(Deserialize)]
        struct Origin {
            sha256: String,
            url: String,
            #[serde(default)]
            time: Option<i64>,
        }
        let record = records(&self.paths.root, &keg.name).join(&keg.version);
        let origin: Origin = serde_json::from_slice(&read_ordinary(&record, MOST).ok()?).ok()?;
        // Not of the one Homebrew may have put in its place since.
        let same = match origin.time {
            Some(_) => origin.time == receipt.time(),
            None => receipt.poured_from_bottle(),
        };
        same.then_some(Remote {
            url: origin.url,
            sha256: Some(origin.sha256),
            vcs: None,
        })
    }

    pub(crate) fn brew_forget(&self, name: &str) {
        let _ = std::fs::remove_dir_all(records(&self.paths.root, name));
    }

    /// Compares the packages of Homebrew named, or all of them, with what was put in
    /// place, and with the archive Homebrew signed if `deep`.
    pub fn brew_verify(
        &self,
        names: &[String],
        deep: bool,
        progress: &mut dyn Progress,
    ) -> Result<VerifyReport, Error> {
        let mut packages = Vec::new();
        let place = self.brew_place()?;
        let prefix = &place.prefix;
        let all = prefix.all();
        for name in names {
            if !all.iter().any(|p| p.keg.name == *name) {
                return Err(BrewError::NotInstalled { name: name.clone() }.into());
            }
        }
        // What is prepared again would be taken for what an interruption left.
        let _alone = match deep && !all.is_empty() {
            true => Some(self.brew_alone(&place)?),
            false => None,
        };
        for package in &all {
            if names.is_empty() || names.contains(&package.keg.name) {
                packages.push(self.brew_check(prefix, package, &all, deep, progress)?);
            }
        }
        Ok(VerifyReport::new(deep, packages))
    }

    fn brew_check(
        &self,
        prefix: &Prefix,
        package: &Installed,
        all: &[Installed],
        deep: bool,
        progress: &mut dyn Progress,
    ) -> Result<PackageCheck, Error> {
        let keg = &package.keg;
        let record: Option<Record> = read_ordinary(
            &records(&self.paths.root, &keg.name).join(&keg.version),
            MOST,
        )
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .filter(|record: &Record| record.is_about(&package.receipt));
        let mut issues = Vec::new();
        let mut notes = Vec::new();
        let mut found = digests(&keg.path)?;
        if let Some(record) = &record {
            let expected = record.files.iter();
            let expected = expected.map(|(path, mark)| (path.clone(), mark.digest.clone()));
            issues = differences(&expected.collect(), &found);
        } else {
            let again = match plan::is_published(package) {
                true => " (`ferro brew reinstall` installs it again)",
                false => "",
            };
            notes.push(format!(
                "Homebrew installed it: FERRO has nothing to compare it with{again}"
            ));
        }
        for dependency in prefix.dependencies(package) {
            if !all.iter().any(|p| p.keg.name == dependency) {
                issues.push(Issue {
                    kind: "dependency",
                    path: dependency,
                    expected: Some("installed".to_owned()),
                    actual: Some("not installed".to_owned()),
                });
            }
        }
        if deep && let Some(record) = &record {
            progress.step(&keg.name, Step::Verify);
            match self.brew_again(package, &record.sha256)? {
                Some(again) => {
                    let mut expected = digests(again.path())?;
                    // Not as in the archive, and known not to be.
                    let here = record.files.iter().filter(|(_, mark)| mark.here);
                    for (path, _) in here {
                        expected.remove(path);
                        found.remove(path);
                    }
                    for issue in differences(&expected, &found) {
                        if !issues.iter().any(|i| i.path == issue.path) {
                            issues.push(issue);
                        }
                    }
                    notes.push("compared with the archive Homebrew signed".to_owned());
                }
                None if plan::other_tap(package).is_some() => {
                    notes.push("compared with what was put in place".to_owned());
                }
                None => notes.push(
                    "Homebrew publishes another archive now: compared with what was put in place"
                        .to_owned(),
                ),
            }
        }
        let verdict = if !issues.is_empty() {
            "modified"
        } else if record.is_none() {
            "attention"
        } else {
            "verified"
        };
        let (url, sha256) = record.as_ref().map_or_else(Default::default, |record| {
            (record.url.clone(), record.sha256.clone())
        });
        Ok(PackageCheck {
            name: keg.name.clone(),
            version: keg.version.clone(),
            verdict,
            files: (record.as_ref()).map_or(found.len(), |record| record.files.len()),
            issues,
            notes,
            quarantined: false,
            withdrawn: false,
            provenance: Provenance {
                registry: "homebrew".to_owned(),
                signed_by: Some("homebrew-1".to_owned()),
                origin: ferro_model::origin(&url, None),
                source_url: url,
                sha256,
                built: false,
                repository: None,
                attestation: record.and_then(|record| record.attestation),
                added: Vec::new(),
            },
        })
    }
}

impl VerifyReport {
    /// One report of FERRO's own packages and of Homebrew's.
    #[must_use]
    pub fn and(mut self, more: VerifyReport) -> VerifyReport {
        self.packages.extend(more.packages);
        VerifyReport::new(self.deep, self.packages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn differences_are_named() {
        let tree = |items: &[(&str, &str)]| -> BTreeMap<String, String> {
            let owned = |(a, b): &(&str, &str)| ((*a).to_owned(), (*b).to_owned());
            items.iter().map(owned).collect()
        };
        let found = differences(
            &tree(&[("bin/a", "1"), ("bin/b", "2"), ("lib/c", "3")]),
            &tree(&[("bin/a", "1"), ("bin/b", "x"), ("lib/d", "4")]),
        );
        let found: Vec<(&str, &str)> = found.iter().map(|i| (i.kind, i.path.as_str())).collect();
        assert_eq!(
            found,
            [
                ("modified", "bin/b"),
                ("missing", "lib/c"),
                ("unexpected", "lib/d")
            ]
        );
    }

    #[test]
    fn a_record_is_not_about_what_homebrew_put_there_since() {
        let receipt = |time| {
            let origin = ferro_brew::Origin {
                time,
                ..ferro_brew::Origin::default()
            };
            Receipt::poured(&ferro_brew::BrewFormula::default(), &origin)
        };
        let record = |time| Record {
            attestation: None,
            sha256: String::new(),
            url: String::new(),
            time,
            files: BTreeMap::new(),
        };
        assert!(record(Some(12)).is_about(&receipt(12)));
        assert!(!record(Some(12)).is_about(&receipt(13)));
        // Written before the time was.
        assert!(record(None).is_about(&receipt(13)));
    }

    #[test]
    fn what_use_changes_is_left_out() {
        assert!(is_alive("INSTALL_RECEIPT.json"));
        assert!(is_alive("lib/python3.14/__pycache__/os.cpython-314.pyc"));
        assert!(!is_alive("lib/python3.14/os.py"));
    }
}
