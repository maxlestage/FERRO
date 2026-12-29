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

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use ferro_cache::ArtifactCache;
use ferro_model::{Formula, Version, parse_version, written_version};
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
    /// Reads it there, for the package of this name.
    pub(crate) read: fn(&str, &str) -> Option<String>,
    /// Where the day of a version is.
    pub(crate) day: Day,
    /// An address or a path of a formula, brought from one version to another.
    pub(crate) moved: fn(&str, &str, &str) -> String,
    /// Where it says until when it follows each of its lines, for a package that is one.
    pub(crate) ended: Option<Ended>,
    /// Which versions these are, when there may be newer ones.
    pub(crate) which: Option<&'static str>,
    /// Where it says the digests of its files, when that is known here.
    pub(crate) sums: Option<Sums>,
}

/// The digests that a vendor publishes beside its files: what is downloaded has to have them.
pub(crate) struct Sums {
    /// The address of those of a file, by its own.
    pub(crate) page: fn(&str) -> Option<String>,
    /// Reads the one of a file there, by its address: a SHA-256, or a SHA-512.
    pub(crate) read: fn(&str, &str) -> Option<String>,
}

impl Vendor {
    /// The site its artifacts are on.
    pub(crate) fn host(&self) -> &'static str {
        let address = self.artifacts.trim_start_matches("https://");
        address.split('/').next().unwrap_or(address)
    }
}

/// The lines that a vendor follows no longer.
pub(crate) struct Ended {
    pub(crate) page: &'static str,
    /// Since when that of a version is one: `(page, version)`.
    pub(crate) since: fn(&str, &str) -> Option<String>,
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

static VENDORS: [Vendor; 9] = [
    Vendor {
        artifacts: "https://nodejs.org/dist/",
        versions: "https://nodejs.org/dist/index.json",
        read: |page, _| node_version(page),
        day: Day::Page(node_day),
        moved: plainly_moved,
        ended: None,
        which: Some("with long-term support"),
        sums: None,
    },
    Vendor {
        artifacts: "https://go.dev/dl/",
        versions: "https://go.dev/dl/?mode=json",
        read: |page, _| go_version(page),
        day: Day::File,
        moved: plainly_moved,
        ended: None,
        which: None,
        sums: None,
    },
    Vendor {
        artifacts: "https://dl.k8s.io/release/",
        versions: "https://dl.k8s.io/release/stable.txt",
        read: |page, _| plain_version(page),
        day: Day::File,
        moved: plainly_moved,
        ended: None,
        which: None,
        sums: None,
    },
    Vendor {
        artifacts: "https://get.helm.sh/",
        versions: "https://get.helm.sh/helm-latest-version",
        read: |page, _| plain_version(page),
        day: Day::File,
        moved: plainly_moved,
        ended: None,
        which: None,
        sums: None,
    },
    // One directory for each platform, all filled together.
    Vendor {
        artifacts: "https://download.docker.com/",
        versions: "https://download.docker.com/linux/static/stable/x86_64/",
        read: |page, _| docker_version(page),
        day: Day::Listing(docker_day),
        moved: plainly_moved,
        ended: None,
        which: None,
        sums: None,
    },
    // Every version of Python is built again, and published again, under each of its tags.
    Vendor {
        artifacts: "https://github.com/astral-sh/python-build-standalone/releases/download/",
        versions: "https://github.com/astral-sh/python-build-standalone/releases/latest/download/SHA256SUMS",
        read: python_version,
        day: Day::Page(python_day),
        moved: python_moved,
        ended: Some(Ended {
            page: "https://peps.python.org/api/release-cycle.json",
            since: python_ended,
        }),
        which: None,
        sums: Some(Sums {
            page: |url| Some(format!("{}/SHA256SUMS", url.rsplit_once('/')?.0)),
            read: listed_sum,
        }),
    },
    // Those of macOS on Intel: the versions that have it have the others, and JDK 27 has not.
    Vendor {
        artifacts: "https://github.com/adoptium/temurin",
        versions: "https://api.adoptium.net/v3/info/release_names?release_type=ga&vendor=eclipse&image_type=jdk&lts=true&os=mac&architecture=x64&page_size=20",
        read: jdk_version,
        day: Day::File,
        moved: jdk_moved,
        ended: None,
        which: Some("with long-term support"),
        sums: Some(Sums {
            page: |url| Some(format!("{url}.sha256.txt")),
            read: listed_sum,
        }),
    },
    Vendor {
        artifacts: "https://static.rust-lang.org/rustup/archive/",
        versions: "https://static.rust-lang.org/rustup/release-stable.toml",
        read: |page, _| rustup_version(page),
        day: Day::File,
        moved: plainly_moved,
        ended: None,
        which: None,
        sums: Some(Sums {
            page: |url| Some(format!("{url}.sha256")),
            read: listed_sum,
        }),
    },
    Vendor {
        artifacts: "https://builds.dotnet.microsoft.com/dotnet/Sdk/",
        versions: "https://builds.dotnet.microsoft.com/dotnet/release-metadata/releases-index.json",
        read: dotnet_version,
        day: Day::Page(dotnet_day),
        moved: plainly_moved,
        ended: None,
        which: Some("with long-term support"),
        sums: Some(Sums {
            page: dotnet_sums,
            read: dotnet_sum,
        }),
    },
];

/// The digest of the file of this address in a list of `digest  name`, as `sha256sum` writes
/// it.
fn listed_sum(page: &str, url: &str) -> Option<String> {
    let file = url.rsplit('/').next()?;
    let mut lines = page
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace));
    let (digest, _) = lines.find(|(_, name)| {
        let name = name.trim().trim_start_matches('*');
        name.rsplit('/').next() == Some(file)
    })?;
    Some(digest.to_ascii_lowercase())
}

