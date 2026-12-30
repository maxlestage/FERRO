//! `ferro audit`: are the installed packages still what was installed, and where do
//! they come from?
//!
//! At installation, FERRO records the SHA-256 of every file of a package and its
//! provenance: the registry, the key that registry was signed with, the artifact and
//! its digest, built from source or not. An audit compares the files on disk with
//! what was recorded, and the provenance with the trust given today.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use ferro_model::{Formula, InstalledFile, InstalledPackage, Version, parse_version};
use ferro_registry::{OFFICIAL_REGISTRY, Verified};
use serde::Serialize;

use crate::{Error, Ferro, Status, WithdrawalSeverity};

/// Where an installed package comes from.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Provenance {
    pub registry: String,
    /// The key its registry was signed with, at installation.
    pub signed_by: Option<String>,
    pub source_url: String,
    pub sha256: String,
    /// Built from source, rather than a precompiled artifact.
    pub built: bool,
    /// The repository of its sources, as its formula declares it.
    pub repository: Option<String>,
    /// Where its artifact came from, compared with that repository.
    pub origin: ferro_model::Origin,
    /// The build attestation of its artifact, verified at installation: who built
    /// it, where and from which commit.
    pub attestation: Option<ferro_attest::Attestation>,
    /// The files its formula wrote: they are from none of that.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<ferro_model::AddedText>,
}

impl Provenance {
    pub fn of(package: &InstalledPackage) -> Provenance {
        // The formula kept at installation says where the project lives.
        let formula = kept_formula(package);
        let added = formula.as_ref().map(Formula::added_texts);
        let repository = formula.and_then(|formula| formula.package.repository);
        Provenance {
            registry: package.registry.clone(),
            signed_by: package.signed_by.clone(),
            source_url: package.source_url.clone(),
            sha256: package.sha256.clone(),
            built: package.built,
            origin: ferro_model::origin(&package.source_url, repository.as_deref()),
            repository,
            added: added.unwrap_or_default(),
            attestation: package
                .attestation
                .as_deref()
                .and_then(|text| serde_json::from_str(text).ok()),
        }
    }
}

/// The audit of one installed package.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Audit {
    pub name: String,
    pub version: String,
    pub status: Status,
    pub provenance: Provenance,
    /// Files whose content is not what was installed.
    pub changed: Vec<String>,
    /// Files that were installed and are gone.
    pub missing: Vec<String>,
    /// Files that were not installed by FERRO.
    pub added: Vec<String>,
    /// How many files of `__pycache__` are written as Python does by itself, and are not
    /// verified.
    pub compiled: usize,
    /// What the changed files held, by the artifact of the registry (a deep audit).
    #[serde(skip)]
    pub expected: BTreeMap<String, String>,
    /// What else deserves attention, worst first.
    pub notes: Vec<String>,
    /// Whether it, or a version kept beside it, was withdrawn as dangerous.
    pub dangerous: bool,
}

impl Audit {
    /// Whether it is no longer what was installed.
    pub fn is_changed(&self) -> bool {
        let files = [&self.changed, &self.missing, &self.added];
        let same = files.iter().all(|files| files.is_empty());
        !same || (self.status == Status::Failure && !self.dangerous)
    }
}

impl Ferro {
    /// Audits the installed packages named, or all of them.
    pub fn audit(&self, names: &[String]) -> Result<Vec<Audit>, Error> {
        let packages = if names.is_empty() {
            self.db.all_installed()?
        } else {
            names
                .iter()
                .map(|name| {
                    self.db.installed(name)?.ok_or_else(|| {
                        Error::Install(ferro_installer::InstallError::NotInstalled {
                            name: name.clone(),
                        })
                    })
                })
                .collect::<Result<_, _>>()?
        };
        packages
            .iter()
            .map(|package| self.audit_one(package))
            .collect()
    }

