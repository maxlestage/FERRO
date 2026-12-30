//! FFM, the Ferro Formula Manifest: how a package is described, in TOML.
//!
//! These types are what the file says, as written. `ferro-formula` reads them and
//! checks that they make sense before anything is installed.

use serde::{Deserialize, Serialize};

use crate::{Arch, Os, Platform};

/// The version of the format these types describe.
pub const FORMULA_SCHEMA: u32 = 1;

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Formula {
    pub schema: u32,
    pub package: PackageMeta,
    pub platform: PlatformSupport,
    #[serde(default, skip_serializing_if = "Dependencies::is_empty")]
    pub dependencies: Dependencies,
    /// Where the sources are, to build the package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    /// Precompiled artifacts, one per platform.
    #[serde(default, rename = "binary", skip_serializing_if = "Vec::is_empty")]
    pub binaries: Vec<Binary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<Build>,
    pub install: Install,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<Test>,
    /// A program meant to run in the background (`ferro services`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<Service>,
}

/// How a package runs as a service, started by the service manager of the system
/// (systemd for the user on Linux, launchd on macOS).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    /// The command: a command of `install.bin`, then its arguments.
    pub command: Vec<String>,
    /// When it is started again: `on-failure` (the default), `always` or `never`.
    #[serde(default = "Service::default_restart")]
    pub restart: String,
    /// Environment variables it runs with.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub environment: std::collections::BTreeMap<String, String>,
}

