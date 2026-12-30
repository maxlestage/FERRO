//! `ferro rollback`: undoes an operation of the history.
//!
//! Every installation and removal keeps what it changed (a snapshot: the formula of
//! the package, and of the version it replaced). Undoing it is then an ordinary,
//! transactional operation of FERRO:
//!
//! | Undone operation | What the rollback does |
//! |---|---|
//! | install of a new package | uninstalls it |
//! | install over another version (upgrade, `--force`) | installs that version again |
//! | uninstall | installs the package again, at the same version |
//!
//! The artifacts come from the cache when they are still there, from their address
//! otherwise, and are verified as always. Only what FERRO manages is restored.

use std::collections::BTreeSet;

use ferro_cache::ArtifactCache;
use ferro_config::Attestations;
use ferro_installer::{Installer, Request};
use ferro_model::{Formula, InstalledPackage, TransactionRecord, TransactionStatus};

use crate::{Error, Ferro, Progress};

/// What a rollback will do.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RollbackAction {
    /// Uninstall a package that the operation installed.
    Remove { name: String, version: String },
    /// Install a version again: the one the operation replaced or removed.
    Restore {
        formula: Box<Formula>,
        registry: String,
        explicit: bool,
        /// The keys that signed the formula, as they were recorded.
        signed_by: Option<String>,
        /// The version installed now, which it replaces.
        replaces: Option<String>,
    },
}

/// The operation to undo, and how.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Rollback {
    pub target: TransactionRecord,
    pub action: RollbackAction,
    /// The version to restore has no binary for this machine: it is built from
    /// source (which must be accepted, like any build).
    pub build: bool,
}

/// Whether an operation on one of FERRO's own packages may still be undone.
pub(crate) fn is_undoable(record: &TransactionRecord) -> bool {
    record.status == TransactionStatus::Committed
        && record.reverted_by.is_none()
        && record.reverts.is_none()
        && matches!(record.action.as_str(), "install" | "uninstall")
}

impl Ferro {
    /// Decides how to undo operation `id`, or the last operation not undone yet (a
    /// rollback itself is skipped: rolling back again walks further back in time).
    pub fn plan_rollback(&self, id: Option<i64>) -> Result<Rollback, Error> {
        let target = match id {
            Some(id) => {
                let record = self
                    .db
                    .transaction(id)?
                    .ok_or(Error::UnknownTransaction(id))?;
                match record.status {
                    TransactionStatus::Committed => {}
                    TransactionStatus::Failed => {
                        return Err(Error::NotCommitted {
                            id,
                            status: "failed",
                        });
                    }
                    TransactionStatus::Started => {
                        return Err(Error::NotCommitted {
                            id,
                            status: "never finished",
                        });
                    }
                }
                if let Some(by) = record.reverted_by {
                    return Err(Error::AlreadyRolledBack { id, by });
                }
                record
            }
            None => {
                let target = self.last_undoable(None)?;
                self.nothing_beside_since(target.as_ref())?;
                target.ok_or(Error::NothingToRollBack)?
            }
        };
        let id = target.id;
        if !matches!(target.action.as_str(), "install" | "uninstall") {
            return Err(Error::NotUndoable {
                id,
                action: target.action.clone(),
            });
        }
        let snapshot = self.db.snapshot(id)?.ok_or(Error::NoSnapshot { id })?;
        let installed = self.db.installed(&target.package)?;
        let changed = |now: String| Error::ChangedSince {
            id,
            name: target.package.clone(),
            now,
        };
        // What is brought back is what it was: built from source, or not.
        let was_built = match (target.action.as_str(), &snapshot.previous) {
            ("install", previous) => previous.as_ref().is_some_and(|previous| previous.built),
            _ => snapshot.package.built,
        };
        let action = match target.action.as_str() {
            "install" => {
                // The package must still be what the operation left.
                match &installed {
                    Some(package) if package.version == target.version => {}
                    Some(package) => {
                        return Err(changed(format!("{} is installed now", package.version)));
                    }
                    None => return Err(changed("it is not installed now".to_owned())),
                }
                match snapshot.previous {
                    None => RollbackAction::Remove {
                        name: target.package.clone(),
                        version: target.version.clone(),
                    },
                    Some(previous) => {
                        let text = previous.formula.ok_or_else(|| Error::NoFormula {
                            id,
                            name: target.package.clone(),
                            version: previous.version.clone(),
                        })?;
                        let formula =
                            ferro_formula::parse_kept(&text, &format!("operation #{id}"))?;
                        if let Some(pinned) = self.db.pinned(&target.package)? {
                            return Err(Error::Pinned {
                                name: target.package.clone(),
                                version: pinned,
                            });
                        }
                        RollbackAction::Restore {
                            formula: Box::new(formula),
                            registry: previous.registry,
                            // Asked for since, by its name.
                            explicit: previous.explicit
                                || installed
                                    .is_some_and(|p| p.explicit && !snapshot.package.explicit),
                            signed_by: previous.signed_by,
                            replaces: Some(target.version.clone()),
                        }
                    }
                }
            }
            "uninstall" => {
                if let Some(package) = &installed {
                    return Err(changed(format!("{} is installed again", package.version)));
                }
                let text = snapshot.package.formula.ok_or_else(|| Error::NoFormula {
                    id,
                    name: target.package.clone(),
                    version: target.version.clone(),
                })?;
                RollbackAction::Restore {
                    formula: Box::new(ferro_formula::parse_kept(
                        &text,
                        &format!("operation #{id}"),
                    )?),
                    registry: snapshot.package.registry,
                    explicit: snapshot.package.explicit,
                    signed_by: snapshot.package.signed_by,
                    replaces: None,
                }
            }
            _ => return Err(Error::NoSnapshot { id }),
        };
        let build = match &action {
            RollbackAction::Restore { formula, .. } => {
                formula.binary_for(self.platform).is_none()
                    || (was_built && crate::plan::buildable(formula))
            }
            RollbackAction::Remove { .. } => false,
        };
        self.restore_allowed(&action, build)?;
        Ok(Rollback {
            target,
            action,
            build,
        })
    }

