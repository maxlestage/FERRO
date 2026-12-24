//! `ferro formula bump`: a formula brought to the latest release of its project.
//! The latest release is the one GitHub's `releases/latest` leads to (pre-releases
//! never are), or, for what is published elsewhere, the one its vendor says where its
//! artifacts are (see [`VENDORS`]). Its version replaces the old one in the formula and
//! in the addresses of its artifacts; each artifact is downloaded, its SHA-256
//! recomputed, and its commands looked at: one made for another processor than the
//! formula says is refused. The new formula is checked, and its test commands run when it is
//! asked for, before it is written. Nothing is written when any of this fails: the formula
//! stays as it was. A file named after its version (`tool-1.4.0.toml`) stays, and the new
//! version is written beside it; another one (`tool.toml`) is written again.
//!
//! The CI runs it on the official registry every week (`.github/workflows/catalog.yml`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ferro_cache::ArtifactCache;
use ferro_model::{Formula, Version, parse_version};
use ferro_security::{Sha256Hex, printable};
use serde::Serialize;

use crate::check::{Trial, collect, formula_of, problems_of};
use crate::diagnose::binary_platform;
use crate::tested::{Trying, Work};
use crate::{Error, Ferro};

/// What became of a formula.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Bump {
    /// The formula that was read.
    pub file: String,
    pub name: String,
    pub from: String,
    /// The latest version found (the same as `from` when up to date).
    pub to: Option<String>,
    /// `updated`, `available` (with `--check`), `current`, `skipped`, `failed` (its test
    /// commands did not pass: it stays as it was) or `error` (it cannot be read or written).
    pub status: &'static str,
    /// Why it was left as it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// How many artifacts were downloaded and their SHA-256 recomputed.
    pub artifacts: usize,
    /// The new file, when the one of the old version stays.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub written: Option<String>,
    /// What to know of a formula that was updated: why its test commands were not run, and
    /// what was withdrawn of it or of what it needs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// How formulas are brought up to date.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct BumpOptions {
    /// This version rather than the latest one.
    pub version: Option<String>,
    /// Only say which ones have a newer version.
    pub check: bool,
    /// Install each new formula in a home that is thrown away, and run its test commands.
    pub run: bool,
    /// With `run`: build from source what has no binary here.
    pub build: bool,
    /// With `run`: added registries that the packages may need.
    pub with: Vec<String>,
    pub trying: Trying,
}

/// A formula brought to a new version, and not written yet.
struct Rewritten {
    formula: Formula,
    text: String,
    artifacts: usize,
    from: String,
}

/// What is to be done of a formula.
enum Next {
    /// Nothing more.
    Done(Bump),
    Write(Box<Rewritten>),
}

/// The version a release tag names: from its first digit (`v1.2.3`, `jq-1.8.1`,
/// `bun-v1.3.0`, `@biomejs/biome@2.3.1`).
pub fn tag_version(tag: &str) -> Option<String> {
    let start = tag.find(|c: char| c.is_ascii_digit())?;
    let version = &tag[start..];
    parse_version(version).ok().map(|_| version.to_owned())
}

/// A vendor whose artifacts are not on GitHub.
pub(crate) struct Vendor {
    /// How the addresses of its artifacts start.
    pub(crate) artifacts: &'static str,
    /// Where it says its latest version.
    pub(crate) versions: &'static str,
    /// Reads it there.
    pub(crate) read: fn(&str) -> Option<String>,
    /// Where the day of a version is.
    pub(crate) day: Day,
    /// Which versions these are, when there may be newer ones.
    pub(crate) which: Option<&'static str>,
}

impl Vendor {
    /// The site its artifacts are on.
    pub(crate) fn host(&self) -> &'static str {
        let address = self.artifacts.trim_start_matches("https://");
        address.split('/').next().unwrap_or(address)
    }
}

/// Where a vendor says when a version was released.
pub(crate) enum Day {
    /// In the page of its versions: `(page, version)`.
    Page(fn(&str, &str) -> Option<String>),
    /// There too, but it is the day of the file.
    Listing(fn(&str, &str) -> Option<String>),
    /// Nowhere: the day its file was put there is what is known.
    File,
}

