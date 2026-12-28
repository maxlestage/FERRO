//! Where formulas are found: the official registry, embedded in the binary and published
//! between two versions of it ([`catalog`]), and the local registries of the user (`~/.ferro/registries/<name>/formulas/<package>/`).
//!
//! When several registries have a package of the same name, FERRO does not choose
//! silently: the user names the registry (`community/git`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::io::Read as _;
use std::path::Path;

use ferro_model::{Formula, PackageName, PackageSpec, Version, parse_version, written_version};
use ferro_security::printable;

pub mod carried;
pub mod catalog;
pub mod manifest;
pub mod projects;
pub mod rules;
pub mod withdrawn;

pub use catalog::{Catalog, CatalogError, Unreadable};
pub use manifest::{
    DELEGATIONS, Delegation, KeySet, MANIFEST, SIGNATURE, TrustError, Verified, VerifiedDelegation,
};
pub use projects::{Project, Projects};
pub use withdrawn::{Severity, Withdrawal, Withdrew};

include!(concat!(env!("OUT_DIR"), "/official.rs"));

/// The name of the registry embedded in the binary.
pub const OFFICIAL_REGISTRY: &str = "official";

/// Names that cannot be given to a registry: they say where a package comes from.
pub const RESERVED: [&str; 3] = [OFFICIAL_REGISTRY, "file", "homebrew"];

#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("no package named `{name}` is known{}", suggest(suggestions))]
    NotFound {
        name: String,
        suggestions: Vec<String>,
    },
    #[error("`{name}` has no version matching `{wanted}`: available: {}{}", available.join(", "), line.as_ref().map(|line| format!(". `{line}` is the package of that line")).unwrap_or_default())]
    NoSuchVersion {
        name: String,
        wanted: String,
        available: Vec<String>,
        /// The package of the line that was asked for.
        line: Option<String>,
    },
    /// What was asked for was withdrawn by its registry. `told` says when and why, `others`
    /// the registries that have a package of this name: it is taken only when it is named.
    #[error("{name} cannot be installed: {told}{}", named_only(name, others))]
    Withdrawn {
        name: String,
        told: String,
        others: Vec<String>,
    },
    #[error("there is no registry named `{0}`")]
    UnknownRegistry(String),
    #[error(
        "`{name}` exists in several registries ({}): choose one, e.g. `{}/{name}`",
        registries.join(", "),
        registries[0]
    )]
    Ambiguous {
        name: String,
        registries: Vec<String>,
    },
}

fn suggest(suggestions: &[String]) -> String {
    if suggestions.is_empty() {
        String::new()
    } else {
        format!(": did you mean {}?", suggestions.join(", "))
    }
}

fn named_only(name: &str, others: &[String]) -> String {
    match others.first() {
        None => String::new(),
        Some(other) => format!(
            ". The one of {} is another package, to be asked for by its whole name: `{other}/{name}`",
            others
                .iter()
                .map(|o| format!("`{o}`"))
                .collect::<Vec<_>>()
                .join(" or ")
        ),
    }
}

/// A formula and the registry it comes from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Found {
    pub registry: String,
    pub formula: Formula,
}

/// The keys that signed a formula. As text, what is recorded with an installed package.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Signer<'a> {
    /// The keys that signed the registry (comma-separated).
    pub registry: &'a str,
    /// The delegation of its package, whose keys signed the formula.
    pub delegation: Option<&'a VerifiedDelegation>,
}

impl fmt::Display for Signer<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.delegation {
            Some(delegation) => write!(
                f,
                "{} (delegation `{}` of {})",
                delegation.key, delegation.name, self.registry
            ),
            None => f.write_str(self.registry),
        }
    }
}

#[derive(Clone, Debug)]
struct Registry {
    name: String,
    formulas: Vec<Formula>,
}

/// Which registries must be signed, and with which keys.
#[derive(Clone, Debug, Default)]
pub struct Trust {
    /// The keys of each signed registry, and the highest manifest version seen.
    pub keys: HashMap<String, (KeySet, u64)>,
    /// The highest version seen of each delegated manifest, by registry.
    pub delegations: HashMap<String, BTreeMap<String, u64>>,
    /// The official catalog downloaded, once verified, in place of the one embedded.
    pub catalog: Option<Catalog>,
    /// Leave out the registries that are not signed.
    pub require_signatures: bool,
    /// Now, in seconds since the Unix epoch: for expiry dates.
    pub now: i64,
    /// What signed registries were last seen to have withdrawn: it stays so while one does
    /// not verify, and for what came from it once it is removed. Of the official one, when
    /// the catalog downloaded cannot be used.
    pub remembered: BTreeMap<String, Vec<Withdrawal>>,
}

/// Every registry FERRO knows.
#[derive(Clone, Default, Debug)]
pub struct RegistrySet {
    registries: Vec<Registry>,
    warnings: Vec<String>,
    verified: Vec<(String, Verified)>,
    /// What the official catalog in use says of itself, unless it is the one embedded.
    published: Option<catalog::Header>,
    unreadable: Vec<Unreadable>,
    /// What each registry withdrew: none of it is among its formulas.
    withdrawn: Vec<(String, Withdrawal)>,
    /// What registries that are not there any more had withdrawn: it is about what came
    /// from them, and has nothing to do with the others.
    removed: Vec<(String, Withdrawal)>,
    /// What each says of the projects of its packages: the text of the file, read when it is
    /// asked for, or why there is none to read.
    projects: Vec<(String, Result<String, String>)>,
}

impl RegistrySet {
    /// The official registry alone.
    pub fn official() -> Self {
        let mut warnings = Vec::new();
        let mut formulas: Vec<Formula> = OFFICIAL
            .iter()
            .filter_map(|(file, text)| {
                ferro_formula::parse(text, &format!("official/{file}"))
                    .map_err(|e| warnings.push(e.to_string()))
                    .ok()
            })
            .collect();
        let mut withdrawals: Vec<Withdrawal> = OFFICIAL_WITHDRAWN
            .iter()
            .filter_map(|(file, text)| {
                Withdrawal::read(text)
                    .map_err(|e| warnings.push(format!("official/{file}: {e}")))
                    .ok()
            })
            .collect();
        withdrawn::apply(&mut formulas, &mut withdrawals);
        let warnings = clean(warnings);
        RegistrySet {
            registries: vec![Registry {
                name: OFFICIAL_REGISTRY.to_owned(),
                formulas,
            }],
            warnings,
            withdrawn: of_registry(OFFICIAL_REGISTRY, withdrawals),
            projects: official_projects(None, OFFICIAL_PROJECTS),
            ..RegistrySet::default()
        }
    }

    /// The official registry alone, as a catalog says it is.
    fn published(catalog: &Catalog) -> Self {
        let (formulas, withdrawals, unreadable) = catalog.contents();
        RegistrySet {
            registries: vec![Registry {
                name: OFFICIAL_REGISTRY.to_owned(),
                formulas,
            }],
            published: Some(catalog.header.clone()),
            unreadable,
            withdrawn: of_registry(OFFICIAL_REGISTRY, withdrawals),
            projects: official_projects(Some(catalog), OFFICIAL_PROJECTS),
            ..RegistrySet::default()
        }
    }

    /// The official registry and the local ones found under `directory`. A formula
    /// that cannot be used is left out and reported in [`warnings`](Self::warnings).
    pub fn load(directory: &Path) -> Self {
        RegistrySet::load_trusted(directory, &Trust::default())
    }

    /// The official registry of this set and those `with` names, and beside them the one in
    /// `directory`, as those who would add it under `name` would have them. It takes the place
    /// of the one of its name.
    pub fn beside_official(&self, name: &str, directory: Option<&Path>, with: &[String]) -> Self {
        let official = |registry: &str| {
            name != registry
                && (registry == OFFICIAL_REGISTRY || with.iter().any(|with| with == registry))
        };
        let read = directory.map(|directory| (directory, manifest::delegates(directory)));
        let read = read.map_or_else(Contents::default, |(directory, delegates)| {
            read_registry(directory, delegates)
        });
        let registries = self.registries.iter().filter(|r| official(&r.name));
        let withdrawn = self.withdrawn.iter().filter(|(of, _)| official(of));
        let own = Registry {
            name: name.to_owned(),
            formulas: read.formulas,
        };
        RegistrySet {
            registries: registries.cloned().chain([own]).collect(),
            withdrawn: (withdrawn.cloned())
                .chain(of_registry(name, read.withdrawals))
                .collect(),
            warnings: clean(read.warnings),
            ..RegistrySet::default()
        }
    }

