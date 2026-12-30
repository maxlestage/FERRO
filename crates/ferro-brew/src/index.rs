//! The catalog as FERRO keeps it: a small database, made once when a catalog is
//! downloaded and verified, where one formula or cask is found without reading the
//! others. It holds nothing that cannot be downloaded again.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use ferro_model::Retirement;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row};
use serde::de::DeserializeOwned;

use crate::api::{BrewFormula, Catalog};
use crate::fs::alone;
use crate::published::Published;
use crate::{BrewError, CaskEntry, Tag, api, leaving};

/// Changes with the tables below, or with what a formula or a cask holds. What is kept of
/// installed packages (`ferro-core`, `brewkept.rs`) has them too, and is not downloaded
/// again: a field may be added there with a default, not change its meaning.
const FORMAT: i64 = 5;

/// What a name leads to.
#[derive(Clone, PartialEq, Debug)]
pub enum Lookup {
    Formula(Box<BrewFormula>),
    /// The formula has another name now.
    Renamed {
        formula: Box<BrewFormula>,
        former: String,
    },
    /// It is no longer a formula: an application for macOS (`cask`), by this name.
    Cask(String),
    Unknown,
}

impl Lookup {
    fn formula(self) -> Option<BrewFormula> {
        match self {
            Lookup::Formula(formula) | Lookup::Renamed { formula, .. } => Some(*formula),
            Lookup::Cask(_) | Lookup::Unknown => None,
        }
    }
}

/// What the name of a cask leads to.
#[derive(Clone, PartialEq, Debug)]
pub enum CaskLookup {
    Cask(Box<CaskEntry>),
    /// The cask has another name now.
    Renamed {
        cask: Box<CaskEntry>,
        former: String,
    },
    /// It is no longer a cask: a formula, by this name (which can be one of its other
    /// names, see [`Index::resolve`]).
    Formula(String),
    Unknown,
}

/// A formula or a cask found by a search.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Hit {
    pub name: String,
    pub version: String,
    pub description: String,
    /// Why it is on its way out, if it is.
    pub retired: Option<Retirement>,
    /// The day of the last catalog for Intel Macs, when it is in that one alone that there is
    /// a compiled one.
    pub last: Option<String>,
}

#[derive(Debug)]
pub struct Index {
    pub(crate) db: Connection,
    generated_at: i64,
    homebrew_version: String,
    last: Option<Last>,
    /// An earlier FERRO made it: what is in the table `published` is not there.
    dated: bool,
}

/// The last catalog for Intel Macs, beside the one of today.
#[derive(Debug)]
struct Last {
    index: Box<Index>,
    /// The day it is, when what is in it was asked for: it is given then for what Homebrew
    /// no longer compiles.
    asked: Option<String>,
    /// Whether the package of today of this name can be installed, with all it needs.
    installs: RefCell<HashMap<String, bool>>,
}

pub(crate) fn failed(error: &rusqlite::Error) -> BrewError {
    BrewError::Index(error.to_string())
}