static VENDORS: [Vendor; 5] = [
    Vendor {
        artifacts: "https://nodejs.org/dist/",
        versions: "https://nodejs.org/dist/index.json",
        read: node_version,
        day: Day::Page(node_day),
        which: Some("with long-term support"),
    },
    Vendor {
        artifacts: "https://go.dev/dl/",
        versions: "https://go.dev/dl/?mode=json",
        read: go_version,
        day: Day::File,
        which: None,
    },
    Vendor {
        artifacts: "https://dl.k8s.io/release/",
        versions: "https://dl.k8s.io/release/stable.txt",
        read: written_version,
        day: Day::File,
        which: None,
    },
    Vendor {
        artifacts: "https://get.helm.sh/",
        versions: "https://get.helm.sh/helm-latest-version",
        read: written_version,
        day: Day::File,
        which: None,
    },
    // One directory for each platform, all filled together.
    Vendor {
        artifacts: "https://download.docker.com/",
        versions: "https://download.docker.com/linux/static/stable/x86_64/",
        read: docker_version,
        day: Day::Listing(docker_day),
        which: None,
    },
];

/// A page that is a tag and nothing else (`v1.38.0`).
fn written_version(page: &str) -> Option<String> {
    page.trim()
        .strip_prefix('v')
        .filter(|version| parse_version(version).is_ok_and(|v| v.pre.is_empty()))
        .map(str::to_owned)
}

/// The newest version of Node.js with long-term support that has a file for each of the
/// four platforms.
fn node_version(page: &str) -> Option<String> {
    let releases: Vec<serde_json::Value> = serde_json::from_str(page).ok()?;
    let has = |release: &serde_json::Value, file: &str| {
        release["files"]
            .as_array()
            .is_some_and(|files| files.iter().any(|f| f == file))
    };
    releases
        .iter()
        .filter(|release| release["lts"].is_string())
        .filter(|release| {
            ["osx-arm64-tar", "osx-x64-tar", "linux-x64", "linux-arm64"]
                .iter()
                .all(|file| has(release, file))
        })
        .filter_map(|release| written_version(release["version"].as_str()?))
        .max_by_key(|version| parse_version(version).ok())
}

/// The day of a version, in the same list.
fn node_day(page: &str, version: &str) -> Option<String> {
    let releases: Vec<serde_json::Value> = serde_json::from_str(page).ok()?;
    let named = format!("v{version}");
    let release = releases.iter().find(|r| r["version"] == named.as_str())?;
    Some(release["date"].as_str()?.to_owned())
}

/// The vendor that publishes the artifacts of `formula`, when they all come from one that is
/// known.
pub(crate) fn vendor_of(formula: &Formula) -> Option<&'static Vendor> {
    let from = |vendor: &&Vendor| {
        let mut all = formula.binaries.iter();
        all.all(|binary| binary.url.starts_with(vendor.artifacts))
    };
    VENDORS
        .iter()
        .filter(|_| !formula.binaries.is_empty())
        .find(from)
}

/// The first stable version of the list of go.dev.
fn go_version(page: &str) -> Option<String> {
    let releases: Vec<serde_json::Value> = serde_json::from_str(page).ok()?;
    let latest = releases.iter().find(|release| release["stable"] == true)?;
    tag_version(latest["version"].as_str()?)
}

/// The newest `docker-<version>.tgz` of a directory of download.docker.com.
fn docker_version(page: &str) -> Option<String> {
    page.split('"')
        .filter_map(|name| name.strip_prefix("docker-")?.strip_suffix(".tgz"))
        .filter(|version| parse_version(version).is_ok_and(|v| v.pre.is_empty()))
        .max_by_key(|version| parse_version(version).ok())
        .map(str::to_owned)
}

/// The day of `docker-<version>.tgz` in the same directory: it follows its name.
fn docker_day(page: &str, version: &str) -> Option<String> {
    let (_, after) = page.split_once(&format!(">docker-{version}.tgz</a>"))?;
    let day = after.lines().next()?.split_whitespace().next()?;
    Some(day.to_owned())
}

/// The tag of the release a page is about, on GitHub or GitLab.
fn release_tag(address: &str) -> Option<String> {
    let address = address.split(['?', '#']).next()?;
    let (_, tag) = address
        .split_once("/releases/tag/")
        .or_else(|| address.split_once("/-/releases/"))?;
    Some(percent_decode(tag))
}

/// The version that the latest release of the project of `formula` has, from its `tag`. A
/// repository may publish several things, each with its own tags (`kustomize/v5.8.3`,
/// `kyaml/v0.22.0`): it is the one of the formula that counts.
pub(crate) fn released_version(tag: &str, formula: &Formula) -> Result<String, String> {
    let shown = printable(tag, 80);
    let own = own_tag(formula);
    let before = (own.as_ref()).and_then(|own| own.split(&formula.package.version).next());
    let after = before.and_then(|before| tag.strip_prefix(before));
    let version = match after.filter(|after| after.starts_with(|c: char| c.is_ascii_digit())) {
        Some(after) => tag_version(after),
        None => tag_version(tag),
    };
    let version =
        version.ok_or_else(|| format!("its latest release ({shown}) names no version"))?;
    match own {
        Some(own) if after != Some(version.as_str()) => Err(format!(
            "its latest release ({shown}) may be of something else: its formula has {}",
            printable(&own, 80)
        )),
        _ => Ok(version),
    }
}

