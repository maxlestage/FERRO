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

use ferro_model::{format_date, parse_date, parse_version};
use ferro_security::{PublicKey, SecretKey, Signature, SignatureError, hash_file, hash_reader};
use serde::{Deserialize, Serialize};

use crate::Withdrawal;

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
    #[error("{MANIFEST} is not valid: {}", shown(.0))]
    Invalid(String),
    #[error("its signature expired on {}: the registry must be signed again", shown(.0))]
    Expired(String),
    #[error(
        "its manifest is version {found}, older than version {seen} already seen: an old copy is being served (a rollback)"
    )]
    Rollback { found: u64, seen: u64 },
    #[error("{} was changed since the registry was signed", shown(.0))]
    Changed(String),
    #[error("{} was added since the registry was signed", shown(.0))]
    Unlisted(String),
    #[error("{} was removed since the registry was signed", shown(.0))]
    Missing(String),
    #[error("{} is a link: a signed registry holds files only", shown(.0))]
    Link(String),
    #[error("{}, nothing was written\n  {}", not_valid(.0.len()), lines(.0))]
    Formulas(Vec<String>),
    #[error("{0}")]
    Withdrawal(String),
    #[error("cannot {action} {path}: {message}")]
    Io {
        action: &'static str,
        path: String,
        message: String,
    },
}

/// The names and texts in a registry are those of others.
fn shown(text: &str) -> String {
    ferro_security::printable(text, 2_000)
}

fn lines(problems: &[String]) -> String {
    let problems = problems.iter().map(|problem| shown(problem));
    problems.collect::<Vec<_>>().join("\n  ")
}

fn not_valid(files: usize) -> String {
    match files {
        1 => "1 file is not valid".to_owned(),
        _ => format!("{files} files are not valid"),
    }
}

/// The highest version of a manifest: the versions seen are kept as `i64`.
const LAST_VERSION: u64 = i64::MAX as u64;

/// The version that follows the one of `previous`.
fn next_version(previous: Option<&Manifest>) -> Result<u64, TrustError> {
    let version = previous.map_or(0, |manifest| manifest.version);
    version
        .checked_add(1)
        .filter(|next| *next <= LAST_VERSION)
        .ok_or_else(|| {
            TrustError::Invalid(format!(
                "its version is {version}, and there is none after {LAST_VERSION}"
            ))
        })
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

/// Packages whose formulas other keys sign, in `delegations/<name>.toml`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delegation {
    pub name: String,
    /// The delegated keys: one key (`ed25519:…`), or several and how many must
    /// sign (`2 of ed25519:…, ed25519:…`), as [`KeySet`] writes them.
    pub key: String,
    /// Package names, or prefixes ending with `*` (`lib*`).
    pub packages: Vec<String>,
}

/// Whether the package `name` is one of `packages`: names, or prefixes ending with `*`.
pub(crate) fn covers(packages: &[String], name: &str) -> bool {
    let mut patterns = packages.iter();
    patterns.any(|pattern| match pattern.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => name == pattern,
    })
}

impl Delegation {
    /// Whether the package `name` is delegated by this delegation.
    pub fn covers(&self, name: &str) -> bool {
        covers(&self.packages, name)
    }

    /// Whether every package `pattern` (a name or a prefix ending with `*`) names
    /// is covered by this delegation: a delegation of a delegation stays inside it.
    fn contains(&self, pattern: &str) -> bool {
        match pattern.strip_suffix('*') {
            None => self.covers(pattern),
            Some(prefix) => self.packages.iter().any(|own| {
                own.strip_suffix('*')
                    .is_some_and(|own_prefix| prefix.starts_with(own_prefix))
            }),
        }
    }

    fn check(&self) -> Result<KeySet, TrustError> {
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
        KeySet::parse(&self.key)
    }
}

/// How deep delegations of delegations may go.
const DELEGATION_DEPTH: usize = 4;

/// Key rotations announced by a registry: `rotations/<n>.toml`, each signed by
/// the keys it replaces and by the keys it announces (`rotations/<n>.sig`).
pub const ROTATIONS: &str = "rotations";
/// What a rotation signature is for.
const ROTATION_CONTEXT: &str = "ferro registry rotation v1";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rotation {
    schema: u32,
    /// 1, 2, 3…: applied in this order.
    number: u64,
    /// The keys the registry is signed with from now on, as [`KeySet`] writes them.
    keys: String,
    signed_at: String,
}

/// The directory of the delegated manifests, at the root of a registry.
pub const DELEGATIONS: &str = "delegations";

/// What a delegated manifest signature is for: one delegation, not another.
fn delegation_context(name: &str) -> String {
    format!("ferro registry delegation v1: {name}")
}

/// The package of a `formulas/<package>/…` path.
pub(crate) fn package_of(path: &str) -> &str {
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
    /// Its delegations (those of delegations after their parent), each with the
    /// version of its manifest (0: none yet).
    pub delegations: Vec<VerifiedDelegation>,
    /// The keys the registry is trusted with once the rotations it announces are
    /// followed: to be recorded when they differ from those it was checked with.
    pub trusted: String,
    /// The SHA-256 of the [policy](crate::carried) that the keys of the registry signed, and
    /// not those of a delegation. Known once verified, and not to whoever signs.
    #[serde(skip)]
    pub policy: Option<String>,
    /// The keys that the rotations it announces replaced, from those it was checked with.
    #[serde(skip)]
    pub retired: Vec<String>,
    /// The rotations that led to `trusted`, for [`Seen::rotations`].
    #[serde(skip)]
    pub rotations: BTreeSet<String>,
}

/// What was seen of a registry before: an older manifest is a rollback.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Seen {
    /// The highest version of its manifest.
    pub version: u64,
    /// The highest version of each delegated manifest.
    pub delegations: BTreeMap<String, u64>,
    /// The SHA-256 of the rotations that led to the keys it is trusted with, and of those before
    /// them. They are never applied again: a key that was taken away could come back by one of
    /// them, if the next ones are hidden. Not their numbers: a registry can start again at 1.
    pub rotations: BTreeSet<String>,
}

/// A delegation of a registry whose signature holds.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct VerifiedDelegation {
    pub name: String,
    /// The delegated keys, as [`KeySet`] writes them.
    pub key: String,
    pub packages: Vec<String>,
    pub version: u64,
    /// The delegation it is a delegation of; `None`: of the registry's keys.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

impl Verified {
    /// Whether it delegates packages, as its manifest says: a delegation whose own manifest
    /// is not there yet, or no longer, counts.
    pub fn delegates(&self) -> bool {
        !self.delegations.is_empty()
    }

