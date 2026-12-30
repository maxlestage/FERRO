//! Versions a registry withdraws: `formulas/<package>/<version>.withdrawn` in place of the
//! formula, or `all.withdrawn` for the whole package. The file says when and why, so that
//! those who have the version are told, and nobody is given it again.
//!
//! It is signed as the formulas are, by whoever signs those of its package, and gives no
//! other right: it is about one package, of its own registry. What it says is text of
//! others, shown to people who may act on it: it is cleaned when it is read, and refused
//! when it is signed. A FERRO that does not know these files sees a version that has gone.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};

use ferro_model::{Dependency, Formula, PackageName, Version, parse_date, parse_version};
use ferro_security::printable;
use serde::{Deserialize, Serialize};

use crate::TrustError;
use crate::manifest::{declared_delegation, files_of, io};

const SCHEMA: u32 = 1;
/// The version of a file that withdraws the whole package.
const ALL: &str = "*";
pub const EXTENSION: &str = "withdrawn";
const WRITTEN_BY: &str =
    "# Written by `ferro tap withdraw`: `ferro tap withdraw --undo` takes it back.\n";
/// The most characters of a reason.
const LONGEST: usize = 300;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// It does not work as it should.
    #[default]
    Broken,
    /// It harms who has it, or lets others do it.
    Dangerous,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Broken => "broken",
            Severity::Dangerous => "dangerous",
        }
    }
}

/// A version, or a package, that its registry withdrew.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Withdrawal {
    pub name: String,
    /// `*`: every version.
    pub version: String,
    pub date: String,
    pub severity: Severity,
    pub reason: String,
    /// The version to use in its place: one of this package that the registry offers.
    pub instead: Option<String>,
    /// The SHA-256 of what the formula of each version gave, to know whether the same is
    /// published again.
    #[serde(skip)]
    pub published: Published,
}

/// By version, the SHA-256 of what its formula gave.
pub type Published = BTreeMap<String, Vec<String>>;

/// The file. What it does not know is ignored, so that later ones can say more.
#[derive(Serialize, Deserialize)]
struct Written {
    schema: u32,
    name: String,
    version: String,
    date: String,
    severity: String,
    reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    instead: Option<String>,
    /// Of the version withdrawn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    artifacts: Vec<String>,
    /// Of each version, when the whole package is withdrawn.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    versions: Published,
}

/// Whether a word is an address, or has one: nobody is sent anywhere by a withdrawal.
fn is_address(word: &str) -> bool {
    // Letters of a full width are read as the others.
    let word: String = word
        .chars()
        .map(|c| match c {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            '\u{3002}' | '\u{ff61}' | '\u{2024}' | '\u{fe52}' | '\u{a4f8}' => '.',
            '\u{2044}' | '\u{2215}' | '\u{29f8}' | '\u{2571}' | '\u{27cb}' => '/',
            '\u{2236}' | '\u{fe55}' | '\u{a789}' | '\u{fe13}' => ':',
            '\u{fe6b}' => '@',
            c => c,
        })
        .collect::<String>()
        .to_lowercase();
    if word.contains(":/") || word.contains("mailto:") || word.contains("www.") {
        return true;
    }
    let ipv6 = |text: &str| text.parse::<Ipv6Addr>().is_ok();
    let bracketed = word
        .split_once('[')
        .and_then(|(_, rest)| rest.split_once(']'));
    if bracketed.is_some_and(|(inside, _)| ipv6(inside)) {
        return true;
    }
    let host = |text: &str| {
        let text = text.trim_end_matches('.');
        let named = text.rsplit_once('.').is_some_and(|(name, end)| {
            !name.is_empty()
                && end.chars().count() >= 2
                && end.chars().all(|c| c.is_alphanumeric() || c == '-')
                && end.chars().any(char::is_alphabetic)
        });
        named || text.parse::<Ipv4Addr>().is_ok()
    };
    // What a name is made of, then what is around it: what follows says that it is a place.
    let part = |c: char| c.is_alphanumeric() || c == '.' || c == '-' || c == '_';
    let mut before = None;
    let mut rest = word.as_str();
    while let Some(start) = rest.find(part) {
        before = rest[..start].chars().next_back().or(before);
        let place = rest[..start].ends_with("//");
        let name = &rest[start..];
        let end = name.find(|c| !part(c)).unwrap_or(name.len());
        let (name, after) = name.split_at(end);
        let followed = after.starts_with(['/', ':', '?', '#', '\\'])
            && after[1..].starts_with(|c: char| c.is_alphanumeric() || "/?#[%~".contains(c));
        // Inside a path (`etc/tool.conf/x`), it is a file.
        if host(name) && (place || before == Some('@') || (followed && before != Some('/'))) {
            return true;
        }
        before = None;
        rest = after;
    }
    false
}

/// What looks like the quotes a reason is shown between.
fn is_quote(c: char) -> bool {
    matches!(
        c,
        '"' | '\u{ab}' | '\u{bb}' | '\u{2ba}' | '\u{2dd}' | '\u{2ee}' | '\u{5f4}'
        | '\u{201c}'..='\u{201f}' | '\u{2033}' | '\u{2034}' | '\u{2036}' | '\u{2037}'
        | '\u{275d}' | '\u{275e}' | '\u{276e}' | '\u{276f}' | '\u{2e42}' | '\u{3003}'
        | '\u{301d}'..='\u{301f}' | '\u{ff02}' | '\u{1f676}'..='\u{1f678}'
    )
}

/// What looks like the backquotes that FERRO writes its commands between.
fn is_backquote(c: char) -> bool {
    matches!(
        c,
        '`' | '\u{b4}' | '\u{2ca}' | '\u{2cb}' | '\u{1fef}' | '\u{1ffd}' | '\u{2035}' | '\u{ff40}'
    )
}