/// The tag that the artifacts of `formula`, or its source, are taken from, in its repository on
/// GitHub or GitLab. Those of another repository have tags of their own.
fn own_tag(formula: &Formula) -> Option<String> {
    let repository = formula.package.repository.as_deref()?;
    let github = github_repository(repository);
    let project = match &github {
        Some(project) => format!("https://github.com/{project}/"),
        None => format!("https://gitlab.com/{}/", gitlab_repository(repository)?),
    };
    let binaries = formula.binaries.iter().map(|binary| binary.url.as_str());
    let source = (formula.source.as_ref()).and_then(|source| source.url.as_deref());
    let tag_in = |address: &str| {
        let start = address.get(..project.len())?;
        let rest = &address[project.len()..];
        // A tag may have a `/`, written so or as `%2F`.
        let tag = if !start.eq_ignore_ascii_case(&project) {
            return None;
        } else if github.is_some() {
            match rest.strip_prefix("releases/download/") {
                Some(rest) => rest.rsplit_once('/')?.0,
                None => {
                    let rest = rest.strip_prefix("archive/")?;
                    archive_name(rest.strip_prefix("refs/tags/").unwrap_or(rest))?
                }
            }
        } else {
            match rest.strip_prefix("-/releases/") {
                Some(rest) => rest.split_once("/downloads/")?.0,
                None => rest.strip_prefix("-/archive/")?.rsplit_once('/')?.0,
            }
        };
        // Another reference than a tag.
        if tag.starts_with("refs/") {
            return None;
        }
        Some(percent_decode(tag)).filter(|tag| tag.contains(&formula.package.version))
    };
    binaries.chain(source).find_map(tag_in)
}

/// `file` without the end of an archive.
fn archive_name(file: &str) -> Option<&str> {
    let mut ends = [".tar.gz", ".tgz", ".zip"].into_iter();
    ends.find_map(|end| file.strip_suffix(end))
}

/// Where the latest release of a project on GitHub or GitLab is, from the address of its
/// repository.
fn latest_release(repository: &str) -> Option<String> {
    if let Some(project) = github_repository(repository) {
        return Some(format!("https://github.com/{project}/releases/latest"));
    }
    let project = gitlab_repository(repository)?;
    Some(format!(
        "https://gitlab.com/{project}/-/releases/permalink/latest"
    ))
}

/// `group/name` of a GitLab repository address: there may be groups in the group.
pub(crate) fn gitlab_repository(address: &str) -> Option<&str> {
    let project = address
        .strip_prefix("https://gitlab.com/")?
        .trim_end_matches('/')
        .trim_end_matches(".git");
    project.contains('/').then_some(project)
}

/// `owner/name` of a GitHub repository address.
pub(crate) fn github_repository(address: &str) -> Option<String> {
    let rest = address
        .strip_prefix("https://github.com/")?
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !name.is_empty() && parts.next().is_none())
        .then(|| format!("{owner}/{name}"))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(digits) = text.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(digits, 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The value of a `key = "value"` line, if it is one.
fn string_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.trim_start().strip_prefix(key)?.trim_start();
    let rest = rest.strip_prefix('=')?.trim();
    rest.strip_prefix('"')?.strip_suffix('"')
}

/// The address `mirror` has for `address`: every host is a directory of it.
pub(crate) fn at(mirror: Option<&str>, address: &str) -> String {
    match (mirror, address.strip_prefix("https://")) {
        (Some(mirror), Some(rest)) => format!("{}/{rest}", mirror.trim_end_matches('/')),
        _ => address.to_owned(),
    }
}

/// Where the version `new` of the formula `file` is written: in a file of its own when this
/// one is named after its version (`tool-1.4.0.toml`, `1.4.0.toml`). `h2.toml` is not, for
/// version 2 of `h2`.
fn written_in(file: &Path, name: &str, old: &str, new: &str) -> PathBuf {
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let place = stem.rfind(old).filter(|at| {
        let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit() || c == '.');
        stem != name
            && !digit(stem[..*at].chars().next_back())
            && !digit(stem[at + old.len()..].chars().next())
    });
    match place {
        Some(at) => {
            let after = &stem[at + old.len()..];
            file.with_file_name(format!("{}{new}{after}.toml", &stem[..at]))
        }
        None => file.to_path_buf(),
    }
}

