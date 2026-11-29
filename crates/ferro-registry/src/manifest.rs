//! Signed registries.
//!
//! A registry is signed with `ferro tap sign`: it then holds, at its root,
//!
//! - `ferro-registry.toml`, the manifest: every file under `formulas/` with its
//!   SHA-256, a version that goes up at every signing, and an expiry date;
//! - `ferro-registry.sig`, the Ed25519 signatures of the manifest, exactly as
//!   written: one per line, one for each key that signed it (`ferro tap sign`, then
//!   `ferro tap sign --add` for each other key).
//!
//! A registry is trusted with a [`KeySet`]: one key, or several keys and how many of
//! them must have signed (`2 of …`): no single key, lost or stolen, can then change
//! what the registry says.
//!
//! The signature makes the formulas authentic, and through their digests the
//! artifacts they name. A registry added with a key (`ferro tap add --key`) is used
//! only while it verifies: a file changed, added or removed since the signing, a
//! manifest older than one already seen (a rollback), or an expired one (frozen
//! metadata) makes FERRO refuse the whole registry.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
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
    #[error("{valid} of the keys it is trusted with signed it, {needed} must")]
    NotEnoughSignatures { valid: usize, needed: usize },
    #[error("not a key set: {0}")]
    KeySet(String),
    #[error("{0} already signed this manifest")]
    AlreadySigned(String),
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
    /// Packages the root keys delegate to other keys (the root manifest only).
    #[serde(default, rename = "delegation", skip_serializing_if = "Vec::is_empty")]
    delegations: Vec<Delegation>,
}

/// Packages whose formulas another key signs, in `delegations/<name>.toml`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delegation {
    pub name: String,
    /// The delegated key (`ed25519:…`).
    pub key: String,
    /// Package names, or prefixes ending with `*` (`lib*`).
    pub packages: Vec<String>,
}

impl Delegation {
    /// Whether the package `name` is delegated by this delegation.
    pub fn covers(&self, name: &str) -> bool {
        self.packages
            .iter()
            .any(|pattern| match pattern.strip_suffix('*') {
                Some(prefix) => name.starts_with(prefix),
                None => name == pattern,
            })
    }

    fn check(&self) -> Result<PublicKey, TrustError> {
        let valid_name = !self.name.is_empty()
            && self.name.len() <= 64
            && self
                .name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !valid_name {
            return Err(TrustError::Invalid(format!(
                "`{}` is not a delegation name (lowercase letters, digits and -)",
                self.name
            )));
        }
        if self.packages.is_empty() {
            return Err(TrustError::Invalid(format!(
                "delegation `{}` delegates no package",
                self.name
            )));
        }
        for pattern in &self.packages {
            let name = pattern.strip_suffix('*').unwrap_or(pattern);
            let valid = !name.contains('*')
                && (pattern.ends_with('*') || !name.is_empty())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_.".contains(c));
            if !valid {
                return Err(TrustError::Invalid(format!(
                    "`{pattern}` is not a package name or a prefix ending with *"
                )));
            }
        }
        Ok(PublicKey::parse(&self.key)?)
    }
}

/// The directory of the delegated manifests, at the root of a registry.
pub const DELEGATIONS: &str = "delegations";

/// What a delegated manifest signature is for: one delegation, not another.
fn delegation_context(name: &str) -> String {
    format!("ferro registry delegation v1: {name}")
}

/// The package of a `formulas/<package>/…` path.
fn package_of(path: &str) -> &str {
    path.split('/').nth(1).unwrap_or("")
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    path: String,
    sha256: String,
}

/// The keys a registry is trusted with, and how many of them must have signed it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct KeySet {
    keys: Vec<PublicKey>,
    threshold: usize,
}

impl KeySet {
    /// `keys`, of which `threshold` must have signed: at least one, at most all of
    /// them, each key once.
    pub fn new(keys: Vec<PublicKey>, threshold: usize) -> Result<KeySet, TrustError> {
        if keys.is_empty() {
            return Err(TrustError::KeySet("no key".to_owned()));
        }
        if keys.iter().enumerate().any(|(i, k)| keys[..i].contains(k)) {
            return Err(TrustError::KeySet("a key is given twice".to_owned()));
        }
        if threshold == 0 || threshold > keys.len() {
            return Err(TrustError::KeySet(format!(
                "{threshold} signature(s) cannot be required of {} key(s)",
                keys.len()
            )));
        }
        Ok(KeySet { keys, threshold })
    }

