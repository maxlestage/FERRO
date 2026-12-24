//! Whether a version has a vulnerability. Only this file decides it.
//!
//! What the entries state was read before (`entry.rs`): each [`Statement`] is one range
//! of versions and who gives it; each [`Gap`] is something that is there and could not be
//! read. A version starts **unknown**, and leaves that state by a proof only, which the
//! [`Judgement`] names:
//!
//! - **Affected**: an entry lists that very version, or a statement holds it. When
//!   another source ends its range on the branch of the version, they disagree, and it
//!   stays unknown: `--json` has what each says ([`Sides`]). Against the project, only the
//!   project does that.
//! - **Clear**, when all of this holds:
//!   1. the project itself, or the advisory it published, gives a correction on the
//!      branch of the version ([`Branches`]), and the version is that one or a later one
//!      of the same branch; or it says that the vulnerability came with a later version
//!      of that branch, which is not the first one of a branch;
//!   2. no source, whatever its rank, has the version in a list or in a range, nor the
//!      correction that is the proof;
//!   3. all the entries about the vulnerability were understood.
//!
//! The NIST, Bitnami, the other advisories and the robots may accuse. They never clear: at
//! most, what they say makes the wider range of another one doubtful. "Up to 1.2" does not
//! say that 1.3 corrects it. That a version is in no list says nothing: no entry says that
//! its list is whole.

use std::cmp::Ordering;

use ferro_brew::version;
use serde::{Deserialize, Serialize};

use super::entry::Entry;

/// Who says it, from the one that is trusted the least.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Voice {
    /// A program that looked for numbers in a sentence.
    Text,
    /// The database of the NIST, which describes the entries of others.
    Nvd,
    /// An advisory of somebody else than the project.
    Advisory,
    /// The project itself.
    Project,
}

/// Where a range of versions starts.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Start {
    /// With the first version there was.
    Beginning,
    At(String),
    /// It is not said.
    Unsaid,
}

/// Where a range of versions stops.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    /// The first version without the vulnerability.
    Fixed(String),
    /// The last version known to have it.
    Last(String),
    /// The last branch with it, by its start: `6` for 6.0, 6.0.1 and 6.1.
    Branch(String),
    /// Nothing corrects it.
    Never,
    /// It is not said whether it ends.
    Open,
}

/// A range of versions with the vulnerability, as somebody states it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct Statement {
    pub from: Start,
    pub until: End,
    pub voice: Voice,
    pub of: Of,
    /// The first number of the versions it is about, when it is about no other: those of
    /// `/v3` of a module of Go say nothing of 2.11. `1` is for 0 and 1.
    pub line: Option<String>,
}

/// What a range is about.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Of {
    /// The project: the service related it to its versions.
    Project,
    /// The project, but the service did not relate it to its versions: they are just
    /// out, or it is a mistake.
    Untied,
    /// The project or something near it, with other numbers.
    Unsure,
    /// Another product, or a system it is in.
    Another,
}

/// Something about the project that was not read.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gap {
    /// A bound is a commit.
    Commit,
    /// A bound is not a version, nor a sentence that is understood.
    NotUnderstood,
    /// A range that starts after its end.
    Impossible,
    /// More ranges than any entry has.
    TooMany,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    Affected,
    /// Only a test robot says so, with a list of versions nobody has looked at.
    Doubtful,
    Unknown,
    Clear,
}

/// Why a version is judged as it is.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Because {
    /// The entry lists that very version.
    Listed,
    /// It is in a range.
    Within(Statement),
    /// It comes at or after this correction, on its branch.
    CorrectedIn(String),
    /// It comes before the first version with it, by the word of the project.
    BeforeStart(String),
    /// Nothing proves anything.
    Not(Unknown),
}

/// Why nothing can be said of a version.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unknown {
    /// No version of the project is given.
    NothingStated,
    /// It lists versions, and does not say that these are all.
    ListOnly,
    /// Its corrections are commits: which versions have them is not said.
    CommitsOnly,
    /// A part of it could not be read, or a source says both.
    NotRead,
    /// It gives the last version known to have it, not the one that corrects it.
    NoCorrection,
    /// It gives the corrections of other branches, not of this one.
    OtherBranches,
    /// Others than the project say that it is corrected, or since when it is there.
    NotConfirmed,
    /// Only somebody else than the project says that it started later.
    StartNotConfirmed,
    /// Only robots (OSS-Fuzz) report it, with the versions they tried.
    Robots,
    /// The numbers may be those of something else.
    OtherNumbers,
    /// A source accuses it, another one does not ([`Sides`]).
    Disagreement,
}