/// The other formulas of `name` in the directory of `file`, with their versions.
fn beside(file: &Path, name: &str) -> Vec<(String, Version)> {
    let directory = match file.parent() {
        Some(parent) if parent != Path::new("") => parent,
        _ => Path::new("."),
    };
    let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
    let others = entries.filter(|entry| {
        let path = entry.path();
        entry.file_type().is_ok_and(|kind| kind.is_file())
            && path
                .extension()
                .is_some_and(|extension| extension == "toml")
            && path.file_name() != file.file_name()
    });
    let mut found: Vec<(String, Version)> = others
        .filter_map(|entry| {
            let (_, formula) = formula_of(&entry.path()).ok()?;
            let version = parse_version(&formula.package.version).ok()?;
            let file = entry.file_name().to_string_lossy().into_owned();
            (formula.package.name == name).then_some((file, version))
        })
        .collect();
    found.sort();
    found
}

/// Writes `text` in `to`, whole or not at all, with the permissions of `like` if there is one:
/// a full disk or a computer turned off loses nothing of what was there.
pub(crate) fn put(to: &Path, text: &str, like: Option<&Path>) -> std::io::Result<()> {
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let new = to.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let done = ferro_platform::write_flushed(&new, text)
        .and_then(|()| match like {
            Some(like) => std::fs::set_permissions(&new, like.metadata()?.permissions()),
            None => Ok(()),
        })
        .and_then(|()| std::fs::rename(&new, to));
    if done.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    done
}

impl Ferro {
    /// Brings the formulas `paths` name (files or directories) to the latest release of
    /// their projects. Of a package, only the newest version is looked at. One that cannot
    /// be read, or brought there, is said, and the others are done.
    pub fn formula_bumps(
        &mut self,
        paths: &[PathBuf],
        options: &BumpOptions,
        mirror: Option<&str>,
        progress: &mut dyn ferro_installer::Progress,
        mut told: impl FnMut(&Bump),
    ) -> Result<Vec<Bump>, Error> {
        self.known_registries(&options.with)?;
        let isolation = match options.run {
            true => {
                let isolation = self.trying(options.trying)?;
                self.hold()?;
                isolation
            }
            false => None,
        };
        let mut bumps = Vec::new();
        let mut tell = |bump: Bump| {
            told(&bump);
            bumps.push(bump);
        };
        // The newest file of each package of each directory.
        let mut newest: Vec<(PathBuf, Formula)> = Vec::new();
        for (file, named) in collect(paths) {
            let formula = match formula_of(&file) {
                Ok((_, formula)) => formula,
                Err(error) => {
                    tell(Bump::error(&file, None, &error));
                    continue;
                }
            };
            let version = |formula: &Formula| parse_version(&formula.package.version).ok();
            let same = newest.iter_mut().find(|(other, known)| {
                other.parent() == file.parent() && known.package.name == formula.package.name
            });
            match same {
                None => newest.push((file, formula)),
                Some(known) => {
                    let mut older = (file, formula);
                    if version(&known.1) < version(&older.1) {
                        std::mem::swap(known, &mut older);
                    }
                    if named {
                        let newer = &known.1.package.version;
                        let reason = format!("{newer} is there, and is newer");
                        tell(Bump::left(&older.0, &older.1, reason));
                    }
                }
            }
        }
        for (file, formula) in newest {
            let bump = self.bump_one(&file, options, isolation.as_ref(), mirror, progress);
            tell(match bump {
                Ok(bump) => bump,
                Err(error) => Bump::error(&file, Some(&formula), &error),
            });
        }
        if options.run
            && let Err(error) = self.trim_cache()
        {
            tracing::warn!("the cache could not be trimmed: {error}");
        }
        Ok(bumps)
    }

