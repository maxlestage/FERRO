//! `INSTALL_RECEIPT.json`: what Homebrew writes in each package it installs. FERRO
//! writes the same, so that either can take over from the other. What is not known
//! here is kept as it was.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::elsewhere::{Source, Theirs};
use crate::{BrewError, BrewFormula, fs};

pub const FILE: &str = "INSTALL_RECEIPT.json";

/// The receipt of an installed package. Every field may be missing: its format
/// changed many times.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Receipt(Map<String, Value>);

/// How a package came to be here, for a new receipt.
#[derive(Clone, Debug, Default)]
pub struct Origin<'a> {
    /// The version of Homebrew the catalog comes from. Homebrew does not read the
    /// dependencies of a receipt without one.
    pub homebrew_version: &'a str,
    /// Asked for by name, not only needed by another package.
    pub on_request: bool,
    /// Seconds since 1970.
    pub time: i64,
    /// `arm64` or `x86_64`.
    pub arch: &'a str,
    pub dependencies: Vec<Need>,
    /// It is a package of another tap than Homebrew's own.
    pub theirs: Option<&'a Theirs>,
}

/// A package another one needs, as the catalog has it when that one is installed.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Need {
    pub name: String,
    /// With its revision.
    pub version: String,
    pub rebuild: u32,
    /// See [`BrewFormula::compatibility`].
    pub compatibility: u32,
    /// Its formula names it itself.
    pub direct: bool,
}

/// Whether each item of a list of dependencies says if it is declared directly.
pub(crate) fn tells_direct(items: Option<&Value>) -> bool {
    let mut items = items.and_then(Value::as_array).into_iter().flatten();
    items.all(|item| item.get("declared_directly").is_some())
}

/// The names in a list of dependencies, and whether each is known to be declared directly:
/// older lists have all that is needed, without telling.
pub(crate) fn needed(items: Option<&Value>) -> Vec<(String, bool)> {
    let items = items.and_then(Value::as_array).into_iter().flatten();
    items
        .filter_map(|item| {
            let name = item.as_str().or_else(|| item.get("full_name")?.as_str())?;
            let direct = item.get("declared_directly") == Some(&Value::Bool(true));
            Some((name.to_owned(), direct))
        })
        .collect()
}

/// Whether a receipt says that what it is about comes from no tap.
pub(crate) fn no_tap(receipt: &Map<String, Value>) -> bool {
    let source = receipt.get("source");
    source.is_some_and(|s| s.get("tap") == Some(&Value::Null))
        || receipt.get("tapped_from").is_some()
}

impl Receipt {
    /// The receipt of a keg; `None` when there is none, or when it cannot be read
    /// (said in the log).
    pub fn read(keg: &Path) -> Option<Receipt> {
        let path = keg.join(FILE);
        let text = std::fs::read_to_string(&path).ok()?;
        if text.trim().is_empty() {
            return None;
        }
        match serde_json::from_str(&text) {
            Ok(Value::Object(map)) => Some(Receipt(map)),
            Ok(_) => None,
            Err(error) => {
                tracing::warn!("{} cannot be read: {error}", path.display());
                None
            }
        }
    }

