//! Coming back, for the packages of Homebrew and its applications: to what an operation
//! found before it (`ferro rollback`), or to what a snapshot says (`ferro snapshot restore`).
//!
//! What comes back is the same version or nothing: the one still in the `Cellar`, else the
//! one that Homebrew's catalog described when it was installed, or describes today, from a
//! file whose digest it signed. What cannot come back is said before anything changes, and
//! what is there stays.
//!
//! Everything is downloaded, verified and prepared first. Then versions change, and what is
//! missing comes, what the others need first; what is to go goes last, but for the applications,
//! which may have the place of those that come. Each package is then as it was or as it is to
//! be, whole, wherever this stops, and the same command goes on.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use ferro_brew::caskroom;
use ferro_brew::link::{self, Conflict};
use ferro_brew::plan::{self, Kept, Mode, Plan, Planner, Step};
use ferro_brew::pour::{self, Linking, Staged};
use ferro_brew::service::State;
use ferro_brew::survey::{self, Cask};
use ferro_brew::{
    BrewError, BrewFormula, CaskEntry, Index, Installed, Keg, Lookup, Need, Prefix, Receipt,
    unfinished, version,
};
use ferro_db::Database;
use ferro_downloader::DownloadError;
use ferro_installer::Progress;
use ferro_model::{TransactionRecord, TransactionStatus};
use ferro_security::Sha256Hex;
use serde::{Deserialize, Serialize};

use crate::brew::{Place, partly, today};
use crate::brewcask::{CaskDone, CaskOptions, CaskPlan, CaskStep, Fetched, has_digest};
use crate::brewkept::Entry;
use crate::maintain::ROLLBACK_DEPTH;
use crate::policy::Asked;
use crate::rollback::is_undoable;
use crate::{Error, Ferro};

/// A package of Homebrew, or an application, as it was.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrewState {
    pub name: String,
    pub version: String,
    /// Asked for, as opposed to a dependency.
    #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
    pub explicit: bool,
    /// Its commands were in the prefix.
    #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
    pub linked: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Where it came from, when Homebrew itself does not publish it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The directories that the user chose for an application (`appdir`, `fontdir`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub places: BTreeMap<String, String>,
}

fn yes() -> bool {
    true
}

impl BrewState {
    pub(crate) fn of(here: &Installed) -> BrewState {
        BrewState {
            name: here.keg.name.clone(),
            version: here.keg.version.clone(),
            explicit: here.receipt.on_request(),
            linked: here.linked,
            pinned: here.pinned.is_some(),
            from: (!plan::is_published(here)).then(|| match plan::other_tap(here) {
                Some(tap) => tap,
                None if here.receipt.from_file() => "file".to_owned(),
                None => "HEAD".to_owned(),
            }),
            places: BTreeMap::new(),
        }
    }

    /// `None`: what is written of it is damaged.
    pub(crate) fn of_application(here: &Cask) -> Option<BrewState> {
        Some(BrewState {
            name: here.token.clone(),
            version: here.version.clone()?,
            explicit: here.on_request,
            linked: true,
            pinned: here.pinned.is_some(),
            from: (!here.is_published()).then(|| match &here.tap {
                Some(tap) if !here.from_file => tap.clone(),
                _ => "file".to_owned(),
            }),
            places: here.chosen.clone(),
        })
    }
}

/// What an operation of the history found before it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub(crate) struct Before {
    /// The directory of the packages: another one has others.
    prefix: String,
    #[serde(default)]
    application: bool,
    /// Whether the operation was about a package that was asked for, when it installs one.
    #[serde(default)]
    asked: Option<bool>,
    /// `None`: it was not there.
    was: Option<BrewState>,
    /// Whether the operation undoes another one: interrupted, it is not itself to undo.
    #[serde(default)]
    undoing: bool,
    /// Whether it is one of all those of a command that are being undone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    whole: bool,
}

impl Before {
    pub(crate) fn of(prefix: &Prefix, name: &str) -> Before {
        Before {
            prefix: root_of(prefix),
            application: false,
            asked: None,
            was: prefix.installed(name).as_ref().map(BrewState::of),
            undoing: false,
            whole: false,
        }
    }

    pub(crate) fn of_application(prefix: &Prefix, token: &str) -> Before {
        let here = caskroom::installed(prefix, token);
        Before {
            application: true,
            was: here.as_ref().and_then(BrewState::of_application),
            ..Before::of(prefix, "")
        }
    }

    pub(crate) fn asking(self, asked: bool) -> Before {
        Before {
            asked: Some(asked),
            ..self
        }
    }

    pub(crate) fn undoing(self, undoing: bool) -> Before {
        Before { undoing, ..self }
    }

    pub(crate) fn whole(self, whole: bool) -> Before {
        Before { whole, ..self }
    }

    pub(crate) fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

fn root_of(prefix: &Prefix) -> String {
    prefix.root().to_string_lossy().into_owned()
}

/// The operations of the history that a change undoes, by package.
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct Undoes {
    /// The versions that take the place of others are not newer ones.
    pub goes_back: bool,
    /// All those of a command, and not of one package.
    pub whole: bool,
    pub packages: BTreeMap<String, Vec<i64>>,
    pub applications: BTreeMap<String, Vec<i64>>,
    /// The packages that come with those, for them: which operation that is a part of undoing.
    pub parts: BTreeMap<String, i64>,
    /// Those to pin once they are in place, by the version that was pinned.
    pub pinned: BTreeMap<String, String>,
    pub pinned_applications: BTreeMap<String, String>,
}

/// The versions that may be asked to come back.
#[derive(Debug, Default)]
pub(crate) struct ComesBack {
    packages: HashSet<(String, String)>,
    applications: HashSet<(String, String)>,
}

impl ComesBack {
    pub(crate) fn package(&self, name: &str, version: &str) -> bool {
        self.packages
            .contains(&(name.to_owned(), version.to_owned()))
    }

    pub(crate) fn application(&self, token: &str, version: &str) -> bool {
        self.applications
            .contains(&(token.to_owned(), version.to_owned()))
    }

    pub(crate) fn has(&self, kind: &str, name: &str, version: &str) -> bool {
        match kind {
            "cask" => self.application(name, version),
            _ => self.package(name, version),
        }
    }

    fn add(&mut self, application: bool, name: &str, version: &str) {
        let set = match application {
            true => &mut self.applications,
            false => &mut self.packages,
        };
        set.insert((name.to_owned(), version.to_owned()));
    }
}

/// What is to be, for each package named: `None`, not there. The others stay as they are.
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct Wanted {
    pub packages: BTreeMap<String, Option<BrewState>>,
    pub applications: BTreeMap<String, Option<BrewState>>,
}

/// How a package becomes again what it was.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case", tag = "how")]
pub enum BackBy {
    /// Its version is still here: only links change.
    Switching,
    /// Put in place again. `cached`: its file is here; `day`: that of the catalog that
    /// describes it, when it is not the one of today.
    Installing { cached: bool, day: Option<String> },
    /// It was not there.
    Removing,
    /// Only how it is held: asked for, linked, pinned.
    Marking { to: Vec<&'static str> },
}

/// One package, or application, that becomes again what it was.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct BackStep {
    pub name: String,
    pub application: bool,
    /// The tap it is from, when that is not Homebrew's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The version that is here.
    pub now: Option<String>,
    /// The one that will be.
    pub then: Option<String>,
    #[serde(flatten)]
    pub by: BackBy,
    /// What changes besides its version: linked, pinned, asked for, or not.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<&'static str>,
    /// Where an application goes, when it is not where they go here.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub places: BTreeMap<String, String>,
}

/// An operation to undo, by its number, to go further back.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Further {
    pub operation: TransactionRecord,
    /// Whether its command did others.
    pub all: bool,
}

/// One that does not, and stays as it is.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct BackLeft {
    pub name: String,
    pub application: bool,
    pub now: Option<String>,
    /// The version it was to have.
    pub wanted: Option<String>,
    pub why: String,
    /// It was asked to leave it out.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
}

/// What coming back comes to.
#[derive(Clone, PartialEq, Debug, Default, Serialize)]
pub struct BrewBack {
    /// In the order they are done.
    pub steps: Vec<BackStep>,
    pub left: Vec<BackLeft>,
    pub warnings: Vec<String>,
    /// The services to start again once it is done.
    pub services: Vec<String>,
    /// The operations of the history that are undone.
    pub undoes: Vec<TransactionRecord>,
    /// They were undone already, and it ended before that was known: there is nothing left to
    /// do but to write it in the history.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub finished: bool,
    /// What came before, when nothing of these can be undone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub further: Option<Further>,
    #[serde(skip)]
    pub(crate) todo: Todo,
}

/// The same for who does it.
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct Todo {
    wanted: Wanted,
    /// The versions that are not to be tried, whose file could not be had, and why.
    without: BTreeMap<(String, String), String>,
    /// Those that are left out, as it was asked: nothing brings them either.
    out: BTreeSet<String>,
    /// Of what was undone, what is left alone, and why.
    alone: Vec<BackLeft>,
    /// The same when there was nothing to change: said when nothing else changes.
    already: Vec<BackLeft>,
    /// What there is to say of all of it.
    said: Vec<String>,
    undoes: Undoes,
    /// The operations whose packages are as before already, and what brought them there.
    settled: Vec<(i64, Option<i64>)>,
    /// The services that are to run.
    pub services: Vec<String>,
    /// The packages that nobody else may change meanwhile: those that do, and what they need.
    held: Vec<String>,
    switches: Vec<String>,
    pours: Plan,
    /// Those of `pours` that nobody asked to come back: the others need them.
    more: Vec<(String, String)>,
    removals: Vec<String>,
    applications: Vec<CaskStep>,
    gone: Vec<String>,
}

impl Todo {
    /// What there was to plan.
    fn to_plan(&self) -> Todo {
        Todo {
            wanted: self.wanted.clone(),
            without: self.without.clone(),
            out: self.out.clone(),
            alone: self.alone.clone(),
            already: self.already.clone(),
            said: self.said.clone(),
            undoes: self.undoes.clone(),
            settled: self.settled.clone(),
            services: self.services.clone(),
            ..Todo::default()
        }
    }

    pub(crate) fn for_all(wanted: Wanted, services: Vec<String>, said: Vec<String>) -> Todo {
        Todo {
            wanted,
            services,
            said,
            ..Todo::default()
        }
    }
}

impl BrewBack {
    #[cfg(test)]
    pub(crate) fn undoes(&self) -> &Undoes {
        &self.todo.undoes
    }

    /// Whether no package changes.
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Whether it does the same as `other`, with the same packages.
    fn is_as(&self, other: &BrewBack) -> bool {
        let what = |back: &BrewBack| {
            let steps = back.steps.iter().map(|step| BackStep {
                by: match &step.by {
                    // Whoever downloaded it since.
                    BackBy::Installing { day, .. } => BackBy::Installing {
                        cached: false,
                        day: day.clone(),
                    },
                    by => by.clone(),
                },
                ..step.clone()
            });
            (steps.collect::<Vec<_>>(), back.todo.held.clone())
        };
        what(self) == what(other)
    }

    /// Whether there is something to accept.
    pub fn changes(&self) -> bool {
        !self.steps.is_empty() || !self.services.is_empty()
    }
}

/// Where the application of this name was installed.
fn options(wanted: Option<&BrewState>) -> CaskOptions {
    let places = wanted.into_iter().flat_map(|wanted| wanted.places.clone());
    CaskOptions {
        places: places.collect(),
        ..CaskOptions::default()
    }
}