/// The reason as it is shown between quotes, whatever is in the file: it closes none of
/// them, and has no command as FERRO writes them.
fn shown(reason: &str) -> String {
    let line = printable(reason, LONGEST * 2);
    let words = line.split(' ').map(|word| match is_address(word) {
        true => "(address left out)",
        false => word,
    });
    let mut text = String::new();
    for c in words.collect::<Vec<_>>().join(" ").chars() {
        let c = if is_quote(c) || is_backquote(c) {
            '\''
        } else {
            c
        };
        // Two single ones look like a double one.
        let single = |c: char| matches!(c, '\'' | '\u{2018}'..='\u{201b}' | '\u{2032}' | '\u{2bc}');
        if !(single(c) && text.ends_with(single)) {
            text.push(c);
        }
    }
    match printable(&text, LONGEST) {
        line if line.is_empty() => "no reason given".to_owned(),
        line => line,
    }
}

/// What is wrong with a reason about to be signed.
fn check_reason(reason: &str) -> Result<(), String> {
    if reason.trim().is_empty() {
        return Err("it needs a reason: those who have the version read it".to_owned());
    }
    if reason.chars().count() > LONGEST {
        return Err(format!("its reason has more than {LONGEST} characters"));
    }
    if reason.split_whitespace().any(is_address) {
        return Err(
            "its reason has an address: FERRO sends nobody anywhere, and would leave it out"
                .to_owned(),
        );
    }
    if shown(reason) != reason {
        return Err(
            "its reason must be one line of plain text, without double quotes, backquotes nor characters that are not seen"
                .to_owned(),
        );
    }
    Ok(())
}

/// A version, written as it is shown: what is around it would be shown too.
pub(crate) fn check_version(text: &str) -> Result<Version, String> {
    let shown = printable(text, 100);
    let version = parse_version(text).map_err(|e| printable(&e.to_string(), 200))?;
    match shown == text {
        true => Ok(version),
        false => Err(format!("`{shown}` is not written as a version")),
    }
}

impl Withdrawal {
    fn parse(text: &str) -> Result<Written, String> {
        #[derive(Deserialize)]
        struct First {
            schema: u32,
        }
        let message = |e: toml::de::Error| printable(e.message(), 200);
        let first: First = toml::from_str(text).map_err(message)?;
        if first.schema != SCHEMA {
            return Err(format!("schema {} needs a newer ferro", first.schema));
        }
        let written: Written = toml::from_str(text).map_err(message)?;
        PackageName::new(&written.name).map_err(|e| printable(&e.to_string(), 200))?;
        if written.version != ALL {
            check_version(&written.version)?;
        }
        if parse_date(&written.date).map(ferro_model::format_date) != Some(written.date.clone()) {
            return Err(format!("`{}` is not a date", printable(&written.date, 40)));
        }
        Ok(written)
    }

    /// From the content of its file, where the text is made fit to be shown.
    pub fn read(text: &str) -> Result<Withdrawal, String> {
        let written = Withdrawal::parse(text)?;
        let mut published = written.versions;
        if !written.artifacts.is_empty() {
            published.insert(written.version.clone(), written.artifacts);
        }
        Ok(Withdrawal {
            name: written.name,
            version: written.version,
            date: written.date,
            // A word of a later FERRO: the worst is assumed.
            severity: match written.severity.as_str() {
                "broken" => Severity::Broken,
                _ => Severity::Dangerous,
            },
            reason: shown(&written.reason),
            instead: written
                .instead
                .filter(|version| check_version(version).is_ok()),
            published,
        })
    }

    /// The text of a file that says the same, for [`read`](Self::read).
    pub fn to_text(&self) -> Result<String, String> {
        let mut versions = self.published.clone();
        let written = Written {
            schema: SCHEMA,
            name: self.name.clone(),
            version: self.version.clone(),
            date: self.date.clone(),
            severity: self.severity.as_str().to_owned(),
            reason: self.reason.clone(),
            instead: self.instead.clone(),
            artifacts: versions.remove(&self.version).unwrap_or_default(),
            versions,
        };
        toml::to_string(&written).map_err(|e| e.to_string())
    }

    /// The same, for whoever is about to sign it as `path`: nothing is made good.
    pub fn check(text: &str, path: &str) -> Result<Withdrawal, String> {
        let written = Withdrawal::parse(text)?;
        let version = Some(written.version.as_str()).filter(|version| *version != ALL);
        let file = file_of(&written.name, version);
        if path.rsplit('/').next() != file.rsplit('/').next() {
            return Err(format!("what it withdraws is written in {file}"));
        }
        if !["broken", "dangerous"].contains(&written.severity.as_str()) {
            return Err("its severity must be `broken` or `dangerous`".to_owned());
        }
        check_reason(&written.reason)?;
        if let Some(instead) = &written.instead {
            check_version(instead)?;
        }
        Withdrawal::read(text)
    }

    /// Whether it is about the whole package.
    pub fn is_whole(&self) -> bool {
        self.version == ALL
    }

    /// Whether it is about this version of `name`.
    pub fn covers(&self, name: &str, version: &str) -> bool {
        self.name == name
            && (self.is_whole()
                || self.version == version
                || matches!(
                    (parse_version(&self.version), parse_version(version)),
                    (Ok(a), Ok(b)) if a == b
                ))
    }

    pub fn covers_formula(&self, formula: &Formula) -> bool {
        self.covers(&formula.package.name, &formula.package.version)
    }

    /// The SHA-256 of what `version` gave when it was withdrawn, if it is known.
    pub fn gave(&self, version: &str) -> Option<&[String]> {
        let version = parse_version(version).ok()?;
        let mut all = self.published.iter();
        all.find(|(of, _)| parse_version(of).is_ok_and(|of| of == version))
            .map(|(_, artifacts)| artifacts.as_slice())
    }

    /// What happened, to follow the name of the package: who, what, when, why.
    pub fn told(&self, registry: &str) -> String {
        match self.is_whole() {
            true => self.told_of(registry, "it"),
            false => self.told_of(registry, &self.version),
        }
    }

    /// The same, with other words for the version.
    pub fn told_of(&self, registry: &str, what: &str) -> String {
        let instead = self.instead.as_ref();
        let instead = instead.map(|version| format!("; use {version} instead"));
        format!(
            "registry `{registry}` withdrew {what} on {} as {}: \"{}\"{}",
            self.date,
            self.severity.as_str(),
            self.reason,
            instead.unwrap_or_default()
        )
    }
}

