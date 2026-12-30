//! Bundles: an environment written down, to be reproduced elsewhere.
//!
//! `ferro bundle export` writes the installed packages (exact versions, registry,
//! asked for or dependency, pinned or not), the registries they come from (with
//! their keys) and, for each package, the SHA-256 of its formula: a bundle installs
//! exactly what was exported, or refuses. Formula files are embedded, since they
//! belong to no registry.
//!
//! A bundle is a file anyone can write: the registry it names for a formula it holds is
//! only a claim. Without anything here that shows it, the formula is one of a file, and the
//! registry it was said to come from can still refuse it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use ferro_config::Attestations;
use ferro_model::{Formula, PackageState, Tap, format_date};
use ferro_registry::OFFICIAL_REGISTRY;
use ferro_registry::manifest::KeySet;
use ferro_security::hash_reader;
use serde::{Deserialize, Serialize};

use crate::audit::signed_with_trusted_keys;
use crate::plan::Roles;
use crate::policy::{Asked, Policy};
use crate::snapshot::BrewPart;
use crate::{Error, Ferro, Plan, Progress, plan};
use ferro_registry::RESERVED;

/// The version of the bundle format.
pub const BUNDLE_SCHEMA: u32 = 1;
/// Where a bundle is read and written by default.
pub const BUNDLE_FILE: &str = "Ferrofile.toml";

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    pub schema: u32,
    /// The day it was exported.
    pub created: String,
    #[serde(default, rename = "tap", skip_serializing_if = "Vec::is_empty")]
    pub taps: Vec<BundleTap>,
    #[serde(default, rename = "package", skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<BundlePackage>,
    /// Snapshots: the machine it was taken on (`linux x86_64`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// Snapshots: the FERRO that took it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ferro: Option<String>,
    /// Snapshots: the services that were running.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<String>,
    /// Snapshots: the packages of Homebrew. `None`: nothing is known of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homebrew: Option<BrewPart>,
}

/// A registry the packages of a bundle come from.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleTap {
    pub name: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// A package of a bundle.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundlePackage {
    pub name: String,
    pub version: String,
    pub registry: String,
    /// Asked for, as opposed to a dependency.
    #[serde(default = "yes")]
    pub explicit: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// The SHA-256 of its formula, as FERRO writes it: the exact formula, for every
    /// platform.
    pub formula_sha256: String,
    /// The formula itself, for a package installed from a formula file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    /// Snapshots: it was built from source on that machine.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub built: bool,
}

fn yes() -> bool {
    true
}

/// How an environment differs from a bundle.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct BundleDiff {
    /// In the bundle, not installed: `(name, version)`.
    pub missing: Vec<(String, String)>,
    /// Installed at another version: `(name, installed, in the bundle)`.
    pub different: Vec<(String, String, String)>,
    /// Installed, not in the bundle: `(name, version)`.
    pub extra: Vec<(String, String)>,
    /// Pinned in one and not in the other: `(name, pinned in the bundle)`.
    pub pins: Vec<(String, bool)>,
}

impl BundleDiff {
    pub fn is_empty(&self) -> bool {
        self.missing.is_empty()
            && self.different.is_empty()
            && self.extra.is_empty()
            && self.pins.is_empty()
    }
}

/// The formulas a bundle names, by package, each with where it comes from.
#[derive(Default)]
struct BundleFormulas {
    fixed: HashMap<String, Vec<(String, Formula)>>,
    /// The registries that nothing here shows some of them to come from.
    claimed: HashMap<String, String>,
}

/// The registries that were added for a bundle, and what was installed before.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct AddedTaps {
    pub names: Vec<String>,
    before: BTreeSet<(String, String, String)>,
}

/// What a sync did.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Synced {
    pub taps_added: Vec<String>,
    pub installed: Vec<String>,
    pub removed: Vec<String>,
    pub pinned: Vec<String>,
    pub unpinned: Vec<String>,
    /// What there is to know of what was installed: what is not from where it is said to be.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// The SHA-256 of a formula as FERRO writes it.
pub fn formula_digest(formula: &Formula) -> String {
    let text = ferro_formula::to_toml(formula);
    hash_reader(text.as_bytes()).map_or_else(|_| String::new(), |digest| digest.to_string())
}

