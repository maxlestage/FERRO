//! The casks of Homebrew: applications, fonts and commands made by their vendors. Here
//! they are read from the catalog of a system, and FERRO decides which it can install.
//!
//! What a cask puts on the machine is kept as Homebrew writes it in its receipts
//! (`{"app":["Foo.app"]}`), with its placeholders (`$APPDIR`, `$HOMEBREW_PREFIX`,
//! `{{version}}`): where things go is known only when it is installed.

mod consent;

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::api::{self, Retired, decode, text, texts};
use crate::caskroom::is_of_the_system;
use crate::fs::normalize;
use crate::steps::decoded;
use crate::{
    BrewError, CaskLookup, Index, Prefix, leaving, survey, tag, valid_name, valid_version,
};
pub use consent::{Consent, consent, removal};

/// How a cask is downloaded, beyond its address.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UrlSpecs {
    /// `:fake` and `:browser` (a browser's), `:curl`, or the text to send.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub referer: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub cookies: BTreeMap<String, String>,
    /// The form to send.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub data: BTreeMap<String, String>,
    /// How, when the address does not say it: `post`, `git`, `svn`…
    #[serde(skip_serializing_if = "Option::is_none")]
    pub using: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// The only directory of the repository that is needed: sources are in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only_path: Option<String>,
}

/// The systems and the packages a cask needs.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DependsOn {
    /// It is for macOS only.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub macos: bool,
    /// Major versions of macOS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minimum_macos: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub maximum_macos: Option<u32>,
    /// When it is not empty, no other version will do.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exact_macos: Vec<u32>,
    /// It is for Linux only.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub linux: bool,
    /// `arm64` or `intel`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub formulas: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub casks: Vec<String>,
}

/// What Homebrew says of the downloaded file, when it cannot be guessed.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Container {
    /// The archive inside the archive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nested: Option<String>,
    /// `naked` (not an archive), `dmg`, `zip`.
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

/// What differs in a cask for the users of some languages.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LanguageVariation {
    /// As macOS names them: `fr`, `zh-TW`, `CN`.
    pub languages: Vec<String>,
    /// For those who speak none of the others.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
    /// The fields that change, as published.
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub overrides: Map<String, Value>,
}

/// A cask of homebrew/cask, for the system of its catalog.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CaskEntry {
    pub token: String,
    /// `latest` when its vendor publishes only one, without a number. Empty when there
    /// is none for this system.
    pub version: String,
    /// For people: `Visual Studio Code`.
    pub names: Vec<String>,
    pub description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub homepage: String,
    /// Empty when there is none for this system.
    pub urls: Vec<String>,
    pub url_specs: UrlSpecs,
    /// `None` when Homebrew publishes none (`:no_check`): the file changes without
    /// notice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// What it puts on the machine and what removes it, in the order it is done.
    pub artifacts: Vec<Value>,
    pub depends_on: DependsOn,
    /// The casks it cannot be installed with.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container: Option<Container>,
    /// Files to rename once it is unpacked: from (which can be a pattern), to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rename: Vec<(String, String)>,
    /// The application updates itself: its version here says little.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub auto_updates: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caveats: Option<String>,
    /// It is made for Intel processors: a Mac with an Apple one needs Rosetta.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rosetta: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<Retired>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<Retired>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<LanguageVariation>,
    /// The names it had.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub old_tokens: Vec<String>,
    /// It is for another system, version of macOS or processor.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub incompatible: bool,
    /// What it asks for that this FERRO does not know: it is not installed without.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<String>,
}

/// An artifact of the catalog (`[":app", ["Foo.app"], {":target": "Bar.app"}]`) as
/// Homebrew writes it everywhere else (`{"app": ["Foo.app", {"target": "Bar.app"}]}`).
fn artifact(raw: &Value) -> Result<Value, String> {
    let mut parts = raw.as_array().into_iter().flatten();
    let stanza = parts
        .next()
        .and_then(text)
        .ok_or("an artifact is unnamed")?;
    let mut args = Vec::new();
    for part in parts {
        match part {
            Value::Array(items) => args.extend(items.iter().map(decoded)),
            Value::Object(_) => {
                let mut options = decoded(part);
                // The catalog leaves out what is empty; Homebrew writes these two.
                if stanza == "generate_completions_from_executable"
                    && let Some(options) = options.as_object_mut()
                {
                    for option in ["base_name", "shell_parameter_format"] {
                        options.entry(option).or_insert(Value::Null);
                    }
                }
                args.push(options);
            }
            // Instructions in Ruby, which are not published.
            Value::String(block) if block == ":empty_block" => {
                return Ok(Value::Object(Map::from_iter([(stanza, Value::Null)])));
            }
            _ => return Err(format!("its artifact `{stanza}` cannot be read")),
        }
    }
    Ok(Value::Object(Map::from_iter([(stanza, args.into())])))
}

/// Strings by name; anything else than an object is nothing.
fn pairs(value: &Value) -> BTreeMap<String, String> {
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| Some((decode(key).1.to_owned(), text(value)?)))
        .collect()
}

impl CaskEntry {
    /// Reads a cask of the catalog. The fields this FERRO does not know are given to
    /// `ignored`.
    pub(crate) fn read(
        token: &str,
        raw: &Value,
        mut ignored: impl FnMut(&str),
    ) -> Result<CaskEntry, String> {
        if !valid_name(token) {
            return Err("this name cannot be a cask's".to_owned());
        }
        let mut entry = CaskEntry {
            token: token.to_owned(),
            ..CaskEntry::default()
        };
        let fields = raw.as_object().ok_or("it is not described")?;
        for (field, value) in fields {
            if !entry.set(field, value)? {
                ignored(field);
            }
        }
        // As Homebrew does: without one of them, it is not for this system.
        if entry.version.is_empty() || entry.urls.is_empty() || !fields.contains_key("sha256") {
            entry.incompatible = true;
        }
        // What will be read when it is installed can be read.
        for language in &entry.languages {
            let mut localised = entry.clone();
            for (field, value) in &language.overrides {
                if !localised.set(field, value)? {
                    ignored(field);
                }
            }
        }
        entry.clean();
        Ok(entry)
    }

    /// Takes off the texts that are shown what would command the terminal, as
    /// [`BrewFormula::clean`](crate::BrewFormula::clean).
    pub fn clean(&mut self) {
        let lines = [&mut self.description, &mut self.homepage];
        for text in lines.into_iter().chain(&mut self.names) {
            *text = api::shown(text);
        }
        self.caveats = self.caveats.as_deref().map(ferro_security::printable_lines);
        for retired in [&mut self.deprecated, &mut self.disabled] {
            retired.iter_mut().for_each(api::Retired::clean);
        }
    }

    /// Takes a field of the catalog; `false` when this FERRO does not know it.
    fn set(&mut self, field: &str, value: &Value) -> Result<bool, String> {
        let string = || text(value).unwrap_or_default();
        match field {
            "version" => {
                self.version = string();
                if !valid_version(&self.version) {
                    return Err(format!("`{}` cannot be a version", self.version));
                }
            }
            "sha256" => {
                self.sha256 = match value.as_str() {
                    Some(":no_check") => None,
                    Some(sum) if sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()) => {
                        Some(sum.to_ascii_lowercase())
                    }
                    _ => return Err(format!("{value} is not a SHA-256")),
                }
            }
            "names" => self.names = texts(Some(value)),
            "desc" => self.description = string(),
            "homepage" => self.homepage = string(),
            "url_args" => self.urls = texts(Some(value)),
            "url_kwargs" => self.set_url_specs(value),
            "raw_artifacts" => {
                let items = value.as_array().ok_or("its artifacts cannot be read")?;
                self.artifacts = items.iter().map(artifact).collect::<Result<_, _>>()?;
            }
            "depends_on_args" => self.set_depends_on(value),
            "conflicts_with_args" => {
                for (kind, names) in value.as_object().into_iter().flatten() {
                    match kind.as_str() {
                        ":cask" => self.conflicts = texts(Some(names)),
                        other => self.unknown(format!("a conflict with a `{}`", decode(other).1)),
                    }
                }
            }
            "container_args" => {
                let mut container = Container::default();
                for (key, value) in value.as_object().into_iter().flatten() {
                    match key.as_str() {
                        ":nested" => container.nested = text(value),
                        ":type" => container.kind = text(value),
                        other => self.unknown(format!("a container's `{}`", decode(other).1)),
                    }
                }
                self.container = Some(container);
            }
            "renames" => {
                self.rename = Vec::new();
                for rename in value.as_array().into_iter().flatten() {
                    let [from, to] = <[String; 2]>::try_from(texts(Some(rename)))
                        .map_err(|_| "a file it renames cannot be read")?;
                    self.rename.push((from, to));
                }
            }
            "auto_updates" => self.auto_updates = value == &Value::Bool(true),
            "raw_caveats" => self.caveats = text(value),
            "caveats_rosetta" => self.rosetta = value == &Value::Bool(true),
            "deprecate_args" => self.deprecated = api::retired(Some(value)),
            "disable_args" => self.disabled = api::retired(Some(value)),
            "incompatible" => self.incompatible = value == &Value::Bool(true),
            "language_variations" => {
                self.languages = value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|variation| LanguageVariation {
                        languages: texts(variation.get(":languages")),
                        default: variation.get(":default") == Some(&Value::Bool(true)),
                        overrides: variation
                            .get(":overrides")
                            .and_then(Value::as_object)
                            .cloned()
                            .unwrap_or_default(),
                    })
                    .collect();
            }
            // The languages of the variations again, and what is of use only to those
            // who maintain the catalog.
            "languages"
            | "no_autobump_message"
            | "ruby_source_checksum"
            | "ruby_source_path"
            | "tap_string" => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn unknown(&mut self, what: String) {
        if !self.unknown.contains(&what) {
            self.unknown.push(what);
        }
    }

    fn set_url_specs(&mut self, value: &Value) {
        let mut specs = UrlSpecs::default();
        for (key, value) in value.as_object().into_iter().flatten() {
            match decode(key).1 {
                // Here `:fake` is not the same thing as `fake`.
                "user_agent" => {
                    specs.user_agent = value.as_str().map(|agent| match decode(agent) {
                        (true, _) => agent.to_owned(),
                        (false, agent) => agent.to_owned(),
                    });
                }
                "referer" => specs.referer = text(value),
                "header" | "headers" => specs.headers = texts(Some(value)),
                "cookies" => specs.cookies = pairs(value),
                "data" => specs.data = pairs(value),
                "using" => specs.using = text(value),
                "branch" => specs.branch = text(value),
                "tag" => specs.tag = text(value),
                "revision" => specs.revision = text(value),
                "only_path" => specs.only_path = text(value),
                // Homebrew no longer looks at it.
                "verified" => {}
                other => self.unknown(format!("a download's `{other}`")),
            }
        }
        self.url_specs = specs;
    }

    fn set_depends_on(&mut self, value: &Value) {
        let mut needs = DependsOn::default();
        for (key, value) in value.as_object().into_iter().flatten() {
            let named = texts(Some(value));
            match decode(key).1 {
                kind @ ("macos" | "maximum_macos") => {
                    needs.macos = true;
                    if named == ["any"] {
                        continue;
                    }
                    let mut versions = Vec::new();
                    for name in &named {
                        match tag::macos_major(name) {
                            Some(version) => versions.push(version),
                            None => self.unknown(format!("macOS `{name}`")),
                        }
                    }
                    if kind == "maximum_macos" {
                        needs.maximum_macos = versions.first().copied();
                    } else if value.is_array() {
                        needs.exact_macos = versions;
                    } else {
                        needs.minimum_macos = versions.first().copied();
                    }
                }
                "linux" => needs.linux = true,
                "arch" => {
                    needs.arch = text(value);
                    if !matches!(needs.arch.as_deref(), Some("arm64" | "intel")) {
                        self.unknown(format!("the processor {value}"));
                    }
                }
                "formula" => needs.formulas = named,
                "cask" => needs.casks = named,
                other => self.unknown(format!("a dependency on `{other}`")),
            }
        }
        self.depends_on = needs;
    }

