//! `ferro tap` and `ferro update`: registries beyond the official one.
//!
//! A registry is a directory laid out as `formulas/<package>/<file>.toml`. It can be:
//!
//! - a **Git repository**, cloned over HTTPS (`git` must be installed);
//! - an **archive** (`.tar.gz`, `.tar.xz`, `.zip`) downloaded over HTTPS and extracted
//!   with the same safe extraction as packages;
//! - a **directory** of this machine, read where it is (linked, never copied or
//!   deleted).
//!
//! Fetching always happens in a staging directory, checked, then swapped in: a
//! registry is never half updated.
//!
//! A registry added with a key (`--key ed25519:…`) must be signed with it
//! (`ferro tap sign`): its signature is checked before it is added, before a refresh
//! replaces it, and every time it is read. See [`ferro_registry::manifest`].

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ferro_archive::{Options as ExtractOptions, extract};
use ferro_db::Database;
use ferro_model::{ArchiveFormat, Formula, PackageName, Tap, TapKind};
use ferro_registry::{
    KeySet, OFFICIAL_REGISTRY, RESERVED, Seen, Verified, Withdrawal, is_registry, manifest,
    read_registry,
};
use ferro_security::{PublicKey, SecretKey, check_url};
use serde::Serialize;

use crate::changes::between;
use crate::policy::{Asked, PolicyUpdate, check_carried, check_delegated};
use crate::{Changes, Error, Ferro};

/// A registry, with what it holds.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct TapInfo {
    pub tap: Tap,
    /// Formulas that can be used.
    pub formulas: usize,
    /// Formulas that cannot, and why.
    pub warnings: Vec<String>,
    /// What it withdrew.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub withdrawn: Vec<Withdrawal>,
    /// The files its formulas write themselves in their packages.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub adds: Vec<TapAdds>,
    /// What it says of the projects of its packages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projects: Option<TapProjects>,
    /// Installed packages that came from it.
    pub installed: Vec<String>,
    /// For a signed registry: whether its signature holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignatureStatus>,
    /// For the official registry: which catalog is in use.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub official: Option<crate::Official>,
}

/// A formula that writes files in its package, which are not of the vendor.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct TapAdds {
    pub package: String,
    pub version: String,
    pub texts: Vec<ferro_model::AddedText>,
}

impl TapAdds {
    fn of(formula: &Formula) -> Option<TapAdds> {
        let texts = formula.added_texts();
        (!texts.is_empty()).then(|| TapAdds {
            package: formula.package.name.clone(),
            version: formula.package.version.clone(),
            texts,
        })
    }
}

/// When the projects of the packages of a registry were looked at.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(untagged)]
pub enum TapProjects {
    Known { checked: String, packages: usize },
    Unreadable { problem: String },
}

/// The signature of a signed registry, as checked now.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum SignatureStatus {
    Valid(Verified),
    Invalid { key: String, problem: String },
}

/// How refreshing one registry went.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct TapUpdate {
    pub name: String,
    pub kind: TapKind,
    /// Formulas after the refresh; `None` when it failed.
    pub formulas: Option<usize>,
    pub error: Option<String>,
    /// The date of the published catalog in use, for the official registry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    /// What else is to know: it did not fail.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// The date a signed registry was last signed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_at: Option<String>,
    /// What is not as it was; `None` when it was not refreshed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<Changes>,
    /// How the look at its policy went, when it is followed. When it is not one of this
    /// profile, there is nothing else: neither formulas nor an error.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<PolicyUpdate>,
}

impl TapUpdate {
    /// Nothing is known of it yet.
    pub(crate) fn named(name: String) -> TapUpdate {
        TapUpdate {
            name,
            kind: TapKind::Embedded,
            formulas: None,
            error: None,
            created: None,
            notes: Vec::new(),
            signed_at: None,
            changes: None,
            policy: None,
        }
    }
}

impl Ferro {
    fn tap_dir(&self, name: &str) -> PathBuf {
        self.paths.registries().join(name)
    }