impl Unknown {
    pub fn as_str(self) -> &'static str {
        match self {
            Unknown::NothingStated => "no version of the project is given",
            Unknown::ListOnly => "the versions they list may not be all",
            Unknown::CommitsOnly => "only the commits that correct them are given",
            Unknown::NotRead => "a part of them could not be read",
            Unknown::NoCorrection => "the version that corrects them is not given",
            Unknown::OtherBranches => "they are corrected in other branches",
            Unknown::NotConfirmed => "the project does not confirm that they are corrected",
            Unknown::StartNotConfirmed => "the project does not confirm since when",
            Unknown::Robots => "robots report them, for the versions they tried",
            Unknown::OtherNumbers => "they may be of another product",
            Unknown::Disagreement => "their sources disagree",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Judgement {
    pub verdict: Verdict,
    pub because: Because,
}

/// What the sources that disagree say.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Sides {
    /// The version they disagree on: the one installed, or the correction that would have
    /// been the proof that it does not have the vulnerability.
    pub about: String,
    pub affected: Vec<Word>,
    pub not_affected: Vec<Word>,
}

/// What a source says of a version.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Word {
    pub entry: String,
    pub by: WhoSays,
    /// The range it gives. None when its list has that very version.
    pub range: Option<Range>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Range {
    pub from: Start,
    pub until: End,
}

/// Who says it, by the name a person knows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WhoSays {
    Project,
    Advisory,
    Nist,
    Bitnami,
    /// The text of the entry, as the service read it.
    Text,
    /// The list of versions of the entry, made by the service or by who wrote it.
    List,
}

impl Sides {
    fn is_of_one_source(&self) -> bool {
        let mut words = self.affected.iter().chain(&self.not_affected);
        let source = |word: &Word| (word.entry.clone(), word.by);
        let first = words.next().map(source);
        words.all(|word| Some(source(word)) == first)
    }
}

impl Word {
    fn listed(entry: &Entry) -> Word {
        Word {
            entry: entry.id.clone(),
            by: WhoSays::List,
            range: None,
        }
    }

    fn of(entry: &Entry, statement: &Statement) -> Word {
        Word {
            entry: entry.id.clone(),
            by: match statement.voice {
                Voice::Project => WhoSays::Project,
                Voice::Advisory => WhoSays::Advisory,
                Voice::Nvd if entry.id.starts_with("BIT-") => WhoSays::Bitnami,
                Voice::Nvd => WhoSays::Nist,
                Voice::Text => WhoSays::Text,
            },
            range: Some(Range {
                from: statement.from.clone(),
                until: statement.until.clone(),
            }),
        }
    }
}

fn unknown(why: Unknown) -> Judgement {
    Judgement {
        verdict: Verdict::Unknown,
        because: Because::Not(why),
    }
}

/// Where a version is, for one statement.
enum Place {
    Inside,
    Before,
    /// At or after the correction it gives.
    Corrected,
    /// After the last version known to have it.
    AfterLast,
    Unsure(Unknown),
}

/// The number a version starts with.
fn first(version: &str) -> &str {
    let end = version.find(|c: char| !c.is_ascii_digit());
    &version[..end.unwrap_or(version.len())]
}

/// Whether a version is one number that counts builds or days (`8492`, `20160923`).
fn is_counted(version: &str) -> bool {
    version.len() > 3 && version.bytes().all(|b| b.is_ascii_digit())
}

/// Whether a version starts with a year (`2026.4.30`).
fn is_dated(version: &str) -> bool {
    matches!(first(version).parse(), Ok(1990..=2100)) && version.contains(['.', '-'])
}

/// Whether two versions written apart are the same: `1.0` and `1.0.0`.
fn same(a: &str, b: &str) -> bool {
    // Comparing is long, and some lists are of a thousand.
    a == b
        || (a.as_bytes().first() == b.as_bytes().first()
            && version::compare(a, b) == Ordering::Equal)
}

fn is_before(a: &str, b: &str) -> bool {
    version::compare(a, b) == Ordering::Less
}

/// Whether `version` is of the branch that starts with `start`.
fn is_of(version: &str, start: &str) -> bool {
    let rest = version.strip_prefix(start);
    rest.is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_digit()))
}

impl End {
    pub fn version(&self) -> Option<&str> {
        match self {
            End::Fixed(end) | End::Last(end) | End::Branch(end) => Some(end),
            End::Never | End::Open => None,
        }
    }
}

impl Statement {
    pub fn start(&self) -> Option<&str> {
        match &self.from {
            Start::Beginning | Start::Unsaid => None,
            Start::At(start) => Some(start),
        }
    }

    /// Whether it says something of `version`, whatever that is.
    fn is_about(&self, version: &str) -> bool {
        let line = first(version);
        let line = if line == "0" { "1" } else { line };
        self.of <= Of::Untied && self.line.as_ref().is_none_or(|only| only == line)
    }