    /// `ed25519:…`, or `2 of ed25519:…, ed25519:…` (as [`fmt::Display`] writes it).
    pub fn parse(text: &str) -> Result<KeySet, TrustError> {
        let text = text.trim();
        let (threshold, list) = match text.split_once(" of ") {
            Some((count, list)) => (
                count
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| TrustError::KeySet(format!("`{count}` is not a number")))?,
                list,
            ),
            None => (1, text),
        };
        let keys = list
            .split(',')
            .map(|key| PublicKey::parse(key.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        KeySet::new(keys, threshold)
    }

    pub fn keys(&self) -> &[PublicKey] {
        &self.keys
    }

    pub fn threshold(&self) -> usize {
        self.threshold
    }
}

impl From<PublicKey> for KeySet {
    fn from(key: PublicKey) -> KeySet {
        KeySet {
            keys: vec![key],
            threshold: 1,
        }
    }
}

impl fmt::Display for KeySet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keys: Vec<String> = self.keys.iter().map(ToString::to_string).collect();
        if self.keys.len() == 1 {
            f.write_str(&keys[0])
        } else {
            write!(f, "{} of {}", self.threshold, keys.join(", "))
        }
    }
}

/// A registry whose signature holds.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Verified {
    /// The keys that signed it, of those it is trusted with (comma-separated).
    pub key: String,
    pub version: u64,
    pub signed_at: String,
    pub expires: String,
    /// The files it covers, delegated ones included.
    pub files: usize,
    /// Its delegations, each with the version of its manifest (0: none yet).
    pub delegations: Vec<VerifiedDelegation>,
}

/// A delegation of a registry whose signature holds.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct VerifiedDelegation {
    pub name: String,
    pub key: String,
    pub packages: Vec<String>,
    pub version: u64,
}

impl Verified {
    /// The delegation a package belongs to, if any.
    pub fn delegation_of(&self, package: &str) -> Option<&VerifiedDelegation> {
        self.delegations.iter().find(|d| {
            Delegation {
                name: d.name.clone(),
                key: d.key.clone(),
                packages: d.packages.clone(),
            }
            .covers(package)
        })
    }
}

/// Signs the registry in `directory` with `key`, valid for `days` from `now`
/// (seconds since the Unix epoch). The version is one more than the previous
/// manifest's, if any. Its delegations are kept, and the formulas of delegated
/// packages are left to their delegated manifests.
pub fn sign(
    directory: &Path,
    key: &SecretKey,
    days: u32,
    now: i64,
) -> Result<Verified, TrustError> {
    let delegations = previous_manifest(directory)?.map_or_else(Vec::new, |m| m.delegations);
    sign_root(directory, key, days, now, delegations)
}

/// Delegates the packages matching `packages` (names, or prefixes ending with
/// `*`) to the key `to` under `name`, and signs the root manifest with `key`.
/// Empty `packages` removes the delegation.
pub fn delegate(
    directory: &Path,
    key: &SecretKey,
    name: &str,
    to: &PublicKey,
    packages: Vec<String>,
    days: u32,
    now: i64,
) -> Result<Verified, TrustError> {
    let mut delegations = previous_manifest(directory)?.map_or_else(Vec::new, |m| m.delegations);
    delegations.retain(|d| d.name != name);
    if !packages.is_empty() {
        let delegation = Delegation {
            name: name.to_owned(),
            key: to.to_string(),
            packages,
        };
        delegation.check()?;
        for other in &delegations {
            if let Some(pattern) = delegation
                .packages
                .iter()
                .find(|p| other.packages.contains(p))
            {
                return Err(TrustError::Invalid(format!(
                    "`{pattern}` is already delegated by `{}`",
                    other.name
                )));
            }
        }
        delegations.push(delegation);
    }
    sign_root(directory, key, days, now, delegations)
}

