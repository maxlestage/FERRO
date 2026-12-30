//! What the catalog says of how a package is made, as it is published: nothing FERRO acts on,
//! only what `brew deps --include-build` and `brew info --json` are asked for.

use std::io::{self, Read};

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use serde_json::{Map, Value, json};

use crate::api::{BrewFormula, declared, list, text, texts};
use crate::xcode::XCODE;
use crate::{Tag, tag};

/// More than any of them takes.
const LARGEST: u64 = 16 << 20;

/// The fields that are kept as they are.
const FIELDS: [&str; 14] = [
    "stable_url_args",
    "stable_checksum",
    "stable_dependencies",
    "stable_uses_from_macos",
    "stable_patches",
    "head_url_args",
    "head_dependencies",
    "head_uses_from_macos",
    "keg_only_args",
    "deprecate_args",
    "disable_args",
    "local_patch_checksums",
    "no_autobump_args",
    "ruby_source_checksum",
];

/// These fields of a formula.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Published(Map<String, Value>);

/// A package that another one names.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Named {
    /// As it is written there: it can be another name of the package.
    pub name: String,
    /// `build`, `test`, `optional`, `recommended`, `no_linkage`…; without any of the first four,
    /// it is needed to run.
    pub tags: Vec<String>,
}

impl Named {
    pub fn is(&self, tag: &str) -> bool {
        self.tags.iter().any(|one| one == tag)
    }

    /// To run, and not only to compile or to test.
    pub fn runs(&self) -> bool {
        !["build", "test", "optional", "recommended"]
            .iter()
            .any(|tag| self.is(tag))
    }
}

/// A symbol as Homebrew writes it in JSON: without its colon.
fn plain(value: &Value) -> Value {
    match value {
        Value::String(word) => word.strip_prefix(':').unwrap_or(word).into(),
        Value::Array(all) => all.iter().map(plain).collect(),
        Value::Object(map) => {
            let of = |(key, value): (&String, &Value)| {
                (
                    key.strip_prefix(':').unwrap_or(key).to_owned(),
                    plain(value),
                )
            };
            Value::Object(map.iter().map(of).collect())
        }
        other => other.clone(),
    }
}

/// A requirement, with the version it asks for, which is among its tags too. `None`: `entry` is
/// a package.
pub(crate) fn requirement(entry: &Value) -> Option<(Named, Option<String>)> {
    let (name, tags) = match entry {
        Value::String(name) => (name, Vec::new()),
        Value::Object(map) => map
            .iter()
            .next()
            .map(|(name, tags)| (name, texts(Some(tags))))?,
        _ => return None,
    };
    let name = name.strip_prefix(':')?.to_owned();
    let version = match &*name {
        "macos" | "maximum_macos" => tags.iter().find(|tag| tag::macos_major(tag).is_some()),
        "xcode" => tags
            .first()
            .filter(|tag| tag.starts_with(|c: char| c.is_ascii_digit())),
        "arch" => tags.first(),
        _ => None,
    };
    let version = version.cloned();
    Some((Named { name, tags }, version))
}

impl Published {
    /// Of a formula as the catalog has it.
    pub fn of(raw: &Value) -> Published {
        let kept = FIELDS
            .iter()
            .filter_map(|&field| Some((field.to_owned(), raw.get(field)?.clone())));
        Published(kept.collect())
    }

    /// The commit of Homebrew's list of packages that this was made from.
    pub(crate) fn at(&mut self, commit: Option<&str>) {
        if let Some(commit) = commit {
            self.0.insert("tap_git_head".to_owned(), commit.into());
        }
    }

    /// As the index has it: compressed, most commands never read it.
    pub(crate) fn packed(&self) -> io::Result<Vec<u8>> {
        let mut packed = DeflateEncoder::new(Vec::new(), Compression::default());
        serde_json::to_writer(&mut packed, &self.0)?;
        packed.finish()
    }

    pub(crate) fn unpacked(data: &[u8]) -> Option<Published> {
        let whole = DeflateDecoder::new(data).take(LARGEST);
        serde_json::from_reader(whole).ok().map(Published)
    }