    /// The delegation a package belongs to, the innermost one, if any.
    pub fn delegation_of(&self, package: &str) -> Option<&VerifiedDelegation> {
        self.delegations.iter().rev().find(|d| {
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
/// `*`) to the keys `to` under `name`. With `parent`, it is a delegation of that
/// delegation, whose manifest is signed again with `key` (one of its keys); without
/// it, the root manifest is signed with `key`. Empty `packages` removes it.
#[allow(clippy::too_many_arguments)]
pub fn delegate(
    directory: &Path,
    key: &SecretKey,
    name: &str,
    to: &KeySet,
    packages: Vec<String>,
    parent: Option<&str>,
    days: u32,
    now: i64,
) -> Result<Verified, TrustError> {
    let mut delegations = match parent {
        None => previous_manifest(directory)?.map_or_else(Vec::new, |m| m.delegations),
        Some(parent) => delegated_manifest(directory, parent)?
            .ok_or_else(|| {
                TrustError::Invalid(format!(
                    "delegation `{parent}` has no manifest yet: `ferro tap sign --delegation {parent}` first"
                ))
            })?
            .delegations,
    };
    delegations.retain(|d| d.name != name);
    if !packages.is_empty() {
        let delegation = Delegation {
            name: name.to_owned(),
            key: to.to_string(),
            packages,
        };
        delegation.check()?;
        if let Some(parent) = parent {
            let (outer, _) = find_delegation(directory, parent)?;
            if let Some(pattern) = delegation.packages.iter().find(|p| !outer.contains(p)) {
                return Err(TrustError::Invalid(format!(
                    "`{pattern}` is not among the packages delegated to `{parent}`"
                )));
            }
        }
        if find_delegation(directory, name).is_ok_and(|(_, at)| at.as_deref() != parent) {
            return Err(TrustError::Invalid(format!(
                "a delegation named `{name}` exists elsewhere in the registry"
            )));
        }
        for other in &delegations {
            // Each package has one place: one that two of them cover has none that holds.
            let mine = delegation.packages.iter().find(|p| other.contains(p));
            let theirs = other.packages.iter().find(|p| delegation.contains(p));
            if let Some(pattern) = mine.or(theirs) {
                return Err(TrustError::Invalid(format!(
                    "`{pattern}` is already delegated by `{}`",
                    other.name
                )));
            }
        }
        delegations.push(delegation);
    }
    match parent {
        None => sign_root(directory, key, days, now, delegations),
        Some(parent) => write_delegation(directory, key, parent, days, now, Some(delegations)),
    }
}

/// Signs, with `key` (one of its keys), the manifest of the delegation `name`: the
/// formulas of the packages it covers but does not delegate further.
pub fn sign_delegation(
    directory: &Path,
    key: &SecretKey,
    name: &str,
    days: u32,
    now: i64,
) -> Result<Verified, TrustError> {
    write_delegation(directory, key, name, days, now, None)
}

/// Adds the signature of `key` (one of its keys) to the manifest of the
/// delegation `name`, as it is: for delegations with several keys.
pub fn cosign_delegation(
    directory: &Path,
    key: &SecretKey,
    name: &str,
    now: i64,
) -> Result<Verified, TrustError> {
    if !crate::is_registry(directory) {
        return Err(TrustError::NotARegistry(directory.display().to_string()));
    }
    let (delegation, parent) = find_delegation(directory, name)?;
    let keys = delegation.check()?;
    let public = key.public();
    if !keys.keys().contains(&public) {
        return Err(TrustError::Invalid(format!(
            "{public} is not one of the keys of delegation `{name}`"
        )));
    }
    let (manifest_file, signature_file) = delegation_files(name);
    let (text, signatures) = read_signed(directory, &manifest_file, &signature_file)?;
    let context = delegation_context(name);
    if signatures
        .iter()
        .any(|signature| public.verify(&context, &text, signature).is_ok())
    {
        return Err(TrustError::AlreadySigned(public.to_string()));
    }
    let manifest = check_header(&text, 0, now)?;
    let mut listed = listing(&manifest)?;
    let outside = |package: &str| {
        !delegation.covers(package) || manifest.delegations.iter().any(|d| d.covers(package))
    };
    compare(directory, &mut listed, &outside)?;
    check_formulas(directory, listed.keys(), true)?;
    append_signature(&directory.join(&signature_file), &key.sign(&context, &text))?;
    let mut verified = verified(&[public], &manifest);
    verified.delegations = vec![VerifiedDelegation {
        name: name.to_owned(),
        key: delegation.key.clone(),
        packages: delegation.packages.clone(),
        version: manifest.version,
        parent,
    }];
    Ok(verified)
}

/// Writes and signs the manifest of the delegation `name` with `key`; with
/// `delegations`, its own delegations become those (else they are kept).
fn write_delegation(
    directory: &Path,
    key: &SecretKey,
    name: &str,
    days: u32,
    now: i64,
    delegations: Option<Vec<Delegation>>,
) -> Result<Verified, TrustError> {
    if !crate::is_registry(directory) {
        return Err(TrustError::NotARegistry(directory.display().to_string()));
    }
    let (delegation, parent) = find_delegation(directory, name)?;
    if !delegation.check()?.keys().contains(&key.public()) {
        return Err(TrustError::Invalid(format!(
            "delegation `{name}` is to {}, not to this key",
            delegation.key
        )));
    }
    let previous = delegated_manifest(directory, name)?;
    let version = next_version(previous.as_ref())?;
    let delegations =
        delegations.unwrap_or_else(|| previous.map_or_else(Vec::new, |m| m.delegations));
    let files = digests(directory, |package| {
        delegation.covers(package) && !delegations.iter().any(|d| d.covers(package))
    })?;
    check_formulas(directory, files.iter().map(|file| &file.path), true)?;
    let manifest = Manifest {
        schema: SCHEMA,
        version,
        signed_at: format_date(now),
        expires: format_date(now + i64::from(days.max(1)) * 86_400),
        files,
        delegations,
    };
    let body = toml::to_string(&manifest).map_err(|e| TrustError::Invalid(e.to_string()))?;
    let text = format!(
        "# Written by `ferro tap sign --delegation {name}`: the formulas these keys sign.\n{body}"
    );
    let (manifest_file, signature_file) = delegation_files(name);
    let folder = directory.join(DELEGATIONS);
    fs::create_dir_all(&folder).map_err(|e| io("create", &folder, e))?;
    write(&directory.join(manifest_file), &text)?;
    let signature = key.sign(&delegation_context(name), text.as_bytes());
    write(&directory.join(signature_file), &format!("{signature}\n"))?;
    let mut verified = verified(&[key.public()], &manifest);
    verified.delegations = vec![VerifiedDelegation {
        name: name.to_owned(),
        key: delegation.key.clone(),
        packages: delegation.packages.clone(),
        version: manifest.version,
        parent,
    }];
    Ok(verified)
}

/// The manifest and signature files of a delegation, from the registry's root.
fn delegation_files(name: &str) -> (String, String) {
    (
        format!("{DELEGATIONS}/{name}.toml"),
        format!("{DELEGATIONS}/{name}.sig"),
    )
}

/// The manifest of a delegation as it is, unverified (to sign the next one).
fn delegated_manifest(directory: &Path, name: &str) -> Result<Option<Manifest>, TrustError> {
    let read = there(directory, &delegation_files(name).0);
    let read = read.and_then(|text| {
        text.map(|text| toml::from_str(&text).map_err(|e| e.message().to_owned()))
            .transpose()
    });
    read.map_err(|e| TrustError::Invalid(format!("delegation `{name}`: {e}")))
}

/// The delegation named `name`, wherever it is declared (unverified), and the
/// delegation it is a delegation of (`None`: of the registry's keys).
fn find_delegation(
    directory: &Path,
    name: &str,
) -> Result<(Delegation, Option<String>), TrustError> {
    let root = previous_manifest(directory)?.ok_or(TrustError::Unsigned)?;
    let mut pending: Vec<(Delegation, Option<String>, usize)> =
        root.delegations.into_iter().map(|d| (d, None, 1)).collect();
    while let Some((delegation, parent, depth)) = pending.pop() {
        if delegation.name == name {
            return Ok((delegation, parent));
        }
        if depth < DELEGATION_DEPTH
            && let Some(manifest) = delegated_manifest(directory, &delegation.name)?
        {
            pending.extend(
                manifest
                    .delegations
                    .into_iter()
                    .map(|d| (d, Some(delegation.name.clone()), depth + 1)),
            );
        }
    }
    Err(TrustError::Invalid(format!(
        "the registry delegates nothing to `{name}`"
    )))
}

/// The delegation whose keys sign for `package`, as the manifests say (unverified): the
/// last one that covers it, when delegations have their own.
pub(crate) fn declared_delegation(directory: &Path, package: &str) -> Option<String> {
    let mut declared = previous_manifest(directory).ok()??.delegations;
    let mut last = None;
    for _ in 0..DELEGATION_DEPTH {
        let Some(delegation) = declared.into_iter().find(|d| d.covers(package)) else {
            break;
        };
        declared = delegated_manifest(directory, &delegation.name)
            .ok()
            .flatten()
            .map(|manifest| manifest.delegations)
            .unwrap_or_default();
        last = Some(delegation.name);
    }
    last
}

/// Adds a signature line to a signature file.
fn append_signature(file: &Path, signature: &Signature) -> Result<(), TrustError> {
    let mut lines = fs::read_to_string(file).unwrap_or_default();
    if !lines.is_empty() && !lines.ends_with('\n') {
        lines.push('\n');
    }
    lines.push_str(&format!("{signature}\n"));
    write(file, &lines)
}

/// The keys of `keys` that signed `text` for `context`, each once.
fn signers_of(
    keys: &KeySet,
    context: &str,
    text: &[u8],
    signatures: &[Signature],
) -> (Vec<PublicKey>, SignatureError) {
    let mut signers = Vec::new();
    let mut problem = SignatureError::Mismatch;
    for key in keys.keys() {
        let mut signed = false;
        for signature in signatures {
            match key.verify(context, text, signature) {
                Ok(()) => signed = true,
                Err(error) => problem = error,
            }
        }
        if signed {
            signers.push(*key);
        }
    }
    (signers, problem)
}

/// Announces that the registry in `directory` is signed with `to` from now on:
/// writes the next rotation, signed with `key`, one of the keys it replaces. The
/// keys it announces must sign it too (`cosign_rotation`) before clients follow it.
pub fn rotate(directory: &Path, key: &SecretKey, to: &KeySet, now: i64) -> Result<u64, TrustError> {
    if !crate::is_registry(directory) {
        return Err(TrustError::NotARegistry(directory.display().to_string()));
    }
    let number = rotation_numbers(directory)?.last().copied().unwrap_or(0) + 1;
    let rotation = Rotation {
        schema: SCHEMA,
        number,
        keys: to.to_string(),
        signed_at: format_date(now),
    };
    let body = toml::to_string(&rotation).map_err(|e| TrustError::Invalid(e.to_string()))?;
    let text = format!(
        "# Written by `ferro tap rotate`: signed by the keys it replaces and those it announces.\n{body}"
    );
    let folder = directory.join(ROTATIONS);
    fs::create_dir_all(&folder).map_err(|e| io("create", &folder, e))?;
    write(&folder.join(format!("{number}.toml")), &text)?;
    let signature = key.sign(ROTATION_CONTEXT, text.as_bytes());
    write(
        &folder.join(format!("{number}.sig")),
        &format!("{signature}\n"),
    )?;
    Ok(number)
}

/// Adds the signature of `key` to the last rotation of the registry.
pub fn cosign_rotation(directory: &Path, key: &SecretKey) -> Result<u64, TrustError> {
    let number = rotation_numbers(directory)?
        .last()
        .copied()
        .ok_or_else(|| TrustError::Invalid("the registry announces no rotation".to_owned()))?;
    let (manifest_file, signature_file) = rotation_files(number);
    let (text, signatures) = read_signed(directory, &manifest_file, &signature_file)?;
    let public = key.public();
    if signatures
        .iter()
        .any(|signature| public.verify(ROTATION_CONTEXT, &text, signature).is_ok())
    {
        return Err(TrustError::AlreadySigned(public.to_string()));
    }
    append_signature(
        &directory.join(signature_file),
        &key.sign(ROTATION_CONTEXT, &text),
    )?;
    Ok(number)
}

fn rotation_files(number: u64) -> (String, String) {
    (
        format!("{ROTATIONS}/{number}.toml"),
        format!("{ROTATIONS}/{number}.sig"),
    )
}

/// The numbers of the rotations the registry holds, in order, without a gap.
fn rotation_numbers(directory: &Path) -> Result<Vec<u64>, TrustError> {
    let mut numbers: Vec<u64> = fs::read_dir(directory.join(ROTATIONS))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            entry
                .file_name()
                .to_str()?
                .strip_suffix(".toml")?
                .parse()
                .ok()
        })
        .collect();
    numbers.sort_unstable();
    if numbers.iter().enumerate().any(|(i, n)| *n != i as u64 + 1) {
        return Err(TrustError::Invalid(format!(
            "the rotations of {ROTATIONS}/ are not numbered 1, 2, 3… without a gap"
        )));
    }
    Ok(numbers)
}

/// The keys the registry is signed with, from `trusted`, once its rotations are
/// followed: a rotation is applied when enough of the keys trusted at that point
/// and enough of the keys it announces signed it. One already applied (its keys
/// are those trusted) is passed; one signed by neither is refused. With them, those that
/// were replaced, `trusted` first, and the digests of the rotations that led to them. Those of
/// `seen` are passed.
pub fn follow_rotations(
    directory: &Path,
    trusted: &KeySet,
    seen: &BTreeSet<String>,
) -> Result<(KeySet, Vec<String>, BTreeSet<String>), TrustError> {
    let mut keys = trusted.clone();
    let mut retired = Vec::new();
    let mut followed = seen.clone();
    let mut before = Vec::new();
    for number in rotation_numbers(directory)? {
        let (manifest_file, signature_file) = rotation_files(number);
        let in_rotation =
            |error: TrustError| TrustError::Invalid(format!("rotation {number}: {error}"));
        let (text, signatures) =
            read_signed(directory, &manifest_file, &signature_file).map_err(in_rotation)?;
        let digest = hash_reader(text.as_slice())
            .map_err(|error| io("read", &directory.join(&manifest_file), error))?;
        if seen.contains(digest.as_str()) {
            continue;
        }
        before.push(digest.to_string());
        let body = std::str::from_utf8(&text)
            .map_err(|_| in_rotation(TrustError::Invalid("not UTF-8".to_owned())))?;
        let rotation: Rotation = toml::from_str(body)
            .map_err(|e| in_rotation(TrustError::Invalid(e.message().to_owned())))?;
        if rotation.schema != SCHEMA || rotation.number != number {
            return Err(in_rotation(TrustError::Invalid(
                "its schema or its number is not the expected one".to_owned(),
            )));
        }
        let next = KeySet::parse(&rotation.keys).map_err(in_rotation)?;
        let by_new = signers_of(&next, ROTATION_CONTEXT, &text, &signatures)
            .0
            .len();
        if by_new < next.threshold() {
            return Err(in_rotation(TrustError::NotEnoughSignatures {
                valid: by_new,
                needed: next.threshold(),
            }));
        }
        let by_trusted = signers_of(&keys, ROTATION_CONTEXT, &text, &signatures)
            .0
            .len();
        let known = next == keys;
        if !known && by_trusted >= keys.threshold() {
            retired.push(std::mem::replace(&mut keys, next).to_string());
        } else if !known {
            // A rotation of keys this client never trusted: the next ones may still lead to
            // the keys it trusts, or the manifest's check fails.
            continue;
        }
        followed.extend(before.drain(..));
    }
    Ok((keys, retired, followed))
}

/// The root manifest as it is, unverified (to sign the next one).
fn previous_manifest(directory: &Path) -> Result<Option<Manifest>, TrustError> {
    let Some(text) = there(directory, MANIFEST).map_err(TrustError::Invalid)? else {
        return Ok(None);
    };
    toml::from_str(&text)
        .map(Some)
        .map_err(|e| TrustError::Invalid(e.message().to_owned()))
}

/// The text of a manifest, if there is one. One that is a link or has no end is refused: it
/// would not be read where the registry is used.
fn there(directory: &Path, file: &str) -> Result<Option<String>, String> {
    crate::read_if_there(&directory.join(file), crate::LARGEST_MANIFEST)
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

/// Whether the registry in `directory` delegates packages, as its manifest says
/// (unverified: for whoever writes and signs it).
pub fn delegates(directory: &Path) -> bool {
    matches!(previous_manifest(directory), Ok(Some(manifest)) if !manifest.delegations.is_empty())
}

/// The formulas that are not in their place in the registry in `directory`, when it
/// delegates nothing: they are used, and would not be if it did.
pub fn out_of_place(directory: &Path) -> Vec<String> {
    if delegates(directory) {
        return Vec::new();
    }
    let files = files_of(directory).unwrap_or_default();
    let found = look_at(directory, files.iter().map(|(path, _)| path));
    found.misplaced.into_iter().map(|(_, said)| said).collect()
}

/// Checks the formulas and the withdrawals among `files`, about to be signed: each can be
/// used, is alone with its version and, in a registry that `delegates` packages, is in its
/// place.
fn check_formulas<'a>(
    directory: &Path,
    files: impl Iterator<Item = &'a String>,
    delegates: bool,
) -> Result<(), TrustError> {
    let found = look_at(directory, files);
    let misplaced = found.misplaced.into_iter().filter(|_| delegates);
    let problems: Vec<String> = (misplaced.chain(found.others))
        .map(|(_, problem)| problem)
        .collect();
    if problems.is_empty() {
        Ok(())
    } else {
        Err(TrustError::Formulas(problems))
    }
}

fn same_version(a: &str, b: &str) -> bool {
    a == b || matches!((parse_version(a), parse_version(b)), (Ok(a), Ok(b)) if a == b)
}

/// What is wrong with the files of a registry: the file, and what is said of it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Found {
    /// Not in its place, which matters once the registry delegates packages.
    pub misplaced: Vec<(String, String)>,
    pub others: Vec<(String, String)>,
    /// What `others` says of the second of two files that do not go together, as said of the
    /// first: it, the second, and the problem.
    pub pairs: Vec<(String, String, String)>,
}

/// Among `files`, named from the root of the registry in `directory`, the formulas that are
/// not in their place, then the other problems: one that cannot be read or used, two of the
/// same version, one that is withdrawn, a name that no manifest can have. What FERRO reads
/// neither as a formula nor as a withdrawal is not looked at further.
pub fn look_at<'a>(directory: &Path, files: impl Iterator<Item = &'a String>) -> Found {
    let mut misplaced = Vec::new();
    let mut problems = Vec::new();
    let mut pairs = Vec::new();
    let mut versions = BTreeMap::new();
    let mut formulas = Vec::new();
    let mut withdrawals = Vec::new();
    for path in files {
        if !safe_path(path) {
            let said = format!("{path}: a signed registry cannot have a name with a `\\`");
            problems.push((path.clone(), said));
            continue;
        }
        let file = directory.join(path);
        if crate::is_withdrawal(path) {
            match crate::read_text(&file).and_then(|text| Withdrawal::check(&text, path)) {
                Ok(withdrawal) => withdrawals.push((path, withdrawal)),
                Err(problem) => problems.push((path.clone(), format!("{path}: {problem}"))),
            }
            continue;
        }
        if !crate::is_formula(path) {
            continue;
        }
        let formula = match crate::read_text(&file)
            .map_err(|error| format!("{path}: {error}"))
            .and_then(|text| ferro_formula::parse(&text, path).map_err(|e| e.to_string()))
        {
            Ok(formula) => formula,
            Err(problem) => {
                problems.push((path.clone(), problem));
                continue;
            }
        };
        let name = &formula.package.name;
        if crate::in_its_place(Path::new(path), name).is_err() {
            let said = format!("{path} is the formula of `{name}`: it belongs in formulas/{name}/");
            misplaced.push((path.clone(), said));
        }
        if let Ok(version) = parse_version(&formula.package.version)
            && let Some(other) = versions.insert((name.clone(), version), path)
        {
            let version = &formula.package.version;
            let said = |of: &String, as_: &String| {
                format!("{of} is {name} {version}, as {as_} is: only one of them would be used")
            };
            problems.push((path.clone(), said(path, other)));
            pairs.push((other.clone(), path.clone(), said(other, path)));
        }
        formulas.push((path, formula));
    }
    for (path, withdrawal) in &withdrawals {
        let name = &withdrawal.name;
        if crate::in_its_place(Path::new(path), name).is_err() {
            let said = format!("{path} withdraws `{name}`: it belongs in formulas/{name}/");
            misplaced.push(((*path).clone(), said));
        }
        for (formula, _) in formulas
            .iter()
            .filter(|(_, f)| withdrawal.covers_formula(f))
        {
            let said = format!(
                "{formula} is withdrawn by {path}: it would not be used, and one of them has to go"
            );
            pairs.push(((*path).clone(), (*formula).clone(), said.clone()));
            problems.push(((*formula).clone(), said));
        }
        let offered = |version: &String| {
            let mut others = formulas.iter().map(|(_, formula)| formula);
            others.any(|f| f.package.name == *name && same_version(&f.package.version, version))
        };
        if let Some(instead) = withdrawal.instead.as_ref().filter(|v| !offered(v)) {
            let said = format!(
                "{path} says to use {instead} instead, and the registry has no such version of {name}"
            );
            problems.push(((*path).clone(), said));
        }
    }
    Found {
        misplaced,
        others: problems,
        pairs,
    }
}

