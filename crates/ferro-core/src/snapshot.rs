//! `ferro snapshot`: the whole software environment of a machine, written down to
//! be restored there or rebuilt elsewhere: the packages at their exact versions,
//! the registries they come from (with their keys), the pins, which packages were
//! asked for and which were built from source, the services that were running, the
//! machine and the FERRO that took it. A snapshot is a bundle with those extras:
//! `ferro bundle import` reads it too.
//!
//! And the packages and applications of Homebrew that FERRO takes care of. In the file that
//! is saved they are in comments: a FERRO that does not know them, which refuses what it does
//! not know, goes on listing its snapshots and restoring its own packages from them. One that
//! is exported says them plainly: an older FERRO refuses it, and forgets nothing silently.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use ferro_brew::service::State;
use ferro_brew::{BrewFormula, CaskEntry, caskroom, valid_name, valid_version};
use ferro_model::{PackageName, format_date};
use serde::{Deserialize, Serialize};

use crate::brewback::{BrewBack, BrewState, Todo, Wanted};
use crate::brewcask::has_digest;
use crate::{Bundle, Error, Ferro, Progress, ServiceAction, Synced};

/// What the lines of a saved snapshot about the packages of Homebrew begin with.
const COMMENT: &str = "#|";

/// The packages of Homebrew in a snapshot.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrewPart {
    /// Where they were.
    pub prefix: String,
    /// Those that ran in the background.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<String>,
    #[serde(default, rename = "package", skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<BrewState>,
    #[serde(default, rename = "application", skip_serializing_if = "Vec::is_empty")]
    pub applications: Vec<BrewState>,
}

impl BrewPart {
    /// As comments, for the end of a saved snapshot.
    fn to_comments(&self) -> String {
        #[derive(Serialize)]
        struct Alone<'a> {
            homebrew: &'a BrewPart,
        }
        let text = toml::to_string_pretty(&Alone { homebrew: self }).unwrap_or_default();
        let lines = text.lines().map(|line| format!("{COMMENT} {line}\n"));
        format!(
            "\n# The packages of Homebrew. FERRO 0.58 and before do not read them.\n{}",
            lines.collect::<String>()
        )
    }

    /// The same, read: only at the end, where nothing else of the file can be.
    pub(crate) fn among_comments(text: &str) -> Option<Result<BrewPart, String>> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Alone {
            homebrew: BrewPart,
        }
        let lines = text.trim_end().lines().rev();
        let lines = lines.map_while(|line| line.strip_prefix(COMMENT));
        let mut lines: Vec<&str> = lines.collect();
        if lines.is_empty() {
            return None;
        }
        lines.reverse();
        let read = toml::from_str::<Alone>(&lines.join("\n"));
        let read = read.map(|alone| alone.homebrew);
        Some(read.map_err(|error| error.message().to_owned()))
    }

    /// What is wrong in it: names become names of files.
    pub(crate) fn problem(&self) -> Option<String> {
        let valid: [fn(&str) -> bool; 2] = [valid_version, caskroom::valid_version];
        let all = [&self.packages, &self.applications];
        for (states, valid) in all.into_iter().zip(valid) {
            let mut seen = HashSet::new();
            for state in states {
                let name = ferro_security::printable(&state.name, 64);
                if !valid_name(&state.name) || !valid(&state.version) {
                    let version = ferro_security::printable(&state.version, 64);
                    return Some(format!("`{name} {version}` is not a package"));
                }
                if !seen.insert(&state.name) {
                    return Some(format!("{name} is in it twice"));
                }
            }
        }
        let mut services = self.services.iter();
        let odd = services.find(|name| !valid_name(name))?;
        let name = ferro_security::printable(odd, 64);
        Some(format!("`{name}` is not a package"))
    }
}

/// A saved snapshot.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct SnapshotInfo {
    pub name: String,
    pub path: PathBuf,
    pub created: String,
    pub platform: Option<String>,
    pub packages: usize,
    pub services: usize,
    /// How many packages, and applications, of Homebrew; `None`: it says nothing of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub homebrew: Option<usize>,
}

/// What a restoration did.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Restored {
    pub synced: Synced,
    /// Services started again, as they were running.
    pub services_started: Vec<String>,
    /// What deserves attention (another machine, a service that could not start).
    pub warnings: Vec<String>,
}

impl Ferro {
    fn snapshots_dir(&self) -> PathBuf {
        self.paths.root.join("snapshots")
    }

    fn snapshot_file(&self, name: &str) -> Result<PathBuf, Error> {
        let name = PackageName::new(name)?;
        Ok(self.snapshots_dir().join(format!("{}.toml", name.as_str())))
    }

