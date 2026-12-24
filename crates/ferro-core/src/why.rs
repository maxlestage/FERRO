//! `ferro why <package>`: why a package is installed, what needs it, where it comes
//! from, and what its removal would touch.

use std::collections::{BTreeMap, BTreeSet};

use ferro_model::InstalledPackage;
use serde::Serialize;

use crate::graph::{self, Ways, reach};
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
    /// The installed packages that need it directly; `tool@1.0.0`: a version kept beside
    /// the one in use.
    pub needed_by: Vec<String>,
    /// Each chain from a package the user asked for down to this one (`git → curl →
    /// openssl`), or from one that nothing needs any more; empty when nothing needs this
    /// one.
    pub chains: Vec<Vec<String>>,
    /// The packages the user asked for that, in the end, need it.
    pub roots: Vec<String>,
    /// Nothing needs it any more: `ferro autoremove` removes it.
    pub unneeded: bool,
    /// Nothing needs it any more, but `ferro autoremove` leaves it, for this reason.
    pub stays: Option<String>,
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
        let kept = self.db.all_kept()?;
        let graph = graph::own_with(&packages, &kept);
        let explicit = |id: &str| graph.package(id).is_some_and(|p| p.explicit);
        let dependents = graph.ways(true);
        let owned = |names: Vec<&str>| -> Vec<String> {
            let names = names.into_iter().filter(|other| *other != name);
            names.map(str::to_owned).collect()
        };

        // Chains from the packages asked for down to this one.
        let mut chains = Vec::new();
        let mut path = vec![name.to_owned()];
        walk_up(name, &dependents, &explicit, &mut path, &mut chains);
        for chain in &mut chains {
            chain.reverse();
        }
        chains.sort();
        let roots: BTreeSet<String> = chains
            .iter()
            .filter_map(|chain| chain.first().cloned())
            .filter(|first| explicit(first))
            .collect();

        let plan = self.plan_autoremove()?;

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
            needed_by: owned(dependents.get(name).cloned().unwrap_or_default()),
            chains: chains.into_iter().filter(|chain| chain.len() > 1).collect(),
            roots: roots.into_iter().filter(|root| root != name).collect(),
            unneeded: plan.removed.iter().any(|p| p.name == name),
            stays: (plan.left.into_iter())
                .find(|p| p.name == name)
                .map(|p| p.reason),
            dependencies: package.dependencies.clone(),
            // Directly or not.
            impacted: owned(reach(name, &dependents).into_iter().collect()),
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
        let kept = self.db.all_kept()?;
        Ok(graph::own_with(&packages, &kept).tree(name, reverse_tree, true))
    }
}

/// The chains leading up from `name` to packages asked for (or needed by nothing).
fn walk_up(
    name: &str,
    dependents: &Ways<'_>,
    explicit: &dyn Fn(&str) -> bool,
    path: &mut Vec<String>,
    chains: &mut Vec<Vec<String>>,
) {
    let parents = dependents.get(name).cloned().unwrap_or_default();
    if (explicit(name) && path.len() > 1) || parents.is_empty() {
        chains.push(path.clone());
    }
    for parent in parents {
        if path.iter().any(|on| on == parent) {
            continue;
        }
        path.push(parent.to_owned());
        walk_up(parent, dependents, explicit, path, chains);
        path.pop();
    }
}