/// The SHA-256 of all that a formula gives.
pub fn artifacts(formula: &Formula) -> Vec<String> {
    let source = formula.source.iter().filter_map(|s| s.sha256.as_deref());
    let binaries = formula.binaries.iter().map(|b| b.sha256.as_str());
    let mut all: Vec<String> = source
        .chain(binaries)
        .map(str::to_ascii_lowercase)
        .collect();
    all.sort();
    all.dedup();
    all
}

/// Takes away what is withdrawn from `formulas`, then keeps the advice of `withdrawals`
/// only where it names a version of the package that can be had here.
pub(crate) fn apply(formulas: &mut Vec<Formula>, withdrawals: &mut [Withdrawal]) {
    if withdrawals.is_empty() {
        return;
    }
    // Each version is read once: a registry can have thousands of both.
    let mut gone: HashMap<&str, (bool, HashSet<Version>)> = HashMap::new();
    for withdrawal in withdrawals.iter() {
        let (whole, versions) = gone.entry(&withdrawal.name).or_default();
        *whole |= withdrawal.is_whole();
        versions.extend(parse_version(&withdrawal.version));
    }
    let mut offered: HashMap<String, HashSet<Version>> = HashMap::new();
    formulas.retain(|formula| {
        let Some((whole, versions)) = gone.get(formula.package.name.as_str()) else {
            return true;
        };
        let version = parse_version(&formula.package.version).ok();
        if *whole || version.as_ref().is_some_and(|v| versions.contains(v)) {
            return false;
        }
        let name = formula.package.name.clone();
        offered.entry(name).or_default().extend(version);
        true
    });
    drop(gone);
    for withdrawal in withdrawals {
        let offered = offered.get(&withdrawal.name);
        withdrawal.instead = withdrawal.instead.take().filter(|version| {
            let version = parse_version(version).ok();
            offered.is_some_and(|all| version.is_some_and(|v| all.contains(&v)))
        });
    }
}

/// What `ferro tap withdraw` did.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Withdrew {
    pub withdrawal: Withdrawal,
    /// The file written, or that went, from the registry's root.
    pub file: String,
    /// The formulas it takes the place of, and the other files that were about the same.
    pub removed: Vec<String>,
    /// The withdrawals of the package whose advice was a version that has gone: it is the
    /// one given now, or none.
    pub adjusted: Vec<String>,
    /// The packages of the registry that needed what has gone, and that no version left of
    /// it answers.
    pub needed_by: Vec<String>,
    /// Taken back: the file that still withdraws it, with the rest of the package.
    pub still: Option<String>,
    /// The delegation whose keys sign for this package.
    pub delegation: Option<String>,
}

/// What to withdraw: a version of a package of a registry, or all of them.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Request<'a> {
    pub name: &'a str,
    /// `None`: the whole package.
    pub version: Option<&'a str>,
    pub severity: Severity,
    pub reason: &'a str,
    pub instead: Option<&'a str>,
}

/// The formulas of `name` in a registry being written, by their file.
fn formulas_of(directory: &Path, name: &str) -> Result<Vec<(String, Formula)>, TrustError> {
    let files = files_of(directory)?;
    let formulas = files
        .into_iter()
        .filter(|(path, _)| crate::is_formula(path));
    Ok(formulas
        .filter_map(|(path, file)| Some((path, ferro_formula::load(&file).ok()?)))
        .filter(|(_, formula)| formula.package.name == name)
        .collect())
}

/// The withdrawals of `name` in a registry being written, with their files.
fn withdrawals_of(
    directory: &Path,
    name: &str,
) -> Result<Vec<(String, PathBuf, Withdrawal)>, TrustError> {
    let files = files_of(directory)?.into_iter();
    Ok(files
        .filter(|(file, _)| crate::is_withdrawal(file))
        .filter_map(|(file, path)| {
            let withdrawal = Withdrawal::read(&crate::read_text(&path).ok()?).ok()?;
            Some((file, path, withdrawal))
        })
        .filter(|(_, _, withdrawal)| withdrawal.name == name)
        .collect())
}

