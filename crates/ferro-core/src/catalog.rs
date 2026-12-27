//! The official catalog, refreshed by `ferro update` without a new FERRO. It is published
//! next to the binaries, at the same addresses, and signed as they are: nothing takes the
//! place of the catalog in use unless
//!
//! - its SHA-256 is the one published with it;
//! - its attestation is genuine, and says that the CI of FERRO, on `dev` or `master`, made
//!   this very archive under the name `ferro-catalog.tar.gz`;
//! - it says itself that it is a catalog, with a number higher than that of the catalog
//!   embedded in this FERRO and of the last one downloaded, and it has not expired;
//! - this FERRO can read formulas in it.
//!
//! Whatever goes wrong, what was there stays. The archive is kept as it was signed in
//! `~/.ferro/catalog/`, and `state.json` there says which one is in use, with its SHA-256:
//! it is compared each time FERRO starts, and the embedded catalog is used if it differs.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ferro_archive::Limits;
use ferro_attest::{Attestation, TrustRoot};
use ferro_config::{Config, OfficialCatalog, Paths};
use ferro_downloader::{Ask, DownloadError, Downloader, Options as DownloadOptions};
use ferro_registry::catalog::Header;
use ferro_registry::{Catalog, OFFICIAL_REGISTRY, Unreadable};
use ferro_security::Sha256Hex;
use serde::{Deserialize, Serialize};

use crate::selfupdate::Signer;
use crate::taps::TapUpdate;
use crate::{Asker, Check, Error, Ferro, Status};

/// The archive, where it is published and in its attestation.
pub const ARCHIVE: &str = "ferro-catalog.tar.gz";
/// A catalog of 123 packages is 50 kB, and 250 kB once decompressed.
const LIMITS: Limits = Limits {
    max_entries: 100_000,
    max_bytes: 64 * 1024 * 1024,
};
/// The most that is received before anything is checked: what announces the catalog, the
/// catalog, its signature.
const MOST: [usize; 3] = [64 * 1024, 16 * 1024 * 1024, 1024 * 1024];
/// Nobody waits longer for something FERRO can do without.
const PATIENCE: Duration = Duration::from_secs(15);

/// Where the catalog is published, who signs it, and which one is embedded here.
#[derive(Debug)]
pub(crate) struct Publisher {
    pub sources: Vec<String>,
    pub signer: Signer,
    pub trust: TrustRoot,
    pub embedded: u64,
}

impl Publisher {
    pub(crate) fn of_ferro() -> Publisher {
        Publisher {
            sources: Ferro::self_sources(),
            signer: Signer::default(),
            trust: TrustRoot::sigstore(),
            embedded: ferro_registry::EMBEDDED_VERSION,
        }
    }
}

/// What is published next to the archive (`<archive>.json`), to know whether to download
/// it. It is not signed: the archive is.
#[derive(Debug, Deserialize)]
pub(crate) struct Announced {
    pub version: u64,
    sha256: String,
    #[serde(skip)]
    source: String,
}

impl Announced {
    /// Whether this archive is the one announced.
    pub(crate) fn is(&self, archive: &[u8]) -> bool {
        sha256(archive).is_ok_and(|digest| self.sha256.eq_ignore_ascii_case(&digest))
    }
}

/// The catalog downloaded last (`state.json`).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
struct State {
    version: u64,
    sha256: String,
    source: String,
    downloaded_at: i64,
    /// The last time a published catalog was compared with this one.
    checked_at: i64,
}

/// The official catalog in use.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Official {
    /// Downloaded by `ferro update`; otherwise it is the one embedded in FERRO.
    pub published: bool,
    /// Its number; not known when this FERRO was not built by its CI.
    pub version: Option<u64>,
    pub created: Option<String>,
    pub expires: Option<String>,
    pub commit: Option<String>,
    pub source: Option<String>,
    pub downloaded_at: Option<i64>,
    pub checked_at: Option<i64>,
    /// Whether `ferro update` looks for a newer one.
    pub refreshed: bool,
    /// Its formulas that need a newer FERRO.
    pub unreadable: Vec<Unreadable>,
}