    /// This cask for a user who speaks `languages`, the preferred one first, named as
    /// macOS does (`fr-FR`). What it installs can differ: it is the one [`refusal`] is to
    /// judge.
    pub fn localised(&self, languages: &[String]) -> Result<CaskEntry, BrewError> {
        let variation = self.spoken(languages);
        let mut localised = self.clone();
        for (field, value) in variation.iter().flat_map(|v| &v.overrides) {
            localised.set(field, value).map_err(|problem| {
                BrewError::Index(format!("{}, in its language: {problem}", self.token))
            })?;
        }
        localised.clean();
        Ok(localised)
    }

    /// The language it has for these, best first; `None`: there is only one of it.
    pub fn language(&self, languages: &[String]) -> Option<&str> {
        let names = &self.spoken(languages)?.languages;
        names.first().map(String::as_str)
    }

    fn spoken(&self, languages: &[String]) -> Option<&LanguageVariation> {
        languages
            .iter()
            .filter_map(|language| Locale::parse(language))
            .find_map(|locale| {
                let group = |matches: fn(&Locale<'_>, &Locale<'_>) -> bool| {
                    self.languages.iter().find(|variation| {
                        let mut names = variation.languages.iter();
                        names.any(|name| Locale::parse(name).is_some_and(|l| matches(&locale, &l)))
                    })
                };
                group(|own, other| own == other).or_else(|| group(|own, other| own.includes(other)))
            })
            .or_else(|| self.languages.iter().find(|variation| variation.default))
    }

    /// Whether Homebrew no longer serves it, on `today` (`2026-12-23`).
    pub fn is_disabled(&self, today: &str) -> bool {
        self.disabled
            .as_ref()
            .is_some_and(|d| d.date.as_str() <= today)
    }

    /// Whether it still installs but will not for long.
    pub fn is_deprecated(&self, today: &str) -> bool {
        !self.is_disabled(today)
            && match (&self.deprecated, &self.disabled) {
                (Some(deprecated), _) => deprecated.date.as_str() <= today,
                (None, disabled) => disabled.is_some(),
            }
    }

    /// Its artifacts, by name: `app`, and what is written of it.
    pub fn stanzas(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.artifacts
            .iter()
            .filter_map(Value::as_object)
            .flatten()
            .map(|(stanza, args)| (stanza.as_str(), args))
    }

    /// The steps of `preflight_steps`, `postflight_steps`, `uninstall_preflight_steps`
    /// or `uninstall_postflight_steps`.
    pub fn steps(&self, stanza: &str) -> Vec<&Value> {
        self.stanzas()
            .filter(|(name, _)| *name == stanza)
            .flat_map(|(_, args)| args.as_array().into_iter().flatten())
            .filter_map(|options| options.get("steps")?.as_array())
            .flatten()
            .collect()
    }

    /// Where its file is. Apache publishes a page where one chooses a server, and leads to
    /// the file itself when it is asked to: its digest says that it is the right one.
    pub fn address(&self) -> Option<String> {
        let url = self.urls.first()?;
        let file = url.strip_prefix(APACHE).filter(|_| self.sha256.is_some());
        Some(match file {
            Some(file) => format!("{APACHE_FILE}{file}"),
            None => url.clone(),
        })
    }
}

const APACHE: &str = "https://www.apache.org/dyn/closer.lua?path=";
const APACHE_FILE: &str = "https://www.apache.org/dyn/closer.lua?action=download&filename=";

/// A language, as macOS names it: `fr`, `zh-Hant-TW`, `CN`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Locale<'a> {
    language: Option<&'a str>,
    script: Option<&'a str>,
    region: Option<&'a str>,
}

impl<'a> Locale<'a> {
    fn parse(name: &'a str) -> Option<Locale<'a>> {
        let mut parts = name.split('-').peekable();
        let mut next = |is: fn(&[u8]) -> bool| parts.next_if(|part| is(part.as_bytes()));
        let locale = Locale {
            language: next(|b| matches!(b.len(), 2 | 3) && b.iter().all(u8::is_ascii_lowercase)),
            script: next(|b| {
                b.len() == 4
                    && b[0].is_ascii_uppercase()
                    && b[1..].iter().all(u8::is_ascii_lowercase)
            }),
            region: next(|b| {
                (b.len() == 2 && b.iter().all(u8::is_ascii_uppercase))
                    || (b.len() == 3 && b.iter().all(u8::is_ascii_digit))
            }),
        };
        parts.next().is_none().then_some(locale)
    }

    /// Whether everything `other` says is true of this one.
    fn includes(&self, other: &Locale<'_>) -> bool {
        let same = |own: Option<&str>, other: Option<&str>| other.is_none() || own == other;
        same(self.language, other.language)
            && same(self.script, other.script)
            && same(self.region, other.region)
    }
}

/// Whether `name` is a language as macOS names them: `fr`, `zh-Hant-TW`.
pub fn is_language(name: &str) -> bool {
    !name.is_empty() && Locale::parse(name).is_some()
}

/// The machine a cask would be installed on.
#[derive(Clone, Copy, Debug)]
pub struct CaskSystem<'a> {
    pub linux: bool,
    /// The version of macOS, when it is known.
    pub macos: Option<(u32, u32)>,
    /// An ARM processor (Apple's, on a Mac).
    pub arm: bool,
    pub prefix: &'a Prefix,
    /// `2026-12-23`
    pub today: &'a str,
}

/// The options FERRO knows for each stanza; `None` for a stanza it does not know.
fn options(stanza: &str) -> Option<&'static [&'static str]> {
    Some(match stanza {
        "app" | "suite" | "app_image" | "font" | "artifact" | "qlplugin" | "mdimporter"
        | "prefpane" | "screen_saver" | "service" | "dictionary" | "colorpicker"
        | "input_method" | "internet_plugin" | "keyboard_layout" | "audio_unit_plugin"
        | "vst_plugin" | "vst3_plugin" | "binary" | "manpage" | "bash_completion"
        | "zsh_completion" | "fish_completion" | "pwsh_completion" => &["target"],
        "command_wrapper" => &["executable", "args", "env", "content"],
        "generated_script" => &["content"],
        "generate_completions_from_executable" => {
            &["base_name", "shell_parameter_format", "shells"]
        }
        "pkg" => &["allow_untrusted", "choices"],
        "installer" => &["manual", "script"],
        "uninstall" | "zap" => &[
            "early_script",
            "launchctl",
            "quit",
            "signal",
            "login_item",
            "kext",
            "script",
            "pkgutil",
            "delete",
            "trash",
            "rmdir",
            "on_upgrade",
        ],
        "preflight_steps"
        | "postflight_steps"
        | "uninstall_preflight_steps"
        | "uninstall_postflight_steps" => &["steps"],
        "stage_only" => &[],
        _ => return None,
    })
}

/// Whether a cask says what it installs, or removes, with this word.
pub(crate) fn is_stanza(word: &str) -> bool {
    options(word).is_some()
}

/// Whether a stanza is a link to what the cask holds, rather than a file moved out of
/// it.
fn is_link(stanza: &str) -> bool {
    matches!(stanza, "binary" | "manpage") || stanza.ends_with("_completion")
}

/// Whether a stanza means something on macOS only.
fn is_macos_only(stanza: &str) -> bool {
    matches!(
        stanza,
        "app"
            | "suite"
            | "qlplugin"
            | "mdimporter"
            | "prefpane"
            | "screen_saver"
            | "service"
            | "dictionary"
            | "colorpicker"
            | "input_method"
            | "internet_plugin"
            | "keyboard_layout"
            | "audio_unit_plugin"
            | "pkg"
    )
}

/// The fields FERRO knows for each step; `None` for a step it cannot do.
fn step_fields(kind: &str, uninstall: bool) -> Option<&'static [&'static str]> {
    Some(match kind {
        "mkdir_p" | "touch" => &["path"],
        "write" => &["path", "content", "overwrite"],
        "set_permissions" => &["paths", "permissions", "non_recursive"],
        "symlink" => &[
            "source",
            "target",
            "source_glob",
            "force",
            "uninstall",
            "sudo",
        ],
        "move" => &["source", "target", "source_glob", "force", "overwrite"],
        "copy" => &["source", "target", "source_glob", "recursive", "overwrite"],
        "move_contents" => &["source", "target"],
        "remove" => &[
            "paths",
            "recursive",
            "sudo",
            "symlink_target_contains",
            "content_contains",
        ],
        "inreplace" => &[
            "path",
            "before",
            "after",
            "regexp",
            "regexp_options",
            "skip_audit",
            "first_only",
        ],
        "terminate_process" => &[
            "name",
            "match",
            "sudo",
            "notices",
            "attempts",
            "must_succeed",
            "failure_message",
        ],
        // Homebrew runs them where little is within their reach, and the last two say
        // what is. Here nothing is out of the reach of a program of a vendor, as for those
        // that install: the user is asked.
        "run" => &[
            "command",
            "args",
            "env",
            "sudo",
            "allow_failure",
            "network_access",
            "writable_paths",
        ],
        "set_ownership" => &["paths", "user", "group", "non_recursive"],
        // Not done, but it does not prevent the rest from being removed.
        "delete_keychain_certificate" if uninstall => &["name", "matching_certificate"],
        _ => return None,
    })
}

/// The formula with the same programs as a cask FERRO cannot install, if there is one.
fn formula_instead(token: &str) -> Option<String> {
    let (name, version) = match token.split_once('@') {
        Some((name, version)) => (name, Some(version)),
        None => (token, None),
    };
    match (name, version) {
        ("temurin" | "zulu", None) => Some("openjdk".to_owned()),
        ("temurin" | "zulu", Some(version @ ("17" | "21"))) => Some(format!("openjdk@{version}")),
        ("dotnet-sdk", None) => Some("dotnet".to_owned()),
        ("powershell", _) => Some("powershell".to_owned()),
        (
            "wireshark-app" | "tailscale-app" | "netbird-app" | "opensc-app" | "r-app"
            | "julia-app" | "swi-prolog-app",
            None,
        ) => Some(name.trim_end_matches("-app").to_owned()),
        _ => None,
    }
}

/// Why FERRO does not install this cask here, if it does not. The casks and the formulas
/// it needs are not looked at, see [`installable`]; nor are those it conflicts with, nor
/// what it runs, see [`consent`].
pub fn refusal(cask: &CaskEntry, system: &CaskSystem<'_>) -> Option<BrewError> {
    supported(cask, system)
        .err()
        .map(|reason| unavailable(cask, reason))
        .or_else(|| {
            understood(cask, system)
                .and_then(|()| downloadable(cask))
                .err()
                .map(|reason| unavailable(cask, reason))
        })
}

/// Whether nothing of it is for Linux, where it is left out of a list that both read.
pub fn is_only_for_macos(cask: &CaskEntry) -> bool {
    cask.depends_on.macos || cask.stanzas().any(|(stanza, _)| is_macos_only(stanza))
}

fn unavailable(cask: &CaskEntry, reason: String) -> BrewError {
    BrewError::Unavailable {
        name: cask.token.clone(),
        reason,
    }
}

