//! `ferro verify`: proof of what is installed and of the state it is in. For every
//! package: each file against the SHA-256 recorded at installation (with
//! `--deep`, against the artifact of its registry, verified again, and its build
//! attestation verified again), its commands on the PATH leading into it, its
//! dependencies installed, its registry still trusted with the keys it was signed
//! with. The report says what was expected and what was found.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::graph::kept_id;
use crate::{Error, Ferro, Provenance, Status};

/// Something that is not what was installed.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Issue {
    /// `modified`, `missing`, `unexpected`, `command`, `dependency`, `attestation`.
    pub kind: &'static str,
    /// The file (inside the package), the command or the dependency.
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
}

/// One package, verified.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct PackageCheck {
    pub name: String,
    pub version: String,
    /// `verified`, `modified` (its files, commands or dependencies are not what was
    /// installed) or `attention` (intact, but its trust deserves a look).
    pub verdict: &'static str,
    pub files: usize,
    pub issues: Vec<Issue>,
    /// What deserves attention: trust, provenance, quarantine.
    pub notes: Vec<String>,
    pub quarantined: bool,
    /// Its registry withdrew this version: it is not installed again (a note says it).
    pub withdrawn: bool,
    pub provenance: Provenance,
}

/// The report of `ferro verify`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct VerifyReport {
    pub deep: bool,
    pub checked: usize,
    pub verified: usize,
    pub modified: usize,
    /// Files that are gone.
    pub missing: usize,
    /// Files that were not installed.
    pub unexpected: usize,
    pub packages: Vec<PackageCheck>,
}

impl VerifyReport {
    pub(crate) fn new(deep: bool, packages: Vec<PackageCheck>) -> VerifyReport {
        let verdicts = |verdict| packages.iter().filter(|p| p.verdict == verdict).count();
        let issues = |kind| {
            let all = packages.iter().flat_map(|p| &p.issues);
            all.filter(|i| i.kind == kind).count()
        };
        VerifyReport {
            deep,
            checked: packages.len(),
            verified: verdicts("verified"),
            modified: verdicts("modified"),
            missing: issues("missing"),
            unexpected: issues("unexpected"),
            packages,
        }
    }

    /// Everything is what was installed.
    pub fn intact(&self) -> bool {
        self.modified == 0
    }
}

