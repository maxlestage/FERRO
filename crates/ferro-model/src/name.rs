//! Package names, versions and what a user asks for (`node@22`, `community/git`).

use std::fmt;

use semver::{Version, VersionReq};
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
    #[error(
        "`{0}` is not a dependency: write a name, followed by a version requirement if needed (`openssl`, `openssl >= 3`, `pcre2 >=10, <11`)"
    )]
    Dependency(String),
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

/// A version, read leniently: `14.1.1`, but also `1.8` (1.8.0), `22` (22.0.0),
/// `2026.07.04` (2026.7.4), `3.8a` (3.8.0+a: after 3.8, before 3.8b and 3.8.1) and
/// `25.0.5.1+2` (25.0.5+r.1.2: after 25.0.5+8, before 25.0.5.2 and 25.0.6). It is
/// for comparing: what is shown or downloaded keeps the text as written.
pub fn parse_version(text: &str) -> Result<Version, NameError> {
    let error = || NameError::Version(text.to_owned());
    let text = text.trim();
    if let Ok(version) = Version::parse(text) {
        return Ok(version);
    }
    // Pad the missing components of the numeric part (before any `-pre` or `+build`).
    let split = text.find(['-', '+']).unwrap_or(text.len());
    let (numbers, rest) = text.split_at(split);
    let (numbers, letter) = match final_letter(numbers) {
        Some((numbers, letter)) if rest.is_empty() => (numbers, format!("+{letter}")),
        _ => (numbers, String::new()),
    };
    let mut parts: Vec<&str> = numbers.split('.').map(without_leading_zeros).collect();
    if parts.is_empty() || parts.len() > 4 || parts.iter().any(|p| p.is_empty()) {
        return Err(error());
    }
    if parts.len() == 4 {
        let fourth = parts.pop().unwrap_or_default();
        // A pre-release of 1.2.3.4 would come before 1.2.3; a letter has no place left.
        if fourth.parse::<u64>().is_err() || rest.starts_with('-') || !letter.is_empty() {
            return Err(error());
        }
        if fourth != "0" {
            let build = rest.strip_prefix('+').map(|b| format!(".{b}"));
            let build = build.unwrap_or_default();
            let text = format!("{}+{FOURTH}{fourth}{build}", parts.join("."));
            return Version::parse(&text).map_err(|_| error());
        }
    }
    let mut padded = parts.join(".");
    for _ in parts.len()..3 {
        padded.push_str(".0");
    }
    Version::parse(&format!("{padded}{rest}{letter}")).map_err(|_| error())
}

/// What a fourth number is written after, where `semver` puts what it compares last: after
/// all that has only a build (`25.0.5+8`), as words come after numbers there.
const FOURTH: &str = "r.";

/// What a version has after its three numbers: a letter, or a fourth number and a build.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Rest {
    letter: Option<char>,
    fourth: Option<u64>,
    build: Option<u64>,
}

impl Rest {
    fn of(version: &Version) -> Rest {
        let build = version.build.as_str();
        let mut chars = build.chars();
        if let (Some(letter @ 'a'..='z'), None) = (chars.next(), chars.next()) {
            let letter = Some(letter);
            return Rest {
                letter,
                ..Rest::default()
            };
        }
        let (fourth, build) = match build.strip_prefix(FOURTH) {
            Some(rest) => rest.split_once('.').unwrap_or((rest, "")),
            None => ("", build),
        };
        Rest {
            letter: None,
            fourth: number(fourth),
            build: number(build),
        }
    }
}

/// A number written with digits alone: `parse` takes a sign too.
fn number(text: &str) -> Option<u64> {
    let digits = text.bytes().all(|b| b.is_ascii_digit());
    text.parse().ok().filter(|_| digits)
}

/// `version` as its project writes it, and not as [`parse_version`] does to compare it:
/// `25.0.5.1+2`, `3.8.0a`.
pub fn written_version(version: &Version) -> String {
    let build = version.build.as_str();
    let rest = match build.strip_prefix(FOURTH) {
        Some(rest) => match rest.split_once('.') {
            Some((fourth, build)) => format!(".{fourth}+{build}"),
            None => format!(".{rest}"),
        },
        None if Rest::of(version).letter.is_some() => build.to_owned(),
        None => return version.to_string(),
    };
    let (major, minor, patch) = (version.major, version.minor, version.patch);
    format!("{major}.{minor}.{patch}{rest}")
}