/// Whether it is made for this system, and still served by Homebrew.
fn supported(cask: &CaskEntry, system: &CaskSystem<'_>) -> Result<(), String> {
    let needs = &cask.depends_on;
    if system.linux && needs.macos {
        return Err("it is only for macOS".to_owned());
    }
    if !system.linux && needs.linux {
        return Err("it is only for Linux".to_owned());
    }
    // macOS 11 says 10.16 to old programs.
    let macos = match system.macos {
        Some((10, 16)) => Some((11, 0)),
        version => version,
    };
    if let Some((major, minor)) = macos.filter(|_| !system.linux) {
        let wanted = if !needs.exact_macos.is_empty() && !needs.exact_macos.contains(&major) {
            let versions: Vec<String> = needs.exact_macos.iter().map(u32::to_string).collect();
            Some(versions.join(", "))
        } else if let Some(minimum) = needs.minimum_macos.filter(|minimum| major < *minimum) {
            Some(format!("{minimum} or later"))
        } else {
            let maximum = needs.maximum_macos.filter(|maximum| major > *maximum);
            maximum.map(|maximum| format!("{maximum} or earlier"))
        };
        if let Some(wanted) = wanted {
            return Err(format!(
                "it needs macOS {wanted}, and this Mac has macOS {major}.{minor}"
            ));
        }
    }
    match needs.arch.as_deref() {
        Some("arm64") if !system.arm => {
            return Err(if system.linux {
                "it is only for ARM processors".to_owned()
            } else {
                "it is only for Macs with an Apple processor".to_owned()
            });
        }
        Some("intel") if system.arm => {
            return Err("it is only for Intel processors".to_owned());
        }
        _ => {}
    }
    if cask.incompatible {
        return Err("Homebrew has no version of it for this system".to_owned());
    }
    if let Some(disabled) = &cask.disabled
        && cask.is_disabled(system.today)
    {
        return Err(leaving::refused(disabled));
    }
    Ok(())
}

/// Whether FERRO knows how to do all it asks for.
fn understood(cask: &CaskEntry, system: &CaskSystem<'_>) -> Result<(), String> {
    let unknown = |what: &str| {
        Err(format!(
            "it uses {what}, which this version of FERRO does not know"
        ))
    };
    if let Some(what) = cask.unknown.first() {
        return unknown(what);
    }
    let nested = cask.container.as_ref().and_then(|c| c.nested.as_ref());
    let renamed = cask.rename.iter().flat_map(|(from, to)| [from, to]);
    let mut within = nested
        .into_iter()
        .chain(&cask.url_specs.only_path)
        .chain(renamed);
    if let Some(path) = within.find(|path| path.starts_with('/') || climbs(path)) {
        return Err(not_contained(path));
    }
    for (stanza, args) in cask.stanzas() {
        if args.is_null() {
            return Err("it has instructions in Ruby, which FERRO cannot follow".to_owned());
        }
        let Some(known) = options(stanza) else {
            return unknown(&format!("`{stanza}`"));
        };
        let args = args.as_array().map(Vec::as_slice).unwrap_or_default();
        let mut given = args.iter().filter_map(Value::as_object).flatten();
        if let Some((option, _)) = given.find(|(option, _)| !known.contains(&option.as_str())) {
            return unknown(&format!("the option `{option}` of `{stanza}`"));
        }
        if system.linux && is_macos_only(stanza) {
            return Err(format!(
                "it is made for macOS (`{stanza}`), not for this system"
            ));
        }
        if !system.linux && stanza == "app_image" {
            return Err("it is made for Linux, not for this system".to_owned());
        }
        well_formed(cask, stanza, args, system)?;
    }
    for stanza in [
        "preflight_steps",
        "postflight_steps",
        "uninstall_preflight_steps",
        "uninstall_postflight_steps",
    ] {
        for step in cask.steps(stanza) {
            feasible(cask, step, stanza.starts_with("uninstall"), system)?;
        }
    }
    Ok(())
}

/// Whether what a stanza names is one thing the cask holds, to put where the user can
/// write: a path that is empty, or leads elsewhere, would move or run something else.
fn well_formed(
    cask: &CaskEntry,
    stanza: &str,
    args: &[Value],
    system: &CaskSystem<'_>,
) -> Result<(), String> {
    let unreadable = || format!("what it says of its `{stanza}` cannot be read");
    let option = |name: &str| args.iter().find_map(|arg| arg.get(name));
    let written = |name: &str| {
        let text = option(name).and_then(Value::as_str);
        text.is_some_and(|text| !text.is_empty())
    };
    let caskroom = format!("$HOMEBREW_PREFIX/Caskroom/{}", cask.token);
    let holds = |path: &str| match below(path, &caskroom) {
        Some(rest) => names_one(rest) && !climbs(rest),
        None => names_one(path) && !climbs(path) && !path.starts_with(['/', '$']),
    };
    let own = |path: Option<&str>| {
        let path = path.ok_or_else(unreadable)?;
        holds(path).then_some(()).ok_or_else(|| not_contained(path))
    };
    let first = args.first().and_then(Value::as_str);
    match stanza {
        "pkg" => own(first),
        "installer" => {
            let script = option("script");
            let mut fields = script.and_then(Value::as_object).into_iter().flatten();
            if let Some((field, _)) = fields.find(|(field, _)| {
                !matches!(
                    field.as_str(),
                    "executable"
                        | "args"
                        | "input"
                        | "sudo"
                        | "must_succeed"
                        | "print_stdout"
                        | "print_stderr"
                )
            }) {
                return Err(format!(
                    "its installer has `{field}`, which this version of FERRO does not know"
                ));
            }
            // The user opens it, wherever the cask put it: it is only shown.
            if let Some(manual) = option("manual").and_then(Value::as_str) {
                let one = names_one(manual) && !climbs(manual);
                return one.then_some(()).ok_or_else(|| not_contained(manual));
            }
            let program = script.map(|script| script.get("executable").unwrap_or(script));
            own(program.and_then(Value::as_str))
        }
        "command_wrapper" => {
            let name = first.filter(|name| names_one(name) && !name.contains('/'));
            let one = written("content") != written("executable");
            name.filter(|_| one).map(|_| ()).ok_or_else(unreadable)
        }
        "generated_script" if written("content") => own(first),
        "generated_script" => Err(unreadable()),
        "generate_completions_from_executable" => {
            let name = option("base_name").and_then(Value::as_str);
            let plain = name.is_none_or(|name| names_one(name) && !name.contains('/'));
            let command = first.filter(|command| plain && names_one(command));
            command.map(|_| ()).ok_or_else(unreadable)
        }
        _ if options(stanza) == Some(&["target"]) => {
            let source = match args {
                [Value::String(source)] | [Value::String(source), Value::Object(_)] => source,
                _ => return Err(unreadable()),
            };
            // What an installer puts in the system can be linked to, not moved.
            let has_installer = || {
                let mut stanzas = cask.stanzas();
                stanzas.any(|(stanza, _)| matches!(stanza, "pkg" | "installer"))
            };
            // Or its own application, where Homebrew puts them.
            let of_its_own = || {
                let mut apps = cask.stanzas().filter(|(stanza, _)| *stanza == "app");
                let inside = |app: &str| below(source, &format!("/Applications/{app}")).is_some();
                apps.any(|(_, args)| match args.as_array().map(Vec::as_slice) {
                    Some([Value::String(app)]) => inside(app),
                    _ => false,
                })
            };
            let elsewhere = is_link(stanza)
                && names_one(source)
                && !climbs(source)
                && (below(source, "$APPDIR").is_some()
                    || below(source, "$HOMEBREW_PREFIX").is_some()
                    || (source.starts_with('/') && (has_installer() || of_its_own())));
            if !elsewhere && !holds(source) {
                return Err(not_contained(source));
            }
            match option("target") {
                Some(Value::String(target)) if !target.is_empty() => {
                    // It has no directory of its own.
                    let nowhere = stanza == "artifact" && !target.starts_with(['/', '~', '$']);
                    let there = is_reachable(target, is_link(stanza), system)
                        || for_everyone(stanza, args, system).is_some();
                    if nowhere || !there {
                        return Err(outside(target));
                    }
                    Ok(())
                }
                None | Some(Value::String(_)) if stanza != "artifact" => Ok(()),
                _ => Err(unreadable()),
            }
        }
        _ => Ok(()),
    }
}

fn not_contained(path: &str) -> String {
    format!("it needs `{path}`, which it does not contain")
}

fn outside(path: &str) -> String {
    format!("it writes in {path}, which is neither the user's nor Homebrew's")
}

/// Whether `path` has a `..`, that leads elsewhere than what it says.
fn climbs(path: &str) -> bool {
    path.split('/').any(|part| part == "..")
}

/// Whether `path` is one thing in a directory of `/Library`, which is for all the users of
/// a Mac.
fn is_in_library(path: &str, system: &CaskSystem<'_>) -> bool {
    let whole = normalize(Path::new(path));
    let whole = whole.to_string_lossy();
    let inside = below(&whole, "/Library").is_some_and(|rest| rest.matches('/').count() > 1);
    !system.linux && inside && names_one(path) && !climbs(path) && !is_of_the_system(&whole)
}

/// Where a stanza puts something for all the users, as the administrator: in `/Library`.
fn for_everyone(stanza: &str, args: &[Value], system: &CaskSystem<'_>) -> Option<String> {
    if is_link(stanza) || options(stanza) != Some(&["target"]) {
        return None;
    }
    let target = args.iter().find_map(|arg| arg.get("target")?.as_str());
    let target = match (stanza, target) {
        // The only one that has its place there.
        ("keyboard_layout", target) if target.is_none_or(|at| !at.starts_with(['/', '~', '$'])) => {
            let source = args.first().and_then(Value::as_str)?;
            let name = source.trim_end_matches('/').rsplit('/').next()?;
            format!("/Library/Keyboard Layouts/{}", target.unwrap_or(name))
        }
        (_, target) => target?.to_owned(),
    };
    is_in_library(&target, system).then_some(target)
}

/// Whether the last part of `path` names something, rather than a whole directory: not
/// `~/`, nor `~/*`.
fn names_one(path: &str) -> bool {
    let mut parts = path.split('/').rev();
    let last = parts.find(|part| !matches!(*part, "" | "."));
    last.is_some_and(|part| part.bytes().any(|b| !b"*?.,{}[]".contains(&b)))
}

/// What follows `root` in `path`: nothing, or `/` and the rest.
fn below<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    let rest = path.strip_prefix(root)?;
    (rest.is_empty() || rest.starts_with('/')).then_some(rest)
}

/// Whether a target is where the user can write: in the applications, the home directory
/// or the prefix, and none of these themselves. For the rest, see [`for_everyone`].
fn is_reachable(target: &str, link: bool, system: &CaskSystem<'_>) -> bool {
    let prefix = system.prefix.root().to_string_lossy();
    let mut roots = vec!["~", "/$HOME", "$HOMEBREW_PREFIX", "$APPDIR", &prefix];
    if !system.linux {
        roots.push("/Applications");
    }
    // The commands for the whole machine: they are linked in the prefix instead.
    if link {
        roots.extend(["/usr/local/bin", "/usr/local/cli-plugins"]);
    }
    let inside = |root: &&str| below(target, root).is_some_and(names_one);
    !climbs(target)
        && (roots.iter().any(inside) || (names_one(target) && !target.starts_with(['/', '~', '$'])))
}

/// Whether `path` is a file right in `/tmp`, by which a cask tells its installer to ask
/// nothing.
pub(crate) fn is_in_tmp(path: &str) -> bool {
    let name = below(path, "/tmp").or_else(|| below(path, "/private/tmp"));
    let name = name.and_then(|name| name.strip_prefix('/'));
    name.is_some_and(|name| names_one(name) && !name.contains('/')) && !climbs(path)
}

/// Whether an installation does a step on this system, as far as it is known before.
fn applies(step: &Value, system: &CaskSystem<'_>) -> bool {
    let guards = step.get("guards").and_then(Value::as_array);
    guards.into_iter().flatten().all(|guard| {
        let is = |field: &str, text: &str| guard.get(field).and_then(Value::as_str) == Some(text);
        let other = if system.linux { "macos" } else { "linux" };
        !is("condition", "on") || !is("value", other)
    })
}

