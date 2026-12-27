//! `ferro formula bump --health`: what the projects of the packages of a registry say of
//! themselves, written in its [`PROJECTS.health`](ferro_registry::projects). The day of the
//! latest release comes from GitHub, GitLab or the [vendor](crate::bump) of the package;
//! whether the repository is archived, moved or not found, from GitHub and GitLab.
//!
//! No formula changes. What did not answer is not known: it adds nothing to what was known,
//! and takes nothing from it. The file is written only when something changed in it, or when
//! it is three weeks old, so that a quiet week changes nothing.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use ferro_config::Config;
use ferro_downloader::{Ask, DownloadError, Downloader, Options as DownloadOptions};
use ferro_model::{Formula, format_date, parse_date, parse_version};
use ferro_registry::projects::{self, Project, Projects, Release};
use ferro_registry::{is_registry, manifest, read_registry};
use ferro_security::printable;
use serde::Serialize;
use serde_json::Value;

use crate::bump::{
    Day, Vendor, at, github_repository, gitlab_repository, put, released_version, vendor_of,
};
use crate::tested::Work;
use crate::{Error, Ferro};

/// The only addresses the token of GitHub is for.
const TOKEN_FOR: &str = "https://api.github.com/";
/// The most an answer has: a release with hundreds of files says a lot of each.
const LARGEST: usize = 16 * 1024 * 1024;
/// Nobody waits longer for an answer that can be had next week.
const PATIENCE: Duration = Duration::from_secs(20);
/// More repositories than that, not found for the first time together: the service is the
/// likelier cause.
const AT_ONCE: usize = 3;
/// The age at which the file is written again although nothing changed.
const OLD: i64 = 21 * 86_400;

/// What the project of a package said.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct ProjectLook {
    pub name: String,
    pub repository: Option<String>,
    /// All that was asked was answered.
    pub answered: bool,
    /// Why something is not known this time, or why nothing was asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unknown: Option<String>,
    /// Its latest release, as it is known now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub released: Option<String>,
    /// `release`, or `file` when the day is that of its file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<&'static str>,
    /// The days it was seen archived, and since when once that is sure.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub archived: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived_since: Option<String>,
    /// What the address of its repository answered today: 404 or 410.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_found: Option<u16>,
    /// The days it was not found, and since when once that is sure.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_since: Option<String>,
    /// Where its repository is now, when that is not what its formula says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved: Option<String>,
    /// Since when its vendor follows this line no longer: nothing newer will come. It is not
    /// written in the file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
}

/// What came of asking the projects of a registry.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct ProjectsLook {
    pub checked: String,
    /// Whether the file was written.
    pub written: bool,
    /// The registry is signed: what was written is to be signed.
    pub signed: bool,
    /// The delegation that signs it, when it is not the keys of the registry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delegation: Option<String>,
    pub answered: usize,
    pub packages: Vec<ProjectLook>,
    /// How many repositories were not found for the first time, when that is too many
    /// together to be written.
    pub not_written: usize,
    /// The formulas that cannot be read: what was known of their projects stays.
    pub warnings: Vec<String>,
}

/// The latest release of the project of a package, as its registry knows it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct LastRelease {
    pub version: String,
    pub on: String,
    /// `release`, or `file` when the day is that of its file.
    pub by: &'static str,
    /// Who says so: `github.com/acme/tool`, `go.dev`.
    pub from: String,
    /// Which releases these are, when there may be newer ones: `with long-term support`.
    #[serde(skip)]
    pub which: Option<&'static str>,
    /// The day it was the latest.
    pub checked: String,
    /// The newest version of the registry, when it is another one.
    #[serde(skip)]
    pub registry_has: Option<String>,
}

/// An answer to a question about a project.
enum Said<T> {
    Yes(T),
    /// The address is not there, or not any more.
    NotFound(u16),
    /// Nothing that can be relied on.
    Unknown(String),
}

/// Where a project answers for itself.
struct Api {
    project: String,
    release: String,
    /// Its name there, as its formula has it, and the field that has it.
    path: String,
    host: &'static str,
    name: &'static str,
    /// The field with the day of a release.
    day: &'static str,
}