    /// Versions kept side by side are undone by `ferro switch`. When that is what was done last,
    /// it is not the operation before that is to be undone in its place.
    fn nothing_beside_since(&self, target: Option<&TransactionRecord>) -> Result<(), Error> {
        let Some(last) = self.db.history(u32::MAX)?.into_iter().find(|record| {
            record.status == TransactionStatus::Committed
                && record.reverted_by.is_none()
                && record.action == "switch"
        }) else {
            return Ok(());
        };
        let before = target.map(|target| target.id).filter(|id| *id > last.id);
        // It is the active one no more: that was undone since.
        let active = self.db.installed(&last.package)?;
        if before.is_some() || active.is_none_or(|active| active.version != last.version) {
            return Ok(());
        }
        let kept = self.db.kept_versions(&last.package)?;
        match kept.into_iter().next_back() {
            Some(kept) => Err(Error::BesideSince {
                id: last.id,
                name: last.package,
                version: last.version,
                kept: kept.version,
                before: target.map_or(String::new(), |target| {
                    format!(
                        "; `ferro rollback {}` undoes what was done before",
                        target.id
                    )
                }),
            }),
            None => Ok(()),
        }
    }

    /// What the command of these operations did that undoing them leaves as it is: the versions
    /// it made the active ones, beside the former ones.
    pub fn left_beside(&self, undone: &[Rollback]) -> Result<Vec<(String, String)>, Error> {
        let Some(batch) = undone.first().and_then(|rollback| rollback.target.batch) else {
            return Ok(Vec::new());
        };
        let command = self.db.batch(batch)?.into_iter();
        let switched = command.filter(|record| {
            record.action == "switch"
                && record.status == TransactionStatus::Committed
                && record.reverted_by.is_none()
        });
        Ok(switched
            .map(|record| (record.package, record.version))
            .collect())
    }

    /// Refuses to install again what the policies refuse now.
    fn restore_allowed(&self, action: &RollbackAction, build: bool) -> Result<(), Error> {
        if let RollbackAction::Restore {
            formula,
            registry,
            explicit,
            ..
        } = action
            && let Some(reason) = self.policy_refusal(registry, formula, build, !explicit)?
        {
            return Err(Error::Policy {
                name: formula.package.name.clone(),
                reason,
            });
        }
        Ok(())
    }

    /// The last operation of `name` that can be undone, and how.
    pub fn plan_rollback_package(&self, name: &str) -> Result<Rollback, Error> {
        let target = self
            .last_undoable(Some(name))?
            .ok_or_else(|| Error::NothingToRollBackFor(name.to_owned()))?;
        self.plan_rollback(Some(target.id))
    }

    /// The last operation on FERRO's own packages, or on this one, that can be undone.
    /// Versions kept side by side are undone by their own commands.
    pub fn last_undoable(&self, name: Option<&str>) -> Result<Option<TransactionRecord>, Error> {
        let mut history = self.db.history(u32::MAX)?.into_iter();
        Ok(history.find(|r| name.is_none_or(|name| r.package == name) && is_undoable(r)))
    }

    /// Every operation of the last command that can still be undone (an
    /// installation of several packages, an upgrade, a sync), most recent first,
    /// each with how it would be undone. `of`: those of the command that did this operation,
    /// which may be one on a package of Homebrew. Operations recorded before batches existed
    /// stand alone.
    pub fn plan_rollback_batch(&self, of: Option<i64>) -> Result<Vec<Rollback>, Error> {
        let mut id = of;
        if let Some(of) = of {
            let record = self.db.transaction(of)?;
            let batch = record.ok_or(Error::UnknownTransaction(of))?.batch;
            let command = batch.map(|batch| self.db.batch(batch)).transpose()?;
            let first = command.iter().flatten().find(|r| is_undoable(r));
            id = first.map(|r| r.id).or(id);
        }
        let last = self.plan_rollback(id)?;
        let Some(batch) = last.target.batch else {
            return Ok(vec![last]);
        };
        let command = self.db.batch(batch)?.into_iter().filter(is_undoable);
        command.map(|r| self.plan_rollback(Some(r.id))).collect()
    }

