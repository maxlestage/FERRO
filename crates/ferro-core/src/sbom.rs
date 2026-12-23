//! `ferro sbom`: what is installed, as a bill of materials that others read (SPDX,
//! CycloneDX): customers, auditors, scanners.
//!
//! Only what FERRO knows for sure is in it: what it recorded when it installed a
//! package, and what Homebrew wrote in its own. The catalogs are not asked: they are
//! about the versions published now. What is not known is said to be, as each format
//! has it. Nothing is said of the machine but its system and processor, and nothing of
//! its user.

mod cyclonedx;
mod license;
mod purl;
mod spdx;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::PathBuf;

use ferro_brew::survey::Cask;
use ferro_brew::written::{self, Remote};
use ferro_brew::{BrewError, CaskEntry, Installed, Keg, Prefix, Receipt};
use ferro_model::InstalledPackage;
use ferro_registry::OFFICIAL_REGISTRY;
use ferro_security::Hasher;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Error, Ferro, Provenance};

/// Where the compiled packages of Homebrew are; elsewhere, it is a mirror of someone.
const BOTTLES: &str = "https://ghcr.io/v2/homebrew/core/";
/// The last second of the year 9999: a date has four digits for the year.
const LAST_DATE: i64 = 253_402_300_799;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SbomFormat {
    /// SPDX 2.3: the version every tool reads (ISO/IEC 5962 is 2.2.1); 3.0 is another
    /// format, which some refuse.
    Spdx,
    /// CycloneDX 1.6 (ECMA-424): nothing of 1.7 would be of use here.
    CycloneDx,
}

/// A bill of materials.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Sbom {
    /// JSON.
    pub text: String,
    pub packages: usize,
    /// The packages with an address that is not public, which was left out.
    pub withheld: Vec<String>,
    /// A Homebrew that FERRO does not take care of: its packages are not there.
    pub passed_over: Option<PathBuf>,
}

/// Where a package comes from.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum Kind {
    /// FERRO's registries.
    Ferro,
    Formula,
    Cask,
}

impl Kind {
    fn id(self) -> &'static str {
        match self {
            Kind::Ferro => "ferro",
            Kind::Formula => "brew",
            Kind::Cask => "cask",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Kind::Ferro => "package of FERRO",
            Kind::Formula => "package of Homebrew",
            Kind::Cask => "application of Homebrew (cask)",
        }
    }
}

/// What the SHA-256 of a package is worth.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Proof {
    /// FERRO compared it with the one published before installing.
    Verified,
    /// Homebrew installed it, and noted it.
    Noted,
    /// Of the file received: none is published to compare it with.
    Received,
    #[default]
    Unknown,
}

/// A package, as both formats have it.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Component {
    kind: Kind,
    name: String,
    version: Option<String>,
    /// Unique in the document.
    id: String,
    description: Option<String>,
    homepage: Option<String>,
    /// As declared, which may be no expression of SPDX.
    license: Option<String>,
    /// Asked for by name, not only needed by another.
    asked: bool,
    /// It puts an application on the machine.
    application: bool,
    /// The registry or source of its formula, for people.
    origin: String,
    purl: Option<String>,
    /// What was downloaded: a precompiled archive, or sources if it was built here.
    url: Option<String>,
    sha256: Option<String>,
    proof: Proof,
    built: bool,
    /// What Homebrew compiled it from.
    source: Option<Remote>,
    patches: Vec<Remote>,
    repository: Option<String>,
    /// The commit its verified build attestation names.
    commit: Option<String>,
    supplier: Option<&'static str>,
    /// The places of what it needs in the list; `None`: not known.
    needs: Option<Vec<usize>>,
    /// What it needs and is not installed.
    missing: Vec<String>,
    /// An address was left out.
    withheld: bool,
}

impl Component {
    fn new(kind: Kind, name: &str, version: Option<&str>) -> Component {
        Component {
            kind,
            name: name.to_owned(),
            version: version.map(str::to_owned),
            id: String::new(),
            description: None,
            homepage: None,
            license: None,
            asked: false,
            application: false,
            origin: String::new(),
            purl: None,
            url: None,
            sha256: None,
            proof: Proof::Unknown,
            built: false,
            source: None,
            patches: Vec::new(),
            repository: None,
            commit: None,
            supplier: None,
            needs: None,
            missing: Vec::new(),
            withheld: false,
        }
    }