/// What was done to come back.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct BrewBackDone {
    pub done: Vec<BackStep>,
    /// What there is to know of each.
    pub notes: Vec<(String, String)>,
    /// Those that stayed in the end: something changed meanwhile.
    pub left: Vec<BackLeft>,
    /// What to tell if it stops there.
    #[serde(skip)]
    went: Vec<String>,
}

impl BrewBackDone {
    /// Notes what was done of applications. Of several that go, some can fail.
    fn casks(&mut self, result: Result<Vec<CaskDone>, Error>, how: &str) -> Result<(), Error> {
        let (done, result) = match result {
            Ok(done) => (done, Ok(())),
            Err(Error::CasksPartly { done, failed, what }) => {
                let error = Error::CasksPartly {
                    done: Vec::new(),
                    failed,
                    what,
                };
                (done, Err(error))
            }
            Err(error) => (Vec::new(), Err(error)),
        };
        for cask in done {
            self.went
                .push(format!("{} {}{how}", cask.name, cask.version));
            let left = cask.remaining.into_iter();
            let left = left.map(|command| format!("to type yourself: {command}"));
            let notes = cask.notes.into_iter().chain(left);
            self.notes
                .extend(notes.map(|note| (cask.name.clone(), note)));
        }
        result
    }
}

/// Which operations are undone.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum BrewUndo {
    /// Those of the last command that changed packages of Homebrew.
    Last,
    /// The last one of this package, or application.
    Package(String),
    Operation(i64),
    /// All those of the command that did this one.
    Command(i64),
}

/// A package as it will be, once all is done.
struct Then {
    version: String,
    /// See [`BrewFormula::compatibility`].
    compatibility: u32,
    rebuild: u32,
    needs: Vec<Need>,
    /// It is not as it is now.
    moves: bool,
}

/// How a package comes back.
enum Way {
    /// To this version, which is still here.
    Switch(String),
    Pour(Box<BrewFormula>, Kept, bool),
}

