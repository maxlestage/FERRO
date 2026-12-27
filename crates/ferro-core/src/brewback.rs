//! Coming back, for the packages of Homebrew and its applications: to what an operation
//! found before it (`ferro rollback`), or to what a snapshot says (`ferro snapshot restore`).
//!
//! What comes back is the same version or nothing: the one still in the `Cellar`, else the
//! one that Homebrew's catalog described when it was installed, or describes today, from a
//! file whose digest it signed. What cannot come back is said before anything changes, and
//! what is there stays.
//!
//! Everything is downloaded, verified and prepared first. Then versions change, and what is
//! missing comes, what the others need first; what is to go goes last. Each package is then
//! as it was or as it is to be, whole, wherever this stops, and the same command goes on.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use ferro_brew::caskroom;
use ferro_brew::plan::{self, Kept, Mode, Plan, Planner, Step};
use ferro_brew::pour::{self, Linking, Staged};
use ferro_brew::survey::{self, Cask};
use ferro_brew::{
    BrewError, BrewFormula, CaskEntry, Index, Installed, Lookup, Need, Prefix, Receipt, unfinished,
    version,
};
use ferro_db::Database;
use ferro_installer::Progress;
use ferro_model::{TransactionRecord, TransactionStatus};
use ferro_security::Sha256Hex;
use serde::{Deserialize, Serialize};

use crate::brew::{Place, partly, today};
use crate::brewcask::{CaskDone, CaskOptions, CaskPlan, CaskStep, Fetched, has_digest};
use crate::brewkept::Entry;
use crate::maintain::ROLLBACK_DEPTH;
use crate::policy::Asked;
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
}

impl Before {
    pub(crate) fn of(prefix: &Prefix, name: &str) -> Before {
        Before {
            prefix: root_of(prefix),
            application: false,
            asked: None,
            was: prefix.installed(name).as_ref().map(BrewState::of),
            undoing: false,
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
    pub packages: BTreeMap<String, Vec<i64>>,
    pub applications: BTreeMap<String, Vec<i64>>,
    /// The packages that come with those, for them: which operation that is a part of undoing.
    pub parts: BTreeMap<String, i64>,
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
    /// The version that is here.
    pub now: Option<String>,
    /// The one that will be.
    pub then: Option<String>,
    #[serde(flatten)]
    pub by: BackBy,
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
}

/// What coming back comes to.
#[derive(Clone, PartialEq, Debug, Default, Serialize)]
pub struct BrewBack {
    /// In the order they are done.
    pub steps: Vec<BackStep>,
    pub left: Vec<BackLeft>,
    pub warnings: Vec<String>,
    /// The operations of the history that are undone.
    pub undoes: Vec<TransactionRecord>,
    #[serde(skip)]
    pub(crate) todo: Todo,
}

/// The same for who does it.
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct Todo {
    wanted: Wanted,
    /// Those that are not to be tried: their file could not be had.
    without: BTreeMap<String, String>,
    /// Of what was undone, what is left alone, and why.
    alone: Vec<BackLeft>,
    undoes: Undoes,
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
            alone: self.alone.clone(),
            undoes: self.undoes.clone(),
            ..Todo::default()
        }
    }

    pub(crate) fn for_all(wanted: Wanted) -> Todo {
        Todo {
            wanted,
            ..Todo::default()
        }
    }
}

impl BrewBack {
    /// Whether there is nothing to do.
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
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
}

