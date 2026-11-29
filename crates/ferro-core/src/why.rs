//! `ferro why <package>`: why a package is installed, what needs it, where it comes
//! from, and what its removal would touch.

use std::collections::{BTreeMap, BTreeSet};

use ferro_model::InstalledPackage;
use serde::Serialize;

use crate::{Error, Ferro, Provenance};

/// Everything FERRO knows about why a package is here.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Why {
    pub name: String,
    pub version: String,
    /// Asked for by the user, rather than pulled in as a dependency.
    pub explicit: bool,
    pub pinned: Option<String>,
    pub provenance: Provenance,
    /// The installed packages that need it directly.
    pub needed_by: Vec<String>,
    /// Each chain from a package the user asked for down to this one (`git → curl →
    /// openssl`); empty when it was asked for and nothing else needs it.
    pub chains: Vec<Vec<String>>,
    /// The packages the user asked for that, in the end, need it.
    pub roots: Vec<String>,
    /// What it needs, directly.
    pub dependencies: Vec<String>,
    /// Every installed package that needs it, directly or not: those its removal
    /// would break.
    pub impacted: Vec<String>,
    /// The commands it put on the PATH.
    pub commands: Vec<String>,
    /// When it was installed, and by which operation of the history.
    pub installed_at: i64,
    pub transaction: Option<i64>,
}

/// A tree of dependencies: a package and its children.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Tree {
    pub name: String,
    pub version: Option<String>,
    pub children: Vec<Tree>,
    /// Already shown higher in the tree (a shared dependency, or a circle).
    pub repeated: bool,
}

impl Ferro {
    /// Why `name` is installed.
    pub fn why(&self, name: &str) -> Result<Why, Error> {
        let packages = self.db.all_installed()?;
        let by_name: BTreeMap<&str, &InstalledPackage> =
            packages.iter().map(|p| (p.name.as_str(), p)).collect();
        let package = by_name.get(name).copied().ok_or_else(|| {
            Error::Install(ferro_installer::InstallError::NotInstalled {
                name: name.to_owned(),
            })
        })?;
        let dependents = reverse(&packages);
        let needed_by = dependents.get(name).cloned().unwrap_or_default();

        // Chains from the packages asked for down to this one.
        let mut chains = Vec::new();
        let mut path = vec![name.to_owned()];
        walk_up(name, &dependents, &by_name, &mut path, &mut chains);
        for chain in &mut chains {
            chain.reverse();
        }
        chains.sort();
        let roots: BTreeSet<String> = chains
            .iter()
            .filter_map(|chain| chain.first().cloned())
            .collect();

        // Everything that needs it, directly or not.
        let mut impacted = BTreeSet::new();
        let mut queue: Vec<String> = needed_by.clone();
        while let Some(next) = queue.pop() {
            if impacted.insert(next.clone()) {
                queue.extend(dependents.get(next.as_str()).cloned().unwrap_or_default());
            }
        }
        impacted.remove(name);

        let transaction = self
            .db
            .history(10_000)
            .unwrap_or_default()
            .into_iter()
            .find(|record| {
                record.package == name
                    && record.version == package.version
                    && record.action == "install"
                    && record.status == ferro_model::TransactionStatus::Committed
            })
            .map(|record| record.id);

        Ok(Why {
            name: package.name.clone(),
            version: package.version.clone(),
            explicit: package.explicit,
            pinned: self.db.pinned(name).ok().flatten(),
            provenance: Provenance::of(package),
            needed_by,
            chains: chains.into_iter().filter(|chain| chain.len() > 1).collect(),
            roots: roots.into_iter().filter(|root| root != name).collect(),
            dependencies: package.dependencies.clone(),
            impacted: impacted.into_iter().collect(),
            commands: package.bins.clone(),
            installed_at: package.installed_at,
            transaction,
        })
    }

    /// The tree of what `name` needs (`reverse`: of what needs it).
    pub fn why_tree(&self, name: &str, reverse_tree: bool) -> Result<Tree, Error> {
        let packages = self.db.all_installed()?;
        if !packages.iter().any(|p| p.name == name) {
            return Err(Error::Install(
                ferro_installer::InstallError::NotInstalled {
                    name: name.to_owned(),
                },
            ));
        }
        let versions: BTreeMap<&str, &str> = packages
            .iter()
            .map(|p| (p.name.as_str(), p.version.as_str()))
            .collect();
        let edges: BTreeMap<String, Vec<String>> = if reverse_tree {
            reverse(&packages)
        } else {
            packages
                .iter()
                .map(|p| (p.name.clone(), p.dependencies.clone()))
                .collect()
        };
        let mut seen = BTreeSet::new();
        Ok(tree(name, &edges, &versions, &mut seen))
    }
}

/// Who needs whom: for each package, the installed packages that depend on it.
fn reverse(packages: &[InstalledPackage]) -> BTreeMap<String, Vec<String>> {
    let mut dependents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for package in packages {
        for dependency in &package.dependencies {
            dependents
                .entry(dependency.clone())
                .or_default()
                .push(package.name.clone());
        }
    }
    for list in dependents.values_mut() {
        list.sort();
        list.dedup();
    }
    dependents
}

/// The chains leading up from `name` to packages asked for (or needed by nothing).
fn walk_up(
    name: &str,
    dependents: &BTreeMap<String, Vec<String>>,
    by_name: &BTreeMap<&str, &InstalledPackage>,
    path: &mut Vec<String>,
    chains: &mut Vec<Vec<String>>,
) {
    let parents = dependents.get(name).cloned().unwrap_or_default();
    let explicit = by_name.get(name).is_some_and(|p| p.explicit);
    if (explicit && path.len() > 1) || parents.is_empty() {
        chains.push(path.clone());
    }
    for parent in parents {
        if path.contains(&parent) {
            continue;
        }
        path.push(parent.clone());
        walk_up(&parent, dependents, by_name, path, chains);
        path.pop();
    }
}

fn tree(
    name: &str,
    edges: &BTreeMap<String, Vec<String>>,
    versions: &BTreeMap<&str, &str>,
    seen: &mut BTreeSet<String>,
) -> Tree {
    let version = versions.get(name).map(|v| (*v).to_owned());
    if !seen.insert(name.to_owned()) {
        return Tree {
            name: name.to_owned(),
            version,
            children: Vec::new(),
            repeated: true,
        };
    }
    let children = edges
        .get(name)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|child| tree(child, edges, versions, seen))
        .collect();
    Tree {
        name: name.to_owned(),
        version,
        children,
        repeated: false,
    }
}