    /// Like [`load`](Self::load), checking the signed registries: one that does not
    /// verify is left out entirely, and the reason given in the warnings.
    pub fn load_trusted(directory: &Path, trust: &Trust) -> Self {
        let mut set = match &trust.catalog {
            Some(catalog) => RegistrySet::published(catalog),
            None => RegistrySet::official(),
        };
        if let Some(remembered) = trust.remembered.get(OFFICIAL_REGISTRY) {
            let mut remembered = remembered.clone();
            for registry in &mut set.registries {
                withdrawn::apply(&mut registry.formulas, &mut remembered);
            }
            set.withdrawn
                .extend(of_registry(OFFICIAL_REGISTRY, remembered));
        }
        let mut names: Vec<_> = std::fs::read_dir(directory)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        names.sort();
        // One placed there by hand under such a name would pass for what the name says, the
        // signed registry included.
        names.retain(|name| {
            let reserved = RESERVED.contains(&name.as_str());
            if reserved {
                set.warnings.push(format!(
                    "`{}` is not used: `{name}` cannot be the name of a registry added here. Give this directory another name to use its formulas",
                    directory.join(name).display()
                ));
            }
            !reserved
        });
        for (name, withdrawals) in &trust.remembered {
            if name == OFFICIAL_REGISTRY || names.contains(name) {
                continue;
            }
            let withdrawals = of_registry(name, withdrawals.clone());
            match trust.keys.contains_key(name) {
                // Its files are missing.
                true => set.withdrawn.extend(withdrawals),
                false => set.removed.extend(withdrawals.into_iter().map(|(name, w)| {
                    let instead = None;
                    (name, Withdrawal { instead, ..w })
                })),
            }
        }
        for name in names {
            let path = directory.join(&name);
            let mut delegates = false;
            match trust.keys.get(&name) {
                Some((key, seen)) => {
                    let none = Default::default();
                    let others = trust.delegations.get(&name).unwrap_or(&none);
                    let verify = |now| manifest::verify_with(&path, key, *seen, others, now);
                    match verify(trust.now) {
                        Ok(verified) => {
                            delegates = verified.delegates();
                            set.verified.push((name.clone(), verified));
                        }
                        Err(error) => {
                            set.warnings.push(format!(
                                "registry `{name}` is not used: {error} (`ferro tap verify {name}`)"
                            ));
                            // Too old to install from, but signed: what it withdrew stays so.
                            if let Ok(verified) = verify(i64::MIN) {
                                let old = read_registry(&path, verified.delegates());
                                set.withdrawn.extend(of_registry(&name, old.withdrawals));
                            } else if let Some(remembered) = trust.remembered.get(&name) {
                                // Changed, or put back as it was before.
                                set.withdrawn.extend(of_registry(&name, remembered.clone()));
                            }
                            continue;
                        }
                    }
                }
                None if trust.require_signatures => {
                    set.warnings.push(format!(
                        "registry `{name}` is not used: it is not signed, and security.require_signatures is on"
                    ));
                    continue;
                }
                None => {}
            }
            let read = read_registry(&path, delegates);
            set.warnings.extend(read.warnings);
            set.withdrawn.extend(of_registry(&name, read.withdrawals));
            let projects = projects::text_of(&path);
            set.projects
                .extend(projects.map(|text| (name.clone(), text)));
            set.registries.push(Registry {
                name,
                formulas: read.formulas,
            });
        }
        set.warnings = clean(set.warnings);
        set
    }

    /// Whether a registry of this name is used, added or placed there by hand.
    pub fn has(&self, name: &str) -> bool {
        self.registries.iter().any(|registry| registry.name == name)
    }

    /// The signed registries that verified, with what their signature says.
    pub fn verified(&self) -> &[(String, Verified)] {
        &self.verified
    }