impl Api {
    fn of(repository: &str) -> Option<Api> {
        if let Some(path) = github_repository(repository) {
            let project = format!("{TOKEN_FOR}repos/{path}");
            return Some(Api {
                release: format!("{project}/releases/latest"),
                project,
                path,
                host: "https://github.com/",
                name: "full_name",
                day: "published_at",
            });
        }
        let path = gitlab_repository(repository)?;
        let id = path.replace('/', "%2F");
        let project = format!("https://gitlab.com/api/v4/projects/{id}");
        Some(Api {
            release: format!("{project}/releases/permalink/latest"),
            project,
            path: path.to_owned(),
            host: "https://gitlab.com/",
            name: "path_with_namespace",
            day: "released_at",
        })
    }
}

/// The day of `text`, a date or a date with an hour.
fn day(text: &str) -> Option<String> {
    let day = text.split(['T', ' ']).next()?;
    parse_date(day)
        .map(format_date)
        .filter(|written| written == day)
}

/// The day of a `Last-Modified` header: `Tue, 08 Dec 2026 16:47:09 GMT`.
fn day_of_file(date: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut words = date.split_whitespace().skip(1);
    let (number, month, year) = (words.next()?, words.next()?, words.next()?);
    let month = MONTHS.iter().position(|known| *known == month)? + 1;
    day(&format!("{year}-{month:02}-{number}"))
}

/// As the settings say, but no longer than what is asked for deserves.
pub(crate) fn briefly(config: &Config) -> DownloadOptions {
    DownloadOptions {
        timeout: Duration::from_secs(config.download.timeout_secs).min(PATIENCE),
        retries: config.download.retries.min(1),
    }
}

/// Whoever asks, and how.
struct Asker<'a> {
    downloader: Downloader,
    work: Work,
    token: Option<&'a str>,
    mirror: Option<&'a str>,
    today: &'a str,
}