/// Where the digests of a line of .NET are, for `…/Sdk/10.0.405/dotnet-sdk-10.0.405-….tar.gz`.
fn dotnet_sums(url: &str) -> Option<String> {
    let (_, version) = url.split_once("/dotnet/Sdk/")?;
    let mut numbers = version.split('.');
    let (major, minor) = (numbers.next()?, numbers.next()?);
    Some(format!(
        "https://builds.dotnet.microsoft.com/dotnet/release-metadata/{major}.{minor}/releases.json"
    ))
}

fn dotnet_sum(page: &str, url: &str) -> Option<String> {
    let page: serde_json::Value = serde_json::from_str(page).ok()?;
    let releases = page["releases"].as_array()?.iter();
    let sdks = releases
        .filter_map(|release| release["sdks"].as_array())
        .flatten();
    let mut files = sdks.filter_map(|sdk| sdk["files"].as_array()).flatten();
    let file = files.find(|file| file["url"] == url)?;
    Some(file["hash"].as_str()?.to_ascii_lowercase())
}

/// A page that is a tag and nothing else (`v1.38.0`).
fn plain_version(page: &str) -> Option<String> {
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
        .filter_map(|release| plain_version(release["version"].as_str()?))
        .max_by_key(|version| parse_version(version).ok())
}

/// The day of a version, in the same list.
fn node_day(page: &str, version: &str) -> Option<String> {
    let releases: Vec<serde_json::Value> = serde_json::from_str(page).ok()?;
    let named = format!("v{version}");
    let release = releases.iter().find(|r| r["version"] == named.as_str())?;
    Some(release["date"].as_str()?.to_owned())
}

/// An address where the version is written as it is.
fn plainly_moved(text: &str, old: &str, new: &str) -> String {
    text.replace(old, new)
}

/// Whether a package follows the line of `version`: one whose name ends with a number follows
/// that one and no other (`python3.13`, `openjdk21`).
fn follows(name: &str, version: &str) -> bool {
    let own = name.trim_start_matches(|c: char| !c.is_ascii_digit());
    if own.is_empty() || !own.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return true;
    }
    let own = own.replace('.', "");
    parse_version(version).is_ok_and(|version| {
        own == version.major.to_string() || own == format!("{}{}", version.major, version.minor)
    })
}