    /// The receipt of a package just put in place, as Homebrew writes it.
    pub fn poured(formula: &BrewFormula, origin: &Origin<'_>) -> Receipt {
        let mut map = Map::new();
        let (stable, _) = crate::version::split(&formula.version);
        let ours = origin.theirs.is_none();
        let bottle = (origin.theirs).is_none_or(|t| matches!(t.source, Source::Bottle { .. }));
        let path = origin.theirs.map(|theirs| theirs.file.place.as_str());
        let tap = origin
            .theirs
            .map_or("homebrew/core", |t| t.file.tap.as_str());
        let mut put = |key: &str, value: Value| {
            map.insert(key.to_owned(), value);
        };
        put("homebrew_version", json!(origin.homebrew_version));
        put("used_options", json!([]));
        put("unused_options", json!([]));
        put("built_as_bottle", json!(bottle));
        put("poured_from_bottle", json!(bottle));
        put("loaded_from_api", json!(ours));
        put("loaded_from_internal_api", json!(ours));
        put("installed_on_request", json!(origin.on_request));
        put("time", json!(origin.time));
        put("aliases", json!(formula.aliases));
        put("arch", json!(origin.arch));
        put(
            "source",
            json!({
                "spec": "stable",
                "versions": {
                    "stable": stable,
                    "head": null,
                    "version_scheme": formula.version_scheme,
                    "compatibility_version": match formula.compatibility {
                        0 => Value::Null,
                        n => json!(n),
                    },
                },
                "path": path,
                "tap": tap,
                "tap_git_head": null,
            }),
        );
        let dependencies: Vec<Value> = origin
            .dependencies
            .iter()
            .map(|need| {
                let (base, revision) = crate::version::split(&need.version);
                let mut item = json!({
                    "full_name": need.name,
                    "version": base,
                    "revision": revision,
                    "bottle_rebuild": need.rebuild,
                    "pkg_version": need.version,
                    "declared_directly": need.direct,
                });
                if need.compatibility > 0 {
                    item["compatibility_version"] = json!(need.compatibility);
                }
                item
            })
            .collect();
        put("runtime_dependencies", Value::Array(dependencies));
        Receipt(map)
    }

    pub fn write(&self, keg: &Path) -> Result<(), BrewError> {
        let mut text = serde_json::to_string_pretty(&Value::Object(self.0.clone()))
            .map_err(|e| BrewError::Catalog(e.to_string()))?;
        text.push('\n');
        fs::write_atomically(&keg.join(FILE), text.as_bytes())
    }

    fn string(&self, path: &[&str]) -> Option<&str> {
        let mut value = self.0.get(*path.first()?)?;
        for key in &path[1..] {
            value = value.get(key)?;
        }
        value.as_str().filter(|s| !s.is_empty())
    }

    /// Whether the user asked for it. A receipt that does not say so counts as yes,
    /// as for `brew bundle dump`: better kept than removed.
    pub fn on_request(&self) -> bool {
        self.0.get("installed_on_request") != Some(&Value::Bool(false))
    }

    pub fn set_on_request(&mut self, on_request: bool) {
        self.0
            .insert("installed_on_request".to_owned(), json!(on_request));
    }

    pub fn set_dependencies(&mut self, dependencies: Value) {
        self.0
            .insert("runtime_dependencies".to_owned(), dependencies);
    }

    pub fn poured_from_bottle(&self) -> bool {
        self.says("poured_from_bottle") == Some(true)
    }

    /// Yes or no, as it is written; `None` when the receipt does not say.
    pub fn says(&self, key: &str) -> Option<bool> {
        self.0.get(key)?.as_bool()
    }

    /// The commit of the development version it was compiled from.
    pub fn commit(&self) -> Option<&str> {
        self.string(&["source", "scm_revision"])
    }

    /// The options it was compiled with, which a bottle does not have.
    pub fn options(&self) -> Vec<String> {
        strings(self.0.get("used_options"))
    }

    /// The other names linked in `opt`, without what is not a name.
    pub fn aliases(&self) -> Vec<String> {
        strings(self.0.get("aliases"))
            .into_iter()
            .filter(|a| crate::valid_name(a))
            .collect()
    }

    /// The names of all it needs, as recorded when it was installed.
    pub fn dependencies(&self) -> Vec<String> {
        let needed = self.needed().unwrap_or_default().into_iter();
        // `user/repo/name`: installed as `name`.
        needed
            .filter_map(|(name, _)| name.rsplit('/').next().map(str::to_owned))
            .collect()
    }

    /// The same, with all that is said of each: a receipt that takes the place of this one
    /// says it again.
    pub fn needs(&self) -> Vec<Need> {
        let items = self.0.get("runtime_dependencies");
        let items = items.and_then(Value::as_array).into_iter().flatten();
        let number = |item: &Value, key: &str| {
            let number = item.get(key).and_then(Value::as_u64);
            number.and_then(|n| u32::try_from(n).ok()).unwrap_or(0)
        };
        items
            .filter_map(|item| {
                let text = |key| item.get(key).and_then(Value::as_str);
                let version = match text("pkg_version") {
                    Some(version) => version.to_owned(),
                    None => crate::version::join(
                        text("version").unwrap_or_default(),
                        number(item, "revision"),
                    ),
                };
                Some(Need {
                    name: item.as_str().or_else(|| text("full_name"))?.to_owned(),
                    version,
                    rebuild: number(item, "bottle_rebuild"),
                    compatibility: number(item, "compatibility_version"),
                    direct: item.get("declared_directly") == Some(&Value::Bool(true)),
                })
            })
            .collect()
    }

