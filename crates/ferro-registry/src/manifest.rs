//! Signed registries.
//!
//! A registry is signed with `ferro tap sign`: it then holds, at its root,
//!
//! - `ferro-registry.toml`, the manifest: every file under `formulas/` with its
//!   SHA-256, a version that goes up at every signing, and an expiry date;
//! - `ferro-registry.sig`, the Ed25519 signature of the manifest, exactly as written.
//!
//! The signature makes the formulas authentic, and through their digests the
//! artifacts they name. A registry added with a key (`ferro tap add --key`) is used
//! only while it verifies: a file changed, added or removed since the signing, a
//! manifest older than one already seen (a rollback), or an expired one (frozen
//! metadata) makes FERRO refuse the whole registry.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use ferro_model::{format_date, parse_date};
use ferro_security::{PublicKey, SecretKey, Signature, SignatureError, hash_file};
use serde::{Deserialize, Serialize};

/// The manifest, at the root of a signed registry.
pub const MANIFEST: &str = "ferro-registry.toml";
/// Its signature, next to it.
pub const SIGNATURE: &str = "ferro-registry.sig";
/// What a manifest signature is for: it cannot be taken for another one.
const CONTEXT: &str = "ferro registry manifest v1";
const SCHEMA: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TrustError {
    #[error("{0} is not a registry: no formulas/ directory")]
    NotARegistry(String),
    #[error("it is not signed: {MANIFEST} or {SIGNATURE} is missing")]
    Unsigned,
    #[error("{SIGNATURE}: {0}")]
    Signature(#[from] SignatureError),
    #[error("{MANIFEST} is not valid: {0}")]
    Invalid(String),
    #[error("its signature expired on {0}: the registry must be signed again")]
    Expired(String),
    #[error(
        "its manifest is version {found}, older than version {seen} already seen: an old copy is being served (a rollback)"
    )]
    Rollback { found: u64, seen: u64 },
    #[error("{0} was changed since the registry was signed")]
    Changed(String),
    #[error("{0} was added since the registry was signed")]
    Unlisted(String),
    #[error("{0} was removed since the registry was signed")]
    Missing(String),
    #[error("{0} is a link: a signed registry holds files only")]
    Link(String),
    #[error("cannot {action} {path}: {message}")]
    Io {
        action: &'static str,
        path: String,
        message: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    version: u64,
    signed_at: String,
    expires: String,
    #[serde(default, rename = "file")]
    files: Vec<ManifestFile>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    path: String,
    sha256: String,
}

/// A registry whose signature holds.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Verified {
    /// The key it is signed with.
    pub key: String,
    pub version: u64,
    pub signed_at: String,
    pub expires: String,
    /// The files it covers.
    pub files: usize,
}

/// Signs the registry in `directory` with `key`, valid for `days` from `now`
/// (seconds since the Unix epoch). The version is one more than the previous
/// manifest's, if any.
pub fn sign(
    directory: &Path,
    key: &SecretKey,
    days: u32,
    now: i64,
) -> Result<Verified, TrustError> {
    if !crate::is_registry(directory) {
        return Err(TrustError::NotARegistry(directory.display().to_string()));
    }
    let previous = fs::read_to_string(directory.join(MANIFEST))
        .ok()
        .and_then(|text| toml::from_str::<Manifest>(&text).ok())
        .map_or(0, |manifest| manifest.version);
    let mut files = Vec::new();
    for (path, file) in files_of(directory)? {
        let digest = hash_file(&file).map_err(|e| io("read", &file, e))?;
        files.push(ManifestFile {
            path,
            sha256: digest.to_string(),
        });
    }
    let manifest = Manifest {
        schema: SCHEMA,
        version: previous + 1,
        signed_at: format_date(now),
        expires: format_date(now + i64::from(days.max(1)) * 86_400),
        files,
    };
    let body = toml::to_string(&manifest).map_err(|e| TrustError::Invalid(e.to_string()))?;
    let text = format!(
        "# Written by `ferro tap sign`, and signed in {SIGNATURE}: sign again after any change.\n{body}"
    );
    let signature = key.sign(CONTEXT, text.as_bytes());
    write(&directory.join(MANIFEST), &text)?;
    write(&directory.join(SIGNATURE), &format!("{signature}\n"))?;
    Ok(verified(key.public(), &manifest))
}