    /// Every registry: the official one, then those added, by name.
    pub fn taps(&self) -> Result<Vec<TapInfo>, Error> {
        let official_count = self
            .registries
            .registries()
            .iter()
            .find(|(name, _)| *name == OFFICIAL_REGISTRY)
            .map_or(0, |(_, count)| *count);
        let official = self.official();
        let source = match (&official.source, official.version) {
            (Some(source), Some(version)) => format!("{source}, catalog {version}"),
            _ => format!("built into ferro {}", crate::VERSION),
        };
        let mut taps = vec![TapInfo {
            tap: Tap {
                name: OFFICIAL_REGISTRY.to_owned(),
                kind: TapKind::Embedded,
                source,
                added_at: 0,
                updated_at: 0,
                key: None,
                signed_version: 0,
                allow_builds: true,
                hosts: None,
                declared_origin: false,
            },
            formulas: official_count,
            warnings: Vec::new(),
            withdrawn: self.withdrawn_from(OFFICIAL_REGISTRY),
            adds: (self.registries.formulas())
                .filter(|(registry, _)| *registry == OFFICIAL_REGISTRY)
                .filter_map(|(_, formula)| TapAdds::of(formula))
                .collect(),
            projects: self.projects_of(OFFICIAL_REGISTRY),
            installed: self.db.installed_from(OFFICIAL_REGISTRY)?,
            signature: None,
            official: Some(official),
        }];
        for tap in self.db.taps()? {
            taps.push(self.describe(tap)?);
        }
        Ok(taps)
    }

    fn describe(&self, tap: Tap) -> Result<TapInfo, Error> {
        let signature = tap.key.as_ref().map(|key| match self.check(&tap) {
            Ok(verified) => SignatureStatus::Valid(verified),
            Err(error) => SignatureStatus::Invalid {
                key: key.clone(),
                problem: error.to_string(),
            },
        });
        let delegates = matches!(&signature, Some(SignatureStatus::Valid(v)) if v.delegates());
        let read = read_registry(&self.tap_dir(&tap.name), delegates);
        // A registry whose signature fails is not used: none of its formulas are.
        let usable = !matches!(signature, Some(SignatureStatus::Invalid { .. }))
            && (tap.key.is_some() || !self.config.security.require_signatures);
        Ok(TapInfo {
            installed: self.db.installed_from(&tap.name)?,
            formulas: if usable { read.formulas.len() } else { 0 },
            adds: match usable {
                true => read.formulas.iter().filter_map(TapAdds::of).collect(),
                false => Vec::new(),
            },
            warnings: read.warnings,
            withdrawn: self.withdrawn_from(&tap.name),
            projects: self.projects_of(&tap.name),
            signature,
            official: None,
            tap,
        })
    }

    fn projects_of(&self, registry: &str) -> Option<TapProjects> {
        Some(match self.registries.projects(registry)? {
            Ok(projects) => TapProjects::Known {
                packages: projects.packages.len(),
                checked: projects.checked,
            },
            Err(problem) => TapProjects::Unreadable {
                problem: ferro_security::printable(&problem, 500),
            },
        })
    }

    fn withdrawn_from(&self, registry: &str) -> Vec<Withdrawal> {
        let all = self.registries.withdrawals();
        let of = all.filter(|(from, _)| *from == registry);
        of.map(|(_, withdrawal)| withdrawal.clone()).collect()
    }

    /// Checks the signature of a signed registry as it is now on disk.
    pub(crate) fn check(&self, tap: &Tap) -> Result<Verified, Error> {
        let key = tap
            .key
            .as_deref()
            .ok_or_else(|| Error::TapNotSigned(tap.name.clone()))?;
        let keys = key_set(key)?;
        let seen = seen(&self.db, tap, &keys)?;
        verify(&tap.name, &self.tap_dir(&tap.name), &keys, &seen)
    }

    /// Changes the trust policy of a registry: builds from source allowed or not, the
    /// hosts its artifacts may come from (`Some(empty)`: any host again), and whether
    /// they must come from the repository their formula declares.
    pub fn tap_policy(
        &mut self,
        name: &str,
        allow_builds: Option<bool>,
        hosts: Option<Vec<String>>,
        declared_origin: Option<bool>,
    ) -> Result<Tap, Error> {
        self.lock()?;
        let tap = self.signed_or_plain(name)?;
        let allow_builds = allow_builds.unwrap_or(tap.allow_builds);
        let declared_origin = declared_origin.unwrap_or(tap.declared_origin);
        let hosts = match hosts {
            None => tap.hosts.clone(),
            Some(hosts) if hosts.is_empty() => None,
            Some(hosts) => {
                let mut clean = Vec::new();
                for host in hosts {
                    let host = host.trim().trim_start_matches("*.").to_ascii_lowercase();
                    let valid = !host.is_empty()
                        && host
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
                    if !valid {
                        return Err(Error::InvalidHost(host));
                    }
                    if !clean.contains(&host) {
                        clean.push(host);
                    }
                }
                Some(clean)
            }
        };
        self.db
            .set_tap_policy(name, allow_builds, hosts.as_deref(), declared_origin)?;
        self.db
            .tap(name)?
            .ok_or_else(|| Error::UnknownTap(name.to_owned()))
    }

