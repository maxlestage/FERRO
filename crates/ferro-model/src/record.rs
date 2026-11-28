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
}

/// What a version of a package was installed from.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct PackageState {
    pub version: String,
    /// The formula, as TOML; `None` when FERRO did not keep it (0.3 or older).
    pub formula: Option<String>,
    pub registry: String,
    pub explicit: bool,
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
    }
}
