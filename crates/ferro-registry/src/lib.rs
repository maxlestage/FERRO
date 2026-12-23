//! Where formulas are found: the official registry, embedded in the binary and published
//! between two versions of it ([`catalog`]), and the local registries of the user (`~/.ferro/registries/<name>/formulas/<package>/`).
//!
//! When several registries have a package of the same name, FERRO does not choose
//! silently: the user names the registry (`community/git`).

use std::collections::HashMap;
use std::path::Path;

use ferro_model::{Formula, PackageSpec, Version, parse_version};

pub mod catalog;
pub mod manifest;

pub use catalog::{Catalog, CatalogError, Unreadable};
pub use manifest::{
    DELEGATIONS, Delegation, KeySet, MANIFEST, SIGNATURE, TrustError, Verified, VerifiedDelegation,
};

include!(concat!(env!("OUT_DIR"), "/official.rs"));

/// The name of the registry embedded in the binary.
pub const OFFICIAL_REGISTRY: &str = "official";

#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("no package named `{name}` is known{}", suggest(suggestions))]
    NotFound {
        name: String,
        suggestions: Vec<String>,
    },
    #[error("`{name}` has no version matching `{wanted}`: available: {}", available.join(", "))]
    NoSuchVersion {
        name: String,
        wanted: String,
        available: Vec<String>,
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

/// A formula and the registry it comes from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Found {
    pub registry: String,
    pub formula: Formula,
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
    pub delegations: HashMap<String, std::collections::BTreeMap<String, u64>>,
    /// The official catalog downloaded, once verified, in place of the one embedded.
    pub catalog: Option<Catalog>,
    /// Leave out the registries that are not signed.
    pub require_signatures: bool,
    /// Now, in seconds since the Unix epoch: for expiry dates.
    pub now: i64,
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
}

impl RegistrySet {
    /// The official registry alone.
    pub fn official() -> Self {
        let mut warnings = Vec::new();
        let formulas = OFFICIAL
            .iter()
            .filter_map(|(file, text)| {
                ferro_formula::parse(text, &format!("official/{file}"))
                    .map_err(|e| warnings.push(e.to_string()))
                    .ok()
            })
            .collect();
        RegistrySet {
            registries: vec![Registry {
                name: OFFICIAL_REGISTRY.to_owned(),
                formulas,
            }],
            warnings,
            verified: Vec::new(),
            published: None,
            unreadable: Vec::new(),
        }
    }

    /// The official registry alone, as a catalog says it is.
    fn published(catalog: &Catalog) -> Self {
        let (formulas, unreadable) = catalog.formulas();
        RegistrySet {
            registries: vec![Registry {
                name: OFFICIAL_REGISTRY.to_owned(),
                formulas,
            }],
            warnings: Vec::new(),
            verified: Vec::new(),
            published: Some(catalog.header.clone()),
            unreadable,
        }
    }

    /// The official registry and the local ones found under `directory`. A formula
    /// that cannot be used is left out and reported in [`warnings`](Self::warnings).
    pub fn load(directory: &Path) -> Self {
        RegistrySet::load_trusted(directory, &Trust::default())
    }

    /// Like [`load`](Self::load), checking the signed registries: one that does not
    /// verify is left out entirely, and the reason given in the warnings.
    pub fn load_trusted(directory: &Path, trust: &Trust) -> Self {
        let mut set = match &trust.catalog {
            Some(catalog) => RegistrySet::published(catalog),
            None => RegistrySet::official(),
        };
        let mut names: Vec<_> = std::fs::read_dir(directory)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        names.sort();
        for name in names {
            let path = directory.join(&name);
            match trust.keys.get(&name) {
                Some((key, seen)) => match manifest::verify_with(
                    &path,
                    key,
                    *seen,
                    trust.delegations.get(&name).unwrap_or(&Default::default()),
                    trust.now,
                ) {
                    Ok(verified) => set.verified.push((name.clone(), verified)),
                    Err(error) => {
                        set.warnings.push(format!(
                            "registry `{name}` is not used: {error} (`ferro tap verify {name}`)"
                        ));
                        continue;
                    }
                },
                None if trust.require_signatures => {
                    set.warnings.push(format!(
                        "registry `{name}` is not used: it is not signed, and security.require_signatures is on"
                    ));
                    continue;
                }
                None => {}
            }
            let (formulas, warnings) = read_registry(&path);
            set.warnings.extend(warnings);
            // A local registry named like the official one adds to it.
            match set.registries.iter_mut().find(|r| r.name == name) {
                Some(registry) => registry.formulas.extend(formulas),
                None => set.registries.push(Registry { name, formulas }),
            }
        }
        set
    }