/// Signs, with the delegated `key`, the manifest of the delegation `name`: the
/// formulas of the packages it covers.
pub fn sign_delegation(
    directory: &Path,
    key: &SecretKey,
    name: &str,
    days: u32,
    now: i64,
) -> Result<Verified, TrustError> {
    if !crate::is_registry(directory) {
        return Err(TrustError::NotARegistry(directory.display().to_string()));
    }
    let root = previous_manifest(directory)?.ok_or(TrustError::Unsigned)?;
    let delegation = root
        .delegations
        .iter()
        .find(|d| d.name == name)
        .ok_or_else(|| {
            TrustError::Invalid(format!("the registry delegates nothing to `{name}`"))
        })?;
    if delegation.check()? != key.public() {
        return Err(TrustError::Invalid(format!(
            "delegation `{name}` is to {}, not to this key",
            delegation.key
        )));
    }
    let folder = directory.join(DELEGATIONS);
    let file = folder.join(format!("{name}.toml"));
    let previous = fs::read_to_string(&file)
        .ok()
        .and_then(|text| toml::from_str::<Manifest>(&text).ok())
        .map_or(0, |m| m.version);
    let files = digests(directory, |package| delegation.covers(package))?;
    let manifest = Manifest {
        schema: SCHEMA,
        version: previous + 1,
        signed_at: format_date(now),
        expires: format_date(now + i64::from(days.max(1)) * 86_400),
        files,
        delegations: Vec::new(),
    };
    let body = toml::to_string(&manifest).map_err(|e| TrustError::Invalid(e.to_string()))?;
    let text = format!(
        "# Written by `ferro tap sign --delegation {name}`: the formulas this key signs.\n{body}"
    );
    fs::create_dir_all(&folder).map_err(|e| io("create", &folder, e))?;
    write(&file, &text)?;
    let signature = key.sign(&delegation_context(name), text.as_bytes());
    write(
        &folder.join(format!("{name}.sig")),
        &format!("{signature}\n"),
    )?;
    let mut verified = verified(&[key.public()], &manifest);
    verified.delegations = vec![VerifiedDelegation {
        name: name.to_owned(),
        key: delegation.key.clone(),
        packages: delegation.packages.clone(),
        version: manifest.version,
    }];
    Ok(verified)
}

/// The root manifest as it is, unverified (to sign the next one).
fn previous_manifest(directory: &Path) -> Result<Option<Manifest>, TrustError> {
    match fs::read_to_string(directory.join(MANIFEST)) {
        Ok(text) => toml::from_str(&text)
            .map(Some)
            .map_err(|e| TrustError::Invalid(e.message().to_owned())),
        Err(_) => Ok(None),
    }
}

/// The digests of the files under `formulas/` of the packages `wanted` keeps.
fn digests(
    directory: &Path,
    wanted: impl Fn(&str) -> bool,
) -> Result<Vec<ManifestFile>, TrustError> {
    let mut files = Vec::new();
    for (path, file) in files_of(directory)? {
        if !wanted(package_of(&path)) {
            continue;
        }
        let digest = hash_file(&file).map_err(|e| io("read", &file, e))?;
        files.push(ManifestFile {
            path,
            sha256: digest.to_string(),
        });
    }
    Ok(files)
}

fn sign_root(
    directory: &Path,
    key: &SecretKey,
    days: u32,
    now: i64,
    delegations: Vec<Delegation>,
) -> Result<Verified, TrustError> {
    if !crate::is_registry(directory) {
        return Err(TrustError::NotARegistry(directory.display().to_string()));
    }
    let previous = previous_manifest(directory)
        .ok()
        .flatten()
        .map_or(0, |manifest| manifest.version);
    let files = digests(directory, |package| {
        !delegations.iter().any(|d| d.covers(package))
    })?;
    let manifest = Manifest {
        schema: SCHEMA,
        version: previous + 1,
        signed_at: format_date(now),
        expires: format_date(now + i64::from(days.max(1)) * 86_400),
        files,
        delegations,
    };
    let body = toml::to_string(&manifest).map_err(|e| TrustError::Invalid(e.to_string()))?;
    let text = format!(
        "# Written by `ferro tap sign`, and signed in {SIGNATURE}: sign again after any change.\n{body}"
    );
    let signature = key.sign(CONTEXT, text.as_bytes());
    write(&directory.join(MANIFEST), &text)?;
    write(&directory.join(SIGNATURE), &format!("{signature}\n"))?;
    Ok(verified(&[key.public()], &manifest))
}

