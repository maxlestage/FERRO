//! An entry of OSV, reduced to what is needed: what it is about, and what it states of
//! the versions of a project. Everything in it was written by others and came through the
//! network: it is cleaned and shortened here, once, before it goes anywhere. Nothing is
//! decided here (see `judge.rs`): what is stated is written down with who states it, and
//! what is there but could not be read is written down too.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::bounds::{self, Nothing, Range, Said, Stop};
use super::cvss;
use super::judge::{End, Gap, Of, Start, Statement, Voice};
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

/// More statements than any entry has; what is left out is said not to be read.
const MOST_STATEMENTS: usize = 5000;
/// How many other names of an entry are kept, and how many versions its text names.
const MOST_NAMES: usize = 50;
const MOST_NAMED: usize = 200;

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub aliases: Vec<String>,
    pub summary: String,
    pub severity: Option<Severity>,
    /// The vectors it is rated with (`CVSS:3.1/AV:N/…`).
    pub vectors: Vec<String>,
    /// What it states of the versions of the project.
    pub statements: Vec<Statement>,
    /// What it states of them and could not be read.
    pub gaps: Vec<(Voice, Gap)>,
    /// The ranges it gives of other products and systems: the versions it lists may come
    /// from these.
    pub foreign: Vec<Statement>,
    /// Whether it names the commit of a correction.
    pub commits: bool,
    /// What its text names that looks like a version, one a line, whatever it is of.
    pub named: String,
    /// Whether its text says that older versions may have it too, or were not looked at.
    pub vague: bool,
    /// What it is when it is not about a vulnerability: `unmaintained`, `unsound`.
    pub notice: Option<String>,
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

/// What a text names that looks like a version: numbers with points between them.
fn versions_named(text: &str) -> BTreeSet<String> {
    let words = text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'));
    let mut found = BTreeSet::new();
    for word in words {
        let word = word.trim_matches('.');
        let word = word.strip_prefix(['v', 'V']).unwrap_or(word);
        let mut parts = word.split('.');
        let is_one = (3..=40).contains(&word.len())
            && word.contains('.')
            && parts.all(|part| part.starts_with(|c: char| c.is_ascii_digit()));
        if is_one && found.len() < MOST_NAMED {
            found.insert(word.to_lowercase());
        }
    }
    found
}

/// Whether a text says that versions it does not give may have it too: "earlier,
/// unsupported Django series were not evaluated and may also be affected".
fn is_vague(text: &str) -> bool {
    let text = text.to_lowercase();
    let mut sentences = text.split(". ");
    sentences.any(|sentence| {
        let older = [
            "earlier",
            "older",
            "previous",
            "prior",
            "unsupported",
            "end of life",
        ];
        let doubt = [
            "not evaluated",
            "not been evaluated",
            "not tested",
            "not assessed",
            "not analyzed",
            "may also",
            "might also",
            "could also",
            "are also",
            "may be affected",
            "might be affected",
            "may be vulnerable",
            "likely",
            "no longer supported",
        ];
        older.iter().any(|word| sentence.contains(word))
            && doubt.iter().any(|word| sentence.contains(word))
    })
}

/// Whether one of the pages an entry links to is an advisory the project published on
/// GitHub, in its own repository. For the package of a registry, whose repository is not
/// known here, it is enough that the advisory is this very one.
fn is_published(raw: &Raw, project: &Project) -> bool {
    let places = project.places();
    raw.references.iter().any(|link| {
        let link = place(&link.url);
        let Some((repository, advisory)) = link.split_once("/security/advisories/ghsa-") else {
            return false;
        };
        if project.ecosystem == GIT {
            places.iter().any(|place| place == repository)
        } else {
            raw.id.to_lowercase().strip_prefix("ghsa-") == Some(advisory)
        }
    })
}

/// Who the entries of a database speak for. One of GitHub (GHSA) is the word of the
/// project when the project published it; the others were written by GitHub from what it
/// read elsewhere.
fn voice_of(raw: &Raw, project: &Project) -> Voice {
    let kind = raw.id.split('-').next().unwrap_or_default();
    match kind {
        "GHSA" if is_published(raw, project) => Voice::Project,
        // Bitnami writes the ranges of the NIST again, for the versions it packages.
        "BIT" => Voice::Nvd,
        // The library and the tools of Go are those of the people who keep the list.
        "GO" if matches!(project.name.as_str(), "stdlib" | "toolchain") => Voice::Project,
        _ if is_own(kind, raw, project) => Voice::Project,
        _ => Voice::Advisory,
    }
}

