//! Homebrew's catalog, as it is published for one system (`internal/packages.<tag>`):
//! read once, when it is downloaded, into what FERRO needs. Conventions of this
//! format: a string starting with `:` is a symbol, one starting with `\` is escaped,
//! and what is empty, false or zero is left out.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::published::{self, Named, Published};
use crate::xcode::XCODE;
use crate::{BrewError, CaskEntry, Tag, tag, version};

/// Where the catalogs are.
pub const API: &str = "https://formulae.brew.sh/api";
/// Where the bottles of homebrew/core are.
pub const BOTTLES: &str = "https://ghcr.io/v2/homebrew/core";

/// The address of the signed catalog of `tag`.
pub fn catalog_url(base: &str, tag: &Tag) -> String {
    format!("{base}/internal/packages.{tag}.jws.json")
}

/// A precompiled package.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Bottle {
    pub sha256: String,
    /// `:any_skip_relocation` (no path inside), `:any` (paths, that can be changed)
    /// or the only `Cellar` it was made for.
    pub cellar: String,
    /// The system it was built on, when it is not the catalog's (`all`, an older
    /// macOS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

/// Why a formula is on its way out.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Retired {
    /// From this day on (`2026-12-31`), which may be to come.
    pub date: String,
    pub because: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
}

/// A formula of homebrew/core, for the system of its catalog.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BrewFormula {
    pub name: String,
    /// With its revision: `1.8.2_1`.
    pub version: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub version_scheme: u32,
    #[serde(skip_serializing_if = "is_zero")]
    pub rebuild: u32,
    /// As long as it is the same, programs built with an earlier version go on with
    /// this one. 0: Homebrew does not say.
    #[serde(skip_serializing_if = "is_zero")]
    pub compatibility: u32,
    pub description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub homepage: String,
    /// Where its sources are, and those of its next version: they say which project it
    /// is the package of.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub head: String,
    /// The vulnerabilities (`CVE-2026-1234`) its patches correct in this version.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub corrected: Vec<String>,
    /// The compilers it is built with, among those whose programs are also in a registry
    /// of their language: `go`, `rust`, `node`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub built_with: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bottle: Option<Bottle>,
    /// What it needs to run on this system, by name.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// Other versions Homebrew publishes under a name of their own (`node@24`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub versioned: Vec<String>,
    /// The commands it provides.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub executables: Vec<String>,
    /// Why it is not linked in the prefix, when it is not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keg_only: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub link_overwrite: Vec<String>,
    /// Formulas it cannot be linked with, and why.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<(String, String)>,
    /// What is done once it is in place, as published.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Value>,
    /// How it runs as a service, as published (see [`crate::service`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caveats: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<Retired>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<Retired>,
    /// It is for another system or processor.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub incompatible: bool,
    /// `default_prefix`: its bottle works only in Homebrew's own prefix;
    /// `clt_installed`: it needs Apple's Command Line Tools.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pour_only_if: Option<String>,
    /// It is finished by instructions in Ruby, which FERRO cannot follow: it is refused.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ruby_post_install: bool,
    /// The day of the last catalog for Intel Macs, when it is of that one: Homebrew compiles
    /// no other one for them (see [`crate::lastintel`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(number: &u32) -> bool {
    *number == 0
}

impl Retired {
    pub(crate) fn clean(&mut self) {
        self.because = shown(&self.because);
        self.replacement = self.replacement.as_deref().map(shown);
    }
}

impl BrewFormula {
    /// Takes off the texts that are shown what would command the terminal. An index or an
    /// entry that an earlier FERRO made can have them as they were published.
    pub fn clean(&mut self) {
        for text in [&mut self.description, &mut self.homepage] {
            *text = shown(text);
        }
        for text in [&mut self.license, &mut self.keg_only] {
            *text = text.as_deref().map(shown);
        }
        for (_, because) in &mut self.conflicts {
            *because = shown(because);
        }
        self.caveats = self.caveats.as_deref().map(ferro_security::printable_lines);
        for retired in [&mut self.deprecated, &mut self.disabled] {
            retired.iter_mut().for_each(Retired::clean);
        }
    }

    /// Where its bottle is, at `base` ([`BOTTLES`], or a mirror of it).
    pub fn bottle_url(&self, base: &str) -> Option<String> {
        let bottle = self.bottle.as_ref()?;
        let image = self.name.replace('@', "/").replace('+', "x");
        Some(format!("{base}/{image}/blobs/sha256:{}", bottle.sha256))
    }