    /// Whether the project itself says that it did not exist before its start. One
    /// version alone is an example, not a start.
    fn is_start_known(&self) -> bool {
        self.voice == Voice::Project && self.start().is_some() && !self.is_one()
    }

    /// Whether it ends before it starts.
    pub fn is_impossible(&self) -> bool {
        let Some(start) = self.start() else {
            return false;
        };
        match &self.until {
            End::Fixed(end) => !is_before(start, end),
            End::Last(end) => is_before(end, start),
            End::Branch(end) => is_before(end, start) && !is_of(start, end),
            End::Never | End::Open => false,
        }
    }

    /// Whether one of its versions has the mark of a distribution, which has numbers of
    /// its own: `2.45.1-5.el9`, `4.18.1+dfsg-2`, `1:9.8p1`.
    pub fn has_suffix(&self) -> bool {
        let mut bounds = self.start().into_iter().chain(self.until.version());
        bounds.any(|bound| {
            let epoch = bound.split_once(':').is_some_and(|(e, _)| first(e) == e);
            let marks = [".el", ".fc", ".hum", ".amzn", ".oe", ".mga"];
            let mut marks = marks.iter().filter_map(|mark| bound.split_once(mark));
            epoch
                || marks.any(|(_, rest)| rest.starts_with(|c: char| c.is_ascii_digit()))
                || ["dfsg", "ubuntu", "+deb", "+really", "bpo"]
                    .iter()
                    .any(|mark| bound.contains(mark))
        })
    }

    /// Whether it is one version alone: that another one is not named says nothing of it.
    fn is_one(&self) -> bool {
        matches!((&self.from, &self.until), (Start::At(from), End::Last(last)) if from == last)
    }

    /// Whether `version` is between its bounds, whatever they are the versions of.
    fn holds(&self, version: &str) -> bool {
        if self.start().is_some_and(|start| is_before(version, start)) {
            return false;
        }
        match &self.until {
            End::Fixed(fixed) => is_before(version, fixed),
            End::Last(last) => !is_before(last, version),
            End::Branch(start) => !is_before(start, version) || is_of(version, start),
            End::Never | End::Open => true,
        }
    }

    fn place(&self, version: &str) -> Place {
        let end = self.until.version();
        // A project that counted its builds or its days, then gave versions: `1.2.0` is
        // not before `8492`, nor `0.22.4` before `2026.4.30`.
        let apart = |bound: &str| {
            is_counted(bound) != is_counted(version) || is_dated(bound) != is_dated(version)
        };
        if self.start().into_iter().chain(end).any(apart) {
            return Place::Unsure(Unknown::OtherNumbers);
        }
        if self.start().is_some_and(|start| is_before(version, start)) {
            return Place::Before;
        }
        match &self.until {
            End::Fixed(fixed) if !is_before(version, fixed) => return Place::Corrected,
            End::Open => return Place::Unsure(Unknown::NoCorrection),
            _ if !self.holds(version) => return Place::AfterLast,
            _ => {}
        }
        match self.of {
            // "Before 22.4.0", for 3.33: of the project, if it is; but of what is it?
            Of::Untied
                if self.start().is_none() && end.is_some_and(|e| first(e) != first(version)) =>
            {
                Place::Unsure(Unknown::OtherNumbers)
            }
            Of::Project | Of::Untied => Place::Inside,
            Of::Unsure | Of::Another => Place::Unsure(Unknown::OtherNumbers),
        }
    }
}

/// The numbers of the branch a version is of, all it has: 9 and 0 for `9.0.125`, whose
/// last number is the one of the correction; 1, 1 and 1 for `1.1.1k`, where it is the
/// letter.
fn branch_of(version: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = version.split(['.', '-']).collect();
    let last = parts.pop().unwrap_or_default();
    let (digits, letters) = last.split_at(first(last).len());
    let is_letter = !digits.is_empty()
        && matches!(letters.len(), 1 | 2)
        && letters.bytes().all(|b| b.is_ascii_lowercase());
    if is_letter {
        parts.push(digits);
    }
    parts
}

/// How many numbers a version has before anything else.
fn numbers_of(version: &str) -> usize {
    let end = version.find(|c: char| !(c.is_ascii_digit() || c == '.'));
    version[..end.unwrap_or(version.len())].split('.').count()
}

/// How many numbers the branch of a correction has. Not counting zeros at its end:
/// Bitnami writes 16.5.0 for PostgreSQL 16.5; nor what says that it comes before the
/// release (`11.0.0-beta20`).
fn depth_of(version: &str) -> usize {
    let mut parts = version.match_indices(['.', '-']);
    let word = parts.find(|(at, _)| !version[at + 1..].starts_with(|c: char| c.is_ascii_digit()));
    let mut short = word.map_or(version, |(at, _)| &version[..at]);
    while let Some(start) = short.strip_suffix(".0") {
        short = start;
    }
    branch_of(short).len()
}