    /// The signed registries that verified, with what their signature says.
    pub fn verified(&self) -> &[(String, Verified)] {
        &self.verified
    }

    /// Formulas that were left out, and why.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Adds what else is wrong with the registries.
    pub fn warn(&mut self, warnings: impl IntoIterator<Item = String>) {
        self.warnings.extend(warnings);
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
        if named.is_empty() {
            return Err(RegistryError::NotFound {
                name: name.to_owned(),
                suggestions: self.suggestions(name),
            });
        }
        let matching: Vec<&(&str, &Formula, Version)> = named
            .iter()
            .filter(|(_, _, version)| spec.version.is_none_or(|wanted| wanted.matches(version)))
            .collect();
        if matching.is_empty() {
            let mut available: Vec<String> = named.iter().map(|(_, _, v)| v.to_string()).collect();
            available.dedup();
            return Err(RegistryError::NoSuchVersion {
                name: name.to_owned(),
                wanted: spec.version.map(|v| v.to_string()).unwrap_or_default(),
                available,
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
            .map(|(_, formula)| formula.package.name.clone())
            .filter(|known| {
                known.contains(name) || name.contains(known.as_str()) || distance(known, name) <= 2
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

/// The formulas of the registry in `directory`, and why the others cannot be used.
pub fn read_registry(directory: &Path) -> (Vec<Formula>, Vec<String>) {
    let mut files = Vec::new();
    for package in read_sorted(&directory.join("formulas")) {
        files.extend(
            read_sorted(&package)
                .into_iter()
                .filter(|f| f.extension().is_some_and(|e| e == "toml")),
        );
    }
    let mut formulas = Vec::new();
    let mut warnings = Vec::new();
    for file in files {
        match ferro_formula::load(&file) {
            Ok(formula) => formulas.push(formula),
            Err(error) => warnings.push(error.to_string()),
        }
    }
    (formulas, warnings)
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
fn distance(a: &str, b: &str) -> usize {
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
    use ferro_model::Platform;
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

    /// The packages whose vendor publishes on a host of its own, and that host.
    const OWN_HOSTS: [(&str, &str); 5] = [
        ("docker", "download.docker.com"),
        ("go", "go.dev"),
        ("helm", "get.helm.sh"),
        ("kubectl", "dl.k8s.io"),
        ("node", "nodejs.org"),
    ];

    /// Every formula shipped with FERRO is valid and installs on the four platforms:
    /// with a binary, or built from source where there is none.
    #[test]
    fn the_official_registry_is_valid_and_complete() {
        let set = RegistrySet::official();
        assert!(set.warnings().is_empty(), "{:?}", set.warnings());
        assert_eq!(set.registries(), [(OFFICIAL_REGISTRY, OFFICIAL.len())]);
        assert!(OFFICIAL.len() >= 123);
        for (_, formula) in set.formulas() {
            let name = &formula.package.name;
            let buildable = formula.build.is_some() && formula.source.is_some();
            for platform in Platform::ALL {
                match formula.binary_for(platform) {
                    Some(binary) => assert!(binary.url.starts_with("https://"), "{name}"),
                    None => assert!(buildable, "{name}: no binary for {platform}, and no build"),
                }
            }
            assert!(
                formula
                    .test
                    .as_ref()
                    .is_some_and(|t| !t.commands.is_empty()),
                "{name}: the CI runs its test commands"
            );
            assert!(formula.package.license.is_some(), "{name}");
            assert!(formula.package.homepage.is_some(), "{name}");
            // Provenance: every artifact comes from the repository of the project or
            // from the package registry it publishes its sources to. The exceptions
            // are the vendors that publish on a host of their own.
            let repository = formula.package.repository.as_deref();
            assert!(repository.is_some(), "{name}: package.repository");
            let artifacts = formula
                .binaries
                .iter()
                .map(|b| b.url.clone())
                .chain(formula.source.as_ref().and_then(|s| s.url.clone()));
            for url in artifacts {
                let origin = ferro_model::origin(&url, repository);
                match OWN_HOSTS.iter().find(|(package, _)| name == *package) {
                    Some((_, host)) => assert_eq!(
                        origin,
                        ferro_model::Origin::Elsewhere((*host).to_owned()),
                        "{name}: {url}"
                    ),
                    None => assert!(origin.is_declared(), "{name}: {url} comes from {origin}"),
                }
            }
        }
        let found = set.find(&spec("ripgrep")).unwrap();
        assert_eq!(found.registry, OFFICIAL_REGISTRY);
        assert_eq!(found.formula.install.bin, ["rg"]);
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
        assert!(new.iter().all(|name| name == "tmux"), "{new:?}");
    }

    /// The number of official packages is written in the README, in three languages.
    #[test]
    fn the_readmes_count_the_official_packages() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for (file, words) in [
            ("README.md", "packages"),
            ("README.fr.md", "paquets"),
            ("README.es.md", "paquetes"),
        ] {
            let text = std::fs::read_to_string(root.join(file)).unwrap();
            let count = format!("{} {words}", OFFICIAL.len());
            assert!(text.contains(&count), "{file} does not say `{count}`");
        }
    }

    #[test]
    fn unknown_packages_come_with_suggestions() {
        let set = RegistrySet::official();
        let error = set.find(&spec("ripgrap")).unwrap_err().to_string();
        assert!(error.contains("did you mean ripgrep?"), "{error}");
        let error = set.find(&spec("zzzzzz")).unwrap_err().to_string();
        assert_eq!(error, "no package named `zzzzzz` is known");
        assert!(matches!(
            set.find(&spec("nowhere/ripgrep")),
            Err(RegistryError::UnknownRegistry(_))
        ));
        let error = set.find(&spec("ripgrep@1")).unwrap_err().to_string();
        assert!(error.contains("no version matching `1`"), "{error}");
    }

    #[test]
    fn local_registries_add_packages_and_versions() {
        let dir = TempDir::new("registries");
        write_formula(dir.path(), "community", "tool", "1.2.0");
        write_formula(dir.path(), "community", "tool", "1.10.0");
        write_formula(dir.path(), "community", "tool", "2.0.0");
        write_formula(dir.path(), "community", "ripgrep", "99.0.0");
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
        let error = set.find(&spec("ripgrep")).unwrap_err().to_string();
        assert!(
            error.contains("several registries (official, community)"),
            "{error}"
        );
        let community = set.find(&spec("community/ripgrep")).unwrap();
        assert_eq!(community.formula.package.version, "99.0.0");
        assert_eq!(
            set.find(&spec("official/ripgrep")).unwrap().registry,
            "official"
        );
        // A version only one of them has is not ambiguous.
        assert_eq!(set.find(&spec("ripgrep@99")).unwrap().registry, "community");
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
        let set = RegistrySet::load(dir.path());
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
        assert_eq!(containing, ["ast-grep", "ripgrep", "zgrep", "delta"]);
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
        assert_eq!(search, ["ast-grep", "fd", "fzf", "ripgrep"]);
        assert_eq!(set.search("", None).len(), OFFICIAL.len() + 2);
        assert_eq!(
            names(set.search("json", None))[0].0,
            "jq",
            "a category matches"
        );
    }

    #[test]
    fn a_published_catalog_takes_the_place_of_the_embedded_one_as_a_whole() {
        let (_, jq) = OFFICIAL
            .iter()
            .find(|(file, _)| *file == "jq.toml")
            .unwrap();
        let header = "kind = \"ferro-catalog\"\nschema = 1\nversion = 7\n\
                      created = \"2026-12-23\"\nexpires = \"2027-02-06\"\n";
        let jq = jq.replace("1.8.2", "1.9.0").into_bytes();
        let catalog = Catalog::read(vec![
            ("catalog.toml".to_owned(), header.as_bytes().to_vec()),
            ("formulas/jq/jq.toml".to_owned(), jq),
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
            set.find(&spec("ripgrep")).is_err(),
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
