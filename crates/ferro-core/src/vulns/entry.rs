//! An entry of OSV, reduced to what is needed: what it is about, and the versions of a
//! project it is true of. Everything in it was written by others and came through the
//! network: it is cleaned and shortened here, once, before it goes anywhere.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use ferro_brew::version;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::bounds::{self, Nothing, Range, Said, Stop};
use super::cvss;
use super::project::{GIT, Project, place};

/// The ratings of a vulnerability, from the least severe.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    None,
    Low,
    Medium,
    High,
    Critical,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::None => "none",
            Severity::Low => "low",
            Severity::Medium => "medium",
            Severity::High => "high",
            Severity::Critical => "critical",
        }
    }

    fn parse(word: &str) -> Option<Severity> {
        Some(match word.to_lowercase().as_str() {
            "none" => Severity::None,
            "low" => Severity::Low,
            "medium" | "moderate" => Severity::Medium,
            "high" | "important" => Severity::High,
            "critical" => Severity::Critical,
            _ => return None,
        })
    }
}

/// Where a range of versions stops.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    /// The first version without the vulnerability.
    Fixed(String),
    /// The last version with it.
    Last(String),
    /// The last branch with it, by its start: `6` for 6.0, 6.0.1 and 6.1.
    Branch(String),
    /// It is in every version since.
    Never,
}

/// What a range is worth.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Worth {
    /// The entry says it of the project.
    Said,
    /// The entry says it, but its bounds could not be tied to the versions of the
    /// project: releases just out, or another product, or a mistake.
    Untied,
    /// Its end is not given: whether a version after its start has the vulnerability
    /// is not said.
    Open,
    /// A part of it could not be read, or it may be about something else than the
    /// project: nothing can be said of a version in it.
    Unread,
}

/// A range of versions with the vulnerability.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct Span {
    /// Its first version; `None`: since the beginning.
    pub from: Option<String>,
    pub until: End,
    pub worth: Worth,
}

/// The number a version starts with.
fn first(version: &str) -> &str {
    let end = version.find(|c: char| !c.is_ascii_digit());
    &version[..end.unwrap_or(version.len())]
}

/// Whether a version starts with a year (`2026.4.30`).
fn is_dated(version: &str) -> bool {
    matches!(first(version).parse(), Ok(1990..=2100)) && version.contains(['.', '-'])
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    In,
    Out,
    /// The two are not written the same way.
    Unsure,
}

/// `15` of `7.1.1-15`, `p1` of `9.8p1`: whether `version` is `base` and a number of
/// patch or of packaging, which some entries leave out. `1.1.2` is not: it is another
/// version than 1.1.
fn is_patch_of(version: &str, base: &str) -> bool {
    let Some(rest) = version.strip_prefix(base) else {
        return false;
    };
    let cut = rest.strip_prefix(['-', '+', '~', '.']).unwrap_or(rest);
    let words = ["patch", "post", "pl", "p", "r"];
    let digits = match words.iter().find_map(|word| cut.strip_prefix(word)) {
        Some(digits) => digits,
        None if rest.starts_with(['-', '+', '~']) => cut,
        None => return false,
    };
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Whether two versions written apart are the same: `1.0` and `1.0.0`.
fn same(a: &str, b: &str) -> bool {
    // Comparing is long, and some lists are of a thousand.
    a.as_bytes().first() == b.as_bytes().first() && version::compare(a, b) == Ordering::Equal
}

/// Whether `version` is of the branch that starts with `start`.
fn is_of_branch(version: &str, start: &str) -> bool {
    let rest = version.strip_prefix(start);
    rest.is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_digit()))
}

impl Span {
    fn unread() -> Span {
        Span {
            from: None,
            until: End::Never,
            worth: Worth::Unread,
        }
    }

    /// Whether it tells since when: not when it is one version alone.
    fn has_start(&self) -> bool {
        let one = |from: &String| matches!(&self.until, End::Last(last) if last == from);
        self.from.as_ref().is_some_and(|from| !one(from))
    }

