//! What can go wrong, across the engine.

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Name(#[from] ferro_model::NameError),
    #[error(transparent)]
    Platform(#[from] ferro_platform::PlatformError),
    #[error(transparent)]
    Config(#[from] ferro_config::ConfigError),
    #[error(transparent)]
    Db(#[from] ferro_db::DbError),
    #[error(transparent)]
    Registry(#[from] ferro_registry::RegistryError),
    #[error(transparent)]
    Formula(#[from] ferro_formula::FormulaError),
    #[error(transparent)]
    Install(#[from] ferro_installer::InstallError),
    #[error(transparent)]
    Download(#[from] ferro_downloader::DownloadError),
    #[error(transparent)]
    Cache(#[from] ferro_cache::CacheError),
    #[error("{name} {version} does not support {platform} (it supports {supported})")]
    Unsupported {
        name: String,
        version: String,
        platform: ferro_model::Platform,
        supported: String,
    },
    #[error("{name} depends on `{dependency}`, which no registry provides")]
    MissingDependency { name: String, dependency: String },
    #[error("these packages depend on each other in a circle: {}", chain.join(" → "))]
    Cycle { chain: Vec<String> },
    #[error("{name} is pinned at {version}: `ferro unpin {name}` first")]
    Pinned { name: String, version: String },
    #[error(
        "{name} {installed} is installed, which is not `{wanted}`: install that version first, then pin it"
    )]
    PinMismatch {
        name: String,
        installed: String,
        wanted: String,
    },
    #[error("there is already a registry named `{0}`")]
    TapExists(String),
    #[error("`{0}` is a name FERRO keeps for itself: choose another one")]
    TapReserved(String),
    #[error("there is no registry named `{0}` (see `ferro tap list`)")]
    UnknownTap(String),
    #[error("the official registry is part of FERRO: it cannot be removed")]
    OfficialTap,
    #[error("{origin} is not a FERRO registry: it has no `formulas/` directory")]
    NotARegistry { origin: String },
    #[error("`{0}` is neither an HTTPS address nor a directory of this machine")]
    TapSource(String),
    #[error(
        "{name} is still used by {}: uninstall {} first, or use --force (they stay installed, but will no longer be upgraded)",
        packages.join(", "),
        if packages.len() == 1 { "it" } else { "them" }
    )]
    TapInUse { name: String, packages: Vec<String> },
    #[error("cannot fetch {origin}: {message}")]
    Git { origin: String, message: String },
    #[error(transparent)]
    Archive(#[from] ferro_archive::ArchiveError),
    #[error("{failed} registr{} could not be refreshed (they keep their previous formulas)", if *failed == 1 { "y" } else { "ies" })]
    UpdateFailed { failed: usize },
    #[error("another FERRO is changing this installation: try again when it is done")]
    Busy,
    #[error("cannot {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
}
