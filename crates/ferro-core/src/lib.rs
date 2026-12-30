//! The engine of FERRO: it orchestrates the other crates for each operation
//! (install, uninstall, list, info, doctor, history, configuration), and knows nothing
//! of the command line that drives it.

mod attest;
mod audit;
mod brew;
mod brewaccess;
mod brewattest;
mod brewback;
mod brewbundle;
mod brewcache;
mod brewcask;
mod brewfetch;
mod brewkept;
mod brewlast;
mod brewlinkage;
mod brewnear;
mod brewneeds;
mod brewnews;
mod brewothers;
mod brewpath;
mod brewproof;
mod brewsettings;
mod bump;
mod bumphealth;
mod bundle;
mod catalog;
mod changes;
mod check;
mod clean;
mod conflict;
mod desktop;
mod diagnose;
mod doctor;
mod ended;
mod environ;
mod envs;
mod error;
mod explain;
mod followed;
mod graph;
mod health;
mod impact;
mod maintain;
mod mirror;
mod offline;
mod othertap;
mod pack;
mod plan;
mod policy;
mod profiles;
mod quarantine;
mod released;
mod report;
mod reproduce;
mod rollback;
mod sbom;
mod selfupdate;
mod services;
mod snapshot;
mod stopping;
mod takeover;
mod taps;
mod tapversions;
mod tapwent;
mod tested;
mod tools;
mod verify;
mod versions;
mod vulns;
mod watch;
mod why;
mod withdrawn;

use std::fs::File;
use std::path::{Path, PathBuf};

use ferro_cache::ArtifactCache;
use ferro_config::{Config, Paths};
use ferro_db::Database;
use ferro_downloader::{Downloader, Mirror, MirrorState, Options as DownloadOptions};
use ferro_installer::{Installer, Request};
use ferro_model::{Binary, Formula, InstalledPackage, PackageSpec, Platform, TransactionRecord};
use ferro_registry::{OFFICIAL_REGISTRY, RegistrySet, Trust};