/// The authorities that number the vulnerabilities of their own programs, or the names
/// their databases give, and where these programs are. Many number those of others too:
/// of EEF, one in eight is of Erlang/OTP, and OpenSSL gives its own versions in entries
/// that are also filed under Node.js. An authority that is not here is somebody else.
#[rustfmt::skip]
const OWN: &[(&str, &[&str])] = &[
    ("CURL", &["github.com/curl/"]),
    ("DSF", &["github.com/django/"]),
    ("Docker", &["github.com/docker/", "github.com/moby/"]),
    ("EEF", &["github.com/erlang/"]),
    ("GRAFANA", &["github.com/grafana/"]),
    ("Gitea", &["github.com/go-gitea/"]),
    ("Go", &["github.com/golang/"]),
    ("HDFG", &["github.com/hdfgroup/"]),
    ("HashiCorp", &["github.com/hashicorp/"]),
    ("Kong", &["github.com/kong/", "github.com/kumahq/"]),
    ("Linaro", &["github.com/mbed-tls/"]),
    ("Mattermost", &["github.com/mattermost/"]),
    ("OSEC", &["github.com/ocaml/"]),
    ("OpenVPN", &["github.com/openvpn/"]),
    ("PSF", &["github.com/python/", "github.com/pypa/"]),
    ("PostgreSQL", &["github.com/postgres/", "github.com/pgadmin-org/", "github.com/pgjdbc/"]),
    ("Tcpdump", &["github.com/the-tcpdump-group/"]),
    ("Tigera", &["github.com/projectcalico/"]),
    ("Vim", &["github.com/vim/"]),
    ("apache", &["github.com/apache/"]),
    ("chainguard", &["github.com/chainguard-dev/"]),
    ("curl", &["github.com/curl/"]),
    ("elastic", &["github.com/elastic/"]),
    ("f5", &["github.com/nginx/"]),
    ("glibc", &["sourceware.org/git/glibc"]),
    ("harborist", &["github.com/nvm-sh/"]),
    ("kubernetes", &["github.com/kubernetes/", "github.com/kubernetes-sigs/"]),
    ("mongodb", &["github.com/mongodb/"]),
    ("openssl", &["github.com/openssl/"]),
    ("php", &["github.com/php/"]),
    ("wolfSSL", &["github.com/wolfssl/"]),
];

/// Whether what an authority writes of the versions of a project is the word of that
/// project. `GitHub_M` writes what a project published on GitHub, this one or another.
fn is_own(authority: &str, raw: &Raw, project: &Project) -> bool {
    let own = OWN.iter().filter(|(name, _)| *name == authority);
    let mut own = own.flat_map(|(_, places)| *places);
    let places = project.places();
    own.any(|own| places.iter().any(|place| place.starts_with(own)))
        || (matches!(authority, "GitHub_M" | "EEF") && is_published(raw, project))
}

/// Who says it and of what, for the ranges that are read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct By {
    voice: Voice,
    of: Of,
    /// Whether a range without an end is in every version since: true in the registries
    /// of languages; elsewhere, nobody wrote the correction.
    endless: bool,
}

/// What an entry says about a project.
struct Found<'a> {
    /// What its tags may start with, and the names it goes by.
    project: &'a str,
    names: Vec<String>,
    /// The first number of its versions, when its name gives it (`/v3` in Go).
    line: Option<&'a str>,
    statements: BTreeSet<Statement>,
    foreign: BTreeSet<Statement>,
    gaps: BTreeSet<(Voice, Gap)>,
    commits: bool,
    /// Versions OSV lists because it took a sentence for one: 2.11.15 of `< 2.11.15`.
    misread: BTreeSet<String>,
}

type Events = Vec<BTreeMap<String, Value>>;

