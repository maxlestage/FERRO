//! What packages and applications of Homebrew need, and what needs them, installed or not:
//! what `brew deps` and `brew uses` are asked.

use std::collections::{BTreeSet, HashMap, HashSet};

use ferro_brew::index::{Hit, Index};
use ferro_brew::look::{NeedsItself, Pattern, Where};
use ferro_brew::plan;
use ferro_brew::{BrewError, CaskLookup, Lookup};

use crate::brew::today;
use crate::{Error, Ferro, Kind};

/// What a package or an application needs, by name.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct BrewNeeds {
    pub name: String,
    /// What it asks for itself.
    pub direct: Vec<String>,
    /// All of it, in the order it is installed.
    pub all: Vec<String>,
}

/// Among which ones those that need a package are looked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Among {
    Installed,
    /// Those of the catalog, installed or not.
    Catalog,
    /// Those of the catalog that are not installed.
    NotInstalled,
}

pub(crate) type Node = (Kind, String);

impl Ferro {
    /// What a package needs, as Homebrew publishes it now.
    pub fn brew_needs_of(&self, name: &str) -> Result<BrewNeeds, Error> {
        let info = self.brew_info(name)?;
        Ok(BrewNeeds {
            name: info.formula.name,
            direct: info.formula.dependencies,
            all: info.closure,
        })
    }

    /// The same of an application: the packages, and the other applications.
    pub fn cask_needs_of(&self, name: &str) -> Result<BrewNeeds, Error> {
        let cask = self.cask_info(name)?.cask;
        let index = self.brew_index()?;
        let mut needs = BrewNeeds {
            direct: [
                cask.depends_on.formulas.clone(),
                cask.depends_on.casks.clone(),
            ]
            .concat(),
            name: cask.token.clone(),
            all: Vec::new(),
        };
        let mut seen = HashSet::from([cask.token]);
        gather(&index, &cask.depends_on, &mut seen, &mut needs.all)?;
        Ok(needs)
    }

    /// The packages and the applications that need this one. `all`: through others too.
    pub fn brew_dependents(
        &self,
        of: (Kind, &str),
        all: bool,
        among: Among,
    ) -> Result<Vec<Node>, Error> {
        let index = match among {
            Among::Installed => self.brew_known().ok().flatten(),
            _ => Some(self.brew_index()?),
        };
        let name = match (of, &index) {
            ((Kind::Package, name), _) => match (self.brew_installed(name)?, among) {
                (Some(here), _) => here.keg.name,
                (None, Among::Installed) => name.to_owned(),
                // One that does not exist is an error, not one that nothing needs.
                (None, _) => self.brew_info(name)?.formula.name,
            },
            ((Kind::Cask, name), _) => match self.cask_installed(name)? {
                Some(here) => here.token,
                None => self.cask_info(name)?.cask.token,
            },
        };
        // One there is not, unless something installed still names it.
        let unknown = match (of.0, among, &index) {
            (Kind::Package, Among::Installed, Some(index)) => {
                self.brew_installed(&name)?.is_none()
                    && !index.is_void()?
                    && matches!(index.resolve(&name)?, Lookup::Unknown)
            }
            _ => false,
        };
        let edges = match (among, index) {
            (Among::Installed, index) => self.needs_here(index.as_ref())?,
            (_, Some(index)) => [
                nodes(Kind::Package, index.needs_of_packages()?),
                nodes(Kind::Cask, index.needs_of_casks()?),
            ]
            .concat(),
            (_, None) => Vec::new(),
        };
        let mut found = needing(&edges, (of.0, name.clone()), all);
        if unknown && found.is_empty() {
            let needed_by = None;
            return Err(BrewError::Missing { name, needed_by }.into());
        }
        if among == Among::NotInstalled {
            let packages = self.brew_list()?.into_iter().map(|p| p.keg.name);
            let casks = self.cask_list()?.into_iter().map(|c| c.token);
            let packages = packages.map(|name| (Kind::Package, name));
            let casks = casks.map(|token| (Kind::Cask, token));
            let here: HashSet<Node> = packages.chain(casks).collect();
            found.retain(|node| !here.contains(node));
        }
        Ok(found.into_iter().collect())
    }