/// `3.8a` as `3.8` and `a`.
fn final_letter(text: &str) -> Option<(&str, char)> {
    let letter = text.chars().last().filter(char::is_ascii_lowercase)?;
    let numbers = &text[..text.len() - 1];
    numbers
        .ends_with(|c: char| c.is_ascii_digit())
        .then_some((numbers, letter))
}

fn without_leading_zeros(part: &str) -> &str {
    match part.trim_start_matches('0') {
        "" => &part[part.len().saturating_sub(1)..],
        rest => rest,
    }
}

/// The version asked for after `@`: `22` is any 22.x.y, `3.13` any 3.13.x, `1.2.3` that one,
/// however many times it was built, `3.8a`, `25.0.5.1` or `3.15.3+20261215` exactly that one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct VersionSpec {
    pub major: u64,
    pub minor: Option<u64>,
    pub patch: Option<u64>,
    /// The final letter of `3.8a`: exactly that version.
    pub letter: Option<char>,
    /// The fourth number of `25.0.5.1`.
    pub fourth: Option<u64>,
    /// Which build, when it is a number: `3.15.3+20261215`.
    pub build: Option<u64>,
}

impl VersionSpec {
    pub fn parse(text: &str) -> Result<Self, NameError> {
        let error = || NameError::Version(text.to_owned());
        let (numbers, build) = match text.split_once('+') {
            Some((numbers, build)) => (numbers, Some(number(build).ok_or_else(error)?)),
            None => (text, None),
        };
        let (numbers, letter) = match final_letter(numbers) {
            Some((numbers, letter)) => (numbers, Some(letter)),
            None => (numbers, None),
        };
        let mut parts = numbers.split('.').map(|p| number(p).ok_or_else(error));
        let major = parts.next().ok_or_else(error)??;
        let minor = parts.next().transpose()?;
        let patch = parts.next().transpose()?;
        let fourth = parts.next().transpose()?;
        let too_much = letter.is_some() && (fourth.is_some() || build.is_some());
        if parts.next().is_some() || too_much {
            return Err(error());
        }
        Ok(VersionSpec {
            major,
            minor,
            patch,
            letter,
            fourth: fourth.filter(|fourth| *fourth != 0),
            build,
        })
    }

    /// Exactly `version`.
    pub fn exactly(version: &Version) -> Self {
        let rest = Rest::of(version);
        VersionSpec {
            major: version.major,
            minor: Some(version.minor),
            patch: Some(version.patch),
            letter: rest.letter,
            fourth: rest.fourth,
            build: rest.build,
        }
    }

    /// Whether it says more than three numbers.
    pub fn has_rest(&self) -> bool {
        self.letter.is_some() || self.fourth.is_some() || self.build.is_some()
    }

    /// The same versions as a requirement: `22` is `~22`, `3.13` is `~3.13`, `1.2.3`
    /// is `=1.2.3`, and `3.8a` is `=3.8.0`: a requirement does not see what comes after
    /// the three numbers.
    pub fn to_req(&self) -> VersionReq {
        let text = match (self.minor, self.patch) {
            _ if self.has_rest() => format!(
                "={}.{}.{}",
                self.major,
                self.minor.unwrap_or(0),
                self.patch.unwrap_or(0)
            ),
            (Some(minor), Some(patch)) => format!("={}.{minor}.{patch}", self.major),
            (Some(minor), None) => format!("~{}.{minor}", self.major),
            _ => format!("~{}", self.major),
        };
        VersionReq::parse(&text).unwrap_or(VersionReq::STAR)
    }

    pub fn matches(&self, version: &Version) -> bool {
        if self.has_rest() {
            let exact = VersionSpec::exactly(version);
            return exact
                == VersionSpec {
                    minor: self.minor.or(Some(0)),
                    patch: self.patch.or(Some(0)),
                    // `25.0.5.1` is any build of it.
                    build: self.build.or(exact.build),
                    ..*self
                };
        }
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
        if let Some(letter) = self.letter {
            write!(f, "{letter}")?;
        }
        if let Some(fourth) = self.fourth {
            write!(f, ".{fourth}")?;
        }
        if let Some(build) = self.build {
            write!(f, "+{build}")?;
        }
        Ok(())
    }
}