    /// What it needs that is no package: a system, a processor, Xcode.
    fn requirements(&self) -> Vec<Value> {
        let mut all: Vec<(Named, Option<String>, Vec<&str>)> = Vec::new();
        for spec in ["stable", "head"] {
            if spec == "head" && self.said("head_url_args").is_none() {
                continue;
            }
            for entry in list(self.said(&format!("{spec}_dependencies"))) {
                let Some((mut need, version)) = requirement(entry) else {
                    continue;
                };
                need.tags.retain(|tag| Some(tag) != version.as_ref());
                let version = version.map(|version| match tag::macos_major(&version) {
                    Some(major) => major.to_string(),
                    None => version,
                });
                match all.iter_mut().find(|one| one.0 == need && one.1 == version) {
                    Some((_, _, specs)) => specs.push(spec),
                    None => all.push((need, version, vec![spec])),
                }
            }
        }
        let said = all.into_iter().map(|(need, version, specs)| {
            json!({
                "name": need.name,
                "cask": null,
                "download": null,
                "version": version,
                "contexts": need.tags,
                "specs": specs,
            })
        });
        said.collect()
    }

    fn said(&self, field: &str) -> Option<&Value> {
        self.0.get(field)
    }

    /// What `formula`, which this is of, names itself, to run, to be compiled and to be tested,
    /// on the system `tag`.
    pub fn names(&self, formula: &BrewFormula, tag: &Tag) -> Vec<Named> {
        let direct = list(self.said("stable_dependencies")).into_iter();
        let direct = direct.filter_map(declared);
        let built_on = formula
            .bottle
            .as_ref()
            .and_then(|bottle| bottle.tag.as_deref());
        let built_on = built_on.and_then(|on| {
            let on = on.strip_prefix("arm64_").unwrap_or(on);
            tag::macos_major(on)
        });
        let built_on = built_on.or_else(|| tag.macos());
        let system = list(self.said("stable_uses_from_macos")).into_iter();
        let system = system.filter_map(|entry| {
            let parts = list(Some(entry));
            let named = parts.iter().find_map(|part| declared(part))?;
            let since = parts.iter().find_map(|part| part.get(":since"));
            let since = since
                .and_then(text)
                .and_then(|name| tag::macos_major(&name));
            // macOS has it, unless the package is for one that has it not yet.
            let lacks = tag.is_linux() || since.zip(built_on).is_some_and(|(s, on)| on < s);
            lacks.then_some(named)
        });
        direct.chain(system).collect()
    }

    /// `build_dependencies`, `dependencies`… of `brew info --json`, for `stable` or `head`.
    fn needs(&self, of: &str) -> Value {
        let direct = list(self.said(&format!("{of}_dependencies"))).into_iter();
        let direct: Vec<Named> = direct.filter_map(declared).collect();
        let only = |wanted: &dyn Fn(&Named) -> bool| {
            let mut names: Vec<&str> = Vec::new();
            for one in direct.iter().filter(|one| wanted(one)) {
                if !names.contains(&&*one.name) {
                    names.push(&one.name);
                }
            }
            json!(names)
        };
        let system = list(self.said(&format!("{of}_uses_from_macos"))).into_iter();
        let system = system.filter_map(|entry| {
            let parts = list(Some(entry));
            let named = parts.iter().find_map(|part| declared(part))?;
            let since = parts.iter().find_map(|part| part.get(":since"));
            let bounds = since.map_or_else(|| json!({}), |s| json!({ "since": plain(s) }));
            let named = match named.tags.as_slice() {
                [] => json!(named.name),
                [one] => json!({ named.name: one }),
                several => json!({ named.name: several }),
            };
            Some((named, bounds))
        });
        let (system, bounds): (Vec<Value>, Vec<Value>) = system.unzip();
        json!({
            "build_dependencies": only(&|one| one.is("build")),
            "dependencies": only(&Named::runs),
            "test_dependencies": only(&|one| one.is("test")),
            "recommended_dependencies": only(&|one| one.is("recommended")),
            "optional_dependencies": only(&|one| one.is("optional")),
            "no_linkage_dependencies": only(&|one| one.is("no_linkage")),
            "uses_from_macos": system,
            "uses_from_macos_bounds": bounds,
        })
    }