impl Found<'_> {
    /// Something was there and is not understood.
    fn gap(&mut self, by: By, gap: Gap) {
        // Of something else, it takes nothing from what is known of the project.
        if by.of != Of::Another {
            self.gaps.insert((by.voice, gap));
        }
    }

    fn add(&mut self, from: Start, until: End, by: By) {
        // A module without a number may have versions from 2 on, of before the numbers.
        let is_later = |bound: Option<&str>| {
            let first = bound.and_then(|b| b.split('.').next()?.parse::<u64>().ok());
            first.is_some_and(|first| first > 1)
        };
        let start = match &from {
            Start::At(start) => Some(start.as_str()),
            _ => None,
        };
        let whole = self.line == Some("1") && (is_later(start) || is_later(until.version()));
        let line = self.line.filter(|_| !whole).map(str::to_owned);
        // It goes on, or ends, in the module with a number.
        let until = match until {
            End::Never if whole => End::Open,
            until => until,
        };
        let statement = Statement {
            from,
            until,
            voice: by.voice,
            of: by.of,
            line,
        };
        if statement.has_suffix() {
            // `2.45.1-5.el9` is numbered by a distribution, not by the project.
            return;
        }
        if statement.is_impossible() {
            return self.gap(by, Gap::Impossible);
        }
        if self.statements.len() + self.foreign.len() >= MOST_STATEMENTS {
            self.gaps.insert((by.voice, Gap::TooMany));
            return;
        }
        if by.of == Of::Another {
            self.foreign.insert(statement);
        } else {
            self.statements.insert(statement);
        }
    }

    /// The ranges a list of events draws.
    fn events(&mut self, events: &Events, by: By) {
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
                    self.gap(by, Gap::NotUnderstood);
                    continue;
                };
                match end {
                    None => {
                        if let Some(start) = start.replace(text) {
                            self.since(start, by);
                        }
                    }
                    Some(fixed) => self.pair(start.take(), text, fixed, by),
                }
            }
        }
        if let Some(start) = start {
            self.since(start, by);
        }
    }

    fn read(&self, text: &str) -> Said {
        // `0.50.` is a version of which a part is missing; but a sentence ends so too.
        let is_word = |word: &str| word.len() > 1 && word.bytes().all(|b| b.is_ascii_alphabetic());
        if text.trim_end().ends_with('.') && !text.split(' ').any(is_word) {
            return Said::NotUnderstood;
        }
        bounds::read(text, self.project, &self.names)
    }

    /// Leaves out the ranges that say again, of the tags of its images (`1.19.2-slim`),
    /// what the same source says of the versions: 1.19.2 does not come before them.
    fn drop_variants(&mut self) {
        let is_variant = |bound: Option<&str>| bound.is_some_and(|b| variant(b).is_some());
        let (variants, bare): (Vec<Statement>, Vec<Statement>) =
            std::mem::take(&mut self.statements)
                .into_iter()
                .partition(|s| is_variant(s.until.version()));
        let is_said = |s: &Statement| {
            bare.iter().any(|other| {
                let start = other.start();
                other.voice >= s.voice
                    && other.until.version() == s.until.version().and_then(variant)
                    && (start.is_none() || start == s.start().map(|b| variant(b).unwrap_or(b)))
            })
        };
        let left = variants.into_iter().filter(|s| !is_said(s));
        self.statements = Vec::from_iter(left).into_iter().chain(bare).collect();
    }

    /// A range without an end.
    fn since(&mut self, start: &str, by: By) {
        if bounds::is_of_another(start, self.project) {
            return;
        }
        let until = if by.endless { End::Never } else { End::Open };
        match self.start(start) {
            Ok(from) => self.add(from, until, by),
            Err(gap) => self.gap(by, gap),
        }
    }

    /// The version a range starts with.
    fn start(&self, text: &str) -> Result<Start, Gap> {
        match self.read(text) {
            Said::Commit => Err(Gap::Commit),
            // "8.4.3 and prior": that it is all of them is not said.
            Said::Nothing(Nothing::Any) => Ok(Start::Unsaid),
            Said::Nothing(_) => Ok(Start::Beginning),
            Said::Ranges { ranges, ours: true } => match ranges.as_slice() {
                [Range::Exactly(from) | Range::Since(from) | Range::Branch(from)] => {
                    Ok(Start::At(from.clone()))
                }
                _ => Err(Gap::NotUnderstood),
            },
            Said::Ranges { ours: false, .. } | Said::NotUnderstood => Err(Gap::NotUnderstood),
        }
    }

    fn pair(&mut self, start: Option<&str>, end: &str, fixed: bool, by: By) {
        let other = |text: &str| bounds::is_of_another(text, self.project);
        if other(end) || start.is_some_and(other) {
            return;
        }
        // "1.24.14, <=" is up to that version.
        if let (Some(last), "<=" | "<") = (start, end.trim()) {
            return self.pair(None, last, end.trim() == "<", by);
        }
        // One text given as both ends is a whole sentence: `<= 2.5.3`.
        if start == Some(end) && !fixed {
            return self.sentence(end, by);
        }
        let from = match start.map_or(Ok(Start::Unsaid), |start| self.start(start)) {
            Ok(from) => from,
            Err(gap) => return self.gap(by, gap),
        };
        match self.read(end) {
            Said::Commit => self.gap(by, Gap::Commit),
            Said::Nothing(Nothing::Any) => self.add(from, End::Never, by),
            // "2.1 and later, corrected in 0" has no correction.
            Said::Nothing(Nothing::Zero) if fixed && matches!(from, Start::At(_)) => {
                let known = by.endless || by.voice >= Voice::Advisory;
                self.add(from, if known { End::Never } else { End::Open }, by);
            }
            // "All up to 0" says that no version was given.
            Said::Nothing(_) => {}
            Said::NotUnderstood => self.gap(by, Gap::NotUnderstood),
            Said::Ranges { ranges, ours } => {
                let by = of_ours(by, ours);
                for range in ranges {
                    let until = match range {
                        Range::Exactly(end) | Range::Branch(end) if fixed => End::Fixed(end),
                        Range::Exactly(end) => End::Last(end),
                        Range::Branch(start) => End::Branch(start),
                        Range::Between(None, Stop::Before(end)) => End::Fixed(end),
                        Range::Between(None, Stop::At(end)) => End::Last(end),
                        Range::Between(Some(_), _) | Range::Since(_) => {
                            self.gap(by, Gap::NotUnderstood);
                            continue;
                        }
                    };
                    self.add(from.clone(), until, by);
                }
            }
        }
    }

    fn sentence(&mut self, text: &str, by: By) {
        let (ranges, ours) = match self.read(text) {
            Said::Commit => return self.gap(by, Gap::Commit),
            // Words, and no version: nothing is stated.
            Said::Nothing(_) => return,
            Said::NotUnderstood => return self.gap(by, Gap::NotUnderstood),
            Said::Ranges { ranges, ours } => (ranges, ours),
        };
        let by = of_ours(by, ours);
        if !matches!(ranges.as_slice(), [Range::Exactly(_)]) {
            let words = text.split([' ', ',', ';', '(', ')', '<', '>', '=']);
            let words = words.filter_map(|word| bounds::plain(word, self.project));
            self.misread.extend(words);
        }
        let since = |from: Option<String>| from.map_or(Start::Unsaid, Start::At);
        for range in ranges {
            match range {
                Range::Exactly(version) => {
                    self.add(Start::At(version.clone()), End::Last(version), by);
                }
                Range::Branch(start) => {
                    self.add(Start::At(start.clone()), End::Branch(start), by);
                }
                Range::Between(from, Stop::Before(end)) => {
                    self.add(since(from), End::Fixed(end), by);
                }
                Range::Between(from, Stop::At(end)) => self.add(since(from), End::Last(end), by),
                Range::Since(from) => self.add(Start::At(from), End::Open, by),
            }
        }
    }

    /// What was read in the text of an entry: a list of events, each list with where it
    /// was read, or of an older form, the events themselves. `whose` says of a list who
    /// states it, and of what.
    fn extracted(&mut self, lists: &Value, own: bool, whose: impl Fn(&Value) -> Of) {
        let unknown = By {
            voice: Voice::Nvd,
            of: whose(&Value::Null),
            endless: false,
        };
        let Some(lists) = lists.as_array() else {
            if !lists.is_null() {
                self.gap(unknown, Gap::NotUnderstood);
            }
            return;
        };
        let mut bare = Events::new();
        for list in lists {
            if list.get("range").is_none() {
                match Events::deserialize(&Value::Array(vec![list.clone()])) {
                    Ok(event) => bare.extend(event),
                    Err(_) => self.gap(unknown, Gap::NotUnderstood),
                }
                continue;
            }
            let source = list["source"].as_str().unwrap_or_default();
            let strategy = list["strategy"].as_str().unwrap_or_default();
            // What it links to is not always the correction; and the packages of a
            // distribution have numbers of their own.
            if source.starts_with("REFERENCES_") {
                self.commits = true;
                continue;
            }
            if strategy == "InverseAffectedRanges" {
                continue;
            }
            let voice =
                match source {
                    "DESCRIPTION" => Voice::Text,
                    _ if strategy == "VersionTextExtraction" => Voice::Text,
                    _ if source.starts_with("CPE_FIELD") || source.starts_with("AFFECTED") => {
                        if own { Voice::Project } else { Voice::Advisory }
                    }
                    _ => Voice::Nvd,
                };
            let by = By {
                voice,
                of: whose(list),
                endless: false,
            };
            match Events::deserialize(&list["range"]) {
                // The numbers in a story are of anything: `introduced: 3`, for S3.
                Ok(mut events) if source == "DESCRIPTION" => {
                    let is_version = |event: &BTreeMap<String, Value>| {
                        let mut texts = event.values().filter_map(Value::as_str);
                        texts.any(|text| text.contains('.'))
                    };
                    events.retain(is_version);
                    if events.iter().any(|event| !event.contains_key("introduced")) {
                        self.events(&events, by);
                    }
                }
                Ok(events) => self.events(&events, by),
                Err(_) => self.gap(by, Gap::NotUnderstood),
            }
        }
        self.events(&bare, unknown);
    }
}

