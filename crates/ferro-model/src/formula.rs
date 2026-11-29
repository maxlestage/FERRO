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
}
