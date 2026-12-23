//! What OSV (https://osv.dev), or a mirror of it, knows of projects.
//!
//! It is asked for all it knows of each project, whatever the version, and the
//! versions are compared here: the service is told the names of projects, never the
//! versions installed; an entry it does not relate to a tag is not missed; and a
//! project it knows nothing of is told from one that has no vulnerability.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use ferro_downloader::{DownloadError, Downloader};
use ferro_model::format_timestamp;
use ferro_security::hash_reader;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::entry::{Entry, Raw};
use super::project::Project;
use crate::Error;

/// How long an answer is used again: a day.
pub const FRESH: i64 = 24 * 3600;
/// How long one stays on the disk.
const KEPT: i64 = 30 * 24 * 3600;
/// Changes with what is written in the cache.
const FORMAT: u32 = 1;
/// How many questions fit in one request, and how many requests are made at a time.
const BATCH: usize = 1000;
const PARALLEL: usize = 8;
/// How much an answer can hold, and in how many pages one can be.
const LIMIT: usize = 64 * 1024 * 1024;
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
    /// Entries that could not be read.
    pub unreadable: usize,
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

/// A page of an answer.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Page {
    vulns: Vec<Value>,
    next_page_token: String,
}

#[derive(Deserialize)]
struct Batch {
    results: Vec<Option<Page>>,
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
            self.write(&answer);
            known.insert(answer.project.clone(), answer);
        }
        self.forget_old();
        Ok(known)
    }

    fn unreadable(&self, what: impl std::fmt::Display) -> Error {
        Error::AdvisoriesUnreadable {
            service: self.address.to_owned(),
            what: super::entry::printable(&what.to_string(), 200),
        }
    }

    fn post(&self, path: &str, bodies: Vec<Value>) -> Result<Vec<Vec<u8>>, DownloadError> {
        let url = format!("{}{path}", self.address);
        let questions = bodies.into_iter().map(|b| (url.clone(), b.to_string()));
        self.downloader.post(questions.collect(), PARALLEL, LIMIT)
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
        let mut some = Vec::new();
        let mut place = 0;
        let answers = self.post("/v1/querybatch", batches)?;
        for (names, answer) in names.chunks(BATCH).zip(answers) {
            let batch: Batch = serde_json::from_slice(&answer).map_err(|e| self.unreadable(e))?;
            if batch.results.len() != names.len() {
                return Err(self.unreadable("it has not one answer for each question"));
            }
            for page in batch.results {
                let page = page.unwrap_or_default();
                if !page.vulns.is_empty() || !page.next_page_token.is_empty() {
                    some.push((place, String::new()));
                }
                place += 1;
            }
        }
        // Then all about those, page after page, reduced as it comes: some answers are
        // of several megabytes.
        let mut known: Vec<Known> = projects.iter().map(|p| self.nothing_on(p)).collect();
        let mut seen: Vec<HashSet<String>> = vec![HashSet::new(); projects.len()];
        let mut pages = 0;
        while !some.is_empty() {
            pages += 1;
            if pages > PAGES {
                return Err(self.unreadable("it never ends"));
            }
            let bodies = some.iter().map(|(at, page)| question(&names[*at], page));
            let answers = self.post("/v1/query", bodies.collect())?;
            let mut next = Vec::new();
            for ((name, _), answer) in some.into_iter().zip(answers) {
                let page: Page = serde_json::from_slice(&answer).map_err(|e| self.unreadable(e))?;
                drop(answer);
                for entry in page.vulns {
                    let id = entry["id"].as_str().unwrap_or_default().to_owned();
                    let entry = Raw::deserialize(entry);
                    for &at in &about[name] {
                        if !id.is_empty() && !seen[at].insert(id.clone()) {
                            continue;
                        }
                        let known = &mut known[at];
                        match &entry {
                            Ok(raw) => known.entries.extend(Entry::read(raw, &known.project)),
                            Err(_) => known.unreadable += 1,
                        }
                    }
                }
                if !page.next_page_token.is_empty() {
                    next.push((name, page.next_page_token));
                }
            }
            some = next;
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