/// Which operations are undone.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum BrewUndo {
    /// Those of the last command that changed packages of Homebrew.
    Last,
    /// The last one of this package, or application.
    Package(String),
    Operation(i64),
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
/// interrupted may have: what is there tells.
fn counts(record: &TransactionRecord) -> bool {
    let done = match record.status {
        TransactionStatus::Committed => true,
        TransactionStatus::Failed => {
            let detail = record.detail.as_deref();
            detail.is_some_and(|detail| detail.starts_with(INTERRUPTED))
        }
        TransactionStatus::Started => false,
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
fn before(db: &Database, record: &TransactionRecord) -> Option<Before> {
    let text = db.before(record.id).ok().flatten()?;
    serde_json::from_str(&text).ok()
}

/// Whether an operation is one that is undone when none is named: not one that undid
/// another, interrupted or not.
fn is_to_undo(db: &Database, record: &TransactionRecord) -> bool {
    let failed = record.status == TransactionStatus::Failed;
    let undoing = || before(db, record).is_some_and(|before| before.undoing);
    counts(record) && record.reverts.is_none() && !(failed && undoing())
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
    /// last ones, and all those of the last command that has some left to undo, however many it
    /// changed and whatever came after. A rollback that was stopped may have filled the history.
    fn brew_undoable(db: &Database) -> Result<Vec<TransactionRecord>, Error> {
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
        let command = match last.as_ref().and_then(|last| last.batch) {
            Some(batch) => db.batch(batch)?,
            None => last.into_iter().collect(),
        };
        let new = |record: &TransactionRecord| !records.iter().any(|r| r.id == record.id);
        let command: Vec<_> = command.into_iter().filter(new).collect();
        records.extend(command);
        records.retain(counts);
        Ok(records)
    }

    /// The versions that these operations would bring back.
    fn brew_undone(db: &Database) -> Result<ComesBack, Error> {
        let mut back = ComesBack::default();
        for record in Self::brew_undoable(db)? {
            let before = db.before(record.id)?;
            match before.and_then(|text| serde_json::from_str::<Before>(&text).ok()) {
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
        let mut back = Self::brew_undone(&self.db).unwrap_or_else(|error| {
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
        let back = Self::brew_undone(db)?;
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
    /// the last command that are still to undo, as a whole; the ones before it when what it
    /// changed is as it was already.
    pub fn brew_plan_rollback(&self, which: &BrewUndo) -> Result<BrewBack, Error> {
        self.policy_usable()?;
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
            BrewUndo::Package(name) => {
                let mut history = self.db.history(u32::MAX)?;
                history.retain(|r| r.package == *name && is_to_undo(&self.db, r));
                match history.into_iter().next() {
                    Some(record) => self.brew_undo(vec![record]),
                    None => Err(Error::NothingToRollBackFor(name.clone())),
                }
            }
            BrewUndo::Last => {
                let history = self.db.history(u32::MAX)?;
                let undoable = |r: &&TransactionRecord| is_to_undo(&self.db, r);
                let mut seen = HashSet::new();
                for record in history.iter().filter(undoable) {
                    let of = |r: &TransactionRecord| r.batch.map_or((0, r.id), |b| (1, b));
                    if !seen.insert(of(record)) {
                        continue;
                    }
                    let command = history.iter().filter(undoable);
                    let command = command.filter(|r| of(r) == of(record)).cloned();
                    let back = self.brew_undo(command.collect())?;
                    // What was left alone the first time is told once: the command before
                    // comes next.
                    let done =
                        |r: &TransactionRecord| of(r) == of(record) && r.reverted_by.is_some();
                    let told = back.left.is_empty() || history.iter().any(done);
                    if !(back.is_empty() && told) {
                        return Ok(back);
                    }
                }
                Err(Error::NothingToRollBack)
            }
        }
    }

    /// Whether this operation of the history was on a package of Homebrew.
    pub fn is_of_homebrew(&self, id: i64) -> Result<bool, Error> {
        let record = self.db.transaction(id)?;
        Ok(record.is_some_and(|record| record.action.starts_with("brew-")))
    }

    /// What undoing these operations comes to: each package is again what the first of them
    /// found, if it still is what the last of them left.
    fn brew_undo(&self, mut records: Vec<TransactionRecord>) -> Result<BrewBack, Error> {
        records.sort_by_key(|record| record.id);
        let place = self.brew_place()?;
        let history = self.db.history(u32::MAX)?;
        let mut todo = Todo::default();
        // By kind and name: what the first one found, and the last one.
        type Changes = BTreeMap<(bool, String), (Option<Before>, Vec<TransactionRecord>)>;
        let mut changes = Changes::new();
        for record in &records {
            let before = self.db.before(record.id)?;
            let before = before.and_then(|text| serde_json::from_str::<Before>(&text).ok());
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
                    }
                }
            };
            let was = before.was.as_ref().map(|was| was.version.clone());
            // Already as it was: put back by hand, or never changed.
            if was.as_deref() == now {
                continue;
            }
            let after = (end.action != "brew-uninstall").then_some(end.version.as_str());
            if now != after {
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
                if state.pinned {
                    let why = format!(
                        "it is pinned at {} (`ferro unpin {name}` releases it)",
                        state.version
                    );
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
        loop {
            let then = states(&place.prefix, &here, &ways, &going, &more);
            let Some((name, why)) =
                self.brew_in_the_way(&place, &then, &here, (&ways, &going), &used)
            else {
                // What those that come need, and that nothing brings.
                let lacking = then.iter().find_map(|(name, state)| {
                    let mut needs = state.needs.iter().filter(|_| state.moves);
                    let lacks = needs.find(|need| !then.contains_key(&need.name))?;
                    Some((name.clone(), lacks.name.clone()))
                });
                let Some((name, need)) = lacking else { break };
                let found = index
                    .as_ref()
                    .ok_or_else(|| "Homebrew's catalog is not here".to_owned());
                let found = found.and_then(|index| self.brew_brings(index, &system, &need));
                match found {
                    Ok(plan) => {
                        for step in plan.steps {
                            let known = |s: &Step| s.formula.name == step.formula.name;
                            if !more.steps.iter().any(known) {
                                back.warnings.push(format!(
                                    "{name} needs {}, which is not here: {} comes with it",
                                    step.formula.name, step.formula.version
                                ));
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
        // Brought for one that does not come after all.
        todo.more.retain(|(_, by)| ways.contains_key(by));
        more.steps
            .retain(|step| todo.more.iter().any(|(name, _)| *name == step.formula.name));
        for (name, by) in &todo.more {
            if let Some(id) = todo.undoes.packages.get(by).and_then(|ids| ids.last()) {
                todo.undoes.parts.insert(name.clone(), *id);
            }
        }
        let then = states(&place.prefix, &here, &ways, &going, &more);
        back.warnings.extend(unsure(&then, &todo.wanted));

        // An application without a package that it needs would not work.
        let (applications, lacking): (Vec<_>, Vec<_>) = applications.into_iter().partition(|s| {
            let mut needs = s.cask.depends_on.formulas.iter();
            needs.all(|need| then.contains_key(&place.prefix.current_name(need.clone())))
        });
        for step in lacking {
            back.left.push(BackLeft {
                why: format!(
                    "it needs {}, which are not all here",
                    step.cask.depends_on.formulas.join(", ")
                ),
                name: step.cask.token,
                application: true,
                now: step.replaces,
                wanted: Some(step.cask.version),
            });
        }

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
            now: here.get(name).map(|here| here.keg.version.clone()),
            then: then.map(str::to_owned),
            by,
        };
        for name in &names {
            if let Some(Way::Switch(version)) = ways.get(name) {
                back.steps
                    .push(step(name, BackBy::Switching, Some(version)));
                let kept = self.brew_kept::<BrewFormula>(name, version);
                let warning = |kept: &Entry<_>| data_warning(&place, &kept.entry, here.get(name));
                back.warnings.extend(kept.as_ref().and_then(warning));
                todo.switches.push(name.clone());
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
                todo.pours.steps.push(brought.clone());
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
            todo.pours.steps.push(Step {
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
                now: step.replaces.clone(),
                then: Some(step.cask.version.clone()),
                by: BackBy::Installing {
                    cached: cached(step.cask.sha256.as_deref()),
                    day: None,
                },
            });
        }
        for token in &gone {
            let now = caskroom::installed(&place.prefix, token).and_then(|cask| cask.version);
            back.steps.push(BackStep {
                name: token.clone(),
                application: true,
                now,
                then: None,
                by: BackBy::Removing,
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
            todo.removals.push(name.clone());
        }
        // For a rollback, how a package is held is no reason to come back.
        for (name, wanted) in &todo.wanted.packages {
            let (Some(now), Some(wanted)) = (here.get(name), wanted) else {
                continue;
            };
            let to = marks(now, wanted);
            if now.keg.version == wanted.version && !to.is_empty() {
                let by = BackBy::Marking { to };
                back.steps.push(step(name, by, Some(&wanted.version)));
            }
        }
        todo.applications = applications;
        todo.gone = gone;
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
        without: &BTreeMap<String, String>,
    ) -> Result<Way, String> {
        let BrewState { name, version, .. } = wanted;
        if let Some(here) = here {
            if !plan::is_published(here) {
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
                tap => format!("it came from {tap}, which only Homebrew can install from"),
            });
        }
        if let Some(why) = without.get(name) {
            return Err(why.clone());
        }
        let current = index.and_then(|index| index.get(name).ok().flatten());
        let (formula, kept, old) = match self.brew_kept::<BrewFormula>(name, version) {
            Some(kept) => {
                let old = current.as_ref().is_none_or(|now| now.version != *version);
                let of = Kept {
                    made: kept.made,
                    homebrew_version: kept.homebrew_version,
                    needs: Vec::new(),
                };
                (kept.entry, of, old)
            }
            None => match (current, index) {
                (Some(now), Some(index)) if now.version == *version => {
                    let of = Kept {
                        made: index.generated_at(),
                        homebrew_version: index.homebrew_version().to_owned(),
                        needs: Vec::new(),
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
    ) -> Result<Plan, String> {
        if let Ok(Lookup::Renamed { formula, .. }) = index.resolve(need) {
            return Err(format!("Homebrew calls it {} now", formula.name));
        }
        let planned = Planner::new(index, system)
            .and_then(|planner| planner.plan(&[need.to_owned()], Mode::Install));
        let mut plan = planned.map_err(|error| error.to_string())?;
        for step in &mut plan.steps {
            step.on_request = false;
        }
        let plan = self.brew_allowed(plan).map_err(|error| error.to_string())?;
        if let Some(other) = plan.steps.iter().find(|step| step.replaces.is_some()) {
            let name = &other.formula.name;
            return Err(format!("{name} would have to be upgraded for it"));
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
        for (token, wanted) in &todo.wanted.applications {
            let here = caskroom::installed(&place.prefix, token);
            let now = here.as_ref().and_then(|here| here.version.clone());
            let result = match (&here, wanted) {
                (None, None) => continue,
                (Some(_), Some(wanted)) if now.as_ref() == Some(&wanted.version) => continue,
                (Some(here), None) if !here.is_published() => {
                    Err("Homebrew does not publish it, and it could not come back".to_owned())
                }
                (Some(_), None) => match self.cask_can_go(token, &CaskOptions::default()) {
                    Ok(()) => {
                        gone.push(token.clone());
                        continue;
                    }
                    Err(error) => Err(error.to_string()),
                },
                (here, Some(wanted)) => self.cask_back(place, index, here.as_ref(), wanted, todo),
            };
            match result {
                Ok(step) => steps.push(step),
                Err(why) => aside.push(BackLeft {
                    name: token.clone(),
                    application: true,
                    now,
                    wanted: wanted.as_ref().map(|wanted| wanted.version.clone()),
                    why,
                }),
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
            });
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
        todo: &Todo,
    ) -> Result<CaskStep, String> {
        let BrewState { name, version, .. } = wanted;
        if here.is_some_and(|here| !here.is_published()) || wanted.from.is_some() {
            return Err("Homebrew does not publish it".to_owned());
        }
        if let Some(why) = todo.without.get(name) {
            return Err(why.clone());
        }
        let current = index.and_then(|index| index.cask(name).ok().flatten());
        let (entry, homebrew_version) = match self.brew_kept::<CaskEntry>(name, version) {
            Some(kept) => (kept.entry, kept.homebrew_version),
            None => match (current, index) {
                (Some(now), Some(index)) if now.version == *version => {
                    (now, index.homebrew_version().to_owned())
                }
                (now, _) => return Err(nothing_kept(version, now.map(|now| now.version))),
            },
        };
        let of_today = index.and_then(|index| index.cask(name).ok().flatten());
        if entry.auto_updates && of_today.is_none_or(|now| now.version != *version) {
            return Err("it updates itself, and would leave this version at once".to_owned());
        }
        if !has_digest(&entry) {
            return Err(
                "its vendor gives no digest, and nothing tells that its file is still this version"
                    .to_owned(),
            );
        }
        for other in &entry.conflicts {
            let going = matches!(todo.wanted.applications.get(other), Some(None));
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
            on_request: wanted.explicit,
            kept: Some(homebrew_version),
        };
        let options = options(Some(wanted));
        self.cask_fits(place, step, options)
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
        todo.without.extend(missing.iter().cloned());
        let undoes = back.undoes.clone();
        let back = self.brew_plan_back(todo)?;
        Ok(BrewBack { undoes, ..back })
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
        if back.is_empty() {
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
        let again = back.todo.to_plan();
        let mut names: Vec<String> = back.todo.wanted.packages.keys().cloned().collect();
        names.extend(back.todo.more.iter().map(|(name, _)| name.clone()));
        let locks = survey::locked(&prefix, &names)?;
        // The policies too are looked at again.
        self.policy_usable()?;
        let now = self.brew_plan_back(again)?;
        let same = |one: &BrewBack, other: &BrewBack| {
            let what = |back: &BrewBack| {
                let steps = back.steps.iter();
                let steps = steps.map(|s| (s.name.clone(), s.now.clone(), s.then.clone()));
                steps.collect::<Vec<_>>()
            };
            what(one) == what(other)
        };
        if !same(&now, back) {
            let what = "what is installed, or allowed, has changed meanwhile: run it again";
            return Err(BrewError::Refused(what.to_owned()).into());
        }
        let todo = now.todo;

        let index = self.brew_catalog(&todo.pours)?;
        let (staged, missing) = self.brew_stage_all(&place, &todo.pours, true, progress)?;
        let name = |i: usize| todo.pours.steps[i].formula.name.clone();
        let missing = missing.into_iter().map(|(i, error)| (name(i), error));
        let mut missing: Vec<(String, Error)> = missing.collect();
        let mut fetched: Vec<Fetched> = Vec::new();
        for step in &todo.applications {
            self.go_on(0, of)?;
            match self.cask_fetch(&step.cask, progress) {
                Ok(file) => fetched.push(file),
                Err(error) => missing.push((step.cask.token.clone(), error)),
            }
        }
        self.go_on(0, of)?;
        if !missing.is_empty() {
            let missing = missing.into_iter().map(|(name, e)| (name, e.to_string()));
            return Err(Error::BrewNotHad {
                missing: missing.collect(),
            });
        }
        pour::flush(&staged)?;
        self.brew_keep_steps(index.as_ref(), &todo.pours);

        let mut did = BrewBackDone::default();
        let changed =
            self.brew_come_back(&place, &todo, staged, index.as_ref(), &mut did, progress);
        drop(locks);
        drop(alone);
        let changed =
            changed.and_then(|()| self.casks_come_back(&todo, fetched, &mut did, progress));
        let changed = changed.and_then(|()| self.brew_let_go(&place, &todo));
        // Whatever happened: those that came back are held as they were.
        self.brew_hold(&place, &todo, &mut did)?;
        did.done = back.steps.clone();
        if !self.brew_adopted()? {
            self.brew_adopt()?;
        }
        if let Some(index) = &index {
            self.brew_keep_all(index);
        }
        self.brew_sweep(&place);
        if let Err(error) = self.trim_cache() {
            tracing::warn!("the cache could not be trimmed: {error}");
        }
        changed.map(|()| did)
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
        let mut done: Vec<String> = Vec::new();
        for name in &todo.switches {
            self.go_on(done.len(), of)?;
            let (Some(here), Some(Some(wanted))) =
                (prefix.installed(name), todo.wanted.packages.get(name))
            else {
                continue;
            };
            let undone = todo.undoes.packages.get(name);
            let before = Before::of(prefix, name).undoing(undone.is_some());
            let id = self.brew_begin("brew-switch", (name, &wanted.version), &before)?;
            let mut switched = pour::switch(prefix, name, &wanted.version);
            if let Err(BrewError::Occupied { .. }) = switched {
                // One that goes away further on may be in its place: it is linked at the end.
                switched = pour::relink(prefix, &here.keg, false, false)
                    .and_then(|()| pour::switch(prefix, name, &wanted.version));
            }
            if let Err(error) = switched {
                let failed = TransactionStatus::Failed;
                self.db.finish(id, failed, Some(&error.to_string()))?;
                return Err(partly(done, "as before", error.into()));
            }
            let from = format!("from {}", here.keg.version);
            self.brew_done(id, Some(&from), undone)?;
            done.push(format!("{name} {}", wanted.version));
        }
        let mut put = Vec::new();
        let staged = (staged, false);
        let result =
            self.brew_put_all(place, &todo.pours, staged, &todo.undoes, &mut put, progress);
        for package in put {
            done.push(format!("{} {}", package.name, package.version));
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
            Err(error) => Err(partly(done, "as before", error)),
            Ok(()) => Ok(()),
        }
    }

    fn casks_come_back(
        &mut self,
        todo: &Todo,
        fetched: Vec<Fetched>,
        did: &mut BrewBackDone,
        progress: &mut dyn Progress,
    ) -> Result<(), Error> {
        let mut done = Vec::new();
        for (step, file) in todo.applications.iter().zip(fetched) {
            let wanted = todo.wanted.applications.get(&step.cask.token);
            let options = options(wanted.and_then(Option::as_ref));
            let plan = CaskPlan {
                steps: vec![step.clone()],
                ..CaskPlan::default()
            };
            let files = vec![file];
            let put = self.cask_install_with(&plan, &options, files, &todo.undoes, progress);
            done.extend(put.map_err(|error| {
                let before = done
                    .iter()
                    .map(|d: &CaskDone| format!("{} {}", d.name, d.version));
                partly(before.collect(), "as before", error)
            })?);
        }
        if !todo.gone.is_empty() {
            let (gone, options) = (&todo.gone, CaskOptions::default());
            done.extend(self.cask_uninstall_with(gone, (false, false), &options, &todo.undoes)?);
        }
        for cask in done {
            let left = cask.remaining.into_iter();
            let left = left.map(|command| format!("to type yourself: {command}"));
            let notes = cask.notes.into_iter().chain(left);
            did.notes
                .extend(notes.map(|note| (cask.name.clone(), note)));
        }
        Ok(())
    }

    /// Removes what is to go, once nothing needs it any more.
    fn brew_let_go(&mut self, place: &Place, todo: &Todo) -> Result<(), Error> {
        if todo.removals.is_empty() {
            return Ok(());
        }
        let _alone = self.brew_settle(place)?;
        let _locks = survey::locked(&place.prefix, &todo.removals)?;
        let index = self.brew_known().ok().flatten();
        let mut done = Vec::new();
        for name in &todo.removals {
            self.go_on(done.len(), todo.removals.len())?;
            let Some(here) = place.prefix.installed(name) else {
                continue;
            };
            let undoes = todo.undoes.packages.get(name);
            if let Err(error) = self.brew_remove(place, &here, index.as_ref(), undoes) {
                return Err(partly(done, "removed", error));
            }
            done.push(format!("{name} {}", here.keg.version));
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
        if held.is_empty() {
            return Ok(());
        }
        let _alone = self.brew_settle(place)?;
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
    let version = Some(&here.keg.version);
    if here.pinned.is_some() != wanted.pinned || (wanted.pinned && here.pinned.as_ref() != version)
    {
        pour::pin(prefix, &here.keg, wanted.pinned)?;
    }
    if here.linked != wanted.linked {
        pour::relink(prefix, &here.keg, wanted.linked, false)?;
    }
    Ok(())
}

fn left(name: &str, here: Option<&Installed>, wanted: Option<&BrewState>, why: String) -> BackLeft {
    BackLeft {
        name: name.to_owned(),
        application: false,
        now: here.map(|here| here.keg.version.clone()),
        wanted: wanted.map(|wanted| wanted.version.clone()),
        why,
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

/// How `here` is to be held, that it is not.
fn marks(here: &Installed, wanted: &BrewState) -> Vec<&'static str> {
    let mut to = Vec::new();
    if here.receipt.on_request() != wanted.explicit {
        to.push(match wanted.explicit {
            true => "asked for",
            false => "a dependency",
        });
    }
    if here.linked != wanted.linked {
        to.push(match wanted.linked {
            true => "linked",
            false => "not linked",
        });
    }
    if (here.pinned.as_ref() == Some(&here.keg.version)) != wanted.pinned {
        to.push(match wanted.pinned {
            true => "pinned",
            false => "not pinned",
        });
    }
    to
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
