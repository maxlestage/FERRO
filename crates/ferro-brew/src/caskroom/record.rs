//! What Homebrew writes in `Caskroom/<token>/.metadata` about an installed cask, byte
//! for byte but for the version of what wrote it: this is all it reads to update or
//! remove it.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::{Value, json};

use super::{Context, Order};
use crate::BrewError;
use crate::fs::{Journal, failed, normalize, present};
use crate::receipt::FILE;
use crate::settings::shell_words;
use crate::version::compare;

/// The names of the directories a cask can be told to use, in the order of Homebrew,
/// with their places on macOS.
const MACOS: [(&str, &str); 16] = [
    ("appdir", "/Applications"),
    ("appimagedir", "~/Applications"),
    ("keyboard_layoutdir", "/Library/Keyboard Layouts"),
    ("colorpickerdir", "~/Library/ColorPickers"),
    ("prefpanedir", "~/Library/PreferencePanes"),
    ("qlplugindir", "~/Library/QuickLook"),
    ("mdimporterdir", "~/Library/Spotlight"),
    ("dictionarydir", "~/Library/Dictionaries"),
    ("fontdir", "~/Library/Fonts"),
    ("servicedir", "~/Library/Services"),
    ("input_methoddir", "~/Library/Input Methods"),
    ("internet_plugindir", "~/Library/Internet Plug-Ins"),
    (
        "audio_unit_plugindir",
        "~/Library/Audio/Plug-Ins/Components",
    ),
    ("vst_plugindir", "~/Library/Audio/Plug-Ins/VST"),
    ("vst3_plugindir", "~/Library/Audio/Plug-Ins/VST3"),
    ("screen_saverdir", "~/Library/Screen Savers"),
];

/// The few there are on Linux.
const LINUX: [(&str, &str); 5] = [
    ("vst_plugindir", "~/.vst"),
    ("vst3_plugindir", "~/.vst3"),
    ("fontdir", "~/.local/share/fonts"),
    ("appdir", "~/.config/apps"),
    ("appimagedir", "~/Applications"),
];

const LANGUAGES: &str = "languages";

/// Where things go: what Homebrew calls the configuration of a cask (`config.json`),
/// kept with it since it is removed from where it was put.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Places {
    home: PathBuf,
    default: Vec<(String, String)>,
    /// From `HOMEBREW_CASK_OPTS`.
    env: Vec<(String, String)>,
    /// What the user chose for this cask, kept from a version to the next.
    explicit: Vec<(String, String)>,
}

/// `~` as the home directory; the rest is kept.
pub(super) fn expand(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            normalize(&home.join(rest.trim_start_matches('/')))
        }
        _ => PathBuf::from(path),
    }
}

impl Places {
    /// Those of Homebrew. `data`: `XDG_DATA_HOME`, which only Linux has.
    pub fn new(home: &Path, linux: bool, data: Option<&Path>) -> Places {
        let table: &[(&str, &str)] = if linux { &LINUX } else { &MACOS };
        let default = table.iter().map(|(key, path)| {
            let path = match data {
                Some(data) if linux && *key == "fontdir" => data.join("fonts"),
                _ => expand(path, home),
            };
            ((*key).to_owned(), path.display().to_string())
        });
        // First, and empty: FERRO is told which language, it does not guess.
        let languages = (LANGUAGES.to_owned(), String::new());
        Places {
            home: home.to_path_buf(),
            default: std::iter::once(languages).chain(default).collect(),
            ..Places::default()
        }
    }

    /// With the languages of the user, best first.
    #[must_use]
    pub fn languages(mut self, languages: &[String]) -> Places {
        set(&mut self.default, LANGUAGES, languages.join(","));
        self
    }