pub use audit::{Audit, Provenance};
pub use brew::{BrewDone, BrewInfo, BrewOutdated, LinkPreview, Place, today};
pub use brewaccess::BrewAccess;
pub use brewback::{
    BackBy, BackLeft, BackStep, BrewBack, BrewBackDone, BrewState, BrewUndo, Further,
};
pub use brewbundle::{BundleCask, BundleDump, BundleGap, BundleNeeds};
pub use brewcask::{
    CaskDone, CaskInfo, CaskOptions, CaskOutdated, CaskPlan, CaskStep, user_languages,
};
pub use brewfetch::{BrewFetched, BrewMade};
pub use brewlast::{LastIntel, last_intel_told, lasts};
pub use brewnear::Near;
pub use brewneeds::{Among, BrewNeeds};
pub use brewnews::{Newcomer, News};
pub use brewothers::OtherStep;
pub use brewpath::BrewShadow;
pub use bump::{Bump, BumpOptions, tag_version};
pub use bumphealth::{LastRelease, ProjectLook, ProjectsLook};
pub use bundle::{
    AddedTaps, BUNDLE_FILE, BUNDLE_SCHEMA, Bundle, BundleDiff, BundlePackage, BundleTap, Synced,
    formula_digest,
};
pub use catalog::Official;
pub use changes::{
    Changes, KeyChange, NamedVersion, NewWithdrawal, Restored as TakenBack, Updated,
};
pub use check::{ArtifactCheck, ArtifactOrigin, CheckOptions, FormulaCheck, Given};
pub use clean::{CleanItem, CleanPlan, Cleaned};
pub use conflict::Conflict;
pub use desktop::{Desktop, DesktopInstalled};
pub use diagnose::Fix;
pub use doctor::{CHECKS, Check, Status, check_named};
pub use environ::{
    DirectoryVersion, EnvDifference, Environment, PathEntry, ServiceVariables, Variable,
};
pub use envs::EnvironmentInfo;
pub use error::Error;
pub use explain::{ExplainedStep, Explanation};
pub use ferro_attest::Attestation;
/// The packages of Homebrew.
pub use ferro_brew as homebrew;
pub use ferro_brew::cask::is_language;
pub use ferro_build::{Cause, Change as ToolChange, Difference, Isolation, Record};
pub use ferro_cache::Usage;
pub use ferro_downloader::{AGAIN, Stop};
pub use ferro_installer::{Progress, Silent, Step};
pub use ferro_model::{ReplacementState, RetiredState, Retirement};
/// The versions a directory asks for: `ferro.toml`, and the commands they give.
pub use ferro_project as project;
pub use ferro_registry::withdrawn::Request as WithdrawalRequest;
pub use ferro_registry::{RegistryError, distance};
pub use ferro_registry::{
    Severity as WithdrawalSeverity, Verified, Withdrawal, Withdrew, manifest::out_of_place,
};
pub use followed::{Lost, Unfollowed};
pub use graph::{Graph, GraphPackage, Kind, Link, Needed, Shared, Source, Summary};
pub use health::Leaving;
pub use impact::{Added, Arrival, Change, Effect, Held, Refusal, UpgradeImpact, User};
pub use maintain::{Autoremove, CacheEntry, Cleanup, Left, Outdated, SearchResult};
pub use mirror::{
    Counted, LeftOut, MirrorAsk, MirrorCheck, MirrorDone, MirrorInfo, MirrorPackage, MirrorPlan,
    MirrorSystem,
};
pub use offline::{Packed, is_portable};
pub use othertap::{NotCompared, full_name};
pub use pack::Archived;
pub use plan::{InstallOptions, Plan, PlanStep};
pub use policy::{
    Followed, Following, InForce, NotJudged, Policy, PolicyCheck, PolicyUpdate, RuleChanges,
    Violation,
};
pub use profiles::{ProfileInfo, ProfileRef, project_profile};
pub use quarantine::Quarantine;
pub use released::{Released, ReleasedList};
pub use report::TITLE as REPORT_TITLE;
pub use reproduce::{Condition, InstalledCheck, Reproduction, Subject};
pub use rollback::{Rollback, RollbackAction};
pub use sbom::{Sbom, SbomFormat, is_sbom};
pub use selfupdate::{PUBLISHED_AT, Published, SelfCheck, SelfUpdated, Signer};
pub use services::ServiceInfo;
pub use snapshot::{BrewPart, Restored, SnapshotInfo, snapshot_json};
pub use takeover::{BrewService, BrewStatus, BrewWhy, ServiceAction, Setup};
pub use taps::{
    SignatureStatus, TapAdds, TapInfo, TapProjects, TapUpdate, cosign_delegation, cosign_registry,
    cosign_rotation, delegate_registry, generate_key, public_key, rotate_registry, sign_delegation,
    sign_registry,
};
pub use tapversions::{Elsewhere, HomebrewItself, Look, TapOutdated, look_at_all};
pub use tested::{PackageTests, Tested, Trying};
pub use tools::Provision;
pub use verify::{Issue, PackageCheck, VerifyReport};
pub use vulns::{
    Because, Checked, Finding, HomebrewLooked, NotChecked, Notice, OtherHomebrew, Owner, Reason,
    Severity, Sides, Unknown, Vulnerabilities, VulnerabilityStatus,
};
pub use watch::{Watch, WatchEvent};
pub use why::{Tree, Why};
pub use withdrawn::{WithdrawnPackage, undo_withdrawal, withdraw_version};

/// The schema of the database this FERRO knows.
pub use ferro_db::SCHEMA;

/// The version of FERRO.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What to install: a package of a registry, or a formula file.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Target {
    Package(PackageSpec),
    File(PathBuf),
}

impl Target {
    /// `ripgrep`, `node@22`, `community/git`, or the path of a `.toml` formula.
    pub fn parse(text: &str) -> Result<Target, Error> {
        if text.ends_with(".toml") {
            Ok(Target::File(PathBuf::from(text)))
        } else {
            Ok(Target::Package(PackageSpec::parse(text)?))
        }
    }
}

/// What is known about a package.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Info {
    pub formula: Formula,
    pub registry: String,
    /// The artifact for this machine, when the formula has one.
    pub binary: Option<Binary>,
    pub platform: Platform,
    pub installed: Option<InstalledPackage>,
    /// What its registry withdrew of this package.
    pub withdrawn: Vec<Withdrawal>,
    /// It is installed, and gets nothing newer from its registry.
    pub unfollowed: Option<Unfollowed>,
    /// The latest release of its project, if its registry knows it.
    pub release: Option<LastRelease>,
    /// Its project is archived, or is not found any more.
    pub retired: Option<Retirement>,
}

/// Someone who may have what FERRO publishes.
struct Asker {
    downloader: Downloader,
    /// It is a mirror.
    mirrored: bool,
}

