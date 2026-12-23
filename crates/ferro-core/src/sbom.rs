//! `ferro sbom`: what is installed, as a bill of materials that others read (SPDX,
//! CycloneDX): customers, auditors, scanners.
//!
//! Only what FERRO knows for sure is in it: what it recorded when it installed a
//! package, and what Homebrew wrote in its own. The catalogs are not asked: they are
//! about the versions published now; but for what a package needs when its record does not
//! say, as `ferro graph` has it, and the document tells. What is not known, or not
//! complete, is said to be, as each format has it. Nothing is said of the machine but its system and processor, and nothing of
//! its user.

mod cyclonedx;
mod license;
mod purl;
mod spdx;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::PathBuf;

use ferro_brew::survey::Cask;
use ferro_brew::written::{self, Origin, Remote, Vcs};
use ferro_brew::{BrewError, CaskEntry, Installed, Prefix, Receipt};
use ferro_model::InstalledPackage;
use ferro_registry::OFFICIAL_REGISTRY;
use ferro_security::Hasher;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::graph::{self, Names, Told};
use crate::{Error, Ferro, Graph, Provenance, report};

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
    /// The packages with something that is not public or names the user, left out.
    pub withheld: Vec<String>,
    /// The Homebrews of this machine whose packages are not there, and why.
    pub passed_over: Vec<(PathBuf, String)>,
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
    /// Asked for by name, not only needed by another; `None`: its record does not say.
    asked: Option<bool>,
    /// It puts an application on the machine.
    application: bool,
    /// The registry or source of its formula, for people.
    origin: String,
    purl: Option<String>,
    /// What was downloaded: a file ready to use, or sources if it was built here.
    url: Option<String>,
    sha256: Option<String>,
    proof: Proof,
    /// Built on this machine; `None`: its record does not say.
    built: Option<bool>,
    /// What a package of Homebrew was compiled from, as it has it.
    made: Option<Made>,
    repository: Option<String>,
    /// The commit its verified build attestation names.
    commit: Option<String>,
    supplier: Option<&'static str>,
    /// The places of what it needs in the list, and how it is known.
    needs: Vec<usize>,
    told: Told,
    /// What it needs and is not installed.
    missing: Vec<String>,
    /// Something was left out.
    withheld: bool,
}