    /// Whether it says all that `other` does, and more: the same end, and since when.
    fn replaces(&self, other: &Span) -> bool {
        let no_later = |a: &str, b: &str| version::compare(a, b) != Ordering::Greater;
        self.worth == Worth::Said
            && match (&self.from, &other.from) {
                (Some(a), Some(b)) if other.until == End::Never => {
                    a == b && self.until != End::Never
                }
                _ if other.until == End::Never || self.until != other.until => false,
                (None, _) => true,
                (Some(_), None) => self.has_start(),
                (Some(a), Some(b)) => no_later(a, b),
            }
    }

    fn place(&self, version: &str) -> Place {
        let end = match &self.until {
            End::Fixed(end) | End::Last(end) | End::Branch(end) => Some(end),
            End::Never => None,
        };
        // A project that counted its builds and then gave versions: `1.2.0` is not
        // before `8492`.
        // Nor before a day: `0.22.4` and `2026.4.30`.
        let other = |bound: &String| {
            counted(bound) != counted(version) || (is_dated(bound) && !is_dated(version))
        };
        if self.from.iter().chain(end).any(other) {
            return Place::Unsure;
        }
        let compare = |other: &str| version::compare(version, other);
        if let Some(from) = &self.from
            && compare(from) == Ordering::Less
        {
            return Place::Out;
        }
        let inside = match &self.until {
            End::Fixed(fixed) => compare(fixed) == Ordering::Less,
            End::Last(last) => {
                let inside = compare(last) != Ordering::Greater;
                if !inside && is_patch_of(version, last) {
                    return Place::Unsure;
                }
                inside
            }
            End::Branch(start) => {
                compare(start) != Ordering::Greater || is_of_branch(version, start)
            }
            End::Never => true,
        };
        // "Before 22.4.0", for 3.33: of the project, if it is, but of which branch?
        let far = |end: &String| first(end) != first(version);
        if inside && self.worth == Worth::Untied && self.from.is_none() && end.is_some_and(far) {
            return Place::Unsure;
        }
        if inside { Place::In } else { Place::Out }
    }
}

/// How many numbers two versions start with in common: 2 for `9.0.125` and `9.0.72`, 3
/// for `1.3.9b` and `1.3.9g`.
fn shared(a: &str, b: &str) -> usize {
    let number = |part: &str| {
        let digits = first(part).len();
        let letters = &part[digits..];
        let patch = letters.len() <= 2 && letters.bytes().all(|b| b.is_ascii_lowercase());
        part[..if patch { digits } else { part.len() }].to_owned()
    };
    let same = |a: &str, b: &str| a == b || (!number(a).is_empty() && number(a) == number(b));
    let (a, b) = (a.split(['.', '-']), b.split(['.', '-']));
    a.zip(b).take_while(|(a, b)| same(a, b)).count()
}

/// What the entries about a vulnerability say of the ends of the branches.
struct Ends<'a> {
    /// The corrections of all of them.
    all: &'a [&'a String],
    /// Those of the entry that is read.
    own: Vec<&'a String>,
    /// The last versions concerned it gives, as ends of ranges.
    last: Vec<&'a String>,
}

/// Many ranges say "all before 10.1.6", and leave out that 9.0.72 corrected it too for
/// those who stay with 9.0: such a correction, when an entry has it, is the one that
/// counts for 9.0.125. Not for 9.1.0, which may have come out before it. Others say
/// "all since 0.5.33" next to the corrections of the last two branches, or "up to
/// 8.0.39" and "up to 8.4.2": only what the same entry says counts for these.
fn corrected_in_its_branch(span: &Span, version: &str, ends: &Ends<'_>) -> bool {
    let branch = version.split(['.', '-']).count() - 1;
    let after = |ends: &[&String], least: usize, order: Ordering| {
        ends.iter()
            .any(|end| shared(end, version) >= least && version::compare(version, end) >= order)
    };
    match &span.until {
        End::Fixed(end) | End::Last(end) if span.from.is_none() => {
            let least = branch.max(shared(end, version) + 1);
            let fixed =
                matches!(span.until, End::Fixed(_)) && after(ends.all, least, Ordering::Equal);
            fixed
                || after(&ends.own, least, Ordering::Equal)
                || after(&ends.last, least, Ordering::Greater)
        }
        End::Never => branch > 0 && after(&ends.own, branch, Ordering::Equal),
        _ => false,
    }
}