    /// The same on a mirror that has the files by their names (`HOMEBREW_BOTTLE_DOMAIN`), for
    /// the system `tag` of the catalog.
    pub fn bottle_file(&self, base: &str, tag: &Tag) -> Option<String> {
        let bottle = self.bottle.as_ref()?;
        let tag = bottle.tag.as_deref().unwrap_or(tag.as_str());
        let rebuild = match self.rebuild {
            0 => String::new(),
            rebuild => format!(".{rebuild}"),
        };
        let file = format!(
            "{}-{}.{tag}.bottle{rebuild}.tar.gz",
            self.name, self.version
        );
        let file = file.replace('@', "%40").replace('+', "%2B");
        Some(format!("{base}/{file}"))
    }

    /// Whether Homebrew no longer serves it, on `today` (`2026-12-23`).
    pub fn is_disabled(&self, today: &str) -> bool {
        self.disabled
            .as_ref()
            .is_some_and(|d| d.date.as_str() <= today)
    }

    /// Whether Homebrew has a compiled package of it for this system that installs, on `today`.
    pub fn is_offered(&self, today: &str) -> bool {
        self.bottle.is_some()
            && !self.incompatible
            && !self.ruby_post_install
            && !self.is_disabled(today)
    }

    /// Whether it still installs but will not for long.
    pub fn is_deprecated(&self, today: &str) -> bool {
        !self.is_disabled(today)
            && match (&self.deprecated, &self.disabled) {
                (Some(deprecated), _) => deprecated.date.as_str() <= today,
                (None, disabled) => disabled.is_some(),
            }
    }
}

/// A catalog, read.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Catalog {
    pub generated_at: i64,
    /// The version of Homebrew that made it.
    pub homebrew_version: String,
    pub formulas: Vec<BrewFormula>,
    /// What else is said of each.
    pub published: BTreeMap<String, Published>,
    /// Another name of a formula, and its name.
    pub aliases: BTreeMap<String, String>,
    /// The former name of a formula, and its name now.
    pub renames: BTreeMap<String, String>,
    /// Formulas that became something else (`homebrew/cask`, `homebrew/cask/<name>`).
    pub migrations: BTreeMap<String, String>,
    pub casks: Vec<CaskEntry>,
    /// The former name of a cask, and its name now.
    pub cask_renames: BTreeMap<String, String>,
    /// Casks that became something else (`homebrew/core`, `homebrew/core/<name>`).
    pub cask_migrations: BTreeMap<String, String>,
    /// Formulas and casks that could not be read, and why.
    pub problems: Vec<String>,
    /// Their names: Homebrew publishes them all the same.
    pub unread: BTreeSet<String>,
    pub unread_casks: BTreeSet<String>,
}

#[derive(Deserialize)]
struct Raw {
    metadata: RawMetadata,
    formulae: Map<String, Value>,
    #[serde(default)]
    formula_aliases: BTreeMap<String, String>,
    #[serde(default)]
    formula_renames: BTreeMap<String, String>,
    formula_tap_git_head: Option<String>,
    #[serde(default)]
    formula_tap_migrations: BTreeMap<String, String>,
    #[serde(default)]
    casks: Map<String, Value>,
    #[serde(default)]
    cask_renames: BTreeMap<String, String>,
    #[serde(default)]
    cask_tap_migrations: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct RawMetadata {
    bottle_tag: String,
    #[serde(default)]
    generated_at: i64,
    #[serde(default)]
    homebrew_version: String,
}

/// A string of the format: whether it is a symbol, and its text.
pub(crate) fn decode(text: &str) -> (bool, &str) {
    match text.strip_prefix(':') {
        Some(symbol) => (true, symbol),
        None => (false, text.strip_prefix('\\').unwrap_or(text)),
    }
}

pub(crate) fn text(value: &Value) -> Option<String> {
    value.as_str().map(|s| decode(s).1.to_owned())
}

/// The most that is shown of what is written on one line: the longest is far from it.
const LONGEST: usize = 1_000;

/// A text that is only shown, on one line. Whoever writes a package chooses it, and no
/// terminal must obey it.
pub(crate) fn shown(text: &str) -> String {
    ferro_security::printable(text, LONGEST)
}

/// A list, or a single value as a list of one.
pub(crate) fn list(value: Option<&Value>) -> Vec<&Value> {
    match value {
        Some(Value::Array(items)) => items.iter().collect(),
        Some(value) => vec![value],
        None => Vec::new(),
    }
}

pub(crate) fn texts(value: Option<&Value>) -> Vec<String> {
    list(value).into_iter().filter_map(text).collect()
}

fn number(value: Option<&Value>) -> u32 {
    value
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0)
}