/// Adds the signature of `key` to the registry in `directory`, as it was signed
/// (the manifest is not changed): for registries trusted with several keys. The
/// files it lists must still be those of the registry, and the manifest not
/// expired at `now`.
pub fn cosign(directory: &Path, key: &SecretKey, now: i64) -> Result<Verified, TrustError> {
    if !crate::is_registry(directory) {
        return Err(TrustError::NotARegistry(directory.display().to_string()));
    }
    let (text, signatures) = read_signed(directory, MANIFEST, SIGNATURE)?;
    let public = key.public();
    if signatures
        .iter()
        .any(|signature| public.verify(CONTEXT, &text, signature).is_ok())
    {
        return Err(TrustError::AlreadySigned(public.to_string()));
    }
    // What is signed must be what is there: the manifest checked as a reader would
    // (its own files; the delegated ones are signed by their keys).
    let manifest = check_header(&text, 0, now)?;
    let mut listed = listing(&manifest)?;
    for delegation in &manifest.delegations {
        delegation.check()?;
    }
    let delegated = |package: &str| manifest.delegations.iter().any(|d| d.covers(package));
    compare(directory, &mut listed, &delegated)?;
    let mut lines = fs::read_to_string(directory.join(SIGNATURE)).unwrap_or_default();
    if !lines.is_empty() && !lines.ends_with('\n') {
        lines.push('\n');
    }
    lines.push_str(&format!("{}\n", key.sign(CONTEXT, &text)));
    write(&directory.join(SIGNATURE), &lines)?;
    Ok(verified(&[public], &manifest))
}

/// A manifest, as bytes, and the signatures next to it.
fn read_signed(
    directory: &Path,
    manifest: &str,
    signature: &str,
) -> Result<(Vec<u8>, Vec<Signature>), TrustError> {
    let read = |name: &str| fs::read(directory.join(name)).map_err(|_| TrustError::Unsigned);
    let (text, signatures) = (read(manifest)?, read(signature)?);
    let signatures = String::from_utf8_lossy(&signatures)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(Signature::parse)
        .collect::<Result<Vec<_>, _>>()?;
    if signatures.is_empty() {
        return Err(TrustError::Unsigned);
    }
    Ok((text, signatures))
}

/// Checks the registry in `directory`: signed by enough of `keys`, not expired at
/// `now`, a version of at least `seen`, and every file under `formulas/` as it was
/// signed (by the root keys, or by the key a package is delegated to).
pub fn verify(
    directory: &Path,
    keys: &KeySet,
    seen: u64,
    now: i64,
) -> Result<Verified, TrustError> {
    verify_with(directory, keys, seen, &BTreeMap::new(), now)
}

/// [`verify`], with the highest version seen of each delegated manifest: an older
/// one is a rollback.
pub fn verify_with(
    directory: &Path,
    keys: &KeySet,
    seen: u64,
    seen_delegations: &BTreeMap<String, u64>,
    now: i64,
) -> Result<Verified, TrustError> {
    if !crate::is_registry(directory) {
        return Err(TrustError::NotARegistry(directory.display().to_string()));
    }
    let (text, signatures) = read_signed(directory, MANIFEST, SIGNATURE)?;
    // Nothing of the manifest is believed before its signatures hold: each key
    // counts once, whatever the number of its signatures.
    let mut signers = Vec::new();
    let mut problem = SignatureError::Mismatch;
    for key in keys.keys() {
        let mut signed = false;
        for signature in &signatures {
            match key.verify(CONTEXT, &text, signature) {
                Ok(()) => signed = true,
                Err(error) => problem = error,
            }
        }
        if signed {
            signers.push(*key);
        }
    }
    if signers.len() < keys.threshold() {
        return Err(if keys.keys().len() == 1 {
            TrustError::Signature(problem)
        } else {
            TrustError::NotEnoughSignatures {
                valid: signers.len(),
                needed: keys.threshold(),
            }
        });
    }
    let manifest = check_header(&text, seen, now)?;
    let mut listed = listing(&manifest)?;
    // The root lists no file of a delegated package: that is the delegated key's.
    let mut delegations = Vec::new();
    for delegation in &manifest.delegations {
        let key = delegation.check()?;
        if delegations
            .iter()
            .any(|d: &VerifiedDelegation| d.name == delegation.name)
        {
            return Err(TrustError::Invalid(format!(
                "delegation `{}` is declared twice",
                delegation.name
            )));
        }
        if let Some(path) = listed
            .keys()
            .find(|path| delegation.covers(package_of(path)))
        {
            return Err(TrustError::Invalid(format!(
                "{path} is listed by the root manifest, but delegated to `{}`",
                delegation.name
            )));
        }
        let version = verify_delegation(
            directory,
            delegation,
            &key,
            seen_delegations.get(&delegation.name).copied().unwrap_or(0),
            now,
            &mut listed,
        )?;
        delegations.push(VerifiedDelegation {
            name: delegation.name.clone(),
            key: delegation.key.clone(),
            packages: delegation.packages.clone(),
            version,
        });
    }
    let files = listed.len();
    compare(directory, &mut listed, &|_| false)?;
    let mut verified = verified(&signers, &manifest);
    verified.files = files;
    verified.delegations = delegations;
    Ok(verified)
}

