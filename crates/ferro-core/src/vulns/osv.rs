//! What OSV (https://osv.dev), or a mirror of it, knows of projects.
//!
//! It is asked for all it knows of each project, whatever the version, and the
//! versions are compared here: the service is told the names of projects, never the
//! versions installed; an entry it does not relate to a tag is not missed; and a
//! project it knows nothing of is told from one that has no vulnerability.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use ferro_downloader::Downloader;
use ferro_model::format_timestamp;
use ferro_security::hash_reader;
use serde::de::{Deserializer, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use super::entry::{Entry, Raw, Reading};
use super::project::Project;
use crate::Error;

/// How long an answer is used again: a day.
pub const FRESH: i64 = 24 * 3600;
/// How long one stays on the disk.
const KEPT: i64 = 30 * 24 * 3600;
/// Changes with what is written in the cache.
const FORMAT: u32 = 4;
/// How many questions fit in one request, and how many requests are made at a time.
const BATCH: usize = 1000;
const PARALLEL: usize = 8;
/// How much an answer can hold, one entry, all that is asked for at once, and what is
/// kept of it, in bytes. The largest seen are 12, 4 and 200 MB, the last one for all the
/// packages of Homebrew.
const LIMIT: usize = 32 * 1024 * 1024;
const ENTRY: usize = 8 * 1024 * 1024;
const TOTAL: usize = 1024 * 1024 * 1024;
const RETAINED: usize = 256 * 1024 * 1024;
/// In how many pages an answer can be.
const PAGES: usize = 200;

/// All that is known of a project.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Known {
    format: u32,
    service: String,
    project: Project,
    /// When it was asked.
    pub at: i64,
    pub entries: Vec<Entry>,
    /// Entries that could not be read, or that the service gave without saying what they
    /// have to do with the project. They are said, and the answer is not kept.
    #[serde(skip)]
    pub unreadable: usize,
}

/// An entry, when it has the form of one.
fn read(text: &RawValue) -> Option<Raw> {
    let text = text.get();
    // A list of the values would be taken for the fields.
    if text.len() > ENTRY || !text.starts_with('{') {
        return None;
    }
    serde_json::from_str(text).ok()
}

impl Known {
    /// Adds an entry given for `asked`, once; returns how much memory that takes.
    fn take(&mut self, raw: &Option<Raw>, asked: &Project, seen: &mut HashSet<String>) -> usize {
        let Some(raw) = raw else {
            self.unreadable += 1;
            return 0;
        };
        if seen.contains(raw.id()) {
            return 0;
        }
        let mut weight = 0;
        match Entry::read(raw, &self.project) {
            Reading::Entry(entry) => {
                weight = entry.weight();
                self.entries.push(*entry);
            }
            Reading::Nothing => {}
            // Expected of a project that is only asked about to find entries of this one.
            Reading::Elsewhere if !self.project.is_same(asked) => {}
            Reading::Elsewhere | Reading::Refused => {
                self.unreadable += 1;
                return 0;
            }
        }
        seen.insert(raw.id().to_owned());
        weight
    }
}

#[cfg(test)]
impl Known {
    pub fn of(project: &Project, entries: Vec<Entry>) -> Known {
        Known {
            format: FORMAT,
            service: String::new(),
            project: project.clone(),
            at: 0,
            entries,
            unreadable: 0,
        }
    }
}

#[derive(Debug)]
pub struct Service<'a> {
    pub address: &'a str,
    pub downloader: &'a Downloader,
    /// Where the answers are kept.
    pub cache: PathBuf,
    pub now: i64,
}

/// A page of an answer. An error said with the status of a success (`{"code":13}`) is
/// not one.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page<'a> {
    /// Each is read on its own: what is wrong with one does not spoil the others.
    #[serde(borrow, default)]
    vulns: Entries<'a>,
    #[serde(default)]
    next_page_token: String,
}

impl Page<'_> {
    fn is_empty(&self) -> bool {
        self.vulns.0 == 0 && self.next_page_token.is_empty()
    }
}

/// How many entries a page has, and where they are in its text: listing them would take
/// more room than the text itself, if it were made of nothing but commas.
#[derive(Default)]
struct Entries<'a>(usize, Option<&'a RawValue>);

impl<'de: 'a, 'a> Deserialize<'de> for Entries<'a> {
    fn deserialize<D: Deserializer<'de>>(given: D) -> Result<Self, D::Error> {
        let text = <&RawValue>::deserialize(given)?;
        let mut count = 0;
        each(text, |_| {
            count += 1;
            Ok(())
        })
        .map_err(serde::de::Error::custom)?;
        Ok(Entries(count, Some(text)))
    }
}