    /// Audits the installed packages named, or all of them, against their
    /// registry too: the artifact its formula names is verified again (from the
    /// cache, or downloaded), extracted aside, and its files compared with those on
    /// disk and with those FERRO recorded. A change hidden in FERRO's database as
    /// well is found; one in the registry's signed formula is not possible.
    pub fn audit_deep(
        &mut self,
        names: &[String],
        progress: &mut dyn ferro_installer::Progress,
    ) -> Result<Vec<Audit>, Error> {
        // What it unpacks is among what a cleanup removes.
        self.hold_to_look()?;
        let mut audits = self.audit(names)?;
        let downloader = self.downloader()?;
        let cache = self
            .config
            .cache
            .enabled
            .then(|| ferro_cache::ArtifactCache::new(self.paths.cache()));
        let installer =
            ferro_installer::Installer::new(&self.paths, &downloader, cache, self.platform);
        for audit in &mut audits {
            let package = self.db.installed(&audit.name)?.ok_or_else(|| {
                Error::Install(ferro_installer::InstallError::NotInstalled {
                    name: audit.name.clone(),
                })
            })?;
            self.deepen(audit, &package, &installer, progress)?;
        }
        Ok(audits)
    }

    fn deepen(
        &self,
        audit: &mut Audit,
        package: &InstalledPackage,
        installer: &ferro_installer::Installer<'_>,
        progress: &mut dyn ferro_installer::Progress,
    ) -> Result<(), Error> {
        let fail = |audit: &mut Audit, note: String| {
            audit.status = Status::Failure;
            audit.notes.insert(0, note);
        };
        if package.built {
            audit.notes.push(format!(
                "built from source: there is no artifact of its registry to compare it with (`ferro reproduce {}` builds it again and compares)",
                package.name
            ));
            return Ok(());
        }
        // The formula of its registry for this version, or the one FERRO kept.
        let from_registry = self
            .registries
            .formulas()
            .find(|(registry, formula)| {
                *registry == package.registry
                    && formula.package.name == package.name
                    && formula.package.version == package.version
            })
            .map(|(_, formula)| formula.clone());
        let formula = match from_registry {
            // The texts it adds are those of the installation: that the registry has others now
            // was said, and is no change of what is here.
            Some(mut formula) => {
                if let Some(kept) = kept_formula(package) {
                    formula.install.files = kept.install.files;
                }
                formula
            }
            None => {
                let Some(kept) = kept_formula(package) else {
                    audit.notes.push(format!(
                        "its registry no longer has {} {}, and FERRO kept no formula: compared with the database only",
                        package.name, package.version
                    ));
                    return Ok(());
                };
                if audit.status == Status::Ok {
                    audit.status = Status::Warning;
                }
                audit.notes.push(format!(
                    "its registry no longer has {} {}: compared with the formula FERRO kept, which is only as trustworthy as its database",
                    package.name, package.version
                ));
                kept
            }
        };
        let Some(binary) = formula.binary_for(self.platform) else {
            audit.notes.push("its formula has no binary for this machine any more: compared with the database only".to_owned());
            return Ok(());
        };
        if !binary.sha256.eq_ignore_ascii_case(&package.sha256) {
            fail(
                audit,
                format!(
                    "FERRO's database says its artifact was {}, its formula says {}",
                    package.sha256, binary.sha256
                ),
            );
        }
        let reference = installer.reference_files(&formula, progress)?;

        // The files on disk, against the artifact.
        let directory = self.paths.package_dir(&package.name, &package.version);
        let present: BTreeMap<String, String> = if directory.is_dir() {
            ferro_security::digest_tree(&directory)
                .map_err(ferro_installer::InstallError::from)?
                .into_iter()
                .map(|entry| (entry.path, entry.digest))
                .collect()
        } else {
            BTreeMap::new()
        };
        let found = Found::of(&directory, &present, &reference);
        for path in &found.changed {
            let file = reference.iter().find(|file| file.path == *path);
            let digest = file.map(|file| (path.clone(), file.digest.clone()));
            audit.expected.extend(digest);
        }
        audit.changed.extend(found.changed);
        audit.missing.extend(found.missing);
        audit.added.extend(found.added);
        // Some were found by the comparison with the database already.
        for list in [&mut audit.changed, &mut audit.missing, &mut audit.added] {
            list.sort();
            list.dedup();
        }
        if !(audit.changed.is_empty() && audit.missing.is_empty() && audit.added.is_empty()) {
            audit.status = Status::Failure;
        }

        // What FERRO recorded, against the artifact.
        let mut recorded = self.db.files(&package.name)?;
        let mut expected = reference;
        recorded.sort_by(|a, b| a.path.cmp(&b.path));
        expected.sort_by(|a, b| a.path.cmp(&b.path));
        if !recorded.is_empty() && recorded != expected {
            fail(
                audit,
                "FERRO's database does not match the artifact of its registry: it was changed since the installation".to_owned(),
            );
        }
        audit
            .notes
            .push("compared with the artifact of its registry, verified again".to_owned());
        Ok(())
    }