    /// Adds to what is `said` of `formula` the fields that `brew info --json` has and that nothing
    /// else gives: a program that reads them may want each of them there. Its bottle is at
    /// `base`, for the system `tag`.
    pub fn add_to(
        &self,
        formula: &BrewFormula,
        said: &mut Map<String, Value>,
        base: &str,
        tag: &Tag,
    ) {
        if !self.0.is_empty() {
            let (stable, head) = (self.needs("stable"), self.needs("head"));
            if self.said("head_url_args").is_some() && head != stable {
                said.insert("head_dependencies".to_owned(), head);
            }
            let Value::Object(stable) = stable else {
                return;
            };
            said.extend(stable);
        }
        let mut add = |name: &str, value: Value| {
            said.insert(name.to_owned(), value);
        };
        let address = |field: &str| {
            let args = list(self.said(field));
            let url = args.first().and_then(|url| text(url));
            let options = args.get(1).map_or(Value::Null, |options| plain(options));
            url.map(|url| (url, options))
        };
        let (mut urls, mut has_head) = (Map::new(), false);
        if let Some((url, options)) = address("stable_url_args") {
            let stable = json!({
                "url": url,
                "tag": options["tag"],
                "revision": options["revision"],
                "using": options["using"],
                "checksum": self.said("stable_checksum"),
            });
            urls.insert("stable".to_owned(), stable);
        }
        if let Some((url, options)) = address("head_url_args") {
            let head =
                json!({ "url": url, "branch": options["branch"], "using": options["using"] });
            urls.insert("head".to_owned(), head);
            has_head = true;
        }
        add("urls", Value::Object(urls));
        if has_head && let Some(versions) = said.get_mut("versions") {
            versions["head"] = "HEAD".into();
        }
        let mut add = |name: &str, value: Value| {
            said.insert(name.to_owned(), value);
        };
        let bottle = formula.bottle.as_ref().zip(formula.bottle_url(base));
        let bottle = bottle.map(|(bottle, url)| {
            let system = bottle.tag.as_deref().unwrap_or(tag.as_str());
            json!({ "stable": {
                "rebuild": formula.rebuild,
                "root_url": base,
                "files": { system: {
                    "cellar": bottle.cellar,
                    "url": url,
                    "sha256": bottle.sha256,
                } },
            } })
        });
        add("bottle", bottle.unwrap_or_else(|| json!({})));
        let or = |field: &str, otherwise: Value| self.said(field).cloned().unwrap_or(otherwise);
        let mut patches = or("stable_patches", json!([]));
        for patch in patches.as_array_mut().into_iter().flatten() {
            if let Some(patch) = patch.as_object_mut() {
                patch.remove("type");
            }
        }
        add("patches", patches);
        add("requirements", self.requirements().into());
        add(
            "local_patch_checksums",
            or("local_patch_checksums", json!({})),
        );
        let compatibility = (formula.compatibility != 0).then_some(formula.compatibility);
        add("compatibility_version", json!(compatibility));
        let still = self
            .said("no_autobump_args")
            .and_then(|v| v.get(":because"));
        add("autobump", still.is_none().into());
        add("no_autobump_message", still.map_or(Value::Null, plain));
        add("skip_livecheck", false.into());
        let only_if = formula.pour_only_if.as_deref();
        let only_if = only_if.filter(|what| !what.starts_with(XCODE));
        add("pour_bottle_only_if", json!(only_if));
        // As it is written, on Linux too, where it is linked all the same.
        let reasons = list(self.said("keg_only_args"));
        if let Some(reason) = reasons.first().and_then(|reason| reason.as_str()) {
            let explanation = reasons.get(1).and_then(|v| text(v)).unwrap_or_default();
            let why = json!({ "reason": reason, "explanation": explanation });
            add("keg_only_reason", why);
        }
        for (state, noun, field) in [
            ("deprecated", "deprecation", "deprecate_args"),
            ("disabled", "disable", "disable_args"),
        ] {
            let args = self.said(field).map(plain);
            let of = |name: &str| args.as_ref().map_or(Value::Null, |args| args[name].clone());
            let all = args.as_ref().map(|_| {
                json!({
                    "date": of("date"),
                    "because": of("because"),
                    "replacement_formula": of("replacement_formula"),
                    "replacement_cask": of("replacement_cask"),
                })
            });
            let known = all.is_some();
            said.insert(field.to_owned(), json!(all));
            said.insert(format!("{noun}_replacement_cask"), Value::Null);
            if !known {
                continue;
            }
            // It says why once the day has come.
            let now = said[state] == true;
            for name in ["because", "replacement_formula", "replacement_cask"] {
                let value = if now { of(name) } else { Value::Null };
                let name = name.replace("because", "reason");
                said.insert(format!("{noun}_{name}"), value);
            }
        }
        let mut add = |name: &str, value: Value| {
            said.insert(name.to_owned(), value);
        };
        add("post_install_steps", json!(formula.steps));
        add("post_install_defined", formula.ruby_post_install.into());
        add(
            "service",
            formula.service.as_ref().map_or(Value::Null, service),
        );
        add("tap_git_head", json!(self.said("tap_git_head")));
        let shelf = match formula.name.starts_with("lib") {
            true => "lib",
            false => formula.name.get(..1).unwrap_or_default(),
        };
        let checksum = self.said("ruby_source_checksum");
        let path = checksum.map(|_| format!("Formula/{shelf}/{}.rb", formula.name));
        add("ruby_source_path", json!(path));
        let checksum = checksum.map_or_else(|| json!({}), |sha256| json!({ "sha256": sha256 }));
        add("ruby_source_checksum", checksum);
    }
}