fn last(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

const INTERRUPTED: &str = "interrupted";

/// Whether an operation changed something of Homebrew's, and was not undone. One that was
/// interrupted may have, whether the history says it already or not: what is there tells.
fn counts(record: &TransactionRecord) -> bool {
    let done = match record.status {
        TransactionStatus::Committed => true,
        TransactionStatus::Failed => {
            let detail = record.detail.as_deref();
            detail.is_some_and(|detail| detail.starts_with(INTERRUPTED))
        }
        TransactionStatus::Started => true,
    };
    let actions = [
        "brew-install",
        "brew-upgrade",
        "brew-uninstall",
        "brew-switch",
    ];
    done && record.reverted_by.is_none() && actions.contains(&record.action.as_str())
}

/// What an operation found, when it was written.
fn before(db: &Database, id: i64) -> Option<Before> {
    let text = db.before(id).ok().flatten()?;
    serde_json::from_str(&text).ok()
}

/// Whether an operation is one that is undone when none is named: not one that undid
/// another, interrupted or not.
fn is_to_undo(db: &Database, record: &TransactionRecord) -> bool {
    let cut = record.status != TransactionStatus::Committed;
    let undoing = || before(db, record.id).is_some_and(|before| before.undoing);
    counts(record) && record.reverts.is_none() && !(cut && undoing())
}

/// The version that an operation left there, if any.
fn left_by(record: &TransactionRecord) -> Option<&str> {
    (record.action != "brew-uninstall").then_some(record.version.as_str())
}

/// The version that an older FERRO wrote that an operation replaced.
fn replaced(record: &TransactionRecord) -> Option<&str> {
    let named = matches!(record.action.as_str(), "brew-upgrade" | "brew-switch");
    let detail = record.detail.as_deref().filter(|_| named)?;
    detail.strip_prefix("from ")
}

/// When FERRO last ended putting this version in place, however it did.
fn last_put(history: &[TransactionRecord], name: &str, version: &str) -> Option<i64> {
    let puts = ["brew-install", "brew-upgrade", "brew-switch"];
    let mut of = history
        .iter()
        .filter(|r| r.package == name && r.version == version);
    let put = of.find(|r| puts.contains(&r.action.as_str()));
    put.and_then(|record| record.finished_at)
}

impl Ferro {
    // ----- What may come back ------------------------------------------------------------

    /// The operations of Homebrew's packages that `ferro rollback` may be asked to undo: the
    /// last ones with the others of their commands, and all those of the last command that has
    /// some left to undo, however many it changed and whatever came after. What is left of a
    /// command whose undoing was stopped too.
    fn brew_undoable(&self, db: &Database) -> Result<Vec<TransactionRecord>, Error> {
        let mut records = db.history(ROLLBACK_DEPTH)?;
        let (mut depth, mut looked) = (ROLLBACK_DEPTH, records.clone());
        let last = loop {
            let last = looked.iter().find(|record| is_to_undo(db, record));
            if last.is_some() || looked.len() < depth as usize {
                break last.cloned();
            }
            depth = depth.saturating_mul(8);
            looked = db.history(depth)?;
        };
        let theirs = |r: &&TransactionRecord| r.action.starts_with("brew-") && r.reverts.is_none();
        let commands = records.iter().filter(theirs).chain(&last);
        let commands: BTreeSet<i64> = commands.filter_map(|record| record.batch).collect();
        let mut more: Vec<TransactionRecord> = last.into_iter().collect();
        for batch in commands {
            more.extend(db.batch(batch)?);
        }
        more.extend(self.brew_begun(db)?);
        more.retain(|record| is_to_undo(db, record));
        records.extend(more);
        let mut seen = HashSet::new();
        records.retain(|record| counts(record) && seen.insert(record.id));
        Ok(records)
    }

    /// The operations of the commands that a rollback began to undo as a whole, and did not
    /// end: but for the packages that changed since, which it would leave alone.
    fn brew_begun(&self, db: &Database) -> Result<Vec<TransactionRecord>, Error> {
        let mut begun = Vec::new();
        for batch in db.partly_reverted()? {
            let command = db.batch(batch)?;
            let mut undone = command.iter().filter_map(|record| record.reverted_by);
            if !undone.any(|by| before(db, by).is_some_and(|by| by.whole)) {
                continue;
            }
            let place = self.brew_place()?;
            let application = |record: &TransactionRecord| {
                before(db, record.id).is_some_and(|before| before.application)
            };
            // The most recent first: how the command left each.
            let mut stand: BTreeMap<(bool, &str), bool> = BTreeMap::new();
            for record in &command {
                let key = (application(record), record.package.as_str());
                stand.entry(key).or_insert_with(|| {
                    let here = self.brew_state(&place, key.0, key.1);
                    let here = here.as_ref().map(|(state, _)| state.version.as_str());
                    record.status != TransactionStatus::Committed || here == left_by(record)
                });
            }
            let stands = |r: &&TransactionRecord| stand[&(application(r), r.package.as_str())];
            begun.extend(command.iter().filter(stands).cloned());
        }
        Ok(begun)
    }

    /// The versions that these operations would bring back.
    fn brew_undone(&self, db: &Database) -> Result<ComesBack, Error> {
        let mut back = ComesBack::default();
        for record in self.brew_undoable(db)? {
            match before(db, record.id) {
                Some(before) => {
                    if let Some(was) = before.was {
                        back.add(before.application, &was.name, &was.version);
                    }
                }
                None => {
                    if let Some(version) = replaced(&record) {
                        back.add(false, &record.package, version);
                        back.add(true, &record.package, version);
                    }
                }
            }
        }
        Ok(back)
    }

    /// Those that a rollback or a snapshot of this environment may ask for.
    pub(crate) fn brew_may_come_back(&self) -> ComesBack {
        let mut back = self.brew_undone(&self.db).unwrap_or_else(|error| {
            tracing::warn!("what may be rolled back is not known: {error}");
            ComesBack::default()
        });
        for part in self.snapshots_of_homebrew() {
            for state in &part.packages {
                back.add(false, &state.name, &state.version);
            }
            for state in &part.applications {
                back.add(true, &state.name, &state.version);
            }
        }
        back
    }

    /// The files that undoing the last operations of an environment needs, for the cache to
    /// keep: their SHA-256, and the package. Not those of snapshots, which would soon be all
    /// that was ever installed.
    pub(crate) fn brew_rollback_files(
        &self,
        root: &Path,
        db: &Database,
    ) -> Result<Vec<(Sha256Hex, String)>, Error> {
        let back = self.brew_undone(db)?;
        let mut files = Vec::new();
        for (name, version) in back.packages {
            let kept = self.brew_kept_in::<BrewFormula>(root, &name, &version);
            let digest = kept.and_then(|kept| kept.entry.bottle.map(|bottle| bottle.sha256));
            files.push((digest, format!("{name} {version} (rollback)")));
        }
        for (token, version) in back.applications {
            let kept = self.brew_kept_in::<CaskEntry>(root, &token, &version);
            let digest = kept.and_then(|kept| kept.entry.sha256);
            files.push((digest, format!("{token} {version} (rollback)")));
        }
        let files = files.into_iter().filter_map(|(digest, label)| {
            let digest = Sha256Hex::parse(&digest?).ok()?;
            Some((digest, label))
        });
        Ok(files.collect())
    }

    // ----- Undoing -----------------------------------------------------------------------

    /// What undoing operations on Homebrew's packages comes to. [`BrewUndo::Last`]: those of
    /// the last command that are still to undo, as a whole. Never the ones before it: when
    /// nothing of it can be undone, [`BrewBack::further`] says how to go there.
    pub fn brew_plan_rollback(&self, which: &BrewUndo) -> Result<BrewBack, Error> {
        self.policy_usable()?;
        let mut back = self.brew_plan_undoing(which)?;
        if back.is_empty() {
            let name = match which {
                BrewUndo::Package(name) => Some(name.as_str()),
                _ => None,
            };
            back.further = self.brew_further(&back.undoes, name)?;
        }
        Ok(back)
    }

    /// The operation to undo before those, on any package, or on this one.
    fn brew_further(
        &self,
        undoes: &[TransactionRecord],
        name: Option<&str>,
    ) -> Result<Option<Further>, Error> {
        let Some(first) = undoes.iter().map(|record| record.id).min() else {
            return Ok(None);
        };
        let command = undoes.iter().find_map(|record| record.batch);
        let mut history = self.db.history(u32::MAX)?;
        history.retain(|record| {
            record.id < first
                && (record.batch.is_none() || record.batch != command)
                && name.is_none_or(|name| record.package == name)
                && (is_undoable(record) || is_to_undo(&self.db, record))
        });
        let mut history = history.into_iter();
        Ok(history.next().map(|operation| Further {
            all: name.is_none()
                && operation.batch.is_some()
                && history.any(|record| record.batch == operation.batch),
            operation,
        }))
    }

    fn brew_plan_undoing(&self, which: &BrewUndo) -> Result<BrewBack, Error> {
        let to_undo = |record: &TransactionRecord| is_to_undo(&self.db, record);
        match which {
            BrewUndo::Operation(id) => {
                let id = *id;
                let record = self.db.transaction(id)?;
                let record = record.ok_or(Error::UnknownTransaction(id))?;
                if let Some(by) = record.reverted_by {
                    return Err(Error::AlreadyRolledBack { id, by });
                }
                if !counts(&record) {
                    return Err(match record.status {
                        TransactionStatus::Committed => Error::NotUndoable {
                            id,
                            action: record.action,
                        },
                        TransactionStatus::Failed => Error::NotCommitted {
                            id,
                            status: "failed",
                        },
                        TransactionStatus::Started => Error::NotCommitted {
                            id,
                            status: "never finished",
                        },
                    });
                }
                self.brew_undo(vec![record])
            }
            BrewUndo::Command(id) => {
                let record = self.db.transaction(*id)?;
                let record = record.ok_or(Error::UnknownTransaction(*id))?;
                let command = match record.batch {
                    Some(batch) => self.db.batch(batch)?,
                    None => vec![record],
                };
                let command: Vec<_> = command.into_iter().filter(to_undo).collect();
                match command.is_empty() {
                    true => self.brew_plan_undoing(&BrewUndo::Operation(*id)),
                    false => self.brew_undo(command),
                }
            }
            BrewUndo::Package(name) => {
                let mut history = self.db.history(u32::MAX)?.into_iter();
                match history.find(|r| r.package == *name && to_undo(r)) {
                    Some(record) => self.brew_undo(vec![record]),
                    None => Err(Error::NothingToRollBackFor(name.clone())),
                }
            }
            BrewUndo::Last => {
                if let Some(undoes) = self.brew_ended_late()? {
                    return Ok(BrewBack {
                        undoes,
                        finished: true,
                        ..BrewBack::default()
                    });
                }
                let mut history = self.db.history(u32::MAX)?;
                history.retain(to_undo);
                let Some(last) = history.first() else {
                    return Err(Error::NothingToRollBack);
                };
                let of = |r: &TransactionRecord| r.batch.map_or((0, r.id), |b| (1, b));
                let last = of(last);
                history.retain(|record| of(record) == last);
                self.brew_undo(history)
            }
        }
    }

    /// The last operation of the history, when it undid another one and was interrupted during
    /// the steps that come after the installation of a package.
    pub(crate) fn brew_cut_late(&self) -> Result<Option<i64>, Error> {
        if !self.brew_is_interrupted()? {
            return Ok(None);
        }
        let last = self.db.history(1)?.pop();
        let last = last.filter(|record| record.action.starts_with("brew-"));
        Ok(last.and_then(|record| record.reverts.map(|_| record.id)))
    }

    /// What was undone by a command that ended during those steps, if that was all of it: the
    /// history says so, but not whoever asks for the same again.
    fn brew_ended_late(&self) -> Result<Option<Vec<TransactionRecord>>, Error> {
        let Some(by) = self.brew_late.or(self.brew_cut_late()?) else {
            return Ok(None);
        };
        // Nothing was done since.
        let last = self.db.history(1)?.pop().filter(|last| last.id == by);
        let by = last.and_then(|record| record.reverts);
        let Some(record) = by.map(|id| self.db.transaction(id)).transpose()?.flatten() else {
            return Ok(None);
        };
        let mut command = match record.batch {
            Some(batch) => self.db.batch(batch)?,
            None => vec![record],
        };
        let left = command.iter().any(|record| is_to_undo(&self.db, record));
        command.retain(|record| record.reverted_by.is_some());
        Ok((!left).then_some(command))
    }

    /// Whether undoing this operation of the history, or with `all` those of its command, is
    /// about packages of Homebrew, and whether it is about FERRO's own.
    pub fn whose_operation(&self, id: i64, all: bool) -> Result<(bool, bool), Error> {
        let Some(record) = self.db.transaction(id)? else {
            return Ok((false, true));
        };
        let theirs = record.action.starts_with("brew-");
        let records = match record.batch.filter(|_| all) {
            Some(batch) => self.db.batch(batch)?,
            None => vec![record],
        };
        // Those that were undone already are not to keep the others from it.
        let of_homebrew = |record: &TransactionRecord| is_to_undo(&self.db, record);
        Ok((
            theirs || records.iter().any(of_homebrew),
            records.iter().any(is_undoable),
        ))
    }

    /// What undoing these operations comes to: each package is again what the first of them
    /// found, if it still is what the last of them left.
    fn brew_undo(&self, mut records: Vec<TransactionRecord>) -> Result<BrewBack, Error> {
        records.sort_by_key(|record| record.id);
        let place = self.brew_place()?;
        let history = self.db.history(u32::MAX)?;
        let mut todo = Todo::default();
        todo.undoes.whole = records.len() > 1;
        let found = |record: &TransactionRecord| before(&self.db, record.id);
        // By kind and name: what the first one found, and the last one.
        type Changes = BTreeMap<(bool, String), (Option<Before>, Vec<TransactionRecord>)>;
        let mut changes = Changes::new();
        for record in &records {
            let before = found(record);
            let application = match &before {
                Some(before) => before.application,
                None => place.prefix.installed(&record.package).is_none(),
            };
            let key = (application, record.package.clone());
            let change = changes.entry(key).or_insert_with(|| (before, Vec::new()));
            change.1.push(record.clone());
        }
        for ((application, name), (before, of)) in changes {
            let Some(end) = of.last() else { continue };
            let left = |now: Option<&str>, wanted: Option<String>, why: String| BackLeft {
                name: name.clone(),
                application,
                now: now.map(str::to_owned),
                wanted,
                why,
                asked: false,
            };
            let here = self.brew_state(&place, application, &name);
            let now = here.as_ref().map(|(state, _)| state.version.as_str());
            let before = match before {
                Some(before) if before.prefix != root_of(&place.prefix) => {
                    let why = format!(
                        "it was in {}, and FERRO uses {} now",
                        before.prefix,
                        place.prefix.root().display()
                    );
                    todo.alone.push(left(now, None, why));
                    continue;
                }
                Some(before) => before,
                None => {
                    let Some((state, version)) = here.as_ref().zip(replaced(&of[0])) else {
                        // Nothing says that it was not there before.
                        let why = "an older FERRO did it, and did not write what was there before";
                        todo.alone.push(left(now, None, why.to_owned()));
                        continue;
                    };
                    let was = BrewState {
                        version: version.to_owned(),
                        ..state.0.clone()
                    };
                    Before {
                        prefix: String::new(),
                        application,
                        asked: None,
                        was: Some(was),
                        undoing: false,
                        whole: false,
                    }
                }
            };
            let was = before.was.as_ref().map(|was| was.version.clone());
            if was.as_deref() == now {
                let cut = history
                    .iter()
                    .filter(|r| r.id > end.id && r.package == name);
                let cut = cut
                    .filter(|r| r.status != TransactionStatus::Committed)
                    .find(|r| found(r).is_some_and(|before| before.undoing));
                let ids = of.iter().map(|record| record.id);
                todo.settled
                    .extend(ids.map(|id| (id, cut.map(|cut| cut.id))));
                if cut.is_none() {
                    // Never changed, or put back by hand.
                    let why = match (&was, end.action.as_str()) {
                        _ if end.status != TransactionStatus::Committed => {
                            "that was interrupted before it changed anything"
                        }
                        (Some(was), "brew-install") if *was == end.version => {
                            "it was only installed again: there is nothing to go back to"
                        }
                        _ => "it is as it was before already",
                    };
                    todo.already.push(left(now, was, why.to_owned()));
                } else if !application {
                    // It was interrupted before it was held as it was.
                    todo.wanted.packages.insert(name.clone(), before.was);
                } else {
                    todo.wanted.applications.insert(name.clone(), before.was);
                }
                continue;
            }
            if now != left_by(end) {
                let why = match now {
                    Some(now) => format!("it changed since: {now} is installed now"),
                    None => "it changed since: it is not installed now".to_owned(),
                };
                todo.alone.push(left(now, was, why));
                continue;
            }
            if let Some((state, time)) = &here {
                // At the same version, but not the one that FERRO put there.
                let ours = last_put(&history, &name, &state.version);
                if time.is_some_and(|time| ours.is_some_and(|ours| time > ours)) {
                    let why = "another program installed it again since".to_owned();
                    todo.alone.push(left(now, was, why));
                    continue;
                }
                if state.explicit && before.asked == Some(false) && was.is_none() {
                    let why = "it came for others, and was asked for since".to_owned();
                    todo.alone.push(left(now, was, why));
                    continue;
                }
            }
            let mut was = before.was;
            if let (Some(was), Some((state, _))) = (&mut was, &here) {
                was.explicit |= state.explicit && before.asked == Some(false);
            }
            let ids = of.iter().map(|record| record.id).collect();
            let (wanted, undoes) = match application {
                true => (&mut todo.wanted.applications, &mut todo.undoes.applications),
                false => (&mut todo.wanted.packages, &mut todo.undoes.packages),
            };
            wanted.insert(name.clone(), was);
            undoes.insert(name.clone(), ids);
        }
        let mut back = self.brew_plan_back(todo)?;
        back.undoes = records;
        back.undoes.reverse();
        Ok(back)
    }

    /// A package as it is here, and when it was put there.
    fn brew_state(
        &self,
        place: &Place,
        application: bool,
        name: &str,
    ) -> Option<(BrewState, Option<i64>)> {
        if application {
            let here = caskroom::installed(&place.prefix, name)?;
            return Some((BrewState::of_application(&here)?, here.time));
        }
        let here = place.prefix.installed(name)?;
        Some((BrewState::of(&here), here.receipt.time()))
    }

    // ----- Planning ----------------------------------------------------------------------

    /// What it takes for the packages to be as `todo` wants them, without any network.
    pub(crate) fn brew_plan_back(&self, mut todo: Todo) -> Result<BrewBack, Error> {
        todo.undoes.goes_back = true;
        let place = self.brew_place()?;
        let index = match self.brew_known() {
            Ok(index) => index,
            // What comes back does without it.
            Err(error) => {
                tracing::warn!("{error}");
                None
            }
        };
        let today = today();
        let system = self.brew_system(&place, index.as_ref(), &today)?;
        let mut back = BrewBack {
            left: std::mem::take(&mut todo.alone),
            warnings: todo.said.clone(),
            ..BrewBack::default()
        };
        todo.alone.clone_from(&back.left);
        let mut here: BTreeMap<String, Installed> = BTreeMap::new();
        for package in place.prefix.all() {
            here.insert(package.keg.name.clone(), package);
        }

        // How each comes back, by itself.
        let mut ways: BTreeMap<String, Way> = BTreeMap::new();
        let mut going: Vec<String> = Vec::new();
        for (name, wanted) in &todo.wanted.packages {
            let now = here.get(name);
            let way = match (now, wanted) {
                (None, None) => continue,
                (Some(now), Some(wanted)) if now.keg.version == wanted.version => continue,
                // Its user holds it since.
                (Some(now), _) if now.pinned.is_some() => {
                    Err(held_since(name, now.pinned.as_deref()))
                }
                (Some(now), None) => self.brew_way_out(&place, now).map(|()| None),
                (now, Some(wanted)) => self
                    .brew_way_back(&place, index.as_ref(), &system, now, wanted, &todo.without)
                    .map(Some),
            };
            match way {
                Ok(Some(way)) => drop(ways.insert(name.clone(), way)),
                Ok(None) => going.push(name.clone()),
                Err(why) => back.left.push(left(name, now, wanted.as_ref(), why)),
            }
        }

        let (applications, gone) =
            self.casks_back(&place, index.as_ref(), &todo, &mut back.left)?;
        let stay = |token: &str| !gone.iter().any(|gone| gone == token);
        let used: Vec<(String, Vec<String>)> = Self::casks_in(&place.prefix)
            .into_iter()
            .filter(|cask| stay(&cask.token))
            .map(|cask| (cask.token, cask.dependencies))
            .collect();

        // What would then lack something, or be with what it was not made for, does not: until
        // the others do without it.
        let mut more = Plan::default();
        let mut taken: BTreeMap<String, Vec<Conflict>> = BTreeMap::new();
        for (name, way) in &ways {
            let linked = |wanted: &BrewState| wanted.linked;
            if let Way::Switch(version) = way
                && todo.wanted.packages[name].as_ref().is_some_and(linked)
            {
                let keg = place.prefix.keg(name, version);
                taken.insert(name.clone(), link::conflicts(&place.prefix, &keg)?);
            }
        }
        loop {
            // Brought for one that does not come after all: another one can need it too.
            todo.more.retain(|(_, by)| ways.contains_key(by));
            let brought =
                |step: &Step| todo.more.iter().any(|(name, _)| *name == step.formula.name);
            more.steps.retain(brought);
            let then = states(&place.prefix, &here, &ways, &going, &more);
            let moves = moves(&place.prefix, &ways);
            let gives = Gives {
                prefix: &place.prefix,
                wanted: &todo.wanted,
                moves: &moves,
                going: &going,
            };
            let blocked = || {
                let mut ways = ways.keys();
                ways.find_map(|name| {
                    let why = gives.not(taken.get(name)?)?;
                    Some((name.clone(), format!("its commands would go, as {why}")))
                })
            };
            let Some((name, why)) = self
                .brew_in_the_way(&place, &then, &here, (&ways, &going), &used)
                .or_else(blocked)
            else {
                // What those that come need, and that nothing brings.
                let lacking = then.iter().find_map(|(name, state)| {
                    let mut needs = state.needs.iter().filter(|_| state.moves);
                    let lacks = needs.find(|need| !then.contains_key(&need.name))?;
                    Some((name.clone(), lacks.name.clone()))
                });
                let Some((name, need)) = lacking else { break };
                // What is brought is brought for one of them.
                let name = match todo.more.iter().find(|(brought, _)| *brought == name) {
                    Some((_, by)) => by.clone(),
                    None => name,
                };
                let found = index
                    .as_ref()
                    .ok_or_else(|| "Homebrew's catalog is not here".to_owned());
                let found = found.and_then(|index| self.brew_brings(index, &system, &need, &todo));
                match found {
                    Ok(plan) => {
                        for mut step in plan.steps {
                            // Not at the version it had, but asked for as it was.
                            let wanted = todo.wanted.packages.get(&step.formula.name);
                            step.on_request =
                                wanted.is_some_and(|w| w.as_ref().is_some_and(|w| w.explicit));
                            let known = |s: &Step| s.formula.name == step.formula.name;
                            // One that comes back does at its own version.
                            let known = more.steps.iter().any(known)
                                || ways.contains_key(&step.formula.name);
                            if !known {
                                todo.more.push((step.formula.name.clone(), name.clone()));
                                more.steps.push(step);
                            }
                        }
                    }
                    Err(why) => {
                        let why = format!("it needs {need}, which is not here: {why}");
                        let wanted = todo.wanted.packages[&name].as_ref();
                        back.left.push(left(&name, here.get(&name), wanted, why));
                        ways.remove(&name);
                    }
                }
                continue;
            };
            let wanted = todo.wanted.packages[&name].as_ref();
            back.left.push(left(&name, here.get(&name), wanted, why));
            ways.remove(&name);
            going.retain(|gone| *gone != name);
        }
        for (name, by) in &todo.more {
            let step = more.steps.iter().find(|step| step.formula.name == *name);
            let version = step.map_or("", |step| &step.formula.version);
            back.warnings.push(format!(
                "{by} needs {name}, which is not here: {version} comes with it"
            ));
            if let Some(id) = todo.undoes.packages.get(by).and_then(|ids| ids.last()) {
                todo.undoes.parts.insert(name.clone(), *id);
            }
        }
        let then = states(&place.prefix, &here, &ways, &going, &more);
        back.warnings.extend(unsure(&then, &todo.wanted));

        // An application without a package, or another application, that it needs would not work.
        let mut applications = applications;
        loop {
            let coming: HashSet<&str> = applications
                .iter()
                .map(|step| step.cask.token.as_str())
                .collect();
            let is_here = |need: &String| {
                let need = caskroom::current_name(&place.prefix, need);
                coming.contains(need.as_str())
                    || (caskroom::installed(&place.prefix, &need).is_some()
                        && !gone.contains(&need))
            };
            let lacks = |step: &CaskStep| {
                let needs = &step.cask.depends_on;
                let package = needs
                    .formulas
                    .iter()
                    .find(|need| !then.contains_key(&place.prefix.current_name((*need).clone())));
                package
                    .or_else(|| needs.casks.iter().find(|need| !is_here(need)))
                    .cloned()
            };
            let lacking = applications.iter().map(lacks).enumerate();
            let Some((i, need)) = lacking.into_iter().find_map(|(i, need)| Some((i, need?))) else {
                break;
            };
            let step = applications.remove(i);
            back.left.push(BackLeft {
                why: format!("it needs {need}, which is not here"),
                name: step.cask.token,
                application: true,
                now: step.replaces,
                wanted: Some(step.cask.version),
                asked: false,
            });
        }

        casks_in_order(&mut applications);

        // What the others need comes first, and goes last.
        let names = in_order(then.keys(), &then);
        let cache = ferro_cache::ArtifactCache::new(self.paths.cache());
        let cached = |digest: Option<&str>| {
            let digest = digest.and_then(|digest| Sha256Hex::parse(digest).ok());
            self.config.cache.enabled && digest.is_some_and(|digest| cache.has(&digest))
        };
        let step = |name: &str, by: BackBy, then: Option<&str>| BackStep {
            name: name.to_owned(),
            application: false,
            from: match todo.wanted.packages.get(name) {
                Some(Some(wanted)) => wanted.from.clone(),
                _ => here.get(name).and_then(plan::other_tap),
            },
            now: here.get(name).map(|here| here.keg.version.clone()),
            then: then.map(str::to_owned),
            also: match (&by, here.get(name), todo.wanted.packages.get(name)) {
                (BackBy::Switching | BackBy::Installing { .. }, Some(here), Some(Some(wanted))) => {
                    marks(here, wanted)
                }
                _ => Vec::new(),
            },
            by,
            places: BTreeMap::new(),
        };
        let (mut switches, mut pours, mut removals) = (Vec::new(), Vec::new(), Vec::new());
        for name in &names {
            if let Some(Way::Switch(version)) = ways.get(name) {
                back.steps
                    .push(step(name, BackBy::Switching, Some(version)));
                let kept = self.brew_kept::<BrewFormula>(name, version);
                let warning = |kept: &Entry<_>| data_warning(&place, &kept.entry, here.get(name));
                back.warnings.extend(kept.as_ref().and_then(warning));
                switches.push(name.clone());
            }
        }
        for name in &names {
            if let Some(brought) = more.steps.iter().find(|s| s.formula.name == *name) {
                let bottle = brought.formula.bottle.as_ref();
                let by = BackBy::Installing {
                    cached: cached(bottle.map(|b| b.sha256.as_str())),
                    day: None,
                };
                let version = &brought.formula.version;
                back.steps.push(step(name, by, Some(version)));
                pours.push(brought.clone());
            }
            let Some(Way::Pour(formula, kept, old)) = ways.get(name) else {
                continue;
            };
            let bottle = formula.bottle.as_ref();
            let by = BackBy::Installing {
                cached: cached(bottle.map(|b| b.sha256.as_str())),
                day: old.then(|| kept.day()),
            };
            back.steps.push(step(name, by, Some(&formula.version)));
            if let Some(warning) = data_warning(&place, formula, here.get(name)) {
                back.warnings.push(warning);
            }
            if formula.last.is_some() {
                back.warnings.push(format!(
                    "{name} {} is the last one Homebrew compiled for Intel Macs: it gets no \
                     corrections any more",
                    formula.version
                ));
            }
            let wanted = todo.wanted.packages[name].as_ref();
            let linked = wanted.is_none_or(|wanted| wanted.linked);
            let (mut unlink, mut linking) = (Vec::new(), Linking::OptOnly);
            if linked {
                let (theirs, stays) =
                    self.brew_links(index.as_ref(), formula, &here, &todo, &going);
                match stays {
                    None => (unlink, linking) = (theirs, Linking::Full),
                    Some(other) => back.warnings.push(format!(
                        "{name} conflicts with {other}, which stays: its commands are not linked"
                    )),
                }
            }
            pours.push(Step {
                formula: (**formula).clone(),
                on_request: wanted.is_none_or(|wanted| wanted.explicit),
                replaces: here.get(name).map(|here| here.keg.version.clone()),
                linking,
                unlink,
                kept: Some(Kept {
                    needs: closure(name, &then),
                    ..kept.clone()
                }),
            });
        }
        for step in &applications {
            back.steps.push(BackStep {
                name: step.cask.token.clone(),
                application: true,
                from: step.file.as_ref().map(|file| file.tap.clone()),
                now: step.replaces.clone(),
                then: Some(step.cask.version.clone()),
                by: BackBy::Installing {
                    cached: cached(step.cask.sha256.as_deref()),
                    day: None,
                },
                also: Vec::new(),
                places: match &todo.wanted.applications[&step.cask.token] {
                    Some(wanted) => self.cask_elsewhere(&wanted.places)?,
                    None => BTreeMap::new(),
                },
            });
        }
        for token in &gone {
            let now = caskroom::installed(&place.prefix, token);
            back.steps.push(BackStep {
                name: token.clone(),
                application: true,
                from: now
                    .as_ref()
                    .and_then(|now| now.other_tap().map(str::to_owned)),
                now: now.and_then(|cask| cask.version),
                then: None,
                by: BackBy::Removing,
                also: Vec::new(),
                places: BTreeMap::new(),
            });
        }
        let now = states(
            &place.prefix,
            &here,
            &BTreeMap::new(),
            &[],
            &Plan::default(),
        );
        let order = in_order(now.keys(), &now);
        for name in order.iter().rev().filter(|name| going.contains(name)) {
            back.steps.push(step(name, BackBy::Removing, None));
            removals.push(name.clone());
        }
        // For a rollback, how a package is held is no reason to come back.
        let mut unlinked = Vec::new();
        let moves = moves(&place.prefix, &ways);
        for (name, wanted) in &todo.wanted.packages {
            let (Some(now), Some(wanted)) = (here.get(name), wanted) else {
                continue;
            };
            if now.keg.version != wanted.version {
                continue;
            }
            if now.pinned.is_some() && !wanted.pinned {
                back.warnings
                    .push(format!("{name} was pinned since, and stays pinned"));
            }
            let mut to = marks(now, wanted);
            if to.contains(&LINKED) {
                let gives = Gives {
                    prefix: &place.prefix,
                    wanted: &todo.wanted,
                    moves: &moves,
                    going: &going,
                };
                if let Some(why) = gives.not(&link::conflicts(&place.prefix, &now.keg)?) {
                    let why = format!("not linked, as {why}");
                    back.left.push(left(name, Some(now), Some(wanted), why));
                    to.retain(|to| *to != LINKED);
                    unlinked.push(name.clone());
                }
            }
            if !to.is_empty() {
                let by = BackBy::Marking { to };
                back.steps.push(step(name, by, Some(&wanted.version)));
            }
        }
        for (token, wanted) in &todo.wanted.applications {
            let now = caskroom::installed(&place.prefix, token);
            let (Some(now), Some(wanted)) = (now, wanted) else {
                continue;
            };
            if now.version.as_ref() != Some(&wanted.version) {
                continue;
            }
            if now.pinned.is_some() && !wanted.pinned {
                back.warnings
                    .push(format!("{token} was pinned since, and stays pinned"));
            }
            let to = marks_of_application(&now, wanted);
            if !to.is_empty() {
                back.steps.push(BackStep {
                    name: token.clone(),
                    application: true,
                    from: now.other_tap().map(str::to_owned),
                    now: now.version.clone(),
                    then: now.version,
                    by: BackBy::Marking { to },
                    also: Vec::new(),
                    places: BTreeMap::new(),
                });
            }
        }
        for name in unlinked {
            if let Some(Some(wanted)) = todo.wanted.packages.get_mut(&name) {
                wanted.linked = false;
            }
        }
        let changing = back.steps.iter().filter(|step| !step.application);
        let changing: Vec<&String> = changing.map(|step| &step.name).collect();
        // What they need too, as Homebrew does: it would remove it at the same moment.
        todo.held = in_order(changing.iter().copied(), &then);
        todo.held.extend(removals.iter().cloned());
        let unlink = pours.iter().flat_map(|step: &Step| step.unlink.iter());
        todo.held.extend(unlink.cloned());
        if !todo.services.is_empty() {
            let running = self.brew_services()?.into_iter();
            let running = running.filter(|service| matches!(service.state, State::Running { .. }));
            let running: HashSet<String> = running.map(|service| service.name).collect();
            let services = todo.services.iter();
            let services = services.filter(|name| !running.contains(*name));
            let services = services.filter(|name| then.contains_key(*name));
            back.services = services.cloned().collect();
        }
        let pinned = |wanted: &BTreeMap<String, Option<BrewState>>| {
            let pinned = wanted.values().flatten().filter(|wanted| wanted.pinned);
            pinned
                .map(|wanted| (wanted.name.clone(), wanted.version.clone()))
                .collect()
        };
        todo.undoes.pinned = pinned(&todo.wanted.packages);
        todo.undoes.pinned_applications = pinned(&todo.wanted.applications);
        todo.switches = switches;
        todo.pours.steps = pours;
        todo.removals = removals;
        todo.applications = applications;
        todo.gone = gone;
        if back.is_empty() {
            back.left.extend(todo.already.iter().cloned());
            let cut = |(_, cut): &(i64, Option<i64>)| cut.is_some();
            let nothing = back.left.is_empty() && !todo.settled.is_empty();
            back.finished = nothing && todo.settled.iter().all(cut);
        }
        back.todo = todo;
        Ok(back)
    }

    /// Why an installed package cannot be removed, if it cannot.
    fn brew_way_out(&self, place: &Place, here: &Installed) -> Result<(), String> {
        if !plan::is_published(here) {
            let name = here.full_name();
            return Err(format!(
                "{}, and could not come back: `ferro uninstall {name}` removes it",
                plan::why_other(here)
            ));
        }
        match survey::root_has(&place.as_homebrew(), here) {
            Some(why) => Err(why.to_string()),
            None => Ok(()),
        }
    }

    /// How a package comes back to a version, or why it cannot.
    fn brew_way_back(
        &self,
        place: &Place,
        index: Option<&Index>,
        system: &plan::System<'_>,
        here: Option<&Installed>,
        wanted: &BrewState,
        without: &BTreeMap<(String, String), String>,
    ) -> Result<Way, String> {
        let BrewState { name, version, .. } = wanted;
        if let Some(here) = here {
            let same = plan::other_tap(here).is_some() && plan::other_tap(here) == wanted.from;
            if !plan::is_published(here) && !same {
                return Err(plan::why_other(here));
            }
            if let Some(why) = survey::root_has(&place.as_homebrew(), here) {
                return Err(why.to_string());
            }
            if here.others.contains(version) {
                let keg = place.prefix.keg(name, version);
                if let Some(why) = self.keg_refusal(&keg) {
                    return Err(why);
                }
                if let Some(kept) = self.brew_kept::<BrewFormula>(name, version) {
                    reads_its_data(place, &kept.entry)?;
                }
                return Ok(Way::Switch(version.clone()));
            }
        }
        if let Some(from) = &wanted.from {
            return Err(match from.as_str() {
                "file" => "it was installed from a file, which FERRO does not have".to_owned(),
                "HEAD" => "it was compiled from its development version".to_owned(),
                tap => {
                    if let Some(why) = without.get(&(name.clone(), version.clone())) {
                        return Err(why.clone());
                    }
                    let (formula, kept) = self.brew_tap_again(index, system, tap, wanted)?;
                    return Ok(Way::Pour(Box::new(formula), kept, false));
                }
            });
        }
        if let Some(why) = without.get(&(name.clone(), version.clone())) {
            return Err(why.clone());
        }
        // Not what was last compiled for Intel Macs, but where it was here: a snapshot can be
        // that of another machine.
        let current = index.and_then(|index| index.get(name).ok().flatten());
        let (formula, kept, old) = match self.brew_kept_formula(index, name, version) {
            Some(kept) => {
                let old = current.as_ref().is_none_or(|now| now.version != *version);
                let of = Kept {
                    made: kept.made,
                    homebrew_version: kept.homebrew_version,
                    needs: Vec::new(),
                    theirs: None,
                };
                (kept.entry, of, old)
            }
            None => match (current, index) {
                (Some(now), Some(index)) if now.version == *version => {
                    let of = Kept {
                        made: index.generated_at(),
                        homebrew_version: index.homebrew_version().to_owned(),
                        needs: Vec::new(),
                        theirs: None,
                    };
                    (now, of, false)
                }
                (now, _) => return Err(nothing_kept(version, now.map(|now| now.version))),
            },
        };
        if let Some(refusal) = plan::unfit(&formula, system) {
            return Err(match refusal {
                BrewError::Unavailable { reason, .. } => reason,
                other => other.to_string(),
            });
        }
        let asked = Asked {
            others: &self.brew_other_names(&self.policies(), name, false),
            last_intel: formula.last.is_some(),
            attested: true,
            ..Asked::brewed(name, version, !wanted.explicit)
        };
        if let Some(why) = self.brew_refusal(asked) {
            return Err(why);
        }
        reads_its_data(place, &formula)?;
        Ok(Way::Pour(Box::new(formula), kept, old))
    }

    /// What brings `need`, which is not here, as it is published today: only if nothing of
    /// what is here changes for it.
    fn brew_brings(
        &self,
        index: &Index,
        system: &plan::System<'_>,
        need: &str,
        todo: &Todo,
    ) -> Result<Plan, String> {
        if let Ok(Lookup::Renamed { formula, .. }) = index.resolve(need) {
            return Err(format!("Homebrew calls it {} now", formula.name));
        }
        let planned = Planner::new(index, system)
            .and_then(|planner| planner.plan(&[need.to_owned()], Mode::Install));
        let plan = planned.map_err(|error| error.to_string())?;
        let plan = self.brew_allowed(plan).map_err(|error| error.to_string())?;
        if let Some(other) = plan.steps.iter().find(|step| step.replaces.is_some()) {
            let name = &other.formula.name;
            return Err(format!("{name} would have to be upgraded for it"));
        }
        for Step { formula, .. } in &plan.steps {
            if todo.out.contains(&formula.name) {
                return Err(format!("{} is left out, as asked", formula.name));
            }
            let file = (formula.name.clone(), formula.version.clone());
            if let Some(why) = todo.without.get(&file) {
                return Err(why.clone());
            }
        }
        // Otherwise it would be looked for again and again.
        match plan.steps.iter().any(|step| step.formula.name == need) {
            true if plan.renames.is_empty() => Ok(plan),
            _ => Err("Homebrew has another one in its place now".to_owned()),
        }
    }

    /// The first package whose change would harm one that stays, and why.
    fn brew_in_the_way(
        &self,
        place: &Place,
        then: &BTreeMap<String, Then>,
        here: &BTreeMap<String, Installed>,
        (ways, going): (&BTreeMap<String, Way>, &[String]),
        used: &[(String, Vec<String>)],
    ) -> Option<(String, String)> {
        for name in going {
            let needs = |state: &Then| state.needs.iter().any(|need| need.name == *name);
            let by = then.iter().find(|(_, state)| needs(state));
            let by = by.map(|(by, _)| by).or_else(|| {
                let mut used = used.iter();
                let uses = |needs: &[String]| {
                    let mut needs = needs.iter();
                    needs.any(|need| place.prefix.current_name(need.clone()) == *name)
                };
                used.find(|(_, needs)| uses(needs)).map(|(by, _)| by)
            });
            if let Some(by) = by {
                return Some((name.clone(), format!("{by} needs it, and stays")));
            }
        }
        // A program goes on with a newer library more often than with an older one.
        for name in ways.keys() {
            let library = &then[name];
            for (by, program) in then.iter().filter(|(_, program)| !program.moves) {
                let need = program.needs.iter().find(|need| need.name == *name);
                let Some(need) = need else { continue };
                let older = version::compare(&library.version, &need.version).is_lt();
                let same = need.compatibility != 0 && need.compatibility == library.compatibility;
                if here.contains_key(name) && !need.version.is_empty() && older && !same {
                    let with = &need.version;
                    let why = format!("{by}, which stays, was put in place with its {with}");
                    return Some((name.clone(), why));
                }
            }
        }
        None
    }

    /// The applications that come back, and those that go.
    fn casks_back(
        &self,
        place: &Place,
        index: Option<&Index>,
        todo: &Todo,
        aside: &mut Vec<BackLeft>,
    ) -> Result<(Vec<CaskStep>, Vec<String>), Error> {
        let (mut steps, mut gone) = (Vec::new(), Vec::new());
        let stays = |token: &str, here: Option<&Cask>, wanted: Option<&BrewState>, why| BackLeft {
            name: token.to_owned(),
            application: true,
            now: here.and_then(|here| here.version.clone()),
            wanted: wanted.map(|wanted| wanted.version.clone()),
            why,
            asked: false,
        };
        for (token, wanted) in &todo.wanted.applications {
            let Some(here) = caskroom::installed(&place.prefix, token) else {
                continue;
            };
            if wanted.is_some() {
                continue;
            }
            let can = match here.is_published() {
                _ if here.pinned.is_some() => Err(held_since(token, here.pinned.as_deref())),
                true => self
                    .cask_can_go(token, &CaskOptions::default())
                    .map_err(|error| error.to_string()),
                false => Err("Homebrew does not publish it, and it could not come back".to_owned()),
            };
            match can {
                Ok(()) => gone.push(token.clone()),
                Err(why) => aside.push(stays(token, Some(&here), None, why)),
            }
        }
        // One that another application needs stays with it.
        while let Err(error) = self.cask_removal(&gone, false) {
            let Error::BrewNeeded { name, needed_by } = error else {
                return Err(error);
            };
            let now = caskroom::installed(&place.prefix, &name).and_then(|here| here.version);
            gone.retain(|gone| *gone != name);
            aside.push(BackLeft {
                application: true,
                now,
                wanted: None,
                why: format!("{} needs it, and stays", needed_by.join(", ")),
                name,
                asked: false,
            });
        }
        let going = gone
            .iter()
            .filter_map(|token| caskroom::installed(&place.prefix, token));
        let going: Vec<Cask> = going.collect();
        for (token, wanted) in &todo.wanted.applications {
            let Some(wanted) = wanted else { continue };
            let here = caskroom::installed(&place.prefix, token);
            let here = here.as_ref();
            if here.is_some_and(|here| here.version.as_ref() == Some(&wanted.version)) {
                continue;
            }
            // Its user holds it since.
            let pinned = here.and_then(|here| here.pinned.as_deref());
            let step = match pinned {
                Some(_) => Err(held_since(token, pinned)),
                None => self.cask_back(place, index, here, wanted, (&todo.without, &going)),
            };
            match step {
                Ok(step) => steps.push(step),
                Err(why) => aside.push(stays(token, here, Some(wanted), why)),
            }
        }
        Ok((steps, gone))
    }

    /// What puts an application back at a version, or why nothing does.
    fn cask_back(
        &self,
        place: &Place,
        index: Option<&Index>,
        here: Option<&Cask>,
        wanted: &BrewState,
        (without, going): (&BTreeMap<(String, String), String>, &[Cask]),
    ) -> Result<CaskStep, String> {
        let BrewState { name, version, .. } = wanted;
        let tap = (wanted.from.as_deref()).filter(|from| !matches!(*from, "file" | "HEAD"));
        let same = tap.is_some() && here.is_some_and(|here| here.other_tap() == tap);
        if here.is_some_and(|here| !here.is_published() && !same)
            || (wanted.from.is_some() && tap.is_none())
        {
            return Err("Homebrew does not publish it".to_owned());
        }
        if let Some(why) = without.get(&(name.clone(), version.clone())) {
            return Err(why.clone());
        }
        let current = index.and_then(|index| index.cask(name).ok().flatten());
        let theirs = tap.map(|tap| self.brew_tap_cask_again(tap, wanted));
        let (theirs, file) = theirs.transpose()?.unzip();
        let made = index.map(|index| index.homebrew_version().to_owned());
        let kept = theirs
            .is_none()
            .then(|| self.brew_kept::<CaskEntry>(name, version));
        let (entry, homebrew_version) = match kept.flatten() {
            _ if let Some(cask) = theirs => (cask, made.unwrap_or_default()),
            Some(kept) => (kept.entry, kept.homebrew_version),
            None => match (current, index) {
                (Some(now), Some(index)) if now.version == *version => {
                    (now, index.homebrew_version().to_owned())
                }
                (now, _) => return Err(nothing_kept(version, now.map(|now| now.version))),
            },
        };
        let of_today = index.and_then(|index| index.cask(name).ok().flatten());
        if entry.auto_updates
            && file.is_none()
            && of_today.is_none_or(|now| now.version != *version)
        {
            return Err("it updates itself, and would leave this version at once".to_owned());
        }
        if !has_digest(&entry) {
            return Err(
                "its vendor gives no digest, and nothing tells that its file is still this version"
                    .to_owned(),
            );
        }
        for other in &entry.conflicts {
            let going = going.iter().any(|going| going.token == *other);
            if !going && caskroom::installed(&place.prefix, other).is_some() {
                return Err(format!("it cannot be there together with {other}"));
            }
        }
        let step = CaskStep {
            cask: CaskEntry {
                disabled: None,
                ..entry
            },
            replaces: here.and_then(|here| here.version.clone()),
            former: None,
            on_request: wanted.explicit,
            kept: Some(homebrew_version),
            file,
            // One that has something to accept is refused below.
            consent: None,
        };
        let options = options(Some(wanted));
        self.cask_fits(place, step, options, going)
            .map_err(|error| match error {
                Error::Homebrew(error) => match *error {
                    BrewError::Unavailable { reason, .. } => reason,
                    error => error.to_string(),
                },
                error => error.to_string(),
            })
    }

    /// The same plan, without those whose file could not be had: see [`Error::BrewNotHad`].
    pub fn brew_plan_without(
        &self,
        back: &BrewBack,
        missing: &[(String, String)],
    ) -> Result<BrewBack, Error> {
        let mut todo = back.todo.to_plan();
        for (name, why) in missing {
            let mut steps = back.steps.iter().filter(|step| step.name == *name);
            let version = steps.find_map(|step| step.then.clone()).unwrap_or_default();
            todo.without.insert((name.clone(), version), why.clone());
        }
        self.brew_plan_rest(back, todo)
    }

    /// The same plan, but for these packages and applications, which stay as they are, and
    /// for what needs one of them that is not here.
    pub fn brew_leave_out(&self, back: &BrewBack, names: &[String]) -> Result<BrewBack, Error> {
        if names.is_empty() || back.finished {
            return Ok(back.clone());
        }
        let mut todo = back.todo.to_plan();
        let place = self.brew_place()?;
        for name in names {
            let name = name.strip_prefix("homebrew/").unwrap_or(name);
            let package = todo.wanted.packages.remove(name);
            let application = todo.wanted.applications.remove(name);
            let part = back.steps.iter().any(|step| step.name == *name)
                || back.left.iter().any(|left| left.name == *name)
                || back.undoes.iter().any(|record| record.package == *name);
            if package.is_none() && application.is_none() && !part {
                let why = format!("`{name}` is not one of Homebrew's packages that this is about");
                return Err(BrewError::Refused(why).into());
            }
            todo.out.insert(name.to_owned());
            todo.services.retain(|service| service != name);
            for left in todo.alone.iter_mut().chain(&mut todo.already) {
                left.asked |= left.name == *name;
            }
            for (application, wanted) in [(false, package), (true, application)] {
                let Some(wanted) = wanted else { continue };
                let step = |step: &&BackStep| step.name == *name && step.application == application;
                let stays =
                    |left: &&BackLeft| left.name == *name && left.application == application;
                if back.steps.iter().any(|s| step(&s)) || back.left.iter().any(|l| stays(&l)) {
                    let here = self.brew_state(&place, application, name);
                    todo.alone.push(BackLeft {
                        name: name.to_owned(),
                        application,
                        now: here.map(|(state, _)| state.version),
                        wanted: wanted.map(|wanted| wanted.version),
                        why: "it is left out, as asked".to_owned(),
                        asked: true,
                    });
                }
            }
        }
        self.brew_plan_rest(back, todo)
    }

    /// Plans what is left of `back` to do.
    fn brew_plan_rest(&self, back: &BrewBack, todo: Todo) -> Result<BrewBack, Error> {
        let mut again = self.brew_plan_back(todo)?;
        again.undoes.clone_from(&back.undoes);
        if again.is_empty() && !back.is_empty() {
            again.further = self.brew_further(&back.undoes, None)?;
        }
        Ok(again)
    }

    // ----- Coming back -------------------------------------------------------------------

    /// Does what `back` says, unless something changed since it was planned. Nothing does as
    /// long as all the files are not there: those that cannot be had are
    /// [`Error::BrewNotHad`].
    pub fn brew_go_back(
        &mut self,
        back: &BrewBack,
        progress: &mut dyn Progress,
    ) -> Result<BrewBackDone, Error> {
        let of = back.steps.len();
        self.go_on(0, of)?;
        if back.is_empty() && !back.finished {
            return Ok(BrewBackDone::default());
        }
        self.lock()?;
        let place = self.brew_place()?;
        let prefix = place.prefix.clone();
        let alone = self.brew_alone(&place)?;
        prefix.prepare()?;
        self.brew_recover(&place)?;
        if let Some((_, tasks)) = unfinished::left(&prefix) {
            let name = tasks.first().map(|task| task.name.clone());
            return Err(BrewError::Busy(name.unwrap_or_default()).into());
        }
        let locks = survey::locked(&prefix, &back.todo.held)?;
        // The policies too are looked at again.
        self.policy_usable()?;
        let now = self.brew_plan_back(back.todo.to_plan())?;
        if !now.is_as(back) {
            let what = "what is installed, or allowed, has changed meanwhile: run it again";
            return Err(BrewError::Refused(what.to_owned()).into());
        }
        let mut todo = now.todo;
        if back.finished {
            self.brew_close(&todo)?;
            return Ok(BrewBackDone::default());
        }

        let index = self.brew_catalog(&todo.pours)?;
        let (staged, failed) = self.brew_stage_all(&place, &todo.pours, true, progress)?;
        let name = |i: usize| todo.pours.steps[i].formula.name.clone();
        let failed = failed.into_iter().map(|(i, error)| (name(i), error));
        let mut failed: Vec<(String, Error)> = failed.collect();
        let mut fetched: Vec<Fetched> = Vec::new();
        for step in &todo.applications {
            self.go_on(0, of)?;
            match self.cask_fetch(&step.cask, step.file.as_ref(), progress) {
                Ok(file) => fetched.push(file),
                Err(error) => failed.push((step.cask.token.clone(), error)),
            }
        }
        self.go_on(0, of)?;
        let network = |error: &Error| match error {
            Error::Download(DownloadError::Io { .. } | DownloadError::Setup(_)) => false,
            error => matches!(error, Error::Download(_)) || is_gone(error),
        };
        if let Some((name, error)) = failed.iter().find(|(_, error)| !network(error)) {
            return Err(Error::BrewUnchanged(format!("{name}: {error}")));
        }
        // The others would do without a package only because the network is down.
        let gone = failed.iter().all(|(_, error)| is_gone(error));
        let missing = failed.into_iter().map(|(name, e)| (name, e.to_string()));
        let mut missing: Vec<(String, String)> = missing.collect();
        if missing.is_empty() {
            missing = no_place(&prefix, &mut todo, &staged)?;
        }
        if !missing.is_empty() {
            return Err(Error::BrewNotHad { missing, gone });
        }
        pour::flush(&staged).map_err(|error| Error::BrewUnchanged(error.to_string()))?;
        self.brew_keep_steps(index.as_ref(), &todo.pours);

        let mut did = BrewBackDone::default();
        let changed =
            self.brew_come_back(&place, &todo, staged, index.as_ref(), &mut did, progress);
        drop(locks);
        drop(alone);
        let changed =
            changed.and_then(|()| self.casks_come_back(&todo, fetched, &mut did, progress));
        let changed = changed.and_then(|()| self.brew_let_go(&place, back, &todo, &mut did));
        // Whatever happened: those that came back are held as they were.
        let held = self.brew_hold(&place, &todo, &mut did);
        let stayed = |step: &&BackStep| {
            let mut left = did.left.iter();
            step.application || !left.any(|left| left.name == step.name)
        };
        did.done = back.steps.iter().filter(stayed).cloned().collect();
        if !self.brew_adopted()? {
            self.brew_adopt()?;
        }
        if let Some(index) = &index {
            self.brew_keep_all(index);
        }
        if changed.is_ok() && held.is_ok() {
            self.brew_close(&todo)?;
        }
        self.brew_sweep(&place);
        if let Err(error) = self.trim_cache() {
            tracing::warn!("the cache could not be trimmed: {error}");
        }
        // What stopped it is what there is to know, and what was done by then.
        changed.and(held).map_err(|error| {
            for (name, note) in &did.notes {
                tracing::warn!("{name}: {note}");
            }
            match error {
                Error::Stopped { .. } => error,
                error => partly(std::mem::take(&mut did.went), "as before", error),
            }
        })?;
        Ok(did)
    }

    /// Closes the operations whose packages were as before without any change.
    fn brew_close(&self, todo: &Todo) -> Result<(), Error> {
        let undoes = todo.undoes.packages.values();
        let undoes = undoes.chain(todo.undoes.applications.values()).flatten();
        let mut undone = None;
        for id in undoes {
            undone = undone.or(self.db.transaction(*id)?.and_then(|r| r.reverted_by));
        }
        for (id, cut) in &todo.settled {
            if let Some(by) = cut.or(undone) {
                self.db.mark_settled(*id, by)?;
            }
        }
        Ok(())
    }

    /// Changes the versions, and puts in place what is missing. A failure stops there: those
    /// before it are as they are to be, and the others as they were.
    fn brew_come_back(
        &mut self,
        place: &Place,
        todo: &Todo,
        staged: Vec<Staged>,
        index: Option<&Index>,
        did: &mut BrewBackDone,
        progress: &mut dyn Progress,
    ) -> Result<(), Error> {
        let prefix = &place.prefix;
        let of = todo.switches.len() + todo.pours.steps.len();
        for name in &todo.switches {
            self.go_on(did.went.len(), of)?;
            let (Some(here), Some(Some(wanted))) =
                (prefix.installed(name), todo.wanted.packages.get(name))
            else {
                continue;
            };
            let undone = todo.undoes.packages.get(name);
            let before = Before::of(prefix, name).undoing(undone.is_some());
            let before = before.whole(todo.undoes.whole);
            let id = self.brew_begin("brew-switch", (name, &wanted.version), &before)?;
            let mut switched = pour::switch(prefix, name, &wanted.version);
            if let Err(BrewError::Occupied { .. }) = switched {
                // One that goes away further on may be in its place: it is linked at the end.
                switched = pour::relink(prefix, &here.keg, false, &[], false)
                    .and_then(|()| pour::switch(prefix, name, &wanted.version));
            }
            if let Err(error) = switched {
                let failed = TransactionStatus::Failed;
                self.db.finish(id, failed, Some(&error.to_string()))?;
                return Err(error.into());
            }
            // Before the history says that it is undone. What another one has the place of
            // comes at the end.
            if let Some(now) = prefix.installed(name)
                && let Err(error) = brew_mark(prefix, now, wanted)
            {
                tracing::debug!("{name}: {error}");
            }
            let from = format!("from {}", here.keg.version);
            self.brew_done(id, Some(&from), undone)?;
            self.brew_look_again(prefix, name);
            did.went.push(format!("{name} {}", wanted.version));
        }
        let mut put = Vec::new();
        let staged = (staged, false);
        let result =
            self.brew_put_all(place, &todo.pours, staged, &todo.undoes, &mut put, progress);
        for package in put {
            did.went
                .push(format!("{} {}", package.name, package.version));
            let notes = package.notes.into_iter();
            did.notes
                .extend(notes.map(|note| (package.name.clone(), note)));
        }
        for name in &todo.switches {
            let Some(here) = prefix.installed(name) else {
                continue;
            };
            if let Some((service, _)) = self.brew_service_of(place, index, &here.keg)? {
                let notes = self.brew_goes_on(prefix, &service, &here.keg, || {});
                let notes = notes.into_iter().map(|note| (name.clone(), note));
                did.notes.extend(notes);
            }
        }
        match result {
            Err(Error::Stopped { done: put, .. }) => Err(Error::Stopped {
                done: todo.switches.len() + put,
                of,
            }),
            result => result,
        }
    }

    fn casks_come_back(
        &mut self,
        todo: &Todo,
        fetched: Vec<Fetched>,
        did: &mut BrewBackDone,
        progress: &mut dyn Progress,
    ) -> Result<(), Error> {
        let usual = CaskOptions::default();
        // One that goes may have the place of one that comes. Those that one still here needs
        // wait for it to change.
        let mut first = match todo.applications.is_empty() {
            true => Vec::new(),
            false => todo.gone.clone(),
        };
        while let Err(Error::BrewNeeded { name, .. }) = self.cask_removal(&first, false) {
            first.retain(|gone| *gone != name);
        }
        let after = todo.gone.iter().filter(|gone| !first.contains(gone));
        let after: Vec<String> = after.cloned().collect();
        let how = (false, false);
        if !first.is_empty() {
            let gone = self.cask_uninstall_with(&first, how, &usual, &todo.undoes);
            did.casks(gone, " (removed)")?;
        }
        for (step, file) in todo.applications.iter().zip(fetched) {
            let wanted = todo.wanted.applications.get(&step.cask.token);
            let options = options(wanted.and_then(Option::as_ref));
            let plan = CaskPlan {
                steps: vec![step.clone()],
                ..CaskPlan::default()
            };
            let files = vec![file];
            let put = self.cask_install_with(&plan, &options, files, &todo.undoes, progress);
            did.casks(put, "")?;
        }
        if !after.is_empty() {
            let gone = self.cask_uninstall_with(&after, how, &usual, &todo.undoes);
            did.casks(gone, " (removed)")?;
        }
        Ok(())
    }

    /// Removes what is to go, once nothing needs it any more. Homebrew may have worked since
    /// the locks were let go for the applications.
    fn brew_let_go(
        &mut self,
        place: &Place,
        back: &BrewBack,
        todo: &Todo,
        did: &mut BrewBackDone,
    ) -> Result<(), Error> {
        if todo.removals.is_empty() {
            return Ok(());
        }
        let _alone = self.brew_settle(place)?;
        let _locks = survey::locked(&place.prefix, &todo.removals)?;
        let mut going: Vec<(String, Installed)> = Vec::new();
        for name in &todo.removals {
            let Some(here) = place.prefix.installed(name) else {
                continue;
            };
            let planned = back
                .steps
                .iter()
                .find(|s| !s.application && s.name == *name);
            let same = planned.and_then(|step| step.now.as_ref()) == Some(&here.keg.version);
            if same && here.pinned.is_none() {
                going.push((name.clone(), here));
            } else {
                let why = "it changed meanwhile".to_owned();
                did.left.push(left(name, Some(&here), None, why));
            }
        }
        loop {
            let names: Vec<String> = going.iter().map(|(name, _)| name.clone()).collect();
            let Err(error) = self.brew_removal(&names, false) else {
                break;
            };
            let Error::BrewNeeded { name, needed_by } = error else {
                return Err(error);
            };
            let why = format!("{} needs it, and stays", needed_by.join(", "));
            let here = going.iter().find(|(gone, _)| *gone == name);
            let here = here.map(|(_, here)| here);
            did.left.push(left(&name, here, None, why));
            going.retain(|(gone, _)| *gone != name);
        }
        let index = self.brew_known().ok().flatten();
        for (done, (name, here)) in going.iter().enumerate() {
            self.go_on(done, going.len())?;
            self.brew_remove(place, here, index.as_ref(), &todo.undoes)?;
            did.went
                .push(format!("{name} {} (removed)", here.keg.version));
        }
        Ok(())
    }

    /// Asked for, linked and pinned as they were: once those that had their place are gone.
    fn brew_hold(
        &mut self,
        place: &Place,
        todo: &Todo,
        did: &mut BrewBackDone,
    ) -> Result<(), Error> {
        let prefix = &place.prefix;
        let mut held: Vec<(Installed, &BrewState)> = Vec::new();
        for wanted in todo.wanted.packages.values().flatten() {
            let here = prefix.installed(&wanted.name);
            let there = |here: &Installed| here.keg.version == wanted.version;
            held.extend(here.filter(there).map(|here| (here, wanted)));
        }
        held.retain(|(here, wanted)| !marks(here, wanted).is_empty());
        let mut applications: Vec<(Cask, &BrewState)> = Vec::new();
        for wanted in todo.wanted.applications.values().flatten() {
            let here = caskroom::installed(prefix, &wanted.name);
            let there = |here: &Cask| here.version.as_ref() == Some(&wanted.version);
            applications.extend(here.filter(there).map(|here| (here, wanted)));
        }
        applications.retain(|(here, wanted)| !marks_of_application(here, wanted).is_empty());
        if held.is_empty() && applications.is_empty() {
            return Ok(());
        }
        let _alone = self.brew_settle(place)?;
        let tokens: Vec<String> = applications.iter().map(|(c, _)| c.token.clone()).collect();
        let _rooms = survey::casks_locked(prefix, &tokens)?;
        for (here, wanted) in applications {
            if let Err(error) = brew_mark_application(prefix, &here, wanted) {
                did.notes.push((wanted.name.clone(), error.to_string()));
            }
        }
        let names: Vec<String> = held.iter().map(|(here, _)| here.keg.name.clone()).collect();
        let _locks = survey::locked(prefix, &names)?;
        // Those that give their place first.
        held.sort_by_key(|(_, wanted)| wanted.linked);
        for (here, wanted) in held {
            if let Err(error) = brew_mark(prefix, here, wanted) {
                did.notes.push((wanted.name.clone(), error.to_string()));
            }
        }
        Ok(())
    }

    /// Whether the commands of a package that is put in place are linked, and those that give
    /// it their place: what goes, and what is not to be linked.
    fn brew_links(
        &self,
        index: Option<&Index>,
        formula: &BrewFormula,
        here: &BTreeMap<String, Installed>,
        todo: &Todo,
        going: &[String],
    ) -> (Vec<String>, Option<String>) {
        let name = &formula.name;
        let (mut unlink, mut stays) = (Vec::new(), None);
        let has = |conflicts: &[(String, String)], name: &str| {
            conflicts.iter().any(|(other, _)| other == name)
        };
        fn family(name: &str) -> &str {
            name.split('@').next().unwrap_or(name)
        }
        for (other, _) in here.iter().filter(|(_, there)| there.linked) {
            let theirs = || index.and_then(|index| index.get(other).ok().flatten());
            let conflict = other != name
                && (has(&formula.conflicts, other)
                    || theirs().is_some_and(|theirs| has(&theirs.conflicts, name)));
            // Versions of the same one are often linked together, and as often not.
            let sibling = other != name && family(other) == family(name);
            let wanted = todo.wanted.packages.get(other).and_then(Option::as_ref);
            let gives_way = going.contains(other) || wanted.is_some_and(|wanted| !wanted.linked);
            if gives_way && (conflict || sibling) {
                unlink.push(other.clone());
            } else if conflict {
                stays = Some(other.clone());
            }
        }
        (unlink, stays)
    }
}

/// Holds a package as it was: asked for, linked, pinned, or not.
fn brew_mark(prefix: &Prefix, mut here: Installed, wanted: &BrewState) -> Result<(), BrewError> {
    if here.receipt.on_request() != wanted.explicit {
        here.receipt.set_on_request(wanted.explicit);
        here.receipt.write(&here.keg.path)?;
    }
    // Never the contrary: a pin that was put since is meant.
    if wanted.pinned && here.pinned.as_ref() != Some(&here.keg.version) {
        pour::pin(prefix, &here.keg, true)?;
    }
    if here.linked != wanted.linked {
        pour::relink(prefix, &here.keg, wanted.linked, &[], false)?;
    }
    Ok(())
}

/// The same for an application.
fn brew_mark_application(
    prefix: &Prefix,
    here: &Cask,
    wanted: &BrewState,
) -> Result<(), BrewError> {
    if here.on_request != wanted.explicit {
        caskroom::ask_for(prefix, &here.token, wanted.explicit)?;
    }
    if wanted.pinned && here.pinned.as_ref() != Some(&wanted.version) {
        pour::pin_cask(prefix, &here.token, &wanted.version, true)?;
    }
    Ok(())
}

/// Whether what a package, or an application, comes from is gone for good, or not what
/// Homebrew signed: to try again would not help.
fn is_gone(error: &Error) -> bool {
    match error {
        Error::Download(error) => error.is_gone(),
        Error::Homebrew(error) => matches!(
            **error,
            BrewError::Bottle { .. }
                | BrewError::Relocation { .. }
                | BrewError::PrefixTooLong { .. }
                | BrewError::Unavailable { .. }
        ),
        _ => false,
    }
}

/// The prepared packages that would take the place of one whose commands are linked, and
/// could not have theirs: it is only known once they are here. Those that go give theirs
/// first.
fn no_place(
    prefix: &Prefix,
    todo: &mut Todo,
    staged: &[Staged],
) -> Result<Vec<(String, String)>, Error> {
    let switches = todo.switches.iter().filter_map(|name| {
        let wanted = todo.wanted.packages.get(name)?.as_ref()?;
        Some((name.clone(), Some(prefix.keg(name, &wanted.version))))
    });
    let pours = todo.pours.steps.iter();
    let pours = pours.map(|step| (step.formula.name.clone(), None));
    let moves: Moves = switches.chain(pours).collect();
    let mut without = Vec::new();
    for (step, staged) in todo.pours.steps.iter_mut().zip(staged) {
        if step.linking != Linking::Full {
            continue;
        }
        let name = &step.formula.name;
        let keg = Keg {
            path: staged.path().to_path_buf(),
            ..prefix.keg(name, &step.formula.version)
        };
        let conflicts = link::conflicts_of(prefix, &keg, &step.formula)?;
        for owner in conflicts.iter().filter_map(|c| c.owner.as_ref()) {
            if todo.removals.contains(&owner.name) && !step.unlink.contains(&owner.name) {
                step.unlink.push(owner.name.clone());
            }
        }
        let gives = Gives {
            prefix,
            wanted: &todo.wanted,
            moves: &moves,
            going: &step.unlink,
        };
        let was_linked = step.replaces.is_some() && prefix.linked(name).is_some();
        if let Some(why) = gives.not(&conflicts).filter(|_| was_linked) {
            without.push((name.clone(), format!("its commands would go, as {why}")));
        }
    }
    Ok(without)
}

/// The packages whose version changes, with the one they go back to when it is still here.
type Moves = BTreeMap<String, Option<Keg>>;

fn moves(prefix: &Prefix, ways: &BTreeMap<String, Way>) -> Moves {
    let to = |(name, way): (&String, &Way)| {
        let keg = match way {
            Way::Switch(version) => Some(prefix.keg(name, version)),
            Way::Pour(..) => None,
        };
        (name.clone(), keg)
    };
    ways.iter().map(to).collect()
}

/// Whether those that are linked give their places in the end.
struct Gives<'a> {
    prefix: &'a Prefix,
    wanted: &'a Wanted,
    moves: &'a Moves,
    going: &'a [String],
}

