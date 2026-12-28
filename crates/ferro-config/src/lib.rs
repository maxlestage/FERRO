//! Where FERRO keeps its files, and its configuration (`config.toml`).
//!
//! Everything lives under one directory, `~/.ferro` by default (`FERRO_HOME` changes
//! it): no root access is needed, and binaries, cache, state and configuration are
//! kept apart.

mod paths;
mod settings;

pub use paths::{DEFAULT_PROFILE, MACHINE_POLICY, Paths, create_private};
pub use settings::{
    Attestations, BuildSettings, CONFIG_SCHEMA, Color, Config, ConfigError, HomebrewSettings,
    OfficialCatalog, RegistrySettings, Sandbox, SecuritySettings, ServiceHardening,
    ServicesSettings, SnapshotsSettings, is_address,
};