/// The address in the arguments of `url` (the others say how to get it).
fn address(arguments: Option<&Value>) -> String {
    let first = list(arguments).into_iter().next().and_then(text);
    first.unwrap_or_default()
}

/// The vulnerabilities patches say they correct.
fn corrected(patches: Option<&Value>) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for resolved in list(patches)
        .into_iter()
        .flat_map(|patch| list(patch.get("resolves")))
    {
        let kind = resolved.get("type").and_then(text);
        if let Some(id) = resolved.get("id").and_then(text)
            && kind.as_deref() == Some("security")
            && !found.contains(&id)
        {
            found.push(id);
        }
    }
    found
}

/// The languages among what a formula needs, to be built or to run.
fn built_with(dependencies: Option<&Value>) -> Vec<String> {
    let mut found = Vec::new();
    for (name, _) in list(dependencies).into_iter().filter_map(dependency) {
        let name = name.split('@').next().unwrap_or_default().to_owned();
        if ["go", "rust", "node"].contains(&name.as_str()) && !found.contains(&name) {
            found.push(name);
        }
    }
    found
}

/// A licence as people write it: `MIT`, `GPL-2.0-only AND (MIT OR Zlib)`.
fn license(value: &Value, nested: bool) -> Option<String> {
    match value {
        Value::String(text) => Some(match decode(text) {
            (true, symbol) => symbol.replace('_', " "),
            (false, text) => text.to_owned(),
        }),
        Value::Object(map) => {
            let (key, inner) = map.iter().next()?;
            let join = |word: &str| {
                let parts: Vec<String> = list(Some(inner))
                    .into_iter()
                    .filter_map(|v| license(v, true))
                    .collect();
                let text = parts.join(word);
                if nested && parts.len() > 1 {
                    format!("({text})")
                } else {
                    text
                }
            };
            match key.as_str() {
                ":all_of" => Some(join(" AND ")),
                ":any_of" | ":one_of" => Some(join(" OR ")),
                name => {
                    let exception = inner.get(":with").and_then(text);
                    Some(match exception {
                        Some(exception) => format!("{name} WITH {exception}"),
                        None => name.to_owned(),
                    })
                }
            }
        }
        _ => None,
    }
}

/// A dependency entry: its name, and whether it is needed to run. `None` for a
/// requirement (a system, a processor, Xcode), which is not a package.
fn dependency(entry: &Value) -> Option<(String, bool)> {
    let Named { name, tags } = declared(entry)?;
    let run = |tag: &String| !matches!(tag.as_str(), "build" | "test" | "optional");
    let run = tags.iter().all(run);
    Some((name, run))
}

/// The same, with its tags.
pub(crate) fn declared(entry: &Value) -> Option<Named> {
    match entry {
        Value::String(name) => match decode(name) {
            (true, _) => None,
            (false, name) => Some(Named {
                name: name.to_owned(),
                tags: Vec::new(),
            }),
        },
        Value::Object(map) => {
            // The name, then its kinds; other keys are bounds (`:since`).
            let (name, tags) = map.iter().find(|(key, _)| !key.starts_with(':'))?;
            Some(Named {
                name: decode(name).1.to_owned(),
                tags: texts(Some(tags)),
            })
        }
        _ => None,
    }
}

/// The libraries macOS comes with, needed as packages elsewhere: on Linux always,
/// on macOS when the bottle's macOS is older than the one that has them.
fn system_dependency(entry: &Value, tag: &Tag, built_on: Option<u32>) -> Option<String> {
    let parts = list(Some(entry));
    let (name, run) = parts.iter().find_map(|part| dependency(part))?;
    if !run {
        return None;
    }
    if tag.is_linux() {
        return Some(name);
    }
    let since = parts
        .iter()
        .find_map(|part| part.get(":since"))
        .and_then(text)
        .and_then(|name| tag::macos_major(&name))?;
    (built_on? < since).then_some(name)
}