/// What an entry says of a version, from what weighs the most when several entries are
/// about the same vulnerability.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Verdict {
    Affected,
    /// Only a test robot says so, with a list of versions nobody has looked at.
    Doubtful,
    /// A part of it that may be about this version could not be read or compared.
    Unknown,
    /// It was read whole, and is not about this version.
    Clear,
    /// It gives no version to compare: commits only, or a start without an end.
    Silent,
}

/// More than any entry has; what is left out is said to be unread.
const MOST_SPANS: usize = 5000;

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub aliases: Vec<String>,
    pub summary: String,
    pub severity: Option<Severity>,
    /// The vectors it is rated with (`CVSS:3.1/AV:N/…`).
    pub vectors: Vec<String>,
    pub spans: Vec<Span>,
    /// The versions it lists, one a line: some list a thousand.
    pub versions: String,
    /// Those of a part of the project with its own numbers, perhaps.
    pub others: String,
}

/// What is done with an entry the service gave about a project.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Reading {
    Entry(Box<Entry>),
    /// Withdrawn, or not about a vulnerability.
    Nothing,
    /// About other projects.
    Elsewhere,
    /// Its identifier is not one: it is not what it should be.
    Refused,
}

/// Text of others, on one line, without anything a terminal obeys, nor what turns the
/// direction of the text around; at most `limit` characters.
pub fn printable(text: &str, limit: usize) -> String {
    let clean: String = text
        .chars()
        .take(limit * 8)
        .map(|c| match c {
            // What turns the text around, then what is not seen.
            '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' => ' ',
            '\u{2060}'..='\u{206f}' | '\u{ad}' | '\u{34f}' | '\u{115f}'..='\u{1160}' => ' ',
            '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{3164}' => ' ',
            '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' => ' ',
            '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let mut line = String::new();
    for word in clean.split_whitespace() {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if line.chars().count() > limit {
        line = line.chars().take(limit.saturating_sub(1)).collect();
        line.truncate(line.trim_end().len());
        line.push('…');
    }
    line
}

/// An identifier (`CVE-2026-1234`, `GHSA-hwpq-rrpf-pgcq`), or nothing when it does not
/// look like one.
fn identifier(text: &str) -> Option<String> {
    let fits = !text.is_empty()
        && text.len() <= 80
        && text.starts_with(|c: char| c.is_ascii_alphanumeric())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b));
    fits.then(|| text.to_owned())
}

/// Whether a version is one number that counts builds or days (`8492`, `20160923`).
fn counted(version: &str) -> bool {
    version.len() > 3 && version.bytes().all(|b| b.is_ascii_digit())
}

/// The ranges found in an entry about a project.
struct Found<'a> {
    /// What its tags may start with, and the names it goes by.
    project: &'a str,
    names: Vec<String>,
    spans: BTreeSet<Span>,
    /// Bounds that are commits: the list of versions says what they come to.
    commits: bool,
    /// Whether some name something else than the project.
    others: bool,
    /// Versions OSV lists because it took a sentence for one: 2.11.15 of `< 2.11.15`.
    misread: BTreeSet<String>,
}

type Events = Vec<BTreeMap<String, Value>>;