impl Bundle {
    pub fn parse(text: &str, origin: &str) -> Result<Bundle, Error> {
        let mut bundle: Bundle = toml::from_str(text).map_err(|e| Error::Bundle {
            origin: origin.to_owned(),
            problem: e.message().to_owned(),
        })?;
        let invalid = |problem: String| Error::Bundle {
            origin: origin.to_owned(),
            problem,
        };
        if let Some(part) = BrewPart::among_comments(text) {
            let part = part.map_err(|problem| {
                invalid(format!(
                    "what it says of the packages of Homebrew: {problem}"
                ))
            })?;
            bundle.homebrew = Some(part);
        }
        if let Some(problem) = bundle.homebrew.as_ref().and_then(BrewPart::problem) {
            return Err(invalid(problem));
        }
        if bundle.schema != BUNDLE_SCHEMA {
            return Err(invalid(format!(
                "schema {} is not known (this FERRO reads schema {BUNDLE_SCHEMA})",
                bundle.schema
            )));
        }
        // One entry would say that it is only needed, and another that it was asked for.
        let mut names = HashSet::new();
        let twice = bundle.packages.iter().find(|p| !names.insert(&p.name));
        if let Some(package) = twice {
            let name = ferro_security::printable(&package.name, 64);
            return Err(invalid(format!("{name} is in it twice")));
        }
        Ok(bundle)
    }

    pub fn load(path: &Path) -> Result<Bundle, Error> {
        let text = std::fs::read_to_string(path).map_err(|source| Error::Io {
            action: "read",
            path: path.display().to_string(),
            source,
        })?;
        Bundle::parse(&text, &path.display().to_string())
    }

    pub fn to_toml(&self) -> String {
        let body = toml::to_string_pretty(self).unwrap_or_default();
        format!(
            "# A FERRO bundle: `ferro bundle import` installs exactly these packages, `ferro bundle diff` compares.\n{body}"
        )
    }
}

impl Ferro {
    /// The installed environment, as a bundle.
    pub fn bundle_export(&self) -> Result<Bundle, Error> {
        let pins: Vec<String> = self
            .db
            .pins()?
            .into_iter()
            .map(|(name, _, _)| name)
            .collect();
        let mut packages = Vec::new();
        let mut registries = Vec::new();
        for package in self.db.all_installed()? {
            let formula = package
                .formula
                .as_deref()
                .and_then(|text| ferro_formula::parse_kept(text, &package.name).ok())
                .ok_or_else(|| Error::Bundle {
                    origin: package.name.clone(),
                    problem: "installed by FERRO 0.3 or older, its formula was not kept: install it again first".to_owned(),
                })?;
            if !registries.contains(&package.registry) {
                registries.push(package.registry.clone());
            }
            packages.push(BundlePackage {
                pinned: pins.contains(&package.name),
                formula_sha256: formula_digest(&formula),
                formula: (package.registry == "file").then(|| ferro_formula::to_toml(&formula)),
                name: package.name,
                version: package.version,
                registry: package.registry,
                explicit: package.explicit,
                built: package.built,
            });
        }
        let mut taps = Vec::new();
        for name in registries {
            if let Some(tap) = self.db.tap(&name)? {
                taps.push(BundleTap {
                    name: tap.name,
                    source: tap.source,
                    key: tap.key,
                });
            }
        }
        Ok(Bundle {
            schema: BUNDLE_SCHEMA,
            created: format_date(ferro_db::now()),
            taps,
            packages,
            platform: None,
            ferro: None,
            services: Vec::new(),
            homebrew: None,
        })
    }

    /// How the installed environment differs from `bundle`.
    pub fn bundle_diff(&self, bundle: &Bundle) -> Result<BundleDiff, Error> {
        let mut diff = BundleDiff::default();
        let installed: BTreeMap<String, String> = self
            .db
            .all_installed()?
            .into_iter()
            .map(|p| (p.name, p.version))
            .collect();
        let pins: Vec<String> = self
            .db
            .pins()?
            .into_iter()
            .map(|(name, _, _)| name)
            .collect();
        for package in &bundle.packages {
            match installed.get(&package.name) {
                None => diff
                    .missing
                    .push((package.name.clone(), package.version.clone())),
                Some(version) if *version != package.version => diff.different.push((
                    package.name.clone(),
                    version.clone(),
                    package.version.clone(),
                )),
                Some(_) => {
                    if pins.contains(&package.name) != package.pinned {
                        diff.pins.push((package.name.clone(), package.pinned));
                    }
                }
            }
        }
        for (name, version) in &installed {
            if bundle.packages.iter().all(|p| p.name != *name) {
                diff.extra.push((name.clone(), version.clone()));
            }
        }
        Ok(diff)
    }