    /// The keys that signed `formula`, as it is in `registry`: those of the registry, or
    /// those its package is delegated to. `None` when the registry is not signed, does not
    /// verify, or does not have this very formula.
    pub fn signer_of(&self, registry: &str, formula: &Formula) -> Option<Signer<'_>> {
        let (_, verified) = self.verified.iter().find(|(name, _)| name == registry)?;
        self.formulas()
            .any(|(name, known)| name == registry && known == formula)
            .then(|| Signer {
                registry: &verified.key,
                delegation: verified.delegation_of(&formula.package.name),
            })
    }

    /// What each registry withdrew.
    pub fn withdrawals(&self) -> impl Iterator<Item = (&str, &Withdrawal)> {
        self.withdrawn.iter().map(|(r, w)| (r.as_str(), w))
    }

    /// The same, with what those that were removed had withdrawn: for what came from them.
    pub fn all_withdrawals(&self) -> impl Iterator<Item = (&str, &Withdrawal)> {
        let removed = self.removed.iter().map(|(r, w)| (r.as_str(), w));
        self.withdrawals().chain(removed)
    }

    /// Whether `registry` withdrew this version of `name`, and why: the worst that it says
    /// of it, then what is about this very version.
    pub fn withdrawn(&self, registry: &str, name: &str, version: &str) -> Option<&Withdrawal> {
        self.all_withdrawals()
            .filter(|(of, withdrawal)| *of == registry && withdrawal.covers(name, version))
            .map(|(_, withdrawal)| withdrawal)
            .max_by_key(|withdrawal| (withdrawal.severity, !withdrawal.is_whole()))
    }

    /// What the registries withdrew of what `spec` asks for, by registry: of each, what is
    /// about the newest version speaks for the others. One that still has something to
    /// answer with is left out: it is as if it never had the versions that have gone.
    pub fn withdrawn_for(&self, spec: &PackageSpec) -> Vec<(&str, &Withdrawal)> {
        let name = spec.name.as_str();
        let version = |withdrawal: &Withdrawal| parse_version(&withdrawal.version).ok();
        let mut found: Vec<(&str, &Withdrawal)> = Vec::new();
        let named = spec.registry.is_some();
        let removed = self.all_withdrawals().skip(self.withdrawn.len());
        let removed = removed.filter(|_| named);
        for (registry, withdrawal) in self.withdrawals().chain(removed) {
            let wanted = |v| spec.version.is_none_or(|wanted| wanted.matches(&v));
            if spec.registry.as_deref().is_some_and(|r| r != registry)
                || withdrawal.name != name
                || !(withdrawal.is_whole() || version(withdrawal).is_some_and(wanted))
            {
                continue;
            }
            let rank = |w: &Withdrawal| (w.is_whole(), version(w));
            match found.iter_mut().find(|(of, _)| *of == registry) {
                Some((_, known)) if rank(known) < rank(withdrawal) => *known = withdrawal,
                Some(_) => {}
                None => found.push((registry, withdrawal)),
            }
        }
        let offers = self.offering(spec);
        found.retain(|(registry, _)| !offers.iter().any(|offer| offer == registry));
        found
    }

    /// The registries that have something to answer `spec` with, in their order.
    pub fn offering(&self, spec: &PackageSpec) -> Vec<String> {
        let mut registries: Vec<String> = Vec::new();
        for (registry, formula) in self.formulas() {
            let wanted = |version| spec.version.is_none_or(|wanted| wanted.matches(&version));
            if formula.package.name == spec.name.as_str()
                && spec.registry.as_deref().is_none_or(|r| r == registry)
                && parse_version(&formula.package.version).is_ok_and(wanted)
                && !registries.iter().any(|known| known == registry)
            {
                registries.push(registry.to_owned());
            }
        }
        registries
    }

    /// FERRO's package of the line `spec` asks for, beside the one that goes from line to
    /// line: `python3.14` for `python@3.14`. It is the one that stays there, whatever the
    /// other one is at.
    pub fn line_of(&self, spec: &PackageSpec) -> Option<PackageSpec> {
        let version = spec
            .version
            .filter(|v| v.patch.is_none() && !v.has_rest())?;
        let line = format!("{}{}.{}", spec.name, version.major, version.minor?);
        let line = PackageSpec {
            registry: Some(OFFICIAL_REGISTRY.to_owned()),
            name: PackageName::new(&line).ok()?,
            version: None,
        };
        let there = !self.offering(&line).is_empty() || !self.withdrawn_for(&line).is_empty();
        // Another registry can be meant, or have versions of its own under this name.
        let own = |registry: &String| registry == OFFICIAL_REGISTRY;
        (there && spec.registry.as_ref().is_none_or(own) && self.offering(spec).iter().all(own))
            .then_some(line)
    }

    /// The package that has the line `spec` asks for in its name, when there is one.
    pub fn line_named(&self, spec: &PackageSpec) -> Option<String> {
        let version = spec.version?;
        let of_two = version
            .minor
            .map(|minor| format!("{}.{minor}", version.major));
        let lines = of_two.into_iter().chain([version.major.to_string()]);
        let mut names = lines.map(|line| format!("{}{line}", spec.name));
        names.find(|name| self.formulas().any(|(_, f)| f.package.name == *name))
    }

    /// The withdrawal that keeps the package of `from` from being taken for what `spec`
    /// asks for without naming a registry. `origins`: the registries what is asked for was
    /// expected from: that of the packages that need it, or of the one that is installed.
    ///
    /// The registry that withdrew it had it, or says so: what another one calls the same is
    /// not put in its place in silence. Between two registries that were added, this gives
    /// nobody more than publishing a package does: the user names the one that is meant.
    /// But a registry has no say about FERRO's own, nor about the packages that another
    /// one needs of itself: withdrawing `git` keeps nobody from the official `git`, but
    /// for what this registry alone needs.
    pub fn held_back(
        &self,
        spec: &PackageSpec,
        from: &str,
        origins: &BTreeSet<String>,
    ) -> Option<(&str, &Withdrawal)> {
        let alone = |by: &str| origins.len() == 1 && origins.contains(by);
        let own = from == OFFICIAL_REGISTRY || origins.contains(from);
        self.withdrawn_for(spec)
            .into_iter()
            .find(|(by, _)| *by != from && (alone(by) || !own))
    }

    fn withdrawn_error(&self, spec: &PackageSpec, by: (&str, &Withdrawal)) -> RegistryError {
        let mut others = match spec.registry {
            Some(_) => Vec::new(),
            None => self.offering(spec),
        };
        others.retain(|registry| registry != by.0);
        RegistryError::Withdrawn {
            name: spec.name.as_str().to_owned(),
            told: by.1.told(by.0),
            others,
        }
    }

    /// What `registry` says of the projects of its packages, or why it cannot be read;
    /// `None`: it says nothing, or is not used.
    pub fn projects(&self, registry: &str) -> Option<Result<Projects, String>> {
        let (_, text) = self.projects.iter().find(|(name, _)| name == registry)?;
        Some(text.clone().and_then(|text| Projects::read(&text)))
    }

    /// Formulas that were left out, and why.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Adds what else is wrong with the registries.
    pub fn warn(&mut self, warnings: impl IntoIterator<Item = String>) {
        self.warnings.extend(clean(warnings));
    }

    /// What the official catalog in use says of itself; `None`: it is the one embedded.
    pub fn official_catalog(&self) -> Option<&catalog::Header> {
        self.published.as_ref()
    }

    /// The formulas of the official catalog that need a newer FERRO.
    pub fn unreadable(&self) -> &[Unreadable] {
        &self.unreadable
    }

    /// Each registry with its number of formulas.
    pub fn registries(&self) -> Vec<(&str, usize)> {
        self.registries
            .iter()
            .map(|r| (r.name.as_str(), r.formulas.len()))
            .collect()
    }

    /// Every formula, with its registry.
    pub fn formulas(&self) -> impl Iterator<Item = (&str, &Formula)> {
        self.registries
            .iter()
            .flat_map(|r| r.formulas.iter().map(move |f| (r.name.as_str(), f)))
    }

    /// The formula a user asks for: the newest version that matches.
    pub fn find(&self, spec: &PackageSpec) -> Result<Found, RegistryError> {
        self.find_from(spec, &BTreeSet::new())
    }

    /// The same, for what is expected from the registries `origins` (see
    /// [`held_back`](Self::held_back)).
    pub fn find_from(
        &self,
        spec: &PackageSpec,
        origins: &BTreeSet<String>,
    ) -> Result<Found, RegistryError> {
        if let Some(wanted) = &spec.registry
            && !self.registries.iter().any(|r| &r.name == wanted)
        {
            return Err(RegistryError::UnknownRegistry(wanted.clone()));
        }
        let name = spec.name.as_str();
        let named: Vec<(&str, &Formula, Version)> = self
            .formulas()
            .filter(|(registry, formula)| {
                formula.package.name == name
                    && spec
                        .registry
                        .as_deref()
                        .is_none_or(|wanted| wanted == *registry)
            })
            .filter_map(|(registry, formula)| {
                Some((
                    registry,
                    formula,
                    parse_version(&formula.package.version).ok()?,
                ))
            })
            .collect();
        let matches = |(_, _, version): &&(&str, &Formula, Version)| {
            spec.version.is_none_or(|wanted| wanted.matches(version))
        };
        if !named.iter().any(|known| matches(&known))
            && let mut withdrawn = self.withdrawn_for(spec)
            && let Some(position) = withdrawn
                .iter()
                .position(|(by, _)| origins.contains(*by))
                .or((!withdrawn.is_empty()).then_some(0))
        {
            return Err(self.withdrawn_error(spec, withdrawn.swap_remove(position)));
        }
        if named.is_empty() {
            return Err(RegistryError::NotFound {
                name: name.to_owned(),
                suggestions: self.suggestions(name),
            });
        }
        let matching: Vec<_> = named.iter().filter(matches).collect();
        if matching.is_empty() {
            let mut available: Vec<String> =
                named.iter().map(|(_, _, v)| written_version(v)).collect();
            available.dedup();
            return Err(RegistryError::NoSuchVersion {
                name: name.to_owned(),
                wanted: spec.version.map(|v| v.to_string()).unwrap_or_default(),
                available,
                line: self.line_named(spec),
            });
        }
        let mut registries: Vec<String> =
            matching.iter().map(|(r, _, _)| (*r).to_owned()).collect();
        registries.dedup();
        if registries.len() > 1 {
            return Err(RegistryError::Ambiguous {
                name: name.to_owned(),
                registries,
            });
        }
        if spec.registry.is_none()
            && let Some(by) = self.held_back(spec, &registries[0], origins)
        {
            return Err(self.withdrawn_error(spec, by));
        }
        let (registry, formula, _) = matching
            .into_iter()
            .max_by(|a, b| a.2.cmp(&b.2))
            .expect("at least one match");
        Ok(Found {
            registry: (*registry).to_owned(),
            formula: (*formula).clone(),
        })
    }

    /// The packages matching `query` (in their name, description or categories), and
    /// in `category` when one is given; the newest version of each, most relevant
    /// first. An empty query lists everything (of the category).
    pub fn search(&self, query: &str, category: Option<&str>) -> Vec<Found> {
        let query = query.trim().to_lowercase();
        let category = category.map(|c| c.trim().to_lowercase());
        // The newest formula of each package of each registry.
        let mut newest: Vec<(&str, &Formula, Version)> = Vec::new();
        for (registry, formula) in self.formulas() {
            let Ok(version) = parse_version(&formula.package.version) else {
                continue;
            };
            let same = newest
                .iter_mut()
                .find(|(r, f, _)| *r == registry && f.package.name == formula.package.name);
            match same {
                Some(entry) if entry.2 < version => *entry = (registry, formula, version),
                Some(_) => {}
                None => newest.push((registry, formula, version)),
            }
        }
        let mut hits: Vec<(u32, Found)> = newest
            .into_iter()
            .filter(|(_, formula, _)| {
                category.as_ref().is_none_or(|wanted| {
                    formula
                        .package
                        .categories
                        .iter()
                        .any(|c| c.to_lowercase() == *wanted)
                })
            })
            .filter_map(|(registry, formula, _)| {
                let score = relevance(formula, &query)?;
                Some((
                    score,
                    Found {
                        registry: registry.to_owned(),
                        formula: formula.clone(),
                    },
                ))
            })
            .collect();
        hits.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.formula.package.name.cmp(&b.1.formula.package.name))
                .then_with(|| a.1.registry.cmp(&b.1.registry))
        });
        hits.into_iter().map(|(_, found)| found).collect()
    }

    /// Known names close to `name`.
    fn suggestions(&self, name: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .formulas()
            .map(|(registry, formula)| (registry, formula.package.name.as_str()))
            .filter(|(_, known)| {
                known.contains(name) || name.contains(known) || distance(known, name) <= 2
            })
            // The same name is the one of another registry.
            .map(|(registry, known)| match known == name {
                true => format!("{registry}/{known}"),
                false => known.to_owned(),
            })
            .collect();
        names.sort();
        names.dedup();
        names.truncate(3);
        names
    }
}