impl Ferro {
    /// Verifies the packages named, or all of them.
    pub fn verify(
        &mut self,
        names: &[String],
        deep: bool,
        progress: &mut dyn ferro_installer::Progress,
    ) -> Result<VerifyReport, Error> {
        let audits = if deep {
            self.audit_deep(names, progress)?
        } else {
            self.audit(names)?
        };
        let installed = self.db.all_installed()?;
        let names_installed: Vec<&str> = installed.iter().map(|p| p.name.as_str()).collect();
        let downloader = if deep { Some(self.downloader()?) } else { None };
        let mut packages = Vec::new();
        for audit in audits {
            let Some(package) = installed.iter().find(|p| p.name == audit.name) else {
                continue;
            };
            let directory = self.paths.package_dir(&package.name, &package.version);
            let recorded: BTreeMap<String, String> = self
                .db
                .files(&package.name)?
                .into_iter()
                .map(|f| (f.path, f.digest))
                .collect();
            // The audit just read every file: only to say what became of some.
            let some = !audit.changed.is_empty() || !audit.added.is_empty();
            let present: BTreeMap<String, String> = if some && directory.is_dir() {
                ferro_security::digest_tree(&directory)
                    .map_err(ferro_installer::InstallError::from)?
                    .into_iter()
                    .map(|e| (e.path, e.digest))
                    .collect()
            } else {
                BTreeMap::new()
            };
            let mut issues = Vec::new();
            for path in &audit.changed {
                issues.push(Issue {
                    kind: "modified",
                    path: path.clone(),
                    // The artifact says it better than FERRO's database, which may be what
                    // was changed.
                    expected: (audit.expected.get(path).or(recorded.get(path))).cloned(),
                    actual: present.get(path).cloned(),
                });
            }
            for path in &audit.missing {
                issues.push(Issue {
                    kind: "missing",
                    path: path.clone(),
                    expected: recorded.get(path).cloned(),
                    actual: None,
                });
            }
            for path in &audit.added {
                issues.push(Issue {
                    kind: "unexpected",
                    path: path.clone(),
                    expected: None,
                    actual: present.get(path).cloned(),
                });
            }
            // Its commands lead into it.
            let quarantine = self.db.quarantine(&package.name)?;
            if quarantine.is_none() {
                for command in &package.bins {
                    let link = self.paths.bin().join(command);
                    let target = std::fs::read_link(&link).ok();
                    if !target
                        .as_ref()
                        .is_some_and(|t| crate::is_inside(t, &directory))
                    {
                        issues.push(Issue {
                            kind: "command",
                            path: format!("bin/{command}"),
                            expected: Some(directory.display().to_string()),
                            actual: target.map(|t| t.display().to_string()),
                        });
                    }
                }
            }
            for dependency in &package.dependencies {
                if !names_installed.contains(&dependency.as_str()) {
                    issues.push(Issue {
                        kind: "dependency",
                        path: dependency.clone(),
                        expected: Some("installed".to_owned()),
                        actual: Some("not installed".to_owned()),
                    });
                }
            }
            // The build attestation, verified again against what was recorded.
            let mut notes: Vec<String> = audit
                .notes
                .iter()
                .filter(|n| !n.contains("compared with the artifact of its registry"))
                .cloned()
                .collect();
            if let (Some(downloader), Some(recorded)) =
                (downloader.as_ref(), audit.provenance.attestation.as_ref())
                && !package.built
                && let Some(formula) = package
                    .formula
                    .as_deref()
                    .and_then(|text| ferro_formula::parse_kept(text, &package.name).ok())
            {
                match self.attest(&formula, false, downloader) {
                    Ok(Some(text)) => {
                        let now: Option<ferro_attest::Attestation> = serde_json::from_str(&text).ok();
                        if now.as_ref().is_some_and(|now| {
                            now.repository != recorded.repository || now.commit != recorded.commit
                        }) {
                            issues.push(Issue {
                                kind: "attestation",
                                path: "build attestation".to_owned(),
                                expected: Some(recorded.to_string()),
                                actual: now.map(|n| n.to_string()),
                            });
                        } else {
                            notes.push("its build attestation verified again".to_owned());
                        }
                    }
                    Ok(None) => notes.push(
                        "its build attestation could not be fetched again: compared with the one recorded"
                            .to_owned(),
                    ),
                    Err(error) => issues.push(Issue {
                        kind: "attestation",
                        path: "build attestation".to_owned(),
                        expected: Some(recorded.to_string()),
                        actual: Some(error.to_string()),
                    }),
                }
            }
            if let Some(quarantine) = &quarantine {
                let (links, files) = self.still_runs(quarantine);
                if !links.is_empty() || !files.is_empty() {
                    notes.insert(
                        0,
                        format!(
                            "it can still be run: `ferro quarantine {}` ends what was begun",
                            package.name
                        ),
                    );
                }
                notes.insert(
                    0,
                    format!(
                        "in quarantine since {}: {} (`ferro quarantine restore {}`)",
                        ferro_model::format_date(quarantine.at),
                        quarantine.reason,
                        package.name
                    ),
                );
            }
            // What the versions kept beside it need: it is not this one that misses it.
            let mut incomplete = false;
            for kept in self.db.kept_versions(&package.name)? {
                for dependency in &kept.dependencies {
                    if !names_installed.contains(&dependency.as_str()) {
                        incomplete = true;
                        let how = self.not_to_be_had(dependency);
                        let how = how.unwrap_or_else(|| format!("`ferro install {dependency}`"));
                        notes.push(format!(
                            "{}, kept beside it, needs {dependency}, which is not installed: {how}",
                            kept_id(&kept)
                        ));
                    }
                }
            }
            let verdict = if !issues.is_empty() {
                "modified"
            } else if audit.status != Status::Ok || quarantine.is_some() || incomplete {
                "attention"
            } else {
                "verified"
            };
            packages.push(PackageCheck {
                name: package.name.clone(),
                version: package.version.clone(),
                verdict,
                files: recorded.len(),
                issues,
                notes,
                quarantined: quarantine.is_some(),
                withdrawn: self.withdrawal_of(package).is_some(),
                provenance: audit.provenance,
            });
        }
        Ok(VerifyReport::new(deep, packages))
    }
}
