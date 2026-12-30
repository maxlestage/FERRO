//! What refreshing a registry changed: the registries as they were read before, compared
//! with what is read after. Nothing is recorded for it.

use std::collections::{BTreeMap, BTreeSet};

use ferro_model::{Formula, InstalledPackage, Version, parse_version};
use ferro_registry::{RegistrySet, Verified, Withdrawal, withdrawn::artifacts};
use serde::Serialize;

use crate::WithdrawnPackage;

/// A version of a package.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
pub struct NamedVersion {
    pub name: String,
    pub version: String,
}

/// The newest version of a package is another one.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Updated {
    pub name: String,
    pub from: String,
    pub to: String,
}

/// A withdrawal that was not there before.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct NewWithdrawal {
    #[serde(flatten)]
    pub withdrawal: Withdrawal,
    /// The versions of it that are installed here, with what to do.
    pub installed: Vec<WithdrawnPackage>,
}

/// A withdrawal its registry took back.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Restored {
    pub name: String,
    /// `*`: the whole package.
    pub version: String,
    /// It is offered again.
    pub offered: bool,
    /// Under the same number, and not what was withdrawn.
    pub other_content: bool,
    /// The versions this is about.
    pub other_versions: Vec<String>,
    /// The versions offered again of which nobody said what they gave: they may be others.
    pub not_compared: Vec<String>,
}

/// The keys of the registry, or of a delegation, before and after.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct KeyChange {
    /// The delegation; `None`: the registry itself.
    pub delegation: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    /// What the delegation signs for, now.
    pub packages: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Changes {
    /// New packages, and new versions that are not the newest of theirs.
    pub added: Vec<NamedVersion>,
    pub updated: Vec<Updated>,
    /// Versions that are gone without a word, and that no newer one replaces.
    pub removed: Vec<NamedVersion>,
    pub withdrawn: Vec<NewWithdrawal>,
    pub restored: Vec<Restored>,
    /// Versions that were there, and whose files are now others.
    pub altered: Vec<NamedVersion>,
    pub keys: Vec<KeyChange>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        *self == Changes::default()
    }
}

type Versions<'a> = BTreeMap<Version, &'a Formula>;

fn packages<'a>(set: &'a RegistrySet, registry: &str) -> BTreeMap<&'a str, Versions<'a>> {
    let mut packages: BTreeMap<&str, Versions<'_>> = BTreeMap::new();
    for (_, formula) in set.formulas().filter(|(from, _)| *from == registry) {
        if let Ok(version) = parse_version(&formula.package.version) {
            let versions = packages.entry(&formula.package.name).or_default();
            versions.insert(version, formula);
        }
    }
    packages
}

/// Whether what `old` gave for a machine, or its sources, is something else in `new`. A
/// machine added or left out is not.
fn is_altered(old: &Formula, new: &Formula) -> bool {
    let source = |formula: &Formula| formula.source.as_ref()?.sha256.clone();
    let other = |a: &str, b: &str| !a.eq_ignore_ascii_case(b);
    let binaries = old.binaries.iter().any(|before| {
        let mut same = new.binaries.iter();
        let same = same.find(|b| b.os == before.os && b.arch == before.arch);
        same.is_some_and(|after| other(&before.sha256, &after.sha256))
    });
    binaries || matches!((source(old), source(new)), (Some(a), Some(b)) if other(&a, &b))
}

fn verified<'a>(set: &'a RegistrySet, registry: &str) -> Option<&'a Verified> {
    let mut all = set.verified().iter();
    all.find(|(name, _)| name == registry).map(|(_, v)| v)
}