/// Puts a withdrawal in place of the formulas it is about, in the registry in `directory`.
/// It counts once the registry is signed again, like any change.
pub fn withdraw(directory: &Path, what: &Request<'_>, now: i64) -> Result<Withdrew, TrustError> {
    let refused = |problem: String| TrustError::Withdrawal(problem);
    if !crate::is_registry(directory) {
        return Err(TrustError::NotARegistry(directory.display().to_string()));
    }
    let name = PackageName::new(what.name).map_err(|e| refused(e.to_string()))?;
    let name = name.as_str();
    let wanted = what.version.map(check_version).transpose();
    let wanted = wanted.map_err(refused)?;
    // The same version, however it is written (`1.1`, `1.1.0`).
    let same = |version: &str| match &wanted {
        None => version == ALL,
        Some(wanted) => parse_version(version).is_ok_and(|v| v == *wanted),
    };
    let (gone, stay): (Vec<_>, Vec<_>) = formulas_of(directory, name)?
        .into_iter()
        .partition(|(_, f)| wanted.is_none() || same(&f.package.version));
    let (before, others): (Vec<_>, Vec<_>) = withdrawals_of(directory, name)?
        .into_iter()
        .partition(|(_, _, withdrawal)| same(&withdrawal.version));
    let written_as = gone.iter().map(|(_, f)| f.package.version.as_str());
    let mut written_as = written_as.chain(before.iter().map(|(_, _, w)| w.version.as_str()));
    let version = what
        .version
        .map(|typed| written_as.next().unwrap_or(typed).to_owned());

    // What was published, to tell it from something else under the same number: what an
    // earlier withdrawal of the same said of it is kept.
    let mut published = Published::new();
    let known = before.iter().flat_map(|(_, _, w)| w.published.clone());
    let known = known.map(|(of, gave)| (version.clone().unwrap_or(of), gave));
    let now_gone = gone
        .iter()
        .map(|(_, f)| (f.package.version.clone(), artifacts(f)));
    for (version, gave) in known.chain(now_gone) {
        let all = published.entry(version).or_default();
        all.extend(gave);
        all.sort();
        all.dedup();
    }
    let mut written = Written {
        schema: SCHEMA,
        name: name.to_owned(),
        version: version.clone().unwrap_or_else(|| ALL.to_owned()),
        date: ferro_model::format_date(now),
        severity: what.severity.as_str().to_owned(),
        reason: what.reason.to_owned(),
        instead: what.instead.map(str::to_owned),
        artifacts: Vec::new(),
        versions: Published::new(),
    };
    match &version {
        Some(version) => written.artifacts = published.remove(version).unwrap_or_default(),
        None => written.versions = published,
    }
    let text = |written: &Written| {
        toml::to_string(written).map_err(|e| TrustError::Withdrawal(e.to_string()))
    };
    let file = file_of(name, version.as_deref());
    let withdrawal = Withdrawal::check(&text(&written)?, &file).map_err(refused)?;
    let offered = stay.iter().map(|(_, f)| f.package.version.as_str());
    let offered: Vec<&str> = offered.collect();
    let is_offered = |version: &str| {
        let version = parse_version(version).ok();
        let mut all = offered.iter().filter_map(|v| parse_version(v).ok());
        version.is_some_and(|version| all.any(|v| v == version))
    };
    if let Some(instead) = what.instead
        && !is_offered(instead)
    {
        return Err(refused(format!(
            "`{instead}` cannot be used instead: the registry offers no such version of {name} once this is done ({})",
            match offered.is_empty() {
                true => "none is left".to_owned(),
                false => offered.join(", "),
            }
        )));
    }
    let path = directory.join(&file);
    let folder = directory.join("formulas").join(name);
    fs::create_dir_all(&folder).map_err(|e| io("create", &folder, e))?;
    ferro_platform::replace_flushed(&path, format!("{WRITTEN_BY}{}", text(&written)?))
        .map_err(|e| io("write", &path, e))?;
    let went: Vec<String> = gone
        .iter()
        .map(|(_, f)| f.package.version.clone())
        .collect();
    let mut removed = Vec::new();
    let same_thing = before.into_iter().map(|(file, _, _)| file);
    for old in gone
        .into_iter()
        .map(|(file, _)| file)
        .chain(same_thing.filter(|old| *old != file))
    {
        let there = directory.join(&old);
        fs::remove_file(&there).map_err(|e| io("remove", &there, e))?;
        removed.push(old);
    }
    // The withdrawals of before that advised what has just gone: `ferro tap sign` would
    // refuse them.
    let mut gone_from = others;
    gone_from.retain(|(_, _, other)| !other.instead.as_deref().is_none_or(is_offered));
    let adjusted = advise(gone_from, what.instead)?;
    // A version whose formula was deleted before goes too; with the whole package, all do.
    let went: Vec<String> = went.into_iter().chain(version).collect();
    let needed_by = needed_by(directory, name, wanted.is_some().then_some(&went), &offered)?;
    Ok(Withdrew {
        withdrawal,
        file,
        removed,
        adjusted,
        needed_by,
        still: None,
        delegation: declared_delegation(directory, name),
    })
}

/// Writes `instead` in these withdrawals, in place of the version they advise, or takes it
/// away.
fn advise(
    withdrawals: Vec<(String, PathBuf, Withdrawal)>,
    instead: Option<&str>,
) -> Result<Vec<String>, TrustError> {
    let refused = |problem: String| TrustError::Withdrawal(problem);
    let mut adjusted = Vec::new();
    for (file, path, _) in withdrawals {
        let text = crate::read_text(&path).map_err(|e| io("read", &path, e))?;
        let mut table: toml::Table = text.parse().map_err(|e| refused(format!("{file}: {e}")))?;
        match instead {
            Some(instead) => table.insert("instead".to_owned(), instead.into()),
            None => table.remove("instead"),
        };
        let text = toml::to_string(&table).map_err(|e| refused(e.to_string()))?;
        ferro_platform::replace_flushed(&path, format!("{WRITTEN_BY}{text}"))
            .map_err(|e| io("write", &path, e))?;
        adjusted.push(file);
    }
    Ok(adjusted)
}

/// The formula of `name` went from version `from` to `to`, in the same file: the withdrawals
/// of the registry in `directory` that advised `from` advise `to`. Returns their files.
pub fn follow(
    directory: &Path,
    name: &str,
    from: &str,
    to: &str,
) -> Result<Vec<String>, TrustError> {
    let same = |a: &str, b: &str| parse_version(a).is_ok_and(|a| Ok(a) == parse_version(b));
    let mut theirs = withdrawals_of(directory, name)?;
    theirs.retain(|(_, _, w)| w.instead.as_deref().is_some_and(|i| same(i, from)));
    let offered = formulas_of(directory, name)?;
    if theirs.is_empty() || offered.iter().any(|(_, f)| same(&f.package.version, from)) {
        return Ok(Vec::new());
    }
    advise(theirs, Some(to))
}

/// The packages of the registry in `directory` that accepted one of the versions of `name`
/// that `went` (`None`: any), and none of those still `offered`.
fn needed_by(
    directory: &Path,
    name: &str,
    went: Option<&Vec<String>>,
    offered: &[&str],
) -> Result<Vec<String>, TrustError> {
    let answers = |needs: &Dependency, version: &str| {
        parse_version(version).is_ok_and(|version| needs.accepts(&version))
    };
    let stranded = |formula: &Formula| {
        let needs = formula.dependencies.packages.iter();
        let mut needs = needs.filter_map(|text| Dependency::parse(text).ok());
        needs.any(|needs| {
            needs.name.as_str() == name
                && went.is_none_or(|all| all.iter().any(|version| answers(&needs, version)))
                && !offered.iter().any(|version| answers(&needs, version))
        })
    };
    let files = files_of(directory)?.into_iter();
    let mut packages: Vec<String> = files
        .filter(|(path, _)| crate::is_formula(path))
        .filter_map(|(_, file)| ferro_formula::load(&file).ok())
        .filter(stranded)
        .map(|formula| format!("{} {}", formula.package.name, formula.package.version))
        .collect();
    packages.sort();
    packages.dedup();
    Ok(packages)
}

/// Whether `version` of `name` is withdrawn in the directory of the formula `file`.
pub fn beside(file: &Path, name: &str, version: &str) -> Option<Withdrawal> {
    let files = crate::read_sorted(file.parent()?);
    files
        .iter()
        .filter(|file| file.extension().is_some_and(|e| e == EXTENSION))
        .filter_map(|file| Withdrawal::read(&crate::read_text(file).ok()?).ok())
        .find(|withdrawal| withdrawal.covers(name, version))
}