    /// Changes the keys a registry must be signed with (`ed25519:…`, or
    /// `2 of ed25519:…, ed25519:…`): the registry as it is now must verify with
    /// them. `None` makes it unsigned again (refused while signatures are
    /// required).
    pub fn tap_key(&mut self, name: &str, key: Option<&str>) -> Result<Tap, Error> {
        self.lock()?;
        let tap = self.signed_or_plain(name)?;
        match key {
            Some(key) => {
                let key = key_set(key)?;
                let seen = seen(&self.db, &tap, &key)?;
                let verified = verify(name, &self.tap_dir(name), &key, &seen)?;
                self.db.set_tap_key(name, Some(&key.to_string()))?;
                self.saw(name, &verified)?;
            }
            None if self.config.security.require_signatures => {
                return Err(Error::SignatureRequired(name.to_owned()));
            }
            None => self.db.set_tap_key(name, None)?,
        }
        self.reload_registries();
        self.db
            .tap(name)?
            .ok_or_else(|| Error::UnknownTap(name.to_owned()))
    }

    /// Records the versions of a registry's manifests just verified: older ones
    /// will be refused.
    fn saw(&self, name: &str, verified: &Verified) -> Result<(), Error> {
        self.db.saw_tap_version(name, verified.version)?;
        // The keys announced by the registry's rotations, from now on.
        if !verified.rotations.is_empty() {
            self.db
                .saw_tap_rotations(name, &verified.trusted, &verified.rotations)?;
        }
        if self.db.tap(name)?.and_then(|tap| tap.key).as_deref() != Some(&verified.trusted) {
            self.db.set_tap_key(name, Some(&verified.trusted))?;
        }
        for delegation in &verified.delegations {
            self.db
                .saw_delegation_version(name, &delegation.name, delegation.version)?;
        }
        Ok(())
    }

    fn signed_or_plain(&self, name: &str) -> Result<Tap, Error> {
        if name == OFFICIAL_REGISTRY {
            return Err(Error::OfficialTap);
        }
        self.db
            .tap(name)?
            .ok_or_else(|| Error::UnknownTap(name.to_owned()))
    }

    /// Why `formula` cannot be taken from `registry`: it was withdrawn, or the policies do
    /// not let it be installed this way (built from source or not). `needed`: by something
    /// else, as opposed to asked for.
    pub(crate) fn policy_refusal(
        &self,
        registry: &str,
        formula: &ferro_model::Formula,
        build: bool,
        needed: bool,
    ) -> Result<Option<String>, Error> {
        let package = &formula.package;
        match self.withdrawal_refusal(registry, &package.name, &package.version) {
            Some(withdrawn) => Ok(Some(withdrawn)),
            None => self.policies_refusal(registry, formula, build, needed),
        }
    }

    /// The same, of the policies alone: that of the environment and that of the registry.
    pub(crate) fn policies_refusal(
        &self,
        registry: &str,
        formula: &ferro_model::Formula,
        build: bool,
        needed: bool,
    ) -> Result<Option<String>, Error> {
        let package = &formula.package;
        // The policy of the environment first, then that of the registry.
        let asked = Asked {
            registry,
            name: &package.name,
            version: &package.version,
            needed,
            application: false,
            others: &[],
            last_intel: false,
            attested: false,
        };
        if let Some(reason) = self.policy_file_refusal(asked, build) {
            return Ok(Some(reason));
        }
        let Some(tap) = self.db.tap(registry)? else {
            return Ok(None);
        };
        if build && !tap.allow_builds {
            return Ok(Some(format!(
                "the policy of registry `{registry}` does not allow builds from source (`ferro tap policy {registry} --builds allow`)"
            )));
        }
        let texts = formula.added_texts();
        if tap.declared_origin && !texts.is_empty() {
            return Ok(Some(format!(
                "its formula itself writes {} in the package, and the policy of registry `{registry}` requires what is installed to come from the repository declared (`ferro tap policy {registry} --provenance any`)",
                ferro_model::listed(&texts)
            )));
        }
        let url = if build {
            formula.source.as_ref().and_then(|s| s.url.clone())
        } else {
            formula.binary_for(self.platform).map(|b| b.url.clone())
        };
        let repository = formula.package.repository.as_deref();
        if let Some(url) = &url
            && tap.declared_origin
        {
            let origin = ferro_model::origin(url, repository);
            if !origin.is_declared() {
                let declared = repository.map_or_else(
                    || "its formula declares no repository".to_owned(),
                    |repository| format!("its repository is {repository}"),
                );
                return Ok(Some(format!(
                    "{url} comes from {origin} ({declared}), and the policy of registry `{registry}` requires its artifacts to come from there (`ferro tap policy {registry} --provenance any`)"
                )));
            }
        }
        if let (Some(allowed), Some(url)) = (&tap.hosts, url) {
            let host = ferro_security::url_host(&url).unwrap_or_default();
            if !ferro_model::host_allowed(&host, allowed) {
                return Ok(Some(format!(
                    "{url} is not on a host the policy of registry `{registry}` allows ({})",
                    allowed.join(", ")
                )));
            }
        }
        Ok(None)
    }