/// All the numbers of a version, then zeros: 6.1 is 6.1.0.
fn numbers(version: &str) -> impl Iterator<Item = &str> {
    let numbers = version.split(['.', '-']).map(first);
    numbers.chain(std::iter::repeat("0"))
}

/// How a project numbers the branches it corrects apart. A project that corrects 3.0.24
/// and 3.5.10 of the same vulnerability has branches of two numbers: that 3.0.24 is
/// corrected says nothing of 3.5.9. One that never does it has a single line, where each
/// version has what the ones before it have.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Branches {
    /// How many numbers tell them apart; 0: there is a single line.
    numbers: usize,
    /// How many the branch of its latest correction has: 2 for 6.0.9, where 6.1 is the
    /// first version of a branch, and 1 for 16.2, where 16.1 is a correction.
    depth: usize,
    /// The most a branch of its corrections has, but for a few: the entries of Apache also
    /// have versions of an Oracle server, 12.2.1.4.0.
    deepest: usize,
}

impl Branches {
    /// As the entries about the project, all of them, tell.
    pub fn of(entries: &[&Entry]) -> Branches {
        let numbers = entries.iter().flat_map(|entry| {
            // Of one source at a time: two that disagree do not make two branches.
            let voices = [Voice::Nvd, Voice::Advisory, Voice::Project];
            voices.map(|voice| {
                let ends = entry.statements.iter();
                let ends = ends.filter(|s| {
                    s.voice == voice && s.of <= Of::Untied && s.line.is_none() && !s.is_one()
                });
                let mut ends: Vec<Vec<&str>> = ends
                    .filter_map(|s| s.until.version())
                    .map(branch_of)
                    .collect();
                ends.sort_unstable();
                ends.dedup();
                let apart = |two: &[Vec<&str>]| {
                    let pairs = two[0].iter().zip(&two[1]);
                    let shared = pairs.take_while(|(a, b)| a == b).count();
                    // `9` and `9.0` may be the same.
                    if shared == two[0].len() {
                        0
                    } else {
                        shared + 1
                    }
                };
                ends.windows(2).map(apart).max().unwrap_or(0)
            })
        });
        let ends = entries.iter().flat_map(|entry| &entry.statements);
        let ends = ends.filter(|s| s.voice >= Voice::Nvd && s.of <= Of::Untied);
        let ends = ends.filter_map(|s| s.until.version());
        let latest = ends.clone().max_by(|a, b| version::compare(a, b));
        let mut depths: Vec<usize> = ends.map(depth_of).collect();
        depths.sort_unstable();
        let most = depths.len() - depths.len() / 10;
        Branches {
            numbers: numbers.max().unwrap_or(0),
            depth: latest.map_or(0, depth_of),
            deepest: depths[..most].last().copied().unwrap_or(0),
        }
    }

    /// Whether a version may be the first one of a branch (`8.1`, `1.2.0`, `6.0.1-rc1` of
    /// 6.0.1): the start a project gives is then often the one of the oldest branch it
    /// looked at. It may be when nothing tells how the project numbers its branches.
    fn is_first(self, version: &str) -> bool {
        if self.deepest == 0 {
            return true;
        }
        let numbers = version.find(|c: char| !(c.is_ascii_digit() || c == '.'));
        let (base, rest) = version.split_at(numbers.unwrap_or(version.len()));
        let is_letter = matches!(rest.as_bytes(), [b'a'..=b'z']);
        !is_counted(version)
            && !is_letter
            && (base.ends_with(".0") || base.split('.').count() <= self.deepest)
    }

    /// Whether `other` is of the branch of `version`.
    fn same(self, version: &str, other: &str) -> bool {
        let (own, theirs) = (branch_of(version), branch_of(other));
        let count = self.numbers.min(own.len());
        if theirs.len() < count || own[..count] != theirs[..count] {
            return false;
        }
        // 6.1 has fewer numbers than 6.0.9: its last one is of a branch all the same.
        let count = self.numbers.min(self.depth.max(depth_of(other)));
        own.len() >= count || numbers(version).take(count).eq(numbers(other).take(count))
    }
}

/// What the entries about one vulnerability say, together.
#[derive(Default, Debug)]
pub struct Case<'a> {
    entries: Vec<&'a Entry>,
    branches: Branches,
}

/// How many corrections are tried to find the first good one.
const MOST_TRIED: usize = 16;