impl Service {
    pub const RESTARTS: [&'static str; 3] = ["on-failure", "always", "never"];

    fn default_restart() -> String {
        "on-failure".to_owned()
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageMeta {
    pub name: String,
    pub version: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// The repository of its sources (`https://github.com/owner/project`): where
    /// its artifacts are expected to come from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintainer: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformSupport {
    pub os: Vec<Os>,
    pub arch: Vec<Arch>,
}

impl PlatformSupport {
    pub fn supports(&self, platform: Platform) -> bool {
        self.os.contains(&platform.os) && self.arch.contains(&platform.arch)
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dependencies {
    /// Packages needed to run this one.
    #[serde(default)]
    pub packages: Vec<String>,
}

impl Dependencies {
    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Archive,
    Git,
    Binary,
    Cargo,
    Local,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    #[serde(rename = "type")]
    pub kind: SourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Where the build attestation of its archive is published, when FERRO cannot
    /// find it on its own (see `Binary::attestation`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attestation: Option<String>,
}

/// How an artifact is packed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum ArchiveFormat {
    #[serde(rename = "tar.gz")]
    TarGz,
    #[serde(rename = "tar.xz")]
    TarXz,
    #[serde(rename = "zip")]
    Zip,
    /// Not an archive: the file is the executable itself.
    #[serde(rename = "binary")]
    Binary,
}

impl ArchiveFormat {
    /// The format an address ends with, when it says so.
    pub fn from_url(url: &str) -> Option<ArchiveFormat> {
        let path = url
            .split(['?', '#'])
            .next()
            .unwrap_or(url)
            .to_ascii_lowercase();
        // A package of crates.io (`.crate`) is a tar.gz.
        if path.ends_with(".tar.gz") || path.ends_with(".tgz") || path.ends_with(".crate") {
            Some(ArchiveFormat::TarGz)
        } else if path.ends_with(".tar.xz") || path.ends_with(".txz") {
            Some(ArchiveFormat::TarXz)
        } else if path.ends_with(".zip") {
            Some(ArchiveFormat::Zip)
        } else {
            None
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ArchiveFormat::TarGz => "tar.gz",
            ArchiveFormat::TarXz => "tar.xz",
            ArchiveFormat::Zip => "zip",
            ArchiveFormat::Binary => "binary",
        }
    }
}

/// A precompiled artifact for one platform.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binary {
    pub os: Os,
    pub arch: Arch,
    pub url: String,
    pub sha256: String,
    /// Leading directories of the archive to leave out (like `tar --strip-components`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub strip_components: u32,
    /// Needed when the address does not end with it (`binary` for a bare executable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<ArchiveFormat>,
    /// Where its build attestation is published (a Sigstore bundle, such as a
    /// `.sigstore.json` file of the release), when FERRO cannot find it on its own:
    /// it looks on GitHub, npm and PyPI by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attestation: Option<String>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Binary {
    pub fn platform(&self) -> Platform {
        Platform::new(self.os, self.arch)
    }

    /// The declared format, or the one of the address.
    pub fn format(&self) -> Option<ArchiveFormat> {
        self.format.or_else(|| ArchiveFormat::from_url(&self.url))
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Build {
    pub system: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Install {
    /// What a build produces (used with `[build]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<String>,
    /// The executables to put on the PATH: paths inside the package; the command is
    /// the file name.
    pub bin: Vec<String>,
    /// Small texts put beside what the artifact holds, and never in its place.
    #[serde(default, rename = "file", skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<TextFile>,
}

/// A text that a formula adds to its package, such as the one that tells pip to leave a Python
/// as it is.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextFile {
    /// Where, inside the package.
    pub path: String,
    pub text: String,
}

/// What is shown of a [`TextFile`]: it is not its vendor's, and no attestation is about it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct AddedText {
    pub path: String,
    pub bytes: usize,
}

impl std::fmt::Display for AddedText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "`{}` ({} bytes)", self.path, self.bytes)
    }
}

/// `lib/NOTE` (12 bytes) and the others, on one line.
pub fn listed(texts: &[AddedText]) -> String {
    let texts: Vec<String> = texts.iter().map(ToString::to_string).collect();
    texts.join(", ")
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Test {
    pub commands: Vec<String>,
}

impl Formula {
    /// The artifact for `platform`, when the formula has one.
    pub fn binary_for(&self, platform: Platform) -> Option<&Binary> {
        self.binaries.iter().find(|b| b.platform() == platform)
    }

    /// The files it writes itself in its package.
    pub fn added_texts(&self) -> Vec<AddedText> {
        let files = self.install.files.iter();
        files
            .map(|file| AddedText {
                path: file.path.clone(),
                bytes: file.text.len(),
            })
            .collect()
    }
}

/// Where an artifact comes from, compared with the repository its formula declares.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case", tag = "from", content = "name")]
pub enum Origin {
    /// From the repository itself (its releases, its archives).
    Repository,
    /// From a package registry where the project publishes its sources
    /// (`crates.io`, `PyPI`, `npm`).
    Registry(String),
    /// Compiled from its source by the CI of FERRO: its project publishes none.
    Made,
    /// From another host than the declared repository (or none is declared).
    Elsewhere(String),
}

/// Where the packages that the CI of FERRO compiles are published. What it signs with each
/// is beside it, under the same name and `.sigstore.json`.
pub const MADE_AT: &str = "https://maxlestage.github.io/FERRO/dl/made/";

impl Origin {
    /// Whether it comes from where the formula says the project lives.
    pub fn is_declared(&self) -> bool {
        matches!(self, Origin::Repository | Origin::Registry(_))
    }
}

impl std::fmt::Display for Origin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Origin::Repository => f.write_str("its repository"),
            Origin::Registry(name) => write!(f, "{name}"),
            Origin::Made => f.write_str("the CI of FERRO, which compiled it from its source"),
            Origin::Elsewhere(host) => write!(f, "{host}, not its repository"),
        }
    }
}

/// The host (lowercase) and the path of an HTTPS address.
fn host_and_path(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host
        .rsplit('@')
        .next()?
        .split(':')
        .next()?
        .to_ascii_lowercase();
    let path = path.split(['?', '#']).next().unwrap_or("");
    Some((host, format!("/{path}")))
}