/// Whether FERRO can do a step.
fn feasible(
    cask: &CaskEntry,
    step: &Value,
    uninstall: bool,
    system: &CaskSystem<'_>,
) -> Result<(), String> {
    let get = |field: &str| step.get(field).and_then(Value::as_str);
    // Homebrew does not look at it when it uninstalls.
    if !uninstall && !applies(step, system) {
        return Ok(());
    }
    let guards = step.get("guards").and_then(Value::as_array);
    for guard in guards.into_iter().flatten() {
        let text = |field: &str| guard.get(field).and_then(Value::as_str).unwrap_or_default();
        match (text("condition"), text("value")) {
            ("on", "macos" | "linux") | ("if_exists" | "unless_exists", _) => {}
            (condition, value) => {
                let condition = format!("{condition} {value}");
                let condition = condition.trim();
                return Err(format!(
                    "a step of its installation has the condition `{condition}`, which this version of FERRO does not know"
                ));
            }
        }
    }
    let kind = get("type").unwrap_or_default();
    let Some(known) = step_fields(kind, uninstall) else {
        return Err(format!(
            "FERRO cannot do a step of its installation (`{kind}`)"
        ));
    };
    let mut fields = step.as_object().into_iter().flatten();
    if let Some((field, _)) = fields.find(|(field, _)| {
        !matches!(field.as_str(), "type" | "guards") && !known.contains(&field.as_str())
    }) {
        return Err(format!(
            "a step of its installation (`{kind}`) has `{field}`, which this version of FERRO does not know"
        ));
    }
    // At uninstallation, what cannot be removed is said to the user when the time comes.
    let accepted = matches!(kind, "run" | "terminate_process");
    if !uninstall && !accepted && step.get("sudo") == Some(&Value::Bool(true)) {
        return Err(format!(
            "a step of its installation (`{kind}`) needs an administrator's rights"
        ));
    }
    // An empty one is the name of every process, and `-u ada` all those of somebody.
    if kind == "terminate_process" {
        let name = get("name").unwrap_or_default();
        if name.trim().is_empty() {
            return Err("a step of its installation stops a program without a name".to_owned());
        }
        if name.starts_with('-') {
            return Err(format!(
                "a step of its installation stops `{name}`, which is not the name of a program"
            ));
        }
    }
    match kind {
        "run" => runnable(step)?,
        "set_ownership" if !uninstall => given_away(cask, step, system)?,
        _ => {}
    }
    let written: &[&str] = match kind {
        "run" | "terminate_process" | "set_ownership" | "delete_keychain_certificate" => &[],
        "symlink" | "copy" => &["target"],
        "move" | "move_contents" => &["source", "target"],
        "set_permissions" | "remove" => &["paths"],
        _ => &["path"],
    };
    for field in written {
        let locations = match step.get(field) {
            Some(Value::Array(items)) => items.as_slice(),
            Some(one) => std::slice::from_ref(one),
            None => &[],
        };
        let pathless = || format!("a step of its installation (`{kind}`) has no path");
        if locations.is_empty() {
            return Err(pathless());
        }
        for location in locations {
            let path = location.get("path").and_then(Value::as_str);
            let path = path.ok_or_else(pathless)?;
            let base = location.get("base").and_then(Value::as_str);
            changes(kind, base, path, uninstall, system)?;
        }
    }
    Ok(())
}

/// Whether what a step runs can be told whole: a program, words and variables. What they
/// do is for the user to accept.
fn runnable(step: &Value) -> Result<(), String> {
    const WORDS: [&str; 9] = [
        "HOMEBREW_PREFIX",
        "appdir",
        "caskroom_path",
        "staged_path",
        "token",
        "user",
        "version",
        "version.major",
        "version.major_minor",
    ];
    let unreadable = || "what a step of its installation (`run`) runs cannot be read".to_owned();
    let known = |text: &str| {
        // None has a use for them, and they would hide what is run.
        if text.chars().any(char::is_control) {
            return Err(unreadable());
        }
        let words = text.split("{{").skip(1);
        let mut words = words.filter_map(|rest| Some(rest.split_once("}}")?.0));
        let odd = words.find(|word| !WORDS.contains(word));
        odd.map_or(Ok(()), |word| {
            Err(format!(
                "a step of its installation (`run`) has `{{{{{word}}}}}`, which this version of FERRO does not know"
            ))
        })
    };
    let command = step.get("command").ok_or_else(unreadable)?;
    let path = command.get("path").and_then(Value::as_str);
    let path = path.filter(|path| names_one(path) && !climbs(path));
    known(path.ok_or_else(unreadable)?)?;
    let base = command.get("base").and_then(Value::as_str);
    if !matches!(
        base,
        None | Some(
            "absolute" | "staged_path" | "caskroom_path" | "homebrew_prefix" | "appdir" | "home"
        )
    ) {
        return Err(unreadable());
    }
    if !matches!(step.get("sudo"), None | Some(Value::Bool(_))) {
        return Err(unreadable());
    }
    let (nothing, none) = (Vec::new(), Map::new());
    let args = step.get("args").map_or(Some(&nothing), Value::as_array);
    for word in args.ok_or_else(unreadable)? {
        known(word.as_str().ok_or_else(unreadable)?)?;
    }
    let env = step.get("env").map_or(Some(&none), Value::as_object);
    for (name, value) in env.ok_or_else(unreadable)? {
        // `sudo` is given them by `env`, which has options.
        let mut letters = name.bytes();
        let plain = letters
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && letters.all(|b| b.is_ascii_alphanumeric() || b == b'_');
        known(value.as_str().filter(|_| plain).ok_or_else(unreadable)?)?;
    }
    Ok(())
}

/// Whether a step changes the owner of what is of the cask: never of all that a shared
/// directory holds, nor of what another one put there. The directory alone, in `/usr/local`,
/// is what macFUSE asks for.
fn given_away(cask: &CaskEntry, step: &Value, system: &CaskSystem<'_>) -> Result<(), String> {
    let alone = step.get("non_recursive") == Some(&Value::Bool(true));
    for field in ["user", "group"] {
        let name = step.get(field);
        let plain = |name: &str| {
            !name.is_empty()
                && !name.starts_with('-')
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        };
        if name.is_some_and(|name| !name.as_str().is_some_and(plain)) {
            return Err(format!(
                "a step of its installation (`set_ownership`) has a `{field}` that cannot be read"
            ));
        }
    }
    let paths = step.get("paths").and_then(Value::as_array);
    let paths = paths.filter(|paths| !paths.is_empty());
    let pathless = || "a step of its installation (`set_ownership`) has no path".to_owned();
    for location in paths.ok_or_else(pathless)? {
        let path = location
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(pathless)?;
        let base = location.get("base").and_then(Value::as_str);
        let absolute = matches!(base, None | Some("absolute"));
        let others = || {
            Err(format!(
                "its installation changes the owner of {path}, which is not only its own"
            ))
        };
        let shared = is_of_the_system(&normalize(Path::new(path)).to_string_lossy());
        let shared = shared && absolute && path.starts_with('/');
        let that_alone = shared && alone && below(path, "/usr/local").is_some();
        if !that_alone && !is_its_own(cask, base, path, system) {
            return others();
        }
        if !absolute || !path.starts_with('/') {
            changes("set_ownership", base, path, false, system)?;
            continue;
        }
        let roots = ["/Applications", "/Library", "/usr/local", "/opt"];
        let inside = roots
            .iter()
            .any(|root| below(path, root).is_some_and(names_one));
        if system.linux || climbs(path) || !inside || (shared && !that_alone) {
            return others();
        }
    }
    Ok(())
}

/// Whether what a step gives away can only be of the cask: a pattern, in its own directory
/// alone; an application, or what is for all the users, only one that it brings, unless an
/// installer brings some; and nothing of the packages, nor of the other casks.
fn is_its_own(cask: &CaskEntry, base: Option<&str>, path: &str, system: &CaskSystem<'_>) -> bool {
    let absolute = matches!(base, None | Some("absolute"));
    let within = |of: &str, roots: &[&str]| match absolute {
        true => roots.iter().find_map(|root| below(path, root)),
        false => (base == Some(of)).then_some(path),
    };
    if within("staged_path", &["{{staged_path}}"]).is_some()
        || within("caskroom_path", &["{{caskroom_path}}"]).is_some()
    {
        return true;
    }
    if crate::glob::is_pattern(&path.replace("{{", "").replace("}}", "")) {
        return false;
    }
    let first = |rest: &str| {
        let mut parts = rest.split('/').filter(|part| !matches!(*part, "" | "."));
        parts.next().unwrap_or_default().to_owned()
    };
    if let Some(rest) = within("homebrew_prefix", &["{{HOMEBREW_PREFIX}}"]) {
        let shared = ["Cellar", "Caskroom", "opt"];
        return !shared
            .iter()
            .any(|dir| first(rest).eq_ignore_ascii_case(dir));
    }
    let application = within("appdir", &["{{appdir}}", "/Applications"]).map(first);
    // The files of the user, which nobody else has.
    if application.is_none() && !(absolute && path.starts_with('/')) {
        return true;
    }
    let path = normalize(Path::new(path));
    cask.stanzas().any(|(stanza, args)| {
        let args = args.as_array().map(Vec::as_slice).unwrap_or_default();
        let name = || {
            let target = args.iter().find_map(|arg| arg.get("target")?.as_str());
            let target = target.or_else(|| args.first()?.as_str())?;
            target.trim_end_matches('/').rsplit('/').next()
        };
        match (stanza, &application) {
            ("pkg" | "installer", _) => true,
            ("app" | "suite" | "artifact", Some(own)) => name() == Some(own),
            (_, Some(_)) => false,
            _ => for_everyone(stanza, args, system)
                .is_some_and(|target| path.starts_with(normalize(Path::new(&target)))),
        }
    })
}

/// Whether a step can change what is at a path: something of the user's, and never one
/// of the directories where everything is.
fn changes(
    kind: &str,
    base: Option<&str>,
    path: &str,
    uninstall: bool,
    system: &CaskSystem<'_>,
) -> Result<(), String> {
    const ROOTS: [&str; 6] = [
        "{{staged_path}}",
        "{{caskroom_path}}",
        "{{HOMEBREW_PREFIX}}",
        "{{appdir}}",
        "{{temp}}",
        "~",
    ];
    let staged = "{{staged_path}}";
    let (own, root, rest) = match base {
        None | Some("absolute") => {
            let root = ROOTS
                .iter()
                .find_map(|root| Some((*root, below(path, root)?)));
            match root {
                Some((root, rest)) => (true, root, rest),
                None if path.starts_with('/') => (
                    uninstall
                        || is_reachable(path, kind == "symlink", system)
                        || (kind == "touch" && is_in_tmp(path)),
                    "/",
                    path,
                ),
                None => (false, "", path),
            }
        }
        Some("staged_path") => (true, staged, path),
        Some(
            base @ ("caskroom_path" | "homebrew_prefix" | "appdir" | "home" | "temp"
            | "bash_completion" | "zsh_completion" | "fish_completion" | "pwsh_completion"),
        ) => (true, base, path),
        Some(base) => (uninstall, base, path),
    };
    if !own || climbs(path) {
        return Err(outside(path));
    }
    if root != staged && !names_one(rest) {
        return Err(format!(
            "a step of its installation (`{kind}`) changes a whole directory (`{root}`, `{path}`)"
        ));
    }
    Ok(())
}

/// Whether FERRO can download it.
fn downloadable(cask: &CaskEntry) -> Result<(), String> {
    let specs = &cask.url_specs;
    let url = cask.urls.first().ok_or("it has no address")?;
    // This machine itself: a server of tests, or a mirror.
    let here = url.strip_prefix("http://127.0.0.1:");
    let address = cask.address().unwrap_or_default();
    if address.starts_with(APACHE_FILE) {
        return Ok(());
    }
    let Some(address) = url.strip_prefix("https://").or(here) else {
        return Err(format!(
            "its address ({url}) is not protected: what it leads to could be anything"
        ));
    };
    if address.starts_with("www.apache.org/dyn/closer.") {
        return Err(format!(
            "its address ({url}) is a page where one chooses a server, which FERRO does not do"
        ));
    }
    let git = match specs.using.as_deref() {
        None => address.ends_with(".git") || specs.branch.is_some(),
        Some("git") => true,
        Some("post") => {
            return Err(
                "its vendor sends it in answer to a form, which FERRO does not fill in".to_owned(),
            );
        }
        Some(other) => {
            return Err(format!(
                "it is downloaded with `{other}`, which FERRO does not do"
            ));
        }
    };
    if !specs.data.is_empty() {
        return Err(
            "its vendor sends it in answer to a form, which FERRO does not fill in".to_owned(),
        );
    }
    // GitHub gives the files of a repository one by one: it is enough for fonts, which
    // are all named, not for what comes with other files.
    let one_by_one = address.starts_with("github.com/")
        && address.ends_with(".git")
        && (specs.branch.is_some() || specs.tag.is_some() || specs.revision.is_some())
        && cask
            .stanzas()
            .all(|(stanza, _)| matches!(stanza, "font" | "uninstall" | "zap"));
    if git && !one_by_one {
        return Err(format!(
            "it is a Git repository ({url}), which FERRO does not download"
        ));
    }
    Ok(())
}