/// Gives the elements of a list to `take`, one after the other.
fn each<'a>(
    list: &'a RawValue,
    take: impl FnMut(&'a RawValue) -> Result<(), String>,
) -> serde_json::Result<()> {
    struct Each<F>(F);
    impl<'de, F: FnMut(&'de RawValue) -> Result<(), String>> Visitor<'de> for Each<F> {
        type Value = ();

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a list")
        }

        fn visit_seq<A: SeqAccess<'de>>(mut self, mut list: A) -> Result<(), A::Error> {
            while let Some(element) = list.next_element::<&RawValue>()? {
                (self.0)(element).map_err(serde::de::Error::custom)?;
            }
            Ok(())
        }
    }
    let mut text = serde_json::Deserializer::from_str(list.get());
    text.deserialize_seq(Each(take))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch<'a> {
    #[serde(borrow)]
    results: &'a RawValue,
}

impl Service<'_> {
    /// What is known of each of `projects`: from the answers of the day, or asked now.
    /// One that cannot be had is an error: nothing can be said without it.
    pub fn known(&self, projects: &BTreeSet<Project>) -> Result<BTreeMap<Project, Known>, Error> {
        let mut known = BTreeMap::new();
        let mut missing = Vec::new();
        let mut last: Option<i64> = None;
        for project in projects {
            match self.read(project) {
                Some(answer) if (0..FRESH).contains(&(self.now - answer.at)) => {
                    known.insert(project.clone(), answer);
                }
                old => {
                    last = last.max(old.map(|answer| answer.at));
                    missing.push(project);
                }
            }
        }
        if missing.is_empty() {
            return Ok(known);
        }
        let answers = self.ask(&missing).map_err(|error| match error {
            Error::Download(source) => Error::NoAdvisories {
                service: self.address.to_owned(),
                source,
                last: last.map_or(String::new(), |at| {
                    format!(
                        " (the last answers are of {}: too old to be used)",
                        format_timestamp(at)
                    )
                }),
            },
            other => other,
        })?;
        for answer in answers {
            if answer.unreadable == 0 {
                self.write(&answer);
            }
            known.insert(answer.project.clone(), answer);
        }
        self.forget_old();
        Ok(known)
    }

    fn unreadable(&self, what: impl std::fmt::Display) -> Error {
        Error::AdvisoriesUnreadable {
            service: self.address.to_owned(),
            what: ferro_security::printable(&what.to_string(), 200),
        }
    }

    fn post(
        &self,
        path: &str,
        bodies: Vec<Value>,
        received: &mut usize,
        mut answered: impl FnMut(usize, &[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let url = format!("{}{path}", self.address);
        let questions = bodies.into_iter().map(|b| (url.clone(), b.to_string()));
        let questions = questions.collect();
        self.downloader
            .post(questions, PARALLEL, LIMIT, |place, answer| {
                *received += answer.len();
                if *received > TOTAL {
                    return Err(self.unreadable("it never ends"));
                }
                answered(place, &answer)
            })
    }

    fn ask(&self, projects: &[&Project]) -> Result<Vec<Known>, Error> {
        // The names to ask for, and the projects each is asked for.
        let mut names: BTreeMap<Project, Vec<usize>> = BTreeMap::new();
        for (at, project) in projects.iter().enumerate() {
            for name in project.asked() {
                names.entry(name).or_default().push(at);
            }
        }
        let (names, about): (Vec<Project>, Vec<Vec<usize>>) = names.into_iter().unzip();
        let question = |name: &Project, page: &str| {
            let mut question = json!({ "package": name });
            if !page.is_empty() {
                question["page_token"] = page.into();
            }
            question
        };
        // First, which are known at all: most are not, and that is one request.
        let batches = names
            .chunks(BATCH)
            .map(|names| {
                let queries: Vec<Value> = names.iter().map(|name| question(name, "")).collect();
                json!({ "queries": queries })
            })
            .collect();
        // By their place among the names, with the page to ask for.
        let mut some = BTreeMap::new();
        // Those it listed entries of.
        let mut announced = BTreeSet::new();
        let mut received = 0;
        self.post("/v1/querybatch", batches, &mut received, |batch, answer| {
            let from = batch * BATCH;
            let asked = BATCH.min(names.len() - from);
            let batch: Batch<'_> =
                serde_json::from_slice(answer).map_err(|e| self.unreadable(e))?;
            let mut count = 0;
            let result = |text: &RawValue| {
                let page: Page<'_> = serde_json::from_str(text.get()).map_err(|e| e.to_string())?;
                if !page.is_empty() {
                    some.insert(from + count, String::new());
                }
                if page.vulns.0 > 0 {
                    announced.insert(from + count);
                }
                count += 1;
                let fits = count <= asked;
                fits.then_some(()).ok_or("too many answers".to_owned())
            };
            each(batch.results, result).map_err(|e| self.unreadable(e))?;
            if count != asked {
                return Err(self.unreadable("it has not one answer for each question"));
            }
            Ok(())
        })?;
        // Then all about those, page after page, reduced as it comes: some answers are
        // of several megabytes.
        let mut known: Vec<Known> = projects.iter().map(|p| self.nothing_on(p)).collect();
        let mut seen: Vec<HashSet<String>> = vec![HashSet::new(); projects.len()];
        let mut kept = 0;
        let mut pages = 0;
        while !some.is_empty() {
            pages += 1;
            if pages > PAGES {
                return Err(self.unreadable("it never ends"));
            }
            let asked: Vec<(usize, String)> = std::mem::take(&mut some).into_iter().collect();
            let bodies = asked.iter().map(|(at, page)| question(&names[*at], page));
            self.post(
                "/v1/query",
                bodies.collect(),
                &mut received,
                |place, answer| {
                    let name = asked[place].0;
                    let page: Page<'_> =
                        serde_json::from_slice(answer).map_err(|e| self.unreadable(e))?;
                    // The last page may be empty: it cuts an answer when its time is over,
                    // without knowing whether more follows. The first one is not, when it
                    // listed something.
                    if page.is_empty() && asked[place].1.is_empty() && announced.contains(&name) {
                        return Err(self.unreadable("what it announced is missing"));
                    }
                    if let Some(entries) = page.vulns.1 {
                        let entry = |text| {
                            let entry = read(text);
                            for &at in &about[name] {
                                let known = &mut known[at];
                                kept += known.take(&entry, &names[name], &mut seen[at]);
                            }
                            if kept > RETAINED {
                                return Err("it holds too much".to_owned());
                            }
                            Ok(())
                        };
                        each(entries, entry).map_err(|e| self.unreadable(e))?;
                    }
                    if !page.next_page_token.is_empty() {
                        some.insert(name, page.next_page_token);
                    }
                    Ok(())
                },
            )?;
        }
        Ok(known)
    }

    fn nothing_on(&self, project: &Project) -> Known {
        Known {
            format: FORMAT,
            service: self.address.to_owned(),
            project: project.clone(),
            at: self.now,
            entries: Vec::new(),
            unreadable: 0,
        }
    }

    // ----- The answers of the day --------------------------------------------------------

    fn file(&self, project: &Project) -> Option<PathBuf> {
        let name = format!("{}\n{}\n{}", self.address, project.ecosystem, project.name);
        let digest = hash_reader(name.as_bytes()).ok()?;
        Some(self.cache.join(format!("{digest}.json")))
    }

    fn read(&self, project: &Project) -> Option<Known> {
        let text = std::fs::read(self.file(project)?).ok()?;
        let known: Known = serde_json::from_slice(&text).ok()?;
        let ours = known.format == FORMAT
            && known.service == self.address
            && known.project == *project
            && known.at <= self.now;
        ours.then_some(known)
    }

    /// Without its cache, a command still works: it asks again.
    fn write(&self, known: &Known) {
        let Some(file) = self.file(&known.project) else {
            return;
        };
        let part = file.with_extension(format!("part{}", std::process::id()));
        let written = std::fs::create_dir_all(&self.cache)
            .and_then(|()| std::fs::write(&part, serde_json::to_vec(known)?))
            .and_then(|()| std::fs::rename(&part, &file));
        if let Err(error) = written {
            tracing::warn!("the answer about a project could not be kept: {error}");
        }
    }

    fn forget_old(&self) {
        let old = |path: &Path| {
            let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
            let age = modified.elapsed().ok()?;
            Some(age.as_secs() > KEPT.unsigned_abs())
        };
        for file in std::fs::read_dir(&self.cache)
            .into_iter()
            .flatten()
            .flatten()
        {
            if old(&file.path()) == Some(true) {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
}
