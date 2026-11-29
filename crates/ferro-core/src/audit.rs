//! `ferro audit`: are the installed packages still what was installed, and where do
//! they come from?
//!
//! At installation, FERRO records the SHA-256 of every file of a package and its
//! provenance: the registry, the key that registry was signed with, the artifact and
//! its digest, built from source or not. An audit compares the files on disk with
//! what was recorded, and the provenance with the trust given today.

use std::collections::BTreeMap;

use ferro_model::InstalledPackage;
use ferro_registry::OFFICIAL_REGISTRY;
use serde::Serialize;

use crate::{Error, Ferro, Status};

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
}

impl Provenance {
    pub fn of(package: &InstalledPackage) -> Provenance {
        // The formula kept at installation says where the project lives.
        let repository = package
            .formula
            .as_deref()
            .and_then(|text| ferro_formula::parse(text, &package.name).ok())
            .and_then(|formula| formula.package.repository);
        Provenance {
            registry: package.registry.clone(),
            signed_by: package.signed_by.clone(),
            source_url: package.source_url.clone(),
            sha256: package.sha256.clone(),
            built: package.built,
            origin: ferro_model::origin(&package.source_url, repository.as_deref()),
            repository,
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
    /// What else deserves attention, worst first.
    pub notes: Vec<String>,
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

    fn audit_one(&self, package: &InstalledPackage) -> Result<Audit, Error> {
        let mut audit = Audit {
            name: package.name.clone(),
            version: package.version.clone(),
            status: Status::Ok,
            provenance: Provenance::of(package),
            changed: Vec::new(),
            missing: Vec::new(),
            added: Vec::new(),
            notes: Vec::new(),
        };
        let warn = |audit: &mut Audit, note: String| {
            if audit.status == Status::Ok {
                audit.status = Status::Warning;
            }
            audit.notes.push(note);
        };

        // The files, against what was installed.
        let recorded = self.db.files(&package.name)?;
        if recorded.is_empty() {
            warn(
                &mut audit,
                format!(
                    "installed by FERRO 0.7 or older, without the digests of its files: `ferro install --force {}` makes it auditable",
                    package.name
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
            for file in &recorded {
                match present.get(&file.path) {
                    None => audit.missing.push(file.path.clone()),
                    Some(digest) if *digest != file.digest => audit.changed.push(file.path.clone()),
                    Some(_) => {}
                }
            }
            audit.added = present
                .keys()
                .filter(|path| recorded.iter().all(|file| file.path != **path))
                .cloned()
                .collect();
            if !(audit.changed.is_empty() && audit.missing.is_empty() && audit.added.is_empty()) {
                audit.status = Status::Failure;
                audit.notes.push(format!(
                    "its files are not those FERRO installed: `ferro install --force {}` puts them back",
                    package.name
                ));
            }
        }

        // The provenance, against the trust given today.
        let registry = package.registry.as_str();
        if registry == "file" {
            warn(
                &mut audit,
                "installed from a formula file: nobody vouches for it but you".to_owned(),
            );
        } else if registry != OFFICIAL_REGISTRY {
            let tap = self.db.tap(registry)?;
            let present = tap.is_some() || self.paths.registries().join(registry).is_dir();
            let verified = self
                .registries
                .verified()
                .iter()
                .any(|(name, _)| name == registry);
            let key = tap.and_then(|tap| tap.key);
            match &package.signed_by {
                _ if !present => warn(
                    &mut audit,
                    format!("its registry `{registry}` was removed: it is no longer upgraded"),
                ),
                Some(signed) if !signed_with_trusted_keys(signed, key.as_deref()) => warn(
                    &mut audit,
                    format!(
                        "its registry `{registry}` is no longer trusted with the key it was signed with"
                    ),
                ),
                Some(_) if !verified => warn(
                    &mut audit,
                    format!(
                        "its registry `{registry}` no longer verifies (`ferro tap verify {registry}`)"
                    ),
                ),
                None if self.config.security.require_signatures => warn(
                    &mut audit,
                    format!(
                        "installed from `{registry}`, which was not signed, while security.require_signatures is on"
                    ),
                ),
                _ => {}
            }
        }
        if let Some(formula) = package
            .formula
            .as_deref()
            .and_then(|text| ferro_formula::parse(text, &package.name).ok())
            && let Some(reason) = self.policy_refusal(registry, &formula, package.built)?
        {
            warn(&mut audit, format!("no longer allowed: {reason}"));
        }
        if package.built {
            audit.notes.push(
                "built from source on this machine (its build log tells how it was isolated)"
                    .to_owned(),
            );
        }
        Ok(audit)
    }
}

/// Whether the keys a package was signed with (`ed25519:…, ed25519:…`, or
/// `ed25519:… (delegation `name` of ed25519:…)`) are among the keys its registry
/// is trusted with now (`key`, as recorded).
fn signed_with_trusted_keys(signed: &str, key: Option<&str>) -> bool {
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