    /// The languages to install an application in, best first: those that were chosen for it,
    /// then those of the user.
    pub fn spoken(&self) -> Vec<String> {
        let mut spoken: Vec<String> = Vec::new();
        for (key, languages) in [&self.explicit, &self.env, &self.default]
            .into_iter()
            .flatten()
        {
            if key == LANGUAGES {
                let languages = languages.split(',').map(str::trim);
                let new = languages.filter(|l| !l.is_empty() && !spoken.iter().any(|s| s == l));
                let new: Vec<String> = new.map(str::to_owned).collect();
                spoken.extend(new);
            }
        }
        spoken
    }

    /// With the options of `HOMEBREW_CASK_OPTS` (`--appdir=~/Applications`,
    /// `--language=fr`). The others are of no use here.
    #[must_use]
    pub fn options(mut self, options: &str) -> Places {
        for option in &shell_words(options) {
            let Some((name, value)) = option.split_once('=') else {
                continue;
            };
            let key = match name.trim_start_matches('-').replace('-', "_") {
                key if key == "language" => LANGUAGES.to_owned(),
                key => key,
            };
            if let Some(value) = self.accepted(&key, value) {
                set(&mut self.env, &key, value);
            }
        }
        self
    }

    /// With a directory the user chose.
    pub fn choose(mut self, key: &str, path: &str) -> Result<Places, BrewError> {
        match self.accepted(key, path) {
            Some(path) => set(&mut self.explicit, key, path),
            None => {
                return Err(BrewError::Refused(format!(
                    "`{key}` ({path}) is not a place where casks put something"
                )));
            }
        }
        Ok(self)
    }

    fn accepted(&self, key: &str, value: &str) -> Option<String> {
        if key == LANGUAGES {
            return Some(value.to_owned());
        }
        let path = expand(value, &self.home);
        let known = MACOS.iter().chain(&LINUX).any(|(known, _)| *known == key);
        (known && path.is_absolute()).then(|| normalize(&path).display().to_string())
    }

    /// Those an installed cask was put in; the ones it does not say are Homebrew's.
    pub(super) fn installed(&self, directories: &BTreeMap<String, String>) -> Places {
        let mut places = self.clone();
        for (key, path) in directories {
            if let Some(path) = self.accepted(key, path) {
                set(&mut places.explicit, key, path);
            }
        }
        places
    }

    /// With the choices made when an older version was installed.
    #[must_use]
    pub fn keeping(&self, chosen: &BTreeMap<String, String>) -> Places {
        let mut places = self.clone();
        for (key, path) in chosen {
            let new = !self.explicit.iter().any(|(known, _)| known == key);
            if let Some(path) = self.accepted(key, path).filter(|_| new) {
                set(&mut places.explicit, key, path);
            }
        }
        places
    }

    /// One there is on every system.
    pub(super) fn directory(&self, key: &str) -> &Path {
        self.find(key).unwrap_or(Path::new("/Applications"))
    }

    /// All of them.
    pub(super) fn directories(&self) -> impl Iterator<Item = &Path> {
        let levels = [&self.explicit, &self.env, &self.default].into_iter();
        let places = levels.flatten().filter(|(key, _)| key != LANGUAGES);
        places.map(|(_, path)| Path::new(path))
    }

    pub fn get(&self, key: &str) -> Option<PathBuf> {
        self.find(key).map(Path::to_path_buf)
    }

    fn find(&self, key: &str) -> Option<&Path> {
        [&self.explicit, &self.env, &self.default]
            .iter()
            .find_map(|level| level.iter().find(|(known, _)| known == key))
            .map(|(_, path)| Path::new(path))
    }

    /// Where the programs of a Linux desktop keep what they have (`XDG_DATA_HOME`).
    pub(super) fn data(&self, home: &Path) -> PathBuf {
        let fonts = self.default.iter().find(|(key, _)| key == "fontdir");
        let data = fonts.and_then(|(_, path)| Path::new(path).parent());
        data.map_or_else(|| home.join(".local/share"), Path::to_path_buf)
    }