/// How looking for a newer catalog ended, when nothing went wrong.
#[derive(Debug)]
enum Looked {
    Replaced,
    /// The one in use is the latest.
    Same,
    /// The latest is older than the one there was already.
    Older(u64),
    NotPublished,
}

/// Whether a published catalog may be used at all.
pub(crate) fn wanted(setting: OfficialCatalog, embedded: u64) -> bool {
    match setting {
        OfficialCatalog::Auto => embedded > 0,
        OfficialCatalog::Published => true,
        OfficialCatalog::Embedded => false,
    }
}

fn state_file(paths: &Paths) -> PathBuf {
    paths.catalog().join("state.json")
}

/// The archive of a catalog here, and its attestation.
fn files(paths: &Paths, sha256: &str) -> [PathBuf; 2] {
    let file = |kind| paths.catalog().join(format!("{sha256}.{kind}"));
    [file("tar.gz"), file("sigstore.json")]
}

fn read_state(paths: &Paths) -> Result<Option<State>, String> {
    let file = state_file(paths);
    let shown = |problem: String| format!("{}: {problem}", file.display());
    let text = match std::fs::read(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(shown(e.to_string())),
    };
    let state: State = serde_json::from_slice(&text).map_err(|e| shown(e.to_string()))?;
    // It names files.
    Sha256Hex::parse(&state.sha256).map_err(|e| shown(e.to_string()))?;
    Ok(Some(state))
}

fn open(archive: &[u8]) -> Result<Catalog, String> {
    let files = ferro_archive::read_tar_gz(archive, LIMITS).map_err(|e| e.to_string())?;
    Catalog::read(files).map_err(|e| e.to_string())
}

/// The catalog that was downloaded, if it is newer than the one embedded and is still what
/// it was then.
fn in_place(paths: &Paths, embedded: u64) -> Result<Option<Catalog>, String> {
    let Some(state) = read_state(paths)?.filter(|state| state.version > embedded) else {
        return Ok(None);
    };
    let [file, _] = files(paths, &state.sha256);
    let shown = |problem: String| format!("{}: {problem}", file.display());
    let archive = std::fs::read(&file).map_err(|e| shown(e.to_string()))?;
    if sha256(&archive).map_err(shown)? != state.sha256 {
        return Err(shown("it changed since it was downloaded".to_owned()));
    }
    let catalog = open(&archive).map_err(shown)?;
    if catalog.header.version != state.version {
        return Err(shown("it is not the one that was downloaded".to_owned()));
    }
    Ok(Some(catalog))
}

/// The catalog to use in place of the one embedded, if any, and why the one that was
/// downloaded cannot be.
pub(crate) fn load(paths: &Paths, config: &Config) -> (Option<Catalog>, Option<String>) {
    let embedded = ferro_registry::EMBEDDED_VERSION;
    if !wanted(config.registry.official, embedded) {
        return (None, None);
    }
    // Another FERRO may be replacing it: its files are then those of the next look.
    match in_place(paths, embedded).or_else(|_| in_place(paths, embedded)) {
        Ok(catalog) => (catalog, None),
        Err(problem) => (
            None,
            Some(format!(
                "the official catalog downloaded is not used, the one of this ferro is: {problem} (`ferro update` downloads it again)"
            )),
        ),
    }
}

/// Puts something in place of what a file held, on the disk when this returns.
fn put(file: &Path, content: &[u8]) -> Result<(), String> {
    let shown = |e: std::io::Error| format!("{}: {e}", file.display());
    let aside = file.with_extension("new");
    ferro_platform::write_flushed(&aside, content).map_err(shown)?;
    std::fs::rename(&aside, file).map_err(shown)
}