/// What a package was compiled from.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
struct Made {
    /// `None`: not recorded; or it is what was downloaded, for one built here.
    source: Option<Remote>,
    recorded: bool,
    patches: Vec<Patch>,
    /// The other sources its formula names.
    resources: Vec<String>,
    /// Its formula is there, to tell the patches Homebrew does not list.
    defined: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Patch {
    /// Its address, or what is known of it.
    name: String,
    url: Option<String>,
    sha256: Option<String>,
    kind: Option<&'static str>,
    resolves: Vec<String>,
    /// `false`: used in some cases only; whether it was is not known.
    always: bool,
}

/// `name (detail; detail)`.
fn detailed(name: &str, details: &[String]) -> String {
    match details {
        [] => name.to_owned(),
        details => format!("{name} ({})", details.join("; ")),
    }
}

impl Made {
    fn story(&self, text: &mut String) {
        if let Some(source) = &self.source {
            let mut details = Vec::new();
            if let Some(vcs) = &source.vcs {
                details.extend(vcs.tag.as_ref().map(|tag| format!("tag {tag}")));
                if vcs.revision.is_none() {
                    details.push("its commit is not recorded".to_owned());
                }
            }
            details.extend(source.sha256.as_ref().map(|sum| format!("SHA-256 {sum}")));
            let source = detailed(&source.address(), &details);
            let _ = write!(text, " Compiled from {source}.");
        } else if !self.recorded {
            text.push_str(" The sources it was compiled from are not recorded.");
        }
        let shown = |always: bool| {
            let patches = self.patches.iter().filter(|p| p.always == always);
            let patches = patches.map(|patch| {
                let mut details: Vec<String> = patch.kind.map(str::to_owned).into_iter().collect();
                if !patch.resolves.is_empty() {
                    details.push(format!("for {}", patch.resolves.join(", ")));
                }
                details.extend(patch.sha256.as_ref().map(|sum| format!("SHA-256 {sum}")));
                detailed(&patch.name, &details)
            });
            patches.collect::<Vec<_>>().join("; ")
        };
        let (applied, others) = (shown(true), shown(false));
        if !applied.is_empty() {
            let _ = write!(text, " These sources were changed by patches: {applied}.");
        }
        if !others.is_empty() {
            let _ = write!(
                text,
                " Its formula has patches for some cases only (a system, an option), and it is \
                 not known whether they were used: {others}."
            );
        }
        if !self.resources.is_empty() {
            let _ = write!(
                text,
                " Its formula also names other sources, whose addresses are not given here: {}.",
                self.resources.join(", ")
            );
        }
        if !self.defined {
            text.push_str(
                " Its formula is not there: patches and sources that are not listed here may \
                 have been used.",
            );
        }
    }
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
            asked: None,
            application: false,
            origin: String::new(),
            purl: None,
            url: None,
            sha256: None,
            proof: Proof::Unknown,
            built: None,
            made: None,
            repository: None,
            commit: None,
            supplier: None,
            needs: Vec::new(),
            told: Told::Unknown,
            missing: Vec::new(),
            withheld: false,
        }
    }

    /// How it came here, in sentences.
    fn story(&self) -> String {
        let by = match self.kind {
            Kind::Ferro | Kind::Cask => "File published ready to use",
            // Others publish packages too.
            Kind::Formula if self.supplier.is_some() => "Compiled by Homebrew",
            Kind::Formula => "Package published compiled",
        };
        let mut text = match (self.built, self.proof) {
            (Some(true), Proof::Verified) => {
                "Built from source on the machine by FERRO; the address and the SHA-256, \
                 checked before the build, are those of the sources."
                    .to_owned()
            }
            (Some(true), _) => {
                "Compiled from source on the machine by Homebrew; the address and the \
                          SHA-256, if any, are those of the sources, as Homebrew noted them."
                    .to_owned()
            }
            (None, proof) => {
                let noted = match proof {
                    Proof::Unknown => "",
                    _ => " Homebrew noted the address and the SHA-256 given.",
                };
                format!("How it was installed is not recorded.{noted}")
            }
            (Some(false), Proof::Verified) => format!(
                "{by}, downloaded by FERRO, which checked its SHA-256 before installing it."
            ),
            (Some(false), Proof::Noted) => format!(
                "{by}, installed by Homebrew, which noted the address and the SHA-256, if any."
            ),
            (Some(false), Proof::Received) => format!(
                "{by}, downloaded by FERRO; no SHA-256 is published for it: the one given, if \
                 any, is that of the file received."
            ),
            (Some(false), Proof::Unknown) => {
                format!("{by}; what was downloaded to install it is not recorded.")
            }
        };
        let _ = write!(text, " Formula: {}.", self.origin);
        if let Some(made) = &self.made {
            made.story(&mut text);
        }
        if self.url.as_deref().is_some_and(is_repository) {
            text.push_str(
                match self.url.as_deref().and_then(|url| url.split_once('@')) {
                    Some((_, at)) if !at.starts_with("refs/heads/") => {
                        " It was taken from a repository, at the point given."
                    }
                    _ => " It was taken from a repository, whose commit is not recorded.",
                },
            );
        }
        match self.told {
            Told::Direct => {}
            Told::All => text.push_str(
                " Its record, an old one, does not tell what it needs itself from what these \
                 packages need: only what no other explains is linked to it.",
            ),
            Told::Published => text.push_str(
                " Its record does not say what it needs: this is what the catalog of Homebrew \
                 says of the version published now.",
            ),
            Told::Unknown => text.push_str(" What it needs is not recorded."),
        }
        if let Some(commit) = &self.commit {
            let _ = write!(
                text,
                " Its build attestation, verified at installation, names the commit {commit}."
            );
        }
        if self.withheld {
            text.push_str(" What is not public, or names the user, was left out.");
        }
        text
    }
}

/// Whether an address, as SPDX writes it, is that of a repository (`git+https://…`).
fn is_repository(address: &str) -> bool {
    let scheme = address.split_once("://").map_or("", |(scheme, _)| scheme);
    scheme.contains('+')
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
    /// What the document does not have, when it is known not to be complete.
    lacks: Option<&'static str>,
}