    pub(super) fn json(&self) -> String {
        let part = |entries: &[_]| serde_json::to_string(&Level(entries)).unwrap_or_default();
        format!(
            r#"{{"default":{},"env":{},"explicit":{}}}"#,
            part(&self.default),
            part(&self.env),
            part(&self.explicit)
        )
    }
}

fn set(level: &mut Vec<(String, String)>, key: &str, value: String) {
    match level.iter_mut().find(|(known, _)| known == key) {
        Some((_, old)) => *old = value,
        None => level.push((key.to_owned(), value)),
    }
}

/// A part of `config.json`, in its order.
struct Level<'a>(&'a [(String, String)]);

impl Serialize for Level<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in self.0 {
            if key == LANGUAGES {
                let languages: Vec<&str> = value.split(',').filter(|l| !l.is_empty()).collect();
                map.serialize_entry(key, &languages)?;
            } else {
                map.serialize_entry(key, value)?;
            }
        }
        map.end()
    }
}

/// `YYYYmmddHHMMSS.LLL`, in the time of Greenwich.
pub(super) fn timestamp(now: Duration) -> String {
    let ([year, month, day], [hour, minute, second]) = date(now.as_secs());
    let millis = now.subsec_millis();
    format!("{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02}.{millis:03}")
}

/// The date and the time of a number of seconds since 1970.
pub(super) fn date(seconds: u64) -> ([u64; 3], [u64; 3]) {
    // Years that begin in March, so that the day of a leap year is their last one.
    let days = seconds / 86400 + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = era * 400 + year + u64::from(month <= 2);
    let time = seconds % 86400;
    ([year, month, day], [time / 3600, time / 60 % 60, time % 60])
}

/// `Caskroom/<token>/.metadata`.
pub(super) fn directory(context: &Context<'_>, token: &str) -> PathBuf {
    context.room(token).join(".metadata")
}

/// Whether an application that shows a version and a build has updated itself to what
/// `published` is, or further. `recorded` is what it showed once installed, as version
/// `installed` of the cask.
pub(super) fn is_ahead(
    (shown, build): (&str, Option<&str>),
    recorded: (Option<&str>, Option<&str>),
    installed: &str,
    published: &str,
) -> bool {
    /// `1.2.0` is `1.2`.
    fn numbers(version: &str) -> Option<Vec<u64>> {
        let numbers = version.split('.').map(|part| {
            let digits = part.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| part.parse().ok()).flatten()
        });
        let mut numbers = numbers.collect::<Option<Vec<u64>>>()?;
        while numbers.last() == Some(&0) {
            numbers.pop();
        }
        // `0` and `0.0` are those of an application that has none.
        (!numbers.is_empty()).then_some(numbers)
    }
    let unchanged = (Some(shown), build) == recorded;
    // Those of JetBrains: `IU-253.29346.138`.
    let build = build.map(|build| match build.split_once('-') {
        Some((product, number)) if product.bytes().all(|b| b.is_ascii_uppercase()) => number,
        _ => build,
    });
    let whole = |separator: &str| format!("{shown}{separator}{}", build.unwrap_or_default());
    if [shown, &whole(","), &whole("-")].contains(&published) {
        return true;
    }
    // As it was installed: it did not update itself.
    if unchanged {
        return false;
    }
    let mut parts = published.split(',');
    let first = parts.next().unwrap_or_default();
    let builds: Vec<Vec<u64>> = parts.filter_map(numbers).collect();
    let build = build.and_then(numbers);
    if shown == first {
        let build = build.unwrap_or_default();
        let mut alike = builds.iter().filter(|b| b.len() == build.len()).peekable();
        // Without a build one can compare: it is that version if it was not at first.
        return match alike.peek() {
            Some(_) => alike.any(|published| build >= *published),
            None => recorded.0.is_some_and(|recorded| recorded != shown),
        };
    }
    // Homebrew's number is another one, but the build is the same.
    if build.is_some_and(|build| build.len() > 1 && builds.contains(&build)) {
        return true;
    }
    // Both number it in the same way if they did when it was installed.
    let before = installed.split(',').next().unwrap_or_default();
    let (Some(now), Some(then), Some(next)) = (numbers(shown), numbers(before), numbers(first))
    else {
        return false;
    };
    let alike = match recorded.0 {
        Some(recorded) => numbers(recorded).is_some_and(|recorded| recorded == then),
        // Not written by an older Homebrew: at least it goes on from there.
        None => now[0] == then[0] || now[0] == next[0],
    };
    alike && now > next
}