impl<'a> Case<'a> {
    /// `branches` are those of the project, as all the entries about it tell.
    pub fn new(entries: Vec<&'a Entry>, branches: Branches) -> Case<'a> {
        Case { entries, branches }
    }

    pub fn judge(&self, version: &str) -> Judgement {
        let judged = self.weigh(version);
        // One alone does not disagree: it says something that is not understood.
        let is_disagreement = judged.because == Because::Not(Unknown::Disagreement);
        if is_disagreement && self.sides(version).is_of_one_source() {
            return unknown(Unknown::NotRead);
        }
        judged
    }

    fn weigh(&self, version: &str) -> Judgement {
        let mut robot = false;
        for entry in &self.entries {
            if entry.lists(version) {
                if !entry.by_robot() {
                    return Judgement {
                        verdict: Verdict::Affected,
                        because: Because::Listed,
                    };
                }
                robot = true;
            }
        }
        if let Some(accuser) = self.accuser(version) {
            if self.is_doubted(accuser, version) {
                let why = self.against(version, Voice::Text);
                return unknown(why.unwrap_or(Unknown::Disagreement));
            }
            return Judgement {
                verdict: Verdict::Affected,
                because: Because::Within(accuser.clone()),
            };
        }
        if robot {
            return Judgement {
                verdict: Verdict::Doubtful,
                because: Because::Listed,
            };
        }
        // Held by a range that `accuser` does not believe.
        if self.against(version, Voice::Text) == Some(Unknown::Disagreement) {
            return unknown(Unknown::Disagreement);
        }
        match self.clears(version) {
            Ok(because) => Judgement {
                verdict: Verdict::Clear,
                because,
            },
            Err(_) if self.entries.iter().all(|entry| entry.by_robot()) => unknown(Unknown::Robots),
            Err(why) => unknown(why),
        }
    }

    /// Whether a range that holds `version` is not to be believed.
    fn is_doubted(&self, accuser: &Statement, version: &str) -> bool {
        // "Before 3.43.2" does not say since when, and "all, no correction is known" was
        // written on a day: one that does say it, and leaves `version` out, knows better.
        // Against the project, only the project does.
        let is_own = accuser.voice == Voice::Project;
        let least = if is_own { Voice::Project } else { Voice::Nvd };
        // Of the same range: one that starts after it is of another branch.
        let is_in_it = |start: &str| {
            let end = accuser.until.version();
            end.is_none_or(|end| !is_before(end, start) && !same(end, start))
        };
        // "All": no bound at all, against the start the project gives.
        let is_all = accuser.start().is_none() && accuser.until == End::Never;
        let knows_better = |s: &Statement| match s.place(version) {
            Place::Before => {
                let is_said = accuser.from != Start::Unsaid;
                // "From 17.0.6 on, and from 29.0.6 on": the first has other numbers.
                let are_endless = s.until == End::Never && accuser.until == End::Never;
                (are_endless && s.voice >= accuser.voice)
                    || !is_own
                        && (!is_said || (is_all && s.voice == Voice::Project))
                        && s.start().is_some_and(is_in_it)
            }
            // One that ends before it starts is another range: "before 29.0, and from
            // 29.0.6 on".
            Place::Corrected | Place::AfterLast => {
                let starts_before = |end| accuser.start().is_none_or(|start| is_before(start, end));
                accuser.until == End::Never && s.until.version().is_some_and(starts_before)
            }
            _ => false,
        };
        let mut others = self.about(version, least).filter(|s| !s.is_one());
        // The word of the project, or of an advisory, is enough. Another one is not,
        // against a proof that does not come from it.
        others.any(knows_better)
            || accuser.voice < Voice::Advisory
                && [Voice::Nvd, Voice::Advisory, Voice::Project]
                    .into_iter()
                    .any(|voice| {
                        voice > accuser.voice
                            && self.against(version, voice).is_none()
                            && self.proof(version, voice, voice).is_ok()
                    })
    }

    fn statements(&self, least: Voice) -> impl Iterator<Item = &'a Statement> + Clone {
        let all = self.entries.iter().flat_map(|entry| &entry.statements);
        all.filter(move |statement| statement.voice >= least)
    }