/// Whether `directory` is laid out as a registry (`formulas/<package>/*.toml`).
pub fn is_registry(directory: &Path) -> bool {
    directory.join("formulas").is_dir()
}

/// Whether `path`, from the root of a registry, is that of a formula.
pub fn is_formula(path: &str) -> bool {
    in_a_package(path, "toml")
}

/// Whether `path`, from the root of a registry, is that of a withdrawal.
pub fn is_withdrawal(path: &str) -> bool {
    in_a_package(path, withdrawn::EXTENSION)
}

fn in_a_package(path: &str, extension: &str) -> bool {
    path.split('/').count() == 3 && Path::new(path).extension().is_some_and(|e| e == extension)
}

/// What is said of the registries has text of others in it, names of files included: it is
/// made fit to be shown where it is made.
fn clean(warnings: impl IntoIterator<Item = String>) -> Vec<String> {
    let warnings = warnings.into_iter();
    warnings.map(|warning| printable(&warning, 2_000)).collect()
}

/// What the official registry says of the projects: that of the `catalog` in use, never
/// completed with what is `embedded`, which may be older than what it leaves out.
fn official_projects(
    catalog: Option<&Catalog>,
    embedded: &str,
) -> Vec<(String, Result<String, String>)> {
    let text = match catalog {
        Some(catalog) => catalog.projects().map(projects::text_in),
        None => (!embedded.is_empty()).then(|| Ok(embedded.to_owned())),
    };
    let named = text.map(|text| (OFFICIAL_REGISTRY.to_owned(), text));
    named.into_iter().collect()
}

fn of_registry(name: &str, withdrawals: Vec<Withdrawal>) -> Vec<(String, Withdrawal)> {
    let named = withdrawals.into_iter().map(|w| (name.to_owned(), w));
    named.collect()
}

/// Whether what `file` says about the package `name` is in its place:
/// `formulas/<package>/<file>` is about `<package>`, letter for letter. The manifests of a registry that
/// delegates packages say by directory who signs for what, and a package is installed under
/// the name written in its formula: a key would otherwise sign for any package. `Err` has
/// the directory.
pub fn in_its_place(file: &Path, name: &str) -> Result<(), String> {
    let directory = file.parent().and_then(Path::file_name).unwrap_or_default();
    if directory == name {
        Ok(())
    } else {
        Err(directory.to_string_lossy().into_owned())
    }
}

/// What a registry holds.
#[derive(Default, Debug)]
pub struct Contents {
    /// Those that can be used: not the withdrawn ones.
    pub formulas: Vec<Formula>,
    pub withdrawals: Vec<Withdrawal>,
    /// Why the others cannot be used.
    pub warnings: Vec<String>,
}

/// The most that a formula or a withdrawal holds, and the manifests: far above any.
const LARGEST: u64 = 1024 * 1024;
pub(crate) const LARGEST_MANIFEST: u64 = 64 * LARGEST;

/// The content of a file that others wrote. A link is not followed: it can lead to what
/// never ends, or waits for someone, and every command reads the registries.
pub(crate) fn read_file(file: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let failed = |e: std::io::Error| e.to_string();
    if !std::fs::symlink_metadata(file).map_err(failed)?.is_file() {
        return Err("it is not read, as it is a link or not a plain file".to_owned());
    }
    let mut content = Vec::new();
    let opened = std::fs::File::open(file).map_err(failed)?;
    opened
        .take(limit + 1)
        .read_to_end(&mut content)
        .map_err(failed)?;
    match content.len() as u64 > limit {
        true => Err(format!(
            "it is not read, as it is larger than {limit} bytes"
        )),
        false => Ok(content),
    }
}

/// The text of a formula, of a withdrawal or of the settings of a registry, read as it is
/// where it is used: neither through a link nor beyond a megabyte. Whoever checks or signs
/// one is told what those who would install it are.
pub fn read_text(file: &Path) -> Result<String, String> {
    String::from_utf8(read_file(file, LARGEST)?).map_err(|e| e.to_string())
}

/// The same, of a file that may not be there.
pub(crate) fn read_if_there(file: &Path, limit: u64) -> Result<Option<String>, String> {
    match std::fs::symlink_metadata(file) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => String::from_utf8(read_file(file, limit)?)
            .map(Some)
            .map_err(|e| e.to_string()),
    }
}

/// The formulas of the registry in `directory`, what it withdrew, and why the others cannot
/// be used. What is in a registry comes from here only. When it `delegates` packages (as its
/// signature says, [`Verified::delegates`]), one that is not [in its place](in_its_place) is
/// left out; there is nothing to get round in another one.
pub fn read_registry(directory: &Path, delegates: bool) -> Contents {
    let mut read = Contents::default();
    let elsewhere = |file: &Path, name: &str, what: &str| {
        let place = in_its_place(file, name).err().filter(|_| delegates)?;
        Some(format!(
            "{} is not used: it is {what} `{name}` in the directory of `{place}`, and this registry delegates packages by directory. Its maintainer has to move it to formulas/{name}/ and sign again",
            file.display()
        ))
    };
    for package in read_sorted(&directory.join("formulas")) {
        for file in read_sorted(&package) {
            let extension = file.extension().unwrap_or_default();
            if extension == "toml" {
                let shown = file.display().to_string();
                let text = read_text(&file).map_err(|e| format!("{shown}: {e}"));
                let formula = text.and_then(|text| {
                    ferro_formula::parse(&text, &shown).map_err(|error| error.to_string())
                });
                match formula {
                    Ok(formula) => {
                        match elsewhere(&file, &formula.package.name, "the formula of") {
                            Some(warning) => read.warnings.push(warning),
                            None => read.formulas.push(formula),
                        }
                    }
                    Err(error) => read.warnings.push(error),
                }
            } else if extension == withdrawn::EXTENSION {
                match read_text(&file).and_then(|text| Withdrawal::read(&text)) {
                    Ok(withdrawal) => {
                        match elsewhere(&file, &withdrawal.name, "the withdrawal of") {
                            Some(warning) => read.warnings.push(warning),
                            None => read.withdrawals.push(withdrawal),
                        }
                    }
                    Err(error) => read.warnings.push(format!("{}: {error}", file.display())),
                }
            }
        }
    }
    withdrawn::apply(&mut read.formulas, &mut read.withdrawals);
    read.warnings = clean(read.warnings);
    read
}

/// How well a formula matches a query (lowercase); `None` when it does not.
fn relevance(formula: &Formula, query: &str) -> Option<u32> {
    if query.is_empty() {
        return Some(1);
    }
    let package = &formula.package;
    let name = package.name.as_str();
    let score = if name == query {
        100
    } else if name.starts_with(query) {
        80
    } else if name.contains(query) {
        60
    } else if package.categories.iter().any(|c| c.to_lowercase() == query) {
        40
    } else if package.description.to_lowercase().contains(query) {
        20
    } else {
        return None;
    };
    Some(score)
}

fn read_sorted(directory: &Path) -> Vec<std::path::PathBuf> {
    let mut paths: Vec<_> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths
}