#[derive(Debug)]
pub struct Ferro {
    paths: Paths,
    config: Config,
    db: Database,
    registries: RegistrySet,
    platform: Platform,
    /// Held while this FERRO changes the installation.
    lock: Option<Alone>,
    /// Interrupted operations put back in order, that no cleaning up has counted yet.
    recovered: u64,
    /// The interrupted operations that could not be put right yet: what they left stays.
    open: Vec<i64>,
    /// The rules of the machine, those that are followed and those of the environment.
    policies: policy::Policies,
    /// Whether others took their place since this FERRO was opened.
    policy_moved: bool,
    /// Whether what there is to say of the policy that is followed was said.
    policy_noticed: std::cell::Cell<bool>,
    /// The other names of the packages of Homebrew, which its rules cover too.
    renamed: policy::Renamed,
    /// The files of other taps that were read, for all that a command asks of them.
    tap_read: brewtaps::TapFiles,
    /// Whether Homebrew's catalog could be refreshed: it is asked for once.
    brew_access: BrewAccess,
    /// Whether it is waited for when it is to be refreshed.
    brew_waits: bool,
    /// Whether installing again takes the version of today, as Homebrew does.
    brew_latest: bool,
    /// Whether what the catalog says of the packages could not be kept.
    brew_unkept: std::cell::Cell<bool>,
    /// That Homebrew gives no catalog any more is said once.
    brew_gone_said: std::cell::Cell<bool>,
    /// The operation that undid another, when it was interrupted after that was written.
    brew_late: Option<i64>,
    /// What asks an installation to stop.
    stop: Stop,
    /// What runs the programs of applications.
    runner: std::sync::Arc<dyn ferro_brew::caskroom::Runner + Send + Sync>,
    /// Whether the mirror answers, for all that a command asks it.
    mirror_state: MirrorState,
    /// Who signs the catalog of Homebrew; `None`: Homebrew.
    brew_key: Option<ferro_brew::jws::Key>,
    /// What Homebrew was told, once read.
    brew_told: std::cell::OnceCell<ferro_brew::settings::Settings>,
    /// What this system lacks to run the packages of Homebrew; `None`: it is looked at.
    brew_runtime: Option<ferro_brew::runtime::Needs>,
    /// The packages of Homebrew that are being moved, and whether they are linked.
    brew_moving: std::collections::HashMap<String, bool>,
}

/// Reads the registries, checking the signed ones with the keys recorded for them,
/// and notes the manifest versions seen (an older one is refused later: a rollback).
fn load_registries(paths: &Paths, config: &Config, db: &Database) -> Result<RegistrySet, Error> {
    load_registries_with(paths, config, db, catalog::load(paths, config))
}

/// The same with this official catalog instead of the one embedded, or why there is none.
fn load_registries_with(
    paths: &Paths,
    config: &Config,
    db: &Database,
    (catalog, problem): (Option<ferro_registry::Catalog>, Option<String>),
) -> Result<RegistrySet, Error> {
    let seen = db.seen_withdrawals()?;
    let mut remembered = withdrawn::remembered(&seen);
    if problem.is_none() {
        remembered.remove(OFFICIAL_REGISTRY);
    }
    let mut trust = Trust {
        remembered,
        catalog,
        require_signatures: config.security.require_signatures,
        now: ferro_db::now(),
        ..Trust::default()
    };
    for tap in db.taps()? {
        if let Some(key) = &tap.key {
            let keys = taps::key_set(key)?;
            let seen = taps::seen(db, &tap, &keys)?;
            trust.keys.insert(tap.name, (keys, seen));
        }
    }
    let mut registries = RegistrySet::load_trusted(&paths.registries(), &trust);
    registries.warn(problem);
    for (name, verified) in registries.verified() {
        // Only what is new is written: commands that only read work where nothing can be
        // written, and what they read was verified all the same.
        let noted = || -> Result<(), ferro_db::DbError> {
            let known = db.tap(name)?;
            let seen = known.as_ref().map_or(0, |tap| tap.signed_version);
            if verified.version > seen {
                db.saw_tap_version(name, verified.version)?;
            }
            // The keys announced by the registry's rotations, from now on.
            let followed = db.tap_rotations(name, &verified.trusted)?;
            if !verified.rotations.is_subset(&followed) {
                db.saw_tap_rotations(name, &verified.trusted, &verified.rotations)?;
            }
            if known.and_then(|tap| tap.key).as_deref() != Some(&verified.trusted) {
                db.set_tap_key(name, Some(&verified.trusted))?;
            }
            let seen = db.delegation_versions(name)?;
            for delegation in &verified.delegations {
                let version = delegation.version;
                if seen
                    .get(&delegation.name)
                    .is_none_or(|seen| version > *seen)
                {
                    db.saw_delegation_version(name, &delegation.name, version)?;
                }
            }
            Ok(())
        };
        if let Err(error) = noted() {
            tracing::warn!("{name}: the version seen could not be recorded: {error}");
        }
    }
    if let Err(error) = withdrawn::remember(db, &registries, &seen) {
        tracing::warn!("what the registries withdrew could not be recorded: {error}");
    }
    withdrawn::note_here(paths, db, &registries);
    Ok(registries)
}