/// A dependency of a formula: a package, and the versions of it that work
/// (`openssl`, `openssl >= 3`, `pcre2 >=10, <11`, `zlib ^1.3`). A bare version is a
/// caret requirement, as in Cargo: `jq 1.7` accepts 1.7.0 and above, below 2.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Dependency {
    pub name: PackageName,
    /// `None`: any version.
    pub req: Option<VersionReq>,
}

impl Dependency {
    pub fn parse(text: &str) -> Result<Self, NameError> {
        let error = || NameError::Dependency(text.to_owned());
        let text = text.trim();
        // The name stops at a space or at the first character of a requirement.
        let split = text
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '=' | '^' | '~' | '*'))
            .unwrap_or(text.len());
        let (name, rest) = text.split_at(split);
        let name = PackageName::new(name).map_err(|_| error())?;
        let rest = rest.trim();
        let req = if rest.is_empty() {
            None
        } else {
            Some(VersionReq::parse(rest).map_err(|_| error())?)
        };
        Ok(Dependency { name, req })
    }

    /// Whether `version` satisfies the requirement.
    pub fn accepts(&self, version: &Version) -> bool {
        self.req.as_ref().is_none_or(|req| req.matches(version))
    }
}

impl fmt::Display for Dependency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.req {
            Some(req) => write!(f, "{} {req}", self.name),
            None => write!(f, "{}", self.name),
        }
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
        for bad in [
            "",
            "v1",
            "1.2.3.4.5",
            "1.2.3.",
            "1.2.3.x",
            "1.2.3.4a",
            "1.2.3.4-rc1",
            "1.2.3.4+",
            "1..2",
            "latest",
            "1.2.",
            "a",
            "1.a",
            "1.2ab",
            "1.2A",
            "1.2a-rc1",
            "1.2-rc.01",
            "1a.2",
            "07.2026.x",
        ] {
            assert!(parse_version(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn dates_with_zeros_and_final_letters_are_versions_too() {
        assert_eq!(
            parse_version("2026.07.04").unwrap(),
            Version::new(2026, 7, 4)
        );
        assert_eq!(
            parse_version("2026.00.0").unwrap(),
            Version::new(2026, 0, 0)
        );
        // In order, each different from the next.
        for order in [
            &["2025.12.31", "2026.07.04", "2026.7.5", "2026.12.12"][..],
            &["3.7c", "3.8", "3.8a", "3.8b", "3.8.1", "3.8.1a", "3.9"],
            &["1.1.1", "1.1.1a", "1.1.1w", "1.1.2", "3"],
            &["1.0-rc1", "1.0", "1.0a", "1.0.1-rc1"],
        ] {
            for pair in order.windows(2) {
                let (low, high) = (parse_version(pair[0]), parse_version(pair[1]));
                assert!(low.unwrap() < high.unwrap(), "{pair:?}");
            }
        }
        // `3.8a` asked for is that one; `3.8` is any 3.8.
        let asked = VersionSpec::parse("3.8a").unwrap();
        assert_eq!(asked.to_string(), "3.8a");
        for (version, exact) in [
            ("3.8a", true),
            ("3.8", false),
            ("3.8b", false),
            ("3.8.1", false),
        ] {
            let version = parse_version(version).unwrap();
            assert_eq!(asked.matches(&version), exact, "{version}");
            assert!(VersionSpec::parse("3.8").unwrap().matches(&version));
            assert!(VersionSpec::exactly(&version).matches(&version));
        }
        assert!(asked.to_req().matches(&parse_version("3.8a").unwrap()));
        assert!(!asked.to_req().matches(&parse_version("3.8.1").unwrap()));
        let dated = VersionSpec::parse("2026.07.04").unwrap();
        assert!(dated.matches(&parse_version("2026.7.4").unwrap()));
        assert!(VersionSpec::parse("a").is_err() && VersionSpec::parse("new").is_err());
    }

    /// Temurin has four numbers and a build; Python is built again under another date.
    #[test]
    fn a_fourth_number_and_a_build_count_too() {
        for order in [
            &[
                "25.0.4.1+1",
                "25.0.5",
                "25.0.5+8",
                "25.0.5+10",
                "25.0.5+100000000",
                "25.0.5.1",
                "25.0.5.1+2",
                "25.0.5.1+10",
                "25.0.5.2+1",
                "25.0.5.10",
                "25.0.6+1",
                "25.1",
            ][..],
            &["3.15.2+20270101", "3.15.3+20261215", "3.15.3+20270105"],
            &["1.2.3-rc1", "1.2.3", "1.2.3.1", "1.2.4-rc1"],
        ] {
            for pair in order.windows(2) {
                let (low, high) = (parse_version(pair[0]), parse_version(pair[1]));
                assert!(low.unwrap() < high.unwrap(), "{pair:?}");
            }
        }
        let same = |a: &str, b: &str| {
            assert_eq!(parse_version(a).unwrap(), parse_version(b).unwrap());
        };
        same("1.2.3.0", "1.2.3");
        same("1.2.3.0+7", "1.2.3+7");
        same("1.2.03.04", "1.2.3.4");

        // As it is written, it is that one; its first numbers are any that has them.
        for (asked, version, answers) in [
            ("25.0.5.1+2", "25.0.5.1+2", true),
            ("25.0.5.1+2", "25.0.5.1+3", false),
            ("25.0.5.1", "25.0.5.1+3", true),
            ("25.0.5.1", "25.0.5+8", false),
            ("25.0.5.1", "25.0.5.10", false),
            ("25.0.5+8", "25.0.5.1+8", false),
            ("25.0.5", "25.0.5.1+2", true),
            ("25", "25.0.5.1+2", true),
            ("25", "26+35", false),
            ("3.15.3+20261215", "3.15.3+20270105", false),
            ("3.15", "3.15.3+20270105", true),
            ("1.2.3.0", "1.2.3", true),
        ] {
            let spec = VersionSpec::parse(asked).unwrap();
            let version = parse_version(version).unwrap();
            assert_eq!(spec.matches(&version), answers, "{asked} {version}");
            assert!(!answers || spec.to_req().matches(&version), "{asked}");
            assert!(VersionSpec::exactly(&version).matches(&version));
        }
        for text in [
            "25.0.5.1+2",
            "25.0.5.1",
            "3.15.3+20261215",
            "1.2.3",
            "3.8.0a",
        ] {
            assert_eq!(written_version(&parse_version(text).unwrap()), text);
            assert_eq!(VersionSpec::parse(text).unwrap().to_string(), text);
        }
        for bad in [
            "1.2.3.4.5",
            "1.2.3+",
            "1.2.3+x",
            "1.2.3.4a",
            "1.2a+3",
            "1.+2",
        ] {
            assert!(VersionSpec::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn dependencies_carry_version_requirements() {
        let plain = Dependency::parse("openssl").unwrap();
        assert_eq!(
            (plain.name.as_str(), plain.req.is_none()),
            ("openssl", true)
        );
        assert!(plain.accepts(&Version::new(1, 1, 1)));

        let three = Dependency::parse("openssl >= 3").unwrap();
        assert!(three.accepts(&Version::new(3, 4, 0)) && !three.accepts(&Version::new(1, 1, 1)));
        assert_eq!(three.to_string(), "openssl >=3");
        assert_eq!(
            Dependency::parse("openssl>=3").unwrap(),
            three,
            "spaces are optional"
        );

        let range = Dependency::parse("pcre2 >=10, <11").unwrap();
        assert!(range.accepts(&Version::new(10, 44, 0)) && !range.accepts(&Version::new(11, 0, 0)));
        let caret = Dependency::parse("jq 1.7").unwrap();
        assert!(caret.accepts(&Version::new(1, 8, 2)) && !caret.accepts(&Version::new(2, 0, 0)));
        assert_eq!(
            Dependency::parse("c++filt ~2.40").unwrap().name.as_str(),
            "c++filt"
        );

        for bad in [
            "",
            ">= 3",
            "Openssl",
            "openssl >= three",
            "openssl ==3",
            "a/b",
        ] {
            assert!(Dependency::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn versions_asked_with_at_become_requirements() {
        let req = |text: &str| VersionSpec::parse(text).unwrap().to_req();
        assert!(
            req("22").matches(&Version::new(22, 11, 0))
                && !req("22").matches(&Version::new(23, 0, 0))
        );
        assert!(
            req("3.13").matches(&Version::new(3, 13, 2))
                && !req("3.13").matches(&Version::new(3, 14, 0))
        );
        assert!(
            req("1.2.3").matches(&Version::new(1, 2, 3))
                && !req("1.2.3").matches(&Version::new(1, 2, 4))
        );
        assert!(
            req("0").matches(&Version::new(0, 9, 0)) && !req("0").matches(&Version::new(1, 0, 0))
        );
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
