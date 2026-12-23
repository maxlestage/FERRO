//! What refreshing a registry changed: the registries as they were read before, compared
//! with what is read after. Nothing is recorded for it.

use std::collections::{BTreeMap, BTreeSet};

use ferro_model::{Formula, Version, parse_version};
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
/// the keys are looked at. `trusted`: the keys it was trusted with.
pub(crate) fn between(
    before: &RegistrySet,
    after: &RegistrySet,
    registry: &str,
    trusted: Option<&str>,
    installed: &[WithdrawnPackage],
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
    let mut told: BTreeSet<NamedVersion> = BTreeSet::new();
    for withdrawal in &were {
        let (name, version) = (withdrawal.name.as_str(), withdrawal.version.as_str());
        let still = are.iter().any(|w| match withdrawal.is_whole() {
            true => w.name == *name,
            false => w.covers(name, version),
        });
        if still {
            continue;
        }
        let mut offered = new.get(name).into_iter().flat_map(Versions::values);
        let again = offered.find(|formula| withdrawal.covers_formula(formula));
        let other_content = again.is_some_and(|formula| {
            let now = artifacts(formula);
            withdrawal.artifacts.iter().any(|then| !now.contains(then))
        });
        if let Some(formula) = again {
            told.insert(named(name, &formula.package.version));
        }
        changes.restored.push(Restored {
            name: name.to_owned(),
            version: version.to_owned(),
            offered: again.is_some(),
            other_content,
        });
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