/// The line of a version of Python: `3.15` of `3.15.3+20261215`.
fn python_line(version: &str) -> Option<String> {
    let version = parse_version(version).ok()?;
    Some(format!("{}.{}", version.major, version.minor))
}

/// The newest version of Python that has a file for each of the four platforms, with the day
/// it was built, which tells apart two builds of one version: `3.15.3+20261215`. `python3.12`
/// is that line and no other.
fn python_version(page: &str, name: &str) -> Option<String> {
    let mut files: HashMap<&str, HashSet<&str>> = HashMap::new();
    for file in page
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
    {
        let file = file.strip_prefix("cpython-");
        let file = file.and_then(|f| f.strip_suffix("-install_only_stripped.tar.gz"));
        if let Some((version, platform)) = file.and_then(|file| file.split_once('-')) {
            files.entry(version).or_default().insert(platform);
        }
    }
    let platforms = [
        "aarch64-apple-darwin",
        "x86_64-apple-darwin",
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
    ];
    files
        .into_iter()
        .filter(|(_, has)| platforms.iter().all(|platform| has.contains(platform)))
        .map(|(version, _)| version)
        // An alpha is written `3.16.0a3`.
        .filter(|version| {
            let (number, _) = version.split_once('+').unwrap_or((version, ""));
            number.chars().all(|c| c.is_ascii_digit() || c == '.')
        })
        .filter(|version| follows(name, version))
        .filter(|version| parse_version(version).is_ok())
        .max_by_key(|version| parse_version(version).ok())
        .map(str::to_owned)
}

/// The day of `3.15.3+20261215`.
fn python_day(page: &str, version: &str) -> Option<String> {
    let (_, day) = version.split_once('+').filter(|_| page.contains(version))?;
    Some(format!(
        "{}-{}-{}",
        day.get(..4)?,
        day.get(4..6)?,
        day.get(6..)?
    ))
}

/// The tag of its files is the day they were built, and the directory of its modules has the
/// name of its line.
fn python_moved(text: &str, old: &str, new: &str) -> String {
    let mut moved = text.replace(old, new);
    if let (Some((_, old)), Some((_, new))) = (old.split_once('+'), new.split_once('+')) {
        moved = moved.replace(&format!("/{old}/"), &format!("/{new}/"));
    }
    if let (Some(old), Some(new)) = (python_line(old), python_line(new)) {
        moved = moved.replace(&format!("/python{old}/"), &format!("/python{new}/"));
    }
    moved
}

/// Since when the line of `version` gets nothing more, not even for its security.
fn python_ended(page: &str, version: &str) -> Option<String> {
    let lines: serde_json::Value = serde_json::from_str(page).ok()?;
    let line = &lines[python_line(version)?.as_str()];
    let ended = line["status"] == "end-of-life";
    let since = line["end_of_life"].as_str().filter(|_| ended)?;
    Some(printable(since, 20))
}

/// The newest of the JDKs with long-term support: `jdk-25.0.5.1+2`.
fn jdk_version(page: &str, name: &str) -> Option<String> {
    let page: serde_json::Value = serde_json::from_str(page).ok()?;
    let names = page["releases"].as_array()?.iter();
    names
        .filter_map(|name| name.as_str()?.strip_prefix("jdk-"))
        .filter(|version| follows(name, version))
        .filter(|version| parse_version(version).is_ok_and(|v| v.pre.is_empty()))
        .max_by_key(|version| parse_version(version).ok())
        .map(str::to_owned)
}

/// `25.0.5.1+2` is `jdk-25.0.5.1%2B2` in the address of its release, `25.0.5.1_2` in the name
/// of its files, and 25 in that of its repository.
fn jdk_moved(text: &str, old: &str, new: &str) -> String {
    let mut moved = text.replace(old, new);
    for plus in ["%2B", "_"] {
        moved = moved.replace(&old.replace('+', plus), &new.replace('+', plus));
    }
    let major = |version: &str| version.split(['.', '+']).next().unwrap_or("").to_owned();
    let (old, new) = (major(old), major(new));
    moved
        .replace(
            &format!("/temurin{old}-binaries"),
            &format!("/temurin{new}-binaries"),
        )
        .replace(&format!("/OpenJDK{old}U-"), &format!("/OpenJDK{new}U-"))
}