    fn audit_one(&self, package: &InstalledPackage) -> Result<Audit, Error> {
        let mut audit = Audit {
            name: package.name.clone(),
            version: package.version.clone(),
            status: Status::Ok,
            provenance: Provenance::of(package),
            changed: Vec::new(),
            missing: Vec::new(),
            added: Vec::new(),
            compiled: 0,
            expected: BTreeMap::new(),
            notes: Vec::new(),
            dangerous: false,
        };
        let warn = |audit: &mut Audit, note: String| {
            if audit.status == Status::Ok {
                audit.status = Status::Warning;
            }
            audit.notes.push(note);
        };

        // The files, against what was installed.
        let withdrawn = self.withdrawn_package(package, false)?;
        let recorded = self.db.files(&package.name)?;
        if recorded.is_empty() {
            warn(
                &mut audit,
                format!(
                    "installed by FERRO 0.7 or older, without the digests of its files{}",
                    match &withdrawn {
                        Some(_) => String::new(),
                        None => format!(
                            ": `ferro install --force {}` makes it auditable",
                            package.name
                        ),
                    }
                ),
            );
        } else {
            let directory = self.paths.package_dir(&package.name, &package.version);
            let present: BTreeMap<String, String> = if directory.is_dir() {
                ferro_security::digest_tree(&directory)
                    .map_err(ferro_installer::InstallError::from)?
                    .into_iter()
                    .map(|entry| (entry.path, entry.digest))
                    .collect()
            } else {
                BTreeMap::new()
            };
            let found = Found::of(&directory, &present, &recorded);
            (audit.changed, audit.missing) = (found.changed, found.missing);
            (audit.added, audit.compiled) = (found.added, found.compiled);
            if audit.compiled > 0 {
                let remedy = match (&withdrawn, self.put_back(package)) {
                    (None, Ok(what)) => format!("; `ferro install --force {what}` removes them"),
                    _ => String::new(),
                };
                audit.notes.push(format!(
                    "{} in `__pycache__`, not verified: Python writes them, and runs them in place of the modules{remedy}",
                    match audit.compiled {
                        1 => "1 file".to_owned(),
                        some => format!("{some} files"),
                    }
                ));
            }
            if !(audit.changed.is_empty() && audit.missing.is_empty() && audit.added.is_empty()) {
                audit.status = Status::Failure;
                let remedy = match &withdrawn {
                    // What to do comes with it, below.
                    Some(_) => "they are not put back, as it was withdrawn".to_owned(),
                    None => match self.put_back(package) {
                        Ok(what) => format!("`ferro install --force {what}` puts them back"),
                        Err(why) => why,
                    },
                };
                audit
                    .notes
                    .push(format!("its files are not those FERRO installed: {remedy}"));
            }
        }

        // The provenance, against the trust given today.
        let registry = package.registry.as_str();
        // What its formula wrote, against what the registry's writes now.
        if withdrawn.is_none()
            && let Some(paths) = self.other_texts(package)
        {
            let remedy = match self.put_back(package) {
                Ok(what) => format!("`ferro install --force {what}` puts them in place"),
                Err(why) => why,
            };
            warn(
                &mut audit,
                format!(
                    "its registry `{registry}` has other texts than those installed ({}), for the same version: {remedy}",
                    paths.join(", ")
                ),
            );
        }
        if let Some(withdrawn) = &withdrawn {
            if withdrawn.withdrawal.severity == WithdrawalSeverity::Dangerous {
                audit.status = Status::Failure;
                audit.dangerous = true;
            }
            warn(&mut audit, withdrawn.told());
        }
        if registry == "file" {
            warn(
                &mut audit,
                "installed from a formula file: nobody vouches for it but you".to_owned(),
            );
        } else if registry != OFFICIAL_REGISTRY {
            let tap = self.db.tap(registry)?;
            let present = tap.is_some() || self.paths.registries().join(registry).is_dir();
            // A registry that verifies says more than the key recorded, which may have been
            // replaced since, or is not known (after a rollback, or from a bundle).
            let verified = self.verified(registry);
            let offer = verified.map(|verified| self.offer(package, verified.delegates()));
            let key = tap.and_then(|tap| tap.key);
            match (&package.signed_by, offer) {
                _ if !present => warn(
                    &mut audit,
                    format!("its registry `{registry}` was removed: it is no longer upgraded"),
                ),
                // Said already, with what to do.
                (_, Some(_)) if withdrawn.is_some() => {}
                (_, Some(Offer::Same)) => {}
                (_, Some(Offer::Not { problem, remedy })) => warn(
                    &mut audit,
                    format!("its registry `{registry}` {problem}: {remedy}"),
                ),
                (Some(signed), _) if !signed_with_trusted_keys(signed, key.as_deref()) => warn(
                    &mut audit,
                    format!(
                        "its registry `{registry}` is no longer trusted with the key it was signed with"
                    ),
                ),
                (Some(_), _) if verified.is_none() => warn(
                    &mut audit,
                    format!(
                        "its registry `{registry}` no longer verifies (`ferro tap verify {registry}`)"
                    ),
                ),
                (None, _) if self.config.security.require_signatures => warn(
                    &mut audit,
                    format!(
                        "installed from `{registry}`, which was not signed, while security.require_signatures is on"
                    ),
                ),
                _ => {}
            }
        }
        // The versions kept beside it, where another key could have published them.
        for kept in self.db.kept_versions(&package.name)? {
            if let Some(withdrawn) = self.withdrawn_package(&kept, true)? {
                if withdrawn.withdrawal.severity == WithdrawalSeverity::Dangerous {
                    audit.status = Status::Failure;
                    audit.dangerous = true;
                }
                let told = withdrawn.told();
                warn(
                    &mut audit,
                    format!("{}, kept beside it: {told}", kept.version),
                );
                continue;
            }
            if self
                .verified(&kept.registry)
                .is_some_and(Verified::delegates)
                && let Offer::Not { problem, .. } = self.offer(&kept, true)
            {
                let (name, version, registry) = (&kept.name, &kept.version, &kept.registry);
                warn(
                    &mut audit,
                    format!(
                        "{version}, kept beside it: its registry `{registry}` {problem}: `ferro uninstall {name}@{version}` removes it"
                    ),
                );
            }
        }
        if let Err(unusable) = self.policy_usable() {
            warn(&mut audit, unusable.to_string());
        } else {
            if let Some(reason) = self.refused_by_policies(package)? {
                warn(&mut audit, format!("no longer allowed: {reason}"));
            }
            for kept in self.db.kept_versions(&package.name)? {
                if let Some(reason) = self.refused_by_policies(&kept)? {
                    let version = &kept.version;
                    let told = format!("{version}, kept beside it, is no longer allowed: {reason}");
                    warn(&mut audit, told);
                }
            }
        }
        if package.built {
            audit.notes.push(
                "built from source on this machine (its build log tells how it was isolated)"
                    .to_owned(),
            );
        }
        Ok(audit)
    }