impl Gives<'_> {
    /// Why one of these places will not be free, if so.
    fn not(&self, conflicts: &[Conflict]) -> Option<String> {
        conflicts.iter().find_map(|Conflict { path, owner }| {
            let Some(owner) = owner else {
                return Some(format!("{} is in the way", path.display()));
            };
            let name = &owner.name;
            let wanted = self.wanted.packages.get(name).and_then(Option::as_ref);
            let there = wanted.is_some_and(|wanted| {
                self.moves.contains_key(name)
                    || self.prefix.active(name).map(|keg| keg.version)
                        == Some(wanted.version.clone())
            });
            let has = |keg: &Keg| {
                let below = path.strip_prefix(self.prefix.root()).unwrap_or(path);
                keg.path.join(below).symlink_metadata().is_ok()
            };
            let gives = self.going.contains(name)
                || (there && wanted.is_some_and(|wanted| !wanted.linked))
                || match self.moves.get(name) {
                    Some(Some(keg)) => !has(keg),
                    // They were linked together then.
                    Some(None) => true,
                    None => false,
                };
            (!gives).then(|| format!("{} belongs to {name}, which stays linked", path.display()))
        })
    }
}

/// Why what its user pinned since stays.
fn held_since(name: &str, version: Option<&str>) -> String {
    let version = version.unwrap_or_default();
    format!("it is pinned at {version} (`ferro unpin {name}` releases it)")
}