    /// Checks the signature of a registry now (`ferro tap verify`).
    pub fn tap_verify(&self, name: &str) -> Result<Verified, Error> {
        if name == OFFICIAL_REGISTRY {
            return Err(Error::OfficialTap);
        }
        let tap = self
            .db
            .tap(name)?
            .ok_or_else(|| Error::UnknownTap(name.to_owned()))?;
        let verified = self.check(&tap)?;
        self.saw(name, &verified)?;
        Ok(verified)
    }

    /// What is known about one registry.
    pub fn tap_info(&self, name: &str) -> Result<TapInfo, Error> {
        self.taps()?
            .into_iter()
            .find(|info| info.tap.name == name)
            .ok_or_else(|| Error::UnknownTap(name.to_owned()))
    }

    /// Adds a registry from an HTTPS address (a Git repository, or an archive) or a
    /// directory of this machine. With `key`, it must be signed with that key: it is
    /// checked before anything is added.
    pub fn tap_add(
        &mut self,
        name: &str,
        source: &str,
        key: Option<&str>,
    ) -> Result<TapInfo, Error> {
        self.lock()?;
        let name = PackageName::new(name)?.as_str().to_owned();
        if RESERVED.contains(&name.as_str()) {
            return Err(Error::TapReserved(name));
        }
        let key = key.map(key_set).transpose()?;
        if key.is_none() && self.config.security.require_signatures {
            return Err(Error::SignatureRequired(name));
        }
        if let Some(reason) = self.registry_refusal(&name, key.is_some()) {
            return Err(Error::TapRefused { name, reason });
        }
        let destination = self.tap_dir(&name);
        if self.db.tap(&name)?.is_some() {
            return Err(Error::TapExists(name));
        }
        if fs::symlink_metadata(&destination).is_ok() {
            let path = destination.display().to_string();
            return Err(Error::TapNotAdded { name, path });
        }
        let (kind, source) = classify(source)?;
        let mut version = 0;
        let mut delegated = Vec::new();
        let (staging, path) = match kind {
            TapKind::Local => {
                let path = PathBuf::from(&source);
                if !is_registry(&path) {
                    return Err(Error::NotARegistry { origin: source });
                }
                if let Some(key) = &key {
                    let verified = verify(&name, &path, key, &Seen::default())?;
                    version = verified.version;
                    delegated = verified.delegations;
                }
                (None, path)
            }
            _ => {
                let staging = self.fetch(&name, kind, &source)?;
                if let Some(key) = &key {
                    match verify(&name, &staging, key, &Seen::default()) {
                        Ok(verified) => {
                            version = verified.version;
                            delegated = verified.delegations;
                        }
                        Err(error) => {
                            let _ = fs::remove_dir_all(&staging);
                            return Err(error);
                        }
                    }
                }
                (Some(staging.clone()), staging)
            }
        };
        let key = key.map(|key| key.to_string());
        // Recorded first: a registry that is there without its key would be read as one that is
        // not signed. One that is recorded and not there is only fetched again.
        let recorded = self
            .db
            .add_tap(&name, kind, &source, key.as_deref(), version);
        let placed = recorded.map_err(Error::from).and_then(|()| {
            let placed = match &staging {
                Some(staging) => fs::rename(staging, &destination),
                None => ferro_platform::symlink(&path, &destination),
            };
            placed.map_err(|e| io("install", &destination, e))
        });
        if let Err(error) = placed {
            let _ = self.db.remove_tap(&name);
            if let Some(staging) = &staging {
                let _ = fs::remove_dir_all(staging);
            }
            return Err(error);
        }
        for delegation in &delegated {
            self.db
                .saw_delegation_version(&name, &delegation.name, delegation.version)?;
        }
        self.reload_registries();
        let tap = self
            .db
            .tap(&name)?
            .ok_or_else(|| Error::UnknownTap(name.clone()))?;
        tracing::info!(tap = name, source, "registry added");
        self.describe(tap)
    }