/// Held by the only FERRO that changes an installation.
#[derive(Debug)]
struct Alone(File);

impl Drop for Alone {
    fn drop(&mut self) {
        // Closing the file is not enough while a program just started still has it.
        let _ = self.0.unlock();
    }
}

impl Ferro {
    /// Opens the installation under `paths`, creating what does not exist yet.
    pub fn open(paths: Paths) -> Result<Ferro, Error> {
        let platform = ferro_platform::current_platform()?;
        paths.ensure().map_err(|source| Error::Io {
            action: "create the directories of",
            path: paths.root.display().to_string(),
            source,
        })?;
        let config = Config::load(&paths.config_file())?;
        let db = Database::open(&paths.db_file())?;
        if let Some(why) = db.behind() {
            tracing::warn!(
                "the database is of an older FERRO and could not be brought up to date ({why}): \
                 it is read, and nothing can be recorded; on a full disk, `ferro cleanup` makes \
                 room"
            );
        }
        let registries = load_registries(&paths, &config, &db)?;
        // One that cannot be read stops what installs, and not what would put it right.
        let policies = policy::Policies::read(&paths);
        Ok(Ferro {
            registries,
            policies,
            ..Ferro::bare(paths, config, db, platform)
        })
    }

    /// For `ferro self update` alone: the installation is not opened, so that a FERRO
    /// older than what is there can always go forward again.
    pub fn for_self_update(paths: Paths) -> Result<Ferro, Error> {
        let platform = ferro_platform::current_platform()?;
        let tmp = paths.tmp();
        std::fs::create_dir_all(&tmp).map_err(|source| Error::Io {
            action: "create",
            path: tmp.display().to_string(),
            source,
        })?;
        let config = Config::load(&paths.config_file()).unwrap_or_else(|error| {
            tracing::warn!("the default settings are used: {error}");
            Config::default()
        });
        Ok(Ferro::bare(paths, config, Database::in_memory()?, platform))
    }