/// `version = '1.29.4'`.
fn rustup_version(page: &str) -> Option<String> {
    let page: toml::Table = toml::from_str(page).ok()?;
    let version = page.get("version")?.as_str()?;
    let stable = parse_version(version).is_ok_and(|v| v.pre.is_empty());
    stable.then(|| version.to_owned())
}

/// The newest line of .NET with long-term support that is out and still followed.
fn dotnet_line(page: &str, follows: impl Fn(&str) -> bool) -> Option<serde_json::Value> {
    let page: serde_json::Value = serde_json::from_str(page).ok()?;
    let lines = page["releases-index"].as_array()?.iter();
    let sdk = |line: &serde_json::Value| parse_version(line["latest-sdk"].as_str()?).ok();
    lines
        .filter(|line| line["release-type"] == "lts")
        .filter(|line| line["support-phase"] == "active" || line["support-phase"] == "maintenance")
        .filter(|line| sdk(line).is_some_and(|version| version.pre.is_empty()))
        .filter(|line| line["latest-sdk"].as_str().is_some_and(&follows))
        .max_by_key(|line| sdk(line))
        .cloned()
}

fn dotnet_version(page: &str, name: &str) -> Option<String> {
    let line = dotnet_line(page, |version| follows(name, version))?;
    Some(line["latest-sdk"].as_str()?.to_owned())
}