    /// The environment as it is now, as a snapshot (not saved).
    pub fn snapshot_take(&self) -> Result<Bundle, Error> {
        let mut bundle = self.bundle_export()?;
        bundle.platform = Some(self.platform.to_string());
        bundle.ferro = Some(crate::VERSION.to_owned());
        bundle.services = self
            .services()
            .unwrap_or_default()
            .into_iter()
            .filter(|service| service.state == "running")
            .map(|service| service.package)
            .collect();
        bundle.homebrew = self.brew_part()?;
        Ok(bundle)
    }

    /// The packages of Homebrew as they are now, if FERRO takes care of them, or if there is
    /// none.
    fn brew_part(&self) -> Result<Option<BrewPart>, Error> {
        if self.brew_tag().is_err() {
            return Ok(None);
        }
        let place = self.brew_place()?;
        let (packages, casks) = (place.prefix.all(), self.cask_list()?);
        let none = packages.is_empty() && casks.is_empty();
        if !none && !self.brew_adopted()? {
            return Ok(None);
        }
        let services = match none {
            true => Vec::new(),
            false => self.brew_services()?,
        };
        let running = |state: &State| matches!(state, State::Running { .. });
        let services = services.into_iter().filter(|s| running(&s.state));
        Ok(Some(BrewPart {
            prefix: place.prefix.root().display().to_string(),
            services: services.map(|service| service.name).collect(),
            packages: packages.iter().map(BrewState::of).collect(),
            applications: casks.iter().filter_map(BrewState::of_application).collect(),
        }))
    }

    /// What of the packages of Homebrew in a snapshot could not come back once it is gone:
    /// why, and which ones.
    pub fn snapshot_doubts(&self, snapshot: &Bundle) -> Vec<(String, Vec<String>)> {
        let mut doubts: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        let Some(part) = &snapshot.homebrew else {
            return Vec::new();
        };
        let mut doubt = |why, state: &BrewState| {
            doubts.entry(why).or_default().push(state.name.clone());
        };
        const ELSEWHERE: &str = "Homebrew does not publish them as they are";
        let gone = |state: &BrewState| match state.from.as_deref() {
            None => false,
            Some("file" | "HEAD") => true,
            // Its file was kept when it was installed.
            Some(tap) => !self.brew_tap_knows(tap, &state.name, &state.version),
        };
        const UNKNOWN: &str = "nothing is known of these versions";
        for state in &part.packages {
            if gone(state) {
                doubt(ELSEWHERE, state);
            } else if state.from.is_none()
                && (self.brew_kept::<BrewFormula>(&state.name, &state.version)).is_none()
            {
                doubt(UNKNOWN, state);
            }
        }
        for state in &part.applications {
            let kept = self.brew_kept::<CaskEntry>(&state.name, &state.version);
            match kept.map(|kept| kept.entry) {
                _ if gone(state) => doubt(ELSEWHERE, state),
                _ if state.from.is_some() => {}
                None => doubt(UNKNOWN, state),
                Some(cask) if cask.auto_updates => doubt("they update themselves", state),
                Some(cask) if !has_digest(&cask) => {
                    doubt("their vendor gives no digest to check them by", state);
                }
                Some(_) => {}
            }
        }
        let doubts = doubts.into_iter();
        doubts.map(|(why, names)| (why.to_owned(), names)).collect()
    }

    /// What every saved snapshot says of the packages of Homebrew. One that cannot be read
    /// is told by the commands about snapshots.
    pub(crate) fn snapshots_of_homebrew(&self) -> Vec<BrewPart> {
        let files = fs::read_dir(self.snapshots_dir())
            .into_iter()
            .flatten()
            .flatten();
        let files = files.map(|entry| entry.path());
        let files = files.filter(|path| path.extension().is_some_and(|e| e == "toml"));
        files
            .filter_map(|path| Bundle::load(&path).ok()?.homebrew)
            .collect()
    }

    /// Whether the packages of Homebrew stay as they are when `snapshot` is restored, and
    /// why.
    pub fn snapshot_leaves_homebrew(&self, snapshot: &Bundle) -> Result<Option<String>, Error> {
        let here = match self.brew_tag() {
            Ok(_) => !self.brew_list()?.is_empty() || !self.cask_list()?.is_empty(),
            Err(_) => false,
        };
        let Some(part) = &snapshot.homebrew else {
            return Ok(match here && self.brew_adopted()? {
                true => Some("this snapshot says nothing of them".to_owned()),
                false => None,
            });
        };
        if part.packages.is_empty() && part.applications.is_empty() && !here {
            return Ok(None);
        }
        if let Err(error) = self.brew_tag() {
            return Ok(Some(error.to_string()));
        }
        // Those of someone who did not ask FERRO to take care of them are not to be removed.
        if here && !self.brew_adopted()? {
            let root = self.brew_place()?.prefix.root().display().to_string();
            return Ok(Some(format!(
                "FERRO does not take care of those of {root} (`ferro config set homebrew.prefix {root}`)"
            )));
        }
        Ok(None)
    }