impl Found<'_> {
    fn add(&mut self, from: Option<String>, until: End, worth: Worth) {
        if self.spans.len() >= MOST_SPANS {
            self.spans.insert(Span::unread());
            return;
        }
        self.spans.insert(Span { from, until, worth });
    }

    /// The ranges a list of events draws, each worth `worth` at most, or `open` when it
    /// has no end.
    fn events(&mut self, events: &Events, worth: Worth, open: Worth) {
        let mut start: Option<&str> = None;
        for event in events {
            for (kind, text) in event {
                let end = match kind.as_str() {
                    "introduced" => None,
                    "fixed" => Some(true),
                    "last_affected" => Some(false),
                    _ => continue,
                };
                let Some(text) = text.as_str() else {
                    self.spans.insert(Span::unread());
                    continue;
                };
                match end {
                    None => {
                        if let Some(start) = start.replace(text) {
                            self.since(start, worth, open);
                        }
                    }
                    Some(fixed) => self.pair(start.take(), text, fixed, worth),
                }
            }
        }
        if let Some(start) = start {
            self.since(start, worth, open);
        }
    }

    fn read(&self, text: &str) -> Said {
        bounds::read(text, self.project, &self.names)
    }

    /// What a range is worth, whether it is of the project or names something else.
    fn of_ours(&mut self, ours: bool, worth: Worth) -> Worth {
        self.others |= !ours;
        if ours { worth } else { Worth::Unread }
    }

    /// A range without an end.
    fn since(&mut self, start: &str, worth: Worth, open: Worth) {
        if bounds::is_of_another(start, self.project) {
            return;
        }
        match self.start(start) {
            Some(Ok(from)) => self.add(from, End::Never, worth.max(open)),
            Some(Err(())) => self.add(None, End::Never, Worth::Unread),
            None => self.commits = true,
        }
    }

    /// The version a range starts with. `None`: a commit.
    fn start(&self, text: &str) -> Option<Result<Option<String>, ()>> {
        Some(match self.read(text) {
            Said::Commit => return None,
            Said::Nothing(_) => Ok(None),
            Said::Ranges { ranges, ours: true } => match ranges.as_slice() {
                [Range::Exactly(from) | Range::Since(from) | Range::Branch(from)] => {
                    Ok(Some(from.clone()))
                }
                _ => Err(()),
            },
            Said::Ranges { ours: false, .. } | Said::NotUnderstood => Err(()),
        })
    }

    fn pair(&mut self, start: Option<&str>, end: &str, fixed: bool, worth: Worth) {
        let other = |text: &str| bounds::is_of_another(text, self.project);
        if other(end) || start.is_some_and(other) {
            return;
        }
        // "1.24.14, <=" is up to that version.
        if let (Some(last), "<=" | "<") = (start, end.trim()) {
            return self.pair(None, last, end.trim() == "<", worth);
        }
        // One text given as both ends is a whole sentence: `<= 2.5.3`.
        if start == Some(end) && !fixed {
            return self.sentence(end, worth);
        }
        let from = match start.map_or(Some(Ok(None)), |start| self.start(start)) {
            Some(from) => from,
            None => {
                self.commits = true;
                if self.read(end) != Said::Commit {
                    self.add(None, End::Never, Worth::Unread);
                }
                return;
            }
        };
        let (from, worth) = match from {
            Ok(from) => (from, worth),
            Err(()) => (None, Worth::Unread),
        };
        match self.read(end) {
            Said::Commit => {
                self.commits = true;
                if from.is_some() {
                    self.add(from, End::Never, Worth::Unread);
                }
            }
            Said::Nothing(Nothing::Any) => self.add(from, End::Never, worth),
            // "2.1 and later, corrected in 0" has no correction; "all up to 0" says
            // that no version was given.
            Said::Nothing(Nothing::Zero) if fixed && from.is_some() => {
                self.add(from, End::Never, worth);
            }
            Said::Nothing(_) | Said::NotUnderstood => self.add(from, End::Never, Worth::Unread),
            Said::Ranges { ranges, ours } => {
                let worth = self.of_ours(ours, worth);
                for range in ranges {
                    let until = match range {
                        Range::Exactly(end) | Range::Branch(end) if fixed => End::Fixed(end),
                        Range::Exactly(end) => End::Last(end),
                        Range::Branch(start) => End::Branch(start),
                        Range::Between(None, Stop::Before(end)) => End::Fixed(end),
                        Range::Between(None, Stop::At(end)) => End::Last(end),
                        Range::Between(Some(_), _) | Range::Since(_) => {
                            self.add(None, End::Never, Worth::Unread);
                            continue;
                        }
                    };
                    self.add(from.clone(), until, worth);
                }
            }
        }
    }

    fn sentence(&mut self, text: &str, worth: Worth) {
        let (ranges, ours) = match self.read(text) {
            Said::Commit => {
                self.commits = true;
                return;
            }
            Said::Nothing(_) | Said::NotUnderstood => {
                return self.add(None, End::Never, Worth::Unread);
            }
            Said::Ranges { ranges, ours } => (ranges, ours),
        };
        let worth = self.of_ours(ours, worth);
        if !matches!(ranges.as_slice(), [Range::Exactly(_)]) {
            let words = text.split([' ', ',', ';', '(', ')', '<', '>', '=']);
            let words = words.filter_map(|word| bounds::plain(word, self.project));
            self.misread.extend(words);
        }
        for range in ranges {
            match range {
                Range::Exactly(version) => {
                    self.add(Some(version.clone()), End::Last(version), worth);
                }
                Range::Branch(start) => self.add(Some(start.clone()), End::Branch(start), worth),
                Range::Between(from, Stop::Before(end)) => self.add(from, End::Fixed(end), worth),
                Range::Between(from, Stop::At(end)) => self.add(from, End::Last(end), worth),
                Range::Since(from) => self.add(Some(from), End::Never, worth.max(Worth::Open)),
            }
        }
    }

    /// What was read in the text of an entry: a list of events, each list with where it
    /// was read, or of an older form, the events themselves.
    fn extracted(&mut self, lists: &Value, mut worth: impl FnMut(&Value) -> Option<Worth>) {
        let Some(lists) = lists.as_array() else {
            if !lists.is_null() {
                self.spans.insert(Span::unread());
            }
            return;
        };
        let mut bare = Events::new();
        for list in lists {
            if list.get("range").is_none() {
                match Events::deserialize(&Value::Array(vec![list.clone()])) {
                    Ok(event) => bare.extend(event),
                    Err(_) => drop(self.spans.insert(Span::unread())),
                }
                continue;
            }
            let source = list["source"].as_str().unwrap_or_default();
            // What it links to is not always the correction; and the packages of a
            // distribution have numbers of their own.
            if source.starts_with("REFERENCES_") || list["strategy"] == "InverseAffectedRanges" {
                continue;
            }
            let Some(worth) = worth(list) else {
                continue;
            };
            match Events::deserialize(&list["range"]) {
                Ok(events) => self.events(&events, worth, Worth::Open),
                Err(_) => drop(self.spans.insert(Span::unread())),
            }
        }
        if let Some(worth) = worth(&Value::Null) {
            self.events(&bare, worth, Worth::Open);
        }
    }
}

