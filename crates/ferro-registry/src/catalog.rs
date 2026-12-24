//! The official catalog as it is published between two versions of FERRO: an archive
//! signed by FERRO's CI, which holds `catalog.toml` and `formulas/<package>/*.toml`, with the
//! versions [withdrawn](crate::withdrawn) and what the [projects](crate::projects) say.
//! Whether it can be trusted is not decided here: this reads what a trusted one says.
//!
//! It may come from a later FERRO. Its header ignores what it does not know, and says
//! with `schema` when it cannot be read as before; a formula that this FERRO cannot read
//! is left out, that one alone.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ferro_model::{Formula, format_date, parse_date};
use serde::{Deserialize, Serialize};

use crate::{OFFICIAL, Withdrawal};

/// The file that says what the archive is.
pub const HEADER: &str = "catalog.toml";
/// What it calls itself there.
const KIND: &str = "ferro-catalog";
const SCHEMA: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    #[error("this archive is not a catalog of FERRO: {0}")]
    NotACatalog(String),
    #[error("this catalog (schema {0}) needs a newer FERRO")]
    NeedsNewer(u32),
}

/// What a catalog says of itself (`catalog.toml`).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Header {
    kind: String,
    schema: u32,
    /// The run of the CI that made it: each is higher than the one before.
    pub version: u64,
    /// The commit its formulas are those of.
    #[serde(default)]
    pub commit: Option<String>,
    /// Dates (`2026-12-23`), in UTC. From the day it expires on, it is no longer taken
    /// from where it is published; one that is here already stays in use.
    pub created: String,
    pub expires: String,
}

impl Header {
    pub fn expired(&self, now: i64) -> bool {
        parse_date(&self.expires).is_none_or(|expires| now >= expires)
    }
}

/// A published catalog.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Catalog {
    pub header: Header,
    /// The formulas, by the directory they are in: the package they are of.
    packages: BTreeMap<String, Vec<(String, Vec<u8>)>>,
    /// The withdrawals: package, file, content.
    withdrawn: Vec<(String, String, Vec<u8>)>,
    /// What it says of the [projects](crate::projects) of its packages.
    projects: Option<Vec<u8>>,
}

/// A formula, or a withdrawal, of the published catalog that this FERRO cannot read.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Unreadable {
    pub package: String,
    /// The version used in its place: another one of the catalog, or the one embedded.
    pub used: Option<String>,
    pub problem: String,
}

impl Catalog {
    /// From the files of its archive. What is not known there is not looked at.
    pub fn read(files: Vec<(String, Vec<u8>)>) -> Result<Catalog, CatalogError> {
        let invalid = |problem: String| CatalogError::NotACatalog(problem);
        let mut header = None;
        let mut packages: BTreeMap<String, Vec<_>> = BTreeMap::new();
        let mut withdrawn = Vec::new();
        let mut projects = None;
        for (name, content) in files {
            let name = name.strip_prefix("./").unwrap_or(&name);
            let parts: Vec<&str> = name.split('/').collect();
            match parts.as_slice() {
                [HEADER] => header = Some(content),
                _ if name == crate::projects::PLACE => projects = Some(content),
                ["formulas", package, file] if file.ends_with(".toml") => {
                    let formulas = packages.entry((*package).to_owned()).or_default();
                    formulas.push(((*file).to_owned(), content));
                }
                ["formulas", package, file] if crate::is_withdrawal(name) => {
                    withdrawn.push(((*package).to_owned(), (*file).to_owned(), content));
                }
                _ => {}
            }
        }
        let header = header.ok_or_else(|| invalid(format!("it has no {HEADER}")))?;
        let header = String::from_utf8(header).map_err(|e| invalid(format!("{HEADER}: {e}")))?;
        /// What says how the rest is to be read.
        #[derive(Deserialize)]
        struct First {
            kind: String,
            schema: u32,
        }
        let first: First =
            toml::from_str(&header).map_err(|e| invalid(format!("{HEADER}: {}", e.message())))?;
        if first.kind != KIND {
            return Err(invalid(format!("it is a `{}`", first.kind)));
        }
        if first.schema != SCHEMA {
            return Err(CatalogError::NeedsNewer(first.schema));
        }
        let header: Header =
            toml::from_str(&header).map_err(|e| invalid(format!("{HEADER}: {}", e.message())))?;
        for date in [&header.created, &header.expires] {
            // Written as FERRO writes them, so that they can be shown as they are.
            if parse_date(date).map(format_date).as_ref() != Some(date) {
                return Err(invalid(format!("`{date}` is not a date")));
            }
        }
        if packages.is_empty() {
            return Err(invalid("it has no formula".to_owned()));
        }
        Ok(Catalog {
            header,
            packages,
            withdrawn,
            projects,
        })
    }