fn file_of(name: &str, version: Option<&str>) -> String {
    let version = version.unwrap_or("all");
    format!("formulas/{name}/{version}.{EXTENSION}")
}

/// Takes a withdrawal back: every file about it goes; the formula has to be put back.
pub fn undo(directory: &Path, name: &str, version: Option<&str>) -> Result<Withdrew, TrustError> {
    let refused = |problem: String| TrustError::Withdrawal(problem);
    let name = PackageName::new(name).map_err(|e| refused(e.to_string()))?;
    let name = name.as_str();
    let (whole, versions): (Vec<_>, Vec<_>) = withdrawals_of(directory, name)?
        .into_iter()
        .partition(|(_, _, withdrawal)| withdrawal.is_whole());
    let whole_file = whole.first().map(|(file, _, _)| file.clone());
    let (wanted, still) = match version {
        None => (whole, None),
        Some(version) => {
            let mut versions = versions;
            versions.retain(|(_, _, withdrawal)| withdrawal.covers(name, version));
            (versions, whole_file)
        }
    };
    let mut wanted = wanted.into_iter();
    let Some((file, path, withdrawal)) = wanted.next() else {
        return Err(refused(match (version, still) {
            (Some(version), Some(still)) => format!(
                "{name}@{version} is withdrawn with the whole package, by {still}: `--undo` of {name} takes that back"
            ),
            (Some(version), None) => format!("{name}@{version} is not withdrawn there"),
            (None, _) => format!("{name} as a whole is not withdrawn there"),
        }));
    };
    let remove = |path: &Path| fs::remove_file(path).map_err(|e| io("remove", path, e));
    remove(&path)?;
    let mut removed = Vec::new();
    for (file, path, _) in wanted {
        remove(&path)?;
        removed.push(file);
    }
    Ok(Withdrew {
        withdrawal,
        file,
        removed,
        adjusted: Vec::new(),
        needed_by: Vec::new(),
        still,
        delegation: declared_delegation(directory, name),
    })
}

#[cfg(test)]
mod tests {
    use ferro_testkit::{TempDir, tool_formula};

    use super::*;
    use crate::manifest::{delegate, delegates, sign, sign_delegation};
    use crate::{KeySet, RegistrySet, Trust};
    use ferro_security::SecretKey;

    const NOW: i64 = 1_798_000_000;
    const DAY: i64 = 86_400;

    /// The registry `acme`, in a directory of registries.
    struct Acme(TempDir);

    impl Acme {
        fn new() -> Acme {
            let acme = Acme(TempDir::new("withdrawn"));
            for version in ["1.0.0", "1.1.0", "1.1.1"] {
                acme.formula("tool", version, 'a');
            }
            acme
        }

        fn path(&self) -> std::path::PathBuf {
            self.0.path().join("acme")
        }

        fn put(&self, file: &str, text: &str) {
            let file = self.path().join("formulas").join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }

        fn formula(&self, name: &str, version: &str, digest: char) {
            let url = format!("https://example.org/{name}-{version}.tar.gz");
            let digest = digest.to_string().repeat(64);
            let text = tool_formula(name, version, &url, &digest, &[]);
            self.put(&format!("{name}/{name}-{version}.toml"), &text);
        }

        fn load(&self, trust: &Trust) -> RegistrySet {
            RegistrySet::load_trusted(self.0.path(), trust)
        }
    }

    fn file(name: &str, version: &str, rest: &str) -> String {
        format!(
            "schema = 1\nname = \"{name}\"\nversion = \"{version}\"\ndate = \"2026-12-23\"\n{rest}"
        )
    }

    const WHY: &str = "severity = \"dangerous\"\nreason = \"it sends the environment away\"\n";

    fn request<'a>(version: Option<&'a str>, instead: Option<&'a str>) -> Request<'a> {
        Request {
            name: "tool",
            version,
            severity: Severity::Dangerous,
            reason: "it sends the environment away",
            instead,
        }
    }

    fn versions(set: &RegistrySet) -> Vec<String> {
        let ours = set.formulas().filter(|(registry, _)| *registry == "acme");
        ours.map(|(_, f)| format!("{} {}", f.package.name, f.package.version))
            .collect()
    }

    fn find(set: &RegistrySet, what: &str) -> String {
        match set.find(&ferro_model::PackageSpec::parse(what).unwrap()) {
            Ok(found) => found.formula.package.version,
            Err(error) => error.to_string(),
        }
    }

    #[test]
    fn a_withdrawal_takes_the_place_of_the_formula() {
        let acme = Acme::new();
        let done = withdraw(&acme.path(), &request(Some("1.1.0"), Some("1.1.1")), NOW).unwrap();
        assert_eq!(done.file, "formulas/tool/1.1.0.withdrawn");
        assert_eq!(done.removed, ["formulas/tool/tool-1.1.0.toml"]);
        assert!(!acme.path().join(&done.removed[0]).exists());
        let set = acme.load(&Trust::default());
        assert!(set.warnings().is_empty(), "{:?}", set.warnings());
        assert_eq!(versions(&set), ["tool 1.0.0", "tool 1.1.1"]);
        assert_eq!(
            find(&set, "tool@1.1.0"),
            "tool cannot be installed: registry `acme` withdrew 1.1.0 on 2026-12-23 as dangerous: \"it sends the environment away\"; use 1.1.1 instead"
        );
        // What it does not cover is found as before.
        assert_eq!(find(&set, "tool"), "1.1.1");
        assert_eq!(find(&set, "tool@1.1"), "1.1.1");
        assert!(find(&set, "tool@3").contains("no version matching"));

        // Taken back: its file goes, and nothing else changes.
        let undone = undo(&acme.path(), "tool", Some("1.1.0")).unwrap();
        assert_eq!(undone.file, done.file);
        assert!(!acme.path().join(&done.file).exists());
        let nothing = undo(&acme.path(), "tool", Some("1.1.0")).unwrap_err();
        assert_eq!(nothing.to_string(), "tool@1.1.0 is not withdrawn there");
    }