impl Asker<'_> {
    fn page(&self, address: &str) -> Said<Vec<u8>> {
        let answer = self.work.0.join("answer");
        let ask = Ask {
            limit: Some(LARGEST),
            // Decided on the address that is asked; where it redirects does not count.
            token: self.token.filter(|_| address.starts_with(TOKEN_FOR)),
            ..Ask::default()
        };
        let asked = at(self.mirror, address);
        match self.downloader.ask(&asked, &ask, &answer, &mut |_, _| {}) {
            Ok(_) => match std::fs::read(&answer) {
                Ok(page) => Said::Yes(page),
                Err(error) => Said::Unknown(error.to_string()),
            },
            Err(DownloadError::Status { status, .. }) if matches!(status, 404 | 410) => {
                Said::NotFound(status)
            }
            Err(error) => Said::Unknown(error.to_string()),
        }
    }

    fn json(&self, address: &str) -> Said<Value> {
        match self.page(address) {
            Said::Yes(page) => match serde_json::from_slice(&page) {
                Ok(value) => Said::Yes(value),
                Err(_) => Said::Unknown(format!("{address} did not answer as it should")),
            },
            Said::NotFound(status) => Said::NotFound(status),
            Said::Unknown(why) => Said::Unknown(why),
        }
    }

    /// The latest release of the project of `formula`; `None`: it has none. `Err`: it is not known, and why.
    fn release(&self, formula: &Formula, api: Option<&Api>) -> Result<Option<Release>, String> {
        let vendor = match (vendor_of(formula), api) {
            (Some(vendor), _) => vendor,
            (None, Some(api)) => return self.release_of(formula, api),
            (None, None) => return Ok(None),
        };
        let address = vendor.versions;
        let page = match self.page(address) {
            Said::Yes(page) => String::from_utf8_lossy(&page).into_owned(),
            Said::NotFound(status) => return Err(format!("{address} answered {status}")),
            Said::Unknown(why) => return Err(why),
        };
        let version = (vendor.read)(&page, &formula.package.name);
        let version = version.ok_or_else(|| format!("{address} names no version"))?;
        let (on, by_file) = match vendor.day {
            Day::Page(read) => (read(&page, &version), false),
            Day::Listing(read) => (read(&page, &version), true),
            Day::File => {
                let old = &formula.package.version;
                let file = (vendor.moved)(&formula.binaries[0].url, old, &version);
                let date = self.downloader.modified(&at(self.mirror, &file));
                let date = date.map_err(|error| error.to_string())?;
                (date.as_deref().and_then(day_of_file), true)
            }
        };
        let on = on.as_deref().and_then(day);
        let on = on.ok_or_else(|| format!("no day is given for {version}"))?;
        Ok(Some(Release {
            version,
            on,
            by_file,
        }))
    }

    /// Since when the line of `version` is one that its vendor follows no longer.
    fn ended(&self, vendor: &Vendor, version: &str) -> Option<String> {
        let ended = vendor.ended.as_ref()?;
        match self.page(ended.page) {
            Said::Yes(page) => (ended.since)(&String::from_utf8_lossy(&page), version),
            Said::NotFound(_) | Said::Unknown(_) => None,
        }
    }

    fn release_of(&self, formula: &Formula, api: &Api) -> Result<Option<Release>, String> {
        let release = match self.json(&api.release) {
            Said::Yes(release) => release,
            Said::NotFound(_) => return Ok(None),
            Said::Unknown(why) => return Err(why),
        };
        let tag = release["tag_name"].as_str();
        let on = release[api.day].as_str().and_then(day);
        let (tag, on) = tag
            .zip(on)
            .ok_or_else(|| format!("{} did not answer as it should", api.release))?;
        Ok(Some(Release {
            version: released_version(tag, formula)?,
            on,
            by_file: false,
        }))
    }

    /// Asks the project of `formula`, and brings what was `known` of it up to date. What did
    /// not answer stays as it was, with its day.
    fn look(&self, formula: &Formula, known: Option<Project>) -> (ProjectLook, Option<Project>) {
        let package = &formula.package;
        let repository = package.repository.as_ref();
        let mut look = ProjectLook {
            name: package.name.clone(),
            repository: repository.cloned(),
            ..ProjectLook::default()
        };
        let api = repository.and_then(|repository| Api::of(repository));
        let vendor = vendor_of(formula);
        let followed = repository.filter(|_| api.is_some() || vendor.is_some());
        let Some(followed) = followed else {
            let why = match repository {
                Some(_) => "its repository is neither on GitHub nor on GitLab",
                None => "its formula has no `repository`",
            };
            look.unknown = Some(format!("not asked: {why}"));
            return (look, known);
        };
        // Whether its repository answers or not.
        look.ended = vendor.and_then(|vendor| self.ended(vendor, &package.version));
        let mut unknown = |why: String| look.unknown = Some(format!("not known this time: {why}"));
        let mut new = Project {
            repository: followed.clone(),
            checked: None,
            ..known.clone().unwrap_or_default()
        };
        let mut found = None;
        if let Some(api) = &api {
            match self.json(&api.project) {
                Said::Yes(project) => {
                    let Some(name) = project[api.name].as_str() else {
                        unknown(format!("{} did not answer as it should", api.project));
                        return (look, known);
                    };
                    if !name.eq_ignore_ascii_case(&api.path) {
                        look.moved = Some(format!("{}{}", api.host, printable(name, 200)));
                    }
                    new.missing.clear();
                    match project["archived"].as_bool() {
                        Some(true) => projects::seen(&mut new.archived, self.today),
                        Some(false) => new.archived.clear(),
                        // GitLab does not always say it.
                        None => {}
                    }
                }
                Said::NotFound(status) => {
                    found = Some(status);
                    projects::seen(&mut new.missing, self.today);
                }
                Said::Unknown(why) => {
                    unknown(why);
                    return (look, known);
                }
            }
        }
        look.not_found = found;
        // What is gone has no release any more, unless its vendor publishes it elsewhere.
        let release = match found.is_some() && vendor.is_none() {
            true => Ok(None),
            false => self.release(formula, api.as_ref()),
        };
        match release {
            Ok(release) => {
                new.release = release;
                look.answered = true;
            }
            Err(why) => {
                new.checked = known.and_then(|known| known.checked);
                look.unknown = Some(format!("not known this time: {why}"));
            }
        }
        (look, Some(new))
    }
}

/// The newest formula of each package of `formulas`, by name.
fn newest(formulas: Vec<Formula>) -> Vec<Formula> {
    let version = |formula: &Formula| parse_version(&formula.package.version).ok();
    let mut newest = formulas;
    newest.sort_by(|a, b| {
        let names = a.package.name.cmp(&b.package.name);
        names.then_with(|| version(b).cmp(&version(a)))
    });
    newest.dedup_by(|a, b| a.package.name == b.package.name);
    newest
}