    /// Those that say something of `version`, or of the versions around it.
    fn about(&self, version: &str, least: Voice) -> impl Iterator<Item = &'a Statement> + Clone {
        self.statements(least).filter(move |s| s.is_about(version))
    }

    /// The corrections they give, with who gives them.
    fn corrections(
        &self,
        version: &str,
        least: Voice,
    ) -> impl Iterator<Item = (&'a str, Voice)> + Clone {
        self.about(version, least).filter_map(|s| match &s.until {
            End::Fixed(fixed) => Some((fixed.as_str(), s.voice)),
            _ => None,
        })
    }

    /// Whether a range has its end on the branch of `version`, and `version` is past it.
    fn has_ended(&self, statement: &Statement, version: &str) -> bool {
        let place = statement.place(version);
        let end = statement.until.version();
        matches!(place, Place::Corrected | Place::AfterLast)
            && !statement.is_one()
            && end.is_some_and(|end| self.branches.same(version, end))
    }

    /// Whether a range that holds `version` comes from before its branch, and goes on after
    /// it: "all before 10.1.6", for 9.0.125.
    fn is_wide(&self, statement: &Statement, version: &str) -> bool {
        let is_apart = |bound: &str| !self.branches.same(version, bound);
        statement.start().is_none_or(is_apart) && statement.until.version().is_some_and(is_apart)
    }

    /// Whether a range is all that comes before the one of the project: "before 11.6.0",
    /// where the project says "from 11.6.0 to 11.6.14". The NIST has entries with the
    /// versions that do not have it in place of those that do.
    fn is_inverted(&self, statement: &Statement) -> bool {
        let End::Fixed(fixed) = &statement.until else {
            return false;
        };
        let mut own = self.about(fixed, Voice::Project);
        statement.voice < Voice::Project
            && statement.start().is_none()
            && own.any(|s| s.start().is_some_and(|start| same(start, fixed)) && !s.is_one())
    }

    /// The statement that accuses `version`, of the strongest voice.
    fn accuser(&self, version: &str) -> Option<&'a Statement> {
        let is_ended = |least| {
            let mut about = self.about(version, least);
            about.any(|s| self.has_ended(s, version))
        };
        let (by_project, by_any) = (is_ended(Voice::Project), is_ended(Voice::Text));
        // "All before 10.1.6", next to "all before 9.0.72": the first may not be said of
        // 9.0.125, whose branch has an end of its own. What the project says, only the
        // project corrects so. And the range must end in another branch: of two ends of
        // the same, the last one counts. It does not accuse then, and is not forgotten:
        // see `against`.
        let accusers = self.about(version, Voice::Text).filter(|s| {
            let is_ended = by_project || (by_any && s.voice < Voice::Project);
            matches!(s.place(version), Place::Inside)
                && !(is_ended && self.is_wide(s, version))
                && !self.is_inverted(s)
        });
        let key = |s: &Statement| (s.from != Start::Unsaid && s.until != End::Never, s.voice);
        let start = |s: &'a Statement| s.start().unwrap_or_default();
        // Then the nearest start.
        accusers.max_by(|a, b| {
            let nearest = || version::compare(start(a), start(b));
            key(a).cmp(&key(b)).then_with(nearest)
        })
    }

    /// The ranges of an entry that hold `version`, of those at least as strong as `least`,
    /// with whether the same source also ends one on the branch of `version`: "8.0.35 and
    /// prior, and 8.2.0 and prior" does not say that 8.0.46 has it, nor disagrees with
    /// itself; nor does "corrected in 28.5, and never from 17.0 on".
    fn holding<'e>(
        &'e self,
        entry: &'e Entry,
        version: &'e str,
        least: Voice,
    ) -> impl Iterator<Item = (&'e Statement, bool)> {
        let about = entry.statements.iter();
        let about = about.filter(move |s| s.voice >= least && s.is_about(version));
        let ends = about.clone().filter(|s| self.has_ended(s, version));
        let ended: Vec<Voice> = ends.map(|s| s.voice).collect();
        about
            .filter(|s| matches!(s.place(version), Place::Inside))
            .map(move |s| {
                let goes_on = s.until == End::Never || self.is_wide(s, version);
                (s, goes_on && ended.contains(&s.voice))
            })
    }

    /// What the ranges that hold `version` are against its being clear: another source
    /// says it, or the same one says both.
    fn against(&self, version: &str, least: Voice) -> Option<Unknown> {
        let entries = self.entries.iter();
        let mut holding = entries.flat_map(|entry| self.holding(entry, version, least));
        let (_, is_of_both) = holding.next()?;
        Some(if is_of_both && holding.all(|(_, both)| both) {
            Unknown::NotRead
        } else {
            Unknown::Disagreement
        })
    }

    /// What each source says, when they disagree about `version`.
    pub fn sides(&self, version: &str) -> Sides {
        let is_accused = self.against(version, Voice::Text) == Some(Unknown::Disagreement);
        let about = match self.proof(version, Voice::Project, Voice::Text) {
            // Nobody accuses the version: it is its correction.
            Ok(Because::CorrectedIn(fixed)) if !is_accused => fixed,
            _ => version.to_owned(),
        };
        let is_of = |bound: Option<&str>| bound.is_some_and(|b| self.branches.same(&about, b));
        let mut affected = Vec::new();
        // With whether it is said of the branch of the version.
        let mut others: Vec<(bool, Word)> = Vec::new();
        for entry in &self.entries {
            if entry.lists(&about) || entry.may_list(&about) {
                affected.push(Word::listed(entry));
            }
            let holding = self.holding(entry, &about, Voice::Text);
            let holding = holding.filter(|(_, is_of_both)| !is_of_both);
            affected.extend(holding.map(|(statement, _)| Word::of(entry, statement)));
            for statement in entry.statements.iter().filter(|s| s.is_about(&about)) {
                let word = || Word::of(entry, statement);
                match statement.place(&about) {
                    Place::Inside | Place::Unsure(_) => {}
                    _ if statement.is_one() => {}
                    Place::Before => others.push((is_of(statement.start()), word())),
                    Place::Corrected | Place::AfterLast => {
                        others.push((is_of(statement.until.version()), word()));
                    }
                }
            }
        }
        // What is said of other branches matters only when nothing is said of this one.
        if others.iter().any(|(is_own, _)| *is_own) {
            others.retain(|(is_own, _)| *is_own);
        }
        let mut not_affected: Vec<Word> = others.into_iter().map(|(_, word)| word).collect();
        for words in [&mut affected, &mut not_affected] {
            let mut seen: Vec<Word> = Vec::new();
            words.retain(|word| {
                let is_new = !seen.contains(word);
                seen.extend(is_new.then(|| word.clone()));
                is_new
            });
        }
        Sides {
            about,
            affected,
            not_affected,
        }
    }

    /// What is against `version`, a correction: a list, whatever it is of, or a range,
    /// whoever gives it.
    fn is_accused(&self, version: &str) -> Option<Unknown> {
        let mut lists = self.entries.iter();
        if lists.any(|entry| entry.lists(version) || entry.may_list(version)) {
            return Some(Unknown::Disagreement);
        }
        self.against(version, Voice::Text)
    }

    /// The proof that `version` does not have it; or why there is none.
    fn clears(&self, version: &str) -> Result<Because, Unknown> {
        // The word of the project, against which nobody says anything.
        let Ok(because) = self.proof(version, Voice::Project, Voice::Text) else {
            // What others prove is told: it is the most there is.
            let others = self.proof(version, Voice::Text, Voice::Text);
            return Err(others.err().unwrap_or(Unknown::NotConfirmed));
        };
        let mut gaps = self.entries.iter().flat_map(|entry| &entry.gaps);
        if gaps.any(|(_, gap)| *gap != Gap::Commit) {
            return Err(Unknown::NotRead);
        }
        // What holds the version holds its correction too, and is seen below; but no rule is
        // worth more than this one: nothing is clear that a source accuses.
        if let Some(why) = self.against(version, Voice::Text) {
            return Err(why);
        }
        match &because {
            Because::CorrectedIn(fixed) if let Some(why) = self.is_accused(fixed) => {
                return Err(why);
            }
            Because::BeforeStart(_) if self.entries.iter().any(|entry| entry.vague) => {
                return Err(Unknown::StartNotConfirmed);
            }
            _ => {}
        }
        // A sentence that names a later version of the same branch may say that this one
        // has it: "before 27.3.4.15", where the ranges say 27.3.4.
        let own = numbers_of(version);
        let is_later = |named: &str| {
            numbers_of(named) >= own.max(2)
                && first(named) == first(version)
                && is_before(version, named)
                && self.branches.same(version, named)
        };
        if self.entries.iter().any(|e| e.named.lines().any(is_later)) {
            return Err(Unknown::NotRead);
        }
        Ok(because)
    }

    /// The proof that `version` does not have it that those at least as strong as `by`
    /// give, when nothing said by those at least as strong as `least` is against it, but
    /// for the ranges that hold it (`against`); or why there is none.
    fn proof(&self, version: &str, by: Voice, least: Voice) -> Result<Because, Unknown> {
        let Some(strongest) = self.about(version, least).map(|s| s.voice).max() else {
            if self.statements(least).any(|s| s.of <= Of::Untied) {
                return Err(Unknown::OtherBranches);
            }
            let all = &self.entries;
            let mut gaps = all.iter().flat_map(|entry| &entry.gaps);
            return Err(if gaps.any(|(_, gap)| *gap != Gap::Commit) {
                Unknown::NotRead
            } else if all
                .iter()
                .any(|entry| entry.commits || !entry.gaps.is_empty())
            {
                Unknown::CommitsOnly
            } else if all.iter().any(|entry| !entry.versions.is_empty()) {
                Unknown::ListOnly
            } else {
                Unknown::NothingStated
            });
        };
        let same_branch = |other: &str| self.branches.same(version, other);
        let gaps = self.entries.iter().flat_map(|entry| &entry.gaps);
        for (voice, gap) in gaps.filter(|(voice, _)| *voice >= least) {
            let excused = match gap {
                // The same correction, by its other name.
                Gap::Commit => self.corrections(version, by).any(|(_, by)| by >= *voice),
                // What a program made of a sentence, when there is something better.
                _ => *voice == Voice::Text && strongest > Voice::Text,
            };
            if !excused {
                return Err(match gap {
                    Gap::Commit => Unknown::CommitsOnly,
                    _ => Unknown::NotRead,
                });
            }
        }
        if self.entries.iter().any(|entry| entry.may_list(version)) {
            return Err(Unknown::OtherNumbers);
        }
        // What proves something of the branch of `version`: its last correction there, or
        // that the project says it starts later there.
        let correction = self
            .corrections(version, by)
            .map(|(fixed, _)| fixed)
            .filter(|fixed| !is_before(version, fixed) && same_branch(fixed))
            .max_by(|a, b| version::compare(a, b));
        let starts = self
            .about(version, by)
            .filter(|s| s.is_start_known() && matches!(s.place(version), Place::Before))
            .filter_map(|s| s.start())
            .filter(|start| same_branch(start))
            .min_by(|a, b| version::compare(a, b))
            .filter(|start| !self.branches.is_first(start));
        let has_proof = correction.is_some() || starts.is_some();
        for statement in self.statements(least) {
            let place = statement.place(version);
            if !statement.is_about(version) {
                // Not of the project for sure, or of another line of it: it proves
                // nothing, and says something against only when it may hold `version`.
                match place {
                    Place::Unsure(why) if statement.of == Of::Unsure => return Err(why),
                    _ => continue,
                }
            }
            match place {
                Place::Unsure(why) => return Err(why),
                Place::Before => {
                    let start = statement.start().unwrap_or_default();
                    let is_known = statement.is_start_known() && has_proof;
                    if !is_known && (!has_proof || same_branch(start)) {
                        return Err(Unknown::StartNotConfirmed);
                    }
                }
                Place::AfterLast => {
                    let last = statement.until.version().unwrap_or_default();
                    // A correction that comes before it does not correct it.
                    let later = correction.is_some_and(|fixed| is_before(last, fixed));
                    if !(later || has_proof && !same_branch(last)) {
                        return Err(Unknown::NoCorrection);
                    }
                }
                Place::Corrected if !has_proof => return Err(Unknown::OtherBranches),
                // `against` tells of the second.
                Place::Corrected | Place::Inside => {}
            }
        }
        let because = correction
            .map(|fixed| Because::CorrectedIn(fixed.to_owned()))
            .or_else(|| starts.map(|start| Because::BeforeStart(start.to_owned())));
        because.ok_or(Unknown::OtherBranches)
    }

    /// The corrections given that come after `version`: the first one that is proved, or
    /// else those that are said, without a proof, and that nothing is said to be against:
    /// of its first number, if there are any, since a project may sell others (HAProxy
    /// 3.4, and an appliance 17.5).
    pub fn fixed(&self, version: &str) -> (Option<String>, Vec<String>) {
        let mut after: Vec<&str> = self
            .corrections(version, Voice::Nvd)
            .map(|(fixed, _)| fixed)
            .filter(|fixed| is_before(version, fixed))
            .collect();
        after.sort_by(|a, b| version::compare(a, b));
        after.dedup_by(|a, b| same(a, b));
        let mut said = Vec::new();
        for fixed in after.into_iter().take(MOST_TRIED) {
            match self.judge(fixed).verdict {
                Verdict::Clear => return (Some(fixed.to_owned()), Vec::new()),
                Verdict::Unknown => said.push(fixed.to_owned()),
                Verdict::Affected | Verdict::Doubtful => {}
            }
        }
        if said.iter().any(|fixed| first(fixed) == first(version)) {
            said.retain(|fixed| first(fixed) == first(version));
        }
        (None, said)
    }

    /// The last version said to have it, among the statements that hold `version`.
    pub fn last(&self, version: &str) -> Option<String> {
        self.about(version, Voice::Text)
            .filter(|s| matches!(s.place(version), Place::Inside))
            .filter_map(|s| match &s.until {
                End::Last(last) | End::Branch(last) => Some(last),
                _ => None,
            })
            .max_by(|a, b| version::compare(a, b))
            .cloned()
    }
}

impl Entry {
    /// Whether it lists that very version. Not when the list may have it from the range
    /// of something else: FreeBSD 8.3 is no version of PHP.
    fn lists(&self, version: &str) -> bool {
        has(&self.versions, version) && !self.is_of_another(version)
    }

    /// Whether it lists it without saying what it is a version of.
    fn may_list(&self, version: &str) -> bool {
        has(&self.others, version) || (has(&self.versions, version) && self.is_of_another(version))
    }

    fn is_of_another(&self, version: &str) -> bool {
        let mut foreign = self.foreign.iter();
        foreign.any(|range| range.holds(version))
    }
}

/// Whether a list, one version a line, has one.
fn has(list: &str, version: &str) -> bool {
    list.lines().any(|other| same(version, other))
}