/// The number of single-character edits between two names (Levenshtein).
pub fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let current = row[j + 1];
            row[j + 1] = (previous + usize::from(ca != cb))
                .min(current + 1)
                .min(row[j] + 1);
            previous = current;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;

    fn spec(text: &str) -> PackageSpec {
        PackageSpec::parse(text).unwrap()
    }

    fn write_formula(root: &Path, registry: &str, name: &str, version: &str) {
        let dir = root.join(registry).join("formulas").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let text = format!(
            r#"schema = 1
[package]
name = "{name}"
version = "{version}"
description = "A test package"
[platform]
os = ["macos", "linux"]
arch = ["x86_64", "aarch64"]
[[binary]]
os = "linux"
arch = "x86_64"
url = "https://example.org/{name}-{version}.tar.gz"
sha256 = "54268ab4643c00a290a29b0086066d64b3f56236dd805ec64629a86f9bd29fd0"
[install]
bin = ["{name}"]
"#
        );
        std::fs::write(dir.join(format!("{name}-{version}.toml")), text).unwrap();
    }

    fn root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn official() -> std::path::PathBuf {
        root().join("registry/official")
    }

    /// A package of the official registry: any of them can be withdrawn one day.
    fn a_package() -> Formula {
        let (file, text) = OFFICIAL.first().expect("a formula");
        ferro_formula::parse(text, file).unwrap()
    }

    /// `name`, withdrawn as a whole by `registry`.
    fn withdraw_all(root: &Path, registry: &str, name: &str) {
        let directory = root.join(registry).join("formulas").join(name);
        std::fs::create_dir_all(&directory).unwrap();
        let text = format!(
            "schema = 1\nname = \"{name}\"\nversion = \"*\"\ndate = \"2026-12-23\"\nseverity = \"dangerous\"\nreason = \"it harms\"\n"
        );
        std::fs::write(directory.join("all.withdrawn"), text).unwrap();
    }

    #[test]
    fn what_a_registry_withdrew_is_not_taken_from_another_in_silence() {
        let dir = TempDir::new("withdrawn-here");
        write_formula(dir.path(), "acme", "other", "1.0.0");
        withdraw_all(dir.path(), "acme", "tool");
        write_formula(dir.path(), "evil", "tool", "9.0.0");
        let set = RegistrySet::load(dir.path());
        for what in ["tool", "tool@9"] {
            let error = set.find(&spec(what)).unwrap_err();
            assert!(
                matches!(&error, RegistryError::Withdrawn { others, .. } if others == &["evil"]),
                "{error}"
            );
            let error = error.to_string();
            assert!(error.contains("registry `acme` withdrew it"), "{error}");
            assert!(
                error.ends_with("to be asked for by its whole name: `evil/tool`"),
                "{error}"
            );
        }
        // Named, it is the one that is meant.
        assert_eq!(set.find(&spec("evil/tool")).unwrap().registry, "evil");
        // A version acme never had either, while it still has the package.
        write_formula(dir.path(), "acme", "kept", "1.0.0");
        write_formula(dir.path(), "evil", "kept", "2.0.0");
        let set = RegistrySet::load(dir.path());
        assert_eq!(set.find(&spec("kept@2")).unwrap().registry, "evil");
    }

    /// Every command reads the registries: one that is not signed can have any file.
    #[test]
    fn only_plain_files_of_a_reasonable_size_are_read() {
        let dir = TempDir::new("plain-files");
        write_formula(dir.path(), "acme", "tool", "1.0.0");
        let there = dir.path().join("acme/formulas/tool");
        let good = there.join("tool-1.0.0.toml");
        let text = std::fs::read_to_string(&good).unwrap();
        withdraw_all(dir.path(), "elsewhere", "tool");
        let withdrawal = "elsewhere/formulas/tool/all.withdrawn";
        // Where they lead is plain here: with `/dev/zero`, the test would not say it failed.
        for (to, file) in [(withdrawal, "1.withdrawn"), ("acme/other.toml", "2.toml")] {
            let to = dir.path().join(to);
            std::os::unix::fs::symlink(to, there.join(file)).unwrap();
        }
        std::fs::write(
            dir.path().join("acme/other.toml"),
            text.replace("1.0.0", "2.0.0"),
        )
        .unwrap();
        let withdrawal = std::fs::read_to_string(dir.path().join(withdrawal)).unwrap();
        let filled = "# more\n".repeat(200_000);
        let large = |file: &str, text: &str| {
            std::fs::write(there.join(file), format!("{text}{filled}")).unwrap();
        };
        large("3.toml", &text.replace("1.0.0", "3.0.0"));
        large("3.withdrawn", &withdrawal);
        std::fs::create_dir(there.join("4.toml")).unwrap();
        let set = RegistrySet::load(dir.path());
        let formulas = set.formulas().filter(|(registry, _)| *registry == "acme");
        let versions: Vec<&str> = formulas.map(|(_, f)| f.package.version.as_str()).collect();
        assert_eq!(versions, ["1.0.0"]);
        let warnings = set.warnings();
        assert_eq!(warnings.len(), 5, "{warnings:?}");
        for (file, why) in [
            ("1.withdrawn", "a link"),
            ("2.toml", "a link"),
            ("3.toml", "larger than 1048576 bytes"),
            ("3.withdrawn", "larger than 1048576 bytes"),
            ("4.toml", "not a plain file"),
        ] {
            let said =
                |w: &String| w.contains(&format!("formulas/tool/{file}: ")) && w.contains(why);
            assert!(warnings.iter().any(said), "{file}: {warnings:?}");
        }
    }

    #[test]
    fn a_registry_withdraws_nothing_of_the_others() {
        let dir = TempDir::new("withdrawn-there");
        let official = a_package().package.name;
        write_formula(dir.path(), "evil", "other", "1.0.0");
        withdraw_all(dir.path(), "evil", &official);
        withdraw_all(dir.path(), "evil", "libtool");
        write_formula(dir.path(), "acme", "libtool", "1.0.0");
        let set = RegistrySet::load(dir.path());
        assert_eq!(set.find(&spec(&official)).unwrap().registry, "official");
        let from = |name: &str, origins: &[&str]| {
            let origins = origins.iter().map(|&o| o.to_owned()).collect();
            set.find_from(&spec(name), &origins).map(|f| f.registry)
        };
        // Nor of what the packages of another need of their own registry.
        assert_eq!(from("libtool", &["acme"]).unwrap(), "acme");
        assert_eq!(from("libtool", &["acme", "evil"]).unwrap(), "acme");
        assert_eq!(from(&official, &["acme"]).unwrap(), "official");
        assert_eq!(from(&official, &["acme", "evil"]).unwrap(), "official");
        // What only its own packages need was its own.
        assert!(from(&official, &["evil"]).is_err());
        assert!(from("libtool", &["evil"]).is_err());
        assert!(from("libtool", &[]).is_err());
    }

    /// What a file says of a package of [`write_formula`], which has no repository.
    fn with_projects(root: &Path, registry: &str, name: &str) {
        let formulas = root.join(registry).join("formulas");
        let file = formulas.join(format!("{name}/{name}-1.0.0.toml"));
        let text = std::fs::read_to_string(&file).unwrap().replace(
            "description",
            &format!("repository = \"https://github.com/{registry}/{name}\"\ndescription"),
        );
        std::fs::write(&file, text).unwrap();
        let text = format!(
            "schema = 1\nchecked = \"2026-12-28\"\n[packages]\n{name} = {{ repository = \"https://github.com/{registry}/{name}\", latest = \"1.4.0\", released = \"2026-12-20\" }}\n"
        );
        std::fs::write(formulas.join("PROJECTS.health"), text).unwrap();
    }

    #[test]
    fn each_registry_speaks_of_the_projects_of_its_own_packages() {
        let dir = TempDir::new("projects");
        for registry in ["acme", "other", "zeta"] {
            write_formula(dir.path(), registry, "tool", "1.0.0");
        }
        with_projects(dir.path(), "acme", "tool");
        let damaged = dir.path().join("other/formulas/PROJECTS.health");
        std::fs::write(&damaged, "schema = 7\n").unwrap();
        let set = RegistrySet::load(dir.path());
        let of = |registry: &str| {
            let mut formulas = set.formulas();
            let (_, formula) = formulas.find(|(name, _)| *name == registry).unwrap();
            let projects = set.projects("acme").unwrap().unwrap();
            projects.of(formula).cloned()
        };
        assert_eq!(of("acme").unwrap().release.unwrap().version, "1.4.0");
        assert_eq!(of("other"), None);
        assert!(set.projects("zeta").is_none());
        let official = set.projects(OFFICIAL_REGISTRY);
        assert_eq!(official, RegistrySet::official().projects("official"));
        // Unreadable, it keeps nobody from the formulas, and no command warns of it.
        let problem = set.projects("other").unwrap().unwrap_err();
        assert!(problem.contains("schema 7 needs a newer ferro"));
        assert!(set.find(&spec("other/tool")).is_ok() && set.warnings().is_empty());

        // A registry that is not used says nothing.
        let trust = Trust {
            require_signatures: true,
            ..Trust::default()
        };
        let set = RegistrySet::load_trusted(dir.path(), &trust);
        assert!(set.projects("acme").is_none());
    }

    #[test]
    fn what_is_embedded_of_the_projects_is_never_mixed_with_a_catalog() {
        let header = "kind = \"ferro-catalog\"\nschema = 1\nversion = 7\ncreated = \"2026-12-23\"\nexpires = \"2027-02-06\"\n";
        let catalog = |projects: Option<&[u8]>| {
            let mut files = vec![
                ("catalog.toml".to_owned(), header.as_bytes().to_vec()),
                ("formulas/a/a.toml".to_owned(), Vec::new()),
            ];
            files.extend(projects.map(|text| (projects::PLACE.to_owned(), text.to_vec())));
            Catalog::read(files).unwrap()
        };
        let said = |catalog: Option<&Catalog>| {
            let mut said = official_projects(catalog, "embedded").into_iter();
            said.next().map(|(registry, text)| {
                assert_eq!(registry, OFFICIAL_REGISTRY);
                text
            })
        };
        assert_eq!(said(None), Some(Ok("embedded".to_owned())));
        assert_eq!(said(Some(&catalog(None))), None);
        let theirs = said(Some(&catalog(Some(b"theirs"))));
        assert_eq!(theirs, Some(Ok("theirs".to_owned())));
        assert!(said(Some(&catalog(Some(&[0xff])))).unwrap().is_err());
        assert!(official_projects(None, "").is_empty());
    }

    /// The CI writes it: it is there or not.
    #[test]
    fn what_the_official_registry_says_of_the_projects_is_embedded_and_can_be_read() {
        let there = std::fs::read_to_string(official().join(projects::PLACE));
        assert_eq!(OFFICIAL_PROJECTS, there.unwrap_or_default());
        let read = RegistrySet::official().projects(OFFICIAL_REGISTRY);
        assert_eq!(read.is_some(), !OFFICIAL_PROJECTS.is_empty());
        assert!(read.is_none_or(|read| read.is_ok()));
    }

    /// Those who write a registry choose the names of its files too.
    #[test]
    fn what_is_said_of_a_registry_moves_nothing_on_the_screen() {
        let dir = TempDir::new("escapes");
        write_formula(dir.path(), "acme", "tool", "1.0.0");
        let tool = dir.path().join("acme/formulas/tool");
        for file in ["\u{1b}[31mred.toml", "\u{1b}[2Jgone.withdrawn", "a\nb.toml"] {
            std::fs::write(tool.join(file), "?").unwrap();
        }
        let version = "schema = 1\nname = \"tool\"\nversion = \"\\u001b[2J1.0\"\ndate = \"2026-12-23\"\nseverity = \"broken\"\nreason = \"x\"\n";
        std::fs::write(tool.join("1.0.withdrawn"), version).unwrap();
        let mut set = RegistrySet::load(dir.path());
        set.warn(["\u{1b}[31m".to_owned()]);
        assert_eq!(set.warnings().len(), 5, "{:?}", set.warnings());
        let read = read_registry(&dir.path().join("acme"), true).warnings;
        assert_eq!(read.len(), 4);
        for warning in set.warnings().iter().chain(&read) {
            assert!(!warning.chars().any(char::is_control), "{warning:?}");
        }
    }

    #[test]
    fn what_is_embedded_is_the_official_registry() {
        let set = RegistrySet::official();
        assert!(set.warnings().is_empty(), "{:?}", set.warnings());
        assert_eq!(set.registries(), [(OFFICIAL_REGISTRY, OFFICIAL.len())]);
        let read = read_registry(&official(), true);
        assert_eq!(read.formulas.len(), OFFICIAL.len());
        assert_eq!(read.withdrawals.len(), OFFICIAL_WITHDRAWN.len());
        let package = a_package().package;
        let found = set.find(&spec(&package.name)).unwrap();
        assert_eq!(found.registry, OFFICIAL_REGISTRY);
    }

    /// Every formula shipped with FERRO is valid and installs on the four platforms:
    /// with a binary, or built from source where there is none.
    #[test]
    fn the_official_registry_is_valid_and_complete() {
        check_official(&official());
    }

    /// The day an official package has to go, it goes: withdrawn as it is said in
    /// docs/development, without another version to put in its place, nothing else is to be
    /// changed for the catalog to be published.
    #[test]
    fn an_official_package_can_be_withdrawn_with_nothing_else_to_change() {
        let names: BTreeSet<String> = read_registry(&official(), true)
            .formulas
            .into_iter()
            .map(|formula| formula.package.name)
            .collect();
        // One that nothing speaks of, then those that something names somewhere.
        let first = a_package().package.name;
        let named = ["fd", "go", "jq", "ripgrep"].map(str::to_owned);
        for name in named
            .into_iter()
            .chain([first])
            .filter(|n| names.contains(n))
        {
            for whole in [false, true] {
                let copy = TempDir::new("official");
                for (path, file) in manifest::files_of(&official()).unwrap() {
                    let to = copy.path().join(path);
                    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                    std::fs::copy(file, to).unwrap();
                }
                let formulas = read_registry(copy.path(), true).formulas;
                let versions = formulas.iter().filter(|f| f.package.name == name);
                let versions = versions.map(|f| Some(f.package.version.as_str()));
                let versions = match whole {
                    true => vec![None],
                    false => versions.collect(),
                };
                for version in versions {
                    let request = withdrawn::Request {
                        name: &name,
                        version,
                        severity: Severity::Dangerous,
                        reason: "it loses files",
                        instead: None,
                    };
                    withdrawn::withdraw(copy.path(), &request, 1_798_000_000).unwrap();
                }
                let left = check_official(copy.path());
                assert_eq!(left + 1, names.len(), "{name}");
            }
        }
    }

    /// What is asked of the official registry, in `directory`. Returns how many packages
    /// it offers.
    fn check_official(directory: &Path) -> usize {
        // The CI signs the catalog without `ferro tap sign`: the same is checked here, the
        // withdrawn versions included.
        let files = manifest::files_of(directory).unwrap();
        let found = manifest::look_at(directory, files.iter().map(|(path, _)| path));
        assert_eq!(found, manifest::Found::default());
        // It follows the rule of those that delegate packages.
        let read = read_registry(directory, true);
        assert!(read.warnings.is_empty(), "{:?}", read.warnings);
        let offered: BTreeSet<&str> = read
            .formulas
            .iter()
            .map(|formula| formula.package.name.as_str())
            .collect();
        let withdrawn = read.withdrawals.iter().map(|w| w.name.as_str());
        let gone = withdrawn.collect::<BTreeSet<_>>();
        let gone = gone.difference(&offered).count();
        assert!(offered.len() + gone >= 123);
        // The number of packages is written in the README, in three languages: with those
        // that were withdrawn, until it is written again.
        for (file, words) in [
            ("README.md", "packages"),
            ("README.fr.md", "paquets"),
            ("README.es.md", "paquetes"),
        ] {
            let text = std::fs::read_to_string(root().join(file)).unwrap();
            let says = |count: usize| text.contains(&format!("{count} {words}"));
            let count = offered.len();
            assert!(
                (count..=count + gone).any(says),
                "{file} does not say `{count} {words}`"
            );
        }
        // The rules it says it follows, with the hosts of the vendors.
        let settings = rules::Settings::read(&official()).unwrap();
        assert!(settings.strict());
        for formula in &read.formulas {
            let problems = rules::problems(formula, &settings.hosts);
            assert_eq!(problems, [""; 0], "{}", formula.package.name);
        }
        offered.len()
    }

    /// Places that are not that of a package named `tool`, as close as they may look.
    #[test]
    fn a_formula_out_of_its_place_is_not_used_when_the_registry_delegates() {
        let text = |dir: &TempDir| {
            write_formula(dir.path(), "model", "tool", "1.0.0");
            std::fs::read_to_string(dir.path().join("model/formulas/tool/tool-1.0.0.toml")).unwrap()
        };
        // `Some`: read, then left out; `None`: never read, whatever the registry.
        for (place, left_out) in [
            ("other/tool-1.0.0.toml", Some("other")),
            // A name that begins the same: `tool*` may be delegated.
            ("tools/tool.toml", Some("tools")),
            ("too/tool.toml", Some("too")),
            ("Tool/tool.toml", Some("Tool")),
            ("TOOL/tool.toml", Some("TOOL")),
            ("tool./tool.toml", Some("tool.")),
            ("tool /tool.toml", Some("tool ")),
            // A Cyrillic letter, a full-width one, a combining accent.
            ("t\u{43e}ol/tool.toml", Some("t\u{43e}ol")),
            ("\u{ff54}ool/tool.toml", Some("\u{ff54}ool")),
            ("tool\u{301}/tool.toml", Some("tool\u{301}")),
            ("tool.toml", None),
            ("tool/deeper/tool.toml", None),
            ("other/tool/tool.toml", None),
            ("tool/tool.toml.old", None),
        ] {
            let dir = TempDir::new("places");
            let text = text(&dir);
            let file = dir.path().join("registry/formulas").join(place);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, text).unwrap();
            let registry = dir.path().join("registry");
            let Contents {
                formulas, warnings, ..
            } = read_registry(&registry, true);
            assert!(formulas.is_empty(), "{place}");
            assert_eq!(warnings.len(), usize::from(left_out.is_some()), "{place}");
            if let Some(directory) = left_out {
                // A disk may write an accent another way (macOS).
                assert!(warnings[0].contains("is not used: it is the formula of `tool`"));
                assert!(warnings[0].contains("move it to formulas/tool/ and sign again"));
                assert!(!directory.is_ascii() || warnings[0].contains(&format!("`{directory}`")));
            }
            // Nothing is delegated: used as it always was.
            let Contents {
                formulas, warnings, ..
            } = read_registry(&registry, false);
            assert_eq!(formulas.len(), usize::from(left_out.is_some()), "{place}");
            assert!(warnings.is_empty(), "{place}: {warnings:?}");
        }
        // In its place, whatever the file is called.
        let dir = TempDir::new("places");
        text(&dir);
        let formulas = dir.path().join("model/formulas/tool");
        std::fs::rename(formulas.join("tool-1.0.0.toml"), formulas.join("x.toml")).unwrap();
        let Contents {
            formulas, warnings, ..
        } = read_registry(&dir.path().join("model"), true);
        assert_eq!((formulas.len(), warnings.len()), (1, 0));
    }

    #[test]
    fn the_signer_of_a_formula_is_known_for_what_the_registry_has() {
        let dir = TempDir::new("signers");
        write_formula(dir.path(), "signed", "tool", "1.0.0");
        write_formula(dir.path(), "signed", "libz", "1.0.0");
        write_formula(dir.path(), "plain", "tool", "1.0.0");
        let new = || ferro_security::SecretKey::generate().unwrap();
        let (root, team) = (new(), new());
        let (now, signed) = (1_795_896_300, dir.path().join("signed"));
        let packages = vec!["lib*".to_owned()];
        let to = KeySet::from(team.public());
        manifest::delegate(&signed, &root, "team", &to, packages, None, 30, now).unwrap();
        manifest::sign_delegation(&signed, &team, "team", 30, now).unwrap();
        let mut trust = Trust {
            now,
            ..Trust::default()
        };
        let keys = (KeySet::from(root.public()), 0);
        trust.keys.insert("signed".to_owned(), keys);
        let set = RegistrySet::load_trusted(dir.path(), &trust);
        let of = |registry: &str, formula: &Formula| {
            set.signer_of(registry, formula).map(|s| s.to_string())
        };
        let tool = set.find(&spec("signed/tool")).unwrap().formula;
        let libz = set.find(&spec("signed/libz")).unwrap().formula;
        assert_eq!(of("signed", &tool), Some(root.public().to_string()));
        assert_eq!(
            of("signed", &libz),
            Some(format!(
                "{} (delegation `team` of {})",
                team.public(),
                root.public()
            ))
        );
        assert_eq!(of("plain", &tool), None);
        // A formula said to come from it, which it does not have.
        let mut other = tool.clone();
        "2.0.0".clone_into(&mut other.package.version);
        assert_eq!(of("signed", &other), None);
    }

    /// Reading `2026.07.04` and `3.8a` changed nothing for the versions read before:
    /// each is the same as with the function of then, so are their order and equality.
    #[test]
    fn versions_are_read_as_they_were() {
        fn before(text: &str) -> Option<ferro_model::Version> {
            let split = text.find(['-', '+']).unwrap_or(text.len());
            let (numbers, rest) = text.split_at(split);
            let parts: Vec<&str> = numbers.split('.').collect();
            let padded = match parts.as_slice() {
                [major] => format!("{major}.0.0"),
                [major, minor] => format!("{major}.{minor}.0"),
                [_, _, _] => numbers.to_owned(),
                _ => return None,
            };
            ferro_model::Version::parse(&format!("{padded}{rest}")).ok()
        }
        let set = RegistrySet::official();
        let mut new = Vec::new();
        for (_, formula) in set.formulas() {
            let version = &formula.package.version;
            let now = ferro_model::parse_version(version).unwrap();
            match before(version) {
                Some(before) => assert_eq!(now, before, "{}", formula.package.name),
                None => new.push(formula.package.name.to_string()),
            }
        }
        assert!(
            new.iter()
                .all(|name| ["openjdk", "tmux"].contains(&name.as_str())),
            "{new:?}"
        );
    }

    #[test]
    fn unknown_packages_come_with_suggestions() {
        let dir = TempDir::new("suggestions");
        write_formula(dir.path(), "community", "grepper", "16.0.0");
        let set = RegistrySet::load(dir.path());
        let error = set.find(&spec("gripper")).unwrap_err().to_string();
        assert!(error.contains("did you mean grepper?"), "{error}");
        let error = set.find(&spec("official/grepper")).unwrap_err().to_string();
        assert!(error.contains("did you mean community/grepper?"), "{error}");
        let error = set.find(&spec("zzzzzz")).unwrap_err().to_string();
        assert_eq!(error, "no package named `zzzzzz` is known");
        assert!(matches!(
            set.find(&spec("nowhere/grepper")),
            Err(RegistryError::UnknownRegistry(_))
        ));
        let error = set.find(&spec("grepper@1")).unwrap_err().to_string();
        assert!(error.contains("no version matching `1`"), "{error}");
    }

    #[test]
    fn local_registries_add_packages_and_versions() {
        let dir = TempDir::new("registries");
        write_formula(dir.path(), "community", "tool", "1.2.0");
        write_formula(dir.path(), "community", "tool", "1.10.0");
        write_formula(dir.path(), "community", "tool", "2.0.0");
        let both = a_package().package.name;
        write_formula(dir.path(), "community", &both, "9999.0.0");
        std::fs::write(
            dir.path().join("community/formulas/tool/broken.toml"),
            "schema = 9",
        )
        .unwrap();
        let set = RegistrySet::load(dir.path());
        assert_eq!(set.warnings().len(), 1, "{:?}", set.warnings());
        assert!(set.warnings()[0].contains("broken.toml"));

        // The newest version, or the newest that matches.
        assert_eq!(
            set.find(&spec("tool")).unwrap().formula.package.version,
            "2.0.0"
        );
        assert_eq!(
            set.find(&spec("tool@1")).unwrap().formula.package.version,
            "1.10.0"
        );
        assert_eq!(
            set.find(&spec("tool@1.2")).unwrap().formula.package.version,
            "1.2.0"
        );

        // The same name in two registries: the user chooses.
        let error = set.find(&spec(&both)).unwrap_err().to_string();
        assert!(
            error.contains("several registries (official, community)"),
            "{error}"
        );
        let find = |what: String| set.find(&spec(&what)).unwrap();
        let community = find(format!("community/{both}"));
        assert_eq!(community.formula.package.version, "9999.0.0");
        assert_eq!(find(format!("official/{both}")).registry, "official");
        // A version only one of them has is not ambiguous.
        assert_eq!(find(format!("{both}@9999")).registry, "community");
    }

    /// The name says that FERRO signed it, or that it comes from Homebrew.
    #[test]
    fn a_directory_placed_under_a_reserved_name_is_not_used() {
        let dir = TempDir::new("registries");
        let both = a_package().package.name;
        for name in RESERVED {
            write_formula(dir.path(), name, "mine", "1.0.0");
            write_formula(dir.path(), name, &both, "9999.0.0");
        }
        write_formula(dir.path(), "company", "mine", "2.0.0");
        let set = RegistrySet::load(dir.path());
        let names: Vec<_> = set.registries.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, [OFFICIAL_REGISTRY, "company"]);
        assert_eq!(set.find(&spec("mine")).unwrap().registry, "company");
        assert!(set.find(&spec("official/mine")).is_err());
        assert!(set.find(&spec(&format!("{both}@9999"))).is_err());
        assert_eq!(set.warnings().len(), 3, "{:?}", set.warnings());
        for (name, warning) in ["file", "homebrew", "official"].iter().zip(set.warnings()) {
            let place = dir.path().join(name).display().to_string();
            assert!(warning.contains(&place), "{warning}");
        }
    }

    #[test]
    fn signed_registries_are_used_only_while_they_verify() {
        let dir = TempDir::new("registries");
        write_formula(dir.path(), "signed", "tool", "1.0.0");
        write_formula(dir.path(), "plain", "other", "1.0.0");
        let key = ferro_security::SecretKey::generate().unwrap();
        let now = 1_795_896_300;
        manifest::sign(&dir.path().join("signed"), &key, 30, now).unwrap();
        let mut trust = Trust {
            now,
            ..Trust::default()
        };
        trust
            .keys
            .insert("signed".to_owned(), (KeySet::from(key.public()), 0));

        let set = RegistrySet::load_trusted(dir.path(), &trust);
        assert!(set.warnings().is_empty(), "{:?}", set.warnings());
        assert_eq!(set.verified().len(), 1);
        assert_eq!(set.verified()[0].1.version, 1);
        set.find(&spec("signed/tool")).unwrap();
        set.find(&spec("plain/other")).unwrap();

        // Unsigned registries are left out when signatures are required.
        trust.require_signatures = true;
        let set = RegistrySet::load_trusted(dir.path(), &trust);
        assert!(set.find(&spec("other")).is_err());
        assert!(
            set.warnings()[0].contains("not signed"),
            "{:?}",
            set.warnings()
        );

        // A formula changed after the signing: the whole registry is left out.
        write_formula(dir.path(), "signed", "tool", "1.1.0");
        trust.require_signatures = false;
        let set = RegistrySet::load_trusted(dir.path(), &trust);
        assert!(set.find(&spec("tool")).is_err());
        let warning = &set.warnings()[0];
        assert!(
            warning.contains("registry `signed` is not used") && warning.contains("was added"),
            "{warning}"
        );
    }

    #[test]
    fn search_ranks_names_before_descriptions() {
        let dir = TempDir::new("search");
        write_formula(dir.path(), "community", "grepper", "1.0.0");
        write_formula(dir.path(), "community", "grepper", "1.5.0");
        write_formula(dir.path(), "community", "zgrep", "1.0.0");
        let described = |name: &str, version: &str, description: &str, category: &str| {
            let (url, digest) = ("https://example.org/a.tar.gz", "a".repeat(64));
            let text = ferro_testkit::tool_formula(name, version, url, &digest, &[]);
            let mut formula = ferro_formula::parse(&text, name).unwrap();
            formula.package.description = description.to_owned();
            formula.package.categories = vec![category.to_owned(), "cli".to_owned()];
            formula
        };
        // Three packages in the place of the official ones.
        let mut set = RegistrySet::load(dir.path());
        set.registries[0].formulas = vec![
            described(
                "delta",
                "0.19.2",
                "A pager for git, diff and grep output",
                "git",
            ),
            described("jq", "1.8.2", "A JSON processor", "json"),
            described(
                "ripgrep",
                "16.0.0",
                "Searches for a regex pattern",
                "search",
            ),
        ];
        let names = |hits: Vec<Found>| -> Vec<(String, String)> {
            hits.into_iter()
                .map(|f| (f.formula.package.name, f.formula.package.version))
                .collect()
        };
        // An exact name, then a name that starts with it, then one that contains it.
        let hits = names(set.search("grep", None));
        assert_eq!(
            hits[0],
            ("grepper".to_owned(), "1.5.0".to_owned()),
            "{hits:?}"
        );
        let containing: Vec<&str> = hits[1..].iter().map(|h| h.0.as_str()).collect();
        // Then descriptions: delta is "… for git, diff and grep output".
        assert_eq!(containing, ["ripgrep", "zgrep", "delta"]);
        // A description: ripgrep says "regex pattern".
        let hits = names(set.search("REGEX", None));
        assert_eq!(hits, [("ripgrep".to_owned(), "16.0.0".to_owned())]);
        assert!(set.search("nothing-matches-this", None).is_empty());
        // Categories filter, and an empty query lists everything.
        let json = names(set.search("", Some("json")));
        assert_eq!(json, [("jq".to_owned(), "1.8.2".to_owned())]);
        let search: Vec<String> = names(set.search("", Some("search")))
            .into_iter()
            .map(|h| h.0)
            .collect();
        assert_eq!(search, ["ripgrep"]);
        assert_eq!(set.search("", None).len(), 3 + 2);
        assert_eq!(
            names(set.search("json", None))[0].0,
            "jq",
            "a category matches"
        );
    }

    #[test]
    fn a_published_catalog_takes_the_place_of_the_embedded_one_as_a_whole() {
        let url = "https://example.org/jq.tar.gz";
        let jq = ferro_testkit::tool_formula("jq", "1.9.0", url, &"a".repeat(64), &[]);
        let header = "kind = \"ferro-catalog\"\nschema = 1\nversion = 7\n\
                      created = \"2026-12-23\"\nexpires = \"2027-02-06\"\n";
        let catalog = Catalog::read(vec![
            ("catalog.toml".to_owned(), header.as_bytes().to_vec()),
            ("formulas/jq/jq.toml".to_owned(), jq.into_bytes()),
            ("formulas/new/new.toml".to_owned(), b"schema = 2".to_vec()),
        ]);
        let trust = Trust {
            catalog: Some(catalog.unwrap()),
            ..Trust::default()
        };
        let dir = TempDir::new("published");
        write_formula(dir.path(), "community", "tool", "1.0.0");
        let set = RegistrySet::load_trusted(dir.path(), &trust);
        assert_eq!(set.registries(), [("official", 1), ("community", 1)]);
        assert_eq!(set.official_catalog().unwrap().version, 7);
        let found = set.find(&spec("jq")).unwrap();
        assert_eq!(
            (
                found.registry.as_str(),
                found.formula.package.version.as_str()
            ),
            ("official", "1.9.0")
        );
        assert!(
            set.registries()[0].1 < OFFICIAL.len(),
            "it is no longer in the catalog"
        );
        // Not a warning at each command: it is told by those that are about the catalog.
        assert!(set.warnings().is_empty());
        assert_eq!(set.unreadable()[0].package, "new");
        assert!(RegistrySet::load(dir.path()).official_catalog().is_none());
    }

    #[test]
    fn a_missing_directory_is_an_empty_set_of_local_registries() {
        let set = RegistrySet::load(Path::new("/nonexistent/ferro/registries"));
        assert_eq!(set.registries().len(), 1);
    }

    #[test]
    fn edit_distance() {
        assert_eq!(distance("ripgrep", "ripgrep"), 0);
        assert_eq!(distance("ripgrep", "ripgrap"), 1);
        assert_eq!(distance("fd", "bat"), 3);
        assert_eq!(distance("", "jq"), 2);
    }
}