fn dotnet_day(page: &str, version: &str) -> Option<String> {
    let line = dotnet_line(page, |latest| latest == version)?;
    Some(line["latest-release-date"].as_str()?.to_owned())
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

/// Why the file downloaded from `url` is not the one its vendor speaks of. `pages`: those
/// already read, by their address; `read` has another one.
fn unlike_its_vendor_s(
    sums: &Sums,
    url: &str,
    (file, sha256): (&Path, &str),
    pages: &mut HashMap<String, String>,
    read: impl FnOnce(&str) -> Result<String, String>,
) -> Option<String> {
    let Some(address) = (sums.page)(url) else {
        return Some("where its vendor says its digest is not known".to_owned());
    };
    if !pages.contains_key(&address) {
        match read(&address) {
            Ok(page) => pages.insert(address.clone(), page),
            Err(error) => return Some(format!("its digest could not be had: {error}")),
        };
    }
    let Some(published) = (sums.read)(&pages[&address], url) else {
        return Some(format!("{address} does not have its digest"));
    };
    let own = match published.len() {
        128 => match ferro_security::sha512_of(file) {
            Ok(digest) => digest,
            Err(error) => return Some(error.to_string()),
        },
        _ => sha256.to_owned(),
    };
    (own != published)
        .then(|| format!("its digest is {own}, and its vendor says {published} ({address})"))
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
            let version = written_version(version);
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
        let made = |url: &str| url.starts_with(ferro_model::MADE_AT);
        if formula.binaries.iter().any(|binary| made(&binary.url)) {
            return skipped(format!(
                "{new} is there: the CI of FERRO compiles it first (scripts/made.sh)"
            ));
        }

        // The formula rewritten: its version, then each artifact and its SHA-256.
        let downloader = self.downloader()?;
        let mut artifacts: HashMap<String, (PathBuf, String)> = HashMap::new();
        let mut sums: HashMap<String, String> = HashMap::new();
        let mut lines: Vec<String> = Vec::new();
        let vendor = vendor_of(&formula);
        let moved_by = vendor.map_or(plainly_moved as fn(&str, &str, &str) -> _, |v| v.moved);
        let moved = |text: &str| moved_by(text, &old, &new);
        let (mut in_package, mut in_file) = (false, false);
        let mut pending: Option<String> = None;
        // The quotes that end the text of several lines this one is in.
        let mut quotes: Option<&str> = None;
        for line in text.lines() {
            let trimmed = line.trim();
            // What it holds is not of the formula: it can look like it.
            if let Some(end) = quotes {
                quotes = quotes.filter(|_| !line.contains(end));
                lines.push(line.to_owned());
                continue;
            }
            let value = trimmed
                .split_once('=')
                .map_or("", |(_, value)| value.trim_start());
            quotes = ["\"\"\"", "'''"]
                .into_iter()
                .find(|quotes| {
                    value
                        .strip_prefix(quotes)
                        .is_some_and(|v| !v.contains(quotes))
                })
                .filter(|_| !trimmed.starts_with('#'));
            if trimmed.starts_with('[') {
                in_package = trimmed == "[package]";
                in_file = trimmed == "[[install.file]]";
                if let Some(url) = pending.take() {
                    return skipped(format!("{url} has no sha256 line after it"));
                }
            }
            if in_package && string_value(line, "version").is_some() {
                lines.push(line.replacen(&format!("\"{old}\""), &format!("\"{new}\""), 1));
                continue;
            }
            if let Some(url) = string_value(line, "url") {
                let moved = moved(url);
                if !artifacts.contains_key(&moved) {
                    let target = work.0.join(format!("artifact-{}", artifacts.len()));
                    match downloader.download(&at(mirror, &moved), &target, &mut |_, _| {}) {
                        Ok(downloaded) => {
                            let sha256 = downloaded.sha256.to_string();
                            if let Some(published) = vendor.and_then(|v| v.sums.as_ref()) {
                                let page = work.0.join("sums");
                                let problem = unlike_its_vendor_s(
                                    published,
                                    &moved,
                                    (&target, &sha256),
                                    &mut sums,
                                    |address| {
                                        let from = at(mirror, address);
                                        downloader
                                            .download(&from, &page, &mut |_, _| {})
                                            .map_err(|error| error.to_string())?;
                                        std::fs::read_to_string(&page).map_err(|e| e.to_string())
                                    },
                                );
                                if let Some(problem) = problem {
                                    return skipped(format!("{new}: {moved}: {problem}"));
                                }
                            }
                            artifacts.insert(moved.clone(), (target, sha256))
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
                lines.push(line.replace(attestation, &moved(attestation)));
                continue;
            }
            // The repository of a vendor may be that of a line, and the place of a text too.
            // That of any other project stays: with another number, it is another project.
            let key = match (in_package && vendor.is_some(), in_file) {
                (true, _) => "repository",
                (_, true) => "path",
                _ => "",
            };
            if let Some(value) = string_value(line, key).filter(|_| !key.is_empty()) {
                lines.push(line.replace(value, &moved(value)));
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
            let text = String::from_utf8_lossy(&text);
            return Ok((vendor.read)(&text, &formula.package.name)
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
        assert_eq!(plain_version("v1.38.0\n").as_deref(), Some("1.38.0"));
        let docker = r#"<a href="docker-29.9.3.tgz">docker-29.9.3.tgz</a>
            <a href="docker-29.10.2.tgz">docker-29.10.2.tgz</a>
            <a href="docker-30.0.0-rc.1.tgz">docker-30.0.0-rc.1.tgz</a>
            <a href="docker-rootless-extras-31.0.0.tgz">docker-rootless-extras-31.0.0.tgz</a>"#;
        assert_eq!(docker_version(docker).as_deref(), Some("29.10.2"));
        // An error page is not a version, nor a day.
        for vendor in &VENDORS {
            assert_eq!((vendor.read)("<html>Not found</html>", "tool"), None);
            assert_eq!((vendor.read)("", "tool"), None);
            if let Day::Page(day) | Day::Listing(day) = vendor.day {
                assert_eq!(day("<html>Not found</html>", "1.0.0"), None);
            }
        }
        assert_eq!(plain_version("v1.39.0-alpha.0"), None);
    }

    #[test]
    fn a_language_is_followed_line_by_line() {
        let mut sums = String::new();
        for version in ["3.12.16", "3.14.9", "3.14.11", "3.15.3", "3.16.0a3"] {
            for platform in [
                "aarch64-apple-darwin",
                "x86_64-apple-darwin",
                "x86_64-unknown-linux-gnu",
                "aarch64-unknown-linux-gnu",
            ] {
                let file = format!("cpython-{version}+20261215-{platform}");
                sums.push_str(&format!("00  {file}-install_only_stripped.tar.gz\n"));
                sums.push_str(&format!("00  {file}-debug-full.tar.zst\n"));
            }
        }
        // One that is not there for every platform.
        sums.push_str(
            "00  cpython-3.15.4+20261215-x86_64-apple-darwin-install_only_stripped.tar.gz\n",
        );
        let python = |name: &str| python_version(&sums, name);
        assert_eq!(python("python").as_deref(), Some("3.15.3+20261215"));
        assert_eq!(python("python3.14").as_deref(), Some("3.14.11+20261215"));
        assert_eq!(python("python3.12").as_deref(), Some("3.12.16+20261215"));
        assert_eq!(python("python3.1"), None);
        assert_eq!(python("python3.11"), None, "its vendor builds it no longer");
        assert_eq!(
            python_day(&sums, "3.15.3+20261215").as_deref(),
            Some("2026-12-15")
        );

        let jdk = r#"{"releases":["jdk-25.0.5+8","jdk-25.0.5.1+2","jdk-25+36","jdk-21.0.13.1+2","jdk8u492-b09"]}"#;
        assert_eq!(jdk_version(jdk, "openjdk").as_deref(), Some("25.0.5.1+2"));
        assert_eq!(
            jdk_version(jdk, "openjdk21").as_deref(),
            Some("21.0.13.1+2")
        );
        assert_eq!(jdk_version(jdk, "openjdk17"), None);

        let rustup = "schema-version = '1'\nversion = '1.29.4'\n";
        assert_eq!(rustup_version(rustup).as_deref(), Some("1.29.4"));
        assert_eq!(rustup_version("version = '1.30.0-beta.1'\n"), None);

        let line = |channel: &str, sdk: &str, kind: &str, phase: &str| {
            format!(
                r#"{{"channel-version":"{channel}","latest-sdk":"{sdk}","latest-release-date":"2026-12-08","release-type":"{kind}","support-phase":"{phase}"}}"#
            )
        };
        let index = [
            line("12.0", "12.0.100-rc.1", "lts", "go-live"),
            line("11.0", "11.0.101", "sts", "active"),
            line("10.0", "10.0.405", "lts", "active"),
            line("8.0", "8.0.422", "lts", "maintenance"),
            line("6.0", "6.0.428", "lts", "eol"),
        ];
        let index = format!(r#"{{"releases-index":[{}]}}"#, index.join(","));
        assert_eq!(
            dotnet_version(&index, "dotnet").as_deref(),
            Some("10.0.405")
        );
        assert_eq!(
            dotnet_version(&index, "dotnet8").as_deref(),
            Some("8.0.422")
        );
        assert_eq!(dotnet_version(&index, "dotnet6"), None);
        assert_eq!(
            dotnet_day(&index, "10.0.405").as_deref(),
            Some("2026-12-08")
        );
    }

    #[test]
    fn each_vendor_says_the_digests_of_its_files_its_own_way() {
        let sums = |url: &str| {
            let mut vendors = VENDORS.iter();
            let vendor = vendors.find(|vendor| url.starts_with(vendor.artifacts));
            vendor.unwrap().sums.as_ref().unwrap()
        };
        let digest = "760f91b22c3efc9bd1b64ff950598231be82928cc807e30691a0e7a2995a62c0";
        for (url, address, page) in [
            (
                "https://github.com/adoptium/temurin25-binaries/releases/download/jdk-25.0.5.1%2B2/OpenJDK25U-jdk_x64_linux_hotspot_25.0.5.1_2.tar.gz",
                "https://github.com/adoptium/temurin25-binaries/releases/download/jdk-25.0.5.1%2B2/OpenJDK25U-jdk_x64_linux_hotspot_25.0.5.1_2.tar.gz.sha256.txt",
                format!("{digest}  OpenJDK25U-jdk_x64_linux_hotspot_25.0.5.1_2.tar.gz\n"),
            ),
            (
                "https://static.rust-lang.org/rustup/archive/1.29.4/x86_64-apple-darwin/rustup-init",
                "https://static.rust-lang.org/rustup/archive/1.29.4/x86_64-apple-darwin/rustup-init.sha256",
                format!("{digest} *./rustup-init\n"),
            ),
            (
                "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.15.3+20261215-a.tar.gz",
                "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/SHA256SUMS",
                format!(
                    "00  cpython-3.15.3+20261215-b.tar.gz\n{digest}  cpython-3.15.3+20261215-a.tar.gz\n"
                ),
            ),
            (
                "https://builds.dotnet.microsoft.com/dotnet/Sdk/10.0.405/dotnet-sdk-10.0.405-osx-x64.tar.gz",
                "https://builds.dotnet.microsoft.com/dotnet/release-metadata/10.0/releases.json",
                format!(
                    r#"{{"releases": [{{"sdks": [{{"files": [{{"url": "https://builds.dotnet.microsoft.com/dotnet/Sdk/10.0.405/dotnet-sdk-10.0.405-osx-x64.tar.gz", "hash": "{}"}}]}}]}}]}}"#,
                    digest.to_uppercase()
                ),
            ),
        ] {
            let sums = sums(url);
            assert_eq!((sums.page)(url).as_deref(), Some(address));
            assert_eq!((sums.read)(&page, url).as_deref(), Some(digest));
            assert_eq!((sums.read)(&page, &format!("{url}.other")), None);
        }
    }

    #[test]
    fn a_line_that_its_vendor_has_ended_is_known() {
        // As https://peps.python.org/api/release-cycle.json has them.
        let page = r#"{"3.16":{"status":"feature","end_of_life":"2032-10"},
            "3.12":{"status":"security","end_of_life":"2028-10"},
            "3.10":{"status":"end-of-life","end_of_life":"2026-10-01"}}"#;
        let ended = |version: &str| python_ended(page, version);
        assert_eq!(ended("3.10.20+20261215").as_deref(), Some("2026-10-01"));
        assert_eq!(ended("3.12.16+20261215"), None);
        assert_eq!(ended("3.9.1+20261215"), None);
        assert_eq!(python_ended("<html>", "3.10.20+20261215"), None);
    }

    #[test]
    fn an_address_follows_its_version_as_its_vendor_writes_it() {
        let python = |text: &str| python_moved(text, "3.15.3+20261215", "3.16.0+20270112");
        let releases = "https://github.com/astral-sh/python-build-standalone/releases/download";
        assert_eq!(
            python(&format!(
                "{releases}/20261215/cpython-3.15.3+20261215-x.tar.gz"
            )),
            format!("{releases}/20270112/cpython-3.16.0+20270112-x.tar.gz")
        );
        assert_eq!(python("lib/python3.15/NOTE"), "lib/python3.16/NOTE");
        // The same version, built again.
        assert_eq!(
            python_moved(
                "/20261215/cpython-3.15.3+20261215-x",
                "3.15.3+20261215",
                "3.15.3+20270112"
            ),
            "/20270112/cpython-3.15.3+20270112-x"
        );
        let from = "https://github.com/adoptium/temurin25-binaries/releases/download/jdk-25.0.5.1%2B2/OpenJDK25U-jdk_x64_mac_hotspot_25.0.5.1_2.tar.gz";
        assert_eq!(
            jdk_moved(from, "25.0.5.1+2", "29+35"),
            "https://github.com/adoptium/temurin29-binaries/releases/download/jdk-29%2B35/OpenJDK29U-jdk_x64_mac_hotspot_29_35.tar.gz"
        );
        assert_eq!(
            jdk_moved(
                "https://github.com/adoptium/temurin25-binaries",
                "25.0.5.1+2",
                "29+35"
            ),
            "https://github.com/adoptium/temurin29-binaries"
        );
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