impl Ferro {
    /// The official catalog in use.
    pub fn official(&self) -> Official {
        let embedded = ferro_registry::EMBEDDED_VERSION;
        let refreshed = wanted(self.config.registry.official, embedded);
        let header: Option<&Header> = self.registries.official_catalog();
        let state = header.and_then(|_| read_state(&self.paths).ok().flatten());
        Official {
            published: header.is_some(),
            version: header
                .map(|header| header.version)
                .or((embedded > 0).then_some(embedded)),
            created: header.map(|header| header.created.clone()),
            expires: header.map(|header| header.expires.clone()),
            commit: header.and_then(|header| header.commit.clone()),
            source: state.as_ref().map(|state| state.source.clone()),
            downloaded_at: state.as_ref().map(|state| state.downloaded_at),
            checked_at: state.as_ref().map(|state| state.checked_at),
            refreshed,
            unreadable: self.registries.unreadable().to_vec(),
        }
    }

    /// Why the official registry may have a package `name` it does not show: the last
    /// catalog downloaded is not the one in use, or has a formula of it that this FERRO
    /// cannot read.
    pub(crate) fn official_aside(&self, name: &str) -> Option<String> {
        let embedded = ferro_registry::EMBEDDED_VERSION;
        if self.registries.official_catalog().is_some() {
            let mut unreadable = self.registries.unreadable().iter();
            return (unreadable.any(|left| left.package == name)).then(|| {
                format!("what `official` has of `{name}` needs a newer ferro (`ferro self update`)")
            });
        }
        match read_state(&self.paths) {
            Ok(None) => None,
            Ok(Some(state)) if state.version <= embedded => None,
            _ if wanted(self.config.registry.official, embedded) => Some(
                "the catalog downloaded cannot be used (`ferro update` downloads it again), and \
                 the one of this ferro does not have it"
                    .to_owned(),
            ),
            _ => Some(
                "the catalog downloaded is left aside (`ferro config get registry.official`), \
                 and the one of this ferro does not have it"
                    .to_owned(),
            ),
        }
    }

    /// Checks the official catalog in use now, its attestation included; no attestation:
    /// it is the one embedded in FERRO (`ferro tap verify official`).
    pub fn official_verify(&self) -> Result<(Official, Option<Attestation>), Error> {
        self.official_verify_by(&Publisher::of_ferro())
    }

    pub(crate) fn official_verify_by(
        &self,
        publisher: &Publisher,
    ) -> Result<(Official, Option<Attestation>), Error> {
        let official = self.official();
        if !official.refreshed {
            return Ok((official, None));
        }
        let check = || -> Result<Option<Attestation>, String> {
            if in_place(&self.paths, publisher.embedded)?.is_none() {
                return Ok(None);
            }
            let Some(state) = read_state(&self.paths)? else {
                return Ok(None);
            };
            let [archive, bundle] = files(&self.paths, &state.sha256);
            let shown = |file: &Path, e: std::io::Error| format!("{}: {e}", file.display());
            let bytes = std::fs::read(&archive).map_err(|e| shown(&archive, e))?;
            let text = std::fs::read_to_string(&bundle).map_err(|e| shown(&bundle, e))?;
            publisher
                .signer
                .attested(ARCHIVE, &bytes, &text, &publisher.trust)
                .map(Some)
        };
        Ok((official, check().map_err(Error::Catalog)?))
    }

    /// Looks for a newer official catalog, and uses it; `None` when the settings, or a
    /// FERRO that does not know which catalog it embeds, ask for nothing.
    pub(crate) fn update_official(&mut self) -> Option<TapUpdate> {
        let embedded = ferro_registry::EMBEDDED_VERSION;
        wanted(self.config.registry.official, embedded)
            .then(|| self.update_official_from(&Publisher::of_ferro()))
    }