    /// Whether it tells them apart from the others.
    pub fn tells_direct(&self) -> bool {
        let needs = self.0.get("runtime_dependencies");
        needs.is_some_and(Value::is_array) && tells_direct(needs)
    }

    /// What it needs to run, under the full names it was written with, and whether its
    /// formula is known to name it itself: one it names otherwise (`openssl`) is not.
    /// `None` when it does not say.
    pub fn needed(&self) -> Option<Vec<(String, bool)>> {
        let items = self.0.get("runtime_dependencies")?;
        items.is_array().then(|| needed(Some(items)))
    }

    /// Whether its formula was a file. A receipt that says nothing of it is only old,
    /// or damaged.
    pub fn from_file(&self) -> bool {
        self.tap().is_none() && no_tap(&self.0)
    }

    /// Where its formula comes from, in lower case; `None`: from a file, or unsaid.
    pub fn tap(&self) -> Option<String> {
        let old = self
            .string(&["tapped_from"])
            .filter(|t| *t != "path or URL");
        old.or_else(|| self.string(&["source", "tap"])).map(|tap| {
            match tap.to_lowercase().as_str() {
                "mxcl/master" | "homebrew/homebrew" => "homebrew/core".to_owned(),
                tap => tap.to_owned(),
            }
        })
    }

    /// The file its formula was, when it was one.
    pub fn formula_file(&self) -> Option<&str> {
        self.string(&["source", "path"])
    }

    pub fn is_head(&self) -> bool {
        self.string(&["source", "spec"]) == Some("head")
    }