    fn bare(paths: Paths, config: Config, db: Database, platform: Platform) -> Ferro {
        Ferro {
            paths,
            config,
            db,
            registries: RegistrySet::default(),
            platform,
            lock: None,
            recovered: 0,
            open: Vec::new(),
            policies: policy::Policies::default(),
            policy_moved: false,
            policy_noticed: std::cell::Cell::new(false),
            renamed: policy::Renamed::default(),
            tap_read: brewtaps::TapFiles::default(),
            brew_access: BrewAccess::default(),
            brew_waits: true,
            brew_latest: false,
            brew_unkept: std::cell::Cell::new(false),
            brew_gone_said: std::cell::Cell::new(false),
            brew_late: None,
            stop: Stop::default(),
            runner: std::sync::Arc::new(ferro_brew::caskroom::System),
            mirror_state: MirrorState::default(),
            brew_key: None,
            brew_told: std::cell::OnceCell::new(),
            brew_runtime: None,
            brew_moving: std::collections::HashMap::new(),
        }
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    pub fn platform(&self) -> Platform {
        self.platform
    }

    pub fn registries(&self) -> &RegistrySet {
        &self.registries
    }

    /// Makes this FERRO the only one changing the installation, until it is dropped, and
    /// puts back in order what an interruption left.
    fn lock(&mut self) -> Result<(), Error> {
        if let Some(why) = self.db.behind() {
            return Err(ferro_db::DbError::Behind(why.to_owned()).into());
        }
        self.lock_to_clean()
    }

    /// The same, for what makes room: nothing needs to be recorded for that.
    fn lock_to_clean(&mut self) -> Result<(), Error> {
        if self.lock.is_some() {
            return Ok(());
        }
        self.hold()?;
        for recovered in ferro_installer::recover(&self.paths, &mut self.db)? {
            let name = &recovered.name;
            if recovered.unclosed {
                self.open.push(recovered.id);
            } else {
                self.recovered += 1;
            }
            tracing::warn!(
                "an operation on {name} ({}) had been interrupted: {}",
                recovered.action,
                match &recovered.version {
                    _ if recovered.open => "it is not put right yet".to_owned(),
                    Some(version) if recovered.missing.contains(version) =>
                        format!("{version} was in use, but its files are missing"),
                    Some(version) => format!("{version} is in use"),
                    None => "it is not installed".to_owned(),
                }
            );
            for note in &recovered.notes {
                tracing::warn!("{name}: {note}");
            }
            // What follows an operation that was done.
            if recovered.version.is_none()
                && !recovered.open
                && let Err(error) = self.db.unpin(name)
            {
                tracing::warn!("{name}: it is still pinned: {error}");
            }
        }
        // Those on the packages of Homebrew are put right where these are, by whoever comes
        // next, and nothing says there which line of the history they were. No other FERRO
        // is running: none of them is under way. On a full disk, `cleanup` goes on.
        match self.db.close_interrupted(&self.open) {
            Ok(closed) => self.recovered += closed as u64,
            Err(error) => tracing::debug!("the history could not be written: {error}"),
        }
        Ok(())
    }

    /// For a dry run: no other FERRO is changing the installation. Where nothing can be
    /// written, none does.
    fn hold_to_look(&mut self) -> Result<(), Error> {
        match self.hold() {
            Err(Error::Io { .. }) => Ok(()),
            held => held,
        }
    }

    /// Makes this FERRO the only one changing the installation, until it is dropped. What
    /// changes it does so by itself: this is to know that it will begin.
    pub fn alone(&mut self) -> Result<(), Error> {
        self.lock()
    }

    /// Makes this FERRO the only one changing the installation, and nothing more.
    fn hold(&mut self) -> Result<(), Error> {
        if self.lock.is_some() {
            return Ok(());
        }
        let path = self.paths.lock_file();
        let io = |source| Error::Io {
            action: "lock",
            path: path.display().to_string(),
            source,
        };
        let file = ferro_platform::open_lock(&path).map_err(io)?;
        match file.try_lock() {
            Ok(()) => {
                self.lock = Some(Alone(file));
                let (packages, tmp) = (self.paths.packages(), self.paths.tmp());
                ferro_platform::watch([&*self.paths.root, &packages, &tmp, &self.paths.bin()]);
                self.policy_again();
                Ok(())
            }
            Err(std::fs::TryLockError::WouldBlock) => Err(Error::Busy),
            Err(std::fs::TryLockError::Error(source)) => Err(io(source)),
        }
    }

    // ----- Packages --------------------------------------------------------------------

    /// The formula of a target and the registry it comes from.
    fn resolve(&self, target: &Target) -> Result<(Formula, String), Error> {
        match target {
            Target::Package(spec) => {
                let line = self.registries.line_of(spec);
                let found = self.find(line.as_ref().unwrap_or(spec))?;
                Ok((found.formula, found.registry))
            }
            Target::File(path) => Ok((ferro_formula::load(path)?, "file".to_owned())),
        }
    }

    /// Installs what a plan says, in its order. Stops at the first failure, or when it is
    /// asked to: what was installed before it stays installed.
    pub fn install(
        &mut self,
        plan: &Plan,
        progress: &mut dyn Progress,
    ) -> Result<Vec<InstalledPackage>, Error> {
        let of = plan.steps.len();
        self.go_on(0, of)?;
        self.lock()?;
        self.still_so(plan)?;
        self.still_allowed(plan)?;
        let downloader = self.downloader()?;
        let cache = self
            .config
            .cache
            .enabled
            .then(|| ArtifactCache::new(self.paths.cache()));
        if let Some(step) = plan.builds().next()
            && !self.config.build.enabled
        {
            return Err(Error::BuildsDisabled {
                name: step.formula.package.name.clone(),
            });
        }
        // The versions directories still ask for are not taken away: the new one becomes the
        // active one, and the one it would replace stays beside it. What is beside already may
        // have changed since the plan was made.
        let mut held = Vec::new();
        for step in &plan.steps {
            if let Some(reason) = self.beside_refusal(step, plan.force)? {
                return Err(Error::NotActive {
                    name: step.formula.package.name.clone(),
                    version: step.formula.package.version.clone(),
                    reason,
                });
            }
            held.push(self.stays_beside(step, plan.force));
        }
        let isolation = if plan.builds().next().is_some() {
            self.build_isolation()?
        } else {
            None
        };
        let installer = Installer::new(&self.paths, &downloader, cache, self.platform)
            .with_jobs(self.config.build.jobs as usize)
            .with_isolation(isolation)
            .with_readable(
                self.config
                    .build
                    .readable
                    .iter()
                    .map(PathBuf::from)
                    .collect(),
            );
        // The artifacts first, several at a time: the installations then find them
        // in the cache.
        let packages: Vec<_> = plan
            .steps
            .iter()
            .map(|step| (&step.formula, step.build))
            .collect();
        installer.prefetch(&packages, self.config.download.parallel as usize, progress);
        // It hides its failures, and each package would be downloaded again.
        self.go_on(0, of)?;
        // The build attestations, all verified before anything changes.
        let attestations = plan
            .steps
            .iter()
            .map(|step| self.attest(&step.formula, step.build, &downloader))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| self.or_stopped(error, 0, of))?;
        let mut installed = Vec::new();
        for ((step, attestation), held) in plan.steps.iter().zip(&attestations).zip(held) {
            // The last moment where nothing of this package is there yet.
            let done = installed.len();
            self.go_on(done, of)?;
            // Its provenance: the keys that signed its formula.
            let signed_by = self
                .registries
                .signer_of(&step.registry, &step.formula)
                .map(|signer| signer.to_string())
                .or_else(|| self.signed_before(&step.registry, &step.formula));
            let request = Request {
                formula: &step.formula,
                registry: &step.registry,
                explicit: step.explicit,
                force: plan.force,
                // A version the plan decided to replace (an upgrade, or a dependency
                // too old for what needs it).
                upgrade: plan.upgrade || step.replaces.is_some(),
                reverts: None,
                build: step.build,
                signed_by: signed_by.as_deref(),
                attestation: attestation.as_deref(),
            };
            let name = step.formula.package.name.as_str();
            let version = step.formula.package.version.as_str();
            let package = if held {
                let beside = match self.db.kept(name, version)? {
                    // The one planned, as was checked.
                    Some(_) => Ok(()),
                    None => {
                        let beside = Request {
                            force: false,
                            upgrade: false,
                            ..request
                        };
                        let kept = installer.install_side_by_side(&mut self.db, beside, progress);
                        kept.map(drop)
                    }
                };
                let switched =
                    beside.and_then(|()| installer.switch(&mut self.db, name, version, true));
                switched.map(|(package, _)| package)
            } else {
                installer.install(&mut self.db, request, progress)
            };
            let package = package.map_err(|error| self.or_stopped(error.into(), done, of))?;
            self.refresh_service_of(&package);
            installed.push(package);
        }
        drop(installer);
        for name in &plan.now_asked {
            self.db.ask_for(name)?;
        }
        // The same version can now be that of another registry.
        withdrawn::note_here(&self.paths, &self.db, &self.registries);
        // The cache stays within its limit; a failure there fails no installation.
        if let Err(error) = self.trim_cache() {
            tracing::warn!("the cache could not be trimmed: {error}");
        }
        Ok(installed)
    }