pub(crate) fn by(release: &Release) -> &'static str {
    match release.by_file {
        true => "file",
        false => "release",
    }
}

impl ProjectLook {
    /// What is known now, and is about to be written.
    fn learnt(&mut self, project: &Project, all: &Projects) {
        let now = parse_date(&all.checked).unwrap_or_default();
        let release = project.release.as_ref();
        self.latest = release.map(|release| release.version.clone());
        self.released = release.map(|release| release.on.clone());
        self.by = release.map(by);
        self.archived.clone_from(&project.archived);
        self.archived_since = project.archived_since().map(str::to_owned);
        self.missing.clone_from(&project.missing);
        self.missing_since = all.missing_since(project, now).map(str::to_owned);
    }
}

/// Whether a registry and a project speak of one version, each in its own way.
pub(crate) fn same_version(ours: &str, theirs: &str) -> bool {
    match (parse_version(ours), parse_version(theirs)) {
        (Ok(ours), Ok(theirs)) => ours == theirs,
        _ => ours == theirs,
    }
}

impl Ferro {
    /// What `registry` knows of the latest release of the project of `formula`. Nothing is
    /// asked.
    pub(crate) fn last_release(&self, registry: &str, formula: &Formula) -> Option<LastRelease> {
        let projects = self.registries.projects(registry)?.ok()?;
        let project = projects.of(formula)?;
        let release = project.release.as_ref()?;
        let vendor = vendor_of(formula);
        let from = match vendor {
            Some(vendor) if vendor.host() != "github.com" => vendor.host(),
            _ => project
                .repository
                .trim_start_matches("https://")
                .trim_end_matches('/')
                .trim_end_matches(".git"),
        };
        let all = self.registries.formulas();
        let own = all.filter(|(of, f)| *of == registry && f.package.name == formula.package.name);
        let versions = own.map(|(_, formula)| formula.package.version.as_str());
        let has = versions.max_by_key(|version| parse_version(version).ok());
        Some(LastRelease {
            version: release.version.clone(),
            on: release.on.clone(),
            by: by(release),
            from: from.to_owned(),
            which: vendor.and_then(|vendor| vendor.which),
            checked: projects.checked(project).to_owned(),
            registry_has: has
                .filter(|has| !same_version(has, &release.version))
                .map(str::to_owned),
        })
    }