fn left(name: &str, here: Option<&Installed>, wanted: Option<&BrewState>, why: String) -> BackLeft {
    BackLeft {
        name: name.to_owned(),
        application: false,
        now: here.map(|here| here.keg.version.clone()),
        wanted: wanted.map(|wanted| wanted.version.clone()),
        why,
        asked: false,
    }
}

/// Why a version cannot come back when nothing describes it. `now`: the one there is today.
fn nothing_kept(version: &str, now: Option<String>) -> String {
    match now {
        Some(now) => format!("nothing is kept of {version}, and Homebrew has {now} now"),
        None => format!("nothing is kept of {version}, and Homebrew does not have it"),
    }
}

/// Refuses a version whose database another major version made.
fn reads_its_data(place: &Place, formula: &BrewFormula) -> Result<(), String> {
    let version = &formula.version;
    for (directory, made_by) in survey::data(place.prefix.root(), formula) {
        if let Some(made_by) = made_by.filter(|by| !survey::is_same_major(by, version)) {
            return Err(format!(
                "{} was made by version {made_by}, which {version} cannot read",
                directory.display()
            ));
        }
    }
    Ok(())
}

const LINKED: &str = "linked";

/// How `here` is to be held, that it is not.
fn marks(here: &Installed, wanted: &BrewState) -> Vec<&'static str> {
    let mut to = Vec::new();
    if here.receipt.on_request() != wanted.explicit {
        to.push(asked_for(wanted));
    }
    if here.linked != wanted.linked {
        to.push(match wanted.linked {
            true => LINKED,
            false => "not linked",
        });
    }
    // Not the contrary: a pin that was put since stays.
    if wanted.pinned && here.pinned.as_ref() != Some(&wanted.version) {
        to.push("pinned");
    }
    to
}