/// The definition of the cask, as little as Homebrew keeps of it. Before anything is
/// installed: what has no definition is not an installed cask.
pub(super) fn definition(
    context: &Context<'_>,
    order: &Order<'_>,
    journal: &mut Journal,
) -> Result<(), BrewError> {
    let versioned = directory(context, order.token).join(order.version);
    let mut content = serde_json::Map::new();
    if let Some(only) = order.only_path {
        content.insert("url_specs".to_owned(), json!({ "only_path": only }));
    }
    let kept = uninstall_artifacts(context, order.artifacts);
    let apps = order
        .artifacts
        .iter()
        .filter(|a| a.get("app").is_some())
        .count();
    let updates_itself = order.auto_updates && order.version != "latest" && apps == 1;
    if updates_itself && kept.len() < order.artifacts.len() {
        // What the receipt leaves out, for the day it is compared with a newer one.
        let all = order
            .artifacts
            .iter()
            .map(|artifact| replaced(context, artifact));
        content.insert("artifacts".to_owned(), all.collect());
    } else if kept.is_empty() {
        content.insert("artifacts".to_owned(), json!([]));
    }
    let stamped = versioned.join(timestamp(order.now)).join("Casks");
    let file = stamped.join(format!("{}.json", order.token));
    journal
        .create_dir_all(&stamped)
        .map_err(failed("create", &stamped))?;
    write(journal, &file, &pretty(&content)?)
}

/// The rest, when everything is in place.
pub(super) fn receipt(
    context: &Context<'_>,
    order: &Order<'_>,
    versions: Option<(Option<String>, Option<String>)>,
    journal: &mut Journal,
) -> Result<(), BrewError> {
    let directory = directory(context, order.token);
    write(
        journal,
        &directory.join("config.json"),
        &context.places.json(),
    )?;
    let (short, build) = versions.unwrap_or_default();
    let receipt = Receipt {
        homebrew_version: order.homebrew_version,
        loaded_from_api: order.tap_file.is_none(),
        loaded_from_internal_api: false,
        uninstall_flight_blocks: false,
        installed_on_request: order.on_request,
        time: order.now.as_secs(),
        runtime_dependencies: Needed {
            cask: dependencies(order.casks, false),
            formula: dependencies(order.formulas, true),
        },
        source: Source {
            tap: order.tap,
            tap_git_head: order.tap_git_head,
            version: order.version,
            path: order.tap_file,
            bundle_short_version: short,
            bundle_version: build,
        },
        arch: order.arch,
        uninstall_artifacts: uninstall_artifacts(context, order.artifacts),
        built_on: None,
    };
    write(journal, &directory.join(FILE), &pretty(&receipt)?)?;
    let digest = directory.join("LATEST_DOWNLOAD_SHA256");
    match order.digest.filter(|_| order.version == "latest") {
        Some(sha256) => write(journal, &digest, sha256),
        None if present(&digest) => journal.remove(&digest).map_err(failed("remove", &digest)),
        None => Ok(()),
    }
}

#[derive(serde::Serialize)]
struct Receipt<'a> {
    homebrew_version: &'a str,
    loaded_from_api: bool,
    loaded_from_internal_api: bool,
    uninstall_flight_blocks: bool,
    installed_on_request: bool,
    time: u64,
    runtime_dependencies: Needed<'a>,
    source: Source<'a>,
    arch: &'a str,
    uninstall_artifacts: Vec<Value>,
    built_on: Option<Value>,
}