/// [`look_at`] every file of the registry in `directory`, but the links and what cannot be
/// opened.
pub fn look_around(directory: &Path) -> Found {
    let there = walk(directory).unwrap_or_default();
    look_at(directory, there.files.iter().map(|(path, _)| path))
}

/// What the manifests of the registry in `directory` say that signing it again would not
/// correct: one that does not read, or that delegates to keys or packages that are none.
pub fn check_manifests(directory: &Path) -> Result<(), TrustError> {
    let Some(root) = previous_manifest(directory)? else {
        return Ok(());
    };
    next_version(Some(&root))?;
    let mut pending: Vec<(Delegation, usize)> =
        root.delegations.into_iter().map(|d| (d, 1)).collect();
    while let Some((delegation, depth)) = pending.pop() {
        delegation.check()?;
        let Some(manifest) = delegated_manifest(directory, &delegation.name)? else {
            continue;
        };
        next_version(Some(&manifest)).map_err(|e| in_delegation(&delegation.name, e))?;
        if depth < DELEGATION_DEPTH {
            pending.extend(manifest.delegations.into_iter().map(|d| (d, depth + 1)));
        }
    }
    Ok(())
}

/// Why those who trust the signed registry in `directory` would refuse it as it is, and the
/// delegation to sign again when it is not the registry itself. `None`: they would not, or
/// it is not signed. Whose keys signed it is not looked at: nothing here says which it is
/// trusted with.
pub fn out_of_date(directory: &Path, now: i64) -> Option<(TrustError, Option<String>)> {
    if !directory.join(MANIFEST).exists() && !directory.join(SIGNATURE).exists() {
        return None;
    }
    let look = || {
        let (text, _) = read_signed(directory, MANIFEST, SIGNATURE)?;
        verify_files(
            directory,
            &check_header(&text, 0, now)?,
            &BTreeMap::new(),
            now,
        )
    };
    let error = look().err()?;
    let of = match &error {
        TrustError::Changed(path) | TrustError::Unlisted(path) | TrustError::Missing(path) => {
            declared_delegation(directory, package_of(path))
        }
        _ => None,
    };
    Some((error, of))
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
    let version = next_version(previous_manifest(directory)?.as_ref())?;
    let delegated = delegates(directory);
    if !delegations.is_empty() && !delegated {
        // The first delegation: all that would be left out from now on is said, what is
        // handed over included.
        let files = files_of(directory)?;
        check_formulas(directory, files.iter().map(|(path, _)| path), true)?;
    }
    let files = digests(directory, |package| {
        !delegations.iter().any(|d| d.covers(package))
    })?;
    let paths = files.iter().map(|file| &file.path);
    // The last delegation removed: what its keys put there is not taken over as it is.
    check_formulas(directory, paths, delegated || !delegations.is_empty())?;
    let manifest = Manifest {
        schema: SCHEMA,
        version,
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
    let delegates = !manifest.delegations.is_empty();
    check_formulas(directory, listed.keys(), delegates)?;
    append_signature(&directory.join(SIGNATURE), &key.sign(CONTEXT, &text))?;
    Ok(verified(&[public], &manifest))
}

/// A manifest, as bytes, and the signatures next to it.
fn read_signed(
    directory: &Path,
    manifest: &str,
    signature: &str,
) -> Result<(Vec<u8>, Vec<Signature>), TrustError> {
    // Nothing says yet who wrote them.
    let read = |name: &str| {
        let file = directory.join(name);
        crate::read_file(&file, crate::LARGEST_MANIFEST).map_err(|_| TrustError::Unsigned)
    };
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
    let version = seen;
    let seen = Seen {
        version,
        ..Seen::default()
    };
    verify_with(directory, keys, &seen, now)
}

/// [`verify`], with all that was seen of the registry before.
pub fn verify_with(
    directory: &Path,
    keys: &KeySet,
    seen: &Seen,
    now: i64,
) -> Result<Verified, TrustError> {
    if !crate::is_registry(directory) {
        return Err(TrustError::NotARegistry(directory.display().to_string()));
    }
    // The keys announced by the registry's rotations, from those trusted.
    let (keys, retired, rotations) = follow_rotations(directory, keys, &seen.rotations)?;
    let (text, signatures) = read_signed(directory, MANIFEST, SIGNATURE)?;
    // Nothing of the manifest is believed before its signatures hold: each key
    // counts once, whatever the number of its signatures.
    let (signers, problem) = signers_of(&keys, CONTEXT, &text, &signatures);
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
    let manifest = check_header(&text, seen.version, now)?;
    let (files, delegations) = verify_files(directory, &manifest, &seen.delegations, now)?;
    let mut verified = verified(&signers, &manifest);
    verified.files = files;
    verified.delegations = delegations;
    verified.trusted = keys.to_string();
    verified.retired = retired;
    verified.rotations = rotations;
    let mut root = manifest.files.iter();
    let policy = root.find(|file| file.path == crate::carried::PLACE);
    verified.policy = policy.map(|file| file.sha256.clone());
    Ok(verified)
}

/// Checks the files of a registry against its `manifest` and those of its delegations: how
/// many they list, and the delegations.
fn verify_files(
    directory: &Path,
    manifest: &Manifest,
    seen_delegations: &BTreeMap<String, u64>,
    now: i64,
) -> Result<(usize, Vec<VerifiedDelegation>), TrustError> {
    let mut listed = listing(manifest)?;
    let mut delegations = Vec::new();
    verify_delegations(
        directory,
        &manifest.delegations,
        None,
        1,
        seen_delegations,
        now,
        &mut listed,
        &mut delegations,
    )?;
    let files = listed.len();
    compare(directory, &mut listed, &|_| false)?;
    Ok((files, delegations))
}

/// Checks the `declared` delegations of a manifest (of the registry's keys, or of
/// the delegation `parent`) whose own files are already `listed`: each one's
/// manifest, then its own delegations, adding their files to `listed`.
#[allow(clippy::too_many_arguments)]
fn verify_delegations(
    directory: &Path,
    declared: &[Delegation],
    parent: Option<&Delegation>,
    depth: usize,
    seen: &BTreeMap<String, u64>,
    now: i64,
    listed: &mut BTreeMap<String, String>,
    verified: &mut Vec<VerifiedDelegation>,
) -> Result<(), TrustError> {
    if !declared.is_empty() && depth > DELEGATION_DEPTH {
        return Err(TrustError::Invalid(format!(
            "delegations go deeper than {DELEGATION_DEPTH} levels"
        )));
    }
    for delegation in declared {
        let keys = delegation.check()?;
        if verified.iter().any(|d| d.name == delegation.name) {
            return Err(TrustError::Invalid(format!(
                "delegation `{}` is declared twice",
                delegation.name
            )));
        }
        if let Some(parent) = parent
            && let Some(pattern) = delegation.packages.iter().find(|p| !parent.contains(p))
        {
            return Err(TrustError::Invalid(format!(
                "delegation `{}` delegates `{pattern}`, which is not delegated to `{}`",
                delegation.name, parent.name
            )));
        }
        // The manifest above lists no file of a delegated package.
        if let Some(path) = listed
            .keys()
            .find(|path| delegation.covers(package_of(path)))
        {
            return Err(TrustError::Invalid(format!(
                "{path} is listed by the manifest above, but delegated to `{}`",
                delegation.name
            )));
        }
        let manifest = verify_delegation(
            directory,
            delegation,
            &keys,
            seen.get(&delegation.name).copied().unwrap_or(0),
            now,
        )?;
        let mut own = BTreeMap::new();
        if let Some(manifest) = &manifest {
            own = listing(manifest).map_err(|e| in_delegation(&delegation.name, e))?;
            if let Some(path) = own.keys().find(|path| !delegation.covers(package_of(path))) {
                return Err(in_delegation(
                    &delegation.name,
                    TrustError::Invalid(format!(
                        "{path} is not a formula of a package it is delegated"
                    )),
                ));
            }
        }
        verified.push(VerifiedDelegation {
            name: delegation.name.clone(),
            key: delegation.key.clone(),
            packages: delegation.packages.clone(),
            version: manifest.as_ref().map_or(0, |m| m.version),
            parent: parent.map(|p| p.name.clone()),
        });
        let inner = manifest.map(|m| m.delegations).unwrap_or_default();
        verify_delegations(
            directory,
            &inner,
            Some(delegation),
            depth + 1,
            seen,
            now,
            &mut own,
            verified,
        )?;
        for (path, digest) in own {
            if listed.insert(path.clone(), digest).is_some() {
                return Err(TrustError::Invalid(format!("`{path}` is listed twice")));
            }
        }
    }
    Ok(())
}

fn in_delegation(name: &str, error: TrustError) -> TrustError {
    TrustError::Invalid(format!("delegation `{name}`: {error}"))
}

/// The manifest of `delegation`, signed by enough of `keys`, not expired, of a
/// version of at least `seen`; `None` when there is none yet (its packages then
/// have no file the registry may hold).
fn verify_delegation(
    directory: &Path,
    delegation: &Delegation,
    keys: &KeySet,
    seen: u64,
    now: i64,
) -> Result<Option<Manifest>, TrustError> {
    let name = &delegation.name;
    let (manifest_file, signature_file) = delegation_files(name);
    if !directory.join(&manifest_file).exists() {
        if seen > 0 {
            return Err(TrustError::Missing(manifest_file));
        }
        return Ok(None);
    }
    let (text, signatures) = read_signed(directory, &manifest_file, &signature_file)
        .map_err(|e| in_delegation(name, e))?;
    let (signers, problem) = signers_of(keys, &delegation_context(name), &text, &signatures);
    if signers.len() < keys.threshold() {
        return Err(in_delegation(
            name,
            if keys.keys().len() == 1 {
                TrustError::Signature(problem)
            } else {
                TrustError::NotEnoughSignatures {
                    valid: signers.len(),
                    needed: keys.threshold(),
                }
            },
        ));
    }
    check_header(&text, seen, now)
        .map(Some)
        .map_err(|e| in_delegation(name, e))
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
    if !(1..=LAST_VERSION).contains(&manifest.version) {
        return Err(TrustError::Invalid(format!(
            "its version is {}, and versions go from 1 to {LAST_VERSION}",
            manifest.version
        )));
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
    let key = signers
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    Verified {
        trusted: key.clone(),
        policy: None,
        retired: Vec::new(),
        rotations: BTreeSet::new(),
        key,
        version: manifest.version,
        signed_at: manifest.signed_at.clone(),
        expires: manifest.expires.clone(),
        files: manifest.files.len(),
        delegations: Vec::new(),
    }
}

/// Every file under `formulas/`, as `formulas/…` paths with `/`, sorted. A link is
/// refused: it could lead out of the registry.
pub(crate) fn files_of(directory: &Path) -> Result<Vec<(String, PathBuf)>, TrustError> {
    let there = walk(directory)?;
    if let Some(link) = there.links.into_iter().next() {
        return Err(TrustError::Link(link));
    }
    if let Some(other) = there.others.first() {
        return Err(io("read", &directory.join(other), "it is not a plain file"));
    }
    Ok(there.files)
}

/// What is under `formulas/`, sorted.
#[derive(Default)]
struct There {
    files: Vec<(String, PathBuf)>,
    links: Vec<String>,
    /// Neither: a pipe, which may keep whoever reads it waiting for ever.
    others: Vec<String>,
}

fn walk(directory: &Path) -> Result<There, TrustError> {
    let mut there = There::default();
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
                there.links.push(relative);
            } else if kind.is_dir() {
                pending.push((relative, entry.path()));
            } else if kind.is_file() {
                there.files.push((relative, entry.path()));
            } else {
                there.others.push(relative);
            }
        }
    }
    there.files.sort();
    there.links.sort();
    there.others.sort();
    Ok(there)
}