/// Whether what is asked for is not under the directories that the path starts with: `..`,
/// written as it is or not, is followed before anything is asked.
fn climbs(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let path = path.replace("%2e", ".").replace("%2f", "/");
    path.contains(['\\']) || path.contains("%5c") || path.split('/').any(|part| part == "..")
}

/// Where the artifact at `url` comes from, for a formula whose repository is
/// `repository`.
pub fn origin(url: &str, repository: Option<&str>) -> Origin {
    let Some((host, path)) = host_and_path(url) else {
        return Origin::Elsewhere(url.to_owned());
    };
    if climbs(&path) {
        return Origin::Elsewhere(host);
    }
    if url.starts_with(MADE_AT) {
        return Origin::Made;
    }
    if let Some((repo_host, repo_path)) = repository.and_then(host_and_path) {
        let repo_path = repo_path.trim_end_matches('/').trim_end_matches(".git");
        if host == repo_host && repo_path.len() > 1 && path.starts_with(&format!("{repo_path}/")) {
            return Origin::Repository;
        }
    }
    let registry = match host.as_str() {
        "static.crates.io" if path.starts_with("/crates/") => Some("crates.io"),
        "crates.io" if path.starts_with("/api/v1/crates/") => Some("crates.io"),
        "files.pythonhosted.org" => Some("PyPI"),
        "registry.npmjs.org" => Some("npm"),
        _ => None,
    };
    match registry {
        Some(name) => Origin::Registry(name.to_owned()),
        None => Origin::Elsewhere(host),
    }
}

#[cfg(test)]
mod origin_tests {
    use super::*;

    #[test]
    fn artifacts_are_from_the_repository_a_registry_or_elsewhere() {
        let rg = Some("https://github.com/BurntSushi/ripgrep");
        let release = "https://github.com/BurntSushi/ripgrep/releases/download/15.1.0/rg.tar.gz";
        assert_eq!(origin(release, rg), Origin::Repository);
        assert_eq!(
            origin(release, Some("https://github.com/BurntSushi/ripgrep.git/")),
            Origin::Repository
        );
        // Another project of the same host, or a name that only starts the same.
        assert_eq!(
            origin(
                "https://github.com/evil/ripgrep/releases/download/x/rg.tar.gz",
                rg
            ),
            Origin::Elsewhere("github.com".to_owned())
        );
        assert_eq!(
            origin("https://github.com/BurntSushi/ripgrep-evil/x.tar.gz", rg),
            Origin::Elsewhere("github.com".to_owned())
        );
        assert_eq!(
            origin("https://GitHub.com/BurntSushi/ripgrep/archive/x.tar.gz", rg),
            Origin::Repository
        );
        let made = origin(&format!("{MADE_AT}rg-15.1.0-linux-x86_64.tar.gz"), rg);
        assert_eq!(made, Origin::Made);
        assert!(!made.is_declared());
        let beside = "https://maxlestage.github.io/FERRO/dl/rg.tar.gz";
        assert!(matches!(origin(beside, rg), Origin::Elsewhere(_)));
        // No repository declared: never from it.
        assert_eq!(
            origin(release, None),
            Origin::Elsewhere("github.com".to_owned())
        );
        assert_eq!(
            origin("https://github.com/x.tar.gz", Some("https://github.com/")),
            Origin::Elsewhere("github.com".to_owned())
        );
        let crate_url = "https://static.crates.io/crates/tokei/tokei-15.0.0.crate";
        assert_eq!(
            origin(crate_url, None),
            Origin::Registry("crates.io".to_owned())
        );
        assert!(origin(crate_url, None).is_declared());
        let go = origin(
            "https://go.dev/dl/go1.27.4.linux-amd64.tar.gz",
            Some("https://go.googlesource.com/go"),
        );
        assert_eq!(go, Origin::Elsewhere("go.dev".to_owned()));
        assert_eq!(go.to_string(), "go.dev, not its repository");
        assert!(!go.is_declared());
        assert_eq!(Origin::Repository.to_string(), "its repository");
    }
}