    /// How it came here, in sentences.
    fn story(&self) -> String {
        let by = match self.kind {
            Kind::Ferro => "Precompiled file",
            Kind::Formula => "Compiled by Homebrew",
            Kind::Cask => "Published by its vendor",
        };
        let mut text = match (self.built, self.proof) {
            (true, Proof::Verified) => {
                "Built from source on the machine by FERRO; the address and the SHA-256, \
                 checked before the build, are those of the sources."
                    .to_owned()
            }
            (true, _) => "Compiled from source on the machine by Homebrew; the address and the \
                          SHA-256, if any, are those of the sources, as Homebrew noted them."
                .to_owned(),
            (false, Proof::Verified) => format!(
                "{by}, downloaded by FERRO, which checked its SHA-256 before installing it."
            ),
            (false, Proof::Noted) => format!(
                "{by}, installed by Homebrew, which noted the address and the SHA-256 given."
            ),
            (false, Proof::Received) => format!(
                "{by}, downloaded by FERRO; no SHA-256 is published for it: the one given, if \
                 any, is that of the file received."
            ),
            (false, Proof::Unknown) => {
                format!("{by}; what was downloaded to install it is not recorded.")
            }
        };
        let _ = write!(text, " Formula: {}.", self.origin);
        let shown = |remote: &Remote| match &remote.sha256 {
            Some(sha256) => format!("{} (SHA-256 {sha256})", remote.url),
            None => remote.url.clone(),
        };
        if let Some(source) = &self.source {
            let _ = write!(text, " Compiled from {}", shown(source));
            if !self.patches.is_empty() {
                let patches: Vec<String> = self.patches.iter().map(shown).collect();
                let _ = write!(text, ", changed by {}", patches.join(", "));
            }
            text.push('.');
        }
        if let Some(commit) = &self.commit {
            let _ = write!(
                text,
                " Its build attestation, verified at installation, names the commit {commit}."
            );
        }
        if self.withheld {
            text.push_str(" An address that is not public was left out.");
        }
        text
    }
}

/// All that is in a document.
struct Inventory {
    components: Vec<Component>,
    /// The places of those that nothing in the document needs, or that were asked for.
    tops: Vec<usize>,
    /// `linux x86_64`.
    platform: String,
    /// `2026-12-23T12:00:00Z`.
    created: String,
}

/// What names the user, and must not be told.
#[derive(Default)]
struct Private {
    home: Option<String>,
    login: Option<String>,
}

impl Private {
    fn current() -> Private {
        let home = ferro_platform::home_dir().ok();
        Private {
            home: home
                .map(|h| h.display().to_string())
                .filter(|h| h.len() > 1),
            login: std::env::var("USER")
                .ok()
                .filter(|u| u.len() > 2 && u != "root"),
        }
    }

    fn names(&self, text: &str) -> bool {
        let mut words = text.split(|c| !crate::report::in_name(c));
        self.home.as_ref().is_some_and(|home| text.contains(home))
            || (self.login.as_deref()).is_some_and(|login| words.any(|word| word == login))
    }