/// Checks the registry in `directory`: signed with `key`, not expired at `now`, a
/// version of at least `seen`, and every file under `formulas/` as it was signed.
pub fn verify(
    directory: &Path,
    key: &PublicKey,
    seen: u64,
    now: i64,
) -> Result<Verified, TrustError> {
    if !crate::is_registry(directory) {
        return Err(TrustError::NotARegistry(directory.display().to_string()));
    }
    let read = |name: &str| fs::read(directory.join(name)).map_err(|_| TrustError::Unsigned);
    let (text, signature) = (read(MANIFEST)?, read(SIGNATURE)?);
    let signature = Signature::parse(&String::from_utf8_lossy(&signature))?;
    // Nothing of the manifest is believed before its signature holds.
    key.verify(CONTEXT, &text, &signature)?;
    let text = String::from_utf8(text).map_err(|_| TrustError::Invalid("not UTF-8".to_owned()))?;
    let manifest: Manifest =
        toml::from_str(&text).map_err(|e| TrustError::Invalid(e.message().to_owned()))?;
    if manifest.schema != SCHEMA {
        return Err(TrustError::Invalid(format!(
            "schema {} is not known (this FERRO reads schema {SCHEMA})",
            manifest.schema
        )));
    }
    let expires = parse_date(&manifest.expires)
        .ok_or_else(|| TrustError::Invalid(format!("`{}` is not a date", manifest.expires)))?;
    if now >= expires {
        return Err(TrustError::Expired(manifest.expires));
    }
    if manifest.version < seen {
        return Err(TrustError::Rollback {
            found: manifest.version,
            seen,
        });
    }
    let mut listed = BTreeMap::new();
    for file in &manifest.files {
        if !safe_path(&file.path) {
            return Err(TrustError::Invalid(format!(
                "`{}` is not a path under formulas/",
                file.path
            )));
        }
        if listed
            .insert(file.path.as_str(), file.sha256.as_str())
            .is_some()
        {
            return Err(TrustError::Invalid(format!(
                "`{}` is listed twice",
                file.path
            )));
        }
    }
    let present = files_of(directory)?;
    let names: BTreeSet<&str> = present.iter().map(|(path, _)| path.as_str()).collect();
    for (path, file) in &present {
        let Some(expected) = listed.get(path.as_str()) else {
            return Err(TrustError::Unlisted(path.clone()));
        };
        let actual = hash_file(file).map_err(|e| io("read", file, e))?;
        if !actual.as_str().eq_ignore_ascii_case(expected) {
            return Err(TrustError::Changed(path.clone()));
        }
    }
    if let Some(missing) = listed.keys().find(|path| !names.contains(*path)) {
        return Err(TrustError::Missing((*missing).to_owned()));
    }
    Ok(verified(*key, &manifest))
}

fn verified(key: PublicKey, manifest: &Manifest) -> Verified {
    Verified {
        key: key.to_string(),
        version: manifest.version,
        signed_at: manifest.signed_at.clone(),
        expires: manifest.expires.clone(),
        files: manifest.files.len(),
    }
}