/// `query` for a `LIKE`: `%` and `_` are ordinary characters of it.
fn escaped(query: &str) -> String {
    query
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// A formula or a cask found, and all that is known about it.
pub(crate) fn hit(row: &Row<'_>) -> rusqlite::Result<(Hit, String)> {
    let hit = Hit {
        name: row.get(0)?,
        version: row.get(1)?,
        // An index that an earlier FERRO made has it as it was published.
        description: api::shown(&row.get::<_, String>(2)?),
        retired: None,
        last: None,
    };
    Ok((hit, row.get(3)?))
}

/// What was found, each with what `retired` says of it. What cannot be read again is
/// found all the same: it is only not said to be on its way out.
pub(crate) fn marked<T: DeserializeOwned>(
    found: Vec<(Hit, String)>,
    retired: impl Fn(T) -> Option<Retirement>,
) -> Vec<Hit> {
    let marked = found.into_iter().map(|(mut hit, data)| {
        let read = serde_json::from_str(&data).ok();
        hit.retired = read.and_then(&retired);
        hit
    });
    marked.collect()
}

impl Index {
    /// Writes a catalog to `path`, in one step: a reader sees the old one or the new
    /// one.
    pub fn write(path: &Path, catalog: &Catalog, tag: &Tag) -> Result<(), BrewError> {
        let aside = path.with_extension(format!("{}.tmp", alone()));
        let _ = std::fs::remove_file(&aside);
        let io = |source| BrewError::Io {
            action: "write",
            path: path.display().to_string(),
            source,
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        let result = fill(&aside, catalog, tag)
            .map_err(|e| failed(&e))
            // On the disk before it takes the place of the other: half a catalog could be
            // opened, and would not be downloaded again.
            .and_then(|()| ferro_platform::flush_alone([&*aside]).map_err(io))
            .and_then(|()| std::fs::rename(&aside, path).map_err(io));
        if result.is_err() {
            let _ = std::fs::remove_file(&aside);
        }
        result
    }

    /// Opens the catalog of `tag`; `None` when there is none yet, or when it is not
    /// one this FERRO reads.
    pub fn open(path: &Path, tag: &Tag) -> Result<Option<Index>, BrewError> {
        if !path.is_file() {
            return Ok(None);
        }
        let read = || -> rusqlite::Result<Option<Index>> {
            let db = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            let format: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            if format != FORMAT {
                return Ok(None);
            }
            let (found, generated_at, homebrew_version): (String, i64, String) =
                db.query_row("SELECT tag, generated_at, homebrew FROM catalog", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?;
            let dated = db.query_row(
                "SELECT count(*) = 0 FROM sqlite_master WHERE name = 'published'",
                [],
                |r| r.get(0),
            )?;
            Ok((found == tag.as_str()).then_some(Index {
                db,
                generated_at,
                homebrew_version,
                last: None,
                dated,
            }))
        };
        // Damaged: as if it were not there, it is downloaded again.
        Ok(read().unwrap_or_else(|error| {
            tracing::warn!("the catalog of Homebrew cannot be read again: {error}");
            None
        }))
    }

    /// The same, with the last catalog for Intel Macs beside it.
    #[must_use]
    pub fn with_last(self, last: Option<Index>) -> Index {
        let last = last.map(|index| Last {
            index: Box::new(index),
            asked: None,
            installs: RefCell::default(),
        });
        Index { last, ..self }
    }

    /// The same, for who asked for it: a package that Homebrew no longer compiles is that of
    /// the last catalog for Intel Macs, whole. One that can be installed today, with all it
    /// needs, stays that of today.
    #[must_use]
    pub fn taking_last(mut self, today: &str) -> Index {
        if let Some(last) = &mut self.last {
            last.asked = Some(today.to_owned());
        }
        self
    }

    /// The last catalog for Intel Macs, if there is one here.
    pub fn last(&self) -> Option<&Index> {
        self.last.as_ref().map(|last| &*last.index)
    }

    /// The day of that catalog.
    pub fn last_day(&self) -> Option<String> {
        self.last()
            .map(|last| ferro_model::format_date(last.generated_at))
    }

    /// The last one Homebrew compiled for Intel Macs of this name, when none of today can be
    /// installed: only told to who did not ask for it.
    pub fn last_of(&self, name: &str, today: &str) -> Result<Option<BrewFormula>, BrewError> {
        let Some(last) = self.last() else {
            return Ok(None);
        };
        // Under the name it has today, if it was renamed since.
        if let Some(now) = self.leads_to(name)?.formula()
            && self.installs(&now.name, today)?
        {
            return Ok(None);
        }
        let then = match last.leads_to(name)?.formula() {
            Some(then) => Some(then),
            None => self.former_in(last, name)?,
        };
        match then {
            Some(then) if !self.installs(&then.name, today)? => Ok(Some(then)),
            _ => Ok(None),
        }
    }

    /// The package of `last` that is called `name` today, by one of its former names.
    fn former_in(&self, last: &Index, name: &str) -> Result<Option<BrewFormula>, BrewError> {
        let mut names = match self.leads_to(name)?.formula() {
            Some(now) => vec![now.name],
            None => return Ok(None),
        };
        let mut looked = 0;
        while let Some(name) = names.get(looked).cloned() {
            looked += 1;
            for former in self.formerly(&name)? {
                if let Some(formula) = last.published(&former)? {
                    return Ok(Some(formula));
                }
                if !names.contains(&former) {
                    names.push(former);
                }
            }
        }
        Ok(None)
    }

    /// The name that was given to this one since, today.
    pub fn renamed_to(&self, name: &str) -> Result<Option<String>, BrewError> {
        self.db
            .prepare_cached("SELECT target FROM other_name WHERE kind = 'renamed' AND name = ?1")
            .and_then(|mut s| s.query_row([name], |r| r.get(0)).optional())
            .map_err(|e| failed(&e))
    }

    /// The names that were given up for this one.
    pub fn formerly(&self, name: &str) -> Result<Vec<String>, BrewError> {
        self.db
            .prepare_cached("SELECT name FROM other_name WHERE kind = 'renamed' AND target = ?1")
            .and_then(|mut s| s.query_map([name], |r| r.get(0))?.collect())
            .map_err(|e| failed(&e))
    }

    /// Whether Homebrew publishes no catalog any more for this system, an Intel Mac, or did not
    /// give it: this one is empty and says nothing of today, beside the last one.
    pub fn is_void(&self) -> Result<bool, BrewError> {
        let casks = "SELECT EXISTS (SELECT 1 FROM cask)";
        Ok(self.last.is_some()
            && self.is_empty()?
            && !(self.db.query_row(casks, [], |r| r.get(0))).map_err(|e| failed(&e))?)
    }

    /// The catalog that `formula`, which this one gave, is of.
    pub fn source_of(&self, formula: &BrewFormula) -> &Index {
        self.last()
            .filter(|_| formula.last.is_some())
            .unwrap_or(self)
    }

    /// Whether what is given is that of the last catalog for Intel Macs too.
    pub fn takes_last(&self) -> bool {
        self.asked().is_some()
    }

    /// What Homebrew says today of a package that this one gave, perhaps as it was then.
    pub fn of_today(&self, formula: &BrewFormula) -> Result<Option<BrewFormula>, BrewError> {
        self.published(&formula.name)
    }

    /// What the catalog of today says of this version of a package, if it is the one it has.
    /// Where it has no compiled one any more, the last catalog for Intel Macs may: only that is
    /// taken from it, for the rest was perhaps corrected since.
    pub fn describes(&self, name: &str, version: &str) -> Result<Option<BrewFormula>, BrewError> {
        let Some(mut now) = self.published(name)?.filter(|f| f.version == version) else {
            return Ok(None);
        };
        if now.bottle.is_none()
            && let Some(then) = self.described_last(name, version)?
        {
            (now.bottle, now.last) = (then.bottle, then.last);
        }
        Ok(Some(now))
    }

    /// What the last catalog for Intel Macs says of this version, for who has nothing nearer.
    pub fn described_last(
        &self,
        name: &str,
        version: &str,
    ) -> Result<Option<BrewFormula>, BrewError> {
        let last = self.last().map(|last| last.published(name)).transpose()?;
        Ok(last.flatten().filter(|f| f.version == version))
    }

    /// Whether the package of today of this name can be installed, with all it needs.
    fn installs(&self, name: &str, today: &str) -> Result<bool, BrewError> {
        let known = self.last.as_ref().map(|last| &last.installs);
        let of = |name: &str| known.and_then(|known| known.borrow().get(name).copied());
        if let Some(installs) = of(name) {
            return Ok(installs);
        }
        let mut seen = HashSet::new();
        let mut waiting = vec![name.to_owned()];
        let mut installs = true;
        while let Some(name) = waiting.pop() {
            if of(&name) == Some(true) || !seen.insert(name.clone()) {
                continue;
            }
            let formula = self.published(&name)?.filter(|f| f.is_offered(today));
            let Some(formula) = formula.filter(|_| of(&name).is_none()) else {
                installs = false;
                break;
            };
            waiting.extend(formula.dependencies);
        }
        if let Some(known) = known {
            let mut known = known.borrow_mut();
            match installs {
                true => known.extend(seen.into_iter().map(|name| (name, true))),
                // Of the others nothing is known: one of them is in the way.
                false => drop(known.insert(name.to_owned(), false)),
            }
        }
        Ok(installs)
    }

    /// When Homebrew made this catalog (seconds since 1970).
    pub fn is_dated(&self) -> bool {
        self.dated
    }

    pub fn generated_at(&self) -> i64 {
        self.generated_at
    }

    /// The version of Homebrew that made this catalog.
    pub fn homebrew_version(&self) -> &str {
        &self.homebrew_version
    }

    /// What the catalog says of how `name` is made: nothing when [`Index::is_dated`].
    pub fn as_published(&self, name: &str) -> Result<Published, BrewError> {
        if self.dated {
            return Ok(Published::default());
        }
        let query = "SELECT data FROM published WHERE name = ?1";
        let data = self.db.query_row(query, [name], |r| r.get::<_, Vec<u8>>(0));
        let data = data
            .optional()
            .map_err(|e| BrewError::Catalog(e.to_string()))?;
        Ok(data
            .and_then(|data| Published::unpacked(&data))
            .unwrap_or_default())
    }

    pub fn len(&self) -> Result<usize, BrewError> {
        self.db
            .query_row("SELECT count(*) FROM formula", [], |r| r.get::<_, i64>(0))
            .map(|n| usize::try_from(n).unwrap_or(0))
            .map_err(|e| failed(&e))
    }

    pub fn is_empty(&self) -> Result<bool, BrewError> {
        Ok(self.len()? == 0)
    }

    /// The formula of exactly this name.
    pub fn get(&self, name: &str) -> Result<Option<BrewFormula>, BrewError> {
        if let Some((last, today)) = self.asked()
            && !self.installs(name, today)?
            && let Some(formula) = last.published(name)?
        {
            return Ok(Some(formula));
        }
        self.published(name)
    }

    /// The last catalog for Intel Macs, when what is in it was asked for, and the day it is.
    fn asked(&self) -> Option<(&Index, &str)> {
        let last = self.last.as_ref()?;
        Some((&last.index, last.asked.as_deref()?))
    }

    /// The formula of exactly this name in this catalog.
    fn published(&self, name: &str) -> Result<Option<BrewFormula>, BrewError> {
        let data: Option<String> = self
            .db
            .prepare_cached("SELECT data FROM formula WHERE name = ?1")
            .and_then(|mut s| s.query_row([name], |r| r.get(0)).optional())
            .map_err(|e| failed(&e))?;
        data.map(|text| {
            let mut formula: BrewFormula = serde_json::from_str(&text)
                .map_err(|e| BrewError::Index(format!("{name}: {e}")))?;
            formula.clean();
            Ok(formula)
        })
        .transpose()
    }

    /// What `name` leads to: a formula, one of its other names, its former name.
    /// `homebrew/core/<name>` is `<name>`.
    pub fn resolve(&self, name: &str) -> Result<Lookup, BrewError> {
        let found = self.leads_to(name)?;
        let Some((last, today)) = self.asked() else {
            return Ok(found);
        };
        match &found {
            Lookup::Formula(formula) | Lookup::Renamed { formula, .. }
                if formula.last.is_none() && !self.installs(&formula.name, today)? => {}
            Lookup::Unknown => {}
            _ => return Ok(found),
        }
        // A name can have been that of another one then, or of one that is gone since.
        Ok(match last.leads_to(name)? {
            Lookup::Unknown => match self.former_in(last, name)? {
                Some(formula) => Lookup::Formula(Box::new(formula)),
                None => found,
            },
            theirs => theirs,
        })
    }

    fn leads_to(&self, name: &str) -> Result<Lookup, BrewError> {
        let name = name.trim().to_lowercase();
        let name = name
            .strip_prefix("homebrew/core/")
            .or_else(|| name.strip_prefix("homebrew/"))
            .unwrap_or(&name);
        if let Some(formula) = self.get(name)? {
            return Ok(Lookup::Formula(Box::new(formula)));
        }
        let other: Option<(String, String)> = self
            .db
            .prepare_cached("SELECT kind, target FROM other_name WHERE name = ?1")
            .and_then(|mut s| {
                s.query_row([name], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()
            })
            .map_err(|e| failed(&e))?;
        let Some((kind, target)) = other else {
            return Ok(Lookup::Unknown);
        };
        if kind == "moved" {
            // Another source has it, and it is no application.
            if target != "homebrew/cask" && !target.starts_with("homebrew/cask/") {
                return Ok(Lookup::Unknown);
            }
            // `homebrew/cask` (same name) or `homebrew/cask/<name>`.
            let token = target.split('/').nth(2).unwrap_or(name);
            return Ok(Lookup::Cask(token.to_owned()));
        }
        Ok(match self.get(&target)? {
            Some(formula) if kind == "renamed" => Lookup::Renamed {
                formula: Box::new(formula),
                former: name.to_owned(),
            },
            Some(formula) => Lookup::Formula(Box::new(formula)),
            None => Lookup::Unknown,
        })
    }

    /// The formulas, or the casks, that were renamed: by its former name, the name each has
    /// now, or had after it. A former name that another one has now is not of these.
    pub fn renamed(&self, casks: bool) -> Result<BTreeMap<String, String>, BrewError> {
        let (others, all, name) = match casks {
            true => ("cask_other_name", "cask", "token"),
            false => ("other_name", "formula", "name"),
        };
        self.db
            .prepare_cached(&format!(
                "SELECT name, target FROM {others}
                 WHERE kind = 'renamed' AND name NOT IN (SELECT {name} FROM {all})"
            ))
            .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
            .map_err(|e| failed(&e))
    }

    /// Whether Homebrew publishes a formula, or a cask, of this name that FERRO could not
    /// read. Its other names lead to it too.
    pub fn unread(&self, name: &str, cask: bool) -> Result<bool, BrewError> {
        let table = if cask {
            "cask_other_name"
        } else {
            "other_name"
        };
        self.db
            .prepare_cached(&format!(
                "SELECT EXISTS (SELECT 1 FROM {table} WHERE kind = 'unread' AND name IN
                     (?1, (SELECT target FROM {table} WHERE name = ?1)))"
            ))
            .and_then(|mut s| s.query_row([name], |r| r.get(0)))
            .map_err(|e| failed(&e))
    }

    /// Those named and everything they need to run, dependencies first: the order
    /// they are installed in.
    pub fn closure(&self, names: &[String]) -> Result<Vec<BrewFormula>, BrewError> {
        self.closure_but(names, |_| false)
    }

    /// The same, without what is needed by those of which `other` says that another package
    /// is there under their name.
    pub fn closure_but(
        &self,
        names: &[String],
        other: impl Fn(&BrewFormula) -> bool,
    ) -> Result<Vec<BrewFormula>, BrewError> {
        enum Visit {
            Enter(String, Option<String>),
            Leave(Box<BrewFormula>),
        }
        let mut order = Vec::new();
        let mut seen = HashSet::new();
        // A stack of its own: the graph is as deep as Homebrew makes it.
        let mut stack: Vec<Visit> = names
            .iter()
            .rev()
            .map(|n| Visit::Enter(n.clone(), None))
            .collect();
        while let Some(visit) = stack.pop() {
            match visit {
                Visit::Leave(formula) => order.push(*formula),
                Visit::Enter(name, needed_by) => {
                    if !seen.insert(name.clone()) {
                        continue;
                    }
                    let formula = self.get(&name)?.ok_or_else(|| BrewError::Missing {
                        name: name.clone(),
                        needed_by,
                    })?;
                    let dependencies = match other(&formula) {
                        true => Vec::new(),
                        false => formula.dependencies.clone(),
                    };
                    stack.push(Visit::Leave(Box::new(formula)));
                    for dependency in dependencies.into_iter().rev() {
                        stack.push(Visit::Enter(dependency, Some(name.clone())));
                    }
                }
            }
        }
        Ok(order)
    }

    /// The formulas matching `query` in their name, their other names or their
    /// description: names first. Those that no longer install are left out.
    ///
    /// On an Intel Mac, those of which there is only the last one compiled for these Macs are
    /// found too, and say so.
    pub fn search(&self, query: &str, today: &str, limit: usize) -> Result<Vec<Hit>, BrewError> {
        let mut found = self.search_here(query, today, limit)?;
        if let Some((last, day)) = self.last().zip(self.last_day()) {
            let mut here: Vec<(i64, Hit)> = Vec::new();
            let mut then = last.search_here(query, &day, limit)?;
            // By the name it has today, which nothing of that day says.
            if let Some(formula) = self.last_of(query, today)?
                && !then.iter().any(|(_, hit)| hit.name == formula.name)
            {
                let of_it = last.search_here(&formula.name, &day, limit)?;
                then.extend(
                    of_it
                        .into_iter()
                        .filter(|(_, hit)| hit.name == formula.name),
                );
            }
            for (rank, mut hit) in then {
                if self.last_of(&hit.name, today)?.is_some() {
                    hit.last = Some(day.clone());
                    here.push((rank, hit));
                }
            }
            for (rank, mut hit) in found {
                // Of those that need another one that is no longer compiled, the last one too.
                if let Some(then) = self.last_of(&hit.name, today)? {
                    if here.iter().any(|(_, there)| there.name == then.name) {
                        continue;
                    }
                    (hit.version, hit.last) = (then.version, then.last);
                }
                here.push((rank, hit));
            }
            here.sort_by(|(a, x), (b, y)| {
                let key = |rank, hit: &Hit| (rank, hit.name.len());
                (key(*a, x), &x.name).cmp(&(key(*b, y), &y.name))
            });
            here.truncate(limit);
            found = here;
        }
        Ok(found.into_iter().map(|(_, hit)| hit).collect())
    }

    /// Those of this catalog, and how near each is.
    fn search_here(
        &self,
        query: &str,
        today: &str,
        limit: usize,
    ) -> Result<Vec<(i64, Hit)>, BrewError> {
        let query = query.trim().to_lowercase();
        let escaped = escaped(&query);
        let found = self
            .db
            .prepare_cached(
                "SELECT name, version, description, data, CASE
                     WHEN name = ?2 THEN 0
                     WHEN name IN (SELECT target FROM other_name WHERE name = ?2) THEN 1
                     WHEN name LIKE ?4 ESCAPE '\\' THEN 2
                     WHEN name LIKE ?1 ESCAPE '\\' THEN 3
                     ELSE 4 END AS rank FROM formula
                 WHERE (disabled_on IS NULL OR disabled_on > ?3) AND usable
                   AND (name LIKE ?1 ESCAPE '\\' OR lower(description) LIKE ?1 ESCAPE '\\'
                        OR name IN (SELECT target FROM other_name
                                    WHERE kind = 'alias' AND name LIKE ?1 ESCAPE '\\'))
                 ORDER BY rank, length(name), name
                 LIMIT ?5",
            )
            .and_then(|mut statement| {
                statement
                    .query_map(
                        rusqlite::params![
                            format!("%{escaped}%"),
                            query,
                            today,
                            format!("{escaped}%"),
                            i64::try_from(limit).unwrap_or(i64::MAX)
                        ],
                        |row| Ok((row.get(4)?, hit(row)?)),
                    )?
                    .collect::<rusqlite::Result<Vec<(i64, _)>>>()
            })
            .map_err(|e| failed(&e))?;
        let (ranks, found): (Vec<_>, Vec<_>) = found.into_iter().unzip();
        let marked = marked(found, |mut formula: BrewFormula| {
            formula.clean();
            leaving::formula(self, &formula, today)
        });
        Ok(ranks.into_iter().zip(marked).collect())
    }

    /// Why the formula, or the cask, of exactly this name is not offered: Homebrew disabled
    /// it, by what day and for what reason. Nothing when the name is also that of one that is.
    pub fn refused(
        &self,
        name: &str,
        (formulas, casks): (bool, bool),
        today: &str,
    ) -> Result<Option<String>, BrewError> {
        let name = name.trim().to_lowercase();
        let mut refused = None;
        if formulas
            && let Lookup::Formula(formula) | Lookup::Renamed { formula, .. } =
                self.resolve(&name)?
        {
            match formula.disabled.as_ref() {
                // There is the last one for Intel Macs, which is found.
                Some(_) if self.last_of(&name, today)?.is_some() => return Ok(None),
                Some(disabled) if formula.is_disabled(today) => {
                    refused = (formula.name == name).then(|| leaving::refused(disabled));
                }
                _ => return Ok(None),
            }
        }
        if casks
            && let CaskLookup::Cask(cask) | CaskLookup::Renamed { cask, .. } =
                self.resolve_cask(&name)?
        {
            match cask.disabled.as_ref() {
                Some(disabled) if cask.is_disabled(today) => {
                    let why = || (cask.token == name).then(|| leaving::refused(disabled));
                    refused = refused.or_else(why);
                }
                _ => return Ok(None),
            }
        }
        Ok(refused)
    }

    /// The cask of exactly this name.
    pub fn cask(&self, token: &str) -> Result<Option<CaskEntry>, BrewError> {
        let data: Option<String> = self
            .db
            .prepare_cached("SELECT data FROM cask WHERE token = ?1")
            .and_then(|mut s| s.query_row([token], |r| r.get(0)).optional())
            .map_err(|e| failed(&e))?;
        data.map(|text| {
            let mut cask: CaskEntry = serde_json::from_str(&text)
                .map_err(|e| BrewError::Index(format!("{token}: {e}")))?;
            cask.clean();
            Ok(cask)
        })
        .transpose()
    }

    /// What `name` leads to: a cask, its former name, a formula it became.
    /// `homebrew/cask/<token>` is `<token>`.
    pub fn resolve_cask(&self, name: &str) -> Result<CaskLookup, BrewError> {
        let name = name.trim().to_lowercase();
        let name = name.strip_prefix("homebrew/cask/").unwrap_or(&name);
        if let Some(cask) = self.cask(name)? {
            return Ok(CaskLookup::Cask(Box::new(cask)));
        }
        let other: Option<(String, String)> = self
            .db
            .prepare_cached("SELECT kind, target FROM cask_other_name WHERE name = ?1")
            .and_then(|mut s| {
                s.query_row([name], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()
            })
            .map_err(|e| failed(&e))?;
        let Some((kind, target)) = other else {
            return Ok(CaskLookup::Unknown);
        };
        if kind == "renamed" {
            return Ok(match self.cask(&target)? {
                Some(cask) => CaskLookup::Renamed {
                    cask: Box::new(cask),
                    former: name.to_owned(),
                },
                None => CaskLookup::Unknown,
            });
        }
        // `homebrew/core` (same name) or `homebrew/core/<name>`.
        Ok(match target.strip_prefix("homebrew/core") {
            Some("") => CaskLookup::Formula(name.to_owned()),
            Some(rest) if rest.starts_with('/') => CaskLookup::Formula(rest[1..].to_owned()),
            _ => CaskLookup::Unknown,
        })
    }

    /// The casks matching `query` in their token, their names or their description:
    /// tokens first. Those that are not for this system or that Homebrew disabled are
    /// left out.
    pub fn search_casks(
        &self,
        query: &str,
        today: &str,
        limit: usize,
    ) -> Result<Vec<Hit>, BrewError> {
        let query = query.trim().to_lowercase();
        let escaped = escaped(&query);
        let found = self
            .db
            .prepare_cached(
                "SELECT token, version, description, data FROM cask
                 WHERE (disabled_on IS NULL OR disabled_on > ?5) AND usable
                   AND (token LIKE ?1 ESCAPE '\\' OR lower(names) LIKE ?1 ESCAPE '\\'
                        OR lower(description) LIKE ?1 ESCAPE '\\')
                 ORDER BY CASE
                     WHEN token = ?2 THEN 0
                     WHEN lower(names) = ?2 THEN 1
                     WHEN token LIKE ?3 ESCAPE '\\' THEN 2
                     WHEN token LIKE ?1 ESCAPE '\\' THEN 3
                     WHEN lower(names) LIKE ?1 ESCAPE '\\' THEN 4
                     ELSE 5 END, length(token), token
                 LIMIT ?4",
            )
            .and_then(|mut statement| {
                statement
                    .query_map(
                        rusqlite::params![
                            format!("%{escaped}%"),
                            query,
                            format!("{escaped}%"),
                            i64::try_from(limit).unwrap_or(i64::MAX),
                            today
                        ],
                        hit,
                    )?
                    .collect()
            })
            .map_err(|e| failed(&e))?;
        Ok(marked(found, |mut cask: CaskEntry| {
            cask.clean();
            leaving::cask(self, &cask, today)
        }))
    }

    /// The formulas that provide `command`.
    pub fn providers(&self, command: &str) -> Result<Vec<String>, BrewError> {
        self.db
            .prepare_cached(
                "SELECT formula FROM command WHERE name = ?1 ORDER BY length(formula), formula",
            )
            .and_then(|mut s| s.query_map([command], |r| r.get(0))?.collect())
            .map_err(|e| failed(&e))
    }

    /// Every name of an application or a font.
    pub fn tokens(&self) -> Result<Vec<String>, BrewError> {
        self.db
            .prepare_cached("SELECT token FROM cask ORDER BY token")
            .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
            .map_err(|e| failed(&e))
    }

    /// Every name, for suggestions.
    pub fn names(&self) -> Result<Vec<String>, BrewError> {
        let mut names: Vec<String> = self
            .db
            .prepare_cached("SELECT name FROM formula ORDER BY name")
            .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
            .map_err(|e| failed(&e))?;
        if let Some((last, _)) = self.asked() {
            names.extend(last.names()?);
            names.sort();
            names.dedup();
        }
        Ok(names)
    }
}

fn fill(path: &Path, catalog: &Catalog, tag: &Tag) -> rusqlite::Result<()> {
    let mut db = Connection::open(path)?;
    // Written aside then moved: nothing to protect from a crash while it is made.
    db.execute_batch(
        "PRAGMA journal_mode = OFF; PRAGMA synchronous = OFF;
         CREATE TABLE catalog (tag TEXT NOT NULL, generated_at INTEGER NOT NULL,
                               homebrew TEXT NOT NULL);
         CREATE TABLE formula (
             name TEXT PRIMARY KEY, version TEXT NOT NULL, description TEXT NOT NULL,
             usable INTEGER NOT NULL, disabled_on TEXT, data TEXT NOT NULL
         ) WITHOUT ROWID;
         CREATE TABLE other_name (
             name TEXT PRIMARY KEY, kind TEXT NOT NULL, target TEXT NOT NULL
         ) WITHOUT ROWID;
         CREATE TABLE command (
             name TEXT NOT NULL, formula TEXT NOT NULL, PRIMARY KEY (name, formula)
         ) WITHOUT ROWID;
         CREATE TABLE cask (
             token TEXT PRIMARY KEY, version TEXT NOT NULL, names TEXT NOT NULL,
             description TEXT NOT NULL, usable INTEGER NOT NULL, disabled_on TEXT,
             data TEXT NOT NULL
         ) WITHOUT ROWID;
         CREATE TABLE cask_other_name (
             name TEXT PRIMARY KEY, kind TEXT NOT NULL, target TEXT NOT NULL
         ) WITHOUT ROWID;
         CREATE TABLE published (name TEXT PRIMARY KEY, data BLOB NOT NULL);",
    )?;
    let transaction = db.transaction()?;
    {
        transaction.execute(
            "INSERT INTO catalog VALUES (?1, ?2, ?3)",
            rusqlite::params![tag.as_str(), catalog.generated_at, catalog.homebrew_version],
        )?;
        let mut formula = transaction.prepare("INSERT INTO formula VALUES (?1,?2,?3,?4,?5,?6)")?;
        let mut command = transaction.prepare("INSERT OR IGNORE INTO command VALUES (?1,?2)")?;
        for f in &catalog.formulas {
            let data = serde_json::to_string(f)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            formula.execute(rusqlite::params![
                f.name,
                f.version,
                f.description,
                f.bottle.is_some() && !f.incompatible,
                f.disabled.as_ref().map(|d| &d.date),
                data
            ])?;
            for executable in &f.executables {
                command.execute([executable, &f.name])?;
            }
        }
        let mut published = transaction.prepare("INSERT INTO published VALUES (?1,?2)")?;
        for (name, one) in &catalog.published {
            let data = one
                .packed()
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            published.execute(rusqlite::params![name, data])?;
        }
        let mut other =
            transaction.prepare("INSERT OR IGNORE INTO other_name VALUES (?1,?2,?3)")?;
        let kinds: [(&str, &BTreeMap<String, String>); 3] = [
            ("alias", &catalog.aliases),
            ("renamed", &catalog.renames),
            ("moved", &catalog.migrations),
        ];
        for (kind, names) in kinds {
            for (name, target) in names {
                other.execute([name.as_str(), kind, target])?;
            }
        }
        // Leading nowhere: for an earlier FERRO too, they are not known.
        for name in &catalog.unread {
            other.execute([name.as_str(), "unread", ""])?;
        }
        let mut cask = transaction.prepare("INSERT INTO cask VALUES (?1,?2,?3,?4,?5,?6,?7)")?;
        for c in &catalog.casks {
            let data = serde_json::to_string(c)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            cask.execute(rusqlite::params![
                c.token,
                c.version,
                c.names.join("\n"),
                c.description,
                !c.incompatible,
                c.disabled.as_ref().map(|d| &d.date),
                data
            ])?;
        }
        let mut other =
            transaction.prepare("INSERT OR IGNORE INTO cask_other_name VALUES (?1,?2,?3)")?;
        for (kind, names) in [
            ("renamed", &catalog.cask_renames),
            ("moved", &catalog.cask_migrations),
        ] {
            for (name, target) in names {
                other.execute([name.as_str(), kind, target])?;
            }
        }
        for token in &catalog.unread_casks {
            other.execute([token.as_str(), "unread", ""])?;
        }
    }
    transaction.commit()?;
    db.pragma_update(None, "user_version", FORMAT)?;
    db.close().map_err(|(_, e)| e)
}

#[cfg(test)]
mod tests {
    use ferro_model::{Arch, Os, Platform};
    use ferro_testkit::TempDir;

    use super::*;

    fn index() -> (TempDir, Index) {
        let tag = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
        let catalog = Catalog::read(
            include_str!("../tests/fixtures/packages.x86_64_linux.json"),
            &tag,
        )
        .unwrap();
        let dir = TempDir::new("brew-index");
        let path = dir.path().join("catalog/linux.db");
        assert!(Index::open(&path, &tag).unwrap().is_none());
        Index::write(&path, &catalog, &tag).unwrap();
        let index = Index::open(&path, &tag).unwrap().unwrap();
        // Another system's, or not a database: none.
        let mac = Tag::of(Platform::new(Os::Macos, Arch::Aarch64), Some("26")).unwrap();
        assert!(Index::open(&path, &mac).unwrap().is_none());
        std::fs::write(
            dir.path().join("broken.db"),
            "not a database at all, really",
        )
        .unwrap();
        assert!(
            Index::open(&dir.path().join("broken.db"), &tag)
                .unwrap()
                .is_none()
        );
        (dir, index)
    }

    /// Without what it takes to compile a package, and good for all the rest.
    #[test]
    fn the_catalog_of_an_earlier_version_goes_on() {
        let (dir, index) = index();
        assert!(!index.is_dated());
        assert_ne!(
            index.as_published("openssl@4").unwrap(),
            Published::default()
        );
        let tag = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
        let path = dir.path().join("catalog/linux.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("DROP TABLE published").unwrap();
        let before = Index::open(&path, &tag).unwrap().unwrap();
        assert!(before.is_dated());
        assert_eq!(before.len().unwrap(), index.len().unwrap());
        assert_eq!(
            before.as_published("openssl@4").unwrap(),
            Published::default()
        );
    }

    #[test]
    fn a_formula_is_found_by_any_of_its_names() {
        let (_dir, index) = index();
        assert_eq!(index.len().unwrap(), 14);
        let name = |lookup| match lookup {
            Lookup::Formula(f) => f.name,
            other => panic!("{other:?}"),
        };
        assert_eq!(name(index.resolve("jq").unwrap()), "jq");
        assert_eq!(name(index.resolve("homebrew/core/jq").unwrap()), "jq");
        assert_eq!(name(index.resolve("openssl").unwrap()), "openssl@4");
        assert_eq!(name(index.resolve("Python3").unwrap()), "python@3.15");
        assert!(matches!(
            index.resolve("wcurl").unwrap(),
            Lookup::Renamed { formula, former } if formula.name == "curl" && former == "wcurl"
        ));
        assert_eq!(
            index.resolve("azure-cli").unwrap(),
            Lookup::Cask("azure-cli".into())
        );
        assert_eq!(index.resolve("nothing").unwrap(), Lookup::Unknown);
    }

    #[test]
    fn dependencies_come_first_and_once() {
        let (_dir, index) = index();
        let order: Vec<String> = index
            .closure(&["jq".into(), "openssl@4".into(), "oniguruma".into()])
            .unwrap()
            .into_iter()
            .map(|f| f.name)
            .collect();
        assert_eq!(order, ["oniguruma", "jq", "ca-certificates", "openssl@4"]);
        // One that the catalog lacks is said, with what needs it.
        let error = index.closure(&["curl".into()]).unwrap_err().to_string();
        assert!(error.contains("curl needs"), "{error}");
    }

    /// As the FERRO before the texts were cleaned made them, with the same tables.
    #[test]
    fn an_older_index_commands_no_terminal_either() {
        let raw = "A \u{1b}[2Jtool";
        let retired = || {
            Some(crate::Retired {
                date: "2026-01-01".to_owned(),
                because: raw.to_owned(),
                replacement: Some(raw.to_owned()),
            })
        };
        let formula = BrewFormula {
            name: "tool".to_owned(),
            version: "1".to_owned(),
            description: raw.to_owned(),
            homepage: raw.to_owned(),
            license: Some(raw.to_owned()),
            keg_only: Some(raw.to_owned()),
            caveats: Some(raw.to_owned()),
            conflicts: vec![("other".to_owned(), raw.to_owned())],
            bottle: Some(crate::Bottle {
                sha256: "0".repeat(64),
                cellar: ":any".to_owned(),
                tag: None,
            }),
            deprecated: retired(),
            ..BrewFormula::default()
        };
        let cask = CaskEntry {
            token: "tool-app".to_owned(),
            version: "1".to_owned(),
            names: vec![raw.to_owned()],
            description: raw.to_owned(),
            homepage: raw.to_owned(),
            caveats: Some(raw.to_owned()),
            deprecated: retired(),
            ..CaskEntry::default()
        };
        let tag = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
        let catalog = Catalog {
            formulas: vec![formula],
            casks: vec![cask],
            ..Catalog::default()
        };
        let dir = TempDir::new("brew-index-raw");
        let path = dir.path().join("index.db");
        Index::write(&path, &catalog, &tag).unwrap();
        let index = Index::open(&path, &tag).unwrap().unwrap();
        let all = [
            format!("{:?}", index.get("tool").unwrap().unwrap()),
            format!("{:?}", index.cask("tool-app").unwrap().unwrap()),
            format!("{:?}", index.search("tool", "2026-12-23", 10).unwrap()),
            format!(
                "{:?}",
                index.search_casks("tool", "2026-12-23", 10).unwrap()
            ),
        ];
        for text in all {
            assert!(
                text.contains("[2Jtool") && !text.contains("u{1b}"),
                "{text}"
            );
        }
    }

    #[test]
    fn a_search_puts_names_first() {
        let (_dir, index) = index();
        let names = |query: &str| -> Vec<String> {
            index
                .search(query, "2026-12-23", 10)
                .unwrap()
                .into_iter()
                .map(|h| h.name)
                .collect()
        };
        assert_eq!(names("jq"), ["jq"]);
        assert_eq!(names("python"), ["python@3.15"]);
        assert_eq!(names("json"), ["jq"]);
        assert!(names("%").is_empty());
        assert_eq!(index.providers("psql").unwrap(), ["postgresql@18"]);
    }

    #[test]
    fn a_cask_is_found_by_any_of_its_names() {
        let tag = Tag::of(Platform::new(Os::Macos, Arch::Aarch64), Some("26")).unwrap();
        let text = include_str!("../tests/fixtures/casks.arm64_tahoe.json");
        let mut catalog = Catalog::read(text, &tag).unwrap();
        // The search looks at the calendar: days that are past, or to come, for long.
        for cask in &mut catalog.casks {
            if let Some(disabled) = &mut cask.disabled {
                let past = cask.token != "dotnet-sdk@10";
                disabled.date = if past { "2001-01-01" } else { "2999-01-01" }.to_owned();
            }
        }
        let dir = TempDir::new("brew-index-casks");
        let path = dir.path().join("mac.db");
        Index::write(&path, &catalog, &tag).unwrap();
        let index = Index::open(&path, &tag).unwrap().unwrap();

        // Nothing is lost on the way.
        for cask in &catalog.casks {
            assert_eq!(index.cask(&cask.token).unwrap().as_ref(), Some(cask));
        }
        assert!(matches!(
            index.resolve_cask("Homebrew/cask/firefox").unwrap(),
            CaskLookup::Cask(cask) if cask.token == "firefox"
        ));
        assert!(matches!(
            index.resolve_cask("docker").unwrap(),
            CaskLookup::Renamed { cask, former }
                if cask.token == "docker-desktop" && former == "docker"
        ));
        let formula = |name: &str| CaskLookup::Formula(name.to_owned());
        assert_eq!(index.resolve_cask("pandoc").unwrap(), formula("pandoc"));
        assert_eq!(
            index.resolve_cask("openshift-client").unwrap(),
            formula("openshift-cli")
        );
        assert_eq!(index.resolve_cask("jq").unwrap(), CaskLookup::Unknown);

        let tokens = |query: &str| -> Vec<String> {
            let hits = index.search_casks(query, "2026-12-23", 10).unwrap();
            hits.into_iter().map(|h| h.name).collect()
        };
        assert_eq!(tokens("VS Code"), ["visual-studio-code"]);
        assert_eq!(tokens("fira"), ["font-fira-code"]);
        assert_eq!(tokens("dotnet"), ["dotnet-sdk@10"]);
        // Disabled, for another system, not a pattern.
        assert!(tokens("7777").is_empty() && tokens("koreader").is_empty());
        assert!(tokens("%").is_empty());
        // Formulas are not mixed with them.
        assert_eq!(index.len().unwrap(), 0);
    }

    const TODAY: &str = "2026-12-23";

    fn one(name: &str, version: &str, needs: &[&str]) -> BrewFormula {
        BrewFormula {
            name: name.into(),
            version: version.into(),
            description: "video".into(),
            dependencies: needs.iter().map(|n| (*n).to_owned()).collect(),
            bottle: Some(crate::Bottle {
                sha256: "0".repeat(64),
                cellar: ":any".into(),
                tag: None,
            }),
            ..BrewFormula::default()
        }
    }

    /// What Homebrew publishes no compiled package of any more.
    fn bare(name: &str, version: &str, needs: &[&str]) -> BrewFormula {
        BrewFormula {
            bottle: None,
            ..one(name, version, needs)
        }
    }

    /// The catalog of today of an Intel Mac, and the last one beside it.
    fn both(dir: &TempDir, now: Vec<BrewFormula>, then: Vec<BrewFormula>) -> Index {
        let tag = Tag::parse("sonoma").unwrap();
        let write = |name: &str, catalog: &Catalog| {
            let path = dir.path().join(name);
            Index::write(&path, catalog, &tag).unwrap();
            Index::open(&path, &tag).unwrap().unwrap()
        };
        let then = then.into_iter().map(|formula| BrewFormula {
            last: Some("2026-08-27".into()),
            ..formula
        });
        let last = Catalog {
            generated_at: 1_787_864_664,
            homebrew_version: "6.0.20".into(),
            formulas: then.collect(),
            aliases: [("old".to_owned(), "gone".to_owned())].into(),
            ..Catalog::default()
        };
        let today = Catalog {
            generated_at: 1_797_000_000,
            homebrew_version: "7".into(),
            formulas: now,
            renames: [("before", "tool"), ("well", "fine")]
                .map(|(former, now)| (former.to_owned(), now.to_owned()))
                .into(),
            ..Catalog::default()
        };
        write("today.db", &today).with_last(Some(write("last.db", &last)))
    }

    #[test]
    fn the_last_ones_for_intel_macs_are_given_to_who_asks_and_whole() {
        let dir = TempDir::new("brew-last");
        let now = vec![
            one("script", "9", &["runs"]),
            bare("runs", "9", &[]),
            one("data", "9", &[]),
            bare("tool", "9", &["data"]),
            bare("new", "1", &[]),
        ];
        let then = vec![
            one("script", "1", &["runs"]),
            one("runs", "1", &["data"]),
            one("data", "1", &[]),
            one("tool", "1", &["data", "gone"]),
            one("gone", "1", &[]),
        ];
        let index = both(&dir, now, then);
        let version = |index: &Index, name: &str| match index.resolve(name).unwrap() {
            Lookup::Formula(f) | Lookup::Renamed { formula: f, .. } => {
                assert_eq!(
                    index.source_of(&f).generated_at() == 1_787_864_664,
                    f.last.is_some()
                );
                f.version
            }
            _ => "-".to_owned(),
        };
        let all = [
            "script", "runs", "data", "tool", "before", "new", "gone", "old",
        ];
        let versions = |index: &Index| all.map(|name| version(index, name)).join(" ");
        // Nobody asked: it is the catalog of today, and nothing else.
        assert_eq!(versions(&index), "9 9 9 9 9 1 - -");
        assert!(!index.takes_last() && index.names().unwrap().len() == 5);
        let last = |name: &str| index.last_of(name, TODAY).unwrap().map(|f| f.version);
        assert_eq!(last("tool").as_deref(), Some("1"));
        assert_eq!(last("script").as_deref(), Some("1"));
        assert_eq!((last("data"), last("new")), (None, None));

        // Asked for: whole, but for what installs today with all it needs.
        let index = index.taking_last(TODAY);
        assert_eq!(versions(&index), "1 1 9 1 1 1 1 1");
        assert!(index.takes_last() && index.names().unwrap().len() == 6);
        let closure = index.closure(&["tool".to_owned()]).unwrap();
        let closure: Vec<_> = closure.iter().map(|f| (&*f.name, &*f.version)).collect();
        assert_eq!(closure, [("data", "9"), ("gone", "1"), ("tool", "1")]);
        let of_today = |name: &str| {
            let given = index.get(name).unwrap().unwrap();
            index.of_today(&given).unwrap().map(|f| f.version)
        };
        assert_eq!(
            (of_today("tool"), of_today("gone")),
            (Some("9".into()), None)
        );
    }

    /// Whoever never asked for the last ones has these too.
    #[test]
    fn what_is_said_today_of_a_version_is_what_describes_it() {
        let dir = TempDir::new("brew-last-describes");
        let corrected = |formula| BrewFormula {
            caveats: Some("as it is said today".into()),
            ..formula
        };
        let now = vec![
            corrected(bare("tool", "1", &["data"])),
            corrected(one("data", "1", &[])),
            corrected(bare("other", "2", &[])),
        ];
        let then = vec![
            BrewFormula {
                caveats: Some("as it was said".into()),
                ..one("tool", "1", &[])
            },
            one("data", "1", &[]),
            one("other", "1", &[]),
        ];
        let index = both(&dir, now.clone(), then.clone());
        let described = |name: &str, version: &str| index.describes(name, version).unwrap();
        // Only the file is that of the last one: today there is none.
        let tool = BrewFormula {
            bottle: then[0].bottle.clone(),
            last: Some("2026-08-27".into()),
            ..now[0].clone()
        };
        assert_eq!(described("tool", "1"), Some(tool));
        assert_eq!(described("data", "1").as_ref(), Some(&now[1]));
        assert_eq!(described("other", "2").as_ref(), Some(&now[2]));
        assert_eq!(described("other", "1"), None);
        let last = |version: &str| index.described_last("other", version).unwrap();
        assert_eq!(last("1").unwrap().last.as_deref(), Some("2026-08-27"));
        assert_eq!(last("2"), None);
    }

    #[test]
    fn one_that_was_renamed_since_is_found_by_its_name_of_today() {
        let dir = TempDir::new("brew-last-renamed");
        let index = both(
            &dir,
            vec![bare("tool", "9", &[]), one("fine", "9", &[])],
            vec![one("before", "1", &[]), one("well", "1", &[])],
        );
        let last = |name: &str| index.last_of(name, TODAY).unwrap().map(|f| f.name);
        assert_eq!(last("tool").as_deref(), Some("before"));
        assert_eq!(last("before").as_deref(), Some("before"));
        // That one is still compiled, under its new name.
        assert_eq!((last("well"), last("fine")), (None, None));
        let hits = index.search("tool", TODAY, 9).unwrap();
        let hits: Vec<_> = hits.iter().map(|h| (&*h.name, &*h.version)).collect();
        assert_eq!(hits, [("before", "1")]);
        let index = index.taking_last(TODAY);
        let found = index.resolve("tool").unwrap().formula().unwrap();
        assert_eq!((&*found.name, &*found.version), ("before", "1"));
        assert!(!index.is_void().unwrap());
    }

    #[test]
    fn a_catalog_that_only_has_applications_says_something_of_today() {
        let dir = TempDir::new("brew-last-casks");
        let cask = crate::cask::CaskEntry {
            token: "player".to_owned(),
            version: "1".to_owned(),
            ..crate::cask::CaskEntry::default()
        };
        for (casks, void) in [(vec![], true), (vec![cask], false)] {
            let last = both(&dir, vec![], vec![one("tool", "1", &[])]).last;
            let (file, tag) = (dir.path().join("casks.db"), Tag::parse("sonoma").unwrap());
            let today = Catalog {
                casks,
                ..Catalog::default()
            };
            Index::write(&file, &today, &tag).unwrap();
            let today = Index::open(&file, &tag).unwrap().unwrap();
            assert_eq!(Index { last, ..today }.is_void().unwrap(), void);
        }
    }

    /// Nothing that is found today is lost for it.
    #[test]
    fn a_search_still_finds_what_was_never_compiled_for_intel_macs() {
        let dir = TempDir::new("brew-last-lost");
        let now = vec![one("script", "9", &["new"]), bare("new", "9", &[])];
        let index = both(&dir, now, vec![]);
        let hits = index.search("script", TODAY, 9).unwrap();
        assert_eq!((hits.len(), hits[0].last.as_ref()), (1, None));
    }

    #[test]
    fn a_search_finds_the_last_ones_for_intel_macs_and_says_so() {
        let dir = TempDir::new("brew-last-search");
        let disabled = BrewFormula {
            disabled: Some(crate::Retired {
                date: "2026-10-01".into(),
                because: "is over".into(),
                replacement: None,
            }),
            ..bare("over", "9", &[])
        };
        let now = vec![
            one("script", "9", &["runs"]),
            bare("runs", "9", &[]),
            one("video", "9", &[]),
            disabled,
        ];
        let then = vec![
            one("script", "1", &["runs"]),
            one("runs", "1", &[]),
            one("video", "1", &[]),
            one("over", "1", &[]),
        ];
        let index = both(&dir, now, then);
        let found = |query: &str, limit| {
            let found = index.search(query, TODAY, limit).unwrap().into_iter();
            let said = found.map(|h| format!("{} {} {}", h.name, h.version, h.last.is_some()));
            said.collect::<Vec<_>>()
        };
        let all = [
            "video 9 false",
            "over 1 true",
            "runs 1 true",
            "script 1 true",
        ];
        assert_eq!(found("video", 9), all);
        assert_eq!(found("video", 2), all[..2]);
        // It is found: there is no reason to give.
        assert_eq!(index.refused("over", (true, true), TODAY).unwrap(), None);
        let alone = Index {
            last: None,
            ..index
        };
        assert!(
            alone
                .refused("over", (true, true), TODAY)
                .unwrap()
                .is_some()
        );
        assert_eq!(alone.search("runs", TODAY, 9).unwrap(), []);
    }
}