    /// The files that the formula of its registry writes otherwise than the one a package was
    /// installed with, or that only one of them writes. `None`: it has not this version, or
    /// they are the same.
    fn other_texts(&self, package: &InstalledPackage) -> Option<Vec<String>> {
        let kept = kept_formula(package)?.install.files;
        let mut formulas = self.registries.formulas();
        let (_, now) = formulas.find(|(registry, formula)| {
            *registry == package.registry
                && formula.package.name == package.name
                && formula.package.version == package.version
        })?;
        let now = &now.install.files;
        let paths = kept.iter().filter(|file| !now.contains(file));
        let paths = paths.chain(now.iter().filter(|file| !kept.contains(file)));
        let paths: std::collections::BTreeSet<String> = paths.map(|f| f.path.clone()).collect();
        (!paths.is_empty()).then(|| paths.into_iter().collect())
    }

    /// The registry `name`, when it is signed and verified.
    pub(crate) fn verified(&self, name: &str) -> Option<&Verified> {
        let mut registries = self.registries.verified().iter();
        registries.find(|(n, _)| n == name).map(|(_, v)| v)
    }

    /// What the registry of a package, which is signed and verified, has today of it.
    /// Whether it `delegates` packages tells what could have happened.
    fn offer(&self, package: &InstalledPackage, delegates: bool) -> Offer {
        let Ok(version) = parse_version(&package.version) else {
            return Offer::Unsure;
        };
        let (name, registry) = (&package.name, &package.registry);
        let or = if delegates {
            format!(
                ", or published in the directory of another package, maybe by a key that does not sign for `{name}` (FERRO 0.40.0 and earlier did not check)"
            )
        } else {
            String::new()
        };
        // A pinned package is not replaced.
        let unpin = if self.db.pinned(name).ok().flatten().is_some() {
            format!("`ferro unpin {name}`, then ")
        } else {
            String::new()
        };
        let offered: Vec<(Version, Option<&str>)> = self
            .registries
            .formulas()
            .filter(|(registry, formula)| {
                *registry == package.registry && formula.package.name == package.name
            })
            .filter_map(|(_, formula)| {
                let digest = if package.built {
                    formula.source.as_ref().and_then(|s| s.sha256.as_deref())
                } else {
                    formula.binary_for(self.platform).map(|b| b.sha256.as_str())
                };
                Some((parse_version(&formula.package.version).ok()?, digest))
            })
            .collect();
        if offered.is_empty() {
            return Offer::Not {
                problem: format!("no longer has this package: removed{or}"),
                remedy: format!("`ferro uninstall {name}` removes it"),
            };
        }
        if offered.iter().all(|(v, _)| *v < version) {
            return Offer::Not {
                problem: format!("no longer has this version, and none after it: removed{or}"),
                remedy: format!(
                    "{unpin}`ferro install --force {registry}/{name}` puts back the latest it has"
                ),
            };
        }
        let mut digests = offered.iter().filter(|(v, _)| *v == version).map(|o| o.1);
        let is_same = |digest: &str| digest.eq_ignore_ascii_case(&package.sha256);
        if digests.clone().any(|digest| digest.is_some_and(is_same)) {
            Offer::Same
        } else if digests.clone().next().is_none() {
            // Only later ones: out of date. Where a key signs for some packages only, one it
            // had no right to publish would look the same.
            if !delegates {
                return Offer::Unsure;
            }
            Offer::Not {
                problem: "no longer offers this version, so nothing shows today who may sign it"
                    .to_owned(),
                remedy: format!("{unpin}`ferro upgrade {name}` puts a verified one in place"),
            }
        } else if digests.all(|digest| digest.is_some()) {
            Offer::Not {
                problem: format!(
                    "gives another artifact for this version: published again since{or}"
                ),
                remedy: format!("{unpin}`ferro install --force {registry}/{name}` replaces it"),
            }
        } else {
            Offer::Unsure
        }
    }
}