/// Every file under `formulas/`, as `formulas/…` paths with `/`, sorted. A link is
/// refused: it could lead out of the registry.
fn files_of(directory: &Path) -> Result<Vec<(String, PathBuf)>, TrustError> {
    let mut files = Vec::new();
    let mut pending = vec![(String::from("formulas"), directory.join("formulas"))];
    while let Some((prefix, path)) = pending.pop() {
        let entries = fs::read_dir(&path).map_err(|e| io("read", &path, e))?;
        for entry in entries {
            let entry = entry.map_err(|e| io("read", &path, e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = format!("{prefix}/{name}");
            let kind = entry
                .file_type()
                .map_err(|e| io("read", &entry.path(), e))?;
            if kind.is_symlink() {
                return Err(TrustError::Link(relative));
            } else if kind.is_dir() {
                pending.push((relative, entry.path()));
            } else {
                files.push((relative, entry.path()));
            }
        }
    }
    files.sort();
    Ok(files)
}

fn safe_path(path: &str) -> bool {
    path.starts_with("formulas/")
        && !path.contains('\\')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn write(path: &Path, text: &str) -> Result<(), TrustError> {
    fs::write(path, text).map_err(|e| io("write", path, e))
}

fn io(action: &'static str, path: &Path, error: impl std::fmt::Display) -> TrustError {
    TrustError::Io {
        action,
        path: path.display().to_string(),
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_795_896_300; // 2026-11-28
    const DAY: i64 = 86_400;

    fn registry() -> (PathBuf, SecretKey) {
        let directory = std::env::temp_dir().join(format!(
            "ferro-manifest-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(directory.join("formulas/tool")).unwrap();
        fs::write(directory.join("formulas/tool/tool-1.0.0.toml"), "one").unwrap();
        fs::write(directory.join("formulas/tool/tool-2.0.0.toml"), "two").unwrap();
        fs::write(directory.join("README.md"), "not covered").unwrap();
        (directory, SecretKey::generate().unwrap())
    }

    #[test]
    fn a_signed_registry_verifies_until_it_changes() {
        let (directory, key) = registry();
        let public = key.public();
        let signed = sign(&directory, &key, 30, NOW).unwrap();
        assert_eq!((signed.version, signed.files), (1, 2));
        assert_eq!(
            (signed.signed_at.as_str(), signed.expires.as_str()),
            ("2026-11-28", "2026-12-28")
        );
        assert_eq!(verify(&directory, &public, 0, NOW).unwrap(), signed);
        // Files outside formulas/ are not covered.
        fs::write(directory.join("README.md"), "changed").unwrap();
        verify(&directory, &public, 1, NOW).unwrap();

        let file = directory.join("formulas/tool/tool-1.0.0.toml");
        fs::write(&file, "evil").unwrap();
        assert_eq!(
            verify(&directory, &public, 0, NOW),
            Err(TrustError::Changed(
                "formulas/tool/tool-1.0.0.toml".to_owned()
            ))
        );
        fs::write(&file, "one").unwrap();
        fs::write(directory.join("formulas/tool/tool-3.0.0.toml"), "three").unwrap();
        assert!(matches!(
            verify(&directory, &public, 0, NOW),
            Err(TrustError::Unlisted(_))
        ));
        fs::remove_file(directory.join("formulas/tool/tool-3.0.0.toml")).unwrap();
        fs::remove_file(directory.join("formulas/tool/tool-2.0.0.toml")).unwrap();
        assert!(matches!(
            verify(&directory, &public, 0, NOW),
            Err(TrustError::Missing(_))
        ));

        // Signing again covers the change, with the next version.
        assert_eq!(sign(&directory, &key, 30, NOW).unwrap().version, 2);
        verify(&directory, &public, 2, NOW).unwrap();
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn another_key_an_edited_manifest_old_or_expired_ones_are_refused() {
        let (directory, key) = registry();
        let public = key.public();
        sign(&directory, &key, 30, NOW).unwrap();
        let other = SecretKey::generate().unwrap().public();
        assert!(matches!(
            verify(&directory, &other, 0, NOW),
            Err(TrustError::Signature(SignatureError::Mismatch))
        ));
        // Too late, or older than what was seen.
        assert!(matches!(
            verify(&directory, &public, 0, NOW + 30 * DAY),
            Err(TrustError::Expired(_))
        ));
        assert_eq!(
            verify(&directory, &public, 4, NOW),
            Err(TrustError::Rollback { found: 1, seen: 4 })
        );
        // A manifest edited by hand (here: a later expiry) breaks the signature.
        let manifest = directory.join(MANIFEST);
        let text = fs::read_to_string(&manifest).unwrap();
        fs::write(&manifest, text.replace("2026-12-28", "2099-12-28")).unwrap();
        assert!(matches!(
            verify(&directory, &public, 0, NOW),
            Err(TrustError::Signature(_))
        ));
        fs::remove_file(&manifest).unwrap();
        assert_eq!(
            verify(&directory, &public, 0, NOW),
            Err(TrustError::Unsigned)
        );
        fs::remove_dir_all(&directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn links_are_refused() {
        let (directory, key) = registry();
        std::os::unix::fs::symlink("/etc/hosts", directory.join("formulas/tool/hosts.toml"))
            .unwrap();
        assert!(matches!(
            sign(&directory, &key, 30, NOW),
            Err(TrustError::Link(_))
        ));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn manifest_paths_stay_under_formulas() {
        for ok in ["formulas/a/b.toml", "formulas/x"] {
            assert!(safe_path(ok), "{ok}");
        }
        for bad in [
            "README.md",
            "formulas/../x",
            "/formulas/a",
            "formulas//a",
            "formulas/./a",
            "formulas\\a",
        ] {
            assert!(!safe_path(bad), "{bad}");
        }
    }
}