/// What a CPE names (`cpe:2.3:a:openbsd:openssh:9.8:…`): `a` for a program, its vendor
/// and its name.
fn product(cpe: &str) -> Option<(&str, &str, &str)> {
    let mut parts = cpe.strip_prefix("cpe:2.3:")?.split(':');
    Some((parts.next()?, parts.next()?, parts.next()?))
}

fn compact(name: &str) -> String {
    let letters = name.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}

/// What a range OSV read in an entry, and could not tie to a repository, is worth for
/// the project: `None` when it names something else. `cpes` are the names it was found
/// under, `resolved` those of the ranges that were tied to the project.
fn unresolved(
    cpes: &Value,
    resolved: &BTreeSet<(String, String)>,
    names: &[String],
    alone: bool,
) -> Option<Worth> {
    let cpes: Vec<(&str, &str, &str)> = cpes
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|cpe| product(cpe.as_str()?))
        .collect();
    let is_near = |name: &str| bounds::names(name).iter().any(|word| names.contains(word));
    if cpes.is_empty() {
        // The record is about one project, or it cannot be told which one this is of: a
        // tool for Kubernetes is filed under its repository.
        let other = !resolved.is_empty() && !resolved.iter().any(|(_, name)| is_near(name));
        return Some(if alone && !other {
            Worth::Untied
        } else {
            Worth::Unread
        });
    }
    let is_ours = |(_, vendor, name): &(&str, &str, &str)| {
        let name = compact(name);
        resolved
            .iter()
            .any(|(v, n)| v == vendor && compact(n) == name)
            || names.iter().any(|ours| compact(ours) == name)
    };
    if cpes.iter().any(is_ours) {
        Some(Worth::Untied)
    } else {
        let near = |(part, _, name): &(&str, &str, &str)| *part == "a" && is_near(name);
        cpes.iter().any(near).then_some(Worth::Unread)
    }
}

// The format of OSV: https://ossf.github.io/osv-schema/. Only what is used.