/// What changed in `registry`. `installed`: what is installed and withdrawn now. When the
/// registry could not be used before, all of it would be new: only what is installed and
/// the keys are looked at. `trusted`: the keys it was trusted with. `here`: all that is
/// installed, which says what a version gave when its withdrawal does not.
pub(crate) fn between(
    before: &RegistrySet,
    after: &RegistrySet,
    registry: &str,
    trusted: Option<&str>,
    installed: &[WithdrawnPackage],
    here: &[InstalledPackage],
) -> Changes {
    let mut changes = Changes::default();
    let known = before
        .registries()
        .iter()
        .any(|(name, _)| *name == registry);
    let named = |name: &str, version: &str| NamedVersion {
        name: name.to_owned(),
        version: version.to_owned(),
    };

    // Withdrawn, or taken back.
    let of = |set: &'_ RegistrySet| -> Vec<Withdrawal> {
        let all = set.withdrawals().filter(|(from, _)| *from == registry);
        all.map(|(_, withdrawal)| withdrawal.clone()).collect()
    };
    let (were, are) = (of(before), of(after));
    let same = |a: &Withdrawal, b: &Withdrawal| {
        (&a.name, &a.version, a.severity, &a.reason) == (&b.name, &b.version, b.severity, &b.reason)
    };
    for withdrawal in &are {
        if were.iter().any(|old| same(old, withdrawal)) {
            continue;
        }
        let here = installed
            .iter()
            .filter(|package| package.registry == registry && package.withdrawal == *withdrawal);
        let new = NewWithdrawal {
            withdrawal: withdrawal.clone(),
            installed: here.cloned().collect(),
        };
        if known || !new.installed.is_empty() {
            changes.withdrawn.push(new);
        }
    }
    // What is installed first: it is what matters here.
    changes.withdrawn.sort_by_key(|w| w.installed.is_empty());

    let (old, new) = (packages(before, registry), packages(after, registry));
    // What a version gave when it was withdrawn: each withdrawal of it may say, and so does
    // one that is installed.
    let gave = |name: &str, version: &str| -> Vec<String> {
        let known = were.iter().filter(|w| w.covers(name, version));
        let mut all: Vec<String> = known
            .flat_map(|w| w.gave(version).unwrap_or_default().to_vec())
            .collect();
        for package in here {
            let same = || parse_version(&package.version).ok() == parse_version(version).ok();
            if (package.registry.as_str(), package.name.as_str()) == (registry, name) && same() {
                let formula = package.formula.as_deref();
                let formula = formula.and_then(|t| ferro_formula::parse_kept(t, name).ok());
                match formula {
                    Some(formula) => all.extend(artifacts(&formula)),
                    None => all.push(package.sha256.clone()),
                }
            }
        }
        all
    };
    let mut told: BTreeSet<NamedVersion> = BTreeSet::new();
    // What is about one version first: the whole package is told with the others.
    let (whole, versions): (Vec<_>, Vec<_>) = were.iter().partition(|w| w.is_whole());
    for withdrawal in versions.into_iter().chain(whole) {
        let (name, version) = (withdrawal.name.as_str(), withdrawal.version.as_str());
        let still = are.iter().any(|w| match withdrawal.is_whole() {
            true => w.name == *name && w.is_whole(),
            false => w.covers(name, version),
        });
        if still {
            continue;
        }
        let mut back = Restored {
            name: name.to_owned(),
            version: version.to_owned(),
            offered: false,
            other_content: false,
            other_versions: Vec::new(),
            not_compared: Vec::new(),
        };
        for formula in new.get(name).into_iter().flat_map(Versions::values) {
            let version = &formula.package.version;
            if !withdrawal.covers_formula(formula) {
                continue;
            }
            back.offered = true;
            let (mut then, now) = (gave(name, version), artifacts(formula));
            then.iter_mut()
                .for_each(|sha256| sha256.make_ascii_lowercase());
            // The withdrawal says what the package had: this version is a new one.
            if then.is_empty() && withdrawal.is_whole() && !withdrawal.published.is_empty() {
                continue;
            }
            if !told.insert(named(name, version)) {
                continue;
            }
            if then.is_empty() {
                back.not_compared.push(version.clone());
            } else if then.iter().any(|sha256| !now.contains(sha256))
                && now.iter().any(|sha256| !then.contains(sha256))
            {
                // One that is only left out, or added, replaces none.
                back.other_versions.push(version.clone());
            }
        }
        back.other_content = !back.other_versions.is_empty();
        changes.restored.push(back);
    }

    let none = Versions::new();
    for name in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
        if !known {
            break;
        }
        let versions = |of: &'_ BTreeMap<&str, Versions<'_>>| -> Vec<Version> {
            of.get(name).unwrap_or(&none).keys().cloned().collect()
        };
        let (were, are) = (versions(&old), versions(&new));
        let formulas = new.get(name).unwrap_or(&none);
        for (version, formula) in formulas {
            let text = &formula.package.version;
            if let Some(before) = old.get(name).and_then(|versions| versions.get(version)) {
                if is_altered(before, formula) {
                    changes.altered.push(named(name, text));
                }
                continue;
            }
            match were.last() {
                Some(last) if Some(version) == are.last() && last < version => {
                    changes.updated.push(Updated {
                        name: (*name).to_owned(),
                        from: last.to_string(),
                        to: text.clone(),
                    });
                }
                _ if told.contains(&named(name, text)) => {}
                _ => changes.added.push(named(name, text)),
            }
        }
        // A version that a newer one replaced is not said: that one is.
        for (version, formula) in old.get(name).unwrap_or(&none) {
            let gone = are.last().is_none_or(|last| last < version);
            let text = &formula.package.version;
            if gone && after.withdrawn(registry, name, text).is_none() {
                changes.removed.push(named(name, text));
            }
        }
    }

    // Who signs.
    if let Some(now) = verified(after, registry) {
        if let Some(from) = trusted.filter(|from| **from != now.trusted) {
            changes.keys.push(KeyChange {
                delegation: None,
                from: Some(from.to_owned()),
                to: Some(now.trusted.clone()),
                packages: Vec::new(),
            });
        }
        let then = verified(before, registry).map(|v| v.delegations.as_slice());
        let then = then.unwrap_or(match known {
            true => &[],
            false => &now.delegations,
        });
        for delegation in &now.delegations {
            let old = then.iter().find(|d| d.name == delegation.name);
            let unchanged = old
                .is_some_and(|d| (&d.key, &d.packages) == (&delegation.key, &delegation.packages));
            if !unchanged {
                changes.keys.push(KeyChange {
                    delegation: Some(delegation.name.clone()),
                    from: old.map(|d| d.key.clone()),
                    to: Some(delegation.key.clone()),
                    packages: delegation.packages.clone(),
                });
            }
        }
        for delegation in then {
            if now.delegations.iter().all(|d| d.name != delegation.name) {
                changes.keys.push(KeyChange {
                    delegation: Some(delegation.name.clone()),
                    from: Some(delegation.key.clone()),
                    to: None,
                    packages: Vec::new(),
                });
            }
        }
    }
    changes
}