fn marks_of_application(here: &Cask, wanted: &BrewState) -> Vec<&'static str> {
    let mut to = Vec::new();
    if here.on_request != wanted.explicit {
        to.push(asked_for(wanted));
    }
    if wanted.pinned && here.pinned.as_ref() != Some(&wanted.version) {
        to.push("pinned");
    }
    to
}

fn asked_for(wanted: &BrewState) -> &'static str {
    match wanted.explicit {
        true => "asked for",
        false => "a dependency",
    }
}

/// Puts each application after those it needs.
fn casks_in_order(steps: &mut Vec<CaskStep>) {
    let mut waiting = std::mem::take(steps);
    while !waiting.is_empty() {
        let waits = |step: &CaskStep| {
            let mut needs = step.cask.depends_on.casks.iter();
            needs.any(|need| waiting.iter().any(|other| other.cask.token == *need))
        };
        // Two that need each other: whichever.
        let next = waiting.iter().position(|step| !waits(step)).unwrap_or(0);
        steps.push(waiting.remove(next));
    }
}

/// That what a newer version wrote may not suit the one that comes back.
fn data_warning(place: &Place, formula: &BrewFormula, here: Option<&Installed>) -> Option<String> {
    let here = here?;
    let (directory, _) = survey::data(place.prefix.root(), formula)
        .into_iter()
        .next()?;
    Some(format!(
        "{}: {} was used by {} since, and {} may refuse it: it is not taken back",
        formula.name,
        directory.display(),
        here.keg.version,
        formula.version
    ))
}