    /// The formula kept with an installed package and its registry, when it is what `wanted`
    /// asks for. One recorded as a formula file is, wherever the bundle says it is from.
    fn as_in_the_bundle(&self, wanted: &BundlePackage) -> Result<Option<(String, Formula)>, Error> {
        let Some(package) = self.db.installed(&wanted.name)? else {
            return Ok(None);
        };
        let from = package.registry == wanted.registry || package.registry == "file";
        let text = package
            .formula
            .filter(|_| from && package.version == wanted.version);
        let formula = text.and_then(|text| ferro_formula::parse_kept(&text, &wanted.name).ok());
        let same = formula.filter(|formula| formula_digest(formula) == wanted.formula_sha256);
        Ok(same.map(|formula| (package.registry, formula)))
    }

    /// Whether this very formula is one of `registry`: it has it here, or it was installed
    /// here from it.
    fn comes_from(&self, registry: &str, formula: &Formula) -> Result<bool, Error> {
        let (name, version) = (&formula.package.name, &formula.package.version);
        let digest = formula_digest(formula);
        let offered = self.registries.formulas().any(|(from, known)| {
            let known_as = (&known.package.name, &known.package.version);
            from == registry && known_as == (name, version) && formula_digest(known) == digest
        });
        if offered {
            return Ok(true);
        }
        let kept = self.db.kept(name, version)?.map(|kept| PackageState {
            version: kept.version,
            formula: kept.formula,
            registry: kept.registry,
            explicit: kept.explicit,
            signed_by: kept.signed_by,
            built: kept.built,
        });
        // What came from a registry that is signed was recorded with its keys. FERRO 0.49 and
        // before believed the bundles, but credited no key.
        let signed = self.verified(registry).is_some();
        // Another registry may have had this name before.
        let key = self.db.tap(registry)?.and_then(|tap| tap.key);
        let credited = |by: Option<&str>| match &key {
            Some(_) => by.is_some_and(|by| signed_with_trusted_keys(by, key.as_deref())),
            None => by.is_some() || !signed,
        };
        let mut here = self.db.states_of(name)?.into_iter().chain(kept);
        Ok(here.any(|state| {
            (state.registry == registry && state.version == *version)
                && credited(state.signed_by.as_deref())
                && state
                    .formula
                    .and_then(|text| ferro_formula::parse_kept(&text, name).ok())
                    .is_some_and(|known| formula_digest(&known) == digest)
        }))
    }

    /// Why a formula said to come from `claimed`, which nothing here shows, is not to be
    /// installed. That registry is asked first: it may have withdrawn this version. Then it
    /// is a formula file, whatever it was said to be.
    pub(crate) fn unproved_refusal(
        &self,
        claimed: &str,
        formula: &Formula,
        build: bool,
        needed: bool,
    ) -> Result<Option<String>, Error> {
        if let Some(reason) = self.policy_refusal(claimed, formula, build, needed)? {
            return Ok(Some(reason));
        }
        let reason = match self.policy_refusal("file", formula, build, needed)? {
            Some(reason) => reason,
            None if self.config.security.require_signatures => {
                "security.require_signatures is on, and no registry signs it".to_owned()
            }
            None => return Ok(None),
        };
        if claimed == "file" {
            return Ok(Some(reason));
        }
        Ok(Some(format!(
            "it is said to come from registry `{claimed}`, and nothing here shows it ({}). It counts as a formula file: {reason}",
            self.to_show(claimed)?
        )))
    }

    /// What can show here that a formula comes from `registry`.
    fn to_show(&self, registry: &str) -> Result<String, Error> {
        let updated = registry == OFFICIAL_REGISTRY || self.db.tap(registry)?.is_some();
        Ok(match updated {
            true => {
                format!("the one here does not have it, `ferro update {registry}` may bring it")
            }
            // Placed by hand.
            false if self.registries.has(registry) => "the one here does not have it".to_owned(),
            false => "it is not here, `ferro tap add` adds it".to_owned(),
        })
    }