pub(crate) fn retired(value: Option<&Value>) -> Option<Retired> {
    let value = value?;
    let field = |name: &str| value.get(name).and_then(text);
    Some(Retired {
        date: field(":date").unwrap_or_default(),
        because: reason(&field(":because").unwrap_or_default()),
        replacement: field(":replacement_formula").or_else(|| field(":replacement_cask")),
    })
}

/// What follows "it" in a sentence, for the reasons Homebrew has a word for; the others
/// are already written so.
fn reason(published: &str) -> String {
    match published {
        "" => "is no longer kept there",
        "checksum_mismatch" => "has a source that changed after its release",
        "deprecated_upstream" => "is deprecated by its authors",
        "discontinued" => "is discontinued",
        "does_not_build" => "does not build",
        "fails_gatekeeper_check" => "does not pass the security checks of macOS (Gatekeeper)",
        "moved_to_mas" => "is now only on the Mac App Store",
        "no_license" => "has no license",
        "no_longer_available" => "is no longer available",
        "no_longer_meets_criteria" => "no longer meets the criteria of Homebrew",
        "repo_archived" => "has an archived source repository",
        "repo_removed" => "has no source repository any more",
        "unmaintained" => "is no longer maintained",
        "unreachable" => "can no longer be reached",
        "unsupported" => "is no longer supported by its authors",
        "versioned_formula" => "is an old version",
        other => {
            let other = other.strip_prefix("the package ").unwrap_or(other);
            if other.contains(' ') {
                return other.to_owned();
            }
            return other.replace('_', " ");
        }
    }
    .to_owned()
}

/// Why the other versions of a formula (`node@22`) are not linked.
pub(crate) const VERSIONED: &str = "it is an alternate version of another formula";

const OF_MACOS: [&str; 2] = [
    "macOS provides it already",
    "macOS provides similar software",
];

/// What kind of reason keeps a formula from being linked by default.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KegOnly {
    /// Another version of a formula, that links when it is asked to.
    Version,
    /// macOS has it.
    OfMacos,
    Other,
}

/// That of a reason of [`BrewFormula::keg_only`].
pub fn keg_only_kind(reason: &str) -> KegOnly {
    let is = |known: &str| reason.starts_with(known);
    match reason {
        _ if is(VERSIONED) => KegOnly::Version,
        _ if OF_MACOS.into_iter().any(is) => KegOnly::OfMacos,
        _ => KegOnly::Other,
    }
}

/// Why a formula is not linked on this system: some are only because macOS has
/// them already.
fn keg_only(value: Option<&Value>, tag: &Tag) -> Option<String> {
    let args = list(value);
    let (symbol, reason) = decode(args.first()?.as_str()?);
    let explanation = args.get(1).and_then(|v| text(v));
    let reason = match (symbol, reason) {
        (true, "provided_by_macos" | "shadowed_by_macos") if tag.is_linux() => return None,
        (true, "provided_by_macos") => OF_MACOS[0].to_owned(),
        (true, "shadowed_by_macos") => OF_MACOS[1].to_owned(),
        (true, "versioned_formula") => VERSIONED.to_owned(),
        (true, other) => other.replace('_', " "),
        (false, text) => text.trim().to_owned(),
    };
    Some(match explanation {
        Some(explanation) => format!("{reason}: {}", explanation.trim()),
        None => reason,
    })
}

const SERVICE: [&str; 4] = [
    "service_run_args",
    "service_run_kwargs",
    "service_name_args",
    "service_args",
];