#[derive(serde::Serialize)]
struct Needed<'a> {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    cask: Vec<Dependency<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    formula: Vec<Dependency<'a>>,
}

#[derive(serde::Serialize)]
struct Dependency<'a> {
    full_name: &'a str,
    version: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pkg_version: Option<&'a str>,
    declared_directly: bool,
}

#[derive(serde::Serialize)]
struct Source<'a> {
    tap: &'a str,
    tap_git_head: Option<&'a str>,
    version: &'a str,
    path: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bundle_short_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bundle_version: Option<String>,
}

fn dependencies(list: &[(String, String, bool)], formulas: bool) -> Vec<Dependency<'_>> {
    list.iter()
        .map(|(name, version, direct)| {
            let (base, revision) = crate::version::split(version);
            Dependency {
                full_name: name,
                version: if formulas { base } else { version },
                revision: formulas.then_some(revision),
                pkg_version: formulas.then_some(version),
                declared_directly: *direct,
            }
        })
        .collect()
}

/// An artifact with its paths, as Homebrew writes it.
fn replaced(context: &Context<'_>, artifact: &Value) -> Value {
    match artifact {
        Value::String(text) => Value::String(context.replaced(text)),
        Value::Array(items) => items.iter().map(|item| replaced(context, item)).collect(),
        Value::Object(map) => {
            let entry = |(key, value): (&String, &Value)| (key.clone(), replaced(context, value));
            map.iter().map(entry).collect()
        }
        other => other.clone(),
    }
}

/// What there will be to remove. The place of an artifact is found again from it.
pub(super) fn uninstall_artifacts(context: &Context<'_>, artifacts: &[Value]) -> Vec<Value> {
    artifacts
        .iter()
        .filter(|artifact| {
            let only_installs = ["pkg", "installer", "generated_script", "stage_only"];
            !only_installs
                .iter()
                .any(|kind| artifact.get(kind).is_some())
        })
        .map(|artifact| {
            let mut artifact = replaced(context, artifact);
            if let Some(map) = artifact.as_object_mut().filter(|map| map.len() > 1) {
                map.remove("target");
            }
            artifact
        })
        .collect()
}

fn pretty(value: &impl serde::Serialize) -> Result<String, BrewError> {
    serde_json::to_string_pretty(value).map_err(|e| BrewError::Refused(e.to_string()))
}

fn write(journal: &mut Journal, path: &Path, content: &str) -> Result<(), BrewError> {
    journal
        .write(path, content.as_bytes())
        .map_err(failed("write", path))
}