    /// Starts a batch: the operations until [`end_batch`](Self::end_batch) belong
    /// to one command, and `ferro rollback --all` undoes them together.
    pub fn start_batch(&self) {
        self.db.start_batch();
    }

    pub fn end_batch(&self) {
        self.db.end_batch();
    }

    /// A downloader with the settings of the configuration.
    fn downloader(&self) -> Result<Downloader, Error> {
        self.downloader_with(self.patience())
    }

    /// The mirror of the settings, and what it has under the names it is published with.
    fn mirror(&self) -> Option<Mirror> {
        let download = &self.config.download;
        let mirror = Mirror::new(&download.mirror, download.mirror_only)?
            .sharing(&self.mirror_state)
            .with(&self.config.homebrew.api, mirror::HOMEBREW);
        let of_ferro = Ferro::self_sources().into_iter();
        Some(of_ferro.fold(mirror, |mirror, address| {
            mirror.with(&address, mirror::FERRO)
        }))
    }

    /// The same, as patient as `options` say.
    fn downloader_with(&self, options: DownloadOptions) -> Result<Downloader, Error> {
        let ours = Downloader::through(options, self.brew_proxies())?;
        let ours = self.brew_known_to(ours);
        Ok(ours.with_stop(self.stop.clone()).with_mirror(self.mirror()))
    }

    /// Who to ask for what FERRO publishes, one after the other: the network, where each of
    /// its addresses may be out of reach, then `mirror`, where it may be old.
    fn askers(
        &self,
        options: DownloadOptions,
        mirror: Option<Mirror>,
    ) -> Result<Vec<Asker>, Error> {
        let asker = |mirror: Option<Mirror>| -> Result<Asker, Error> {
            Ok(Asker {
                mirrored: mirror.is_some(),
                downloader: self.downloader_with(options)?.with_mirror(mirror),
            })
        };
        let only = self.config.download.mirror_only;
        let mut askers = Vec::new();
        if !only {
            askers.push(asker(None)?);
        }
        if let Some(mirror) = mirror {
            askers.push(asker(Some(mirror.alone()))?);
        }
        Ok(askers)
    }