    /// What everything that is installed needs itself.
    pub(crate) fn needs_here(
        &self,
        index: Option<&Index>,
    ) -> Result<Vec<(Node, Vec<Node>)>, Error> {
        let prefix = self.brew_place()?.prefix;
        let mut edges = Vec::new();
        for package in prefix.all() {
            let name = package.keg.name.clone();
            let known = index.filter(|_| !plan::is_another(&package));
            let known = known.map(|index| index.get(&name)).transpose()?.flatten();
            let known = known.filter(|formula| formula.version == package.keg.version);
            let needs = match known {
                Some(formula) => formula.dependencies,
                // Without the catalog of its day, what its receipt says; the oldest ones do
                // not tell what comes through another apart.
                None => named(
                    package.receipt.needed().unwrap_or_default(),
                    package.receipt.tells_direct(),
                ),
            };
            let needs = needs.into_iter().map(|name| prefix.current_name(name));
            let needs = needs.map(|name| (Kind::Package, name)).collect();
            edges.push(((Kind::Package, name), needs));
        }
        for cask in self.cask_list()? {
            let [packages, casks] = cask.needed.unwrap_or_default();
            let packages = match packages.is_empty() {
                true => cask.dependencies,
                false => named(packages, cask.tells_direct),
            };
            let packages = packages.into_iter().map(|name| prefix.current_name(name));
            let packages = packages.map(|name| (Kind::Package, name));
            let casks = named(casks, cask.tells_direct).into_iter();
            let casks = casks.map(|token| (Kind::Cask, token));
            edges.push(((Kind::Cask, cask.token), packages.chain(casks).collect()));
        }
        Ok(edges)
    }

    /// The packages, or the applications, whose name or description matches.
    pub fn brew_look(&self, pattern: &Pattern, at: Where, kind: Kind) -> Result<Vec<Hit>, Error> {
        let index = self.brew_index()?;
        Ok(match kind {
            Kind::Package => index.look(pattern, at, &today())?,
            Kind::Cask => index.look_at_casks(pattern, at, &today())?,
        })
    }
}

/// The names a receipt has, by the names they have here: those its own formula names, when it
/// tells which they are.
fn named(needed: Vec<(String, bool)>, tells: bool) -> Vec<String> {
    let direct = needed.into_iter().filter(|(_, direct)| *direct || !tells);
    direct
        .filter_map(|(name, _)| name.rsplit('/').next().map(str::to_owned))
        .collect()
}

fn nodes(kind: Kind, all: Vec<NeedsItself>) -> Vec<(Node, Vec<Node>)> {
    let all = all.into_iter().map(|needs| {
        let packages = needs.packages.into_iter().map(|name| (Kind::Package, name));
        let casks = needs.casks.into_iter().map(|token| (Kind::Cask, token));
        ((kind, needs.name), packages.chain(casks).collect())
    });
    all.collect()
}

/// Those that lead to `node`, itself left out.
fn needing(edges: &[(Node, Vec<Node>)], node: Node, all: bool) -> BTreeSet<Node> {
    let mut by: HashMap<&Node, Vec<&Node>> = HashMap::new();
    for (from, needs) in edges {
        for needed in needs {
            by.entry(needed).or_default().push(from);
        }
    }
    let mut found = BTreeSet::new();
    let mut left = vec![&node];
    while let Some(next) = left.pop() {
        for from in by.get(next).into_iter().flatten() {
            if **from != node && found.insert((*from).clone()) && all {
                left.push(from);
            }
        }
    }
    found
}

fn gather(
    index: &Index,
    needs: &ferro_brew::cask::DependsOn,
    seen: &mut HashSet<String>,
    all: &mut Vec<String>,
) -> Result<(), Error> {
    for formula in index.closure(&needs.formulas)? {
        if !all.contains(&formula.name) {
            all.push(formula.name);
        }
    }
    for token in &needs.casks {
        if !seen.insert(token.clone()) {
            continue;
        }
        if let CaskLookup::Cask(cask) | CaskLookup::Renamed { cask, .. } =
            index.resolve_cask(token)?
        {
            gather(index, &cask.depends_on, seen, all)?;
            all.push(cask.token);
        }
    }
    Ok(())
}