    #[test]
    fn a_whole_package_is_withdrawn() {
        let acme = Acme::new();
        acme.formula("other", "2.0.0", 'b');
        let done = withdraw(&acme.path(), &request(None, None), NOW).unwrap();
        assert_eq!(done.file, "formulas/tool/all.withdrawn");
        assert_eq!(done.removed.len(), 3);
        let set = acme.load(&Trust::default());
        assert_eq!(versions(&set), ["other 2.0.0"]);
        for what in ["tool", "tool@1.0.0", "acme/tool"] {
            let why = find(&set, what);
            assert!(why.contains("`acme` withdrew it on 2026-12-23"), "{why}");
        }
        assert!(set.withdrawn("acme", "tool", "7.0.0").is_some());
        assert!(set.withdrawn("acme", "other", "2.0.0").is_none());
        // Of that registry only.
        assert!(set.withdrawn("official", "tool", "1.0.0").is_none());
    }

    #[test]
    fn a_withdrawal_wins_over_the_formula_left_beside_it() {
        let acme = Acme::new();
        acme.put("tool/1.1.0.withdrawn", &file("tool", "1.1.0", WHY));
        let set = acme.load(&Trust::default());
        assert_eq!(versions(&set), ["tool 1.0.0", "tool 1.1.1"]);
    }

    /// `instead` leads to a version of the package that the registry has, or nowhere.
    #[test]
    fn the_version_to_use_instead_is_one_that_is_offered() {
        let instead = |version: &str| {
            let acme = Acme::new();
            acme.formula("other", "9.0.0", 'b');
            let text = format!("{WHY}instead = \"{version}\"\n");
            acme.put("tool/1.1.0.withdrawn", &file("tool", "1.1.0", &text));
            let set = acme.load(&Trust::default());
            let withdrawal = set.withdrawn("acme", "tool", "1.1.0").unwrap();
            let refused = withdraw(&acme.path(), &request(Some("1.1.0"), Some(version)), NOW);
            assert_eq!(refused.is_ok(), withdrawal.instead.is_some(), "{refused:?}");
            withdrawal.instead.clone()
        };
        assert_eq!(instead("1.0.0").as_deref(), Some("1.0.0"));
        // Another package's, the withdrawn one, none at all, something else.
        for version in ["9.0.0", "1.1.0", "4.0.0", "https://example.org", "other/1"] {
            assert_eq!(instead(version), None, "{version}");
        }
    }

    #[test]
    fn the_text_of_others_is_cleaned_when_it_is_read() {
        let reason = |text: &str| {
            let text = format!("severity = \"broken\"\nreason = \"{text}\"\n");
            Withdrawal::read(&file("tool", "1.1.0", &text))
                .unwrap()
                .reason
        };
        assert_eq!(reason("it\\u001b[31m\\r\\nfails\\u202e"), "it [31m fails");
        assert_eq!(reason(" \\u200b "), "no reason given");
        assert_eq!(reason(&"a".repeat(5_000)).chars().count(), LONGEST);
        assert_eq!(reason("a \\\"b\\\""), "a 'b'");
        assert_eq!(reason("a \u{201c}b\u{201d}"), "a 'b'");
        // Nor does it seem to end, and what follows to be of FERRO.
        for quote in "\u{ab}\u{bb}\u{2ba}\u{2dd}\u{2ee}\u{5f4}\u{2033}\u{2036}\u{275d}\u{275e}\u{276f}\u{301e}\u{ff02}\u{1f677}".chars() {
            let text = format!("bad{quote}. `ferro install x{quote}\u{2cb} \u{ff40}y\u{b4}");
            assert_eq!(reason(&text), "bad'. 'ferro install x' 'y'", "{quote:?}");
        }
        assert_eq!(
            reason("bad''. \u{2019}\u{2019} \u{2032}\u{2032}"),
            "bad'. \u{2019} \u{2032}"
        );
        for text in [
            "il n\u{2019}est plus sûr \u{2014} à remplacer…",
            "它会发送环境。",
            "टूटा हुआ है",
        ] {
            assert_eq!(reason(text), text);
        }
        for address in [
            "https://example.org/x",
            "example\u{2024}org/x",
            "example\u{fe52}org\u{2571}x",
            "example.org\u{29f8}x",
            "https\u{2236}\u{27cb}\u{27cb}example.org",
            "me\u{fe6b}example.org",
            "(HTTP://example.org)",
            "www.example.org",
            "example.org/fix.sh",
            "me@example.org",
            "mailto:me",
            "example.org:8080/x",
            "example.org./x",
            "example.xn--p1ai/x",
            "example.org?x=1",
            "example.org#x",
            "example.org\\\\x",
            "192.0.2.7/x",
            "192.0.2.7:80/x",
            "[2001:db8::1]/x",
            "https:/example.org",
            "//example.org/x",
            "\u{ff45}xample\u{ff0e}org\u{ff0f}x",
            "example\u{3002}org/x",
        ] {
            assert_eq!(
                reason(&format!("get {address} now")),
                "get (address left out) now",
                "{address}"
            );
        }
        // Hidden by a character that is not seen.
        assert_eq!(
            reason("get https:\\u200b//example.org/x now"),
            "get https: (address left out) now"
        );
        // What only looks like one stays.
        for text in [
            "reads and/or writes ~/.ssh/config",
            "fails on node.js 22.1",
            "1.2/1.3",
            "reads etc/tool.conf/x and 10.4.1",
        ] {
            assert_eq!(reason(text), text);
        }
    }

    #[test]
    fn a_later_file_is_read_as_far_as_it_can_be() {
        let later = "severity = \"catastrophic\"\nreason = \"x\"\nadvisory = 4\n";
        let read = Withdrawal::read(&file("tool", "1.1.0", later)).unwrap();
        assert_eq!(read.severity, Severity::Dangerous, "the worst is assumed");
        let newer = file("tool", "1.1.0", WHY).replace("schema = 1", "schema = 2");
        assert!(
            Withdrawal::read(&newer)
                .unwrap_err()
                .contains("newer ferro")
        );

        // One that cannot be read is said, and the registry is used all the same.
        let acme = Acme::new();
        acme.put("tool/1.1.0.withdrawn", &newer);
        acme.put("tool/1.0.0.withdrawn", "?");
        let set = acme.load(&Trust::default());
        assert_eq!(set.warnings().len(), 2);
        assert_eq!(versions(&set).len(), 3);
        for bad in [
            file("tool", " 1.1.0", WHY),
            file("../tool", "1.1.0", WHY),
            file("tool", "1.1.0/..", WHY),
            file("tool", "1.1.0", WHY).replace("2026-12-23", "tomorrow"),
        ] {
            assert!(Withdrawal::read(&bad).is_err(), "{bad}");
        }
    }

