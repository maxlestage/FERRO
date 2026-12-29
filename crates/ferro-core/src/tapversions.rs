//! The newer versions of what Homebrew installed from other taps than its own. Of each
//! package and application that is installed from one, a single file is asked for, that of
//! its formula or its cask, and only its version is read in it, as text
//! ([`ferro_brew::tapversion`]): nothing of it is run nor installed.
//!
//! It is only told, so it never makes a command fail nor wait for long: all the files have
//! the same few seconds, what is read serves for a day, as the catalog does, and a tap that
//! does not answer is left alone for a while.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

use ferro_brew::cask::{self, CaskEntry, Greedy};
use ferro_brew::survey::Cask;
use ferro_brew::tapfiles::{self, NoRepository};
use ferro_brew::tapversion::{self, Found, LARGEST, Sort};
use ferro_brew::{Installed, plan, retire};
use ferro_downloader::{DownloadError, Small};
use serde::{Deserialize, Serialize};

use crate::brew::FRESH;
use crate::brewcask::encoded;
use crate::graph::Kind;
use crate::othertap::NotCompared;
use crate::tapwent::{Gone, Went};
use crate::{Error, Ferro};

/// How long all the files together may take.
pub(crate) const TIME: Duration = Duration::from_secs(5);
/// How long a file that could not be had is not asked for again.
const PAUSE: Duration = Duration::from_secs(5 * 60);
pub(crate) const PARALLEL: usize = 8;

/// What has a newer version in the tap it comes from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TapOutdated {
    pub name: String,
    pub tap: String,
    pub kind: Kind,
    pub installed: String,
    pub available: String,
    pub pinned: bool,
    /// The day `available` was read, when the tap did not answer since (`2026-12-24`).
    pub read_on: Option<String>,
}

impl TapOutdated {
    /// Its name, with its source: `acme/tools/app`.
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.tap, self.name)
    }
}

/// What is installed from elsewhere than Homebrew's own catalog, once compared.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Elsewhere {
    /// The packages, then the applications.
    pub newer: Vec<TapOutdated>,
    /// What nobody can compare, with the reason. What is in neither is up to date.
    pub rest: Vec<NotCompared>,
    /// What is said of some was not read today, and why.
    pub notes: Vec<String>,
}

impl Elsewhere {
    pub fn is_empty(&self) -> bool {
        self.newer.is_empty() && self.rest.is_empty()
    }
}

/// All of them, for what shows all that is installed. `ask`: as in [`Look`].
pub fn look_at_all(ask: bool) -> Look<'static> {
    Look {
        wanted: &|_, _| true,
        greedy: Greedy::default(),
        ask,
    }
}

/// Whether Homebrew, which alone can install what they have, is on this machine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HomebrewItself {
    Here,
    /// `ferro brew retire` put it aside.
    Aside,
    Nowhere,
}

/// Which of them are wanted, and how they are looked at.
pub struct Look<'a> {
    pub wanted: &'a dyn Fn(Kind, &str) -> bool,
    /// Also the applications that update themselves.
    pub greedy: Greedy,
    /// Asks the taps; else only what is known of them already serves.
    pub ask: bool,
}

impl std::fmt::Debug for Look<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Look")
            .field("greedy", &self.greedy)
            .field("ask", &self.ask)
            .finish_non_exhaustive()
    }
}

/// What was read in a file.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Read {
    Found(Found),
    /// Why its version is not known.
    Unknown(String),
    /// It is not there any more, and its tap says what became of it.
    Went(Went),
    /// There is no such file, for who asks without saying who it is.
    Absent,
}

/// What is known of a file, and since when, in seconds since 1970.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Known {
    read: Option<Read>,
    at: i64,
    /// When it could not be had since, and why.
    failed_at: i64,
    failure: Option<String>,
}

/// What is known of each file, by its repository, its sort and its name.
type AllKnown = BTreeMap<String, Known>;

/// A file to look at.
struct Question {
    key: String,
    addresses: Vec<String>,
    repository: String,
    name: String,
    sort: Sort,
}

enum One {
    Package(Installed),
    Cask(Cask),
}