/// What a registry has of an installed package.
enum Offer {
    /// This very version, with the same artifact.
    Same,
    /// Only a later version (when nothing is delegated), or this one with an artifact that cannot be compared (it is
    /// no longer installed the same way).
    Unsure,
    /// Neither: why, and the command that remedies.
    Not { problem: String, remedy: String },
}

fn names(files: &[InstalledFile]) -> HashSet<&str> {
    files.iter().map(|file| file.path.as_str()).collect()
}

/// The formula kept with a package when it was installed.
fn kept_formula(package: &InstalledPackage) -> Option<Formula> {
    ferro_formula::parse_kept(package.formula.as_deref()?, &package.name).ok()
}

/// The files of a package, compared with a list of them.
#[derive(Default)]
struct Found {
    changed: Vec<String>,
    missing: Vec<String>,
    added: Vec<String>,
    /// What is as Python writes it by itself, and is not as installed.
    compiled: usize,
}

impl Found {
    fn of(root: &Path, present: &BTreeMap<String, String>, known: &[InstalledFile]) -> Found {
        let mut found = Found::default();
        let paths = names(known);
        let compiled = |path: &str| {
            ferro_installer::compiled_by_python(root, path, |module| paths.contains(module))
        };
        for file in known {
            match present.get(&file.path) {
                None => found.missing.push(file.path.clone()),
                Some(digest) if *digest == file.digest => {}
                Some(_) if compiled(&file.path) => found.compiled += 1,
                Some(_) => found.changed.push(file.path.clone()),
            }
        }
        for (path, digest) in present {
            if paths.contains(path.as_str()) || ferro_installer::is_mark(path, digest) {
                continue;
            }
            match compiled(path) {
                true => found.compiled += 1,
                false => found.added.push(path.clone()),
            }
        }
        found
    }
}