    /// Asks the project of each package of `registry`, of its newest version, on the day
    /// `today` (`2026-12-28`), and writes what they say in its `PROJECTS.health`.
    ///
    /// `token`: that of GitHub (`GITHUB_TOKEN`), which gives more requests an hour. It goes to
    /// the [API of GitHub](TOKEN_FOR) alone. `mirror`: for tests, where
    /// `https://<host>/<path>` is found as `<mirror>/<host>/<path>`.
    pub fn look_at_projects(
        &self,
        registry: &Path,
        today: &str,
        token: Option<&str>,
        mirror: Option<&str>,
    ) -> Result<ProjectsLook, Error> {
        if !is_registry(registry) {
            let origin = registry.display().to_string();
            return Err(Error::NotARegistry { origin });
        }
        let file = registry.join(projects::PLACE);
        let io = |action: &'static str| {
            let path = file.display().to_string();
            move |source| Error::Io {
                action,
                path,
                source,
            }
        };
        let old = Projects::load(registry)
            .map_err(std::io::Error::other)
            .map_err(io("read"))?;
        let read = read_registry(registry, manifest::delegates(registry));
        let work = format!("health-{}", std::process::id());
        let asker = Asker {
            downloader: self.downloader_with(briefly(&self.config))?,
            work: Work::new(self.paths.tmp().join(work))?,
            token,
            mirror,
            today,
        };
        // What each said, with what was known and what is now.
        let mut looks = Vec::new();
        for formula in newest(read.formulas) {
            let known = old.as_ref().and_then(|old| known(old, &formula));
            let (look, now) = asker.look(&formula, known.clone());
            looks.push((look, known, now));
        }
        let first = looks.iter().filter(|(look, known, _)| {
            look.not_found.is_some() && known.as_ref().is_none_or(|k| k.missing.is_empty())
        });
        let first = first.count();
        let not_written = if first > AT_ONCE { first } else { 0 };
        let mut new = Projects {
            checked: today.to_owned(),
            packages: BTreeMap::new(),
        };
        let mut packages = Vec::new();
        // Whether a project said anything at all.
        let mut heard = false;
        for (mut look, known, mut now) in looks {
            if not_written > 0 && look.not_found.is_some() {
                // None of them is believed, one that was not found before either.
                now = known.clone();
                look.answered = false;
            }
            let refused = now
                .as_ref()
                .and_then(|now| unreadable(&look.name, now, today));
            if let Some(problem) = refused {
                look.answered = false;
                look.unknown = Some(format!("not written down: {problem}"));
                // An address that was just corrected may be what is wrong: the line that was
                // there, at least, was read.
                let old = old.as_ref().and_then(|old| {
                    let line = old.packages.get(&look.name)?;
                    Some(dated(old, line))
                });
                now = old;
            } else {
                // What was known has its day, and what is new today has none.
                heard |= now != known;
            }
            if let Some(now) = now {
                if look.repository.as_ref() == Some(&now.repository) {
                    look.learnt(&now, &new);
                }
                new.packages.insert(look.name.clone(), now);
            }
            packages.push(look);
        }
        if let Some(old) = &old {
            // Those that are left may be of a formula that cannot be read today, or that is
            // withdrawn until a better version is there.
            let withdrawn = |name: &String| read.withdrawals.iter().any(|w| w.name == *name);
            let kept = |name: &String| !read.warnings.is_empty() || withdrawn(name);
            for (name, project) in old.packages.iter().filter(|(name, _)| kept(name)) {
                let kept = || dated(old, project);
                new.packages.entry(name.clone()).or_insert_with(kept);
            }
        }
        let answered = packages.iter().filter(|look| look.answered).count();
        let written = match &old {
            None => heard,
            Some(old) => heard && (undated(old) != undated(&new) || is_old(old, &new)),
        };
        if written {
            let like = old.is_some().then_some(file.as_path());
            let text = new.written().map_err(std::io::Error::other);
            let put = text.and_then(|text| put(&file, &text, like));
            put.map_err(io("write"))?;
        }
        Ok(ProjectsLook {
            checked: new.checked,
            written,
            signed: registry.join(manifest::MANIFEST).exists(),
            delegation: projects::delegation(registry),
            answered,
            packages,
            not_written,
            warnings: read.warnings,
        })
    }
}

/// Why a file that says `project` of `name` could not be read, if so: the name of a tag, or
/// the address of a formula, may be what it does not take.
fn unreadable(name: &str, project: &Project, today: &str) -> Option<String> {
    let alone = Projects {
        checked: today.to_owned(),
        packages: BTreeMap::from([(name.to_owned(), project.clone())]),
    };
    let problem = alone.written().err()?;
    let of = format!("{name}: ");
    Some(problem.strip_prefix(&of).unwrap_or(&problem).to_owned())
}

/// What the file says of `project`, with the day it is of.
fn dated(all: &Projects, project: &Project) -> Project {
    Project {
        checked: Some(all.checked(project).to_owned()),
        ..project.clone()
    }
}

/// What `old` says of the project of `formula`. Of one whose address was corrected since,
/// only what was written by hand.
fn known(old: &Projects, formula: &Formula) -> Option<Project> {
    if let Some(project) = old.of(formula) {
        return Some(dated(old, project));
    }
    let instead = old.packages.get(&formula.package.name)?.instead.clone()?;
    Some(Project {
        repository: formula.package.repository.clone()?,
        instead: Some(instead),
        ..Project::default()
    })
}

/// What `projects` says, whatever the day it was looked at.
fn undated(projects: &Projects) -> BTreeMap<String, Project> {
    let mut packages = projects.packages.clone();
    for project in packages.values_mut() {
        project.checked = None;
    }
    packages
}

/// Whether it is worth saying again what did not change.
fn is_old(old: &Projects, new: &Projects) -> bool {
    let day = |projects: &Projects| parse_date(&projects.checked).unwrap_or_default();
    day(new) - day(old) >= OLD
}
