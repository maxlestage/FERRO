//! The official catalog as it is published between two versions of FERRO: an archive
//! signed by FERRO's CI, which holds `catalog.toml` and `formulas/<package>/*.toml`.
//! Whether it can be trusted is not decided here: this reads what a trusted one says.
//!
//! It may come from a later FERRO. Its header ignores what it does not know, and says
//! with `schema` when it cannot be read as before; a formula that this FERRO cannot read
//! is left out, that one alone.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ferro_model::{Formula, format_date, parse_date};
use serde::{Deserialize, Serialize};

use crate::OFFICIAL;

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
    /// The packages with a version that was withdrawn (`formulas/<package>/*.withdrawn`,
    /// which only a later FERRO reads). It can be the one embedded.
    withdrawn: BTreeSet<String>,
}

/// A formula of the published catalog that this FERRO cannot read.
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
        let mut withdrawn = BTreeSet::new();
        for (name, content) in files {
            let name = name.strip_prefix("./").unwrap_or(&name);
            let parts: Vec<&str> = name.split('/').collect();
            match parts.as_slice() {
                [HEADER] => header = Some(content),
                ["formulas", package, file] if file.ends_with(".toml") => {
                    let formulas = packages.entry((*package).to_owned()).or_default();
                    formulas.push(((*file).to_owned(), content));
                }
                ["formulas", package, file] if file.ends_with(".withdrawn") => {
                    withdrawn.insert((*package).to_owned());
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
        })
    }

    /// Its formulas, and those that this FERRO cannot read. A package none of whose
    /// formulas can be read has the ones embedded in FERRO, unless a version of it was
    /// withdrawn.
    pub fn formulas(&self) -> (Vec<Formula>, Vec<Unreadable>) {
        let mut formulas = Vec::new();
        let mut unreadable = Vec::new();
        for (package, files) in &self.packages {
            let mut problems = Vec::new();
            let mut readable = Vec::new();
            for (file, content) in files {
                match read_formula(package, file, content) {
                    Ok(formula) => readable.push(formula),
                    Err(problem) => problems.push(problem),
                }
            }
            if readable.is_empty() && !self.withdrawn.contains(package) {
                readable = embedded(package);
            }
            let version = |formula: &Formula| {
                ferro_model::parse_version(&formula.package.version)
                    .ok()
                    .map(|version| (version, formula.package.version.clone()))
            };
            let used = readable.iter().filter_map(version).max();
            unreadable.extend(problems.into_iter().map(|problem| Unreadable {
                package: package.clone(),
                used: used.as_ref().map(|(_, text)| text.clone()),
                problem,
            }));
            formulas.extend(readable);
        }
        (formulas, unreadable)
    }
}

/// One formula, found in the directory of `package`. All that a formula of the catalog
/// must satisfy to be used is checked here, and only here.
fn read_formula(package: &str, file: &str, content: &[u8]) -> Result<Formula, String> {
    let origin = format!("official/{package}/{file}");
    let text = std::str::from_utf8(content).map_err(|e| format!("{origin}: {e}"))?;
    let formula = ferro_formula::parse(text, &origin).map_err(|e| e.to_string())?;
    match crate::in_its_place(Path::new(&origin), &formula) {
        Ok(()) => Ok(formula),
        Err(_) => Err(format!(
            "{origin} is the formula of `{}`: not used",
            formula.package.name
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

    /// The embedded formula of `name`, changed.
    fn formula(name: &str, file: &str, change: impl Fn(String) -> String) -> (String, Vec<u8>) {
        let (_, text) = OFFICIAL
            .iter()
            .find(|(file, _)| *file == format!("{name}.toml"))
            .unwrap();
        let text = change((*text).to_owned()).into_bytes();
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
        ];
        files.push(("./formulas/xh/xh.toml".to_owned(), vec![0xff]));
        let mut all = vec![header(&format!("{DATES}later = true\n"))];
        all.extend(files);
        let read = Catalog::read(all).unwrap();
        assert_eq!(read.header.version, 41201);

        let (formulas, unreadable) = read.formulas();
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
        let (formulas, unreadable) = catalog(files).unwrap().formulas();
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
        let (formulas, unreadable) = catalog(files).unwrap().formulas();
        let names: Vec<_> = formulas.iter().map(|f| f.package.name.as_str()).collect();
        assert_eq!(names, ["jq", "just"], "the embedded one of `just` is used");
        assert_eq!(unreadable.len(), 1);
        assert!(unreadable[0].problem.contains("is the formula of `jq`"));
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