    /// Removes a registry. Packages installed from it stay installed; it is refused
    /// while there are some, unless `force`.
    pub fn tap_remove(&mut self, name: &str, force: bool) -> Result<Tap, Error> {
        self.lock()?;
        if name == OFFICIAL_REGISTRY {
            return Err(Error::OfficialTap);
        }
        let tap = self
            .db
            .tap(name)?
            .ok_or_else(|| Error::UnknownTap(name.to_owned()))?;
        let installed = self.db.installed_from(name)?;
        if !installed.is_empty() && !force {
            return Err(Error::TapInUse {
                name: name.to_owned(),
                packages: installed,
            });
        }
        let directory = self.tap_dir(name);
        match fs::symlink_metadata(&directory) {
            // A local registry is the user's directory: only the link goes.
            Ok(meta) if meta.file_type().is_symlink() => {
                fs::remove_file(&directory).map_err(|e| io("remove", &directory, e))?;
            }
            Ok(_) => fs::remove_dir_all(&directory).map_err(|e| io("remove", &directory, e))?,
            Err(_) => {}
        }
        self.db.remove_tap(name)?;
        self.reload_registries();
        Ok(tap)
    }

    /// Refreshes the registries (`name`, or all of them), the official one included. A
    /// registry that cannot be refreshed keeps its previous formulas; the others are
    /// refreshed anyway.
    pub fn update(&mut self, name: Option<&str>) -> Result<Vec<TapUpdate>, Error> {
        self.lock()?;
        let taps: Vec<Tap> = match name {
            Some(OFFICIAL_REGISTRY) => Vec::new(),
            Some(name) => match self.db.tap(name)? {
                Some(tap) => vec![tap],
                // Followed from another profile.
                None if self.follows(name) => Vec::new(),
                None => return Err(Error::UnknownTap(name.to_owned())),
            },
            None => self.db.taps()?,
        };
        let before = self.registries.clone();
        let keys: BTreeMap<String, Option<String>> = taps
            .iter()
            .map(|tap| (tap.name.clone(), tap.key.clone()))
            .collect();
        let official = name.is_none_or(|name| name == OFFICIAL_REGISTRY);
        let official = official.then(|| self.update_official()).flatten();
        let mut report = Vec::from_iter(official);
        let mut silent = BTreeSet::new();
        for tap in &taps {
            let (formulas, error) = match self.refresh(tap) {
                Ok(formulas) => (Some(formulas), None),
                Err(error) => {
                    if matches!(error, Error::Git { .. } | Error::Download(_)) {
                        silent.insert(tap.name.clone());
                    }
                    (None, Some(error.to_string()))
                }
            };
            report.push(TapUpdate {
                kind: tap.kind,
                formulas,
                error,
                ..TapUpdate::named(tap.name.clone())
            });
        }
        self.reload_registries();
        let withdrawn = self.withdrawn()?;
        let mut here = self.db.all_installed()?;
        here.extend(self.db.all_kept()?);
        for update in &mut report {
            let name = &update.name;
            let mut verified = self.registries.verified().iter();
            let verified = verified.find(|(of, _)| of == name);
            update.signed_at = verified.map(|(_, verified)| verified.signed_at.clone());
            if update.error.is_none() {
                let key = keys.get(name).and_then(Option::as_deref);
                let after = &self.registries;
                update.changes = Some(between(&before, after, name, key, &withdrawn, &here));
            }
        }
        // No policy keeps from it: it would refuse what puts it right.
        let is_followed =
            |name| self.follows(name) || taps.iter().any(|tap| self.follows_what_is_at(tap));
        if name.is_none_or(is_followed) || self.follows_nobody_knows_what() {
            self.update_followed(&taps, &silent, &mut report);
        }
        Ok(report)
    }