    /// Whether anyone may read `url`. `known`: it comes from FERRO's registry or from
    /// Homebrew's, which are public.
    fn may_tell(&self, url: &str, known: bool) -> bool {
        let Some((scheme, rest)) = url.split_once("://") else {
            return false;
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let host = ferro_security::url_host(url).unwrap_or_default();
        let last = host.rsplit('.').next().unwrap_or_default();
        let inside = [
            "local",
            "localhost",
            "localdomain",
            "internal",
            "intranet",
            "lan",
            "home",
            "corp",
            "private",
        ];
        matches!(scheme, "https" | "http" | "ftp" | "git")
            && !url.contains(|c: char| c.is_whitespace() || c.is_control())
            && !authority.contains('@')
            && host.contains('.')
            // An address in numbers is a machine, not a publisher.
            && !last.bytes().all(|b| b.is_ascii_digit())
            && !host.starts_with('[')
            && !inside.contains(&last)
            // `?token=…`
            && (known || !(url.contains('?') || self.names(url)))
    }
}

/// What a cask was installed from, as FERRO downloaded it: Homebrew's own record, which
/// FERRO writes too, does not say.
#[derive(Serialize, Deserialize)]
struct CaskRecord {
    version: String,
    /// When it was installed, as its receipt says.
    time: Option<i64>,
    url: Option<String>,
    sha256: Option<String>,
    /// Homebrew published a SHA-256 to compare it with.
    verified: bool,
    homepage: String,
    description: String,
}

/// A package and what it needs, by name, before the places are known.
struct Found {
    component: Component,
    needs: Option<Vec<(Kind, String)>>,
    /// The version the others use.
    active: bool,
}

/// Whether `document` is a bill of materials `ferro sbom` wrote: only such a file is
/// replaced by another.
pub fn is_sbom(document: &[u8]) -> bool {
    let Ok(document) = serde_json::from_slice::<Value>(document) else {
        return false;
    };
    spdx::is_ours(&document) || cyclonedx::is_ours(&document)
}

/// A UUID made from the document itself, its date included: the same state at the same
/// date has the same one. Of version 8, the one for UUIDs made in a way of one's own.
fn identifier(document: &Value) -> String {
    let mut hasher = Hasher::new();
    hasher.update(document.to_string().as_bytes());
    let digest = hasher.finish();
    let hex = digest.as_str();
    let variant = match hex.as_bytes()[16] {
        b'0'..=b'3' => '8',
        b'4'..=b'7' => '9',
        b'8' | b'9' | b'a' | b'b' => 'a',
        _ => 'b',
    };
    format!(
        "{}-{}-8{}-{variant}{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[13..16],
        &hex[17..20],
        &hex[20..32]
    )
}

impl Ferro {
    /// What is installed, or the packages named with all they need, as a bill of
    /// materials. `at`: its date (seconds since 1970) instead of now. Nothing is
    /// changed, and nothing asked of the network.
    pub fn sbom(
        &self,
        names: &[String],
        format: SbomFormat,
        at: Option<i64>,
    ) -> Result<Sbom, Error> {
        let at = at.unwrap_or_else(ferro_db::now);
        if !(0..=LAST_DATE).contains(&at) {
            return Err(Error::SourceDate(at.to_string()));
        }
        let private = Private::current();
        let mut found = self.sbom_ours(&private)?;
        let mut passed_over = None;
        if self.brew_enabled() {
            // Asked for by name, or taken care of by FERRO.
            if !names.is_empty() || self.brew_adopted()? {
                let prefix = self.brew_place()?.prefix;
                self.sbom_formulas(&prefix, &private, &mut found);
                self.sbom_casks(&prefix, &private, &mut found)?;
            } else {
                let place = self.brew_place()?;
                let theirs = !place.prefix.names().is_empty() || !self.cask_list()?.is_empty();
                passed_over = theirs.then(|| place.prefix.root().to_path_buf());
            }
        }
        found.sort_by(|a, b| {
            let key = |f: &Found| (f.component.kind, f.component.name.clone());
            key(a).cmp(&key(b)).then_with(|| {
                let versions = (&a.component.version, &b.component.version);
                versions.0.cmp(versions.1)
            })
        });
        let named = names
            .iter()
            .map(|name| self.sbom_named(name, &found))
            .collect::<Result<Vec<_>, _>>()?;
        let named = (!names.is_empty()).then(|| named.into_iter().flatten().collect());
        let (components, tops) = settle(found, named);
        let created = ferro_model::format_timestamp(at);
        let inventory = Inventory {
            platform: self.platform.to_string(),
            created: created.replacen(' ', "T", 1).replace(" UTC", "Z"),
            components,
            tops,
        };
        let document = match format {
            SbomFormat::Spdx => spdx::document(&inventory),
            SbomFormat::CycloneDx => cyclonedx::document(&inventory),
        };
        let withheld: BTreeSet<String> = (inventory.components.iter())
            .filter(|c| c.withheld)
            .map(|c| c.name.clone())
            .collect();
        Ok(Sbom {
            text: format!("{document:#}\n"),
            packages: inventory.components.len(),
            withheld: withheld.into_iter().collect(),
            passed_over,
        })
    }

    /// The places of the package called `text`, in all its versions; or of one version,
    /// `node@22.11.0`.
    fn sbom_named(&self, text: &str, found: &[Found]) -> Result<Vec<usize>, Error> {
        let places = |kind: Kind, name: &str| -> Vec<usize> {
            let is = |c: &Component| {
                let version = c.version.as_deref().unwrap_or_default();
                c.kind == kind && (c.name == name || format!("{}@{version}", c.name) == name)
            };
            let all = found.iter().enumerate();
            all.filter(|(_, f)| is(&f.component))
                .map(|(i, _)| i)
                .collect()
        };
        let name = text.strip_prefix("homebrew/");
        if name.is_none() {
            let ours = places(Kind::Ferro, text);
            if !ours.is_empty() {
                return Ok(ours);
            }
        }
        if self.brew_enabled() {
            let name = name.unwrap_or(text);
            let cask = name.strip_prefix("cask/");
            if cask.is_none() {
                let name = name.strip_prefix("core/").unwrap_or(name);
                // Under another name, maybe.
                let there = self.brew_installed(name)?.map(|p| p.keg.name);
                let theirs = places(Kind::Formula, there.as_deref().unwrap_or(name));
                if !theirs.is_empty() {
                    return Ok(theirs);
                }
            }
            if let Some(cask) = self.cask_installed(cask.unwrap_or(name))? {
                return Ok(places(Kind::Cask, &cask.token));
            }
        }
        Err(BrewError::NotInstalled {
            name: text.to_owned(),
        }
        .into())
    }