impl Ferro {
    /// Compares what is installed from elsewhere than Homebrew's own catalog with the source
    /// it comes from, when that is a public tap.
    pub fn brew_elsewhere(&self, look: &Look<'_>) -> Result<Elsewhere, Error> {
        let packages = self.brew_place()?.prefix.all().into_iter();
        let packages = packages.filter(|package| !plan::is_published(package));
        let casks = self.cask_list()?.into_iter();
        let casks = casks.filter(|cask| !cask.is_published());
        let all = packages.map(One::Package).chain(casks.map(One::Cask));
        let all = all.map(|one| match &one {
            One::Package(package) => (NotCompared::package(package.clone()), one),
            One::Cask(cask) => (NotCompared::cask(cask.clone()), one),
        });
        let all: Vec<_> = all
            .filter(|(told, _)| (look.wanted)(told.kind, &told.name))
            .collect();

        let mut elsewhere = Elsewhere::default();
        let mut questions = Vec::new();
        let mut compared = Vec::new();
        let homebrews = self.homebrews()?;
        for (mut told, one) in all {
            let Some(tap) = told
                .tap
                .clone()
                .filter(|_| self.config.homebrew.taps != "off")
            else {
                elsewhere.rest.push(told);
                continue;
            };
            match self.tap_question(&homebrews, &tap, &one) {
                Ok(question) => {
                    compared.push((told, one, tap, question.key.clone()));
                    questions.push(question);
                }
                Err(why) => {
                    (told.why, told.looked_for) = (why, true);
                    elsewhere.rest.push(told);
                }
            }
        }
        if compared.is_empty() {
            return Ok(elsewhere);
        }
        let known = self.tap_files(&questions, look.ask)?;
        let mut notes = BTreeSet::new();
        for (mut told, one, tap, key) in compared {
            let known = known.get(&key).cloned().unwrap_or_default();
            let name = told.name.clone();
            let why = match known.read {
                Some(Read::Found(found)) if found.is_of(&name) && found.is_sound() => {
                    let day = ferro_model::format_date(known.at);
                    if let Some(why) = &known.failure {
                        notes.insert(format!("{tap} {why}; what is said of it was read on {day}"));
                    }
                    if self.is_behind(&one, &found, look.greedy)? {
                        elsewhere.newer.push(TapOutdated {
                            available: found.full_version(),
                            installed: told.version.unwrap_or_else(|| "?".to_owned()),
                            pinned: told.pinned,
                            read_on: known.failure.map(|_| day),
                            kind: told.kind,
                            name,
                            tap,
                        });
                    }
                    continue;
                }
                Some(Read::Found(_)) => format!("the file {tap} has for it is about another one"),
                Some(Read::Unknown(why)) => why,
                Some(Read::Went(went)) => went.told(&tap, &name, true),
                Some(Read::Absent) => {
                    format!("{tap} has no public file for it: it is private, or no longer has it")
                }
                None => match known.failure {
                    Some(why) => format!("{tap} {why}"),
                    None if look.ask => format!("there was no time left to ask {tap}"),
                    // Nobody asked yet.
                    None => {
                        elsewhere.rest.push(told);
                        continue;
                    }
                },
            };
            (told.why, told.looked_for) = (why, true);
            elsewhere.rest.push(told);
        }
        let rest = &mut elsewhere.rest;
        rest.sort_by(|a, b| (a.kind == Kind::Cask, &a.name).cmp(&(b.kind == Kind::Cask, &b.name)));
        elsewhere.notes = notes.into_iter().collect();
        Ok(elsewhere)
    }

    /// Whether a file of a tap would be asked for by the lists of new versions.
    pub fn brew_taps_to_ask(&self) -> Result<bool, Error> {
        if self.config.homebrew.taps == "off" {
            return Ok(false);
        }
        let mut questions = Vec::new();
        let homebrews = self.homebrews()?;
        for package in self.brew_place()?.prefix.all() {
            if let Some(tap) = plan::other_tap(&package) {
                questions.extend(self.tap_question(&homebrews, &tap, &One::Package(package)));
            }
        }
        for cask in self.cask_list()? {
            if let Some(tap) = cask.other_tap().map(str::to_owned) {
                questions.extend(self.tap_question(&homebrews, &tap, &One::Cask(cask)));
            }
        }
        if questions.is_empty() {
            return Ok(false);
        }
        let (known, since) = (self.known_taps(), self.catalog_time());
        let ask = |q: &Question| known.get(&q.key).is_none_or(|k| k.is_to_ask(since));
        Ok(questions.iter().any(ask))
    }

