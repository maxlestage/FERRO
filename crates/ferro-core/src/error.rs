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
