//! What the local state remembers: the installed packages and the history.

use serde::{Deserialize, Serialize};

/// An installed package, as recorded in the database.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct InstalledPackage {
    pub name: String,
    pub version: String,
    pub description: String,
    pub license: Option<String>,
    pub homepage: Option<String>,
    /// The registry the formula came from (`official`, a tap, or `file`).
    pub registry: String,
    pub source_url: String,
    pub sha256: String,
    /// Asked for by the user, as opposed to pulled in as a dependency.
    pub explicit: bool,
    /// Seconds since the Unix epoch.
    pub installed_at: i64,
    /// The commands it put on the PATH.
    pub bins: Vec<String>,
    /// The packages it needs.
    pub dependencies: Vec<String>,
    /// The formula it was installed from (TOML), kept to install it again on a
    /// rollback. `None` for packages installed by FERRO 0.3 or older.
    #[serde(skip)]
    pub formula: Option<String>,
    /// Built from source, rather than a precompiled artifact.
    #[serde(default)]
    pub built: bool,
    /// The key the registry of its formula was signed with, when it was signed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_by: Option<String>,
    /// The build attestation of its artifact, verified at installation (JSON: who
    /// built it, where, from which commit). `None` when none was verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attestation: Option<String>,
    /// What it was built with, when it was built from source: the system, the tools and
    /// their versions, the variables that count (JSON). `None` for one built by an older FERRO.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_with: Option<String>,
    /// What each of its files held when it was installed (`ferro audit`); empty for
    /// packages installed by FERRO 0.7 or older. Read with `Database::files`.
    #[serde(skip)]
    pub files: Vec<InstalledFile>,
}

/// A file of an installed package, as it was installed: its path inside the
/// package, and its SHA-256 (or `link:<target>` for a link).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct InstalledFile {
    pub path: String,
    pub digest: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransactionStatus {
    /// Started and never finished: FERRO was interrupted.
    Started,
    Committed,
    Failed,
}

impl TransactionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TransactionStatus::Started => "started",
            TransactionStatus::Committed => "committed",
            TransactionStatus::Failed => "failed",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "started" => Some(TransactionStatus::Started),
            "committed" => Some(TransactionStatus::Committed),
            "failed" => Some(TransactionStatus::Failed),
            _ => None,
        }
    }
}

/// One line of the history: an installation or a removal, and how it ended.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct TransactionRecord {
    pub id: i64,
    /// `install` or `uninstall`.
    pub action: String,
    pub package: String,
    pub version: String,
    pub status: TransactionStatus,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    /// Why it failed, when it did.
    pub detail: Option<String>,
    /// The version it replaced, for an installation over another version.
    pub previous_version: Option<String>,
    /// The operation this one undid, when it was a rollback.
    pub reverts: Option<i64>,
    /// The rollback that undid this operation, if any.
    pub reverted_by: Option<i64>,
    /// The operations of one command share a batch (`ferro rollback --all`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<i64>,
}

/// What a version of a package was installed from.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct PackageState {
    pub version: String,
    /// The formula, as TOML; `None` when FERRO did not keep it (0.3 or older).
    pub formula: Option<String>,
    pub registry: String,
    pub explicit: bool,
    /// The keys that signed the formula, as they were recorded with the package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_by: Option<String>,
    /// It was built from source.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub built: bool,
}

/// What an operation changed, kept so that it can be undone: the package it
/// installed or removed, and the version an installation replaced.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub package: PackageState,
    pub previous: Option<PackageState>,
}

/// Where the formulas of a registry come from.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TapKind {
    /// Built into the `ferro` binary (the official registry).
    Embedded,
    /// A Git repository, cloned over HTTPS.
    Git,
    /// An archive (`.tar.gz`, `.tar.xz`, `.zip`) downloaded over HTTPS.
    Archive,
    /// A directory of this machine, read where it is.
    Local,
}

impl TapKind {
    pub fn as_str(self) -> &'static str {
        match self {
            TapKind::Embedded => "embedded",
            TapKind::Git => "git",
            TapKind::Archive => "archive",
            TapKind::Local => "local",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "embedded" => Some(TapKind::Embedded),
            "git" => Some(TapKind::Git),
            "archive" => Some(TapKind::Archive),
            "local" => Some(TapKind::Local),
            _ => None,
        }
    }
}

/// A registry added with `ferro tap add`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Tap {
    pub name: String,
    pub kind: TapKind,
    /// An address, or the path of a directory.
    pub source: String,
    pub added_at: i64,
    pub updated_at: i64,
    /// The public key its signatures must verify with (`ed25519:…`); `None` for an
    /// unsigned registry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The highest version of its signed manifest seen so far: an older one is
    /// refused (a rollback).
    #[serde(default)]
    pub signed_version: u64,
    /// Its trust policy: may its formulas be built from source?
    #[serde(default = "yes")]
    pub allow_builds: bool,
    /// Its trust policy: the hosts its artifacts may come from (a host and its
    /// subdomains); `None`: any HTTPS host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosts: Option<Vec<String>>,
    /// Its trust policy: its artifacts must come from the repository their formula
    /// declares, or the package registry the project publishes to.
    #[serde(default)]
    pub declared_origin: bool,
}

fn yes() -> bool {
    true
}

/// Whether `host` is one of `allowed`, or a subdomain of one.
pub fn host_allowed(host: &str, allowed: &[String]) -> bool {
    let host = host.to_ascii_lowercase();
    allowed.iter().any(|allowed| {
        let allowed = allowed.to_ascii_lowercase();
        host == allowed || host.ends_with(&format!(".{allowed}"))
    })
}

/// Seconds since the Unix epoch at 00:00 UTC of a `YYYY-MM-DD` date.
pub fn parse_date(text: &str) -> Option<i64> {
    let mut parts = text.trim().splitn(3, '-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    if year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return None;
    }
    let (year, month, day): (i64, i64, i64) =
        (year.parse().ok()?, month.parse().ok()?, day.parse().ok()?);
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month[(month - 1) as usize] {
        return None;
    }
    // Days from civil (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86_400)
}

/// `2026-11-28` for seconds since the Unix epoch.
pub fn format_date(seconds: i64) -> String {
    format_timestamp(seconds)[..10].to_owned()
}

/// `2026-11-28 20:05:00 UTC` for seconds since the Unix epoch.
pub fn format_timestamp(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let time = seconds.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        time / 3_600,
        time % 3_600 / 60,
        time % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_calendar_dates() {
        assert_eq!(format_timestamp(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(format_timestamp(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(format_timestamp(1_795_896_300), "2026-11-28 20:05:00 UTC");
        assert_eq!(format_timestamp(-1), "1969-12-31 23:59:59 UTC");
        assert_eq!(format_date(1_795_896_300), "2026-11-28");
        let allowed = ["github.com".to_owned()];
        assert!(host_allowed("github.com", &allowed));
        assert!(host_allowed("Objects.GitHub.com", &allowed));
        assert!(!host_allowed("evilgithub.com", &allowed));
        assert!(!host_allowed("github.com.evil.org", &allowed));
        for (text, seconds) in [
            ("1970-01-01", 0),
            ("2000-02-29", 951_782_400),
            ("2026-11-28", 1_795_824_000),
        ] {
            assert_eq!(parse_date(text), Some(seconds), "{text}");
            assert_eq!(format_date(seconds), text);
        }
        for bad in [
            "",
            "2026-13-01",
            "2026-02-29",
            "2026-1-01",
            "26-01-01",
            "2026-01-32",
            "x",
        ] {
            assert_eq!(parse_date(bad), None, "{bad}");
        }
    }
}