    fn refresh(&self, tap: &Tap) -> Result<usize, Error> {
        let destination = self.tap_dir(&tap.name);
        let key = tap.key.as_deref().map(key_set).transpose()?;
        let verified;
        if tap.kind != TapKind::Local {
            let staging = self.fetch(&tap.name, tap.kind, &tap.source)?;
            // A signed registry is replaced only by a newer copy that verifies.
            verified = match &key {
                Some(key) => {
                    let seen = seen(&self.db, tap, key)?;
                    match verify(&tap.name, &staging, key, &seen) {
                        Ok(verified) => Some(verified),
                        Err(error) => {
                            let _ = fs::remove_dir_all(&staging);
                            return Err(error);
                        }
                    }
                }
                None => None,
            };
            // The old version steps aside, the new one takes its place, then the old
            // one goes: there is always a whole registry in place.
            let previous = self.paths.tmp().join(format!("tap-{}-previous", tap.name));
            let _ = fs::remove_dir_all(&previous);
            if ferro_platform::exchange(&staging, &destination).is_ok() {
                let _ = fs::remove_dir_all(&staging);
            } else {
                if destination.exists() {
                    fs::rename(&destination, &previous).map_err(|e| io("move", &destination, e))?;
                }
                if let Err(error) = fs::rename(&staging, &destination) {
                    let _ = fs::rename(&previous, &destination);
                    return Err(io("install", &destination, error));
                }
                let _ = fs::remove_dir_all(&previous);
            }
            let registries = self.paths.registries();
            ferro_platform::flush_alone([&*registries])
                .map_err(|e| io("write to the disk", &registries, e))?;
        } else if !is_registry(&destination) {
            return Err(Error::NotARegistry {
                origin: tap.source.clone(),
            });
        } else if let Some(key) = &key {
            let seen = seen(&self.db, tap, key)?;
            verified = Some(verify(&tap.name, &destination, key, &seen)?);
        } else {
            verified = None;
        }
        // Once the copy is in place: an interruption before would leave the one of before,
        // older than what was seen, and no longer used. One after is made up for when the
        // registries are read.
        if let Some(verified) = &verified {
            self.saw(&tap.name, verified)?;
        }
        self.db.touch_tap(&tap.name)?;
        let delegates = verified.is_some_and(|verified| verified.delegates());
        Ok(read_registry(&destination, delegates).formulas.len())
    }

    /// Fetches a Git or archive registry into a staging directory, and checks it.
    /// Returns the directory to move into place.
    pub(crate) fn fetch(&self, name: &str, kind: TapKind, source: &str) -> Result<PathBuf, Error> {
        let staging = self.paths.tmp().join(format!("tap-{name}"));
        let _ = fs::remove_dir_all(&staging);
        let result = match kind {
            TapKind::Git => self.may_ask(source).and_then(|()| clone(source, &staging)),
            TapKind::Archive => self.download_registry(name, source, &staging),
            TapKind::Embedded | TapKind::Local => Ok(()),
        }
        .and_then(|()| registry_root(&staging, source));
        // On the disk before it is put in place: a power cut leaves no half registry.
        let result = result.and_then(|root| {
            ferro_platform::flush(&[&root], &[]).map_err(|e| io("write to the disk", &root, e))?;
            Ok(root)
        });
        match result {
            Ok(root) if root == staging => Ok(staging),
            // The registry is one level down (a GitHub archive): that level comes up.
            Ok(root) => {
                let lifted = self.paths.tmp().join(format!("tap-{name}-root"));
                let _ = fs::remove_dir_all(&lifted);
                fs::rename(&root, &lifted).map_err(|e| io("move", &root, e))?;
                let _ = fs::remove_dir_all(&staging);
                fs::rename(&lifted, &staging).map_err(|e| io("move", &lifted, e))?;
                Ok(staging)
            }
            Err(error) => {
                let _ = fs::remove_dir_all(&staging);
                Err(error)
            }
        }
    }

    /// Git asks the network by itself.
    fn may_ask(&self, source: &str) -> Result<(), Error> {
        let here = source.starts_with('/') || source.starts_with("file://");
        match here {
            true => Ok(()),
            false => Ok(self.downloader()?.allowed(source)?),
        }
    }

    fn download_registry(&self, name: &str, url: &str, staging: &Path) -> Result<(), Error> {
        let format =
            ArchiveFormat::from_url(url).ok_or_else(|| Error::TapSource(url.to_owned()))?;
        let archive = self
            .paths
            .downloads()
            .join(format!("tap-{name}.{}", format.as_str()));
        let _ = fs::remove_file(&archive);
        self.downloader()?.download(url, &archive, &mut |_, _| {})?;
        let result = extract(&archive, format, staging, &ExtractOptions::default());
        let _ = fs::remove_file(&archive);
        result?;
        Ok(())
    }
}