/// Reads a formula as the catalog of `tag` has it.
pub(crate) fn formula(name: &str, raw: &Value, tag: &Tag) -> Result<BrewFormula, String> {
    let get = |field: &str| raw.get(field);
    let string = |field: &str| get(field).and_then(text);
    let stable = string("stable_version").ok_or("no version")?;
    if !crate::valid_version(&stable) {
        return Err(format!("`{stable}` cannot be a version"));
    }
    let bottle = match string("bottle_checksum") {
        Some(sha256) => {
            if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(format!("`{sha256}` is not a SHA-256"));
            }
            Some(Bottle {
                sha256: sha256.to_ascii_lowercase(),
                cellar: get("bottle_cellar")
                    .and_then(Value::as_str)
                    .unwrap_or(":any_skip_relocation")
                    .to_owned(),
                tag: string("bottle_tag"),
            })
        }
        None => None,
    };
    let built_on = bottle
        .as_ref()
        .and_then(|b| b.tag.as_deref())
        .and_then(|t| tag::macos_major(t.strip_prefix("arm64_").unwrap_or(t)))
        .or_else(|| tag.macos());
    let mut dependencies: Vec<String> = Vec::new();
    let direct = list(get("stable_dependencies"))
        .into_iter()
        .filter_map(dependency)
        .filter(|(_, run)| *run)
        .map(|(name, _)| name);
    let system = list(get("stable_uses_from_macos"))
        .into_iter()
        .filter_map(|entry| system_dependency(entry, tag, built_on));
    for dependency in direct.chain(system) {
        if dependency != name && !dependencies.contains(&dependency) {
            dependencies.push(dependency);
        }
    }
    let mut service = Map::new();
    for field in SERVICE {
        if let Some(value) = get(field) {
            service.insert(field.to_owned(), value.clone());
        }
    }
    let xcode = || {
        let all = list(get("stable_dependencies")).into_iter();
        let mut all = all.filter_map(published::requirement);
        let (_, version) = all.find(|(need, _)| need.name == "xcode" && need.runs())?;
        Some(format!("{XCODE} {}", version.unwrap_or_default()))
    };
    let mut formula = BrewFormula {
        name: name.to_owned(),
        version: version::join(&stable, number(get("revision"))),
        version_scheme: number(get("version_scheme")),
        rebuild: number(get("bottle_rebuild")),
        compatibility: number(get("compatibility_version")),
        description: string("desc").unwrap_or_default(),
        homepage: string("homepage").unwrap_or_default(),
        source: address(get("stable_url_args")),
        head: address(get("head_url_args")),
        corrected: corrected(get("stable_patches")),
        built_with: built_with(get("stable_dependencies")),
        license: get("license").and_then(|v| license(v, false)),
        bottle,
        dependencies,
        aliases: texts(get("aliases")),
        versioned: texts(get("versioned_formulae")),
        executables: texts(get("executables")),
        keg_only: keg_only(get("keg_only_args"), tag),
        link_overwrite: texts(get("link_overwrite_paths")),
        conflicts: list(get("conflicts"))
            .into_iter()
            .filter_map(|entry| {
                let parts = list(Some(entry));
                let because = parts
                    .get(1)
                    .and_then(|v| v.get(":because"))
                    .and_then(text)
                    .unwrap_or_default();
                Some((text(parts.first()?)?, because))
            })
            .collect(),
        steps: list(get("post_install_steps"))
            .into_iter()
            .cloned()
            .collect(),
        service: (!service.is_empty()).then_some(Value::Object(service)),
        caveats: string("caveats"),
        deprecated: retired(get("deprecate_args")),
        disabled: retired(get("disable_args")),
        incompatible: get("incompatible") == Some(&Value::Bool(true)),
        pour_only_if: get("pour_bottle_args")
            .and_then(|v| match v {
                Value::Object(map) => map.get(":only_if").and_then(text),
                other => text(other),
            })
            .or_else(xcode),
        ruby_post_install: get("post_install_defined") == Some(&Value::Bool(true)),
        last: None,
    };
    formula.clean();
    Ok(formula)
}

impl Catalog {
    /// Reads the payload of a catalog, which must be the one of `tag`.
    pub fn read(payload: &str, tag: &Tag) -> Result<Catalog, BrewError> {
        let raw: Raw = serde_json::from_str(payload)
            .map_err(|e| BrewError::Catalog(format!("it cannot be read: {e}")))?;
        if raw.metadata.bottle_tag != tag.as_str() {
            return Err(BrewError::Catalog(format!(
                "it is for {}, not for this system ({tag})",
                raw.metadata.bottle_tag
            )));
        }
        let mut catalog = Catalog {
            generated_at: raw.metadata.generated_at,
            homebrew_version: raw.metadata.homebrew_version,
            aliases: raw.formula_aliases,
            renames: raw.formula_renames,
            migrations: raw.formula_tap_migrations,
            cask_renames: raw.cask_renames,
            cask_migrations: raw.cask_tap_migrations,
            ..Catalog::default()
        };
        for (name, value) in &raw.formulae {
            // One formula that cannot be read does not cost the others.
            let read = if crate::valid_name(name) {
                formula(name, value, tag)
            } else {
                Err("this name cannot be a package's".to_owned())
            };
            match read {
                Ok(formula) => {
                    let mut published = Published::of(value);
                    published.at(raw.formula_tap_git_head.as_deref());
                    catalog.published.insert(name.clone(), published);
                    catalog.formulas.push(formula);
                }
                Err(problem) => {
                    catalog.problems.push(format!("{name}: {problem}"));
                    catalog.unread.insert(name.clone());
                }
            }
        }
        // The names of dependencies, by their real name.
        let aliases = &catalog.aliases;
        for formula in &mut catalog.formulas {
            let name = formula.name.clone();
            let mut resolved: Vec<String> = Vec::new();
            for dependency in std::mem::take(&mut formula.dependencies) {
                let dependency = aliases.get(&dependency).cloned().unwrap_or(dependency);
                if dependency != name && !resolved.contains(&dependency) {
                    resolved.push(dependency);
                }
            }
            formula.dependencies = resolved;
        }
        catalog.read_casks(&raw.casks);
        Ok(catalog)
    }