    /// The file to look at for `one`, which comes from `tap`; else why there is none.
    fn tap_question(
        &self,
        homebrews: &[PathBuf],
        tap: &str,
        one: &One,
    ) -> Result<Question, String> {
        let (name, sort, from) = match one {
            One::Package(here)
                if here.receipt.is_head() || here.keg.version.starts_with("HEAD") =>
            {
                return Err("it was compiled from its development version".to_owned());
            }
            One::Package(here) => (
                here.keg.name.as_str(),
                Sort::Formula,
                here.receipt.formula_file(),
            ),
            One::Cask(here) if here.version.is_none() => {
                return Err("its installed version is not known".to_owned());
            }
            One::Cask(here) => (here.token.as_str(), Sort::Cask, None),
        };
        let repository = self.brew_tap_repository(tap).map_err(|why| match why {
            NoRepository::NotOnGithub => {
                format!("{tap} is not on GitHub, and FERRO only reads the public taps that are")
            }
            NoRepository::NotRecorded => {
                format!("nothing here says where {tap} was taken from, and FERRO does not guess it")
            }
        })?;
        let files = tapfiles::files(homebrews, tap, name, sort, from);
        Ok(Question {
            key: key(&repository, sort, name),
            name: name.to_owned(),
            sort,
            addresses: files
                .iter()
                .map(|file| {
                    let base = &self.config.homebrew.taps;
                    let file = encoded(file);
                    format!("{base}/{repository}/HEAD/{file}")
                })
                .collect(),
            repository,
        })
    }

    pub fn homebrew_itself(&self) -> Result<HomebrewItself, Error> {
        let here = self.brew_place()?.homebrew.and_then(|h| h.repository);
        Ok(match (here, self.homebrews()?.is_empty()) {
            (Some(_), _) => HomebrewItself::Here,
            (None, false) => HomebrewItself::Aside,
            (None, true) => HomebrewItself::Nowhere,
        })
    }

    /// Where Homebrew's code is on this machine, with the copies of the taps: in its place,
    /// then where `ferro brew retire` put it.
    pub(crate) fn homebrews(&self) -> Result<Vec<PathBuf>, Error> {
        let place = self.brew_place()?;
        let aside = retire::put_aside_code(&place.prefix);
        let here = place.homebrew.and_then(|homebrew| homebrew.repository);
        Ok(here.into_iter().chain(aside).collect())
    }

    /// Whether the tap has a newer version than the one that is here, as for Homebrew's own.
    fn is_behind(&self, one: &One, found: &Found, greedy: Greedy) -> Result<bool, Error> {
        let here = match one {
            One::Package(here) => {
                return Ok(plan::is_behind(
                    here,
                    &found.full_version(),
                    found.version_scheme,
                ));
            }
            One::Cask(here) => here,
        };
        let entry = CaskEntry {
            token: found.name.clone(),
            version: found.version.clone(),
            auto_updates: found.auto_updates,
            ..CaskEntry::default()
        };
        let greedy = self.brew_greedy(greedy, &entry.token);
        Ok(cask::has_another(here, &entry, greedy)
            && !(entry.auto_updates && self.cask_is_ahead(here, &entry.version)?))
    }