    pub(crate) fn update_official_from(&mut self, publisher: &Publisher) -> TapUpdate {
        let looked = self.look_for_catalog(publisher);
        self.reload_registries();
        let mut notes = Vec::new();
        match looked {
            Ok(Looked::Replaced | Looked::Same | Looked::NotPublished) => {}
            Ok(Looked::Older(version)) => notes.push(format!(
                "the catalog published now ({version}) is older than the one here, which stays"
            )),
            Err(problem) => {
                tracing::debug!("the official catalog was not refreshed: {problem}");
                notes.push(format!("not refreshed, the one here stays: {problem}"));
            }
        }
        let unreadable = self.registries.unreadable();
        if !unreadable.is_empty() {
            notes.push(needs_newer(unreadable));
        }
        let formulas = self.registries.registries();
        let formulas = formulas.iter().find(|(name, _)| *name == OFFICIAL_REGISTRY);
        TapUpdate {
            formulas: formulas.map(|(_, count)| *count),
            created: self.official().created,
            notes,
            ..TapUpdate::named(OFFICIAL_REGISTRY.to_owned())
        }
    }

    fn look_for_catalog(&self, publisher: &Publisher) -> Result<Looked, String> {
        let work = self
            .paths
            .tmp()
            .join(format!("catalog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
        let looked = self.look_in(publisher, &work);
        let _ = std::fs::remove_dir_all(&work);
        looked
    }

    fn look_in(&self, publisher: &Publisher, work: &Path) -> Result<Looked, String> {
        // The other address is the second attempt.
        let askers = self.askers(impatient(&self.config), self.mirror());
        let mut problems = Vec::new();
        for asker in askers.map_err(|e| e.to_string())? {
            let looked = published(&asker.downloader, publisher, work)
                .and_then(|published| self.look_among(&published, &asker, publisher, work));
            match looked {
                Ok(Looked::NotPublished) => {}
                Ok(looked) => {
                    if asker.mirrored && !problems.is_empty() {
                        // It may be older: it never serves without a word.
                        tracing::warn!("{}: the mirror is asked instead", problems.join("; "));
                    }
                    return Ok(looked);
                }
                Err(problem) => problems.push(problem),
            }
        }
        match problems.is_empty() {
            true => Ok(Looked::NotPublished),
            false => Err(problems.join("; ")),
        }
    }

    /// Takes the newest of those that are published, the newest first.
    fn look_among(
        &self,
        published: &[Announced],
        asker: &Asker,
        publisher: &Publisher,
        work: &Path,
    ) -> Result<Looked, String> {
        let Some(latest) = published.first().map(|announced| announced.version) else {
            return Ok(Looked::NotPublished);
        };

        // Never one that is not newer than all those known; the same one again only if its
        // files are no longer what they were.
        let state = read_state(&self.paths).ok().flatten();
        let seen = state.as_ref().map_or(0, |state| state.version);
        let floor = seen.max(publisher.embedded);
        let again = |announced: &Announced| {
            state.as_ref().is_some_and(|state| {
                state.version > publisher.embedded
                    && announced.version == state.version
                    && announced.sha256 == state.sha256
                    && !matches!(in_place(&self.paths, publisher.embedded), Ok(Some(_)))
            })
        };
        let mut problems = Vec::new();
        for announced in published {
            if announced.version <= floor && !again(announced) {
                continue;
            }
            match self.take(asker, announced, publisher, work) {
                Ok(()) => return Ok(Looked::Replaced),
                Err(problem) => {
                    problems.push(format!("{}: {problem}", source_of(asker, announced)));
                }
            }
        }
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        if let Some(mut state) = state {
            state.checked_at = ferro_db::now();
            self.record(&state)?;
        }
        Ok(if latest < seen {
            Looked::Older(latest)
        } else {
            Looked::Same
        })
    }

    /// Downloads a catalog, checks it, and puts it in place.
    fn take(
        &self,
        asker: &Asker,
        announced: &Announced,
        publisher: &Publisher,
        work: &Path,
    ) -> Result<(), String> {
        let Received {
            archive,
            bundle,
            catalog,
        } = received(asker, announced, publisher, work)?;
        let (digest, version) = (announced.sha256.clone(), catalog.header.version);
        self.place(&digest, &archive, &bundle)?;
        let now = ferro_db::now();
        self.record(&State {
            version,
            sha256: digest,
            source: source_of(asker, announced),
            downloaded_at: now,
            checked_at: now,
        })?;
        tracing::info!(
            version,
            source = announced.source,
            "official catalog refreshed"
        );
        self.forget_others();
        Ok(())
    }

    /// Writes the files of a catalog beside those of the one in use: they are on the disk,
    /// names included, before anything says that they are in use.
    fn place(&self, sha256: &str, archive: &[u8], bundle: &[u8]) -> Result<(), String> {
        let directory = self.paths.catalog();
        let shown = |e: std::io::Error| format!("{}: {e}", directory.display());
        std::fs::create_dir_all(&directory).map_err(shown)?;
        let [archive_file, bundle_file] = files(&self.paths, sha256);
        put(&archive_file, archive)?;
        put(&bundle_file, bundle)?;
        ferro_platform::flush_alone([&*directory, &self.paths.root]).map_err(shown)
    }

    /// Says which catalog is in use, in one step.
    fn record(&self, state: &State) -> Result<(), String> {
        let text = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
        let directory = self.paths.catalog();
        put(&state_file(&self.paths), text.as_bytes())?;
        ferro_platform::flush_alone([&*directory])
            .map_err(|e| format!("{}: {e}", directory.display()))
    }

    /// Removes the catalogs that are no longer in use. Losing one costs a download.
    fn forget_others(&self) {
        let Ok(Some(state)) = read_state(&self.paths) else {
            return;
        };
        let [archive, bundle] = files(&self.paths, &state.sha256);
        let used = [archive, bundle, state_file(&self.paths)];
        let there = std::fs::read_dir(self.paths.catalog());
        for entry in there.into_iter().flatten().flatten() {
            if !used.contains(&entry.path()) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// Where a catalog came from, as it is told.
fn source_of(asker: &Asker, announced: &Announced) -> String {
    match asker.mirrored {
        true => format!("{} (from the mirror)", announced.source),
        false => announced.source.clone(),
    }
}

/// Who downloads what FERRO can do without. The other address is the second attempt.
pub(crate) fn impatient(config: &Config) -> DownloadOptions {
    DownloadOptions {
        timeout: PATIENCE.min(Duration::from_secs(config.download.timeout_secs)),
        retries: 0,
    }
}

/// What each address has, the newest first: one may be behind the other. None: no catalog is
/// published.
pub(crate) fn published(
    downloader: &Downloader,
    publisher: &Publisher,
    work: &Path,
) -> Result<Vec<Announced>, String> {
    let mut published = Vec::new();
    let mut problems = Vec::new();
    for source in &publisher.sources {
        match announced(downloader, source, &work.join("announced")) {
            Ok(Some(announced)) => published.push(announced),
            Ok(None) => {}
            Err(problem) => problems.push(problem),
        }
    }
    if published.is_empty() && !problems.is_empty() {
        return Err(problems.join("; "));
    }
    published.sort_by_key(|announced| std::cmp::Reverse(announced.version));
    Ok(published)
}

/// A catalog as it was published, and checked.
#[derive(Debug)]
pub(crate) struct Received {
    pub archive: Vec<u8>,
    /// Its attestation.
    pub bundle: Vec<u8>,
    pub catalog: Catalog,
}

/// Downloads a catalog, and checks it.
pub(crate) fn received(
    asker: &Asker,
    announced: &Announced,
    publisher: &Publisher,
    work: &Path,
) -> Result<Received, String> {
    let fetch = |name: &str, most: usize| {
        let url = format!("{}/{name}", announced.source);
        receive(&asker.downloader, &url, &work.join(name), most).map_err(|e| e.to_string())
    };
    let archive = fetch(ARCHIVE, MOST[1])?;
    if sha256(&archive)? != announced.sha256 {
        return Err("the archive does not have the SHA-256 published with it".to_owned());
    }
    let bundle = fetch(&format!("{ARCHIVE}.sigstore.json"), MOST[2])?;
    let text = std::str::from_utf8(&bundle).map_err(|e| format!("its signature: {e}"))?;
    let catalog = signed(&archive, text, publisher)?;
    let version = catalog.header.version;
    if version != announced.version {
        return Err(format!(
            "it is catalog {version}, not {} as published",
            announced.version
        ));
    }
    if catalog.header.expired(ferro_db::now()) {
        let on = &catalog.header.expires;
        return Err(match asker.mirrored {
            false => format!("it expired on {on}"),
            true => format!(
                "it expired on {on}. `ferro mirror update`, with a network, puts the one of today \
                 in the mirror"
            ),
        });
    }
    if catalog.contents().0.is_empty() {
        return Err("this ferro can read none of its formulas".to_owned());
    }
    Ok(Received {
        archive,
        bundle,
        catalog,
    })
}

/// The catalog of an archive that its attestation says FERRO's CI made.
pub(crate) fn signed(
    archive: &[u8],
    attestation: &str,
    publisher: &Publisher,
) -> Result<Catalog, String> {
    publisher
        .signer
        .attested(ARCHIVE, archive, attestation, &publisher.trust)
        .map_err(|why| format!("its signature is refused: {why}"))?;
    // From here on, it says what FERRO's CI wrote.
    open(archive)
}

/// What `url` answers, of at most `most` bytes, written to `to` on the way.
pub(crate) fn receive(
    downloader: &Downloader,
    url: &str,
    to: &Path,
    most: usize,
) -> Result<Vec<u8>, DownloadError> {
    let ask = Ask {
        limit: Some(most),
        ..Ask::default()
    };
    downloader.ask(url, &ask, to, &mut |_, _| {})?;
    std::fs::read(to).map_err(|source| DownloadError::Io {
        path: to.display().to_string(),
        source,
    })
}

/// The catalog an address has; `None`: it has none.
fn announced(
    downloader: &Downloader,
    source: &str,
    to: &Path,
) -> Result<Option<Announced>, String> {
    let url = format!("{source}/{ARCHIVE}.json");
    let text = match receive(downloader, &url, to, MOST[0]) {
        Ok(text) => text,
        Err(DownloadError::Status { status: 404, .. }) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut announced: Announced =
        serde_json::from_slice(&text).map_err(|e| format!("{url}: {e}"))?;
    announced.sha256.make_ascii_lowercase();
    announced.source = source.to_owned();
    Ok(Some(announced))
}

fn sha256(bytes: &[u8]) -> Result<String, String> {
    let digest = ferro_security::hash_reader(bytes).map_err(|e| e.to_string())?;
    Ok(digest.as_str().to_owned())
}

impl Ferro {
    /// Of `ferro doctor`: which official catalog is in use, and whether it is still
    /// refreshed.
    pub(crate) fn check_official(&self) -> Check {
        let name = "official catalog";
        let official = self.official();
        let (Some(version), Some(created), Some(expires)) =
            (official.version, &official.created, &official.expires)
        else {
            return Check::new(name, Status::Ok, "the one embedded in ferro is used");
        };
        let mut problems = Vec::new();
        if ferro_model::parse_date(expires).is_none_or(|expires| ferro_db::now() >= expires) {
            problems.push(format!(
                "it expired on {expires} and no newer one was found (`ferro update` looks for one, `ferro self update` brings another)"
            ));
        }
        if !official.unreadable.is_empty() {
            problems.push(needs_newer(&official.unreadable));
        }
        let described = format!("catalog {version} of {created}");
        if problems.is_empty() {
            Check::new(name, Status::Ok, described)
        } else {
            let message = format!("{described}: {}", problems.join("; "));
            Check::new(name, Status::Warning, message)
        }
    }
}

/// `2 package(s) need a newer ferro (`ferro self update`): a (1.0 is used), b`.
pub(crate) fn needs_newer(unreadable: &[Unreadable]) -> String {
    let packages: Vec<String> = unreadable
        .iter()
        .map(|formula| match &formula.used {
            Some(version) => format!("{} ({version} is used)", formula.package),
            None => formula.package.clone(),
        })
        .collect();
    format!(
        "{} formula(s) of the catalog need a newer ferro (`ferro self update`): {}",
        packages.len(),
        packages.join(", ")
    )
}

#[cfg(test)]
#[path = "catalogtests.rs"]
mod tests;