/// There is another Homebrew, which is not in the document.
const ASIDE: &str = "This machine has a Homebrew whose packages are not in this list.";
const NOT_ASKED: &str = "FERRO is set not to look at the packages of Homebrew: whether this \
    machine has any is not said here.";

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
            login: report::login(),
        }
    }

    /// Whether `text` names the user, as `ferro doctor --report` looks for it.
    fn names(&self, text: &str) -> bool {
        // `@ada` is a name too, in an address.
        let text = text.replace('@', "/");
        let login = |login: &String| report::replace_word(&text, login, "") != text;
        self.home.as_ref().is_some_and(|home| text.contains(home))
            || self.login.as_ref().is_some_and(login)
    }

    /// Whether anyone may read `url`. `known`: it comes from FERRO's registry or from
    /// Homebrew's, which are public. Of another, only what looks like an address of
    /// everyone's is told: a server that belongs to someone can have any name.
    fn may_tell(&self, url: &str, known: bool) -> bool {
        let Some((scheme, rest)) = url.split_once("://") else {
            return false;
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let host = ferro_security::url_host(url).unwrap_or_default();
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let labels: Vec<&str> = host.split('.').collect();
        let last = labels.last().copied().unwrap_or_default();
        let inside = |label: &&str| INSIDE.contains(label);
        matches!(scheme, "https" | "http" | "ftp" | "git" | "svn")
            && !url.contains(|c: char| c.is_whitespace() || c.is_control())
            && !authority.contains('@')
            && labels.len() > 1
            // An address in numbers is a machine, not a publisher.
            && !last.bytes().all(|b| b.is_ascii_digit())
            && !host.starts_with('[')
            && !inside(&last)
            && (known
                || !(labels.iter().any(inside)
                    || host == "home.arpa"
                    || host.ends_with(".home.arpa")
                    || host.ends_with(".ts.net")
                    // `server:8443`
                    || authority.contains(':')
                    // `?token=…`
                    || url.contains('?')
                    || self.names(url)))
    }
}

/// Parts of the names of servers that only those inside a network can reach.
const INSIDE: [&str; 10] = [
    "local",
    "localhost",
    "localdomain",
    "internal",
    "intranet",
    "intra",
    "lan",
    "home",
    "corp",
    "private",
];

/// What a cask was installed from, as FERRO downloaded it: Homebrew's own record, which
/// FERRO writes too, does not say.
#[derive(Serialize, Deserialize)]
struct CaskRecord {
    version: String,
    /// When it was installed, as its receipt says.
    time: Option<i64>,
    url: Option<String>,
    /// What was taken, when it is a repository.
    #[serde(default)]
    vcs: Option<Vcs>,
    sha256: Option<String>,
    /// Homebrew published a SHA-256 to compare it with.
    verified: bool,
    homepage: String,
    description: String,
}

/// A package and what it needs, before the places are known.
struct Found {
    /// That of the graph (`homebrew/jq`), for the version the others use; those kept
    /// beside have their version after it.
    id: String,
    component: Component,
    /// By the same ids.
    needs: Vec<String>,
}