/// How it runs, by the names its description has.
fn service(published: &Value) -> Value {
    let mut said = Map::new();
    let run = list(published.get("service_run_args"));
    if let Some(run) = run.first() {
        said.insert("run".to_owned(), (*run).clone());
    }
    if let Some(Value::Object(by_system)) = published.get("service_run_kwargs").map(plain) {
        said.insert("run".to_owned(), Value::Object(by_system));
    }
    if let Some(Value::Object(names)) = published.get("service_name_args").map(plain) {
        said.insert("name".to_owned(), Value::Object(names));
    }
    for one in list(published.get("service_args")) {
        if let [name, value] = list(Some(one)).as_slice()
            && let Some(name) = name.as_str()
        {
            said.insert(name.trim_start_matches(':').to_owned(), plain(value));
        }
    }
    Value::Object(said)
}

#[cfg(test)]
mod tests {
    use ferro_model::{Arch, Os, Platform};

    use super::*;
    use crate::Bottle;

    fn raw() -> Value {
        json!({
            "stable_url_args": ["https://example.com/a.git", { ":tag": "v1", ":revision": "abc" }],
            "stable_dependencies": [
                "zlib",
                { "cmake": ":build" },
                { "python": [":build", ":test"] },
                { "docs": ":optional" },
                { "certs": ":no_linkage" },
                { ":xcode": ["15.3", ":build"] },
                { ":macos": [":ventura"] },
            ],
            "stable_uses_from_macos": [
                [{ "flex": ":build" }],
                ["expat", { ":since": ":sequoia" }],
            ],
            "stable_patches": [{ "type": "backport", "strip": "p1" }],
            "head_url_args": ["https://example.com/a.git", { ":branch": "main" }],
            "head_dependencies": [{ "autoconf": ":build" }, { ":macos": [":ventura"] }],
            "keg_only_args": [":versioned_formula"],
            "deprecate_args": { ":date": "2026-01-01", ":because": ":unmaintained" },
            "disable_args": {
                ":date": "2999-01-01", ":because": "is gone", ":replacement_formula": "b",
            },
            "ruby_source_checksum": "f00d",
            "desc": "not one of these",
        })
    }

    fn formula(built_on: Option<&str>) -> BrewFormula {
        BrewFormula {
            name: "libone".into(),
            version: "1".into(),
            bottle: Some(Bottle {
                sha256: "0".repeat(64),
                cellar: ":any".into(),
                tag: built_on.map(str::to_owned),
            }),
            ..BrewFormula::default()
        }
    }