/// Every package as it will be once the versions have changed.
fn states(
    prefix: &Prefix,
    here: &BTreeMap<String, Installed>,
    ways: &BTreeMap<String, Way>,
    going: &[String],
    more: &Plan,
) -> BTreeMap<String, Then> {
    let mut then = BTreeMap::new();
    let current = |mut need: Need| {
        // By the name it has here.
        need.name = prefix.current_name(last(&need.name).to_owned());
        need
    };
    let installed = |version: &str, receipt: &Receipt, moves| Then {
        version: version.to_owned(),
        compatibility: receipt.compatibility(),
        rebuild: 0,
        needs: receipt.needs().into_iter().map(current).collect(),
        moves,
    };
    let published = |formula: &BrewFormula| Then {
        version: formula.version.clone(),
        compatibility: formula.compatibility,
        rebuild: formula.rebuild,
        needs: (formula.dependencies.iter())
            .map(|name| Need {
                name: name.clone(),
                ..Need::default()
            })
            .map(current)
            .collect(),
        moves: true,
    };
    for (name, package) in here.iter().filter(|(name, _)| !going.contains(name)) {
        let state = installed(&package.keg.version, &package.receipt, false);
        then.insert(name.clone(), state);
    }
    for step in &more.steps {
        then.insert(step.formula.name.clone(), published(&step.formula));
    }
    for (name, way) in ways {
        let state = match way {
            Way::Pour(formula, ..) => published(formula),
            Way::Switch(version) => {
                let receipt = prefix.keg(name, version).receipt().unwrap_or_default();
                installed(version, &receipt, true)
            }
        };
        then.insert(name.clone(), state);
    }
    then
}