    /// Refuses what could not be the name of a registry, as it is told. The directory of one
    /// placed by hand has the name somebody gave it, here or where the bundle was made.
    fn registry_named(&self, package: &BundlePackage) -> Result<(), Error> {
        let name = &package.registry;
        let usual = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        if self.registries.has(name) || (!name.is_empty() && name.chars().all(usual)) {
            return Ok(());
        }
        let named = ferro_security::printable(name, 64);
        Err(Error::BundleChanged {
            name: package.name.clone(),
            version: package.version.clone(),
            problem: format!("`{named}` is not the name of a registry"),
        })
    }

    /// The formulas a bundle names, each checked against its digest.
    fn bundle_formulas(&self, bundle: &Bundle) -> Result<BundleFormulas, Error> {
        let mut formulas = BundleFormulas::default();
        for package in &bundle.packages {
            // What is there already is not looked for: withdrawn since or not, it stays.
            if let Some(there) = self.as_in_the_bundle(package)? {
                formulas.fixed.insert(package.name.clone(), vec![there]);
                continue;
            }
            let changed = |problem: String| Error::BundleChanged {
                name: package.name.clone(),
                version: package.version.clone(),
                problem,
            };
            self.registry_named(package)?;
            let formula = match &package.formula {
                Some(text) => ferro_formula::parse(text, &package.name)?,
                None => self
                    .registries
                    .formulas()
                    .find(|(registry, formula)| {
                        *registry == package.registry
                            && formula.package.name == package.name
                            && formula.package.version == package.version
                    })
                    .map(|(_, formula)| formula.clone())
                    .ok_or_else(|| {
                        let (name, version) = (&package.name, &package.version);
                        if let Some(reason) =
                            self.withdrawal_refusal(&package.registry, name, version)
                        {
                            return Error::Policy {
                                name: name.clone(),
                                reason,
                            };
                        }
                        changed(format!(
                            "registry `{}` has no such version (`ferro update {}`?)",
                            package.registry, package.registry
                        ))
                    })?,
            };
            let found = &formula.package;
            if (&found.name, &found.version) != (&package.name, &package.version) {
                return Err(changed(format!(
                    "the formula it holds is that of {} {}",
                    found.name, found.version
                )));
            }
            if formula_digest(&formula) != package.formula_sha256 {
                return Err(changed(format!(
                    "its formula in `{}` is not the one exported (another SHA-256): the environment would not be the same",
                    package.registry
                )));
            }
            let mut registry = package.registry.clone();
            if package.formula.is_some() && !self.comes_from(&registry, &formula)? {
                formulas.claimed.insert(package.name.clone(), registry);
                registry = "file".to_owned();
            }
            formulas
                .fixed
                .insert(package.name.clone(), vec![(registry, formula)]);
        }
        Ok(formulas)
    }

    /// Adds the registries of a bundle that are missing (one of the same name must be
    /// the same registry); returns those added, for [`bundle_drop_taps`](Self::bundle_drop_taps)
    /// when what follows fails.
    pub fn bundle_add_taps(&mut self, bundle: &Bundle) -> Result<AddedTaps, Error> {
        let mut added = AddedTaps::default();
        self.taking_back(&mut added, |ferro, added| ferro.bundle_taps(bundle, added))?;
        Ok(added)
    }

    /// Removes the registries that were added for a bundle, but for those that something was
    /// installed from since; returns those removed.
    pub fn bundle_drop_taps(&mut self, added: &AddedTaps) -> Vec<String> {
        let Ok(now) = self.all_from() else {
            return Vec::new();
        };
        let new: BTreeSet<_> = now.difference(&added.before).collect();
        let mut removed = Vec::new();
        for name in &added.names {
            if new.iter().any(|(registry, ..)| registry == name) {
                continue;
            }
            match self.tap_remove(name, true) {
                Ok(_) => removed.push(name.clone()),
                Err(error) => {
                    tracing::warn!("registry {name} was added, and is still there: {error}");
                }
            }
        }
        removed
    }

    /// Does what needs the registries of a bundle, which do not stay for one that is stopped.
    fn taking_back<T>(
        &mut self,
        added: &mut AddedTaps,
        rest: impl FnOnce(&mut Ferro, &mut AddedTaps) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let done = rest(self, added);
        if done.is_err() {
            self.bundle_drop_taps(added);
        }
        done
    }