    /// How patient the settings are.
    fn patience(&self) -> DownloadOptions {
        DownloadOptions {
            timeout: std::time::Duration::from_secs(self.config.download.timeout_secs),
            retries: self.brew_retries(),
        }
    }

    /// The SHA-256 of an artifact, for a formula (`ferro formula digest`): a file of
    /// this machine, or an HTTPS address, downloaded and thrown away. Returns the
    /// digest and the size.
    pub fn artifact_digest(&self, source: &str) -> Result<(String, u64), Error> {
        let io = |action, path: &Path, source| Error::Io {
            action,
            path: path.display().to_string(),
            source,
        };
        if !source.contains("://") {
            let path = Path::new(source);
            let size = std::fs::metadata(path)
                .map_err(|e| io("read", path, e))?
                .len();
            let digest =
                ferro_security::hash_file(path).map_err(ferro_installer::InstallError::from)?;
            return Ok((digest.to_string(), size));
        }
        let downloads = self.paths.downloads();
        std::fs::create_dir_all(&downloads).map_err(|e| io("create", &downloads, e))?;
        let temporary = downloads.join(format!("digest-{}", std::process::id()));
        let result = self
            .downloader()?
            .download(source, &temporary, &mut |_, _| {});
        let _ = std::fs::remove_file(&temporary);
        let downloaded = result?;
        Ok((downloaded.sha256.to_string(), downloaded.bytes))
    }

    /// What is wrong with the place of a formula file, when it is that of a registry
    /// (`formulas/<package>/<file>.toml`), and whether that registry delegates packages: the
    /// formula is not used then.
    pub fn formula_place(file: &Path, formula: &Formula) -> Option<(String, bool)> {
        // As it is on the disk, from whatever directory it is named.
        let path = file.canonicalize().ok()?;
        let formulas = path.parent()?.parent()?;
        if formulas.file_name()? != "formulas"
            || ferro_registry::in_its_place(&path, &formula.package.name).is_ok()
        {
            return None;
        }
        let name = &formula.package.name;
        let problem = format!(
            "{} is the formula of `{name}`: it belongs in formulas/{name}/",
            file.display()
        );
        Some((
            problem,
            ferro_registry::manifest::delegates(formulas.parent()?),
        ))
    }

    /// What a formula file gives on each platform: `(platform, how)`, where `how` is
    /// `binary`, `build` or `none`.
    pub fn formula_platforms(formula: &Formula) -> Vec<(String, &'static str)> {
        let mut platforms = Vec::new();
        for os in &formula.platform.os {
            for arch in &formula.platform.arch {
                let platform = Platform {
                    os: *os,
                    arch: *arch,
                };
                let how = if formula.binary_for(platform).is_some() {
                    "binary"
                } else if plan::buildable(formula) {
                    "build"
                } else {
                    "none"
                };
                platforms.push((platform.to_string(), how));
            }
        }
        platforms
    }

    /// The commands a build of `formula` runs, as they are shown before it runs.
    /// How builds from source are isolated, as `build.sandbox` asks and the system
    /// allows: `Ok(None)` when they run without isolation.
    pub fn build_isolation(&self) -> Result<Option<ferro_build::Isolation>, Error> {
        match self.config.build.sandbox {
            ferro_config::Sandbox::Off => Ok(None),
            ferro_config::Sandbox::Auto => Ok(ferro_build::Isolation::detect().ok()),
            ferro_config::Sandbox::Required => ferro_build::Isolation::detect()
                .map(Some)
                .map_err(|reason| Error::NoIsolation { reason }),
        }
    }

    pub fn build_steps(&self, formula: &Formula) -> Result<Vec<String>, Error> {
        let build = formula.build.as_ref().ok_or_else(|| Error::NotBuildable {
            name: formula.package.name.clone(),
        })?;
        let jobs = match self.config.build.jobs {
            0 => ferro_build::default_jobs(),
            jobs => jobs as usize,
        };
        let steps = ferro_build::steps(build, jobs)
            .map_err(|e| Error::Install(ferro_installer::InstallError::Build(e)))?;
        Ok(steps.iter().map(ToString::to_string).collect())
    }

    /// Reads the registries again (after a tap was added, removed or refreshed).
    fn reload_registries(&mut self) {
        match load_registries(&self.paths, &self.config, &self.db) {
            Ok(registries) => self.registries = registries,
            Err(error) => tracing::warn!(%error, "the registries could not be read again"),
        }
    }

    /// Removes an installed package.
    pub fn uninstall(&mut self, name: &str, force: bool) -> Result<InstalledPackage, Error> {
        self.lock()?;
        self.remove(name, force, None)
    }