/// The casks to install for `token` to work, those it needs first, `token` last. Those it
/// needs that are installed already are left out, whoever installed them. An error when one
/// of the others cannot be.
pub fn installable(
    index: &Index,
    token: &str,
    system: &CaskSystem<'_>,
) -> Result<Vec<CaskEntry>, BrewError> {
    fn visit(
        index: &Index,
        token: &str,
        needed_by: Option<&str>,
        system: &CaskSystem<'_>,
        seen: &mut HashSet<String>,
        order: &mut Vec<CaskEntry>,
    ) -> Result<(), BrewError> {
        // Some still name another by its former name.
        let cask = match index.resolve_cask(token)? {
            CaskLookup::Cask(cask) | CaskLookup::Renamed { cask, .. } => *cask,
            _ => {
                return Err(BrewError::Missing {
                    name: token.to_owned(),
                    needed_by: needed_by.map(str::to_owned),
                });
            }
        };
        if needed_by.is_some() && is_installed(&cask, system.prefix) {
            return Ok(());
        }
        if !seen.insert(cask.token.clone()) {
            return Ok(());
        }
        if let Some(error) = refusal(&cask, system) {
            return Err(match (needed_by, error) {
                (Some(of), BrewError::Unavailable { reason, .. }) => BrewError::Dependency {
                    name: token.to_owned(),
                    of: of.to_owned(),
                    reason,
                },
                (_, error) => error,
            });
        }
        for dependency in &cask.depends_on.casks {
            visit(index, dependency, Some(&cask.token), system, seen, order)?;
        }
        order.push(cask);
        Ok(())
    }
    let mut order = Vec::new();
    visit(index, token, None, system, &mut HashSet::new(), &mut order)?;
    Ok(order)
}

fn is_installed(cask: &CaskEntry, prefix: &Prefix) -> bool {
    let mut names = [&cask.token].into_iter().chain(&cask.old_tokens);
    names.any(|name| {
        let room = prefix.root().join("Caskroom").join(name);
        survey::installed_version(&room, name).is_some()
    })
}

/// The applications that are upgraded only when it is asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Greedy {
    /// Those whose vendor gives no version.
    pub latest: bool,
    /// Those that update themselves.
    pub auto_updates: bool,
}

/// All of them, or none.
impl From<bool> for Greedy {
    fn from(all: bool) -> Greedy {
        Greedy {
            latest: all,
            auto_updates: all,
        }
    }
}

/// Whether Homebrew has another version than the one installed: they are not numbers one
/// can compare, another one is a newer one. An application that updates itself, and one
/// without a version, are left alone unless `greedy`; then what is installed (the
/// application's own version, the digest of what was downloaded) has to be looked at before
/// anything is replaced: an application can be newer than what Homebrew has.
///
/// What comes from another tap, or a file, is not compared. What Homebrew disabled is
/// never upgraded either, which depends on the day: see [`CaskEntry::is_disabled`].
pub fn is_outdated(installed: &survey::Cask, entry: &CaskEntry, greedy: impl Into<Greedy>) -> bool {
    installed.is_published() && has_another(installed, entry, greedy)
}

