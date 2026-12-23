//! An entry of OSV, reduced to what is needed: what it is about, and the versions of a
//! project it is true of. Everything in it was written by others and came through the
//! network: it is cleaned and shortened here, once, before it goes anywhere.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use ferro_brew::version;
use serde::{Deserialize, Serialize};
use serde_json::Value;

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
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    /// The first version without the vulnerability.
    Fixed(String),
    /// The last version with it.
    Last(String),
    /// It is in every version since.
    Never,
}

/// A range of versions with the vulnerability.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Span {
    /// Its first version; `None`: since the beginning.
    pub from: Option<String>,
    pub until: End,
}

impl Span {
    fn counted(&self) -> bool {
        match &self.until {
            End::Fixed(end) | End::Last(end) => counted(end),
            End::Never => self.from.as_deref().is_some_and(counted),
        }
    }

    fn contains(&self, version: &str) -> bool {
        if self.counted() && !counted(version) {
            return false;
        }
        let compare = |other: &str| version::compare(version, other);
        self.from
            .as_ref()
            .is_none_or(|from| compare(from) != Ordering::Less)
            && match &self.until {
                End::Fixed(fixed) => compare(fixed) == Ordering::Less,
                End::Last(last) => compare(last) != Ordering::Greater,
                End::Never => true,
            }
    }
}

/// How many numbers two versions start with in common: 2 for `9.0.125` and `9.0.72`.
fn shared(a: &str, b: &str) -> usize {
    let (a, b) = (a.split(['.', '-']), b.split(['.', '-']));
    a.zip(b).take_while(|(a, b)| a == b).count()
}

/// Many ranges say "all before 10.1.6", and leave out that 9.0.72 corrected it too for
/// those who stay with 9.0: such a correction, when an entry has it, is the one that
/// counts for 9.0.125. Not for 9.1.0, which may have come out before it.
fn corrected_in_its_branch(span: &Span, version: &str, corrections: &[&String]) -> bool {
    let End::Fixed(end) = &span.until else {
        return false;
    };
    let branch = version.split(['.', '-']).count() - 1;
    span.from.is_none()
        && corrections.iter().any(|fixed| {
            shared(fixed, version) >= branch.max(shared(end, version) + 1)
                && version::compare(version, fixed) != Ordering::Less
        })
}

/// What an entry says of a version.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    Affected,
    /// Only a test robot says so, with a list of versions nobody has looked at.
    Doubtful,
    Clear,
    /// The entry names commits, no version: it cannot be told.
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub aliases: Vec<String>,
    pub summary: String,
    pub severity: Option<Severity>,
    /// The vectors it is rated with (`CVSS:3.1/AV:N/…`).
    pub vectors: Vec<String>,
    pub spans: Vec<Span>,
    /// The versions it lists, when it declares no range.
    pub versions: Vec<String>,
}

