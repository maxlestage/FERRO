//! Package names, versions and what a user asks for (`node@22`, `community/git`).

use std::fmt;

use semver::Version;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    #[error("a package name cannot be empty")]
    Empty,
    #[error("the package name `{0}` is longer than 64 characters")]
    TooLong(String),
    #[error(
        "the package name `{0}` is not valid: use lowercase letters, digits, `+`, `-`, `_` and `.`, starting with a letter or a digit"
    )]
    Invalid(String),
    #[error("`{0}` is not a version: write it like `1.2.3`, `1.2` or `1`")]
    Version(String),
}

/// The name of a package: `ripgrep`, `python`, `c++filt`. Lowercase, so that two
/// names never differ by their case only, and safe to use as a directory name.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PackageName(String);

impl PackageName {
    pub fn new(name: &str) -> Result<Self, NameError> {
        if name.is_empty() {
            return Err(NameError::Empty);
        }
        if name.len() > 64 {
            return Err(NameError::TooLong(name.to_owned()));
        }
        let first_ok = name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        let rest_ok = name.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '-' | '_' | '.')
        });
        if !first_ok || !rest_ok || name.contains("..") {
            return Err(NameError::Invalid(name.to_owned()));
        }
        Ok(PackageName(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PackageName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for PackageName {
    type Error = NameError;

    fn try_from(name: String) -> Result<Self, NameError> {
        PackageName::new(&name)
    }
}

impl From<PackageName> for String {
    fn from(name: PackageName) -> String {
        name.0
    }
}

/// A version, read leniently: `14.1.1`, but also `1.8` (1.8.0) and `22` (22.0.0).
pub fn parse_version(text: &str) -> Result<Version, NameError> {
    let error = || NameError::Version(text.to_owned());
    let text = text.trim();
    if let Ok(version) = Version::parse(text) {
        return Ok(version);
    }
    // Pad the missing components of the numeric part (before any `-pre` or `+build`).
    let split = text.find(['-', '+']).unwrap_or(text.len());
    let (numbers, rest) = text.split_at(split);
    let parts: Vec<&str> = numbers.split('.').collect();
    if parts.is_empty() || parts.len() > 3 || parts.iter().any(|p| p.is_empty()) {
        return Err(error());
    }
    let mut padded = parts.join(".");
    for _ in parts.len()..3 {
        padded.push_str(".0");
    }
    Version::parse(&format!("{padded}{rest}")).map_err(|_| error())
}

/// The version asked for after `@`: `22` is any 22.x.y, `3.13` any 3.13.x, `1.2.3`
/// exactly that one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct VersionSpec {
    pub major: u64,
    pub minor: Option<u64>,
    pub patch: Option<u64>,
}

impl VersionSpec {
    pub fn parse(text: &str) -> Result<Self, NameError> {
        let error = || NameError::Version(text.to_owned());
        let mut parts = text
            .split('.')
            .map(|p| p.parse::<u64>().map_err(|_| error()));
        let major = parts.next().ok_or_else(error)??;
        let minor = parts.next().transpose()?;
        let patch = parts.next().transpose()?;
        if parts.next().is_some() {
            return Err(error());
        }
        Ok(VersionSpec {
            major,
            minor,
            patch,
        })
    }

    pub fn matches(&self, version: &Version) -> bool {
        self.major == version.major
            && self.minor.is_none_or(|m| m == version.minor)
            && self.patch.is_none_or(|p| p == version.patch)
    }
}

impl fmt::Display for VersionSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.major)?;
        if let Some(minor) = self.minor {
            write!(f, ".{minor}")?;
        }
        if let Some(patch) = self.patch {
            write!(f, ".{patch}")?;
        }
        Ok(())
    }
}

/// What a user asks for: `ripgrep`, `node@22`, `community/git@2`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PackageSpec {
    /// The registry to take it from, when the user chose one.
    pub registry: Option<String>,
    pub name: PackageName,
    pub version: Option<VersionSpec>,
}

impl PackageSpec {
    pub fn parse(text: &str) -> Result<Self, NameError> {
        let (registry, rest) = match text.split_once('/') {
            Some((registry, rest)) => (Some(registry), rest),
            None => (None, text),
        };
        let (name, version) = match rest.split_once('@') {
            Some((name, version)) => (name, Some(VersionSpec::parse(version)?)),
            None => (rest, None),
        };
        // A registry is named like a package.
        let registry = registry
            .map(|r| PackageName::new(r).map(|r| r.as_str().to_owned()))
            .transpose()?;
        Ok(PackageSpec {
            registry,
            name: PackageName::new(name)?,
            version,
        })
    }
}

impl fmt::Display for PackageSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(registry) = &self.registry {
            write!(f, "{registry}/")?;
        }
        write!(f, "{}", self.name)?;
        if let Some(version) = &self.version {
            write!(f, "@{version}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_lowercase_and_safe_as_directories() {
        for ok in [
            "git",
            "ripgrep",
            "c++filt",
            "python3.13",
            "7zip",
            "node_exporter",
        ] {
            assert!(PackageName::new(ok).is_ok(), "{ok}");
        }
        for bad in [
            "", "Git", "-x", ".hidden", "a/b", "a b", "..", "a..b", "é", "a@1",
        ] {
            assert!(PackageName::new(bad).is_err(), "{bad}");
        }
        assert!(PackageName::new(&"a".repeat(65)).is_err());
    }

    #[test]
    fn versions_are_read_leniently() {
        assert_eq!(parse_version("14.1.1").unwrap(), Version::new(14, 1, 1));
        assert_eq!(parse_version("1.8").unwrap(), Version::new(1, 8, 0));
        assert_eq!(parse_version("22").unwrap(), Version::new(22, 0, 0));
        assert_eq!(parse_version("1.0-rc1").unwrap().to_string(), "1.0.0-rc1");
        for bad in ["", "v1", "1.2.3.4", "1..2", "latest"] {
            assert!(parse_version(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn specs_select_a_registry_and_a_version() {
        let spec = PackageSpec::parse("community/node@22").unwrap();
        assert_eq!(spec.registry.as_deref(), Some("community"));
        assert_eq!(spec.name.as_str(), "node");
        let version = spec.version.unwrap();
        assert!(version.matches(&Version::new(22, 11, 0)));
        assert!(!version.matches(&Version::new(23, 0, 0)));
        assert_eq!(spec.to_string(), "community/node@22");

        let python = PackageSpec::parse("python@3.13").unwrap().version.unwrap();
        assert!(python.matches(&Version::new(3, 13, 2)));
        assert!(!python.matches(&Version::new(3, 14, 0)));
        assert!(PackageSpec::parse("git").unwrap().version.is_none());
        assert!(PackageSpec::parse("git@new").is_err());
        assert!(PackageSpec::parse("Bad/git").is_err());
    }
}