/// Checks the manifest of `delegation`, signed by `key`, and adds its files to
/// `listed`. Returns its version (0 when there is none yet: its packages then
/// have no file the registry may hold).
fn verify_delegation(
    directory: &Path,
    delegation: &Delegation,
    key: &PublicKey,
    seen: u64,
    now: i64,
    listed: &mut BTreeMap<String, String>,
) -> Result<u64, TrustError> {
    let name = &delegation.name;
    let manifest_file = format!("{DELEGATIONS}/{name}.toml");
    let signature_file = format!("{DELEGATIONS}/{name}.sig");
    if !directory.join(&manifest_file).exists() {
        if seen > 0 {
            return Err(TrustError::Missing(manifest_file));
        }
        return Ok(0);
    }
    let in_delegation =
        |error: TrustError| TrustError::Invalid(format!("delegation `{name}`: {error}"));
    let (text, signatures) =
        read_signed(directory, &manifest_file, &signature_file).map_err(in_delegation)?;
    let context = delegation_context(name);
    if !signatures
        .iter()
        .any(|signature| key.verify(&context, &text, signature).is_ok())
    {
        return Err(in_delegation(TrustError::Signature(
            SignatureError::Mismatch,
        )));
    }
    let manifest = check_header(&text, seen, now).map_err(in_delegation)?;
    if !manifest.delegations.is_empty() {
        return Err(in_delegation(TrustError::Invalid(
            "a delegated manifest cannot delegate further".to_owned(),
        )));
    }
    for (path, digest) in listing(&manifest).map_err(in_delegation)? {
        if !delegation.covers(package_of(&path)) {
            return Err(in_delegation(TrustError::Invalid(format!(
                "{path} is not a formula of a package it is delegated"
            ))));
        }
        if listed.insert(path.clone(), digest).is_some() {
            return Err(TrustError::Invalid(format!("`{path}` is listed twice")));
        }
    }
    Ok(manifest.version)
}

/// The manifest `text` once checked: its schema, its expiry at `now`, and a
/// version of at least `seen`.
fn check_header(text: &[u8], seen: u64, now: i64) -> Result<Manifest, TrustError> {
    let text =
        std::str::from_utf8(text).map_err(|_| TrustError::Invalid("not UTF-8".to_owned()))?;
    let manifest: Manifest =
        toml::from_str(text).map_err(|e| TrustError::Invalid(e.message().to_owned()))?;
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
    Ok(manifest)
}

/// The files a manifest lists, by path, each once and under `formulas/`.
fn listing(manifest: &Manifest) -> Result<BTreeMap<String, String>, TrustError> {
    let mut listed = BTreeMap::new();
    for file in &manifest.files {
        if !safe_path(&file.path) {
            return Err(TrustError::Invalid(format!(
                "`{}` is not a path under formulas/",
                file.path
            )));
        }
        if listed
            .insert(file.path.clone(), file.sha256.clone())
            .is_some()
        {
            return Err(TrustError::Invalid(format!(
                "`{}` is listed twice",
                file.path
            )));
        }
    }
    Ok(listed)
}