pub fn safe_path(path: &str) -> bool {
    path.starts_with("formulas/")
        && !path.contains('\\')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// A manifest or its signature. Never where a link leads: nobody would read it there.
fn write(path: &Path, text: &str) -> Result<(), TrustError> {
    if path.is_symlink() {
        return Err(TrustError::Link(path.display().to_string()));
    }
    // In one step: half of a manifest could be neither used nor signed again.
    ferro_platform::replace_flushed(path, text).map_err(|e| io("write", path, e))
}

pub(crate) fn io(action: &'static str, path: &Path, error: impl std::fmt::Display) -> TrustError {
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

    /// A formula that can be used.
    fn formula(name: &str, version: &str) -> String {
        ferro_testkit::tool_formula(
            name,
            version,
            "https://example.org/tool.tar.gz",
            &"0".repeat(64),
            &[],
        )
    }

    fn registry() -> (PathBuf, SecretKey) {
        let directory = std::env::temp_dir().join(format!(
            "ferro-manifest-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(directory.join("formulas/tool")).unwrap();
        fs::write(
            directory.join("formulas/tool/tool-1.0.0.toml"),
            formula("tool", "1.0.0"),
        )
        .unwrap();
        fs::write(
            directory.join("formulas/tool/tool-2.0.0.toml"),
            formula("tool", "2.0.0"),
        )
        .unwrap();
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
        fs::write(&file, formula("tool", "1.0.0")).unwrap();
        fs::write(
            directory.join("formulas/tool/tool-3.0.0.toml"),
            formula("tool", "3.0.0"),
        )
        .unwrap();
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
        // One that is a link is not read, wherever it leads.
        let elsewhere = directory.join("elsewhere");
        fs::rename(&manifest, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &manifest).unwrap();
        assert_eq!(
            verify(&directory, &KeySet::from(public), 0, NOW),
            Err(TrustError::Unsigned)
        );
        fs::remove_file(&manifest).unwrap();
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
        fs::write(
            directory.join("formulas/tool/tool-1.0.0.toml"),
            formula("tool", "1.0.0"),
        )
        .unwrap();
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
        let with = |delegations: BTreeMap<String, u64>| Seen {
            delegations,
            ..Seen::default()
        };
        let (directory, root) = registry();
        fs::create_dir_all(directory.join("formulas/libz")).unwrap();
        fs::write(
            directory.join("formulas/libz/libz-1.0.0.toml"),
            formula("libz", "1.0.0"),
        )
        .unwrap();
        let team = SecretKey::generate().unwrap();
        let keys = KeySet::from(root.public());
        // The root keys delegate lib* to the team key.
        let signed = delegate(
            &directory,
            &root,
            "team",
            &KeySet::from(team.public()),
            vec!["lib*".to_owned()],
            None,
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
        // A package has one place: neither one of them, nor more than all of them.
        for pattern in ["libz", "lib*", "li*"] {
            let to = KeySet::from(SecretKey::generate().unwrap().public());
            let packages = vec![pattern.to_owned()];
            let error = delegate(&directory, &root, "other", &to, packages, None, 30, NOW);
            let error = error.unwrap_err().to_string();
            assert!(error.contains("already delegated"), "{error}");
        }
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
        fs::write(
            directory.join("formulas/libz/libz-2.0.0.toml"),
            formula("libz", "2.0.0"),
        )
        .unwrap();
        assert!(matches!(
            verify(&directory, &keys, 0, NOW),
            Err(TrustError::Unlisted(_))
        ));
        sign_delegation(&directory, &team, "team", 30, NOW).unwrap();
        let seen: BTreeMap<String, u64> = [("team".to_owned(), 2)].into();
        assert_eq!(
            verify_with(&directory, &keys, &with(seen), NOW)
                .unwrap()
                .delegations[0]
                .version,
            2
        );
        // An older team manifest is a rollback.
        let ahead: BTreeMap<String, u64> = [("team".to_owned(), 3)].into();
        assert!(matches!(
            verify_with(&directory, &keys, &with(ahead), NOW),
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
        fs::write(
            directory.join("formulas/libz/libz-1.0.0.toml"),
            formula("libz", "1.0.0"),
        )
        .unwrap();

        // Signing the root again keeps the delegation; removing it gives the
        // packages back to the root keys.
        sign(&directory, &root, 30, NOW).unwrap();
        verify(&directory, &keys, 0, NOW).unwrap();
        let back = delegate(
            &directory,
            &root,
            "team",
            &KeySet::from(team.public()),
            Vec::new(),
            None,
            30,
            NOW,
        )
        .unwrap();
        assert!(back.delegations.is_empty());
        assert_eq!(verify(&directory, &keys, 0, NOW).unwrap().files, 4);
        fs::remove_dir_all(&directory).unwrap();
    }

    /// Every file of a directory, with what it holds.
    fn every_file(directory: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files.extend(every_file(&path));
            } else {
                let content = fs::read(&path).unwrap();
                files.insert(path, content);
            }
        }
        files
    }

    /// Changes a manifest and signs it with `key`, without the checks of FERRO.
    fn forge(manifest: &Path, context: &str, key: &SecretKey, change: impl Fn(&str) -> String) {
        let text = change(&fs::read_to_string(manifest).unwrap());
        let signature = key.sign(context, text.as_bytes());
        fs::write(manifest, text).unwrap();
        fs::write(manifest.with_extension("sig"), format!("{signature}\n")).unwrap();
    }

    #[test]
    fn formulas_that_would_not_be_used_are_not_signed() {
        let (directory, root) = registry();
        let new = || SecretKey::generate().unwrap();
        let (root2, alice, bob, png) = (new(), new(), new(), new());
        let team = KeySet::new(vec![alice.public(), bob.public()], 1).unwrap();
        let write_in = |path: &str, text: &str| {
            let file = directory.join("formulas").join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        };
        write_in("libz/libz-1.0.0.toml", &formula("libz", "1.0.0"));
        // Files that are not formulas, and what FERRO does not read, are signed as before.
        write_in("libz/README.md", "read me");
        write_in("libz/patches/fix.toml", "not a formula");
        write_in("index.toml", "not a formula");
        let lib = || vec!["lib*".to_owned()];
        delegate(&directory, &root, "team", &team, lib(), None, 30, NOW).unwrap();
        sign_delegation(&directory, &alice, "team", 30, NOW).unwrap();
        verify(&directory, &KeySet::from(root.public()), 0, NOW).unwrap();

        // In the packages of the root keys, then in those of the team.
        for (package, owner) in [("tool", "root"), ("libz", "team")] {
            let place = |file: &str| directory.join(format!("formulas/{package}/{file}.toml"));
            let before = every_file(&directory);
            fs::write(place("a-misplaced"), formula("other", "9.9.9")).unwrap();
            fs::write(place("b-broken"), "schema = 9").unwrap();
            fs::write(place("b-bytes"), b"\0\xffnot text").unwrap();
            fs::write(place("c-again"), formula(package, "1.0")).unwrap();
            // Listed and signed by hand: a co-signature is asked for them.
            let files = every_file(&directory);
            let list = |text: &str| {
                let mut text = text.to_owned();
                for (file, content) in files.iter().filter(|(f, _)| !before.contains_key(*f)) {
                    let path = file.strip_prefix(&directory).unwrap().display();
                    let digest = ferro_testkit::sha256(content);
                    text.push_str(&format!(
                        "\n[[file]]\npath = \"{path}\"\nsha256 = \"{digest}\"\n"
                    ));
                }
                text
            };
            if owner == "root" {
                forge(&directory.join(MANIFEST), CONTEXT, &root, list);
            } else {
                let context = delegation_context("team");
                forge(
                    &directory.join("delegations/team.toml"),
                    &context,
                    &alice,
                    list,
                );
            }
            let written = every_file(&directory);
            let results = if owner == "root" {
                vec![
                    sign(&directory, &root, 30, NOW),
                    delegate(&directory, &root, "team", &team, lib(), None, 30, NOW),
                    cosign(&directory, &root2, NOW),
                ]
            } else {
                let keys = KeySet::from(png.public());
                let png = vec!["libpng".to_owned()];
                vec![
                    sign_delegation(&directory, &alice, "team", 30, NOW),
                    delegate(&directory, &alice, "png", &keys, png, Some("team"), 30, NOW),
                    cosign_delegation(&directory, &bob, "team", NOW),
                    // The packages taken back by the root keys: what is wrong first.
                    delegate(&directory, &root, "team", &team, Vec::new(), None, 30, NOW),
                ]
            };
            for result in results {
                let error = result.unwrap_err();
                assert!(
                    matches!(&error, TrustError::Formulas(problems) if problems.len() == 4),
                    "{owner}: {error}"
                );
                let error = error.to_string();
                for expected in [
                    "4 files are not valid, nothing was written\n  formulas/".to_owned(),
                    format!(
                        "formulas/{package}/a-misplaced.toml is the formula of `other`: it belongs in formulas/other/"
                    ),
                    format!("formulas/{package}/b-broken.toml"),
                    format!("formulas/{package}/b-bytes.toml: "),
                    format!(
                        "formulas/{package}/{package}-1.0.0.toml is {package} 1.0.0, as formulas/{package}/c-again.toml is"
                    ),
                ] {
                    assert!(error.contains(&expected), "{expected}\n{error}");
                }
            }
            assert!(
                every_file(&directory) == written,
                "{owner}: something was written"
            );
            for file in ["a-misplaced", "b-broken", "b-bytes", "c-again"] {
                fs::remove_file(place(file)).unwrap();
            }
            if owner == "root" {
                sign(&directory, &root, 30, NOW).unwrap();
            } else {
                sign_delegation(&directory, &alice, "team", 30, NOW).unwrap();
            }
        }
        verify(&directory, &KeySet::from(root.public()), 0, NOW).unwrap();
        fs::remove_dir_all(&directory).unwrap();
    }

    /// Without a delegation the keys sign for every name, and there is nothing to get round:
    /// a formula out of its place is signed and used, until something is delegated.
    #[test]
    fn a_registry_that_delegates_nothing_uses_every_formula() {
        let (directory, root) = registry();
        let name = directory.file_name().unwrap().to_str().unwrap().to_owned();
        // The formulas used as `name version`, and what is said of the others.
        let read = || {
            let mut trust = crate::Trust {
                now: NOW,
                ..Default::default()
            };
            let keys = (KeySet::from(root.public()), Default::default());
            trust.keys.insert(name.clone(), keys);
            // Among the registries of the other tests: this one is looked at.
            let set = crate::RegistrySet::load_trusted(directory.parent().unwrap(), &trust);
            let used: Vec<String> = set
                .formulas()
                .filter(|(registry, _)| *registry == name)
                .map(|(_, f)| format!("{} {}", f.package.name, f.package.version))
                .collect();
            let of_this = |w: &&String| w.contains(&name);
            (
                used,
                set.warnings()
                    .iter()
                    .filter(of_this)
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        };
        let other = directory.join("formulas/tool/other.toml");
        fs::write(&other, formula("other", "9.9.9")).unwrap();
        let every = ["other 9.9.9", "tool 1.0.0", "tool 2.0.0"].map(str::to_owned);
        let in_place = &every[1..];
        let said =
            "formulas/tool/other.toml is the formula of `other`: it belongs in formulas/other/";

        // Signed, and signed with another key too: used, and the maintainer is told.
        sign(&directory, &root, 30, NOW).unwrap();
        cosign(&directory, &SecretKey::generate().unwrap(), NOW).unwrap();
        assert_eq!(read(), (every.to_vec(), Vec::new()));
        assert_eq!(out_of_place(&directory), [said]);

        // The first delegation, of another package, of that directory or of everything: what
        // would be left out is listed, and nothing is written.
        let team = SecretKey::generate().unwrap();
        let to = KeySet::from(team.public());
        let give = |packages: &[&str]| {
            let packages = packages.iter().map(|p| (*p).to_owned()).collect();
            delegate(&directory, &root, "team", &to, packages, None, 30, NOW)
        };
        let written = every_file(&directory);
        for packages in ["libz", "tool", "*"] {
            let error = give(&[packages]).unwrap_err();
            assert!(
                matches!(&error, TrustError::Formulas(problems) if problems == &[said]),
                "{packages}: {error}"
            );
        }
        assert!(every_file(&directory) == written);

        // The root keys sign it anyway in a registry that delegates another package, whose
        // keys have signed nothing yet: left out.
        let text = fs::read_to_string(&other).unwrap();
        let entry = format!(
            "\n[[file]]\npath = \"formulas/tool/other.toml\"\nsha256 = \"{}\"\n",
            ferro_testkit::sha256(text.as_bytes())
        );
        let list = |manifest: &str| format!("{manifest}{entry}");
        fs::remove_file(&other).unwrap();
        give(&["libz"]).unwrap();
        fs::write(&other, &text).unwrap();
        forge(&directory.join(MANIFEST), CONTEXT, &root, list);
        assert!(!directory.join(DELEGATIONS).exists());
        let (used, warnings) = read();
        assert_eq!(used, in_place);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(out_of_place(&directory), [""; 0]);

        // Everything is delegated, then part of it further: left out.
        fs::remove_file(&other).unwrap();
        give(&["*"]).unwrap();
        sign_delegation(&directory, &team, "team", 30, NOW).unwrap();
        let team_file = directory.join("delegations/team.toml");
        let inner = SecretKey::generate().unwrap();
        for nested in [false, true] {
            let (file, context, key) = if nested {
                let keys = KeySet::from(inner.public());
                let tool = vec!["tool".to_owned()];
                delegate(&directory, &team, "in", &keys, tool, Some("team"), 30, NOW).unwrap();
                sign_delegation(&directory, &inner, "in", 30, NOW).unwrap();
                (directory.join("delegations/in.toml"), "in", &inner)
            } else {
                (team_file.clone(), "team", &team)
            };
            fs::write(&other, &text).unwrap();
            forge(&file, &delegation_context(context), key, list);
            let (used, warnings) = read();
            assert_eq!(
                (used.as_slice(), warnings.len()),
                (in_place, 1),
                "{context}"
            );
            if !nested {
                fs::remove_file(&other).unwrap();
            }
        }

        // The delegation is removed: what its keys left there is not signed without a word,
        // then the root keys sign for every name again.
        assert!(matches!(give(&[]), Err(TrustError::Formulas(_))));
        fs::remove_file(&other).unwrap();
        give(&[]).unwrap();
        fs::remove_dir_all(directory.join(DELEGATIONS)).unwrap();
        fs::write(&other, &text).unwrap();
        sign(&directory, &root, 30, NOW).unwrap();
        assert_eq!(read(), (every.to_vec(), Vec::new()));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn versions_that_cannot_be_kept_are_refused() {
        let (directory, root) = registry();
        let team = SecretKey::generate().unwrap();
        let keys = KeySet::from(root.public());
        let to = KeySet::from(team.public());
        let tool = vec!["tool".to_owned()];
        fs::create_dir_all(directory.join("formulas/other")).unwrap();
        fs::write(
            directory.join("formulas/other/other.toml"),
            formula("other", "1.0.0"),
        )
        .unwrap();
        delegate(&directory, &root, "team", &to, tool, None, 30, NOW).unwrap();
        sign_delegation(&directory, &team, "team", 30, NOW).unwrap();
        let context = delegation_context("team");
        let last = i64::MAX as u64;
        for (file, context, key) in [
            (MANIFEST, CONTEXT, &root),
            ("delegations/team.toml", context.as_str(), &team),
        ] {
            let manifest = directory.join(file);
            let text = fs::read_to_string(&manifest).unwrap();
            let signature = fs::read_to_string(manifest.with_extension("sig")).unwrap();
            for (version, good) in [
                (0, false),
                (1, true),
                (last, true),
                (last + 1, false),
                (u64::MAX, false),
            ] {
                forge(&manifest, context, key, |_| {
                    text.replace("\nversion = 1\n", &format!("\nversion = {version}\n"))
                });
                let result = verify(&directory, &keys, 0, NOW);
                assert_eq!(result.is_ok(), good, "{file} {version}: {result:?}");
                if version >= last {
                    // No version follows: nothing is signed, and nothing is lost.
                    let before = every_file(&directory);
                    let signed = if file == MANIFEST {
                        sign(&directory, key, 30, NOW)
                    } else {
                        sign_delegation(&directory, key, "team", 30, NOW)
                    };
                    assert!(signed.is_err(), "{file} {version}");
                    assert!(every_file(&directory) == before);
                }
            }
            fs::write(&manifest, text).unwrap();
            fs::write(manifest.with_extension("sig"), signature).unwrap();
        }
        verify(&directory, &keys, 1, NOW).unwrap();
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn delegations_are_checked() {
        let (directory, root) = registry();
        let team = KeySet::from(SecretKey::generate().unwrap().public());
        for (name, packages) in [
            ("Bad Name", vec!["lib*".to_owned()]),
            ("team", vec!["a*b".to_owned()]),
            ("team", vec!["../x".to_owned()]),
        ] {
            assert!(
                delegate(
                    &directory,
                    &root,
                    name,
                    &team,
                    packages.clone(),
                    None,
                    30,
                    NOW
                )
                .is_err(),
                "{name} {packages:?}"
            );
        }
        delegate(
            &directory,
            &root,
            "one",
            &team,
            vec!["lib*".to_owned()],
            None,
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
                None,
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
    fn delegations_have_key_sets_and_delegations_of_their_own() {
        let (directory, root) = registry();
        for package in ["libz", "libpng", "libpng-extra"] {
            fs::create_dir_all(directory.join(format!("formulas/{package}"))).unwrap();
            fs::write(
                directory.join(format!("formulas/{package}/{package}.toml")),
                formula(package, "1.0.0"),
            )
            .unwrap();
        }
        let (alice, bob, carol, png) = (
            SecretKey::generate().unwrap(),
            SecretKey::generate().unwrap(),
            SecretKey::generate().unwrap(),
            SecretKey::generate().unwrap(),
        );
        let team = KeySet::new(vec![alice.public(), bob.public(), carol.public()], 2).unwrap();
        let keys = KeySet::from(root.public());
        delegate(
            &directory,
            &root,
            "team",
            &team,
            vec!["lib*".to_owned()],
            None,
            30,
            NOW,
        )
        .unwrap();
        // One signature of two: refused.
        sign_delegation(&directory, &alice, "team", 30, NOW).unwrap();
        let error = verify(&directory, &keys, 0, NOW).unwrap_err().to_string();
        assert!(
            error.contains("1 of the keys") && error.contains("2 must"),
            "{error}"
        );
        assert!(matches!(
            cosign_delegation(&directory, &alice, "team", NOW),
            Err(TrustError::AlreadySigned(_))
        ));
        assert!(cosign_delegation(&directory, &png, "team", NOW).is_err());
        cosign_delegation(&directory, &carol, "team", NOW).unwrap();
        assert_eq!(verify(&directory, &keys, 0, NOW).unwrap().files, 5);

        // The team delegates libpng* further, to another key, which signs alone.
        let png_keys = KeySet::from(png.public());
        assert!(
            delegate(
                &directory,
                &alice,
                "png",
                &png_keys,
                vec!["zlib".to_owned()],
                Some("team"),
                30,
                NOW
            )
            .is_err(),
            "outside what the team is delegated"
        );
        delegate(
            &directory,
            &alice,
            "png",
            &png_keys,
            vec!["libpng*".to_owned()],
            Some("team"),
            30,
            NOW,
        )
        .unwrap();
        // The team manifest was signed again by alice only: carol signs it again.
        cosign_delegation(&directory, &carol, "team", NOW).unwrap();
        assert!(
            verify(&directory, &keys, 0, NOW).is_err(),
            "png has not signed yet"
        );
        sign_delegation(&directory, &png, "png", 30, NOW).unwrap();
        let verified = verify(&directory, &keys, 0, NOW).unwrap();
        assert_eq!(verified.files, 5);
        let names: Vec<_> = verified
            .delegations
            .iter()
            .map(|d| (d.name.as_str(), d.parent.as_deref()))
            .collect();
        assert_eq!(names, [("team", None), ("png", Some("team"))]);
        assert_eq!(verified.delegation_of("libpng-extra").unwrap().name, "png");
        assert_eq!(verified.delegation_of("libz").unwrap().name, "team");
        // The png key cannot sign libz.
        let png_manifest = directory.join("delegations/png.toml");
        let text = fs::read_to_string(&png_manifest).unwrap();
        fs::write(
            &png_manifest,
            text.replace("formulas/libpng/libpng.toml", "formulas/libz/libz.toml"),
        )
        .unwrap();
        assert!(verify(&directory, &keys, 0, NOW).is_err());
        fs::write(&png_manifest, &text).unwrap();
        verify(&directory, &keys, 0, NOW).unwrap();
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn rotations_announced_by_the_registry_are_followed() {
        let (directory, old) = registry();
        let (new_a, new_b) = (
            SecretKey::generate().unwrap(),
            SecretKey::generate().unwrap(),
        );
        let trusted = KeySet::from(old.public());
        sign(&directory, &old, 30, NOW).unwrap();
        assert_eq!(
            verify(&directory, &trusted, 0, NOW).unwrap().trusted,
            trusted.to_string()
        );
        // The registry announces two new keys, both needed.
        let next = KeySet::new(vec![new_a.public(), new_b.public()], 2).unwrap();
        assert_eq!(rotate(&directory, &old, &next, NOW).unwrap(), 1);
        // Not yet signed by the new keys: refused.
        assert!(verify(&directory, &trusted, 0, NOW).is_err());
        cosign_rotation(&directory, &new_a).unwrap();
        assert!(verify(&directory, &trusted, 0, NOW).is_err());
        cosign_rotation(&directory, &new_b).unwrap();
        // The manifest is still signed by the old key only: refused with the new keys.
        assert!(verify(&directory, &trusted, 0, NOW).is_err());
        sign(&directory, &new_a, 30, NOW).unwrap();
        cosign(&directory, &new_b, NOW).unwrap();
        let verified = verify(&directory, &trusted, 0, NOW).unwrap();
        assert_eq!(verified.trusted, next.to_string());
        // A client that already follows the new keys passes the rotation.
        assert_eq!(
            verify(&directory, &next, 0, NOW).unwrap().trusted,
            next.to_string()
        );

        // A rotation signed by keys never trusted is not followed.
        let (thief, thief2) = (
            SecretKey::generate().unwrap(),
            SecretKey::generate().unwrap(),
        );
        rotate(&directory, &thief, &KeySet::from(thief2.public()), NOW).unwrap();
        cosign_rotation(&directory, &thief2).unwrap();
        sign(&directory, &thief2, 30, NOW).unwrap();
        assert!(verify(&directory, &next, 0, NOW).is_err());
        assert!(verify(&directory, &trusted, 0, NOW).is_err());
        // A gap in the numbers is refused.
        fs::remove_file(directory.join("rotations/1.toml")).unwrap();
        assert!(verify(&directory, &next, 0, NOW).is_err());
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