    /// Undoes every operation of the last command, or of this one, most recent first, each planned
    /// again just before it is undone (the earlier ones changed the state). Stops at
    /// the first that cannot be undone; those undone stay undone, each one being its
    /// own transaction. Returns the packages installed again.
    pub fn rollback_batch(
        &mut self,
        of: Option<i64>,
        accept_builds: bool,
        progress: &mut dyn Progress,
    ) -> Result<Vec<Option<InstalledPackage>>, Error> {
        let plans = self.plan_rollback_batch(of)?;
        // All of them before anything changes, as for an installation.
        let mut back = BTreeSet::new();
        for rollback in &plans {
            self.attest_again(rollback)?;
            self.has_its_needs(rollback, &back)?;
            back.insert(rollback.target.package.as_str());
        }
        let mut done = Vec::new();
        for planned in &plans {
            let rollback = self.plan_rollback(Some(planned.target.id))?;
            if rollback.build && !accept_builds {
                return Err(Error::BuildNotAccepted);
            }
            done.push(self.rollback(&rollback, progress)?);
        }
        Ok(done)
    }

    /// Refuses to put back a package without what it needs, which went since: `back` comes back
    /// before it.
    fn has_its_needs(&self, rollback: &Rollback, back: &BTreeSet<&str>) -> Result<(), Error> {
        let RollbackAction::Restore { formula, .. } = &rollback.action else {
            return Ok(());
        };
        let mut needs = Vec::new();
        for need in &formula.dependencies.packages {
            let name = ferro_model::Dependency::parse(need)
                .map_or_else(|_| need.clone(), |need| need.name.as_str().to_owned());
            if !back.contains(name.as_str()) && self.db.installed(&name)?.is_none() {
                needs.push(name);
            }
        }
        match needs.is_empty() {
            true => Ok(()),
            false => Err(Error::NeedsGone {
                name: rollback.target.package.clone(),
                needs,
            }),
        }
    }

    /// The verified build attestation of what a rollback installs, if it installs something:
    /// refused without one when they are required. Otherwise only one that was fetched before is
    /// verified: a rollback works without a network, from the cache, and does not wait for one.
    fn attest_again(&self, rollback: &Rollback) -> Result<Option<String>, Error> {
        let RollbackAction::Restore { formula, .. } = &rollback.action else {
            return Ok(None);
        };
        let required = self.attestations().0 == Attestations::Required;
        if !required && !self.has_attestation(formula, rollback.build) {
            return Ok(None);
        }
        self.attest(formula, rollback.build, &self.downloader()?)
    }

    /// Undoes an operation as [`plan_rollback`](Self::plan_rollback) decided.
    /// Returns the package installed again, if any.
    pub fn rollback(
        &mut self,
        rollback: &Rollback,
        progress: &mut dyn Progress,
    ) -> Result<Option<InstalledPackage>, Error> {
        self.lock()?;
        let id = rollback.target.id;
        // Another command may have ended since this was decided.
        if self.plan_rollback(Some(id))?.action != rollback.action {
            return Err(Error::Outdated(rollback.target.package.clone()));
        }
        self.has_its_needs(rollback, &BTreeSet::new())?;
        let attestation = self.attest_again(rollback)?;
        match &rollback.action {
            RollbackAction::Remove { name, .. } => {
                self.remove(name, false, Some(id))?;
                Ok(None)
            }
            RollbackAction::Restore {
                formula,
                registry,
                explicit,
                signed_by,
                ..
            } => {
                if rollback.build && !self.config.build.enabled {
                    return Err(Error::BuildsDisabled {
                        name: formula.package.name.clone(),
                    });
                }
                let downloader = self.downloader()?;
                let cache = self
                    .config
                    .cache
                    .enabled
                    .then(|| ArtifactCache::new(self.paths.cache()));
                let installer = Installer::new(&self.paths, &downloader, cache, self.platform)
                    .with_jobs(self.config.build.jobs as usize)
                    .with_readable(
                        self.config
                            .build
                            .readable
                            .iter()
                            .map(std::path::PathBuf::from)
                            .collect(),
                    )
                    .with_isolation(if rollback.build {
                        self.build_isolation()?
                    } else {
                        None
                    });
                let request = Request {
                    formula,
                    registry,
                    explicit: *explicit,
                    force: false,
                    upgrade: true,
                    reverts: Some(id),
                    build: rollback.build,
                    signed_by: signed_by.as_deref(),
                    attestation: attestation.as_deref(),
                };
                let package = installer.install(&mut self.db, request, progress)?;
                drop(installer);
                // It would go on with the version that has just left.
                self.refresh_service_of(&package);
                crate::withdrawn::note_here(&self.paths, &self.db, &self.registries);
                Ok(Some(package))
            }
        }
    }
}