    /// The file about the projects of its packages, as it is.
    pub(crate) fn projects(&self) -> Option<&[u8]> {
        self.projects.as_deref()
    }

    /// Its formulas, what it withdraws, and what this FERRO cannot read. A package none of
    /// whose formulas can be read has the ones embedded in FERRO, unless what was withdrawn
    /// of it cannot be read either: they may be it.
    pub fn contents(&self) -> (Vec<Formula>, Vec<Withdrawal>, Vec<Unreadable>) {
        self.contents_over(embedded)
    }

    fn contents_over(
        &self,
        embedded: impl Fn(&str) -> Vec<Formula>,
    ) -> (Vec<Formula>, Vec<Withdrawal>, Vec<Unreadable>) {
        let mut unreadable = Vec::new();
        let mut withdrawals = Vec::new();
        let mut unknown = BTreeSet::new();
        for (package, file, content) in &self.withdrawn {
            match read_withdrawal(package, file, content) {
                Ok(withdrawal) => withdrawals.push(withdrawal),
                Err(problem) => {
                    unknown.insert(package);
                    unreadable.push(Unreadable {
                        package: package.clone(),
                        used: None,
                        problem,
                    });
                }
            }
        }
        let mut formulas = Vec::new();
        for (package, files) in &self.packages {
            let mut readable = Vec::new();
            for (file, content) in files {
                match read_formula(package, file, content) {
                    Ok(formula) => readable.push(formula),
                    Err(problem) => unreadable.push(Unreadable {
                        package: package.clone(),
                        used: None,
                        problem,
                    }),
                }
            }
            if readable.is_empty() && !unknown.contains(package) {
                readable = embedded(package);
            }
            formulas.extend(readable);
        }
        crate::withdrawn::apply(&mut formulas, &mut withdrawals);
        // What is used in the place of the others: what is withdrawn is not.
        for left in &mut unreadable {
            left.problem = ferro_security::printable(&left.problem, 2_000);
            left.package = ferro_security::printable(&left.package, 200);
            let versions = formulas.iter().map(|f| &f.package);
            left.used = versions
                .filter(|package| package.name == left.package)
                .max_by_key(|package| ferro_model::parse_version(&package.version).ok())
                .map(|package| package.version.clone());
        }
        unreadable.sort_by(|a, b| a.package.cmp(&b.package));
        (formulas, withdrawals, unreadable)
    }
}

/// One formula, found in the directory of `package`. All that a formula of the catalog
/// must satisfy to be used is checked here, and only here.
fn read_formula(package: &str, file: &str, content: &[u8]) -> Result<Formula, String> {
    let origin = format!("official/{package}/{file}");
    let text = std::str::from_utf8(content).map_err(|e| format!("{origin}: {e}"))?;
    let formula = ferro_formula::parse(text, &origin).map_err(|e| e.to_string())?;
    match crate::in_its_place(Path::new(&origin), &formula.package.name) {
        Ok(()) => Ok(formula),
        Err(_) => Err(format!(
            "{origin} is the formula of `{}`: not used",
            formula.package.name
        )),
    }
}

/// One withdrawal, found in the directory of `package`: it is about no other one.
fn read_withdrawal(package: &str, file: &str, content: &[u8]) -> Result<Withdrawal, String> {
    let origin = format!("official/{package}/{file}");
    let text = std::str::from_utf8(content).map_err(|e| format!("{origin}: {e}"))?;
    let withdrawal = Withdrawal::read(text).map_err(|e| format!("{origin}: {e}"))?;
    match crate::in_its_place(Path::new(&origin), &withdrawal.name) {
        Ok(()) => Ok(withdrawal),
        Err(_) => Err(format!(
            "{origin} withdraws `{}`: not used",
            withdrawal.name
        )),
    }
}