    fn known_taps(&self) -> AllKnown {
        let text = std::fs::read(self.brew_directory().join("taps.json"));
        text.ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    /// When Homebrew's catalog was looked at last: `ferro update` looks at all again.
    fn catalog_time(&self) -> i64 {
        let store = self.brew_tag().ok().map(|tag| self.brew_store(&tag));
        let age = store.and_then(|store| store.age());
        // Rounded so that what is read just after it is not older.
        age.map_or(0, |age| ferro_db::now() - seconds(age) - 1)
    }

    /// What is known of each file, those that are not of today asked for first.
    fn tap_files(&self, questions: &[Question], ask: bool) -> Result<AllKnown, Error> {
        let mut known = self.known_taps();
        if !ask {
            return Ok(known);
        }
        let since = self.catalog_time();
        let asked = questions
            .iter()
            .filter(|q| known.get(&q.key).is_none_or(|k| k.is_to_ask(since)));
        let asked: Vec<&Question> = asked.collect();
        if asked.is_empty() {
            return Ok(known);
        }
        let time = TIME.min(Duration::from_secs(self.config.download.timeout_secs));
        let addresses = asked.iter().map(|q| q.addresses.clone()).collect();
        let answers = self
            .downloader()?
            .first_of(addresses, PARALLEL, LARGEST, time);
        let now = ferro_db::now();
        let silent = "could not be reached";
        // Nothing at all came: the others would not have come either.
        let nothing = answers.iter().all(|answer| {
            matches!(
                answer,
                Small::NotAsked | Small::Failed(DownloadError::Network { .. })
            )
        });
        let mut absent = Vec::new();
        for (question, answer) in asked.into_iter().zip(answers) {
            let entry = known.entry(question.key.clone()).or_default();
            let read = match answer {
                Small::Found { content, .. } => Ok(match String::from_utf8(content) {
                    Ok(text) => match tapversion::read(&text) {
                        Ok(found) => Read::Found(found),
                        Err(why) => Read::Unknown(why.to_string()),
                    },
                    Err(_) => Read::Unknown("its file is not a text".to_owned()),
                }),
                Small::Failed(DownloadError::TooLarge { .. }) => {
                    Ok(Read::Unknown(tapversion::Unknown::Large.to_string()))
                }
                Small::Absent => {
                    absent.push(question);
                    Ok(Read::Absent)
                }
                Small::Failed(DownloadError::Status { status, .. }) => {
                    Err(format!("could not be read: the server answered {status}"))
                }
                Small::Failed(DownloadError::Network { .. }) => Err(silent.to_owned()),
                Small::Failed(_) => Err("could not be read".to_owned()),
                Small::NotAsked if nothing && !self.stop.asked() => Err(silent.to_owned()),
                Small::NotAsked => continue,
            };
            match read {
                Ok(read) => {
                    *entry = Known {
                        read: Some(read),
                        at: now,
                        ..Known::default()
                    };
                }
                Err(why) => {
                    entry.failed_at = now;
                    entry.failure = Some(why);
                }
            }
        }
        let gone: Vec<Gone<'_>> = absent.iter().map(|question| question.gone()).collect();
        for (question, went) in absent.iter().zip(self.brew_tap_went(&gone)?) {
            if let (Some(went), Some(entry)) = (went, known.get_mut(&question.key)) {
                entry.read = Some(Read::Went(went));
            }
        }
        // Not those of what is long gone.
        let old = seconds(FRESH) * 30;
        known.retain(|_, one| now - one.at.max(one.failed_at) < old);
        let kept = serde_json::to_vec(&known).unwrap_or_default();
        // Without it, they are only asked for again.
        let file = self.brew_directory().join("taps.json");
        let written = std::fs::create_dir_all(self.brew_directory())
            .is_ok()
            .then(|| ferro_brew::fs::write_atomically(&file, &kept));
        if let Some(Err(error)) = written {
            tracing::debug!("{error}");
        }
        Ok(known)
    }
}

impl Question {
    fn gone(&self) -> Gone<'_> {
        Gone {
            repository: &self.repository,
            name: &self.name,
            sort: self.sort,
        }
    }
}

impl Known {
    /// Whether to ask for it (again). `since`: when all was looked at again.
    fn is_to_ask(&self, since: i64) -> bool {
        let now = ferro_db::now();
        // A date to come, when the clock was changed, is none.
        let is_recent = |at: i64, time| (0..seconds(time)).contains(&(now - at)) && at >= since;
        let read = self.read.is_some() && is_recent(self.at, FRESH);
        !read && !(self.failure.is_some() && is_recent(self.failed_at, PAUSE))
    }
}

fn seconds(time: Duration) -> i64 {
    i64::try_from(time.as_secs()).unwrap_or(i64::MAX)
}

fn key(repository: &str, sort: Sort, name: &str) -> String {
    let sort = match sort {
        Sort::Formula => "formula",
        Sort::Cask => "cask",
    };
    format!("{repository} {sort} {name}")
}

#[cfg(test)]
mod tests;