/// What was seen before of the signed registry `tap`, for `keys` that it is checked with.
pub(crate) fn seen(db: &Database, tap: &Tap, keys: &KeySet) -> Result<Seen, Error> {
    Ok(Seen {
        version: tap.signed_version,
        delegations: db.delegation_versions(&tap.name)?,
        rotations: db.tap_rotations(&tap.name, &keys.to_string())?,
    })
}

/// Checks the signature of the registry `name` in `directory`.
fn verify(name: &str, directory: &Path, key: &KeySet, seen: &Seen) -> Result<Verified, Error> {
    manifest::verify_with(directory, key, seen, ferro_db::now()).map_err(|problem| {
        Error::Untrusted {
            name: name.to_owned(),
            problem,
        }
    })
}

/// Creates a signing key in a new file, readable by its owner only. Returns its
/// public key, the one to give to those who add the registry.
pub fn generate_key(path: &Path) -> Result<PublicKey, Error> {
    use std::io::Write;
    let key = SecretKey::generate()?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            Error::KeyExists(path.display().to_string())
        } else {
            io("create", path, e)
        }
    })?;
    file.write_all(key.to_text().as_bytes())
        .map_err(|e| io("write", path, e))?;
    Ok(key.public())
}

fn read_key(path: &Path) -> Result<SecretKey, Error> {
    let text = fs::read_to_string(path).map_err(|e| io("read", path, e))?;
    Ok(SecretKey::parse(&text)?)
}

/// The public key of the signing key saved in `path`.
pub fn public_key(path: &Path) -> Result<PublicKey, Error> {
    Ok(read_key(path)?.public())
}

/// The keys a registry is trusted with, as recorded (`ed25519:…`, or
/// `2 of ed25519:…, ed25519:…`).
pub(crate) fn key_set(text: &str) -> Result<KeySet, Error> {
    KeySet::parse(text).map_err(|problem| match problem {
        ferro_registry::TrustError::Signature(error) => Error::Signature(error),
        other => Error::Keys(other),
    })
}

/// Adds the signature of the key saved in `key` to the registry in `directory`,
/// signed as it is (for a registry trusted with several keys).
pub fn cosign_registry(directory: &Path, key: &Path) -> Result<Verified, Error> {
    check_carried(directory, None)?;
    let key = read_key(key)?;
    manifest::cosign(directory, &key, ferro_db::now()).map_err(|problem| Error::Sign {
        directory: directory.display().to_string(),
        problem,
    })
}

/// Delegates the packages matching `packages` (names, or prefixes ending with `*`)
/// of the registry in `directory` to the keys `to` (`ed25519:…`, or
/// `2 of ed25519:…, ed25519:…`), under `name`; with `parent`, as a delegation of
/// that delegation. Signs the manifest above it with the key saved in `key`, for
/// `days`. `None` (or empty `packages`) removes the delegation.
pub fn delegate_registry(
    directory: &Path,
    key: &Path,
    name: &str,
    to: Option<&str>,
    packages: &[String],
    parent: Option<&str>,
    days: u32,
) -> Result<Verified, Error> {
    let key = read_key(key)?;
    let (to, packages) = match to {
        Some(to) => (key_set(to)?, packages),
        None => (KeySet::from(key.public()), &[][..]),
    };
    check_delegated(directory, name, packages, parent)?;
    manifest::delegate(
        directory,
        &key,
        name,
        &to,
        packages.to_vec(),
        parent,
        days,
        ferro_db::now(),
    )
    .map_err(|problem| Error::Sign {
        directory: directory.display().to_string(),
        problem,
    })
}

/// Adds the signature of the key saved in `key` to the manifest of the delegation
/// `name`, as it is (for a delegation with several keys).
pub fn cosign_delegation(directory: &Path, key: &Path, name: &str) -> Result<Verified, Error> {
    check_carried(directory, Some(name))?;
    let key = read_key(key)?;
    manifest::cosign_delegation(directory, &key, name, ferro_db::now()).map_err(|problem| {
        Error::Sign {
            directory: directory.display().to_string(),
            problem,
        }
    })
}

/// Announces that the registry in `directory` is signed with the keys `to` from now
/// on, signed with the key saved in `key` (one of the keys it replaces). Returns
/// the number of the rotation.
pub fn rotate_registry(directory: &Path, key: &Path, to: &str) -> Result<u64, Error> {
    let key = read_key(key)?;
    let to = key_set(to)?;
    manifest::rotate(directory, &key, &to, ferro_db::now()).map_err(|problem| Error::Sign {
        directory: directory.display().to_string(),
        problem,
    })
}