fn beside(id: &str, version: &str) -> String {
    format!("{id} {version}")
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
        let mut graph = graph::own(&self.db.all_installed()?);
        let mut passed_over = Vec::new();
        let mut lacks = None;
        // No package of Homebrew runs on some systems.
        let place = match self.brew_enabled().then(|| self.brew_place()) {
            Some(Err(Error::NoHomebrew)) => None,
            Some(place) => Some(place?),
            None => {
                lacks = Some(NOT_ASKED);
                None
            }
        };
        if let Some(place) = place {
            let prefix = &place.prefix;
            passed_over = self.brew_aside(&place);
            // Asked for by name, or taken care of by FERRO.
            if !names.is_empty() || self.brew_adopted()? {
                graph = graph.and(self.sbom_theirs(prefix, &private, &mut found)?);
            } else if !prefix.names().is_empty() || !self.cask_list()?.is_empty() {
                let root = prefix.root();
                let why = format!(
                    "FERRO does not take care of it (`ferro config set homebrew.prefix {}`)",
                    root.display()
                );
                passed_over.insert(0, (root.to_path_buf(), why));
            }
            if !passed_over.is_empty() {
                lacks = Some(ASIDE);
            }
        }
        // Those named are all there.
        if !names.is_empty() {
            passed_over.clear();
            lacks = None;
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
            .map(|name| self.sbom_named(name, &found, &graph))
            .collect::<Result<Vec<_>, _>>()?;
        let named = (!names.is_empty()).then(|| named.into_iter().flatten().collect());
        let (components, tops) = settle(found, named);
        let created = ferro_model::format_timestamp(at);
        let inventory = Inventory {
            platform: self.platform.to_string(),
            created: created.replacen(' ', "T", 1).replace(" UTC", "Z"),
            components,
            tops,
            lacks,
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

    /// The places of the package called `text`, by any of its names, in all its versions;
    /// or of one version, `node@22.11.0`.
    fn sbom_named(&self, text: &str, found: &[Found], graph: &Graph) -> Result<Vec<usize>, Error> {
        let places = |wanted: &dyn Fn(&Component) -> bool| -> Vec<usize> {
            let all = found.iter().enumerate();
            all.filter(|(_, f)| wanted(&f.component))
                .map(|(i, _)| i)
                .collect()
        };
        let all_of = |id: &str| {
            let known = found.iter().find(|f| f.id == id).map(|f| &f.component);
            known.map(|k| places(&|c| (c.kind, &c.name) == (k.kind, &k.name)))
        };
        // FERRO's own first, then the exact name of a version.
        if let Some(ours) = all_of(text) {
            return Ok(ours);
        }
        let (short, theirs) = match text.strip_prefix("homebrew/") {
            Some(short) => (short.strip_prefix("cask/").unwrap_or(short), true),
            None => (text, false),
        };
        let version = |ours: bool| {
            places(&|c| {
                let version = c.version.as_deref().unwrap_or_default();
                (c.kind == Kind::Ferro) == ours && format!("{}@{version}", c.name) == short
            })
        };
        let mut found = match theirs {
            true => Vec::new(),
            false => version(true),
        };
        if found.is_empty() {
            let id = self.graph_id(graph, text);
            found = id
                .as_ref()
                .ok()
                .and_then(|id| all_of(id))
                .unwrap_or_default();
            if found.is_empty() && self.brew_enabled() {
                found = version(false);
            }
            if found.is_empty() {
                // Refused; or one that others need, and that is not there.
                id?;
                return Err(BrewError::NotInstalled {
                    name: text.to_owned(),
                }
                .into());
            }
        }
        Ok(found)
    }

    // ----- What is installed -------------------------------------------------------------

    fn sbom_ours(&self, private: &Private) -> Result<Vec<Found>, Error> {
        let active = self.db.all_installed()?.into_iter().map(|p| (p, true));
        let kept = self.db.all_kept()?.into_iter().map(|p| (p, false));
        let found = active.chain(kept).map(|(package, active)| {
            let mut component = ours(&package, private);
            component.told = Told::Direct;
            let needs = graph::requirements(&package).into_iter();
            Found {
                component,
                needs: needs.map(|(_, wanted)| wanted.name.to_string()).collect(),
                id: match active {
                    true => package.name,
                    false => beside(&package.name, &package.version),
                },
            }
        });
        Ok(found.collect())
    }

    /// Adds the packages of Homebrew to `found`, with the links of `ferro graph`, which is
    /// returned.
    fn sbom_theirs(
        &self,
        prefix: &Prefix,
        private: &Private,
        found: &mut Vec<Found>,
    ) -> Result<Graph, Error> {
        let (installed, casks) = (prefix.all(), self.cask_list()?);
        let index = self.brew_known()?;
        let names = Names::new(prefix, index.as_ref(), &installed, &casks)?;
        let mut others = Vec::new();
        for package in &installed {
            for version in &package.others {
                let keg = prefix.keg(&package.keg.name, version);
                let receipt = keg.receipt().unwrap_or_default();
                others.push(Installed {
                    keg,
                    receipt,
                    linked: false,
                    pinned: None,
                    others: Vec::new(),
                });
            }
        }
        let id = |package: &Installed| format!("homebrew/{}", package.keg.name);
        let mut all: Vec<_> = installed.iter().map(|p| (id(p), p)).collect();
        all.extend(others.iter().map(|p| (beside(&id(p), &p.keg.version), p)));
        let (told, links) = graph::needs(&names, &all, &casks)?;
        let mut needs: HashMap<String, Vec<String>> = HashMap::new();
        for link in links {
            needs.entry(link.from).or_default().push(link.to);
        }
        let mut add = |id: String, mut component: Component| {
            component.told = told.get(&id).copied().unwrap_or(Told::Unknown);
            let needs = needs.remove(&id).unwrap_or_default();
            found.push(Found {
                id,
                component,
                needs,
            });
        };
        for (id, package) in &all {
            let recorded = self.brew_archive(&package.keg, &package.receipt);
            add(id.clone(), formula(package, recorded, private));
        }
        for installed in &casks {
            let record = std::fs::read(self.cask_record(&installed.token))
                .ok()
                .and_then(|text| serde_json::from_slice::<CaskRecord>(&text).ok())
                .filter(|record| {
                    record.time == installed.time
                        && installed.version.as_ref() == Some(&record.version)
                });
            let metadata = prefix.root().join("Caskroom").join(&installed.token);
            let receipt = Receipt::read(&metadata.join(".metadata")).unwrap_or_default();
            let written = written::of_cask(prefix, &installed.token);
            let mut component = cask(installed, record, written, private);
            component.asked = receipt.says("installed_on_request");
            add(format!("homebrew/cask/{}", installed.token), component);
        }
        graph::homebrew(&names, &installed, &casks)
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
        let specs = &cask.url_specs;
        let record = CaskRecord {
            version: cask.version.clone(),
            time: installed.and_then(|installed| installed.time),
            url: cask.urls.first().cloned(),
            vcs: specs.branch.is_some().then(|| Vcs {
                tool: "git".to_owned(),
                branch: specs.branch.clone(),
                path: specs.only_path.clone(),
                ..Vcs::default()
            }),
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

    /// The same, with what was taken of a repository.
    fn told_all(&mut self, private: &Private, remote: Remote, known: bool) -> Option<Remote> {
        let told =
            private.may_tell(&remote.url, known) && (known || !private.names(&remote.address()));
        self.withheld |= !told;
        told.then_some(remote)
    }

    /// The same for a text.
    fn said(&mut self, private: &Private, text: Option<String>, known: bool) -> Option<String> {
        let text = text.as_deref().and_then(some)?;
        if known || !private.names(&text) {
            return Some(text);
        }
        self.withheld = true;
        None
    }
}

fn ours(package: &InstalledPackage, private: &Private) -> Component {
    let provenance = Provenance::of(package);
    let known = package.registry == OFFICIAL_REGISTRY;
    let mut c = Component::new(Kind::Ferro, &package.name, Some(&package.version));
    c.description = c.said(private, Some(package.description.clone()), known);
    c.homepage = c.told(private, package.homepage.clone(), known);
    c.license = c.said(private, package.license.clone(), known);
    c.asked = Some(package.explicit);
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
    c.built = Some(package.built);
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
    let written = written::of_keg(&keg.path, receipt);
    let mut c = Component::new(Kind::Formula, &keg.name, Some(&keg.version));
    let from = receipt.tap();
    let known = from.as_deref() == Some(OWN);
    tap(&mut c, from.as_deref(), OWN, private);
    c.description = c.said(private, written.description, known);
    c.homepage = c.told(private, written.homepage, known);
    c.license = c.said(private, written.license, known);
    c.asked = receipt.says("installed_on_request");
    c.built = receipt.says("poured_from_bottle").map(|poured| !poured);
    let mut made = Made {
        recorded: written.source.is_some(),
        defined: written.defined,
        ..Made::default()
    };
    let source = written.source;
    made.source = source.and_then(|source| c.told_all(private, source, known));
    for patch in written.patches {
        // What is left out is still counted.
        let hidden = || "one that is not given here".to_owned();
        let mut address = None;
        let mut kind = patch.kind;
        let name = match patch.origin {
            // Written once in a loop: how many it stands for is not known.
            Origin::Address(Remote { url: text, .. }) | Origin::File(text)
                if text.contains("#{") =>
            {
                let text = match text.contains("://") {
                    true => c.told(private, Some(text), known),
                    false => c.said(private, Some(text), known),
                };
                let of = kind.take().map(|kind| format!(" ({kind})"));
                let of = of.unwrap_or_default();
                text.map_or_else(
                    || format!("one or more{of} that are not given here"),
                    |text| format!("one or more{of} whose names its formula computes, {text}"),
                )
            }
            Origin::Address(remote) => {
                address = c.told_all(private, remote, known);
                address.as_ref().map_or_else(hidden, |r| r.url.clone())
            }
            Origin::File(file) => {
                let file = c.said(private, Some(file), known);
                let name = |file| format!("the file {file} of the source of its formula");
                file.map_or_else(hidden, name)
            }
            Origin::Inside => "one written in its formula".to_owned(),
            Origin::Unnamed => "one that Homebrew does not describe".to_owned(),
        };
        let mut resolves = Vec::new();
        for id in patch.resolves {
            resolves.extend(match id.contains("://") {
                true => c.told(private, Some(id), known),
                false => c.said(private, Some(id), known),
            });
        }
        made.patches.push(Patch {
            name,
            url: address.as_ref().map(|remote| remote.url.clone()),
            sha256: address.and_then(|remote| remote.sha256),
            kind,
            resolves,
            always: patch.always,
        });
    }
    for name in written.resources {
        made.resources.extend(c.said(private, Some(name), known));
    }
    let built = c.built == Some(true);
    let download = if built {
        c.proof = Proof::Noted;
        made.source.take()
    } else if let Some(recorded) = recorded {
        c.proof = Proof::Verified;
        Some(recorded)
    } else {
        written.download.inspect(|_| c.proof = Proof::Noted)
    };
    if c.built == Some(false) && known {
        c.supplier = Some("Homebrew");
    }
    if let Some(download) = download {
        let mirror = known && !built && !download.url.starts_with(BOTTLES);
        c.sha256.clone_from(&download.sha256);
        c.url = match mirror {
            true => {
                c.withheld = true;
                None
            }
            false => { c.told_all(private, download, known) }.map(|remote| remote.address()),
        };
    }
    c.made = Some(made);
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
    c.built = Some(false);
    c.application = (installed.artifacts.iter()).any(|a| a.get("app").is_some());
    let (description, homepage, download) = match record {
        Some(record) => {
            c.proof = match record.verified {
                true => Proof::Verified,
                false => Proof::Received,
            };
            let download = record.url.map(|url| Remote {
                url,
                sha256: record.sha256,
                vcs: record.vcs,
            });
            (Some(record.description), Some(record.homepage), download)
        }
        None => {
            if written.download.is_some() {
                c.proof = Proof::Noted;
            }
            (written.description, written.homepage, written.download)
        }
    };
    c.description = c.said(private, description, known);
    c.homepage = c.told(private, homepage.as_deref().and_then(some), known);
    if let Some(download) = download {
        c.sha256.clone_from(&download.sha256);
        let download = c.told_all(private, download, known);
        c.url = download.map(|remote| remote.address());
    }
    c
}

/// Gives each package its place and its identifier, once only those `named` and what
/// they need are left. Also returns the places of the first ones: those named; else
/// those asked for, and those nothing needs.
fn settle(found: Vec<Found>, named: Option<Vec<usize>>) -> (Vec<Component>, Vec<usize>) {
    let ids = found.iter().enumerate();
    let ids: HashMap<&str, usize> = ids.map(|(i, f)| (f.id.as_str(), i)).collect();
    // What each needs: the places, and the names of what is not there.
    let needs: Vec<(BTreeSet<usize>, Vec<String>)> = (found.iter().enumerate())
        .map(|(i, f)| {
            let mut there = BTreeSet::new();
            let mut missing = BTreeSet::new();
            for id in &f.needs {
                match ids.get(id.as_str()) {
                    Some(place) if *place == i => {}
                    Some(place) => drop(there.insert(*place)),
                    None => {
                        let name = id.strip_prefix("homebrew/").unwrap_or(id);
                        missing.insert(name.strip_prefix("cask/").unwrap_or(name).to_owned());
                    }
                }
            }
            (there, missing.into_iter().collect())
        })
        .collect();
    let mut kept: BTreeSet<usize> = BTreeSet::new();
    let mut queue: Vec<usize> = named.clone().unwrap_or_else(|| (0..found.len()).collect());
    while let Some(i) = queue.pop() {
        if kept.insert(i) {
            queue.extend(&needs[i].0);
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
        let (there, missing) = needs;
        let there = there.iter().filter_map(|i| places.get(i).copied());
        c.needs = there.collect();
        c.missing = missing;
        components.push(c);
    }
    let needed: BTreeSet<usize> = (components.iter())
        .flat_map(|c| c.needs.iter().copied())
        .collect();
    let tops = match named {
        Some(named) => {
            let named: BTreeSet<usize> = named.iter().map(|i| places[i]).collect();
            named.into_iter().collect()
        }
        None => (0..components.len())
            .filter(|i| components[*i].asked == Some(true) || !needed.contains(i))
            .collect(),
    };
    (components, tops)
}

#[cfg(test)]
mod tests;