/// Text of others, on one line, without anything a terminal obeys, nor what turns the
/// direction of the text around; at most `limit` characters.
pub fn printable(text: &str, limit: usize) -> String {
    let clean: String = text
        .chars()
        .take(limit * 8)
        .map(|c| match c {
            '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' => ' ',
            '\u{feff}' => ' ',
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

/// An identifier (`CVE-2026-1234`), or nothing when it does not look like one, or is
/// not the one of a vulnerability: `V8-FRESHNESS` asks for a recent version.
fn identifier(text: &str) -> Option<String> {
    let fits = text.len() <= 80
        && text != "V8-FRESHNESS"
        && text.bytes().any(|b| b.is_ascii_digit())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b));
    fits.then(|| text.to_owned())
}

/// A version as projects write it in their tags (`curl-8_10_0`, `v1.2`, `n6.1`), in the
/// form it is compared in. `project` may start the tag, and have digits of its own.
pub fn plain(tag: &str, project: &str) -> Option<String> {
    let lower = tag.to_lowercase();
    let rest = lower
        .strip_prefix(&project.to_lowercase())
        .unwrap_or(&lower);
    let rest = &rest[rest.find(|c: char| c.is_ascii_digit())?..];
    let rest = rest.strip_suffix("-na").unwrap_or(rest);
    let rest = rest.strip_suffix("-final").unwrap_or(rest);
    let usable = rest.len() <= 60
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.+~:".contains(&b));
    usable.then(|| rest.replace('_', "."))
}

/// The bound of a range, when it is a version: not a commit, nor `6.*`.
fn bound(text: &str, project: &str) -> Option<String> {
    let commit = (6..=40).contains(&text.len())
        && text.bytes().all(|b| b.is_ascii_hexdigit())
        && (text.len() == 40 || text.bytes().any(|b| b.is_ascii_alphabetic()));
    if commit { None } else { plain(text, project) }
}

/// Whether a version is one number that counts builds or days (`8492`, `20160923`).
fn counted(version: &str) -> bool {
    version.len() > 3 && version.bytes().all(|b| b.is_ascii_digit())
}

/// The ranges the events of a list draw. One with a bound that cannot be read is left
/// out, and so is one without an end unless `endless`.
fn spans(events: &[BTreeMap<String, Value>], project: &str, endless: bool, into: &mut Vec<Span>) {
    // `Some(None)`: open since the beginning. `None`: not open.
    let mut open: Option<Option<String>> = None;
    let mut add = |span: Span| {
        if !into.contains(&span) {
            into.push(span);
        }
    };
    let mut readable = true;
    for event in events {
        for (kind, version) in event {
            let Some(version) = version.as_str() else {
                continue;
            };
            match kind.as_str() {
                "introduced" => {
                    let from = match version {
                        "0" | "" => Some(None),
                        version => bound(version, project).map(Some),
                    };
                    readable = from.is_some();
                    open = from;
                }
                "fixed" | "last_affected" => {
                    let Some(until) = bound(version, project) else {
                        (open, readable) = (None, true);
                        continue;
                    };
                    if readable {
                        let until = if kind == "fixed" {
                            End::Fixed(until)
                        } else {
                            End::Last(until)
                        };
                        let from = open.take().flatten();
                        add(Span { from, until });
                    }
                    (open, readable) = (None, true);
                }
                _ => {}
            }
        }
    }
    if endless && let Some(from) = open {
        let until = End::Never;
        add(Span { from, until });
    }
}

// The format of OSV: https://ossf.github.io/osv-schema/. Only what is used.

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Raw {
    id: String,
    aliases: Vec<String>,
    withdrawn: Option<String>,
    summary: String,
    details: String,
    severity: Vec<RawSeverity>,
    affected: Vec<RawAffected>,
    database_specific: Option<Value>,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
struct RawSeverity {
    score: String,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
struct RawAffected {
    package: Option<RawPackage>,
    ranges: Vec<RawRange>,
    versions: Vec<String>,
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
    r#type: String,
    repo: String,
    events: Vec<BTreeMap<String, Value>>,
    database_specific: Option<Value>,
}

impl Entry {
    /// What an entry says of `project`; `None` when it is withdrawn, or about something
    /// else.
    pub fn read(raw: &Raw, project: &Project) -> Option<Entry> {
        let id = identifier(&raw.id).filter(|_| raw.withdrawn.is_none())?;
        let git = project.ecosystem == GIT;
        let wanted = place(&project.name);
        let short = project.short();
        let mut found = Vec::new();
        let mut listed = Vec::new();
        let mut about = false;
        let mut ratings = vec![raw.database_specific.as_ref()];
        let mut vectors: Vec<&RawSeverity> = raw.severity.iter().collect();
        for affected in &raw.affected {
            let ours: Vec<&RawRange> = if git {
                let ranges = affected.ranges.iter();
                ranges
                    .filter(|range| range.r#type == "GIT" && place(&range.repo) == wanted)
                    .collect()
            } else {
                Vec::new()
            };
            let named = affected.package.as_ref().is_some_and(|package| {
                !git && package.ecosystem == project.ecosystem && package.name == project.name
            });
            if ours.is_empty() && !named {
                continue;
            }
            about = true;
            ratings.push(affected.ecosystem_specific.as_ref());
            ratings.push(affected.database_specific.as_ref());
            vectors.extend(&affected.severity);
            // The ranges that never end are true in the registries of languages; those
            // of Bitnami are often those of a correction nobody noted.
            let endless = project.ecosystem != "Bitnami";
            for range in &affected.ranges {
                if range.r#type != "GIT" {
                    spans(&range.events, short, endless, &mut found);
                }
            }
            // For a repository, what OSV read in the text of the entry.
            for range in ours {
                let Some(more) = &range.database_specific else {
                    continue;
                };
                let events = |value: &Value| -> Vec<BTreeMap<String, Value>> {
                    serde_json::from_value(value.clone()).unwrap_or_default()
                };
                for extracted in more["extracted_events"].as_array().into_iter().flatten() {
                    // What it links to is not always the correction; and the versions of
                    // a system it is in are not its own.
                    let source = extracted["source"].as_str().unwrap_or_default();
                    let cpe = extracted["cpe"].as_str().unwrap_or_default();
                    if !source.starts_with("REFERENCES_") && !cpe.starts_with("cpe:2.3:o:") {
                        spans(&events(&extracted["range"]), short, false, &mut found);
                    }
                }
                // Older entries do not say where they read these: of other products too.
                if affected.versions.is_empty() {
                    spans(&events(&more["versions"]), short, false, &mut found);
                }
            }
            listed.extend(affected.versions.iter().filter_map(|v| plain(v, short)));
        }
        if !about {
            return None;
        }
        if !found.is_empty() {
            listed.clear();
        }
        listed.sort();
        listed.dedup();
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
            .map(|v| printable(&v.score, 200))
            .collect();
        vectors.sort();
        vectors.dedup();
        vectors.truncate(8);
        Some(Entry {
            id,
            aliases,
            summary: printable(summary, 300),
            severity,
            vectors,
            spans: found,
            versions: listed,
        })
    }

    /// Whether it is a report of OSS-Fuzz, made by a robot.
    fn by_robot(&self) -> bool {
        self.id.starts_with("OSV-")
    }

    /// The versions its ranges say correct it.
    pub fn corrections(&self) -> impl Iterator<Item = &String> {
        self.spans.iter().filter_map(|span| match &span.until {
            End::Fixed(fixed) => Some(fixed),
            _ => None,
        })
    }

    /// What it says of `version`, in the form of [`plain`]. `corrections` are those of
    /// all the entries about the same vulnerability.
    pub fn judge(&self, version: &str, corrections: &[&String]) -> Verdict {
        if !self.spans.is_empty() {
            // A project that counted its builds and then gave versions: `1.2.0` is not
            // before `8492`.
            if !counted(version) && self.spans.iter().all(Span::counted) {
                return Verdict::Unknown;
            }
            let true_of = |span: &Span| {
                span.contains(version) && !corrected_in_its_branch(span, version, corrections)
            };
            return if self.spans.iter().any(true_of) {
                Verdict::Affected
            } else {
                Verdict::Clear
            };
        }
        if self.versions.is_empty() {
            return Verdict::Unknown;
        }
        let same = |other: &String| version::compare(version, other) == Ordering::Equal;
        match self.versions.iter().any(same) {
            true if self.by_robot() => Verdict::Doubtful,
            true => Verdict::Affected,
            false => Verdict::Clear,
        }
    }

    /// The ends of its ranges `version` is in.
    pub fn ends<'a>(&'a self, version: &'a str) -> impl Iterator<Item = &'a End> {
        let around = self.spans.iter().filter(|span| span.contains(version));
        around.map(|span| &span.until)
    }
}