/// Whether the keys a package was signed with (`ed25519:…, ed25519:…`, or
/// `ed25519:… (delegation `name` of ed25519:…)`) are among the keys its registry
/// is trusted with now (`key`, as recorded).
pub(crate) fn signed_with_trusted_keys(signed: &str, key: Option<&str>) -> bool {
    let Some(trusted) = key.and_then(|key| crate::taps::key_set(key).ok()) else {
        return false;
    };
    // A delegated package: the root keys are those after "of".
    let root = match signed.split_once("(delegation ") {
        Some((_, rest)) => rest.split_once(" of ").map_or("", |(_, keys)| keys),
        None => signed,
    };
    let keys: Vec<&str> = root
        .split([',', ' ', '(', ')'])
        .filter(|word| word.starts_with("ed25519:"))
        .collect();
    !keys.is_empty()
        && keys.iter().all(|word| {
            ferro_security::PublicKey::parse(word).is_ok_and(|key| trusted.keys().contains(&key))
        })
}

#[cfg(test)]
mod key_tests {
    use super::signed_with_trusted_keys;

    #[test]
    fn signatures_are_compared_key_by_key() {
        let keys: Vec<String> = (0..3)
            .map(|_| {
                ferro_security::SecretKey::generate()
                    .unwrap()
                    .public()
                    .to_string()
            })
            .collect();
        let (a, b, c) = (&keys[0], &keys[1], &keys[2]);
        let both = format!("2 of {a}, {b}");
        assert!(signed_with_trusted_keys(a, Some(a)));
        assert!(signed_with_trusted_keys(&format!("{a}, {b}"), Some(&both)));
        assert!(!signed_with_trusted_keys(&format!("{a}, {c}"), Some(&both)));
        assert!(!signed_with_trusted_keys(a, Some(b)));
        assert!(!signed_with_trusted_keys(a, None));
        // Delegated: the root key counts, not the delegated one.
        let delegated = format!("{c} (delegation `team` of {a})");
        assert!(signed_with_trusted_keys(&delegated, Some(a)));
        assert!(!signed_with_trusted_keys(&delegated, Some(c)));
    }
}