    pub fn version_scheme(&self) -> u32 {
        self.0
            .get("source")
            .and_then(|s| s.get("versions")?.get("version_scheme")?.as_u64())
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0)
    }

    /// See [`BrewFormula::compatibility`].
    pub fn compatibility(&self) -> u32 {
        self.0
            .get("source")
            .and_then(|s| s.get("versions")?.get("compatibility_version")?.as_u64())
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0)
    }

    /// The [`BrewFormula::compatibility`] of the package `name` when this one was
    /// installed. Homebrew notes it here, and not in the receipt of `name` itself.
    pub fn compatibility_of(&self, is: impl Fn(&str) -> bool) -> Option<u32> {
        let needs = self.0.get("runtime_dependencies")?.as_array()?;
        let need = needs.iter().find(|need| {
            need.get("full_name")
                .and_then(Value::as_str)
                .and_then(|full| full.rsplit('/').next())
                .is_some_and(&is)
        })?;
        u32::try_from(need.get("compatibility_version")?.as_u64()?).ok()
    }

    /// When it was installed, in seconds since 1970.
    pub fn time(&self) -> Option<i64> {
        self.0.get("time")?.as_i64()
    }

    pub fn arch(&self) -> Option<&str> {
        self.string(&["arch"])
    }

    pub fn as_value(&self) -> Value {
        Value::Object(self.0.clone())
    }
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;

    fn receipt(text: &str) -> Receipt {
        let dir = TempDir::new("receipt");
        std::fs::write(dir.path().join(FILE), text).unwrap();
        Receipt::read(dir.path()).unwrap()
    }

    #[test]
    fn receipts_of_every_age_are_read() {
        let new = receipt(
            r#"{"homebrew_version":"7.0.20","installed_on_request":false,"poured_from_bottle":true,
                "aliases":["openssl","../x"],"time":1700000000,"arch":"arm64","used_options":[],
                "runtime_dependencies":[{"full_name":"acme/tools/ca-certificates","version":"1"},"jq"],
                "source":{"spec":"stable","tap":"Homebrew/core","versions":{"version_scheme":1}}}"#,
        );
        assert!(!new.on_request() && new.poured_from_bottle() && !new.is_head());
        assert_eq!(new.aliases(), ["openssl"]);
        assert_eq!(new.dependencies(), ["ca-certificates", "jq"]);
        assert_eq!(new.tap().as_deref(), Some("homebrew/core"));
        assert_eq!((new.version_scheme(), new.time()), (1, Some(1_700_000_000)));

        let old =
            receipt(r#"{"used_options":["--with-x"],"tapped_from":"mxcl/master","HEAD":null}"#);
        assert!(old.on_request() && !old.poured_from_bottle());
        assert_eq!(old.options(), ["--with-x"]);
        assert_eq!(old.tap().as_deref(), Some("homebrew/core"));
        assert!(old.dependencies().is_empty());

        let dir = TempDir::new("receipt-none");
        assert_eq!(Receipt::read(dir.path()), None);
        for broken in ["", "{", "[]"] {
            std::fs::write(dir.path().join(FILE), broken).unwrap();
            assert_eq!(Receipt::read(dir.path()), None, "{broken}");
        }
    }

    #[test]
    fn what_a_package_needs_is_said_again_as_it_was() {
        let needs = |receipt: &Receipt| {
            let origin = Origin {
                homebrew_version: "7.0.1",
                on_request: true,
                time: 12,
                arch: "x86_64",
                dependencies: receipt.needs(),
                theirs: None,
            };
            Receipt::poured(&BrewFormula::default(), &origin).as_value()["runtime_dependencies"]
                .clone()
        };
        let written = receipt(
            r#"{"runtime_dependencies":[
                {"full_name":"oniguruma","version":"6.9.10","revision":2,"bottle_rebuild":1,
                 "pkg_version":"6.9.10_2","declared_directly":true,"compatibility_version":4},
                {"full_name":"pcre2","version":"10.47","revision":0,"bottle_rebuild":0,
                 "pkg_version":"10.47","declared_directly":false}]}"#,
        );
        let again = needs(&written);
        assert_eq!(again[0], written.as_value()["runtime_dependencies"][0]);
        assert_eq!(again[1]["pkg_version"], "10.47");
        assert_eq!(again[1]["declared_directly"], false);
        // Older ones say less.
        let old = receipt(
            r#"{"runtime_dependencies":[{"full_name":"a","version":"1","revision":3},"b",7]}"#,
        );
        let old: Vec<_> = old
            .needs()
            .into_iter()
            .map(|n| (n.name, n.version))
            .collect();
        let text = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(old, [text("a", "1_3"), text("b", "")]);
        assert!(receipt("{}").needs().is_empty());
    }

    #[test]
    fn a_new_receipt_says_what_homebrew_reads() {
        let formula = BrewFormula {
            name: "jq".into(),
            version: "1.8.2_1".into(),
            version_scheme: 1,
            compatibility: 3,
            aliases: vec!["j".into()],
            ..BrewFormula::default()
        };
        let written = Receipt::poured(
            &formula,
            &Origin {
                homebrew_version: "7.0.1",
                on_request: true,
                time: 12,
                arch: "x86_64",
                dependencies: vec![Need {
                    name: "oniguruma".into(),
                    version: "6.9.10_2".into(),
                    rebuild: 1,
                    compatibility: 4,
                    direct: true,
                }],
                theirs: None,
            },
        );
        let dir = TempDir::new("receipt-new");
        written.write(dir.path()).unwrap();
        let read = Receipt::read(dir.path()).unwrap();
        assert_eq!(read, written);
        let value = read.as_value();
        assert_eq!(value["homebrew_version"], "7.0.1");
        assert_eq!(value["source"]["versions"]["stable"], "1.8.2");
        assert_eq!(value["runtime_dependencies"][0]["revision"], 2);
        assert_eq!(value["runtime_dependencies"][0]["pkg_version"], "6.9.10_2");
        assert_eq!(value["runtime_dependencies"][0]["bottle_rebuild"], 1);
        assert_eq!(read.compatibility_of(|n| n == "oniguruma"), Some(4));
        assert_eq!(read.compatibility_of(|n| n == "other"), None);
        assert_eq!(read.tap().as_deref(), Some("homebrew/core"));
        assert!(read.on_request());
        assert_eq!((read.version_scheme(), read.compatibility()), (1, 3));
    }
}