/// The formulas of `package` embedded in FERRO.
fn embedded(package: &str) -> Vec<Formula> {
    // Reading them all takes 2 ms, at each start.
    let quoted = format!("\"{package}\"");
    OFFICIAL
        .iter()
        .filter(|(_, text)| text.contains(&quoted))
        .filter_map(|(file, text)| ferro_formula::parse(text, file).ok())
        .filter(|formula| formula.package.name == package)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATES: &str = "created = \"2026-12-23\"\nexpires = \"2027-02-06\"\n";

    fn header(rest: &str) -> (String, Vec<u8>) {
        let text = format!("kind = \"ferro-catalog\"\nschema = 1\nversion = 41201\n{rest}");
        (HEADER.to_owned(), text.into_bytes())
    }

    /// A registry made up: what the official one has is not the matter here, and any of it
    /// may be withdrawn one day.
    const EMBEDDED: [(&str, &str); 5] = [
        ("bat", "0.27.0"),
        ("fd", "10.5.2"),
        ("jq", "1.8.2"),
        ("just", "1.61.0"),
        ("xh", "0.26.3"),
    ];

    fn text_of(name: &str) -> String {
        let (_, version) = EMBEDDED.iter().find(|(known, _)| *known == name).unwrap();
        let url = format!("https://example.org/{name}.tar.gz");
        ferro_testkit::tool_formula(name, version, &url, &"a".repeat(64), &[])
    }

    fn embedded(name: &str) -> Vec<Formula> {
        let known = EMBEDDED.iter().any(|(known, _)| *known == name);
        let text = known.then(|| text_of(name)).into_iter();
        text.map(|t| ferro_formula::parse(&t, name).unwrap())
            .collect()
    }

    fn contents(catalog: &Catalog) -> (Vec<Formula>, Vec<Withdrawal>, Vec<Unreadable>) {
        catalog.contents_over(embedded)
    }

    #[test]
    fn what_is_embedded_is_found_by_its_name() {
        let (file, text) = OFFICIAL.first().unwrap();
        let name = ferro_formula::parse(text, file).unwrap().package.name;
        let found = super::embedded(&name);
        assert!(!found.is_empty() && found.iter().all(|f| f.package.name == name));
        assert!(super::embedded("no-such-package").is_empty());
    }

    /// The embedded formula of `name`, changed.
    fn formula(name: &str, file: &str, change: impl Fn(String) -> String) -> (String, Vec<u8>) {
        let text = change(text_of(name)).into_bytes();
        (format!("formulas/{name}/{file}"), text)
    }

    fn catalog(files: Vec<(String, Vec<u8>)>) -> Result<Catalog, CatalogError> {
        let mut all = vec![header(DATES)];
        all.extend(files);
        Catalog::read(all)
    }

    #[test]
    fn a_catalog_of_a_later_ferro_is_read_as_far_as_it_can_be() {
        let as_it_is = |text: String| text;
        let mut files = vec![
            formula("jq", "jq.toml", |t| t.replace("1.8.2", "1.9.0")),
            // A field that a later FERRO gave a meaning to: not guessed.
            formula("fd", "fd.toml", |t| {
                t.replace("[install]", "[install]\nshared = true")
            }),
            formula("bat", "bat-0.27.0.toml", as_it_is),
            formula("bat", "bat-9.0.0.toml", |t| {
                t.replace("schema = 1", "schema = 2")
            }),
            ("formulas/new/new.toml".to_owned(), b"schema = 3".to_vec()),
            ("formulas/jq/1.7.0.later".to_owned(), b"?".to_vec()),
            ("later/file".to_owned(), vec![0xff]),
            // What is only to be known keeps nobody from the formulas.
            ("formulas/PROJECTS.health".to_owned(), vec![0xff, 0xfe]),
        ];
        files.push(("./formulas/xh/xh.toml".to_owned(), vec![0xff]));
        let mut all = vec![header(&format!("{DATES}later = true\n"))];
        all.extend(files);
        let read = Catalog::read(all).unwrap();
        assert_eq!(read.header.version, 41201);

        let (formulas, _, unreadable) = contents(&read);
        let versions: Vec<_> = formulas
            .iter()
            .map(|f| (f.package.name.as_str(), f.package.version.as_str()))
            .collect();
        let embedded = |name: &str| embedded(name)[0].package.version.clone();
        assert_eq!(
            versions,
            [
                ("bat", "0.27.0"),
                ("fd", embedded("fd").as_str()),
                ("jq", "1.9.0"),
                ("xh", embedded("xh").as_str()),
            ]
        );
        let left: Vec<_> = unreadable
            .iter()
            .map(|u| (u.package.as_str(), u.used.clone()))
            .collect();
        assert_eq!(
            left,
            [
                ("bat", Some("0.27.0".to_owned())),
                ("fd", Some(embedded("fd"))),
                ("new", None),
                ("xh", Some(embedded("xh"))),
            ]
        );
        assert!(unreadable[1].problem.contains("shared"), "{unreadable:?}");
    }

    /// The embedded one may be the one that was withdrawn, as dangerous.
    #[test]
    fn a_withdrawn_version_does_not_come_back_from_the_embedded_catalog() {
        let later = |name: &str| {
            formula(name, &format!("{name}.toml"), |t| {
                t.replace("schema = 1", "schema = 2")
            })
        };
        let files = vec![
            later("jq"),
            ("formulas/jq/1.8.2.withdrawn".into(), b"?".to_vec()),
            later("bat"),
            ("formulas/fd/all.withdrawn".into(), b"?".to_vec()),
        ];
        let (formulas, _, unreadable) = contents(&catalog(files).unwrap());
        let names: Vec<_> = formulas.iter().map(|f| f.package.name.as_str()).collect();
        assert_eq!(names, ["bat"]);
        let jq = unreadable.iter().find(|u| u.package == "jq").unwrap();
        assert_eq!(jq.used, None);
    }

    /// Its place says which package a formula is of, as in a registry that delegates.
    #[test]
    fn a_formula_of_another_package_is_left_out() {
        let as_it_is = |text: String| text;
        let (_, text) = formula("jq", "jq.toml", as_it_is);
        let files = vec![
            formula("jq", "jq.toml", as_it_is),
            ("formulas/just/jq.toml".into(), text),
        ];
        let (formulas, _, unreadable) = contents(&catalog(files).unwrap());
        let names: Vec<_> = formulas.iter().map(|f| f.package.name.as_str()).collect();
        assert_eq!(names, ["jq", "just"], "the embedded one of `just` is used");
        assert_eq!(unreadable.len(), 1);
        assert!(unreadable[0].problem.contains("is the formula of `jq`"));
    }

    #[test]
    fn a_catalog_withdraws_versions_even_embedded_ones() {
        let as_it_is = |text: String| text;
        let withdrawal = |name: &str, version: &str| {
            format!(
                "schema = 1\nname = \"{name}\"\nversion = \"{version}\"\ndate = \"2026-12-23\"\nseverity = \"broken\"\nreason = \"it fails\"\n"
            )
            .into_bytes()
        };
        let there = embedded("fd")[0].package.version.clone();
        let files = vec![
            formula("jq", "jq.toml", as_it_is),
            formula("xh", "xh.toml", as_it_is),
            // Not readable: the one embedded would be used, and it is withdrawn.
            formula("fd", "fd.toml", |t| t.replace("schema = 1", "schema = 2")),
            (
                format!("formulas/fd/{there}.withdrawn"),
                withdrawal("fd", &there),
            ),
            // Not in its place: nothing is withdrawn.
            (
                "formulas/jq/all.withdrawn".to_owned(),
                withdrawal("xh", "*"),
            ),
        ];
        let (formulas, withdrawals, unreadable) = contents(&catalog(files).unwrap());
        let names: Vec<_> = formulas.iter().map(|f| f.package.name.as_str()).collect();
        assert_eq!(names, ["jq", "xh"]);
        assert_eq!(withdrawals.len(), 1);
        assert!(unreadable[1].problem.contains("withdraws `xh`: not used"));
        // Withdrawn, the embedded one is not said to be used in the place of the other.
        assert_eq!(
            (&*unreadable[0].package, &unreadable[0].used),
            ("fd", &None)
        );
    }

    #[test]
    fn what_is_not_a_catalog_is_refused() {
        let jq = || formula("jq", "jq.toml", |t| t);
        let refused = |files: Vec<(String, Vec<u8>)>| Catalog::read(files).unwrap_err().to_string();
        // The archive of the binary, a registry, an empty one.
        let binary = vec![
            ("ferro".to_owned(), vec![0x7f]),
            ("LICENSE".to_owned(), vec![]),
        ];
        assert!(refused(binary).contains("no catalog.toml"));
        assert!(refused(vec![jq()]).contains("no catalog.toml"));
        assert!(refused(vec![header(DATES)]).contains("no formula"));
        assert!(catalog(vec![jq()]).is_ok());

        let text = |text: &str| (HEADER.to_owned(), text.as_bytes().to_vec());
        let other = "kind = \"other\"\nschema = 1\n";
        assert!(refused(vec![text(other), jq()]).contains("a `other`"));
        let negative = format!("kind = \"ferro-catalog\"\nschema = 1\nversion = -1\n{DATES}");
        assert!(refused(vec![text(&negative), jq()]).contains("catalog.toml"));
        for dates in [
            "created = \"2026-12-23\"\nexpires = \"never\"\n",
            "created = \"2026-12-23\\u001b\"\nexpires = \"2027-01-01\"\n",
            "created = \"2026-12-23\"\n",
        ] {
            assert!(Catalog::read(vec![header(dates), jq()]).is_err(), "{dates}");
        }
        // Another schema: whatever else it holds.
        let newer = "kind = \"ferro-catalog\"\nschema = 2\nversion = \"4.2\"\n";
        assert!(matches!(
            Catalog::read(vec![text(newer), jq()]),
            Err(CatalogError::NeedsNewer(2))
        ));
    }

    #[test]
    fn a_catalog_expires_on_the_day_it_says() {
        let read = catalog(vec![formula("jq", "jq.toml", |t| t)]).unwrap();
        let day = parse_date("2027-02-06").unwrap();
        assert!(!read.header.expired(day - 1));
        assert!(read.header.expired(day));
    }
}