    /// All that is installed: registry, name and version.
    fn all_from(&self) -> Result<BTreeSet<(String, String, String)>, Error> {
        let mut all = self.db.all_installed()?;
        all.extend(self.db.all_kept()?);
        let all = all.into_iter();
        Ok(all.map(|p| (p.registry, p.name, p.version)).collect())
    }

    fn bundle_taps(&mut self, bundle: &Bundle, added: &mut AddedTaps) -> Result<(), Error> {
        if self.taps_to_add(bundle)?.is_empty() {
            return Ok(());
        }
        // What can be refused before any is added is, by the policy there is now.
        self.lock()?;
        added.before = self.all_from()?;
        for wanted in self.taps_to_add(bundle)? {
            self.tap_add(&wanted.name, &wanted.source, wanted.key.as_deref())?;
            added.names.push(wanted.name.clone());
        }
        // The rest is known with their formulas: they do not stay for a bundle that is refused.
        match added.names.is_empty() {
            true => Ok(()),
            false => self.bundle_allowed(bundle),
        }
    }

    /// Refuses the bundle whose packages the policies refuse, or that have not the attestation
    /// they require. What else is wrong with it is told when it is planned.
    fn bundle_allowed(&self, bundle: &Bundle) -> Result<(), Error> {
        let plan = match self.plan_bundle(bundle) {
            Ok(plan) => plan,
            Err(refused @ Error::Policy { .. }) => return Err(refused),
            Err(_) => return Ok(()),
        };
        if self.attestations().0 == Attestations::Required {
            let downloader = self.downloader()?;
            for step in &plan.steps {
                self.attest(&step.formula, step.build, &downloader)?;
            }
        }
        Ok(())
    }