    fn bump_one(
        &self,
        file: &Path,
        options: &BumpOptions,
        isolation: Option<&ferro_build::Isolation>,
        mirror: Option<&str>,
        progress: &mut dyn ferro_installer::Progress,
    ) -> Result<Bump, Error> {
        let wanted = options.version.as_deref();
        let new = match self.rewrite(file, wanted, options.check, options.run, mirror)? {
            Next::Done(bump) => return Ok(bump),
            Next::Write(new) => new,
        };
        let mut note = None;
        if options.run {
            let real = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
            let root = real.parent().and_then(crate::check::registry_above);
            let (registry, registries) = self.registries_beside(root.as_deref(), &options.with);
            let trial = Trial {
                registry: &registry,
                registries: &registries,
                isolation,
                build: options.build,
                attested: false,
                trying: options.trying,
            };
            let problems = match self.try_formula(&new.formula, &trial, progress) {
                Ok(tests) => {
                    let problems = problems_of(&tests);
                    let not_run = tests.not_run.map(|why| format!("not run: {why}"));
                    let said: Vec<String> = not_run.into_iter().chain(tests.notes).collect();
                    note = Some(said.join("; ")).filter(|note| !note.is_empty());
                    problems
                }
                Err(problem) => vec![problem],
            };
            if !problems.is_empty() {
                let version = &new.formula.package.version;
                return Ok(Bump {
                    status: "failed",
                    to: Some(version.clone()),
                    reason: Some(format!("{version}: {}", problems.join("; "))),
                    ..new.bump(file)
                });
            }
        }
        let written = new.write(file)?;
        let said: Vec<String> = note.into_iter().chain(written.note.clone()).collect();
        Ok(Bump {
            note: Some(said.join("; ")).filter(|note| !note.is_empty()),
            ..written
        })
    }

    /// Brings the formula in `file` to the latest release of its project (or to
    /// `wanted`). With `check`, only says whether a newer release exists. `mirror`: for
    /// tests, where `https://<host>/<path>` is found as `<mirror>/<host>/<path>`.
    pub fn formula_bump(
        &self,
        file: &Path,
        wanted: Option<&str>,
        check: bool,
        mirror: Option<&str>,
    ) -> Result<Bump, Error> {
        match self.rewrite(file, wanted, check, false, mirror)? {
            Next::Done(bump) => Ok(bump),
            Next::Write(new) => new.write(file),
        }
    }