/// Whether an application that updates itself is older than `published`, by the rules of
/// Homebrew: it upgrades those that did not do it by themselves. The same words as
/// [`is_ahead`]; when nothing is sure, it is not.
pub(super) fn is_behind(
    shown: (Option<&str>, Option<&str>),
    recorded: (Option<&str>, Option<&str>),
    installed: &str,
    published: &str,
) -> bool {
    let usable = |version: &&str| !matches!(*version, "" | "0" | "0.0");
    let (short, whole_build) = (shown.0.filter(usable), shown.1.filter(usable));
    if short.is_none() && whole_build.is_none() {
        return false;
    }
    let joined = |build: Option<&str>, separator: &str| {
        let parts: Vec<&str> = short.into_iter().chain(build).collect();
        parts.join(separator)
    };
    let offered: Vec<&str> = published.split(',').collect();
    let (first, builds) = (offered[0], &offered[1..]);
    let numbered = !builds.is_empty() && builds.iter().all(|build| is_plain(build));
    // Those of JetBrains: `IU-253.29346.138`.
    let build = whole_build.map(|build| match build.split_once('-') {
        Some((product, number))
            if numbered
                && !product.is_empty()
                && product.bytes().all(|b| b.is_ascii_uppercase())
                && is_plain(number) =>
        {
            number
        }
        _ => build,
    });
    if short == Some(published)
        || whole_build == Some(published)
        || [",", "-"]
            .map(|by| joined(whole_build, by))
            .contains(&published.to_owned())
        || numbered && builds.len() == 1 && joined(build, ",") == published
    {
        return false;
    }
    let by_short = order(short, first);
    if !builds.is_empty() && by_short == Some(Ordering::Equal) {
        let found: Vec<_> = builds.iter().map(|one| order(build, one)).collect();
        if found.iter().any(|one| one.is_some_and(Ordering::is_ge)) {
            return false;
        }
        if found.iter().all(|one| *one == Some(Ordering::Less)) {
            return true;
        }
    }
    // As it was installed, or as it was recorded: these versions are numbered alike.
    let mut parts = installed.split(',');
    let (then, then_build) = (parts.next(), parts.next());
    let is_recorded =
        then_build.is_some() && then == short && [whole_build, build].contains(&then_build);
    if shown == recorded || is_recorded {
        return is_older(installed, &offered);
    }

    let against = |version: Option<&str>| -> Vec<Ordering> {
        offered
            .iter()
            .filter_map(|one| order(version, one))
            .collect()
    };
    // `2.61-2057`: the two of them in one.
    if short.is_some() && build.is_some() {
        let found = against(Some(&joined(build, "-")));
        if found.contains(&Ordering::Equal)
            || !found.is_empty() && !found.contains(&Ordering::Less)
            || found.is_empty() && short == first.rsplit_once('-').map(|(before, _)| before)
        {
            return false;
        }
    }
    if order(build, first) == Some(Ordering::Equal) {
        return false;
    }
    if let Some(by_short) = by_short {
        return by_short.is_lt();
    }
    if builds.is_empty() && short == Some(installed) {
        return compare(installed, first).is_lt();
    }
    let found = against(build);
    if found.contains(&Ordering::Equal) {
        return false;
    }
    let now: Vec<&str> = short
        .map(|short| short.split('.').collect())
        .unwrap_or_default();
    let next: Vec<&str> = first.split('.').collect();
    // A single number may be that of the build: this one says more, when it can.
    if found.is_empty() || now.len() > 1 && next.len() > 1 {
        let pairs = now
            .iter()
            .zip(&next)
            .map_while(|(a, b)| number(a).zip(number(b)));
        match pairs.map(|(a, b)| a.cmp(&b)).find(|one| one.is_ne()) {
            Some(Ordering::Greater) => return false,
            Some(Ordering::Less) => return found.iter().all(|one| one.is_lt()),
            _ => {}
        }
    }
    found.contains(&Ordering::Less)
}

/// `4.1.4`: the only ones that can be ordered for sure.
fn is_plain(version: &str) -> bool {
    version
        .split('.')
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

fn number(part: &str) -> Option<u128> {
    let digits = part.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| part.parse().ok()).flatten()
}

/// Versions of as many parts, compared; the others are not numbered alike.
fn order(one: Option<&str>, other: &str) -> Option<Ordering> {
    let one = one.filter(|one| !one.trim().is_empty() && !other.trim().is_empty())?;
    let parts = |version: &str| version.trim_end_matches('.').split('.').count();
    (parts(one) == parts(other)).then(|| compare(one, other))
}

/// Whether the version `installed` of a cask is older than the one `offered`.
fn is_older(installed: &str, offered: &[&str]) -> bool {
    let mut parts = installed.split(',');
    let (short, build) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    let (first, builds) = (offered[0], &offered[1..]);
    if short.is_empty() || build.is_empty() || first.is_empty() || builds.is_empty() {
        return compare(installed, &offered.join(",")).is_lt();
    }
    match compare(short, first) {
        Ordering::Equal => builds.iter().all(|one| compare(build, one).is_lt()),
        by_short => by_short.is_lt(),
    }
}