    fn read_casks(&mut self, casks: &Map<String, Value>) {
        let mut former: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (old, token) in &self.cask_renames {
            former.entry(token).or_default().push(old.clone());
        }
        let mut ignored = BTreeSet::new();
        for (token, value) in casks {
            let read = CaskEntry::read(token, value, |field| {
                ignored.insert(field.to_owned());
            });
            match read {
                Ok(mut cask) => {
                    cask.old_tokens = former.remove(token.as_str()).unwrap_or_default();
                    self.casks.push(cask);
                }
                Err(problem) => {
                    self.problems.push(format!("{token}: {problem}"));
                    self.unread_casks.insert(token.clone());
                }
            }
        }
        // Said once, not for each of them: it is not enough to do without any cask.
        self.problems.extend(ignored.into_iter().map(|field| {
            format!("casks have a field `{field}`, which this version of FERRO does not know")
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINUX: &str = include_str!("../tests/fixtures/packages.x86_64_linux.json");
    const MAC: &str = include_str!("../tests/fixtures/packages.arm64_tahoe.json");

    fn tags() -> (Tag, Tag) {
        use ferro_model::{Arch, Os, Platform};
        (
            Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap(),
            Tag::of(Platform::new(Os::Macos, Arch::Aarch64), Some("26.0")).unwrap(),
        )
    }

    fn get<'a>(catalog: &'a Catalog, name: &str) -> &'a BrewFormula {
        catalog.formulas.iter().find(|f| f.name == name).unwrap()
    }

    #[test]
    fn a_formula_says_where_its_sources_are_and_what_its_patches_correct() {
        let raw = serde_json::json!({
            "stable_version": "1.11.1",
            "stable_url_args": ["https://libssh2.org/download/libssh2-1.11.1.tar.gz"],
            "head_url_args": ["https://github.com/libssh2/libssh2.git", { ":branch": "master" }],
            "stable_patches": [
                { "url": "https://example.com/a.patch", "resolves": [
                    { "type": "security", "id": "CVE-2025-15661" },
                    { "type": "defect", "id": "https://example.com/issues/1" },
                ]},
                { "data": "…", "resolves": { "type": "security", "id": "CVE-2025-15661" } },
                { "file": "b.patch" },
            ],
        });
        let read = formula("libssh2", &raw, &tags().0).unwrap();
        assert_eq!(
            read.source,
            "https://libssh2.org/download/libssh2-1.11.1.tar.gz"
        );
        assert_eq!(read.head, "https://github.com/libssh2/libssh2.git");
        assert_eq!(read.corrected, ["CVE-2025-15661"]);
        let raw = serde_json::json!({ "stable_version": "1" });
        let read = formula("tool", &raw, &tags().0).unwrap();
        assert!(read.source.is_empty() && read.corrected.is_empty());
    }

    #[test]
    fn a_catalog_is_read_for_its_system() {
        let (linux, mac) = tags();
        let catalog = Catalog::read(LINUX, &linux).unwrap();
        assert!(catalog.problems.is_empty(), "{:?}", catalog.problems);
        assert!(
            Catalog::read(LINUX, &mac)
                .unwrap_err()
                .to_string()
                .contains("x86_64_linux")
        );

        // Where it was made from is said with each.
        let made = LINUX.replacen('{', r#"{"formula_tap_git_head": "c0ffee","#, 1);
        let made = Catalog::read(&made, &linux).unwrap();
        let mut wanted = catalog.published["curl"].clone();
        assert_ne!(made.published["curl"], wanted);
        wanted.at(Some("c0ffee"));
        assert_eq!(made.published["curl"], wanted);

        // What macOS provides is a dependency on Linux only; what is needed to build
        // or to test never is.
        let jq = get(&catalog, "curl");
        assert_eq!(jq.version, "8.24.0");
        for needed in ["krb5", "openldap", "openssl@4", "zlib-ng-compat"] {
            assert!(jq.dependencies.iter().any(|d| d == needed), "{needed}");
        }
        assert!(!jq.dependencies.iter().any(|d| d == "pkgconf"));
        let on_mac = Catalog::read(MAC, &mac).unwrap();
        let curl = get(&on_mac, "curl");
        assert!(!curl.dependencies.iter().any(|d| d == "krb5"));
        // Kept aside on macOS, which has its own, and linked on Linux.
        assert!(
            curl.keg_only
                .as_deref()
                .unwrap()
                .contains("macOS provides it")
        );
        assert_eq!(jq.keg_only, None);
        assert!(get(&catalog, "postgresql@18").keg_only.is_some());

        // `python` is an alias: the dependency is on the real name.
        let glib = get(&catalog, "glib");
        assert!(
            glib.dependencies.iter().any(|d| d.starts_with("python@3.")),
            "{glib:?}"
        );
        assert!(!glib.dependencies.iter().any(|d| d == "python"));
        assert_eq!(
            get(&catalog, "gcc").license.as_deref(),
            Some("GPL-3.0-or-later WITH GCC-exception-3.1")
        );
        assert_eq!(get(&catalog, "glibc").version, "2.39_2");
        assert_eq!(
            get(&catalog, "glibc").license.as_deref(),
            Some("GPL-2.0-or-later AND LGPL-2.1-or-later")
        );
        let ssl = get(&catalog, "openssl@4");
        assert_eq!(
            ssl.bottle_url(BOTTLES).unwrap(),
            format!(
                "{BOTTLES}/openssl/4/blobs/sha256:{}",
                ssl.bottle.as_ref().unwrap().sha256
            )
        );
        assert_eq!(ssl.dependencies, ["ca-certificates"]);
        assert_eq!(
            get(&catalog, "bazel").pour_only_if.as_deref(),
            Some("default_prefix")
        );
        assert_eq!(get(&catalog, "bazel").conflicts[0].0, "bazelisk");
        assert_eq!(
            get(&catalog, "ca-certificates")
                .bottle
                .as_ref()
                .unwrap()
                .tag
                .as_deref(),
            Some("all")
        );
    }

    #[test]
    fn no_text_of_the_catalog_commands_the_terminal() {
        let raw = serde_json::json!({
            "stable_version": "1",
            "desc": "A \u{1b}[2Jtool\nof\u{202e} ours",
            "homepage": "https://example.com/\u{7}",
            "caveats": "First:\n\tone \u{1b}]0;x\u{7}\r\nthen\u{202e} two",
            "deprecate_args": { ":date": "2026-01-01", ":because": "is \u{1b}[31mold" },
            "conflicts": [["other", { ":because": "both\u{1b}c have it" }]],
        });
        let read = formula("tool", &raw, &tags().0).unwrap();
        assert_eq!(read.description, "A [2Jtool of ours");
        assert_eq!(read.homepage, "https://example.com/");
        assert_eq!(read.caveats.unwrap(), "First:\n\tone ]0;x\nthen two");
        assert_eq!(read.deprecated.unwrap().because, "is [31mold");
        assert_eq!(read.conflicts[0].1, "both c have it");
    }

    #[test]
    fn the_language_of_a_program_is_that_of_what_builds_it() {
        let needs = serde_json::json!([{ "go@1.25": ":build" }, { "rust": [":build", ":test"] },
                                       { ":linux": null }, "go", "openssl@4"]);
        assert_eq!(built_with(Some(&needs)), ["go", "rust"]);
        assert!(built_with(None).is_empty());
    }

    #[test]
    fn a_retirement_counts_from_its_day() {
        let retired = |date: &str| {
            Some(Retired {
                date: date.to_owned(),
                because: "unmaintained".to_owned(),
                replacement: None,
            })
        };
        let formula = BrewFormula {
            deprecated: retired("2026-06-01"),
            disabled: retired("2027-06-01"),
            ..BrewFormula::default()
        };
        assert!(!formula.is_deprecated("2026-05-31"));
        assert!(formula.is_deprecated("2026-06-01") && !formula.is_disabled("2026-06-01"));
        assert!(formula.is_disabled("2027-06-01") && !formula.is_deprecated("2027-06-01"));
    }
}