    /// The formula in `file`, brought to its latest release: nothing is written yet. `keep`:
    /// what is to be installed here stays in the cache.
    fn rewrite(
        &self,
        file: &Path,
        wanted: Option<&str>,
        check: bool,
        keep: bool,
        mirror: Option<&str>,
    ) -> Result<Next, Error> {
        let io = |action: &'static str, path: &Path| {
            let path = path.display().to_string();
            move |source| Error::Io {
                action,
                path,
                source,
            }
        };
        let (text, formula) = formula_of(file)?;
        let name = formula.package.name.as_str().to_owned();
        let old = formula.package.version.clone();
        let left = Bump::left(file, &formula, String::new());
        let done = |status: &'static str, to: Option<String>, reason: Option<String>| {
            Next::Done(Bump {
                to,
                status,
                reason,
                ..left.clone()
            })
        };
        let skipped = |reason: String| Ok(done("skipped", None, Some(reason)));
        let work = Work(
            self.paths
                .tmp()
                .join(format!("bump-{}-{name}", std::process::id())),
        );
        std::fs::create_dir_all(&work.0).map_err(io("create", &work.0))?;

        // The other versions of the package, in files of their own.
        let beside = beside(file, &name);
        if wanted.is_none()
            && let Ok(old) = parse_version(&old)
            && let Some((other, version)) = beside.iter().find(|(_, version)| *version > old)
        {
            return skipped(format!("{version} is there, in {other}, and is newer"));
        }
        let new = match wanted {
            Some(version) => version.to_owned(),
            None => match self.latest_version(&formula, &work.0, mirror)? {
                Ok(version) => version,
                Err(reason) => return skipped(reason),
            },
        };
        let (Ok(old_parsed), Ok(new_parsed)) = (parse_version(&old), parse_version(&new)) else {
            return skipped(format!("`{old}` or `{new}` is not a version"));
        };
        // The version it has already is never written again: another file at the same address
        // is what a SHA-256 is there to see.
        if new_parsed == old_parsed || (new_parsed < old_parsed && wanted.is_none()) {
            return Ok(done("current", Some(old.clone()), None));
        }
        if let Some((other, _)) = beside.iter().find(|(_, version)| *version == new_parsed) {
            return skipped(format!("{new} is there already, in {other}"));
        }
        // What was withdrawn does not come back under the same number.
        if let Some(withdrawal) = ferro_registry::withdrawn::beside(file, &name, &new) {
            return skipped(format!(
                "{new} was withdrawn on {} (\"{}\")",
                withdrawal.date, withdrawal.reason
            ));
        }
        let to = written_in(file, &name, &old, &new);
        if to != file && to.exists() {
            let to = to.display();
            return skipped(format!("{new} is the latest release, and {to} is there"));
        }
        if check {
            return Ok(done("available", Some(new), None));
        }

        // The formula rewritten: its version, then each artifact and its SHA-256.
        let downloader = self.downloader()?;
        let mut artifacts: HashMap<String, (PathBuf, String)> = HashMap::new();
        let mut lines: Vec<String> = Vec::new();
        let mut in_package = false;
        let mut pending: Option<String> = None;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                in_package = trimmed == "[package]";
                if let Some(url) = pending.take() {
                    return skipped(format!("{url} has no sha256 line after it"));
                }
            }
            if in_package && string_value(line, "version").is_some() {
                lines.push(line.replacen(&format!("\"{old}\""), &format!("\"{new}\""), 1));
                continue;
            }
            if let Some(url) = string_value(line, "url") {
                let moved = url.replace(&old, &new);
                if !artifacts.contains_key(&moved) {
                    let target = work.0.join(format!("artifact-{}", artifacts.len()));
                    match downloader.download(&at(mirror, &moved), &target, &mut |_, _| {}) {
                        Ok(downloaded) => {
                            artifacts.insert(moved.clone(), (target, downloaded.sha256.to_string()))
                        }
                        Err(error) => return skipped(format!("{new}: {error}")),
                    };
                }
                lines.push(line.replace(url, &moved));
                pending = Some(moved);
                continue;
            }
            if string_value(line, "sha256").is_some()
                && let Some(url) = pending.take()
            {
                let old_digest = string_value(line, "sha256").unwrap_or_default();
                lines.push(line.replace(old_digest, &artifacts[&url].1));
                continue;
            }
            if let Some(attestation) = string_value(line, "attestation") {
                lines.push(line.replace(attestation, &attestation.replace(&old, &new)));
                continue;
            }
            lines.push(line.to_owned());
        }
        let mut rewritten = lines.join("\n");
        if text.ends_with('\n') {
            rewritten.push('\n');
        }
        let checked = ferro_formula::parse(&rewritten, &file.display().to_string())?;
        if checked.package.version != new {
            return skipped(format!("its version line could not be changed to {new}"));
        }
        for binary in &checked.binaries {
            let Some((artifact, _)) = artifacts.get(&binary.url) else {
                continue;
            };
            let unpacked = Work(work.0.join("unpacked"));
            if let Some(problem) = unfit(&checked, binary, artifact, &unpacked.0) {
                return skipped(format!(
                    "{new}: {} ({} {}): {problem}",
                    binary.url, binary.os, binary.arch
                ));
            }
        }
        if keep && self.config.cache.enabled {
            let here = checked
                .binary_for(self.platform)
                .map(|b| (&b.url, &b.sha256));
            let source = checked.source.as_ref();
            let source = source.and_then(|s| Some((s.url.as_ref()?, s.sha256.as_ref()?)));
            for (url, sha256) in here.into_iter().chain(source) {
                if let Some((artifact, _)) = artifacts.get(url)
                    && let Ok(digest) = Sha256Hex::parse(sha256)
                {
                    ArtifactCache::new(self.paths.cache()).store(artifact, &digest)?;
                }
            }
        }
        Ok(Next::Write(Box::new(Rewritten {
            formula: checked,
            text: rewritten,
            artifacts: artifacts.len(),
            from: old,
        })))
    }

    /// The latest version of the project of `formula`, or why it cannot be known.
    fn latest_version(
        &self,
        formula: &Formula,
        work: &Path,
        mirror: Option<&str>,
    ) -> Result<Result<String, String>, Error> {
        let downloader = self.downloader()?;
        if let Some(vendor) = vendor_of(formula) {
            let address = vendor.versions;
            let page = work.join("versions");
            if let Err(error) = downloader.download(&at(mirror, address), &page, &mut |_, _| {}) {
                return Ok(Err(format!("no latest version: {error}")));
            }
            let text = std::fs::read(&page).unwrap_or_default();
            return Ok((vendor.read)(&String::from_utf8_lossy(&text))
                .ok_or_else(|| format!("{address} names no version")));
        }
        let repository = formula.package.repository.as_deref();
        let Some(latest) = repository.and_then(latest_release) else {
            return Ok(Err(
                "its repository is neither on GitHub nor on GitLab, and its vendor is not known: its releases cannot be followed"
                    .to_owned(),
            ));
        };
        Ok(match downloader.resolve(&at(mirror, &latest)) {
            Ok(page) => {
                let tag = release_tag(&page);
                tag.as_deref().and_then(tag_version).ok_or_else(|| {
                    format!(
                        "its latest release ({}) names no version",
                        tag.unwrap_or(page)
                    )
                })
            }
            Err(error) => Err(format!("no latest release: {error}")),
        })
    }
}