/// Adds the signature of the key saved in `key` to the last rotation announced by
/// the registry in `directory`.
pub fn cosign_rotation(directory: &Path, key: &Path) -> Result<u64, Error> {
    let key = read_key(key)?;
    manifest::cosign_rotation(directory, &key).map_err(|problem| Error::Sign {
        directory: directory.display().to_string(),
        problem,
    })
}

/// Signs the manifest of the delegation `name` of the registry in `directory`
/// with the delegated key saved in `key`, for `days`.
pub fn sign_delegation(
    directory: &Path,
    key: &Path,
    name: &str,
    days: u32,
) -> Result<Verified, Error> {
    check_carried(directory, Some(name))?;
    let key = read_key(key)?;
    manifest::sign_delegation(directory, &key, name, days, ferro_db::now()).map_err(|problem| {
        Error::Sign {
            directory: directory.display().to_string(),
            problem,
        }
    })
}

/// Signs the registry in `directory` with the key saved in `key`, for `days`.
pub fn sign_registry(directory: &Path, key: &Path, days: u32) -> Result<Verified, Error> {
    check_carried(directory, None)?;
    let key = read_key(key)?;
    manifest::sign(directory, &key, days, ferro_db::now()).map_err(|problem| Error::Sign {
        directory: directory.display().to_string(),
        problem,
    })
}

/// What kind of registry a source is, and the source as it is recorded.
pub(crate) fn classify(source: &str) -> Result<(TapKind, String), Error> {
    if source.contains("://") {
        check_url(source).map_err(|e| Error::TapSource(format!("{source}: {e}")))?;
        let kind = if ArchiveFormat::from_url(source).is_some() {
            TapKind::Archive
        } else {
            TapKind::Git
        };
        return Ok((kind, source.to_owned()));
    }
    let path = Path::new(source);
    match path.canonicalize() {
        Ok(path) if path.is_dir() => Ok((TapKind::Local, path.display().to_string())),
        _ => Err(Error::TapSource(source.to_owned())),
    }
}

/// `git clone --depth 1` into `destination` (a full clone when the server cannot give
/// a shallow one), without its history afterwards.
fn clone(url: &str, destination: &Path) -> Result<(), Error> {
    match run_clone(url, destination, true) {
        Err(Error::Git { message, .. }) if message.contains("shallow") => {
            let _ = fs::remove_dir_all(destination);
            run_clone(url, destination, false)?;
        }
        other => other?,
    }
    let _ = fs::remove_dir_all(destination.join(".git"));
    Ok(())
}

fn run_clone(url: &str, destination: &Path, shallow: bool) -> Result<(), Error> {
    let git = |message: String| Error::Git {
        origin: url.to_owned(),
        message,
    };
    // Of this machine, for those who try one.
    let protocols = match url.starts_with("http://") {
        true => "http:https:ssh",
        false => "https:ssh",
    };
    let mut command = Command::new("git");
    command.args(["clone", "--quiet"]);
    if shallow {
        command.args(["--depth", "1"]);
    }
    let output = command
        .args(["--", url])
        .arg(destination)
        // Never wait for a password: a registry is public, or it fails.
        .env("GIT_TERMINAL_PROMPT", "0")
        // Nor follow a redirection to what anyone on the way can change.
        .env("GIT_ALLOW_PROTOCOL", protocols)
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                git("Git is needed for Git registries, and it is not installed".to_owned())
            } else {
                git(e.to_string())
            }
        })?;
    if output.status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    Err(git(if message.is_empty() {
        format!("git exited with {}", output.status)
    } else {
        message
    }))
}

/// The directory of a fetched registry: the staging directory itself, or its only
/// subdirectory (archives often put everything in one).
fn registry_root(staging: &Path, source: &str) -> Result<PathBuf, Error> {
    if is_registry(staging) {
        return Ok(staging.to_path_buf());
    }
    let children: Vec<PathBuf> = fs::read_dir(staging)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    match children.as_slice() {
        [only] if only.is_dir() && is_registry(only) => Ok(only.clone()),
        _ => Err(Error::NotARegistry {
            origin: source.to_owned(),
        }),
    }
}

fn io(action: &'static str, path: &Path, source: std::io::Error) -> Error {
    Error::Io {
        action,
        path: path.display().to_string(),
        source,
    }
}