impl Raw {
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// `null` is what is left out.
fn or_default<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(
    given: D,
) -> Result<T, D::Error> {
    Ok(Option::deserialize(given)?.unwrap_or_default())
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Raw {
    #[serde(deserialize_with = "or_default")]
    id: String,
    #[serde(deserialize_with = "or_default")]
    aliases: Vec<String>,
    withdrawn: Option<String>,
    #[serde(deserialize_with = "or_default")]
    summary: String,
    #[serde(deserialize_with = "or_default")]
    details: String,
    #[serde(deserialize_with = "or_default")]
    severity: Vec<RawSeverity>,
    #[serde(deserialize_with = "or_default")]
    affected: Vec<RawAffected>,
    database_specific: Option<Value>,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
struct RawSeverity {
    #[serde(deserialize_with = "or_default")]
    score: String,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
struct RawAffected {
    package: Option<RawPackage>,
    #[serde(deserialize_with = "or_default")]
    ranges: Vec<RawRange>,
    #[serde(deserialize_with = "or_default")]
    versions: Vec<String>,
    #[serde(deserialize_with = "or_default")]
    severity: Vec<RawSeverity>,
    ecosystem_specific: Option<Value>,
    database_specific: Option<Value>,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
struct RawPackage {
    ecosystem: String,
    name: String,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
struct RawRange {
    #[serde(deserialize_with = "or_default")]
    r#type: String,
    #[serde(deserialize_with = "or_default")]
    repo: String,
    #[serde(deserialize_with = "or_default")]
    events: Events,
    database_specific: Option<Value>,
}

impl Entry {
    /// What an entry says of `project`.
    pub fn read(raw: &Raw, project: &Project) -> Reading {
        let Some(id) = identifier(&raw.id) else {
            return Reading::Refused;
        };
        // `V8-FRESHNESS` asks for a recent version.
        if raw.withdrawn.is_some() || id == "V8-FRESHNESS" {
            return Reading::Nothing;
        }
        let git = project.ecosystem == GIT;
        let places = project.places();
        let is_ours =
            |range: &RawRange| range.r#type == "GIT" && places.contains(&place(&range.repo));
        let short = project.short();
        let mut found = Found {
            project: short,
            names: bounds::names(&project.name),
            spans: BTreeSet::new(),
            commits: false,
            others: false,
            misread: BTreeSet::new(),
        };
        // Whether every repository of the entry is this one.
        let alone = raw
            .affected
            .iter()
            .flat_map(|affected| &affected.ranges)
            .all(|range| range.r#type != "GIT" || is_ours(range));
        let (mut listed, mut others) = (BTreeSet::new(), BTreeSet::new());
        // Whether some of the versions listed are surely of the project.
        let mut tagged = false;
        let mut resolved = BTreeSet::new();
        let mut about = false;
        let mut ratings = vec![raw.database_specific.as_ref()];
        let mut vectors: Vec<&RawSeverity> = raw.severity.iter().collect();
        for affected in &raw.affected {
            let ours: Vec<&RawRange> = if git {
                affected.ranges.iter().filter(|r| is_ours(r)).collect()
            } else {
                Vec::new()
            };
            let named = affected
                .package
                .as_ref()
                .is_some_and(|package| !git && project.is(&package.ecosystem, &package.name));
            if ours.is_empty() && !named {
                continue;
            }
            about = true;
            ratings.push(affected.ecosystem_specific.as_ref());
            let specific = affected.database_specific.as_ref();
            ratings.push(specific);
            vectors.extend(&affected.severity);
            // The ranges that never end are true in the registries of languages; those
            // of Bitnami are often those of a correction nobody noted.
            let open = if project.ecosystem == "Bitnami" {
                Worth::Open
            } else {
                Worth::Said
            };
            // GitHub writes there the end of those that nothing corrects.
            let known = specific.and_then(|s| s["last_known_affected_version_range"].as_str());
            for range in &affected.ranges {
                if range.r#type == "GIT" {
                    continue;
                }
                let mut events = range.events.clone();
                let ended = |event: &BTreeMap<String, Value>| {
                    event.contains_key("fixed") || event.contains_key("last_affected")
                };
                if let Some(known) = known
                    && !events.last().is_some_and(ended)
                {
                    let end = BTreeMap::from([("last_affected".to_owned(), known.into())]);
                    events.push(end);
                }
                found.events(&events, Worth::Said, open);
            }
            // For a repository, what OSV read in the text of the entry.
            for range in ours {
                let more = range.database_specific.as_ref().unwrap_or(&Value::Null);
                let said = if project.is_line_of(&place(&range.repo)) {
                    Worth::Said
                } else {
                    Worth::Untied
                };
                found.extracted(&more["extracted_events"], |list| {
                    let cpe = list.get("cpe").or(more.get("cpe"));
                    let cpe = cpe.and_then(Value::as_str).unwrap_or_default();
                    if let Some(("a", vendor, name)) = product(cpe) {
                        resolved.insert((vendor.to_owned(), name.to_owned()));
                    }
                    // The versions of a system it is in are not its own.
                    (!cpe.starts_with("cpe:2.3:o:")).then_some(said)
                });
                // Older entries do not say where they read these: of other products too.
                let worth = if affected.versions.is_empty() {
                    Worth::Said
                } else {
                    Worth::Unread
                };
                if let Ok(events) = Events::deserialize(&more["versions"]) {
                    found.events(&events, worth, Worth::Open);
                }
                // A range of commits without an end is in every version since.
                let ends =
                    |event: &BTreeMap<String, Value>| event.keys().any(|kind| kind != "introduced");
                if found.spans.is_empty()
                    && !range.events.is_empty()
                    && !range.events.iter().any(ends)
                {
                    found.add(None, End::Never, Worth::Open);
                }
            }
            if let Some(specific) = specific {
                for left in specific["unresolved_ranges"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    // Of this entry, or of a system it is in: it is not said.
                    if let Ok(events) = Events::deserialize(&left["events"]) {
                        found.events(&events, Worth::Unread, Worth::Unread);
                    }
                }
            }
            // The list is of all the repositories of the block together: whose 10.1.0 is
            // it? It cannot be told, unless the tag has the name of the project.
            let mixed = affected
                .ranges
                .iter()
                .any(|range| range.r#type == "GIT" && !is_ours(range));
            for text in &affected.versions {
                let named = text
                    .get(..short.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(short));
                if mixed && !named {
                    if let Some(version) = bounds::plain(text, short) {
                        others.insert(version);
                    }
                    continue;
                }
                // A sentence, which was read above.
                if text.contains([' ', '<', '>', '=']) {
                    continue;
                }
                match bounds::of_tag(text, short, &found.names) {
                    Some(Ok(version)) if version != "0" => tagged |= listed.insert(version),
                    Some(Err(version)) => tagged |= others.insert(version),
                    _ => {}
                }
            }
        }
        if !about {
            return Reading::Elsewhere;
        }
        // What OSV read and could not tie to a tag: releases just out, among others.
        let specific = raw.database_specific.as_ref().unwrap_or(&Value::Null);
        for left in specific["unresolved_ranges"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|_| git)
        {
            let Some(worth) = unresolved(&left["cpes"], &resolved, &found.names, alone) else {
                continue;
            };
            let mut more = Found {
                project: short,
                names: found.names.clone(),
                spans: BTreeSet::new(),
                commits: false,
                others: false,
                misread: BTreeSet::new(),
            };
            let empty = Vec::new();
            let lists = left["extracted_events"].as_array().unwrap_or(&empty);
            // Events that are not in lists go together.
            let whole = lists.iter().all(|list| list.get("range").is_some());
            for list in lists.chunks(if whole { 1 } else { lists.len() }) {
                more.spans.clear();
                more.extracted(&Value::Array(list.to_vec()), |_| Some(worth));
                // The numbers in a story are of anything.
                let told = found.spans.iter().any(|span| span.worth == Worth::Said);
                if list[0]["source"] == "DESCRIPTION" {
                    if told {
                        continue;
                    }
                    more.spans.retain(|span| match &span.until {
                        End::Fixed(end) | End::Last(end) => end.contains('.'),
                        End::Branch(_) => true,
                        End::Never => false,
                    });
                }
                // "Before 3.43.2" does not say since when: the range that does is right.
                let left = |span: &&Span| !found.spans.iter().any(|known| known.replaces(span));
                let left: Vec<Span> = more.spans.iter().filter(left).cloned().collect();
                found.spans.extend(left);
            }
            found.commits |= more.commits;
            found.others |= more.others;
        }
        // Nothing is said of the project itself: these numbers may not be its own.
        if found.others && !found.spans.iter().any(|span| span.worth <= Worth::Untied) {
            found.spans.insert(Span::unread());
        }
        if found.commits && !tagged && !found.spans.is_empty() {
            found.spans.insert(Span::unread());
        }
        // The ranges say whether they are concerned.
        listed.retain(|version| !found.misread.contains(version));
        // Of two ranges with the same end, the one that says since when is right; if it
        // is not, the version is in the list all the same.
        if !listed.is_empty() {
            let since: BTreeSet<Span> = found
                .spans
                .iter()
                .filter(|span| span.has_start())
                .cloned()
                .collect();
            let is_less =
                |span: &Span| span.from.is_none() && since.iter().any(|known| known.replaces(span));
            found.spans.retain(|span| !is_less(span));
        }
        let mut severity = ratings
            .into_iter()
            .flatten()
            .filter_map(|given| given["severity"].as_str())
            .filter_map(Severity::parse)
            .max();
        if severity.is_none() {
            // The words are not given: they follow from the vector.
            severity = vectors.iter().filter_map(|v| cvss::rating(&v.score)).max();
        }
        let summary = if raw.summary.trim().is_empty() {
            &raw.details
        } else {
            &raw.summary
        };
        let mut aliases: Vec<String> = raw.aliases.iter().filter_map(|a| identifier(a)).collect();
        aliases.truncate(50);
        let mut vectors: Vec<String> = vectors
            .into_iter()
            .take(100)
            .map(|v| printable(&v.score, 200))
            .collect();
        vectors.sort();
        vectors.dedup();
        vectors.truncate(8);
        let lines = |versions: BTreeSet<String>| Vec::from_iter(versions).join("\n");
        Reading::Entry(Box::new(Entry {
            id,
            aliases,
            summary: printable(summary, 300),
            severity,
            vectors,
            spans: found.spans.into_iter().collect(),
            versions: lines(listed),
            others: lines(others),
        }))
    }

    /// Whether it is a report of OSS-Fuzz, made by a robot.
    fn by_robot(&self) -> bool {
        self.id.starts_with("OSV-")
    }

    /// Whether it gives no version at all: commits only.
    pub fn is_silent(&self) -> bool {
        self.spans.is_empty() && self.versions.is_empty()
    }

    /// About how much memory it takes.
    pub fn weight(&self) -> usize {
        500 + self.versions.len() + self.others.len() + 150 * self.spans.len()
    }

    /// The versions its ranges say correct it.
    pub fn corrections(&self) -> impl Iterator<Item = &String> {
        self.spans.iter().filter_map(|span| match &span.until {
            End::Fixed(fixed) if span.worth <= Worth::Untied => Some(fixed),
            _ => None,
        })
    }

    /// What it says of `version`, in the form of [`plain`]. `corrections` are those of
    /// all the entries about the same vulnerability.
    ///
    /// [`plain`]: bounds::plain
    pub fn judge(&self, version: &str, corrections: &[&String]) -> Verdict {
        let lists = |versions: &str| {
            let mut versions = versions.lines();
            versions.any(|other| other == version || same(version, other))
        };
        if lists(&self.versions) {
            return if self.by_robot() {
                Verdict::Doubtful
            } else {
                Verdict::Affected
            };
        }
        let mut verdict = if self.is_silent() {
            Verdict::Silent
        } else {
            Verdict::Clear
        };
        let mut open = false;
        let last = self.spans.iter();
        let last = last.filter(|span| span.from.is_none() || span.has_start());
        let last = last.filter_map(|span| match &span.until {
            End::Last(last) if span.worth <= Worth::Untied => Some(last),
            _ => None,
        });
        let ends = Ends {
            all: corrections,
            own: self.corrections().collect(),
            last: last.collect(),
        };
        for span in &self.spans {
            match (span.place(version), span.worth) {
                (Place::Out, _) => {}
                _ if corrected_in_its_branch(span, version, &ends) => {}
                (Place::In, Worth::Said | Worth::Untied) => return Verdict::Affected,
                (Place::In, Worth::Open) => open = true,
                (Place::In, Worth::Unread) | (Place::Unsure, _) => verdict = Verdict::Unknown,
            }
        }
        if verdict == Verdict::Clear && lists(&self.others) {
            verdict = Verdict::Unknown;
        }
        if verdict == Verdict::Clear && open {
            verdict = Verdict::Silent;
        }
        verdict
    }

    /// The ends of its ranges `version` is in.
    pub fn ends<'a>(&'a self, version: &'a str) -> impl Iterator<Item = &'a End> {
        let around = self
            .spans
            .iter()
            .filter(|span| span.worth <= Worth::Untied && span.place(version) == Place::In);
        around.map(|span| &span.until)
    }
}