    /// The same, `undoes`: the operation that this undoes.
    fn remove(
        &mut self,
        name: &str,
        force: bool,
        undoes: Option<i64>,
    ) -> Result<InstalledPackage, Error> {
        self.once_only(name)?;
        // The kept versions would be left without the package they belong to.
        let kept = self.db.kept_versions(name)?;
        if !kept.is_empty() {
            let versions = kept.into_iter().map(|p| p.version).collect();
            return Err(maintain::kept_versions(name, versions));
        }
        // A service FERRO started does not outlive its package.
        if self.db.installed(name)?.is_some() {
            self.stop_service_of(name)?;
        }
        // Removing needs no network: the downloader is only part of the installer.
        let downloader = Downloader::new(DownloadOptions::default())?;
        let installer = Installer::new(&self.paths, &downloader, None, self.platform);
        let package = installer.uninstall(&mut self.db, name, force, undoes)?;
        // A pin is about an installed package: it goes with it, and so does a
        // quarantine.
        self.db.unpin(name)?;
        self.db.quarantine_remove(name)?;
        Ok(package)
    }

    /// The installed packages, by name.
    pub fn list(&self) -> Result<Vec<InstalledPackage>, Error> {
        Ok(self.db.all_installed()?)
    }

    pub fn installed(&self, name: &str) -> Result<Option<InstalledPackage>, Error> {
        Ok(self.db.installed(name)?)
    }

    /// What is known about a package: its formula, and whether it is installed.
    pub fn info(&self, target: &Target) -> Result<Info, Error> {
        let (formula, registry) = match self.resolve(target) {
            Ok(found) => found,
            Err(error) => self.installed_formula(target).ok_or(error)?,
        };
        let name = &formula.package.name;
        let withdrawn = self.registries.all_withdrawals();
        let withdrawn = withdrawn.filter(|(of, w)| *of == registry && w.name == *name);
        let installed = self.db.installed(name)?;
        let own = installed.as_ref().filter(|p| p.registry == registry);
        let unfollowed = own.map(|p| self.unfollowed_one(p)).transpose()?;
        Ok(Info {
            release: self.last_release(&registry, &formula),
            retired: ended::Ended::new(self).of(&registry, &formula),
            unfollowed: unfollowed.flatten(),
            withdrawn: withdrawn
                .map(|(_, withdrawal)| withdrawal.clone())
                .collect(),
            binary: formula.binary_for(self.platform).cloned(),
            installed,
            platform: self.platform,
            formula,
            registry,
        })
    }

    /// The formula kept with an installed package that was withdrawn, or that its registry
    /// has no more, when it is the version asked for: there is no other one to say what it is.
    /// With its registry named, what this one has is asked for.
    fn installed_formula(&self, target: &Target) -> Option<(Formula, String)> {
        let Target::Package(spec) = target else {
            return None;
        };
        let package = self.db.installed(spec.name.as_str()).ok()??;
        let version = ferro_model::parse_version(&package.version).ok()?;
        let from = spec.registry.as_ref();
        let asked = spec.version.is_none_or(|wanted| wanted.matches(&version))
            && from.is_none_or(|registry| *registry == package.registry);
        if !asked {
            return None;
        }
        let withdrawn = self.withdrawal_of(&package).is_some();
        if !withdrawn && (from.is_some() || self.unfollowed_one(&package).ok()?.is_none()) {
            return None;
        }
        let formula = ferro_formula::parse_kept(package.formula.as_deref()?, &package.name).ok()?;
        Some((formula, package.registry))
    }

    /// The last operations, most recent first.
    pub fn history(&self, limit: u32) -> Result<Vec<TransactionRecord>, Error> {
        Ok(self.db.history(limit)?)
    }

    // ----- Configuration -----------------------------------------------------------------

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Changes a setting and writes the configuration.
    pub fn set_config(&mut self, key: &str, value: &str) -> Result<(), Error> {
        let mut config = self.config.clone();
        config.set(key, value)?;
        config.save(&self.paths.config_file())?;
        self.config = config;
        // It may be another one.
        self.mirror_state = MirrorState::default();
        Ok(())
    }

    /// Back to the defaults.
    pub fn reset_config(&mut self) -> Result<(), Error> {
        let config = Config::default();
        config.save(&self.paths.config_file())?;
        self.config = config;
        Ok(())
    }
}

/// Whether `path` is inside `directory`.
fn is_inside(path: &Path, directory: &Path) -> bool {
    path.starts_with(directory)
}

mod brewtaps;
#[cfg(test)]
mod brewtests;
#[cfg(test)]
mod checktests;
#[cfg(test)]
mod reproducetests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod withdrawntests;