/// The version a tag of an image is of: `1.19.2` of `1.19.2-node-alpine`. Not of one that
/// comes before or after that version (`1.19.2-rc1`, `1.1.1-p2`).
fn variant(bound: &str) -> Option<&str> {
    let (version, name) = bound.split_once('-')?;
    let is_name = !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-');
    let first = name.split('-').next().unwrap_or(name);
    let others = [
        "a", "alpha", "b", "beta", "c", "dev", "devel", "m", "next", "nightly", "p", "patch",
        "post", "pre", "preview", "rc", "snapshot",
    ];
    (is_name && !others.contains(&first)).then_some(version)
}

/// Of the project, unless the text names something else (`cranelift-codegen: < 0.93.1`).
fn of_ours(by: By, ours: bool) -> By {
    let of = if ours { by.of } else { by.of.max(Of::Unsure) };
    By { of, ..by }
}

/// What a CPE names (`cpe:2.3:a:openbsd:openssh:9.8:…`): `a` for a program, its vendor
/// and its name.
fn product(cpe: &str) -> Option<(&str, &str)> {
    let mut parts = cpe.strip_prefix("cpe:2.3:")?.split(':');
    let kind = parts.next()?;
    let _vendor = parts.next()?;
    Some((kind, parts.next()?))
}