impl Rewritten {
    fn bump(&self, file: &Path) -> Bump {
        Bump {
            from: self.from.clone(),
            to: Some(self.formula.package.version.clone()),
            status: "updated",
            reason: None,
            artifacts: self.artifacts,
            ..Bump::left(file, &self.formula, String::new())
        }
    }

    /// Writes it, in the file of the old version or beside it.
    fn write(&self, file: &Path) -> Result<Bump, Error> {
        let package = &self.formula.package;
        let to = written_in(file, &package.name, &self.from, &package.version);
        put(&to, &self.text, Some(file)).map_err(|source| Error::Io {
            action: "write",
            path: to.display().to_string(),
            source,
        })?;
        // The registry has the old version no longer: what advised it in place of a
        // withdrawn one could not be signed.
        let real = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
        let registry = real.parent().and_then(crate::check::registry_above);
        let mut note = None;
        if let Some(registry) = registry.filter(|_| to == file) {
            let (name, new) = (&package.name, &package.version);
            let advised = ferro_registry::withdrawn::follow(&registry, name, &self.from, new)
                .map_err(|problem| crate::withdrawn::failed(&registry, problem))?;
            if !advised.is_empty() {
                note = Some(format!(
                    "{} advised {}: {new} now",
                    advised.join(", "),
                    self.from
                ));
            }
        }
        Ok(Bump {
            note,
            written: (to != file).then(|| to.display().to_string()),
            ..self.bump(file)
        })
    }
}

impl Bump {
    /// The formula in `file`, left as it is, and why.
    fn left(file: &Path, formula: &Formula, reason: String) -> Bump {
        Bump {
            file: file.display().to_string(),
            name: formula.package.name.clone(),
            from: formula.package.version.clone(),
            to: None,
            status: "skipped",
            reason: Some(reason),
            artifacts: 0,
            written: None,
            note: None,
        }
    }

    fn error(file: &Path, formula: Option<&Formula>, error: &Error) -> Bump {
        let package = formula.map(|formula| &formula.package);
        Bump {
            file: file.display().to_string(),
            name: package.map_or_else(String::new, |p| p.name.clone()),
            from: package.map_or_else(String::new, |p| p.version.clone()),
            to: None,
            status: "error",
            reason: Some(error.to_string()),
            artifacts: 0,
            written: None,
            note: None,
        }
    }
}