/// Compares the files under `formulas/` (but those of the packages `skip` keeps
/// out) with what is `listed`.
fn compare(
    directory: &Path,
    listed: &mut BTreeMap<String, String>,
    skip: &dyn Fn(&str) -> bool,
) -> Result<(), TrustError> {
    let present: Vec<_> = files_of(directory)?
        .into_iter()
        .filter(|(path, _)| !skip(package_of(path)))
        .collect();
    let names: BTreeSet<&str> = present.iter().map(|(path, _)| path.as_str()).collect();
    for (path, file) in &present {
        let Some(expected) = listed.get(path) else {
            return Err(TrustError::Unlisted(path.clone()));
        };
        let actual = hash_file(file).map_err(|e| io("read", file, e))?;
        if !actual.as_str().eq_ignore_ascii_case(expected) {
            return Err(TrustError::Changed(path.clone()));
        }
    }
    if let Some(missing) = listed.keys().find(|path| !names.contains(path.as_str())) {
        return Err(TrustError::Missing(missing.clone()));
    }
    Ok(())
}

fn verified(signers: &[PublicKey], manifest: &Manifest) -> Verified {
    Verified {
        key: signers
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", "),
        version: manifest.version,
        signed_at: manifest.signed_at.clone(),
        expires: manifest.expires.clone(),
        files: manifest.files.len(),
        delegations: Vec::new(),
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
        assert_eq!(
            verify(&directory, &KeySet::from(public), 0, NOW).unwrap(),
            signed
        );
        // Files outside formulas/ are not covered.
        fs::write(directory.join("README.md"), "changed").unwrap();
        verify(&directory, &KeySet::from(public), 1, NOW).unwrap();

        let file = directory.join("formulas/tool/tool-1.0.0.toml");
        fs::write(&file, "evil").unwrap();
        assert_eq!(
            verify(&directory, &KeySet::from(public), 0, NOW),
            Err(TrustError::Changed(
                "formulas/tool/tool-1.0.0.toml".to_owned()
            ))
        );
        fs::write(&file, "one").unwrap();
        fs::write(directory.join("formulas/tool/tool-3.0.0.toml"), "three").unwrap();
        assert!(matches!(
            verify(&directory, &KeySet::from(public), 0, NOW),
            Err(TrustError::Unlisted(_))
        ));
        fs::remove_file(directory.join("formulas/tool/tool-3.0.0.toml")).unwrap();
        fs::remove_file(directory.join("formulas/tool/tool-2.0.0.toml")).unwrap();
        assert!(matches!(
            verify(&directory, &KeySet::from(public), 0, NOW),
            Err(TrustError::Missing(_))
        ));

        // Signing again covers the change, with the next version.
        assert_eq!(sign(&directory, &key, 30, NOW).unwrap().version, 2);
        verify(&directory, &KeySet::from(public), 2, NOW).unwrap();
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn another_key_an_edited_manifest_old_or_expired_ones_are_refused() {
        let (directory, key) = registry();
        let public = key.public();
        sign(&directory, &key, 30, NOW).unwrap();
        let other = SecretKey::generate().unwrap().public();
        assert!(matches!(
            verify(&directory, &KeySet::from(other), 0, NOW),
            Err(TrustError::Signature(SignatureError::Mismatch))
        ));
        // Too late, or older than what was seen.
        assert!(matches!(
            verify(&directory, &KeySet::from(public), 0, NOW + 30 * DAY),
            Err(TrustError::Expired(_))
        ));
        assert_eq!(
            verify(&directory, &KeySet::from(public), 4, NOW),
            Err(TrustError::Rollback { found: 1, seen: 4 })
        );
        // A manifest edited by hand (here: a later expiry) breaks the signature.
        let manifest = directory.join(MANIFEST);
        let text = fs::read_to_string(&manifest).unwrap();
        fs::write(&manifest, text.replace("2026-12-28", "2099-12-28")).unwrap();
        assert!(matches!(
            verify(&directory, &KeySet::from(public), 0, NOW),
            Err(TrustError::Signature(_))
        ));
        fs::remove_file(&manifest).unwrap();
        assert_eq!(
            verify(&directory, &KeySet::from(public), 0, NOW),
            Err(TrustError::Unsigned)
        );
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn several_keys_must_sign_as_many_times_as_required() {
        let (directory, first) = registry();
        let (second, third) = (
            SecretKey::generate().unwrap(),
            SecretKey::generate().unwrap(),
        );
        let two_of_three =
            KeySet::new(vec![first.public(), second.public(), third.public()], 2).unwrap();
        sign(&directory, &first, 30, NOW).unwrap();
        // One signature of two.
        assert_eq!(
            verify(&directory, &two_of_three, 0, NOW),
            Err(TrustError::NotEnoughSignatures {
                valid: 1,
                needed: 2
            })
        );
        // The same key again counts once, and cannot sign twice.
        let again = fs::read_to_string(directory.join(SIGNATURE)).unwrap();
        fs::write(directory.join(SIGNATURE), format!("{again}{again}")).unwrap();
        assert!(matches!(
            verify(&directory, &two_of_three, 0, NOW),
            Err(TrustError::NotEnoughSignatures { valid: 1, .. })
        ));
        fs::write(directory.join(SIGNATURE), &again).unwrap();
        assert!(matches!(
            cosign(&directory, &first, NOW),
            Err(TrustError::AlreadySigned(_))
        ));
        // A key the registry is not trusted with does not count either.
        let stranger = SecretKey::generate().unwrap();
        cosign(&directory, &stranger, NOW).unwrap();
        assert!(verify(&directory, &two_of_three, 0, NOW).is_err());
        // A second trusted key: enough, and the manifest is the same.
        let manifest = fs::read_to_string(directory.join(MANIFEST)).unwrap();
        cosign(&directory, &third, NOW).unwrap();
        assert_eq!(
            fs::read_to_string(directory.join(MANIFEST)).unwrap(),
            manifest
        );
        let verified = verify(&directory, &two_of_three, 0, NOW).unwrap();
        assert_eq!(verified.version, 1);
        assert_eq!(
            verified.key,
            format!("{}, {}", first.public(), third.public())
        );
        // Each key alone is a key set of its own.
        verify(&directory, &KeySet::from(third.public()), 0, NOW).unwrap();

        // A co-signature checks the files first: nothing changed may be signed.
        fs::write(directory.join("formulas/tool/tool-1.0.0.toml"), "evil").unwrap();
        assert!(matches!(
            cosign(&directory, &second, NOW),
            Err(TrustError::Changed(_))
        ));
        fs::write(directory.join("formulas/tool/tool-1.0.0.toml"), "one").unwrap();
        // Signing anew starts again: only the signer's signature.
        sign(&directory, &second, 30, NOW).unwrap();
        assert!(matches!(
            verify(&directory, &two_of_three, 0, NOW),
            Err(TrustError::NotEnoughSignatures { valid: 1, .. })
        ));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn delegated_packages_are_signed_by_their_key_only() {
        let (directory, root) = registry();
        fs::create_dir_all(directory.join("formulas/libz")).unwrap();
        fs::write(directory.join("formulas/libz/libz-1.0.0.toml"), "z").unwrap();
        let team = SecretKey::generate().unwrap();
        let keys = KeySet::from(root.public());
        // The root keys delegate lib* to the team key.
        let signed = delegate(
            &directory,
            &root,
            "team",
            &team.public(),
            vec!["lib*".to_owned()],
            30,
            NOW,
        )
        .unwrap();
        assert_eq!(signed.files, 2, "the root lists tool only");
        // Not signed by the team yet: its package cannot be there.
        assert_eq!(
            verify(&directory, &keys, 0, NOW),
            Err(TrustError::Unlisted(
                "formulas/libz/libz-1.0.0.toml".to_owned()
            ))
        );
        // Another key cannot sign for the team.
        assert!(sign_delegation(&directory, &root, "team", 30, NOW).is_err());
        assert!(sign_delegation(&directory, &team, "nobody", 30, NOW).is_err());
        sign_delegation(&directory, &team, "team", 30, NOW).unwrap();
        let verified = verify(&directory, &keys, 0, NOW).unwrap();
        assert_eq!(verified.files, 3);
        assert_eq!(verified.delegations.len(), 1);
        assert_eq!(verified.delegations[0].version, 1);
        assert_eq!(verified.delegation_of("libz").unwrap().name, "team");
        assert!(verified.delegation_of("tool").is_none());

        // The team changes its package and signs again: no root signature needed.
        fs::write(directory.join("formulas/libz/libz-2.0.0.toml"), "z2").unwrap();
        assert!(matches!(
            verify(&directory, &keys, 0, NOW),
            Err(TrustError::Unlisted(_))
        ));
        sign_delegation(&directory, &team, "team", 30, NOW).unwrap();
        let seen: BTreeMap<String, u64> = [("team".to_owned(), 2)].into();
        assert_eq!(
            verify_with(&directory, &keys, 0, &seen, NOW)
                .unwrap()
                .delegations[0]
                .version,
            2
        );
        // An older team manifest is a rollback.
        let ahead: BTreeMap<String, u64> = [("team".to_owned(), 3)].into();
        assert!(matches!(
            verify_with(&directory, &keys, 0, &ahead, NOW),
            Err(TrustError::Invalid(message)) if message.contains("older than version 3")
        ));

        // The team key cannot sign the root's packages: a team manifest listing tool
        // is refused, and so is a team signature over another delegation's name.
        let team_manifest = directory.join("delegations/team.toml");
        let text = fs::read_to_string(&team_manifest).unwrap();
        let forged = text.replace(
            "formulas/libz/libz-1.0.0.toml",
            "formulas/tool/tool-1.0.0.toml",
        );
        fs::write(&team_manifest, &forged).unwrap();
        assert!(verify(&directory, &keys, 0, NOW).is_err());
        fs::write(&team_manifest, &text).unwrap();
        verify(&directory, &keys, 0, NOW).unwrap();
        // Its formulas changed behind its back: refused like any change.
        fs::write(directory.join("formulas/libz/libz-1.0.0.toml"), "evil").unwrap();
        assert!(matches!(
            verify(&directory, &keys, 0, NOW),
            Err(TrustError::Changed(_))
        ));
        fs::write(directory.join("formulas/libz/libz-1.0.0.toml"), "z").unwrap();

        // Signing the root again keeps the delegation; removing it gives the
        // packages back to the root keys.
        sign(&directory, &root, 30, NOW).unwrap();
        verify(&directory, &keys, 0, NOW).unwrap();
        let back = delegate(
            &directory,
            &root,
            "team",
            &team.public(),
            Vec::new(),
            30,
            NOW,
        )
        .unwrap();
        assert!(back.delegations.is_empty());
        assert_eq!(verify(&directory, &keys, 0, NOW).unwrap().files, 4);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn delegations_are_checked() {
        let (directory, root) = registry();
        let team = SecretKey::generate().unwrap().public();
        for (name, packages) in [
            ("Bad Name", vec!["lib*".to_owned()]),
            ("team", vec!["a*b".to_owned()]),
            ("team", vec!["../x".to_owned()]),
        ] {
            assert!(
                delegate(&directory, &root, name, &team, packages.clone(), 30, NOW).is_err(),
                "{name} {packages:?}"
            );
        }
        delegate(
            &directory,
            &root,
            "one",
            &team,
            vec!["lib*".to_owned()],
            30,
            NOW,
        )
        .unwrap();
        // The same packages cannot be delegated twice.
        assert!(
            delegate(
                &directory,
                &root,
                "two",
                &team,
                vec!["lib*".to_owned()],
                30,
                NOW
            )
            .is_err()
        );
        let delegation = Delegation {
            name: "x".to_owned(),
            key: team.to_string(),
            packages: vec!["lib*".to_owned(), "tool".to_owned()],
        };
        assert!(delegation.covers("libz") && delegation.covers("lib") && delegation.covers("tool"));
        assert!(!delegation.covers("tools") && !delegation.covers("zlib"));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn key_sets_are_read_and_written() {
        let keys: Vec<PublicKey> = (0..3)
            .map(|_| SecretKey::generate().unwrap().public())
            .collect();
        let set = KeySet::new(keys.clone(), 2).unwrap();
        let text = set.to_string();
        assert!(text.starts_with("2 of ed25519:"), "{text}");
        assert_eq!(KeySet::parse(&text).unwrap(), set);
        let one = KeySet::from(keys[0]);
        assert_eq!(one.to_string(), keys[0].to_string());
        assert_eq!(KeySet::parse(&keys[0].to_string()).unwrap(), one);
        for bad in [
            format!("0 of {}", keys[0]),
            format!("2 of {}", keys[0]),
            format!("2 of {}, {}", keys[0], keys[0]),
            format!("x of {}", keys[0]),
            "ed25519:nope".to_owned(),
        ] {
            assert!(KeySet::parse(&bad).is_err(), "{bad}");
        }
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