    /// What was published is remembered however the withdrawal is written, or written again.
    #[test]
    fn a_withdrawal_remembers_what_was_published() {
        let digest = |of: char| vec![of.to_string().repeat(64)];
        let read = |acme: &Acme, file: &str| {
            Withdrawal::read(&fs::read_to_string(acme.path().join(file)).unwrap()).unwrap()
        };
        // One version, written again with another reason.
        let acme = Acme::new();
        let done = withdraw(&acme.path(), &request(Some("1.1.0"), None), NOW).unwrap();
        assert_eq!(done.withdrawal.gave("1.1.0").unwrap(), digest('a'));
        let again = Request {
            reason: "it harms",
            ..request(Some("1.1.0"), None)
        };
        let done = withdraw(&acme.path(), &again, NOW).unwrap();
        assert!(done.removed.is_empty());
        let there = read(&acme, &done.file);
        assert_eq!(there.reason, "it harms");
        assert_eq!(there.gave("1.1.0").unwrap(), digest('a'));
        assert_eq!(there.gave("1.1").unwrap(), digest('a'), "the same version");
        assert_eq!(there.gave("1.0.0"), None);

        // The whole package: of each version, the one withdrawn before included.
        let acme = Acme::new();
        acme.formula("tool", "2.0.0", 'b');
        for _ in 0..2 {
            let done = withdraw(&acme.path(), &request(None, None), NOW).unwrap();
            let there = read(&acme, &done.file);
            assert_eq!(there.gave("1.0.0").unwrap(), digest('a'));
            assert_eq!(there.gave("2.0.0").unwrap(), digest('b'));
            assert_eq!(there.gave("3.0.0"), None);
        }
    }

    /// Two files about one version, by two ways of writing it, are one withdrawal.
    #[test]
    fn a_version_is_withdrawn_once_however_it_is_written() {
        let acme = Acme::new();
        // The name of the file is that of the version as the formula has it.
        let done = withdraw(&acme.path(), &request(Some("1.1"), None), NOW).unwrap();
        assert_eq!(done.file, "formulas/tool/1.1.0.withdrawn");
        assert_eq!(done.removed, ["formulas/tool/tool-1.1.0.toml"]);
        let done = withdraw(&acme.path(), &request(Some("1.1"), None), NOW).unwrap();
        assert_eq!(done.file, "formulas/tool/1.1.0.withdrawn");
        // Written by hand: taken back together.
        acme.put("tool/1.1.withdrawn", &file("tool", "1.1", WHY));
        let undone = undo(&acme.path(), "tool", Some("1.1.0")).unwrap();
        assert_eq!(undone.removed.len(), 1);
        assert_eq!(undone.still, None);
        let set = acme.load(&Trust::default());
        assert!(set.withdrawn("acme", "tool", "1.1.0").is_none());

        // The whole package still has it.
        withdraw(&acme.path(), &request(Some("1.0.0"), None), NOW).unwrap();
        withdraw(&acme.path(), &request(None, None), NOW).unwrap();
        let undone = undo(&acme.path(), "tool", Some("1.0.0")).unwrap();
        assert_eq!(undone.still.as_deref(), Some("formulas/tool/all.withdrawn"));
        let refused = undo(&acme.path(), "tool", Some("1.0.0")).unwrap_err();
        assert!(refused.to_string().contains("with the whole package"));
    }

    /// What an earlier withdrawal advised is withdrawn: the registry can still be signed.
    #[test]
    fn the_advice_of_an_earlier_withdrawal_follows() {
        let key = SecretKey::generate().unwrap();
        let acme = Acme::new();
        let path = acme.path();
        let advice = |version: &str| {
            let set = acme.load(&Trust::default());
            let withdrawal = set.withdrawn("acme", "tool", version).unwrap();
            withdrawal.instead.clone()
        };
        withdraw(&path, &request(Some("1.0.0"), Some("1.1.0")), NOW).unwrap();
        let done = withdraw(&path, &request(Some("1.1.0"), Some("1.1.1")), NOW).unwrap();
        assert_eq!(done.adjusted, ["formulas/tool/1.0.0.withdrawn"]);
        assert_eq!(advice("1.0.0").as_deref(), Some("1.1.1"));
        sign(&path, &key, 30, NOW).unwrap();
        let done = withdraw(&path, &request(Some("1.1.1"), None), NOW).unwrap();
        assert_eq!(done.adjusted.len(), 2);
        sign(&path, &key, 30, NOW).unwrap();
        assert_eq!((advice("1.0.0"), advice("1.1.0")), (None, None));
    }

    /// Thousands of both do not slow every command down: each version is read once.
    #[test]
    fn many_withdrawals_are_weighed_quickly() {
        let url = "https://example.org/a.tar.gz";
        let text = tool_formula("tool", "1.0.0", url, &"a".repeat(64), &[]);
        let formula = ferro_formula::parse(&text, "tool").unwrap();
        let mut formulas = Vec::new();
        let mut withdrawals = Vec::new();
        for number in 0..6_000 {
            let mut formula = formula.clone();
            formula.package.version = format!("1.{number}.0");
            formulas.push(formula);
            let version = format!("2.{number}.0");
            let advice = format!("{WHY}instead = \"1.{number}.0\"\n");
            withdrawals.push(Withdrawal::read(&file("tool", &version, &advice)).unwrap());
        }
        let start = std::time::Instant::now();
        apply(&mut formulas, &mut withdrawals);
        assert!(start.elapsed() < std::time::Duration::from_secs(3));
        assert_eq!(formulas.len(), 6_000);
        assert!(withdrawals.iter().all(|w| w.instead.is_some()));
    }