    #[test]
    fn what_a_package_names_depends_on_the_system() {
        let published = Published::of(&raw());
        let linux = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
        let mac = Tag::of(Platform::new(Os::Macos, Arch::Aarch64), Some("26")).unwrap();
        let names = |tag: &Tag, built_on: Option<&str>| {
            let all = published.names(&formula(built_on), tag).into_iter();
            all.map(|one| one.name).collect::<Vec<_>>()
        };
        let own = ["zlib", "cmake", "python", "docs", "certs"];
        assert_eq!(names(&linux, None), [&own[..], &["flex", "expat"]].concat());
        assert_eq!(names(&mac, None), own);
        // Made for a macOS that has it not yet.
        assert_eq!(
            names(&mac, Some("arm64_sonoma")),
            [&own[..], &["expat"]].concat()
        );
        let all = published.names(&formula(None), &mac);
        let run = all
            .iter()
            .filter(|one| one.runs())
            .map(|one| one.name.as_str());
        assert_eq!(run.collect::<Vec<_>>(), ["zlib", "certs"]);
    }

    #[test]
    fn it_is_said_with_the_fields_of_homebrew() {
        let mut published = Published::of(&raw());
        published.at(Some("c0ffee"));
        let kept = Published::unpacked(&published.packed().unwrap()).unwrap();
        assert_eq!(kept, published);
        assert_eq!(Published::unpacked(b"nothing"), None);

        let tag = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
        let mut said = Map::new();
        said.insert("deprecated".into(), true.into());
        said.insert("disabled".into(), false.into());
        said.insert("versions".into(), json!({ "head": null }));
        kept.add_to(&formula(None), &mut said, "https://b.example", &tag);
        let said = Value::Object(said);
        for (field, wanted) in [
            ("/build_dependencies", json!(["cmake", "python"])),
            ("/dependencies", json!(["zlib", "certs"])),
            ("/test_dependencies", json!(["python"])),
            ("/optional_dependencies", json!(["docs"])),
            ("/no_linkage_dependencies", json!(["certs"])),
            ("/uses_from_macos", json!([{ "flex": "build" }, "expat"])),
            (
                "/requirements",
                json!([
                    { "name": "xcode", "cask": null, "download": null, "version": "15.3",
                      "contexts": ["build"], "specs": ["stable"] },
                    { "name": "macos", "cask": null, "download": null, "version": "13",
                      "contexts": [], "specs": ["stable", "head"] },
                ]),
            ),
            (
                "/uses_from_macos_bounds",
                json!([{}, { "since": "sequoia" }]),
            ),
            ("/head_dependencies/build_dependencies", json!(["autoconf"])),
            ("/versions/head", json!("HEAD")),
            ("/urls/stable/tag", json!("v1")),
            ("/urls/stable/checksum", json!(null)),
            ("/urls/head/branch", json!("main")),
            ("/bottle/stable/files/x86_64_linux/cellar", json!(":any")),
            ("/patches", json!([{ "strip": "p1" }])),
            ("/keg_only_reason/reason", json!(":versioned_formula")),
            ("/deprecation_reason", json!("unmaintained")),
            ("/deprecate_args/date", json!("2026-01-01")),
            // Its day is to come.
            ("/disable_reason", json!(null)),
            ("/disable_replacement_formula", json!(null)),
            ("/disable_args/replacement_formula", json!("b")),
            ("/ruby_source_path", json!("Formula/lib/libone.rb")),
            ("/tap_git_head", json!("c0ffee")),
            ("/ruby_source_checksum/sha256", json!("f00d")),
            ("/service", json!(null)),
        ] {
            assert_eq!(said.pointer(field), Some(&wanted), "{field}");
        }
        // From a catalog without any of it, or from another source, each field is there too.
        let mut bare = Map::new();
        Published::default().add_to(&formula(None), &mut bare, "https://b.example", &tag);
        for field in ["urls", "patches", "autobump", "service", "deprecate_args"] {
            assert!(bare.contains_key(field), "{field}");
        }
    }

    #[test]
    fn a_service_is_said_by_its_own_words() {
        let said = service(&json!({
            "service_run_args": [["$HOMEBREW_PREFIX/bin/one", "--now"]],
            "service_args": [[":keep_alive", { ":always": true }], [":run_type", ":immediate"]],
        }));
        assert_eq!(
            said,
            json!({
                "run": ["$HOMEBREW_PREFIX/bin/one", "--now"],
                "keep_alive": { "always": true },
                "run_type": "immediate",
            })
        );
    }
}