/// Why `artifact` is not what `binary` says: it cannot be extracted into `directory`, a
/// command is missing, or is made for another system or processor.
pub(crate) fn unfit(
    formula: &Formula,
    binary: &ferro_model::Binary,
    artifact: &Path,
    directory: &Path,
) -> Option<String> {
    let format = binary.format()?;
    let mut twins = ferro_platform::Twins::none();
    let placed =
        ferro_installer::place_artifact(formula, binary, format, artifact, directory, &mut twins);
    if let Err(error) = placed {
        return Some(error.to_string());
    }
    formula.install.bin.iter().find_map(|bin| {
        let program = directory.join(bin);
        if !program.is_file() {
            return Some(format!("it does not hold `{bin}`"));
        }
        let built_for = binary_platform(&program)?;
        (!built_for.runs_on(binary.os, binary.arch))
            .then(|| format!("`{bin}` is made for {}", built_for.describe()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_names_a_version() {
        assert_eq!(tag_version("v1.2.3").as_deref(), Some("1.2.3"));
        assert_eq!(tag_version("jq-1.8.1").as_deref(), Some("1.8.1"));
        assert_eq!(tag_version("bun-v1.3.0").as_deref(), Some("1.3.0"));
        assert_eq!(
            tag_version("@biomejs/biome@2.3.1").as_deref(),
            Some("2.3.1")
        );
        assert_eq!(tag_version("16.0.0").as_deref(), Some("16.0.0"));
        assert_eq!(
            tag_version("yt-dlp-2026.07.04").as_deref(),
            Some("2026.07.04"),
            "as it is written, zeros included"
        );
        assert_eq!(tag_version("v3.8a").as_deref(), Some("3.8a"));
        assert_eq!(tag_version("kustomize/v5.8.3").as_deref(), Some("5.8.3"));
        assert_eq!(tag_version("latest"), None);
        assert_eq!(tag_version("v1.2.3.4.5"), None);
    }

    #[test]
    fn each_vendor_says_its_latest_version_its_own_way() {
        let files = r#"["linux-arm64","linux-x64","osx-arm64-tar","osx-x64-tar"]"#;
        let node = format!(
            r#"[{{"version":"v27.0.0-alpha.0.4.0","files":["linux-x64"],"lts":false}},
                {{"version":"v28.1.0","files":["linux-arm64","linux-x64","osx-arm64-tar"],"lts":"New"}},
                {{"version":"v27.2.0","files":{files},"lts":false}},
                {{"version":"v26.9.0","files":{files},"lts":"Lithium"}},
                {{"version":"v26.15.1","files":{files},"lts":"Lithium"}}]"#
        );
        assert_eq!(node_version(&node).as_deref(), Some("26.15.1"));
        let go = r#"[{"version":"go1.28rc1","stable":false},{"version":"go1.27.5","stable":true},{"version":"go1.26.9","stable":true}]"#;
        assert_eq!(go_version(go).as_deref(), Some("1.27.5"));
        assert_eq!(written_version("v1.38.0\n").as_deref(), Some("1.38.0"));
        let docker = r#"<a href="docker-29.9.3.tgz">docker-29.9.3.tgz</a>
            <a href="docker-29.10.2.tgz">docker-29.10.2.tgz</a>
            <a href="docker-30.0.0-rc.1.tgz">docker-30.0.0-rc.1.tgz</a>
            <a href="docker-rootless-extras-31.0.0.tgz">docker-rootless-extras-31.0.0.tgz</a>"#;
        assert_eq!(docker_version(docker).as_deref(), Some("29.10.2"));
        // An error page is not a version, nor a day.
        for vendor in &VENDORS {
            assert_eq!((vendor.read)("<html>Not found</html>"), None);
            assert_eq!((vendor.read)(""), None);
            if let Day::Page(day) | Day::Listing(day) = vendor.day {
                assert_eq!(day("<html>Not found</html>", "1.0.0"), None);
            }
        }
        assert_eq!(written_version("v1.39.0-alpha.0"), None);
    }

    #[test]
    fn releases_are_followed_on_github_and_gitlab() {
        assert_eq!(
            latest_release("https://gitlab.com/gitlab-org/cli").as_deref(),
            Some("https://gitlab.com/gitlab-org/cli/-/releases/permalink/latest")
        );
        assert_eq!(
            latest_release("https://github.com/a/b").as_deref(),
            Some("https://github.com/a/b/releases/latest")
        );
        assert_eq!(latest_release("https://gitlab.com/a"), None);
        assert_eq!(latest_release("https://example.org/a/b"), None);
        for (page, tag) in [
            (
                "https://github.com/a/b/releases/tag/kustomize%2Fv5.8.3?x",
                "kustomize/v5.8.3",
            ),
            (
                "https://gitlab.com/gitlab-org/cli/-/releases/v1.141.0",
                "v1.141.0",
            ),
        ] {
            assert_eq!(release_tag(page).as_deref(), Some(tag));
        }
        assert_eq!(release_tag("https://github.com/a/b/releases"), None);
    }

    #[test]
    fn a_file_named_after_its_version_stays() {
        let to = |file: &str, name: &str, old: &str, new: &str| {
            let to = written_in(&Path::new("formulas/x").join(file), name, old, new);
            to.file_name().unwrap().to_str().unwrap().to_owned()
        };
        assert_eq!(
            to("tool-1.4.0.toml", "tool", "1.4.0", "1.5.0"),
            "tool-1.5.0.toml"
        );
        assert_eq!(to("1.4.0.toml", "tool", "1.4.0", "1.5.0"), "1.5.0.toml");
        assert_eq!(to("tool-v2-lts.toml", "tool", "2", "3"), "tool-v3-lts.toml");
        assert_eq!(to("h2-2.toml", "h2", "2", "3"), "h2-3.toml");
        // Another version, a name that ends like one, a file for all versions.
        for (file, name, old) in [
            ("tool.toml", "tool", "1.4.0"),
            ("h2.toml", "h2", "2"),
            ("tool-1.4.0.toml", "tool", "1.4"),
            ("tool-11.4.toml", "tool", "1.4"),
        ] {
            assert_eq!(to(file, name, old, "9.0"), file);
        }
    }

    #[test]
    fn a_github_repository_has_an_owner_and_a_name() {
        assert_eq!(
            github_repository("https://github.com/BurntSushi/ripgrep").as_deref(),
            Some("BurntSushi/ripgrep")
        );
        assert_eq!(
            github_repository("https://github.com/a/b.git/").as_deref(),
            Some("a/b")
        );
        assert_eq!(github_repository("https://gitlab.com/a/b"), None);
        assert_eq!(github_repository("https://github.com/a"), None);
        assert_eq!(
            percent_decode("%40biomejs%2Fbiome%402.3.1"),
            "@biomejs/biome@2.3.1"
        );
        for text in ["%a\u{20ac}", "100%", "%4"] {
            assert_eq!(percent_decode(text), text);
        }
    }
}