    /// What making the packages of Homebrew what a snapshot says comes to. Those it does not
    /// have are removed, as for FERRO's own. `given`: it is not one that was saved here, and
    /// does not choose the directories of applications.
    pub fn brew_plan_restore(&self, part: &BrewPart, given: bool) -> Result<BrewBack, Error> {
        self.policy_usable()?;
        let place = self.brew_place()?;
        let mut wanted = Wanted::default();
        for package in place.prefix.names() {
            wanted.packages.insert(package, None);
        }
        for cask in self.cask_list()? {
            wanted.applications.insert(cask.token, None);
        }
        for state in &part.packages {
            // It may have another name since.
            let name = place.prefix.current_name(state.name.clone());
            let state = BrewState {
                name: name.clone(),
                ..state.clone()
            };
            wanted.packages.insert(name, Some(state));
        }
        let mut elsewhere = Vec::new();
        for state in &part.applications {
            let mut state = state.clone();
            // It may have another name since, too.
            state.name = caskroom::current_name(&place.prefix, &state.name);
            if given {
                // One that is not even a directory counts too.
                let theirs = self.cask_elsewhere(&state.places);
                if !theirs.is_ok_and(|theirs| theirs.is_empty()) {
                    elsewhere.push(state.name.clone());
                }
                state.places.retain(|key, _| key == "languages");
            }
            wanted.applications.insert(state.name.clone(), Some(state));
        }
        let mut said = Vec::new();
        if !elsewhere.is_empty() {
            said.push(format!(
                "{}: the directories this file chose are not used, those of here are",
                elsewhere.join(", ")
            ));
        }
        let root = place.prefix.root().display().to_string();
        if part.prefix != root {
            said.push(format!(
                "they were in {}, and are in {root} now",
                part.prefix
            ));
        }
        self.brew_plan_back(Todo::for_all(wanted, part.services.clone(), said))
    }

    /// Whether `file` was saved by this FERRO: not a file that someone gave.
    pub fn is_saved_snapshot(&self, file: &Path) -> bool {
        let real = |path: &Path| fs::canonicalize(path).ok();
        real(&self.snapshots_dir())
            .is_some_and(|saved| real(file).is_some_and(|file| file.parent() == Some(&saved)))
    }

    /// Starts again the services of Homebrew's packages that a plan names
    /// ([`BrewBack::services`]): those that were started, and why others were not.
    pub fn brew_restore_services(&mut self, services: &[String]) -> (Vec<String>, Vec<String>) {
        let (mut started, mut problems) = (Vec::new(), Vec::new());
        if services.is_empty() {
            return (started, problems);
        }
        let running: Vec<String> = match self.brew_services() {
            Ok(services) => (services.into_iter())
                .filter(|service| matches!(service.state, State::Running { .. }))
                .map(|service| service.name)
                .collect(),
            Err(_) => Vec::new(),
        };
        for name in services.iter().filter(|name| !running.contains(name)) {
            match self.brew_service(name, ServiceAction::Start) {
                Ok(_) => started.push(name.clone()),
                Err(error) => {
                    problems.push(format!("the service of {name} did not start: {error}"));
                }
            }
        }
        (started, problems)
    }

    /// Takes a snapshot and saves it under `name` (by default `snapshot-<date>-<time>`),
    /// never over another one. Snapshots beyond `snapshots.keep` are not removed
    /// here: `ferro clean` does it, after asking.
    pub fn snapshot_create(&self, name: Option<&str>) -> Result<(String, PathBuf, Bundle), Error> {
        let name = match name {
            Some(name) => name.to_owned(),
            None => {
                let now = ferro_db::now();
                let seconds = now.rem_euclid(86_400);
                format!(
                    "snapshot-{}-{:02}{:02}{:02}",
                    format_date(now),
                    seconds / 3600,
                    seconds % 3600 / 60,
                    seconds % 60
                )
            }
        };
        let file = self.snapshot_file(&name)?;
        if file.exists() {
            return Err(Error::SnapshotExists(name));
        }
        // What brings the packages of Homebrew back: the catalog of tomorrow has others.
        if self.brew_enabled()
            && let Ok(Some(index)) = self.brew_known()
        {
            self.brew_keep_all(&index);
        }
        let bundle = self.snapshot_take()?;
        let directory = self.snapshots_dir();
        fs::create_dir_all(&directory).map_err(|source| Error::Io {
            action: "create",
            path: directory.display().to_string(),
            source,
        })?;
        let own = Bundle {
            homebrew: None,
            ..bundle.clone()
        };
        let mut text = own.to_toml().replacen(
            "# A FERRO bundle:",
            "# A FERRO snapshot (`ferro snapshot restore` brings it back). As a bundle:",
            1,
        );
        if let Some(part) = &bundle.homebrew {
            text.push_str(&part.to_comments());
        }
        // Whole, or not there: with a part of it only, the rest would be removed.
        ferro_brew::fs::write_atomically(&file, text.as_bytes())?;
        Ok((name, file, bundle))
    }