    /// Whether a package of `bundle` may be there for another one of it, as far as their
    /// formulas are here or in it.
    fn may_need<'a>(&self, bundle: &'a Bundle) -> impl Fn(&str) -> bool + use<'a> {
        let formula = |package: &BundlePackage| match &package.formula {
            Some(text) => ferro_formula::parse(text, &package.name).ok(),
            None => {
                let mut all = self.registries.formulas();
                let found = all.find(|(registry, formula)| {
                    let found = &formula.package;
                    *registry == package.registry
                        && (&found.name, &found.version) == (&package.name, &package.version)
                });
                found.map(|(_, formula)| formula.clone())
            }
        };
        let packages = bundle.packages.iter();
        let all: Vec<(&str, Option<Formula>)> =
            packages.map(|p| (p.name.as_str(), formula(p))).collect();
        move |name| {
            let mut others = all.iter().filter(|(other, _)| *other != name);
            others.any(|(_, formula)| formula.as_ref().is_none_or(|f| plan::needs(f, name)))
        }
    }

    /// The registries of `bundle` that are not here; an error when the policy refuses one of
    /// them, or a package for its name or its version. Where rules say which registries are
    /// trusted, a file does not add one: it would choose its name and its key.
    fn taps_to_add<'a>(&self, bundle: &'a Bundle) -> Result<Vec<&'a BundleTap>, Error> {
        let mut missing = Vec::new();
        for wanted in &bundle.taps {
            if !self.lacks_tap(wanted)? {
                continue;
            }
            if RESERVED.contains(&wanted.name.as_str()) {
                return Err(Error::TapReserved(wanted.name.clone()));
            }
            if let Some(reason) = self.registry_refusal(&wanted.name, wanted.key.is_some()) {
                let name = wanted.name.clone();
                return Err(Error::TapRefused { name, reason });
            }
            missing.push(wanted);
        }
        if missing.is_empty() {
            return Ok(missing);
        }
        let rule = |policy: &Policy| {
            let trusted = |tap: &&&BundleTap| policy.packages.trusts(&tap.name);
            let first = missing.first();
            let (tap, rule) = if policy.security.require_signed_registry {
                (first, "asks for signed registries")
            } else if !policy.registries.allow.is_empty() {
                (first, "says which registries are allowed")
            } else {
                let rule = "allows packages by the name of their registry";
                (missing.iter().find(trusted), rule)
            };
            Some((*tap?, format!("{} {rule}", policy.named())))
        };
        let refused = self.policies().into_iter().find_map(rule).or_else(|| {
            let rule = "`security.require_signatures` is on".to_owned();
            let on = self.config.security.require_signatures;
            missing.first().filter(|_| on).map(|tap| (*tap, rule))
        });
        if let Some((BundleTap { name, source, .. }, rule)) = refused {
            return Err(Error::Bundle {
                origin: "registries".to_owned(),
                problem: format!(
                    "{name:?} is not here, and {rule}: a file cannot add one. If you trust it, \
                     add it first with `ferro tap add`, from {source:?}, with the key its owner \
                     gave you"
                ),
            });
        }
        let may_need = self.may_need(bundle);
        for package in &bundle.packages {
            let (name, version) = (&package.name, &package.version);
            let there = self.db.installed(name)?;
            if there.is_none_or(|there| there.version != *version)
                && let Some(reason) = self.policy_name_refusal(Asked {
                    registry: &package.registry,
                    name,
                    version,
                    needed: !package.explicit && may_need(name),
                    application: false,
                    others: &[],
                    last_intel: false,
                    attested: false,
                })
            {
                let name = name.clone();
                return Err(Error::Policy { name, reason });
            }
        }
        Ok(missing)
    }

    /// Whether the rotations that the registry `tap` announces lead from the keys of `wanted`
    /// to those it has here: it is the same one, since they were replaced.
    fn has_followed(&self, tap: &Tap, wanted: &BundleTap) -> bool {
        let keys = wanted.key.as_deref().map(KeySet::parse);
        let (Some(Ok(keys)), Some(now)) = (keys, &tap.key) else {
            return false;
        };
        let here = self.paths.registries().join(&tap.name);
        ferro_registry::manifest::follow_rotations(&here, &keys, &Default::default())
            .is_ok_and(|(led_to, ..)| led_to.to_string() == *now)
    }

    /// Whether the registry `wanted` is to be added; an error when another has its name.
    fn lacks_tap(&self, wanted: &BundleTap) -> Result<bool, Error> {
        match self.db.tap(&wanted.name)? {
            Some(tap)
                if tap.source == wanted.source
                    && (wanted.key.is_none()
                        || tap.key == wanted.key
                        || self.has_followed(&tap, wanted)) =>
            {
                Ok(false)
            }
            Some(tap) => Err(Error::Bundle {
                origin: wanted.name.clone(),
                problem: format!(
                    "a registry of this name exists with another source or key ({}): remove or rename it first",
                    tap.source
                ),
            }),
            None => Ok(wanted.name != OFFICIAL_REGISTRY),
        }
    }

    /// The registries of `bundle` that are not here, and would be added.
    pub fn bundle_taps_missing(&self, bundle: &Bundle) -> Result<Vec<String>, Error> {
        let missing = self.taps_to_add(bundle)?.into_iter();
        Ok(missing.map(|wanted| wanted.name.clone()).collect())
    }

    /// What importing `bundle` installs: its packages at their exact versions. The
    /// registries it needs must be there (`bundle_import` adds them).
    pub fn plan_bundle(&self, bundle: &Bundle) -> Result<Plan, Error> {
        let BundleFormulas { fixed, claimed } = self.bundle_formulas(bundle)?;
        // Every package is asked for, dependencies included (one nothing needs any
        // more is part of the environment too); each keeps its role below.
        let requested: Vec<String> = bundle.packages.iter().map(|p| p.name.clone()).collect();
        // It says which are dependencies, and is believed only of what something in it needs: a
        // policy can let those in where it refuses that they are asked for.
        let needs = |name: &str| fixed.values().flatten().any(|(_, f)| plan::needs(f, name));
        let needed = bundle.packages.iter().filter(|p| !p.explicit);
        let needed = needed.filter(|p| needs(&p.name)).map(|p| p.name.clone());
        let needed = needed.collect();
        let built = bundle.packages.iter().filter(|p| p.built);
        let built = built.map(|p| p.name.clone()).collect();
        let roles = Roles { needed, built };
        let mut plan = self.plan_fixed(fixed, claimed.clone(), &requested, roles)?;
        // Dependencies of the bundle are dependencies here too.
        for step in &mut plan.steps {
            if let Some(package) = bundle
                .packages
                .iter()
                .find(|p| p.name == step.formula.package.name)
            {
                step.explicit = package.explicit;
            }
        }
        // Those that are not from where they are said to be, together.
        let mut unproved: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for step in &plan.steps {
            let name = &step.formula.package.name;
            if let Some(claimed) = claimed.get(name).filter(|claimed| *claimed != "file") {
                unproved.entry(claimed).or_default().push(name);
            }
        }
        for (registry, names) in unproved {
            plan.notes.push(format!(
                "nothing here shows that {} from registry `{registry}`, as the bundle says ({}): installed as from a formula file",
                match &names[..] {
                    [name] => format!("{name} comes"),
                    names => format!("{} come", names.join(", ")),
                },
                self.to_show(registry)?
            ));
        }
        Ok(plan)
    }

    /// Makes the environment what `bundle` says: adds its registries, installs its
    /// packages at their versions, pins and unpins as it does; with `prune`, removes
    /// what it does not have. Builds from source must have been accepted by the
    /// caller (see [`plan_bundle`](Self::plan_bundle)).
    pub fn bundle_sync(
        &mut self,
        bundle: &Bundle,
        prune: bool,
        progress: &mut dyn Progress,
    ) -> Result<Synced, Error> {
        self.lock()?;
        let mut added = AddedTaps::default();
        self.taking_back(&mut added, |ferro, added| {
            ferro.bundle_taps(bundle, added)?;
            let synced = ferro.bundle_only(bundle, prune, progress)?;
            Ok(Synced {
                taps_added: added.names.clone(),
                ..synced
            })
        })
    }

    /// The same, once its registries are there.
    fn bundle_only(
        &mut self,
        bundle: &Bundle,
        prune: bool,
        progress: &mut dyn Progress,
    ) -> Result<Synced, Error> {
        let mut synced = Synced::default();
        // A pin would hold a package at another version: released first.
        let mut released = Vec::new();
        for package in &bundle.packages {
            if let Some(pinned) = self.db.pinned(&package.name)?
                && pinned != package.version
            {
                self.db.unpin(&package.name)?;
                synced.unpinned.push(package.name.clone());
                released.push((package.name.as_str(), pinned));
            }
        }
        let done = self.plan_bundle(bundle);
        let done = done.and_then(|plan| Ok((self.install(&plan, progress)?, plan.notes)));
        let (installed, notes) = done.inspect_err(|_| self.pin_again(&released))?;
        synced.notes = notes;
        synced.installed = installed
            .iter()
            .map(|p| format!("{} {}", p.name, p.version))
            .collect();
        for package in &bundle.packages {
            let pinned = self.db.pinned(&package.name)?.is_some();
            if package.pinned && !pinned {
                self.db.pin(&package.name, &package.version)?;
                synced.pinned.push(package.name.clone());
            } else if !package.pinned && pinned {
                self.db.unpin(&package.name)?;
                synced.unpinned.push(package.name.clone());
            }
        }
        if prune {
            // Those that nothing else needs first, until nothing more can go.
            let mut extra: Vec<String> = self
                .bundle_diff(bundle)?
                .extra
                .into_iter()
                .map(|(name, _)| name)
                .collect();
            while !extra.is_empty() {
                let before = extra.len();
                let mut left = Vec::new();
                for name in extra {
                    if self.db.dependents(&name)?.is_empty() {
                        // With it go the versions kept beside it.
                        self.lock()?;
                        self.once_only(&name)?;
                        for kept in self.db.kept_versions(&name)? {
                            self.remove_kept(&name, &kept.version)?;
                            synced.removed.push(format!("{name}@{}", kept.version));
                        }
                        self.uninstall(&name, false)?;
                        synced.removed.push(name);
                    } else {
                        left.push(name);
                    }
                }
                if left.len() == before {
                    // What is left is needed by packages of the bundle.
                    break;
                }
                extra = left;
            }
        }
        Ok(synced)
    }

    /// Puts back the pins that were released for nothing: those of packages that are still at
    /// their version.
    fn pin_again(&self, released: &[(&str, String)]) {
        for (name, version) in released {
            let pinned = self.db.installed(name).and_then(|there| match there {
                Some(package) if package.version == *version => self.db.pin(name, version),
                _ => Ok(()),
            });
            if let Err(error) = pinned {
                tracing::warn!("{name} is no longer pinned at {version}: {error}");
            }
        }
    }
}