    // ----- What is installed -------------------------------------------------------------

    fn sbom_ours(&self, private: &Private) -> Result<Vec<Found>, Error> {
        let active = self.db.all_installed()?.into_iter().map(|p| (p, true));
        let kept = self.db.all_kept()?.into_iter().map(|p| (p, false));
        let found = active.chain(kept).map(|(package, active)| Found {
            component: ours(&package, private),
            needs: Some(
                (package.dependencies.into_iter())
                    .map(|name| (Kind::Ferro, name))
                    .collect(),
            ),
            active,
        });
        Ok(found.collect())
    }

    fn sbom_formulas(&self, prefix: &Prefix, private: &Private, found: &mut Vec<Found>) {
        for package in prefix.all() {
            let others: Vec<Keg> = (package.others.iter())
                .map(|version| prefix.keg(&package.keg.name, version))
                .collect();
            let mut versions = vec![(package, true)];
            for keg in others {
                let receipt = keg.receipt().unwrap_or_default();
                let other = Installed {
                    keg,
                    receipt,
                    linked: false,
                    pinned: None,
                    others: Vec::new(),
                };
                versions.push((other, false));
            }
            for (package, active) in versions {
                let recorded = self.brew_archive(&package.keg, &package.receipt);
                let known = package.receipt.as_value();
                let known = known
                    .get("runtime_dependencies")
                    .is_some_and(Value::is_array);
                let needs = || {
                    let names = prefix.direct_dependencies(&package).into_iter();
                    names.map(|name| (Kind::Formula, name)).collect()
                };
                found.push(Found {
                    component: formula(&package, recorded, private),
                    needs: known.then(needs),
                    active,
                });
            }
        }
    }

    fn sbom_casks(
        &self,
        prefix: &Prefix,
        private: &Private,
        found: &mut Vec<Found>,
    ) -> Result<(), Error> {
        for installed in self.cask_list()? {
            let record = std::fs::read(self.cask_record(&installed.token))
                .ok()
                .and_then(|text| serde_json::from_slice::<CaskRecord>(&text).ok())
                .filter(|record| {
                    record.time == installed.time
                        && installed.version.as_ref() == Some(&record.version)
                });
            let metadata = prefix.root().join("Caskroom").join(&installed.token);
            let receipt = Receipt::read(&metadata.join(".metadata"));
            let receipt = receipt.map(|receipt| receipt.as_value());
            let needs = (receipt.as_ref())
                .and_then(|receipt| receipt.get("runtime_dependencies")?.as_object())
                .map(|needs| {
                    let mut names = Vec::new();
                    for (kind, key) in [(Kind::Cask, "cask"), (Kind::Formula, "formula")] {
                        let items = needs.get(key).and_then(Value::as_array);
                        for item in items.into_iter().flatten() {
                            if item.get("declared_directly") == Some(&Value::Bool(false)) {
                                continue;
                            }
                            let full = item.get("full_name").unwrap_or(item).as_str();
                            let name = full.and_then(|full| full.rsplit('/').next());
                            names.extend(name.map(|name| match kind {
                                Kind::Formula => (kind, prefix.current_name(name.to_owned())),
                                _ => (kind, name.to_owned()),
                            }));
                        }
                    }
                    names
                });
            let written = written::of_cask(prefix, &installed.token);
            found.push(Found {
                component: cask(&installed, record, written, private),
                needs,
                active: true,
            });
        }
        Ok(())
    }

    // ----- What a cask was installed from ------------------------------------------------

    fn cask_record(&self, token: &str) -> PathBuf {
        let directory = self.paths.root.join("homebrew/casks");
        directory.join(format!("{token}.json"))
    }