    /// The saved snapshots, the most recent first.
    pub fn snapshots(&self) -> Result<Vec<SnapshotInfo>, Error> {
        let mut snapshots = Vec::new();
        for entry in fs::read_dir(self.snapshots_dir())
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            let Some(name) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".toml"))
                .map(str::to_owned)
            else {
                continue;
            };
            let bundle = match Bundle::load(&path) {
                Ok(bundle) => bundle,
                // The others are still of use.
                Err(error) => {
                    tracing::warn!("{} cannot be read: {error}", path.display());
                    continue;
                }
            };
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            snapshots.push((
                modified,
                SnapshotInfo {
                    name,
                    created: bundle.created.clone(),
                    platform: bundle.platform.clone(),
                    packages: bundle.packages.len(),
                    services: bundle.services.len(),
                    homebrew: (bundle.homebrew.as_ref())
                        .map(|part| part.packages.len() + part.applications.len()),
                    path,
                },
            ));
        }
        snapshots.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.name.cmp(&a.1.name)));
        Ok(snapshots.into_iter().map(|(_, info)| info).collect())
    }

    /// A saved snapshot by name, or a snapshot (or bundle) file.
    pub fn snapshot(&self, name_or_file: &str) -> Result<(PathBuf, Bundle), Error> {
        let path = if name_or_file.contains('/') || name_or_file.ends_with(".toml") {
            PathBuf::from(name_or_file)
        } else {
            let file = self.snapshot_file(name_or_file)?;
            if !file.is_file() {
                return Err(Error::UnknownSnapshot(name_or_file.to_owned()));
            }
            file
        };
        let bundle = Bundle::load(&path)?;
        Ok((path, bundle))
    }

    /// Forgets a saved snapshot (the installed packages stay).
    pub fn snapshot_remove(&self, name: &str) -> Result<PathBuf, Error> {
        let file = self.snapshot_file(name)?;
        if !file.is_file() {
            return Err(Error::UnknownSnapshot(name.to_owned()));
        }
        fs::remove_file(&file).map_err(|source| Error::Io {
            action: "remove",
            path: file.display().to_string(),
            source,
        })?;
        Ok(file)
    }

    /// The snapshots beyond the `snapshots.keep` most recent (none when it is 0).
    pub fn snapshots_expired(&self) -> Result<Vec<SnapshotInfo>, Error> {
        let keep = self.config.snapshots.keep as usize;
        if keep == 0 {
            return Ok(Vec::new());
        }
        Ok(self.snapshots()?.into_iter().skip(keep).collect())
    }

    /// Makes the environment what the snapshot says: its registries added, its
    /// packages installed at their versions, pins set, the packages it does not have
    /// removed, then its services started again. Builds from source must have been
    /// accepted by the caller (see [`plan_bundle`](Self::plan_bundle)).
    pub fn snapshot_restore(
        &mut self,
        snapshot: &Bundle,
        progress: &mut dyn Progress,
    ) -> Result<Restored, Error> {
        let mut restored = Restored::default();
        if let Some(platform) = &snapshot.platform
            && *platform != self.platform.to_string()
        {
            restored.warnings.push(format!(
                "taken on {platform}, restored on {}: packages built for it are installed for this machine",
                self.platform
            ));
        }
        restored.synced = self.bundle_sync(snapshot, true, progress)?;
        if !snapshot.services.is_empty() {
            let manager = self.service_manager();
            match manager.available() {
                Err(error) => restored.warnings.push(format!(
                    "its services were not started ({}): {error}",
                    snapshot.services.join(", ")
                )),
                Ok(()) => {
                    for service in &snapshot.services {
                        match self.service_start(service) {
                            Ok(_) => restored.services_started.push(service.clone()),
                            Err(error) => restored
                                .warnings
                                .push(format!("the service of {service} did not start: {error}")),
                        }
                    }
                }
            }
        }
        Ok(restored)
    }
}

/// A snapshot as JSON (`ferro snapshot export --format json`).
pub fn snapshot_json(bundle: &Bundle) -> String {
    serde_json::to_string_pretty(bundle).unwrap_or_default()
}