/// The same, whatever the source it comes from, of which `entry` is.
pub fn has_another(installed: &survey::Cask, entry: &CaskEntry, greedy: impl Into<Greedy>) -> bool {
    let greedy = greedy.into();
    if entry.version.is_empty() {
        return false;
    }
    let Some(version) = &installed.version else {
        return false;
    };
    if entry.version == "latest" {
        return greedy.latest;
    }
    *version != entry.version && (greedy.auto_updates || !entry.auto_updates)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ferro_model::{Arch, Os, Platform};
    use ferro_testkit::TempDir;
    use serde_json::json;

    use super::*;
    use crate::caskroom::{self, Context, Order, Places};
    use crate::{Catalog, Tag};

    const TODAY: &str = "2026-12-23";

    fn mac() -> (Catalog, Tag) {
        let tag = Tag::of(Platform::new(Os::Macos, Arch::Aarch64), Some("26.1")).unwrap();
        let text = include_str!("../tests/fixtures/casks.arm64_tahoe.json");
        (Catalog::read(text, &tag).unwrap(), tag)
    }

    fn linux() -> Catalog {
        let tag = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
        let text = include_str!("../tests/fixtures/casks.x86_64_linux.json");
        Catalog::read(text, &tag).unwrap()
    }

    fn get<'a>(catalog: &'a Catalog, token: &str) -> &'a CaskEntry {
        catalog.casks.iter().find(|c| c.token == token).unwrap()
    }

    fn system(prefix: &Prefix, linux: bool) -> CaskSystem<'_> {
        CaskSystem {
            linux,
            macos: (!linux).then_some((26, 1)),
            arm: !linux,
            prefix,
            today: TODAY,
        }
    }

    /// A cask with nothing special but what `fields` says.
    fn made(fields: Value) -> CaskEntry {
        let mut raw = json!({
            "version": "1.0", "sha256": ":no_check", "url_args": ["https://example.org/x.zip"],
            "raw_artifacts": [[":app", ["X.app"]]]
        });
        let Value::Object(fields) = fields else {
            panic!("{fields}")
        };
        raw.as_object_mut().unwrap().extend(fields);
        CaskEntry::read("x", &raw, |field| panic!("{field}")).unwrap()
    }

    /// What installing a cask runs on a Mac whose `/Library` is closed, and where
    /// applications go in `/My Apps`. The paths are without the directory of the test, that
    /// has the rest.
    fn asked(cask: &CaskEntry) -> Option<Consent> {
        #[derive(Debug)]
        struct Nothing;
        impl caskroom::Runner for Nothing {
            fn run(&self, _: &caskroom::Call) -> std::io::Result<caskroom::Answer> {
                Ok(caskroom::Answer::default())
            }
        }
        let dir = TempDir::new("consent");
        let (home, library) = (dir.path().join("home"), dir.path().join("Library"));
        for made in [
            &home,
            &library.join("Application Support/.ferro-write-test"),
        ] {
            std::fs::create_dir_all(made).unwrap();
        }
        let prefix = Prefix::new(&dir.path().join("brew"));
        let apps = dir.path().join("My Apps");
        let places = Places::new(&home, false, None);
        let places = places.choose("appdir", apps.to_str().unwrap()).unwrap();
        let context = Context {
            prefix: &prefix,
            places: &places,
            home: &home,
            user: "ada",
            linux: false,
            runner: &Nothing,
            library: &library,
            administrator: false,
            leave_open: false,
            no_commands: false,
            zap: false,
            vendor_programs: false,
            host: None,
        };
        let there = format!("\"{}/", library.display());
        let artifacts = json!(cask.artifacts)
            .to_string()
            .replace("\"/Library/", &there);
        let artifacts: Vec<Value> = serde_json::from_str(&artifacts).unwrap();
        let order = Order {
            token: &cask.token,
            version: &cask.version,
            artifacts: &artifacts,
            ..Order::default()
        };
        let mut consent = consent(cask, &context, &order)?;
        let here = dir.path().display().to_string();
        for command in &mut consent.commands {
            *command = command.replace(&here, "");
        }
        Some(consent)
    }

    /// The refusal of [`made`] on a Mac.
    fn reason(fields: Value) -> Option<String> {
        let prefix = Prefix::new(Path::new("/opt/homebrew"));
        refusal(&made(fields), &system(&prefix, false)).map(|e| e.to_string())
    }

    #[test]
    fn a_cask_is_read_as_homebrew_writes_it_elsewhere() {
        let (catalog, _) = mac();
        assert!(catalog.problems.is_empty(), "{:?}", catalog.problems);
        assert!(catalog.casks.iter().all(|c| c.unknown.is_empty()));

        let code = get(&catalog, "visual-studio-code");
        assert_eq!(code.names, ["Microsoft Visual Studio Code", "VS Code"]);
        assert!(code.auto_updates && code.depends_on.macos && !code.incompatible);
        assert_eq!(code.sha256.as_deref().map(str::len), Some(64));
        assert_eq!(
            code.artifacts[1..3],
            [
                json!({"app": ["Visual Studio Code.app"]}),
                json!({"binary": ["$APPDIR/Visual Studio Code.app/Contents/Resources/app/bin/code"]}),
            ]
        );
        assert_eq!(
            get(&catalog, "1password-cli").artifacts[1],
            json!({"generate_completions_from_executable": ["op", "completion", {
                "base_name": null, "shell_parameter_format": null,
                "shells": ["bash", "zsh", "fish"]
            }]})
        );
        assert_eq!(
            get(&catalog, "minecraft-server").steps("postflight_steps"),
            [&json!({
                "type": "write", "content": "eula=TRUE\n", "overwrite": true,
                "path": {"path": "{{HOMEBREW_PREFIX}}/etc/minecraft-server/eula.txt"}
            })]
        );

        let docker = get(&catalog, "docker-desktop");
        assert_eq!(docker.old_tokens, ["docker"]);
        assert_eq!(docker.depends_on.minimum_macos, Some(14));
        let abeezee = get(&catalog, "font-abeezee");
        assert_eq!(
            (abeezee.version.as_str(), &abeezee.sha256),
            ("latest", &None)
        );
        assert_eq!(abeezee.url_specs.only_path.as_deref(), Some("ofl/abeezee"));
        assert_eq!(
            get(&catalog, "beid-viewer").depends_on.casks,
            ["beid-token"]
        );
        assert_eq!(get(&catalog, "calhash").depends_on.exact_macos.len(), 7);
    }

    #[test]
    fn the_marks_of_the_catalog_are_removed() {
        let cask = made(json!({
            "url_kwargs": {":user_agent": ":fake", ":cookies": {":a": "b"}, ":using": ":post",
                           ":data": {"c": "\\:d"}, ":verified": "example.org/"},
            "container_args": {":type": ":naked", ":nested": "x.dmg"},
            "renames": [["X*.app", "X.app"]],
            "raw_artifacts": [[":zap"], [":preflight", ":empty_block"]],
            "disable_args": {":date": "2026-01-01", ":because": "the package is too old"},
        }));
        assert_eq!(cask.url_specs.user_agent.as_deref(), Some(":fake"));
        assert_eq!(cask.url_specs.cookies["a"], "b");
        assert_eq!(cask.url_specs.data["c"], ":d");
        assert_eq!(cask.url_specs.using.as_deref(), Some("post"));
        let container = cask.container.unwrap();
        assert_eq!(container.kind.as_deref(), Some("naked"));
        assert_eq!(container.nested.as_deref(), Some("x.dmg"));
        assert_eq!(cask.rename, [("X*.app".to_owned(), "X.app".to_owned())]);
        assert_eq!(
            cask.artifacts,
            [json!({"zap": []}), json!({"preflight": null})]
        );
        assert_eq!(cask.disabled.unwrap().because, "is too old");
    }

    #[test]
    fn a_catalog_with_something_new_can_be_used() {
        let tag = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
        let cask = |more: Value| {
            let mut raw = json!({"version": "1", "sha256": ":no_check",
                                 "url_args": ["https://example.org/x"]});
            raw.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            raw
        };
        let payload = json!({
            "metadata": {"bottle_tag": "x86_64_linux"},
            "formulae": {"good": {"stable_version": "1"}, "slash": {"stable_version": "1/2"}},
            "casks": {
                "new": cask(json!({"colour": "blue"})),
                "other": cask(json!({"colour": "red"})),
                "../bad": cask(json!({})),
                "sum": cask(json!({"sha256": "12"})),
                "version": cask(json!({"version": "1/2"})),
                "nothing": {},
            }
        });
        let catalog = Catalog::read(&payload.to_string(), &tag).unwrap();
        let tokens: Vec<&str> = catalog.casks.iter().map(|c| c.token.as_str()).collect();
        assert_eq!(tokens, ["new", "nothing", "other"]);
        assert!(get(&catalog, "nothing").incompatible && !get(&catalog, "new").incompatible);
        assert_eq!(catalog.problems.len(), 5, "{:?}", catalog.problems);
        assert!(catalog.problems[4].contains("`colour`"));
        // Homebrew publishes them all the same: their names are kept.
        assert_eq!(catalog.formulas.len(), 1);
        assert_eq!(catalog.unread, ["slash".to_owned()].into());
        let unread = ["../bad", "sum", "version"].map(str::to_owned);
        assert_eq!(catalog.unread_casks, unread.into());
    }

    #[test]
    fn a_cask_speaks_the_language_of_the_user() {
        let (catalog, _) = mac();
        let firefox = get(&catalog, "firefox");
        let lang = |languages: &[&str]| {
            let languages: Vec<String> = languages.iter().map(|&l| l.to_owned()).collect();
            let url = firefox.localised(&languages).unwrap().urls.remove(0);
            let mut parts = url.split('/').rev();
            parts.nth(1).unwrap().to_owned()
        };
        assert_eq!(lang(&["fr-FR", "en-GB"]), "fr");
        // The same exactly, before one that includes it; the first that can be served.
        assert_eq!(lang(&["es-AR"]), "es-AR");
        assert_eq!(lang(&["pt-BR"]), "pt-BR");
        assert_eq!(lang(&["pt-PT"]), "pt-PT");
        assert_eq!(lang(&["xx", "not a language", "fr"]), "fr");
        assert_eq!(lang(&["xx"]), "en-US");
        assert_eq!(lang(&[]), "en-US");
        let french = firefox.localised(&["fr".to_owned()]).unwrap();
        assert_ne!(french.sha256, firefox.sha256);
        assert_eq!(french.artifacts, firefox.artifacts);
        assert_eq!(Locale::parse("zh-Hant-TW").unwrap().script, Some("Hant"));
        assert!(Locale::parse("fr-").is_none() && Locale::parse("fr_FR").is_none());
    }

    #[test]
    fn what_can_be_installed_on_a_mac_is_decided() {
        let (catalog, _) = mac();
        let prefix = Prefix::new(Path::new("/opt/homebrew"));
        let mac = system(&prefix, false);
        let refused = |token: &str, system: &CaskSystem<'_>| {
            refusal(get(&catalog, token), system).map(|e| e.to_string())
        };
        for token in [
            "1password-cli",
            "appvolume",
            "docker-desktop",
            "dotnet-sdk@10",
            "firefox",
            "font-abeezee",
            "font-fira-code",
            "hummingbird",
            "kaleidoscope",
            "kicad",
            "minecraft-server",
            "ngrok",
            "visual-studio-code",
        ] {
            assert_eq!(refused(token, &mac), None, "{token}");
        }
        for (token, why) in [
            (
                "7777",
                "disabled it on 2026-09-01 because it does not pass the security",
            ),
            ("amd-power-gadget", "only for Intel processors"),
            (
                "mailtrackerblocker",
                "needs macOS 13 or earlier, and this Mac has macOS 26.1",
            ),
            ("koreader", "only for Linux"),
            ("ocenaudio", "in answer to a form"),
        ] {
            let said = refused(token, &mac).unwrap();
            assert!(said.contains(why), "{said}");
        }
        // Before the day it is disabled.
        let sooner = CaskSystem {
            today: "2026-08-31",
            ..mac
        };
        assert_eq!(refused("7777", &sooner), None);
        assert!(!get(&catalog, "dotnet-sdk@10").is_disabled(TODAY));
        let old = CaskSystem {
            macos: Some((13, 6)),
            ..mac
        };
        assert!(
            refused("docker-desktop", &old)
                .unwrap()
                .contains("needs macOS 14 or later")
        );
        let newer = CaskSystem {
            macos: Some((28, 0)),
            ..mac
        };
        assert!(
            refused("calhash", &newer)
                .unwrap()
                .contains("needs macOS 11, 12, 13")
        );
    }

    #[test]
    fn the_installers_of_vendors_wait_for_the_user() {
        let (catalog, _) = mac();
        let of = |token: &str| asked(get(&catalog, token)).unwrap();
        let temurin = of("temurin");
        assert!(temurin.needed && temurin.removal.is_empty());
        let [command] = &temurin.commands[..] else {
            panic!("{temurin:?}")
        };
        let start = "sudo /usr/bin/env LOGNAME=ada USER=ada USERNAME=ada /usr/sbin/installer -pkg \
                     /brew/Caskroom/temurin/";
        assert!(
            command.starts_with(start) && command.ends_with(" -target /"),
            "{command}"
        );
        let said = temurin.refusal().to_string();
        assert!(said.contains("formula openjdk"), "{said}");
        let said = of("battle-net").refusal().to_string();
        assert!(said.contains("/Battle.net-Setup.app"), "{said}");
        let script = made(json!({"raw_artifacts": [[":installer", {":script": {
            ":executable": "In stall.sh", ":args": ["--dir=$HOMEBREW_PREFIX"], ":sudo": true,
            ":input": ["y\n"],
        }}]]}));
        assert_eq!(
            asked(&script).unwrap().commands,
            [r"printf %s $'y\n' | sudo '/brew/Caskroom/x/1.0/In stall.sh' --dir=/brew"]
        );
    }

    /// What is told of it is what will be run, with the paths of this machine.
    #[test]
    fn what_an_application_runs_is_told_before() {
        let (catalog, _) = mac();
        let asks = |cask: &CaskEntry| {
            let asked = asked(cask).unwrap();
            assert!(asked.needed && asked.removal.is_empty());
            let (vendor, all) = (asked.vendor, asked.commands.clone());
            let BrewError::NeedsConsent { reason, commands } = asked.refusal() else {
                panic!("{}", cask.token)
            };
            assert_eq!(all, commands);
            (vendor, reason, commands)
        };
        let (vendor, reason, commands) = asks(get(&catalog, "kaleidoscope"));
        // The words by which the interfaces tell it from what only needs the password.
        assert!(
            vendor && reason.contains("a program of its vendor"),
            "{reason}"
        );
        assert_eq!(
            commands,
            [
                "'/My Apps/Kaleidoscope.app/Contents/Resources/Integration/scripts/\
                 install_ksdiff' '/My Apps/Kaleidoscope.app/Contents/MacOS' /brew/bin"
            ]
        );
        let (vendor, reason, commands) = asks(get(&catalog, "hummingbird"));
        assert!(!vendor && !reason.contains("vendor"), "{reason}");
        assert_eq!(
            commands,
            [
                "sudo /usr/sbin/chown -R -- root:staff /brew/Caskroom/hummingbird/2.1.0/\
              hummingbird-macos-*-2.1.0/hummingbird"
            ]
        );
        let (vendor, reason, commands) = asks(get(&catalog, "kicad"));
        assert!(!vendor && reason.contains("goes in /Library"), "{reason}");
        assert_eq!(
            commands[0],
            "sudo /bin/mkdir -p -- '/Library/Application Support/kicad'"
        );
        let moved = commands.last().unwrap();
        assert!(
            moved.starts_with("sudo /bin/mv -- /brew/Caskroom/kicad/")
                && moved.ends_with("/demos '/Library/Application Support/kicad/demos'"),
            "{commands:?}"
        );

        // In the order they are run, whatever they are.
        let all = made(json!({"version": "1.2.3", "raw_artifacts": [
            [":preflight_steps", {":steps": [
                {":type": "touch", ":path": {":path": "~/x"}},
                {":type": "run", ":command": {":path": "chflags-of-a-mac"},
                    ":args": ["nohidden", "{{staged_path}}/X y.app"]},
                {":type": "run", ":command": {":path": "x"},
                    ":guards": [{":condition": "on", ":value": "linux"}]},
            ]}],
            [":pkg", ["x.pkg", {":allow_untrusted": true, ":choices": [{"choiceIdentifier": "x"}]}]],
            [":artifact", ["In/a.x"], {":target": "/Library/Application Support/a b/a.x"}],
            [":postflight_steps", {":steps": [
                {":type": "run", ":command": {":base": "homebrew_prefix", ":path": "bin/x"},
                    ":args": ["{{version.major}}", "a b", "{{user}}", "*", "$APPDIR/x"],
                    ":env": {":A": "{{token}} c"}, ":sudo": true, ":network_access": true,
                    ":guards": [{":path": "~/.config/x y", ":condition": "if_exists"}]},
                {":type": "run", ":command": {":path": "/bin/x"}, ":env": {":A": "b c"}},
                {":type": "set_ownership", ":non_recursive": true, ":paths": [
                    {":path": "/usr/local/include"}, {":path": "~/.x"}]},
                {":type": "terminate_process", ":name": "coreaudiod", ":sudo": true},
                {":type": "terminate_process", ":name": "mine"},
            ]}],
        ]}));
        let (vendor, reason, commands) = asks(&all);
        assert!(vendor && reason.contains("installer package"), "{reason}");
        assert_eq!(
            commands,
            [
                "chflags-of-a-mac nohidden '/brew/Caskroom/x/1.2.3/X y.app'",
                "sudo /usr/bin/env LOGNAME=ada USER=ada USERNAME=ada /usr/sbin/installer -pkg \
                 /brew/Caskroom/x/1.2.3/x.pkg -target / -allowUntrusted -applyChoiceChangesXML \
                 choices.xml   # choices.xml: [{\"choiceIdentifier\":\"x\"}]",
                "sudo /bin/mkdir -p -- '/Library/Application Support/a b'",
                "sudo /bin/mv -- /brew/Caskroom/x/1.2.3/In/a.x \
                 '/Library/Application Support/a b/a.x'",
                "sudo /usr/bin/env A='x c' /brew/bin/x 1 'a b' ada '*' '$APPDIR/x'   \
                 # if '/home/.config/x y' is there",
                "A='b c' /bin/x",
                "sudo /usr/sbin/chown -- ada:staff /usr/local/include /home/.x   \
                 # unless it is ada's already",
                "sudo /usr/bin/killall coreaudiod",
            ]
        );
    }

    /// A terminal would show something else than what is run.
    #[test]
    fn nothing_hides_in_what_is_told() {
        const SLY: &str = "a\r\u{1b}[2K\u{202e}b\u{200b}c\u{a0}d\ne";
        let step = |step: Value| json!([":postflight_steps", {":steps": [step]}]);
        for stanza in [
            json!([":pkg", [SLY]]),
            json!([":pkg", ["x.pkg", {":choices": [{"a": SLY}]}]]),
            json!([":installer", {":manual": SLY}]),
            json!([":installer", {":script": {":executable": SLY}}]),
            json!([":installer", {":script": {":executable": "x", ":args": [SLY]}}]),
            json!([":installer", {":script": {":executable": "x", ":input": [SLY]}}]),
            json!([":artifact", ["x"], {":target": format!("/Library/Application Support/{SLY}")}]),
            step(json!({":type": "run", ":command": {":path": SLY}})),
            step(json!({":type": "run", ":command": {":path": "/x"}, ":args": [SLY]})),
            step(json!({":type": "run", ":command": {":path": "/x"}, ":env": {":A": SLY}})),
            step(json!({":type": "run", ":command": {":path": "/x"},
                        ":guards": [{":condition": "if_exists", ":path": format!("/{SLY}")}]})),
            step(json!({":type": "set_ownership", ":paths": [{":path": format!("/opt/{SLY}")}]})),
            step(json!({":type": "set_ownership",
                        ":paths": [{":base": "staged_path", ":path": format!("*{SLY}")}]})),
            step(json!({":type": "terminate_process", ":sudo": true, ":name": SLY})),
        ] {
            let cask =
                made(json!({"raw_artifacts": [stanza], "url_args": [format!("https://{SLY}")]}));
            let BrewError::NeedsConsent { reason, commands } = asked(&cask).unwrap().refusal()
            else {
                panic!("{stanza}")
            };
            let said = commands.concat();
            assert!(said.contains("202e") && said.contains("200b"), "{said}");
            for text in [said, reason] {
                let odd = |c: char| c.is_control() || (!c.is_ascii());
                assert!(!text.contains(odd), "{text:?}");
            }
        }
    }

    /// Accepted or not: it is not what the user is asked about.
    #[test]
    fn some_steps_are_refused_whatever_the_user_accepts() {
        let prefix = Prefix::new(Path::new("/opt/homebrew"));
        let agreed = system(&prefix, false);
        let artifacts = |artifacts: Value| {
            let cask = made(json!({ "raw_artifacts": artifacts }));
            refusal(&cask, &agreed).map(|e| e.to_string())
        };
        let step = |step: Value| artifacts(json!([[":postflight_steps", {":steps": [step]}]]));
        let run = |more: Value| {
            let mut all = json!({":type": "run", ":command": {":path": "/bin/x"}});
            let more = more.as_object().unwrap().clone();
            all.as_object_mut().unwrap().extend(more);
            step(all)
        };
        let owner =
            |path: &str| step(json!({":type": "set_ownership", ":paths": [{":path": path}]}));
        let target = |stanza: &str, target: &str| {
            artifacts(json!([[format!(":{stanza}"), ["x"], {":target": target}]]))
        };
        assert_eq!(run(json!({})), None);
        // What it brings there is its own, and what it holds.
        let driver = |path: &str| {
            let hal = "/Library/Audio/Plug-Ins/HAL";
            let given = json!({":type": "set_ownership",
                               ":paths": [{":path": path.replace("{hal}", hal)}]});
            artifacts(json!([
                [":artifact", ["X.driver"], {":target": format!("{hal}/X.driver")}],
                [":postflight_steps", {":steps": [given]}],
            ]))
        };
        assert_eq!(driver("{hal}/X.driver"), None);
        assert_eq!(driver("{hal}//X.driver/Contents"), None);
        for (said, why) in [
            (run(json!({":chdir": {":path": "/"}})), "has `chdir`"),
            (run(json!({":args": ["{{moon}}"]})), "`{{moon}}`"),
            (run(json!({":args": ["a", 1]})), "cannot be read"),
            (run(json!({":args": "a"})), "cannot be read"),
            (run(json!({":args": ["\u{1b}[2K"]})), "cannot be read"),
            (run(json!({":sudo": "if_needed"})), "cannot be read"),
            (run(json!({":env": {":-S x": "y"}})), "cannot be read"),
            (
                run(json!({":command": {":path": "../x"}})),
                "cannot be read",
            ),
            (
                run(json!({":command": {":path": "x", ":base": "moon"}})),
                "cannot be read",
            ),
            (run(json!({":guards": [{":condition": "moon"}]})), "`moon`"),
            (owner("/usr/local/lib"), "is not only its own"),
            (owner("/usr/local//LIB/"), "is not only its own"),
            (owner("/etc/x"), "is not only its own"),
            (owner("/Library/X/../../etc"), "is not only its own"),
            (owner("/Applications/*"), "is not only its own"),
            (owner("/Applications/*.app"), "is not only its own"),
            (owner("/Applications/Other.app"), "is not only its own"),
            (owner("{{appdir}}/Other.app"), "is not only its own"),
            (owner("{{appdir}}/{X,Other}.app"), "is not only its own"),
            (owner("/Library/X*/x"), "is not only its own"),
            (
                owner("/Library/Audio/Plug-Ins/HAL/Other.driver"),
                "is not only its own",
            ),
            (owner("/opt/other"), "is not only its own"),
            (driver("{hal}/Other.driver"), "is not only its own"),
            (driver("{hal}/X.driver.other"), "is not only its own"),
            (driver("{hal}"), "is not only its own"),
            (owner("{{HOMEBREW_PREFIX}}/Cellar/y"), "is not only its own"),
            (
                owner("{{HOMEBREW_PREFIX}}/caskroom/y"),
                "is not only its own",
            ),
            (
                step(json!({":type": "set_ownership", ":paths": [
                    {":base": "homebrew_prefix", ":path": "opt/y"}]})),
                "is not only its own",
            ),
            (
                step(json!({":type": "terminate_process", ":name": "-uada"})),
                "not the name of a program",
            ),
            (owner("~/"), "whole directory"),
            (
                step(json!({":type": "set_ownership", ":non_recursive": true,
                            ":paths": [{":path": "/Library/Java"}]})),
                "is not only its own",
            ),
            (
                step(
                    json!({":type": "set_ownership", ":paths": [{":path": "~/.x"}],
                            ":user": "a:b"}),
                ),
                "`user`",
            ),
            (
                step(json!({":type": "remove", ":sudo": true, ":paths": [{":path": "~/.x"}]})),
                "administrator",
            ),
            (target("artifact", "/Library/X"), "it writes in /Library/X"),
            (
                target("artifact", "/Library/Input Methods/"),
                "it writes in",
            ),
            (
                target("artifact", "/library/Input Methods/x"),
                "it writes in",
            ),
            (
                target("artifact", "/Library/application support"),
                "it writes in",
            ),
            (
                target("artifact", "/Library/java/JavaVirtualMachines"),
                "it writes in",
            ),
            (target("artifact", "/Library/X/../Y/z"), "it writes in"),
            (target("artifact", "/Library/X/../../etc/x"), "it writes in"),
            (target("artifact", "/System/Library/X/x"), "it writes in"),
            (target("binary", "/Library/X/x"), "it writes in"),
            (target("keyboard_layout", "/etc/x"), "it writes in"),
            (
                artifacts(json!([
                    [":app", ["X.app"]],
                    [":binary", ["/Applications/Y.app/x"]]
                ])),
                "does not contain",
            ),
        ] {
            let said = said.unwrap_or_else(|| panic!("{why}"));
            assert!(said.contains(why), "{why}: {said}");
        }
        for allowed in [
            artifacts(json!([
                [":pkg", ["x.pkg"]],
                [":postflight_steps", {":steps": [
                    {":type": "set_ownership", ":paths": [
                        {":path": "/Applications/MAMP"}, {":path": "/opt/X"},
                        {":path": "/usr/local/lib/pkgconfig"}, {":path": "/Library/X/x"}]}]}]
            ])),
            step(json!({":type": "set_ownership", ":non_recursive": true,
                        ":paths": [{":path": "/usr/local/include"}]})),
            artifacts(json!([
                [":app", ["X.app"]],
                [":postflight_steps", {":steps": [
                    {":type": "set_ownership", ":paths": [{":path": "{{appdir}}/X.app/x"}]}]}]
            ])),
            owner("{{staged_path}}/*/x-{{version}}"),
            owner("{{HOMEBREW_PREFIX}}/share/x"),
            step(
                json!({":type": "set_ownership", ":user": "root", ":group": "wheel",
                        ":paths": [{":base": "staged_path", ":path": "."}]}),
            ),
            target("input_method", "/Library/Input Methods/X.app"),
            target("keyboard_layout", "x.bundle"),
            artifacts(json!([
                [":app", ["X.app"]],
                [":binary", ["/Applications/X.app/x"]]
            ])),
        ] {
            assert_eq!(allowed, None);
        }
    }

    #[test]
    fn the_page_of_apache_leads_to_the_file() {
        let page = "https://www.apache.org/dyn/closer.lua?path=a/b-1.dmg";
        let known = json!({"url_args": [page], "sha256": "0".repeat(64)});
        assert_eq!(reason(known.clone()), None);
        assert_eq!(
            made(known).address().as_deref(),
            Some("https://www.apache.org/dyn/closer.lua?action=download&filename=a/b-1.dmg")
        );
        // Nothing would say that it is the right one.
        let unknown = reason(json!({"url_args": [page]})).unwrap();
        assert!(unknown.contains("one chooses a server"), "{unknown}");
        let plain = made(json!({}));
        assert_eq!(plain.address().as_ref(), plain.urls.first());
    }

    #[test]
    fn what_is_not_known_is_refused() {
        assert_eq!(reason(json!({})), None);
        let artifact = |artifact: Value| reason(json!({"raw_artifacts": [artifact]}));
        let step = |step: Value| artifact(json!([":postflight_steps", {":steps": [step]}]));
        for (said, why) in [
            (artifact(json!([":hologram", ["x"]])), "it uses `hologram`"),
            (
                artifact(json!([":app", ["X.app"], {":size": 1}])),
                "the option `size` of `app`",
            ),
            (artifact(json!([":postflight", ":empty_block"])), "in Ruby"),
            (artifact(json!([":app", ["../X.app"]])), "does not contain"),
            (
                artifact(json!([":app", ["X.app"], {":target": "$APPDIR/../X.app"}])),
                "it writes in",
            ),
            (
                artifact(json!([":app", ["X.app"], {":target": "~root/X.app"}])),
                "it writes in",
            ),
            (
                artifact(json!([":app", ["X.app"], {":target": "/usr/local/bin/x"}])),
                "it writes in",
            ),
            (artifact(json!([":app_image", ["x"]])), "for Linux"),
            (step(json!({":type": "dance"})), "`dance`"),
            (
                step(json!({":type": "touch", ":path": {":path": "~/x"}, ":mode": 1})),
                "`mode`",
            ),
            (
                step(json!({":type": "touch", ":path": {":path": "/etc/x"}})),
                "it writes in /etc/x",
            ),
            (
                step(json!({":type": "touch", ":path": {":path": "/tmp/x/y"}})),
                "it writes in /tmp/x/y",
            ),
            (
                step(json!({":type": "mkdir_p", ":path": {":path": "/tmp/x"}})),
                "it writes in /tmp/x",
            ),
            (
                step(json!({":type": "touch", ":path": {":path": "x"}})),
                "it writes in x",
            ),
            (
                step(json!({":type": "touch", ":guards": [{":condition": "moon"}]})),
                "`moon`",
            ),
            (
                reason(json!({"url_args": ["http://example.org/x"]})),
                "not protected",
            ),
            (reason(json!({"url_kwargs": {":using": ":svn"}})), "`svn`"),
            (
                reason(json!({"url_kwargs": {":trust_cert": true}})),
                "`trust_cert`",
            ),
            (
                reason(json!({"url_args": ["https://github.com/a/b.git"],
                              "url_kwargs": {":branch": "main"}})),
                "Git repository",
            ),
            (
                reason(json!({"depends_on_args": {":macos": ":moon"}})),
                "macOS `moon`",
            ),
            (
                reason(json!({"depends_on_args": {":gem": ["x"]}})),
                "a dependency on `gem`",
            ),
            (
                reason(json!({"container_args": {":password": "x"}})),
                "a container's `password`",
            ),
        ] {
            let said = said.unwrap_or_else(|| panic!("{why}"));
            assert!(said.contains(why), "{said}");
        }
        for allowed in [
            artifact(json!([":binary", ["x"], {":target": "/usr/local/bin/x"}])),
            artifact(json!([":artifact", ["x"], {":target": "$HOMEBREW_PREFIX/share/x"}])),
            artifact(json!([":artifact", ["x"], {":target": "/opt/homebrew/share/x"}])),
            step(json!({":type": "run", ":guards": [{":condition": "on", ":value": "linux"}]})),
            artifact(json!([":uninstall_preflight_steps", {":steps": [
                {":type": "set_ownership", ":paths": [{":path": "/Library/X"}]}
            ]}])),
        ] {
            assert_eq!(allowed, None);
        }
    }

    #[test]
    fn linux_has_fonts_commands_and_images() {
        let catalog = linux();
        let prefix = Prefix::new(Path::new("/home/linuxbrew/.linuxbrew"));
        let linux = system(&prefix, true);
        let there = [
            "1password-cli",
            "font-fira-code",
            "koreader",
            "zotero",
            "gcloud-cli",
        ];
        for token in there {
            assert!(refusal(get(&catalog, token), &linux).is_none(), "{token}");
        }
        let said = |cask: &CaskEntry| refusal(cask, &linux).unwrap().to_string();
        assert!(said(get(&catalog, "0-ad")).contains("only for macOS"));
        assert!(said(&made(json!({}))).contains("made for macOS (`app`)"));
    }

    #[test]
    fn what_a_cask_needs_comes_first() {
        let (mut catalog, tag) = mac();
        let mut token = made(json!({}));
        token.token = "needs".to_owned();
        token.depends_on.casks = vec!["firefox".to_owned(), "needs".to_owned()];
        let mut alone = token.clone();
        alone.token = "alone".to_owned();
        alone.depends_on.casks = vec!["nobody".to_owned()];
        catalog.casks.extend([token, alone]);
        let dir = TempDir::new("brew-cask-index");
        let path = dir.path().join("catalog.db");
        Index::write(&path, &catalog, &tag).unwrap();
        let index = Index::open(&path, &tag).unwrap().unwrap();
        let prefix = Prefix::new(dir.path());
        let mac = system(&prefix, false);
        let order = installable(&index, "needs", &mac).unwrap();
        let order: Vec<_> = order.into_iter().map(|c| c.token).collect();
        assert_eq!(order, ["firefox", "needs"]);
        // What it runs is for the user to accept: see `consent`.
        let order = installable(&index, "beid-viewer", &mac).unwrap();
        assert_eq!(order.len(), 2);
        let said = |token: &str| installable(&index, token, &mac).unwrap_err().to_string();
        assert!(said("alone").contains("`nobody`, which alone needs"));
    }

    #[test]
    fn another_version_is_a_newer_one() {
        let installed = |version: &str| survey::Cask {
            version: Some(version.to_owned()),
            tap: Some("homebrew/cask".to_owned()),
            ..survey::Cask::default()
        };
        let mut entry = made(json!({}));
        assert!(is_outdated(&installed("2.0"), &entry, false));
        assert!(!is_outdated(&installed("1.0"), &entry, true));
        entry.auto_updates = true;
        assert!(!is_outdated(&installed("0.9"), &entry, false));
        assert!(is_outdated(&installed("0.9"), &entry, true));
        entry.version = "latest".to_owned();
        assert!(!is_outdated(&installed("latest"), &entry, false));
        assert!(is_outdated(&installed("latest"), &entry, true));
        let elsewhere = survey::Cask {
            tap: Some("someone/tap".to_owned()),
            ..installed("0.9")
        };
        assert!(!is_outdated(&elsewhere, &entry, true));
        assert!(!is_outdated(&survey::Cask::default(), &entry, true));
    }

    #[test]
    fn a_path_leads_to_one_thing_of_the_cask() {
        let artifact = |artifact: Value| {
            let cask = made(json!({"raw_artifacts": [artifact]}));
            let prefix = Prefix::new(Path::new("/opt/homebrew"));
            refusal(&cask, &system(&prefix, false)).map(|e| e.to_string())
        };
        let step = |step: Value| artifact(json!([":postflight_steps", {":steps": [step]}]));
        let leaving =
            |step: Value| artifact(json!([":uninstall_preflight_steps", {":steps": [step]}]));
        let mut wrong = Vec::new();
        for refused in [
            // Nothing, or all there is.
            json!([":app"]),
            json!([":app", [""]]),
            json!([":app", ["./"]]),
            json!([":app", [1]]),
            json!([":app", ["X.app", "Y.app"]]),
            json!([":app", ["X.app"], {":target": 1}]),
            // The files of others.
            json!([":app", ["$APPDIR/Other.app"]]),
            json!([":artifact", ["$HOMEBREW_PREFIX/bin"], {":target": "~/bin"}]),
            json!([":artifact", ["$HOMEBREW_PREFIX/Caskroom/y/1/y"], {":target": "~/y"}]),
            // Whole directories of the user.
            json!([":app", ["X.app"], {":target": "~/"}]),
            json!([":app", ["X.app"], {":target": "/$HOME/."}]),
            json!([":app", ["X.app"], {":target": "/Applications/"}]),
            json!([":app", ["X.app"], {":target": "."}]),
            json!([":app", ["X.app"], {":target": "$APPDIR"}]),
            json!([":app", ["X.app"], {":target": "$HOMEBREW_PREFIX"}]),
            json!([":app", ["X.app"], {":target": "$HOMEBREW_PREFIXES/x"}]),
            json!([":app", ["X.app"], {":target": "/opt/homebrew"}]),
            json!([":binary", ["x"], {":target": "/usr/local/bin/"}]),
            // Nowhere.
            json!([":artifact", ["x"]]),
            json!([":artifact", ["x"], {":target": "x"}]),
            // Elsewhere than among the commands, or in the cask.
            json!([":command_wrapper", ["../x"], {":executable": "x"}]),
            json!([":command_wrapper", [".."], {":executable": "x"}]),
            json!([":command_wrapper", ["x"]]),
            json!([":generated_script", ["/etc/x"], {":content": "x"}]),
            json!([":generated_script", ["../x"], {":content": "x"}]),
            json!([":generated_script", ["x"]]),
            json!([":generate_completions_from_executable", ["x"], {":base_name": "../../x"}]),
            // Run with all the rights.
            json!([":pkg", ["/tmp/x.pkg"]]),
            json!([":pkg", ["../x.pkg"]]),
            json!([":pkg"]),
            json!([":installer", {":manual": "../X.app"}]),
            json!([":installer", {":script": {":executable": "../x", ":sudo": true}}]),
            json!([":installer", {":script": {":args": ["x"]}}]),
            json!([":installer", {":script": {":executable": "x", ":user": "root"}}]),
            json!([":installer"]),
        ] {
            let said = artifact(refused.clone());
            wrong.extend(said.is_none().then_some(refused));
        }
        for allowed in [
            json!([":app", ["X.app"], {":target": ""}]),
            json!([":app", ["a/X.app"], {":target": "b/X.app"}]),
            json!([":suite", ["$HOMEBREW_PREFIX/Caskroom/x/1.0"], {":target": "X"}]),
            json!([":artifact", ["x"], {":target": "~/x"}]),
            json!([":binary", ["$HOMEBREW_PREFIX/opt/y/bin/y"]]),
            json!([":command_wrapper", ["x"], {":executable": "$APPDIR/X.app/x"}]),
            json!([":pkg", ["a/x.pkg"]]),
            json!([":installer", {":manual": "$HOMEBREW_PREFIX/Caskroom/x/1.0/X.app"}]),
            json!([":installer", {":manual": "/Applications/X.app"}]),
            json!([":installer", {":script": {":executable": "x.sh", ":sudo": true}}]),
        ] {
            assert_eq!(artifact(allowed.clone()), None, "{allowed}");
        }

        let at = |base: &str, path: &str| json!({":base": base, ":path": path});
        let remove = |path: Value| json!({":type": "remove", ":paths": [path], ":recursive": true});
        for refused in [
            remove(json!({":path": "~/"})),
            remove(json!({":path": "~/*"})),
            remove(json!({":path": "{{HOMEBREW_PREFIX}}"})),
            remove(json!({":path": "{{appdir}}/"})),
            remove(json!({":path": "{{appdir}}/*"})),
            remove(json!({":path": "{{appdir}}s/x"})),
            remove(at("home", "")),
            remove(at("home", ".")),
            remove(at("appdir", "{*,.*}")),
            remove(at("homebrew_prefix", "bin/*")),
            remove(at("home", "Library/**")),
            json!({":type": "remove", ":recursive": true}),
            json!({":type": "mkdir_p"}),
            json!({":type": "move", ":source": at("staged_path", "x")}),
            json!({":type": "move", ":source": at("appdir", "."), ":target": at("home", "x")}),
        ] {
            let accepted = step(refused.clone()).is_none() || leaving(refused.clone()).is_none();
            wrong.extend(accepted.then_some(refused));
        }
        for refused in [
            // Every process.
            json!({":type": "terminate_process", ":name": "", ":match": "full"}),
            json!({":type": "terminate_process"}),
        ] {
            let said = leaving(refused.clone());
            wrong.extend(said.is_none().then_some(refused));
        }
        let unknown = json!({":type": "touch", ":path": at("home", "x"),
                             ":guards": [{":condition": "on", ":value": "sequoia"}]});
        wrong.extend(step(unknown.clone()).is_none().then_some(unknown));
        for allowed in [
            remove(at("staged_path", "*")),
            remove(at("home", ".x/*.log")),
            json!({":type": "move_contents", ":source": at("staged_path", "."),
                   ":target": at("staged_path", "X")}),
        ] {
            assert_eq!(step(allowed.clone()), None, "{allowed}");
        }
        assert_eq!(leaving(remove(json!({":path": "/Library/X"}))), None);

        for fields in [
            json!({"renames": [["X*.app", "../X.app"]]}),
            json!({"renames": [["/Applications/X.app", "X.app"]]}),
            json!({"container_args": {":nested": "../x.dmg"}}),
            json!({"url_kwargs": {":only_path": "/Applications"}}),
            json!({"url_args": ["https://www.apache.org/dyn/closer.lua?path=x.dmg"]}),
        ] {
            let said = reason(fields.clone());
            wrong.extend(said.is_none().then_some(fields));
        }
        let wrong: Vec<String> = wrong.iter().map(Value::to_string).collect();
        assert!(wrong.is_empty(), "accepted:\n{}", wrong.join("\n"));
    }

    #[test]
    fn the_home_directory_is_the_one_there_is() {
        let script = json!({"raw_artifacts": [[":installer", {":script": {
            ":executable": "x", ":args": ["/$HOME/My x", "/$HOME"]
        }}]]});
        let consent = asked(&made(script)).unwrap();
        assert_eq!(
            consent.commands,
            ["/brew/Caskroom/x/1.0/x '/home/My x' /home"]
        );
    }

    #[test]
    fn what_is_installed_already_is_not_needed_again() {
        let (mut catalog, tag) = mac();
        let mut needs = made(json!({}));
        needs.token = "needs".to_owned();
        // By its former name.
        needs.depends_on.casks = vec!["docker".to_owned()];
        catalog.casks.push(needs);
        let dir = TempDir::new("brew-cask-needs");
        let path = dir.path().join("catalog.db");
        Index::write(&path, &catalog, &tag).unwrap();
        let index = Index::open(&path, &tag).unwrap().unwrap();
        let prefix = Prefix::new(dir.path());
        let mac = system(&prefix, false);
        let order = |token: &str| -> Result<Vec<String>, BrewError> {
            let order = installable(&index, token, &mac)?;
            Ok(order.into_iter().map(|c| c.token).collect())
        };
        assert_eq!(order("needs").unwrap(), ["docker-desktop", "needs"]);

        // Homebrew ran the installer of one before.
        let both = ["beid-token", "beid-viewer"];
        assert_eq!(order("beid-viewer").unwrap(), both);
        for (room, token) in [("docker", "docker"), ("beid-token", "beid-token")] {
            let saved = dir.path().join("Caskroom").join(room);
            let saved = saved.join(".metadata/1/20260101000000.000/Casks");
            std::fs::create_dir_all(&saved).unwrap();
            std::fs::write(saved.join(format!("{token}.json")), "{}").unwrap();
        }
        assert_eq!(order("beid-viewer").unwrap(), ["beid-viewer"]);
        assert_eq!(order("needs").unwrap(), ["needs"]);
        // Asked for by name, it is answered.
        assert_eq!(order("docker-desktop").unwrap(), ["docker-desktop"]);
    }
}
