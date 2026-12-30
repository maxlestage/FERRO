//! The types shared by every component of FERRO: platforms, package names and
//! versions, formulas (FFM, the Ferro Formula Manifest) and the records of the local
//! state. Keeping them in one crate keeps the components consistent.

mod formula;
mod name;
mod platform;
mod record;
mod retired;

pub use formula::{
    AddedText, ArchiveFormat, Binary, Build, Dependencies, FORMULA_SCHEMA, Formula, Install,
    MADE_AT, Origin, PackageMeta, PlatformSupport, Service, Source, SourceKind, Test, TextFile,
    listed, origin,
};
pub use name::{
    Dependency, NameError, PackageName, PackageSpec, VersionSpec, parse_version, written_version,
};
pub use platform::{Arch, Os, Platform};
pub use record::{
    InstalledFile, InstalledPackage, PackageState, Snapshot, Tap, TapKind, TransactionRecord,
    TransactionStatus, format_date, format_timestamp, host_allowed, parse_date,
};
pub use retired::{ReplacementState, RetiredState, Retirement};
pub use semver::{Version, VersionReq};

#[cfg(test)]
mod climbing;