    /// Remembers what a cask just installed was downloaded from. Without it, the bill of
    /// materials says it does not know.
    pub(crate) fn cask_remember(&self, cask: &CaskEntry, digest: Option<&str>) {
        let installed = self.cask_installed(&cask.token).ok().flatten();
        let record = CaskRecord {
            version: cask.version.clone(),
            time: installed.and_then(|installed| installed.time),
            url: cask.urls.first().cloned(),
            sha256: digest.map(str::to_owned),
            verified: cask.sha256.is_some(),
            homepage: cask.homepage.clone(),
            description: cask.description.clone(),
        };
        let path = self.cask_record(&cask.token);
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(self.paths.root.join("homebrew/casks"))?;
            std::fs::write(&path, serde_json::to_vec(&record)?)
        };
        if let Err(error) = write() {
            tracing::warn!("{} cannot be written: {error}", path.display());
        }
    }

    pub(crate) fn cask_forget(&self, token: &str) {
        let _ = std::fs::remove_file(self.cask_record(token));
    }
}

/// Keeps what is not empty.
fn some(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

impl Component {
    /// `url` if it may be told; what is not is noted.
    fn told(&mut self, private: &Private, url: Option<String>, known: bool) -> Option<String> {
        let url = url?;
        if private.may_tell(&url, known) {
            return Some(url);
        }
        self.withheld = true;
        None
    }
}

fn ours(package: &InstalledPackage, private: &Private) -> Component {
    let provenance = Provenance::of(package);
    let known = package.registry == OFFICIAL_REGISTRY;
    let mut c = Component::new(Kind::Ferro, &package.name, Some(&package.version));
    c.description = some(&package.description);
    c.homepage = c.told(private, package.homepage.clone(), known);
    c.license = package.license.as_deref().and_then(some);
    c.asked = package.explicit;
    // The name of another registry is the user's own.
    c.origin = match package.registry.as_str() {
        OFFICIAL_REGISTRY => "the registry of FERRO",
        "file" => "a file",
        _ => "another registry than FERRO's own",
    }
    .to_owned();
    c.url = c.told(private, Some(package.source_url.clone()), known);
    c.purl = Some(purl::ferro(
        &package.name,
        &package.version,
        c.url.as_deref(),
        &package.sha256,
    ));
    c.sha256 = Some(package.sha256.clone());
    c.proof = Proof::Verified;
    c.built = package.built;
    c.repository = c.told(private, provenance.repository, known);
    c.commit = provenance.attestation.and_then(|a| a.commit);
    c
}

/// The source a formula or a cask of Homebrew comes from, for people and for its purl.
fn tap(c: &mut Component, tap: Option<&str>, own: &str, private: &Private) {
    let version = c.version.as_deref();
    (c.origin, c.purl) = match tap {
        Some(tap) if tap == own => (
            format!("Homebrew's own source ({own})"),
            Some(purl::brew(tap, &c.name, version)),
        ),
        Some(tap) if !private.names(tap) => (
            format!("another source of Homebrew ({tap})"),
            Some(purl::brew(tap, &c.name, version)),
        ),
        Some(_) => ("another source of Homebrew".to_owned(), None),
        // Not said to be Homebrew's: a package without a source would be.
        None => ("not known".to_owned(), None),
    };
}

fn formula(package: &Installed, recorded: Option<Remote>, private: &Private) -> Component {
    const OWN: &str = "homebrew/core";
    let Installed { keg, receipt, .. } = package;
    let written = written::of_keg(&keg.path);
    let mut c = Component::new(Kind::Formula, &keg.name, Some(&keg.version));
    let source = receipt.tap();
    let known = source.as_deref() == Some(OWN);
    tap(&mut c, source.as_deref(), OWN, private);
    c.description = written.description;
    c.homepage = c.told(private, written.homepage, known);
    c.license = written.license;
    c.asked = receipt.on_request();
    c.built = !receipt.poured_from_bottle();
    c.source = written.source.and_then(|source| {
        let url = c.told(private, Some(source.url), known)?;
        Some(Remote { url, ..source })
    });
    for patch in written.patches {
        if let Some(url) = c.told(private, Some(patch.url), known) {
            c.patches.push(Remote { url, ..patch });
        }
    }
    let download = if c.built {
        c.proof = Proof::Noted;
        c.source.take()
    } else if let Some(recorded) = recorded {
        c.proof = Proof::Verified;
        Some(recorded)
    } else {
        written.download.inspect(|_| c.proof = Proof::Noted)
    };
    if !c.built && known {
        c.supplier = Some("Homebrew");
    }
    if let Some(download) = download {
        let mirror = known && !c.built && !download.url.starts_with(BOTTLES);
        c.url = match mirror {
            true => {
                c.withheld = true;
                None
            }
            false => c.told(private, Some(download.url), known),
        };
        c.sha256 = download.sha256;
    }
    c
}

fn cask(
    installed: &Cask,
    record: Option<CaskRecord>,
    written: written::Written,
    private: &Private,
) -> Component {
    const OWN: &str = "homebrew/cask";
    let mut c = Component::new(Kind::Cask, &installed.token, installed.version.as_deref());
    let known = installed.tap.as_deref() == Some(OWN);
    tap(&mut c, installed.tap.as_deref(), OWN, private);
    c.asked = installed.on_request;
    c.application = (installed.artifacts.iter()).any(|a| a.get("app").is_some());
    let (homepage, url) = match record {
        Some(record) => {
            c.description = some(&record.description);
            c.sha256 = record.sha256;
            c.proof = match record.verified {
                true => Proof::Verified,
                false => Proof::Received,
            };
            (some(&record.homepage), record.url)
        }
        None => {
            c.description = written.description;
            let download = written.download;
            if download.is_some() {
                c.proof = Proof::Noted;
            }
            let (url, sha256) = download.map_or((None, None), |d| (Some(d.url), d.sha256));
            c.sha256 = sha256;
            (written.homepage, url)
        }
    };
    c.homepage = c.told(private, homepage, known);
    c.url = c.told(private, url, known);
    c
}

/// Gives each package its place and its identifier, once only those `named` and what
/// they need are left. Also returns the places of the first ones: those named; else
/// those asked for, and those nothing needs.
fn settle(found: Vec<Found>, named: Option<Vec<usize>>) -> (Vec<Component>, Vec<usize>) {
    let active: HashMap<(Kind, &str), usize> = (found.iter().enumerate())
        .filter(|(_, f)| f.active)
        .map(|(i, f)| ((f.component.kind, f.component.name.as_str()), i))
        .collect();
    // What each needs: the places, and the names of what is not there.
    let needs: Vec<Option<(BTreeSet<usize>, Vec<String>)>> = (found.iter().enumerate())
        .map(|(i, f)| {
            let mut there = BTreeSet::new();
            let mut missing = Vec::new();
            for (kind, name) in f.needs.as_ref()? {
                match active.get(&(*kind, name.as_str())) {
                    Some(place) if *place == i => {}
                    Some(place) => drop(there.insert(*place)),
                    None => missing.push(name.clone()),
                }
            }
            missing.sort();
            missing.dedup();
            Some((there, missing))
        })
        .collect();
    let mut kept: BTreeSet<usize> = BTreeSet::new();
    let mut queue: Vec<usize> = named.clone().unwrap_or_else(|| (0..found.len()).collect());
    while let Some(i) = queue.pop() {
        if kept.insert(i) {
            queue.extend(needs[i].iter().flat_map(|(there, _)| there));
        }
    }
    let places: BTreeMap<usize, usize> = kept.iter().enumerate().map(|(n, i)| (*i, n)).collect();
    let mut ids = BTreeSet::new();
    let mut components = Vec::new();
    for ((i, f), needs) in found.into_iter().enumerate().zip(needs) {
        if !kept.contains(&i) {
            continue;
        }
        let mut c = f.component;
        let version = c.version.as_deref().unwrap_or("unknown");
        let id = format!("{}-{}-{version}", c.kind.id(), c.name);
        // The characters of an identifier of SPDX.
        let id = id.replace(
            |c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '.')),
            "-",
        );
        c.id = (1..)
            .map(|n| match n {
                1 => id.clone(),
                n => format!("{id}-{n}"),
            })
            .find(|id| !ids.contains(id))
            .unwrap_or_default();
        ids.insert(c.id.clone());
        if let Some((there, missing)) = needs {
            c.needs = Some(
                there
                    .iter()
                    .filter_map(|i| places.get(i).copied())
                    .collect(),
            );
            c.missing = missing;
        }
        components.push(c);
    }
    let needed: BTreeSet<usize> = (components.iter())
        .flat_map(|c| c.needs.iter().flatten().copied())
        .collect();
    let tops = match named {
        Some(named) => {
            let named: BTreeSet<usize> = named.iter().map(|i| places[i]).collect();
            named.into_iter().collect()
        }
        None => (0..components.len())
            .filter(|i| components[*i].asked || !needed.contains(i))
            .collect(),
    };
    (components, tops)
}

#[cfg(test)]
mod tests;