fn compact(name: &str) -> String {
    let letters = name.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}

/// Whether the names OSV found a range under are the one of the project. The service
/// files under a repository what an entry says of every system it is in.
fn named(cpes: &[&str], names: &[String]) -> Of {
    let is_near = |name: &str| bounds::names(name).iter().any(|word| names.contains(word));
    let mut of = Of::Another;
    for cpe in cpes {
        of = of.min(match product(cpe) {
            Some((_, name)) if names.iter().any(|ours| compact(ours) == compact(name)) => {
                Of::Project
            }
            Some(("a", name)) if is_near(name) => Of::Unsure,
            Some(_) => Of::Another,
            None => Of::Unsure,
        });
    }
    of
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
    #[serde(deserialize_with = "or_default")]
    references: Vec<RawReference>,
    database_specific: Option<Value>,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
struct RawReference {
    #[serde(deserialize_with = "or_default")]
    url: String,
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
            names: bounds::names(project.path()),
            line: project.line(),
            statements: BTreeSet::new(),
            foreign: BTreeSet::new(),
            gaps: BTreeSet::new(),
            commits: false,
            misread: BTreeSet::new(),
        };
        let names = found.names.clone();
        // Whether every repository of the entry is this one.
        let alone = raw
            .affected
            .iter()
            .flat_map(|affected| &affected.ranges)
            .all(|range| range.r#type != "GIT" || is_ours(range));
        let specific = raw.database_specific.as_ref().unwrap_or(&Value::Null);
        let authority = specific["cna_assigner"].as_str();
        let own = authority.is_some_and(|name| is_own(name, raw, project));
        let registered = By {
            voice: voice_of(raw, project),
            of: Of::Project,
            // Those of Bitnami are often those of a correction nobody noted, and so are
            // those a program added to the list of Go.
            endless: project.ecosystem != "Bitnami" && specific["review_status"] != "UNREVIEWED",
        };
        let (mut listed, mut others) = (BTreeSet::new(), BTreeSet::new());
        let mut about = false;
        let mut notice = None;
        let mut ratings = vec![raw.database_specific.as_ref()];
        let mut vectors: Vec<&RawSeverity> = raw.severity.iter().collect();
        for affected in &raw.affected {
            let ours: Vec<&RawRange> = if git {
                affected.ranges.iter().filter(|r| is_ours(r)).collect()
            } else {
                Vec::new()
            };
            let package = affected.package.as_ref();
            let is_named = package
                .is_some_and(|package| !git && project.is(&package.ecosystem, &package.name));
            if ours.is_empty() && !is_named {
                continue;
            }
            about = true;
            ratings.push(affected.ecosystem_specific.as_ref());
            let specific = affected.database_specific.as_ref();
            // RustSec says there of a crate that it is `unmaintained` or `unsound`.
            notice = notice.or(specific.and_then(|s| s["informational"].as_str()));
            ratings.push(specific);
            vectors.extend(&affected.severity);
            // A library for Python made from this repository may have its own numbers.
            let apart = git && package.is_some_and(|p| !names.contains(&p.name.to_lowercase()));
            let registered = of_ours(registered, !apart);
            // "All versions", next to the commit that corrects it: it has an end, which
            // is not said in versions.
            let is_corrected = affected.ranges.iter().any(|range| {
                let mut events = range.events.iter();
                range.r#type == "GIT" && events.any(|event| event.contains_key("fixed"))
            });
            let registered = By {
                endless: registered.endless && !is_corrected,
                ..registered
            };
            // GitHub writes there the end of those that nothing corrects.
            let known = specific.and_then(|s| s["last_known_affected_version_range"].as_str());
            for range in &affected.ranges {
                if range.r#type == "GIT" {
                    found.commits = true;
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
                found.events(&events, registered);
            }
            // For a repository, what OSV read in the text of the entry.
            for range in ours {
                let more = range.database_specific.as_ref().unwrap_or(&Value::Null);
                let tied = if project.is_line_of(&place(&range.repo)) {
                    Of::Project
                } else {
                    Of::Untied
                };
                found.extracted(&more["extracted_events"], own, |list| {
                    let cpe = list.get("cpe").or(more.get("cpe"));
                    match cpe.and_then(Value::as_str) {
                        Some(cpe) => tied.max(named(&[cpe], &names)),
                        None => tied,
                    }
                });
                // Older entries do not say where they read these: of other products too.
                if let Ok(events) = Events::deserialize(&more["versions"]) {
                    let by = By {
                        voice: Voice::Nvd,
                        of: tied.max(if affected.versions.is_empty() {
                            Of::Project
                        } else {
                            Of::Unsure
                        }),
                        endless: false,
                    };
                    found.events(&events, by);
                }
            }
            if let Some(left) = specific.and_then(|s| s["unresolved_ranges"].as_array()) {
                for left in left {
                    // Of this entry, or of a system it is in: it is not said.
                    if let Ok(events) = Events::deserialize(&left["events"]) {
                        let by = By {
                            voice: Voice::Nvd,
                            of: Of::Unsure,
                            endless: false,
                        };
                        found.events(&events, by);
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
                if (mixed || apart) && !named {
                    if let Some(version) = bounds::plain(text, short) {
                        others.insert(version);
                    }
                    continue;
                }
                // A sentence, which was read above.
                if text.contains([' ', '<', '>', '=']) {
                    continue;
                }
                match bounds::of_tag(text, short, &names) {
                    Some(Ok(version)) if version != "0" => drop(listed.insert(version)),
                    Some(Err(version)) => drop(others.insert(version)),
                    _ => {}
                }
            }
        }
        if !about {
            return Reading::Elsewhere;
        }
        // What OSV read and could not tie to a tag: releases just out, among others.
        // Unless it is written by the maker of another program: a tool for Kubernetes is
        // filed under Kubernetes.
        let is_maker = own || OWN.iter().any(|(name, _)| Some(*name) == authority);
        let alone =
            alone && !(is_maker && found.statements.is_empty() && !found.foreign.is_empty());
        let empty = Vec::new();
        let left = specific["unresolved_ranges"].as_array().unwrap_or(&empty);
        let is_sentence = |list: &Value| list["source"] == "DESCRIPTION";
        let lists = left.iter().map(|left| left["extracted_events"].as_array());
        let only_sentences = found.statements.is_empty()
            && found.foreign.is_empty()
            && lists.flatten().flatten().all(is_sentence);
        for left in left.iter().filter(|_| git) {
            let cpes = left["cpes"].as_array().unwrap_or(&empty);
            let cpes: Vec<&str> = cpes.iter().filter_map(Value::as_str).collect();
            found.extracted(&left["extracted_events"], own, |list| {
                // Next to anything else, a sentence may be of that: it is believed when
                // it is all there is.
                if !only_sentences && is_sentence(list) {
                    return Of::Unsure;
                }
                let own = list["cpe"].as_str().map(|cpe| vec![cpe]);
                let cpes = own.as_ref().unwrap_or(&cpes);
                match cpes.is_empty() {
                    // The entry is about one repository, or it cannot be told which one
                    // this is of.
                    true if alone => Of::Untied,
                    true => Of::Unsure,
                    false => named(cpes, &names).max(Of::Untied),
                }
            });
        }
        // The ranges say whether they are concerned.
        listed.retain(|version| !found.misread.contains(version));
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
        let aliases = raw.aliases.iter().filter_map(|a| identifier(a));
        let mut vectors: Vec<String> = vectors
            .into_iter()
            .take(100)
            .map(|v| printable(&v.score, 200))
            .collect();
        vectors.sort();
        vectors.dedup();
        vectors.truncate(8);
        let lines = |versions: BTreeSet<String>| Vec::from_iter(versions).join("\n");
        found.drop_variants();
        let text = [raw.summary.as_str(), raw.details.as_str()].join(". ");
        let named = versions_named(&text);
        Reading::Entry(Box::new(Entry {
            named: lines(named),
            vague: is_vague(&text),
            notice: notice.map(|kind| printable(kind, 40)),
            id,
            aliases: aliases.take(MOST_NAMES).collect(),
            summary: printable(summary, 300),
            severity,
            vectors,
            statements: found.statements.into_iter().collect(),
            gaps: found.gaps.into_iter().collect(),
            foreign: found.foreign.into_iter().collect(),
            commits: found.commits,
            versions: lines(listed),
            others: lines(others),
        }))
    }

    /// Whether it is a report of OSS-Fuzz, made by a robot.
    pub fn by_robot(&self) -> bool {
        self.id.starts_with("OSV-")
    }

    /// Whether it gives no version at all: commits only.
    pub fn is_silent(&self) -> bool {
        self.statements.is_empty() && self.versions.is_empty()
    }

    /// About how much memory it takes: what is written in it, and what holds it.
    pub fn weight(&self) -> usize {
        let texts = self.aliases.iter().chain(&self.vectors);
        let texts: usize = texts.map(|text| 32 + text.len()).sum();
        500 + texts
            + self.summary.len()
            + self.versions.len()
            + self.others.len()
            + self.named.len()
            + 150 * (self.statements.len() + self.foreign.len())
            + 2 * self.gaps.len()
    }
}