/// These packages and all that they need, each after what it needs.
fn in_order<'a>(
    names: impl Iterator<Item = &'a String>,
    then: &BTreeMap<String, Then>,
) -> Vec<String> {
    fn add(
        name: &str,
        then: &BTreeMap<String, Then>,
        seen: &mut HashSet<String>,
        order: &mut Vec<String>,
    ) {
        let Some(state) = then.get(name).filter(|_| seen.insert(name.to_owned())) else {
            return;
        };
        for need in &state.needs {
            add(&need.name, then, seen, order);
        }
        order.push(name.to_owned());
    }
    let (mut seen, mut order) = (HashSet::new(), Vec::new());
    for name in names {
        add(name, then, &mut seen, &mut order);
    }
    order
}

/// All that a package needs, as it will be, for its receipt.
fn closure(name: &String, then: &BTreeMap<String, Then>) -> Vec<Need> {
    let own = &then[name].needs;
    let needs = in_order(std::iter::once(name), then)
        .into_iter()
        .filter(|need| need != name);
    needs
        .map(|need| Need {
            version: then[&need].version.clone(),
            rebuild: then[&need].rebuild,
            compatibility: then[&need].compatibility,
            direct: own.iter().any(|own| own.name == need),
            name: need,
        })
        .collect()
}

/// What to say of those that come back beside something else than what they were with.
fn unsure(then: &BTreeMap<String, Then>, wanted: &Wanted) -> Vec<String> {
    let mut said = Vec::new();
    for (name, state) in then.iter().filter(|(_, state)| state.moves) {
        let others = state.needs.iter().filter_map(|need| {
            let now = then.get(&need.name)?;
            let same = need.compatibility != 0 && need.compatibility == now.compatibility;
            // It was with that one when the snapshot was taken, or the operation done.
            let meant = wanted.packages.get(&need.name).is_some_and(|wanted| {
                let version = wanted.as_ref().map(|wanted| &wanted.version);
                version == Some(&now.version)
            });
            let known = need.version.is_empty() || need.version == now.version;
            (!now.moves && !same && !meant && !known)
                .then(|| format!("{} {} (it was {})", need.name, now.version, need.version))
        });
        let others: Vec<String> = others.collect();
        if !others.is_empty() {
            said.push(format!(
                "{name} {} comes back with {}: check that it still works",
                state.version,
                others.join(", ")
            ));
        }
    }
    said
}