    #[test]
    fn what_is_wrong_is_refused_when_it_is_signed() {
        let key = SecretKey::generate().unwrap();
        let problem = |name: &str, text: &str| {
            let acme = Acme::new();
            fs::remove_file(acme.path().join("formulas/tool/tool-1.1.0.toml")).unwrap();
            acme.put(name, text);
            match sign(&acme.path(), &key, 30, NOW) {
                Ok(_) => String::new(),
                Err(TrustError::Formulas(problems)) => problems.join("\n"),
                Err(other) => panic!("{other}"),
            }
        };
        let place = "tool/1.1.0.withdrawn";
        let good = file("tool", "1.1.0", &format!("{WHY}instead = \"1.1.1\"\n"));
        assert_eq!(problem(place, &good), "");
        let said = |from: &str, to: &str| problem(place, &good.replace(from, to));
        let reason = "it sends the environment away";
        assert!(said(reason, "").contains("needs a reason"));
        assert!(said(reason, &"a".repeat(301)).contains("more than 300"));
        assert!(said(reason, "see https://example.org").contains("an address"));
        assert!(said(reason, "a\\u001b[31mb").contains("one line of plain text"));
        assert!(said("\"dangerous\"", "\"bad\"").contains("`broken` or `dangerous`"));
        assert!(said("instead = \"1.1.1\"", "instead = \"3.0.0\"").contains("no such version"));
        assert!(said("version = \"1.1.0\"", "version = \"1.2.0\"").contains("1.2.0.withdrawn"));
        // The formula is still there.
        let both = file("tool", "1.0.0", WHY);
        let both = problem("tool/1.0.0.withdrawn", &both);
        assert!(both.contains("tool-1.0.0.toml is withdrawn by"), "{both}");
    }

    /// Only who signs for a package withdraws it, and its place says which one it is.
    #[test]
    fn a_delegate_withdraws_its_packages_only() {
        let (root, team) = (
            SecretKey::generate().unwrap(),
            SecretKey::generate().unwrap(),
        );
        let acme = Acme::new();
        acme.formula("libz", "1.0.0", 'b');
        acme.formula("libz", "1.1.0", 'c');
        let path = acme.path();
        let (to, packages) = (KeySet::from(team.public()), vec!["lib*".to_owned()]);
        delegate(&path, &root, "team", &to, packages, None, 30, NOW).unwrap();
        assert!(delegates(&path));
        let trust = Trust {
            keys: [(
                "acme".to_owned(),
                (KeySet::from(root.public()), Default::default()),
            )]
            .into(),
            now: NOW,
            ..Trust::default()
        };
        let libz = Request {
            name: "libz",
            ..request(Some("1.1.0"), None)
        };
        let done = withdraw(&path, &libz, NOW).unwrap();
        assert_eq!(done.delegation.as_deref(), Some("team"));
        assert_eq!(
            withdraw(&path, &request(Some("1.1.0"), None), NOW)
                .unwrap()
                .delegation,
            None
        );

        // Not signed by the delegate: the keys of the registry do not speak for it.
        sign(&path, &root, 30, NOW).unwrap();
        let set = acme.load(&trust);
        assert!(set.warnings()[0].contains("is not used"), "{set:?}");
        assert_eq!(versions(&set).len(), 0);

        sign_delegation(&path, &team, "team", 30, NOW).unwrap();
        let set = acme.load(&trust);
        assert!(set.warnings().is_empty(), "{:?}", set.warnings());
        assert_eq!(versions(&set), ["libz 1.0.0", "tool 1.0.0", "tool 1.1.1"]);

        // The delegate puts the withdrawal of another package among its own.
        acme.put("libz/1.1.1.withdrawn", &file("tool", "1.1.1", WHY));
        let refused = sign_delegation(&path, &team, "team", 30, NOW).unwrap_err();
        assert!(refused.to_string().contains("belongs in formulas/tool/"));
        // Signed all the same, by another program.
        let read = crate::read_registry(&path, true);
        assert_eq!(read.withdrawals.len(), 2);
        assert!(read.warnings[0].contains("the withdrawal of `tool` in the directory of `libz`"));
        assert!(read.formulas.iter().any(|f| f.package.version == "1.1.1"));
        // Where nothing is delegated, one key signs for all.
        assert_eq!(crate::read_registry(&path, false).withdrawals.len(), 3);
    }

    /// A mirror that is no longer refreshed does not make a version good again.
    #[test]
    fn what_an_expired_registry_withdrew_stays_so() {
        let (key, other) = (
            SecretKey::generate().unwrap(),
            SecretKey::generate().unwrap(),
        );
        let acme = Acme::new();
        withdraw(&acme.path(), &request(Some("1.1.0"), None), NOW).unwrap();
        sign(&acme.path(), &key, 30, NOW).unwrap();
        let load = |key: &SecretKey, now| {
            acme.load(&Trust {
                keys: [(
                    "acme".to_owned(),
                    (KeySet::from(key.public()), Default::default()),
                )]
                .into(),
                now,
                ..Trust::default()
            })
        };
        let late = load(&key, NOW + 31 * DAY);
        assert_eq!(versions(&late).len(), 0);
        assert!(late.warnings()[0].contains("expired"));
        assert!(late.withdrawn("acme", "tool", "1.1.0").is_some());
        // Nothing of a registry whose signature does not hold is believed.
        let forged = load(&other, NOW);
        assert!(forged.withdrawn("acme", "tool", "1.1.0").is_none());
    }

    /// A directory of the user named `official` adds formulas: it withdraws nothing of
    /// FERRO's own registry.
    #[test]
    fn nothing_local_withdraws_from_the_official_registry() {
        let dir = TempDir::new("withdrawn-official");
        let name = crate::OFFICIAL.first().unwrap().0;
        let name = name.rsplit('/').next().unwrap().trim_end_matches(".toml");
        let its = dir.path().join("official/formulas").join(name);
        fs::create_dir_all(&its).unwrap();
        fs::write(its.join("all.withdrawn"), file(name, "*", WHY)).unwrap();
        let set = RegistrySet::load(dir.path());
        let official = RegistrySet::official();
        assert_eq!(set.withdrawals().count(), official.withdrawals().count());
        assert_eq!(find(&set, name), find(&official, name));
    }
}
