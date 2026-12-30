//! `config.toml`: the settings a user can change, with `ferro config`.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// The version of the configuration format.
pub const CONFIG_SCHEMA: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot write {path}: {source}")]
    Write {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} is not a valid configuration: {message}")]
    Parse { path: String, message: String },
    #[error(
        "{path} uses configuration schema {found}, and this FERRO understands schema {CONFIG_SCHEMA}"
    )]
    Schema { path: String, found: u32 },
    #[error("unknown setting `{0}`: run `ferro config list` to see the settings")]
    UnknownKey(String),
    #[error("`{value}` is not a valid value for {key}: {expected}")]
    InvalidValue {
        key: String,
        value: String,
        expected: &'static str,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Color {
    /// Colors when the output is a terminal.
    #[default]
    Auto,
    Always,
    Never,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Download {
    /// Seconds without data before a download is given up.
    pub timeout_secs: u64,
    /// How many times a failed download is tried again.
    pub retries: u32,
    /// How many packages are prepared (downloaded, extracted) at the same time before
    /// an installation of several.
    pub parallel: u32,
    /// A mirror made by `ferro mirror` (a directory, or an address); empty: none. This one and
    /// the next are written only once changed: the FERRO of before refuses what it does not
    /// know.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mirror: String,
    /// Ask nothing but this mirror.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub mirror_only: bool,
}

impl Default for Download {
    fn default() -> Self {
        Download {
            timeout_secs: 60,
            retries: 3,
            parallel: 4,
            mirror: String::new(),
            mirror_only: false,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cache {
    /// Keep verified artifacts, to install them again without downloading.
    pub enabled: bool,
    /// Above this size, in megabytes, the artifacts nothing needs are removed after
    /// an installation, least recently used first; 0: no limit.
    pub max_size_mb: u64,
}

impl Default for Cache {
    fn default() -> Self {
        Cache {
            enabled: true,
            max_size_mb: 1024,
        }
    }
}

/// How services are confined by their manager.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceHardening {
    /// All the manager offers (systemd's protections, a sandbox profile on macOS).
    #[default]
    Full,
    /// What needs no namespace: no new privileges, restricted system calls.
    Basic,
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServicesSettings {
    pub hardening: ServiceHardening,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SnapshotsSettings {
    /// How many snapshots `ferro clean` keeps, the most recent (0: all).
    pub keep: u32,
}

impl Default for SnapshotsSettings {
    fn default() -> Self {
        SnapshotsSettings { keep: 10 }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ui {
    pub color: Color,
}

/// Whether builds from source are isolated.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sandbox {
    /// Isolated when the system offers it; otherwise run, and said so.
    Auto,
    /// Isolated, or not built at all.
    #[default]
    Required,
    /// Never isolated.
    Off,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BuildSettings {
    /// Allow building from source (`false` refuses every build: no code of a formula
    /// ever runs).
    pub enabled: bool,
    /// Parallel jobs of a build; 0: the processors of the machine.
    pub jobs: u32,
    /// Isolation of builds (bubblewrap on Linux, sandbox-exec on macOS).
    pub sandbox: Sandbox,
    /// Directories an isolated build may read besides the system and its
    /// toolchains (an SDK, a package prefix outside the usual places).
    pub readable: Vec<String>,
}

impl Default for BuildSettings {
    fn default() -> Self {
        BuildSettings {
            enabled: true,
            jobs: 0,
            sandbox: Sandbox::Required,
            readable: Vec::new(),
        }
    }
}

/// Build attestations of artifacts: checked where projects publish them, required,
/// or not looked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Attestations {
    /// Verified when the project publishes one; a false one stops the installation.
    #[default]
    Check,
    /// Every artifact must have one, verified.
    Required,
    /// Not looked for.
    Off,
}

impl Attestations {
    pub fn as_str(self) -> &'static str {
        match self {
            Attestations::Check => "check",
            Attestations::Required => "required",
            Attestations::Off => "off",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SecuritySettings {
    /// Use only signed registries (`ferro tap add --key`); the official one is part
    /// of the binary.
    pub require_signatures: bool,
    /// Build attestations of artifacts (GitHub, npm, PyPI; Sigstore).
    pub attestations: Attestations,
    /// The service that knows the vulnerabilities (`ferro audit --vulnerabilities`):
    /// OSV, or a mirror of it. Asked by that command alone. Written only once changed: the
    /// FERRO of before refuses what it does not know.
    #[serde(skip_serializing_if = "is_osv")]
    pub advisories: String,
}

impl Default for SecuritySettings {
    fn default() -> Self {
        SecuritySettings {
            require_signatures: false,
            attestations: Attestations::default(),
            advisories: OSV.to_owned(),
        }
    }
}

const OSV: &str = "https://api.osv.dev";

fn is_osv(address: &str) -> bool {
    address == OSV
}

/// Which official catalog is used.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OfficialCatalog {
    /// The newer of the one embedded in FERRO and the one published. A FERRO that its CI
    /// did not build cannot tell which is newer: it uses the one embedded.
    #[default]
    Auto,
    /// The one published, that FERRO included.
    Published,
    /// The one embedded: nothing is asked for.
    Embedded,
}

impl OfficialCatalog {
    pub fn as_str(self) -> &'static str {
        match self {
            OfficialCatalog::Auto => "auto",
            OfficialCatalog::Published => "published",
            OfficialCatalog::Embedded => "embedded",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RegistrySettings {
    pub official: OfficialCatalog,
}

impl RegistrySettings {
    fn is_default(&self) -> bool {
        *self == RegistrySettings::default()
    }
}

/// The packages of Homebrew.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HomebrewSettings {
    /// Look for a package there when FERRO's registries do not have it.
    pub enabled: bool,
    /// The prefix they are installed in; empty: chosen by FERRO.
    pub prefix: String,
    /// Where its catalog is published.
    pub api: String,
    /// Where its compiled packages are (the registry of Homebrew, or a mirror of it).
    pub bottles: String,
    /// Where the files of the other taps are read (those of GitHub, or a mirror of it), for
    /// what is installed from them; `off`: nowhere. Written only once
    /// changed: the FERRO of before refuses what it does not know.
    #[serde(skip_serializing_if = "is_github")]
    pub taps: String,
}

const GITHUB: &str = "https://raw.githubusercontent.com";

fn is_github(address: &str) -> bool {
    address == GITHUB
}

/// Whether files can be downloaded from there. On this machine, a mirror may do without https
/// (the downloader has the same rule).
pub fn is_address(text: &str) -> bool {
    ["https://", "http://127.0.0.1:", "http://localhost:"]
        .iter()
        .any(|start| text.len() > start.len() && text.starts_with(start))
        && !text.contains(char::is_whitespace)
}

/// Whether paths can be added to this address, which does not say who asks.
fn is_plain(address: &str) -> bool {
    !address.contains(['@', '?', '#'])
}

impl Default for HomebrewSettings {
    fn default() -> Self {
        HomebrewSettings {
            enabled: true,
            prefix: String::new(),
            api: "https://formulae.brew.sh/api".to_owned(),
            bottles: "https://ghcr.io/v2/homebrew/core".to_owned(),
            taps: GITHUB.to_owned(),
        }
    }
}

/// The configuration, with its defaults.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub schema: u32,
    pub download: Download,
    pub cache: Cache,
    pub build: BuildSettings,
    pub security: SecuritySettings,
    /// Written only once changed: the FERRO of before refuses what it does not know.
    #[serde(skip_serializing_if = "RegistrySettings::is_default")]
    pub registry: RegistrySettings,
    pub services: ServicesSettings,
    pub snapshots: SnapshotsSettings,
    pub homebrew: HomebrewSettings,
    pub ui: Ui,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            schema: CONFIG_SCHEMA,
            download: Download::default(),
            cache: Cache::default(),
            build: BuildSettings::default(),
            security: SecuritySettings::default(),
            registry: RegistrySettings::default(),
            services: ServicesSettings::default(),
            snapshots: SnapshotsSettings::default(),
            homebrew: HomebrewSettings::default(),
            ui: Ui::default(),
        }
    }
}

impl Config {
    /// The settings and what they are for, in the order they are listed.
    pub const KEYS: [(&'static str, &'static str); 23] = [
        (
            "download.timeout_secs",
            "seconds without data before a download is given up (1 to 3600)",
        ),
        (
            "download.retries",
            "how many times a failed download is tried again (0 to 10)",
        ),
        (
            "download.parallel",
            "packages prepared at the same time (downloaded, extracted) when installing several (1 to 16)",
        ),
        (
            "download.mirror",
            "a mirror made by `ferro mirror` (an absolute directory, or an https address); empty: none",
        ),
        (
            "download.mirror_only",
            "ask nothing but this mirror: the network is not used (true or false)",
        ),
        (
            "cache.enabled",
            "keep verified artifacts to install them again without downloading (true or false)",
        ),
        (
            "cache.max_size_mb",
            "above this size the artifacts nothing needs go, least recently used first; 0: no limit (0 to 1000000)",
        ),
        (
            "build.enabled",
            "allow building packages from source (true or false)",
        ),
        (
            "build.jobs",
            "parallel jobs of a build, 0 for the processors of the machine (0 to 256)",
        ),
        (
            "build.sandbox",
            "isolate builds: required (or do not build), auto (when the system can), off",
        ),
        (
            "build.readable",
            "directories an isolated build may read besides the system and its toolchains (absolute paths, separated by `:`)",
        ),
        (
            "security.require_signatures",
            "use only registries signed with a key you trust (true or false)",
        ),
        (
            "security.attestations",
            "build attestations of artifacts: check (where published), required or off",
        ),
        (
            "security.advisories",
            "the service asked by `ferro audit --vulnerabilities`, and by it alone (an https address)",
        ),
        (
            "registry.official",
            "the official catalog: auto (the newer of the one embedded in ferro and the one `ferro update` downloads), published or embedded (nothing is asked for)",
        ),
        (
            "services.hardening",
            "how services are confined: full (all the service manager offers) or basic",
        ),
        (
            "snapshots.keep",
            "how many snapshots `ferro clean` keeps, the most recent (0: all)",
        ),
        (
            "homebrew.enabled",
            "install from Homebrew what FERRO's registries do not have (true or false)",
        ),
        (
            "homebrew.prefix",
            "where Homebrew's packages are installed (an absolute path); empty: Homebrew's own place if there is one, else FERRO's",
        ),
        (
            "homebrew.api",
            "where Homebrew's signed catalog is downloaded from (an https address)",
        ),
        (
            "homebrew.bottles",
            "where Homebrew's compiled packages are downloaded from (an https address)",
        ),
        (
            "homebrew.taps",
            "where the packages of other taps of GitHub are read (an https address), or off",
        ),
        ("ui.color", "colors in the terminal (auto, always or never)"),
    ];

    /// Reads the configuration; the defaults when the file does not exist.
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        let shown = path.display().to_string();
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(source) => {
                return Err(ConfigError::Read {
                    path: shown,
                    source,
                });
            }
        };
        let config: Config = toml::from_str(&text).map_err(|e| ConfigError::Parse {
            path: shown.clone(),
            message: e.message().to_owned(),
        })?;
        if config.schema != CONFIG_SCHEMA {
            return Err(ConfigError::Schema {
                path: shown,
                found: config.schema,
            });
        }
        // The file may have been edited by hand: its values follow the same rules.
        for (key, _) in Config::KEYS {
            let value = config.get(key)?;
            Config::default().set(key, &value)?;
        }
        Ok(config)
    }

    /// Writes the configuration, through a temporary file so that it is never half
    /// written.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        let write = |source| ConfigError::Write {
            path: path.display().to_string(),
            source,
        };
        let text = toml::to_string_pretty(self).map_err(|e| ConfigError::Parse {
            path: path.display().to_string(),
            message: e.to_string(),
        })?;
        // A link stays one: what it leads to is changed.
        let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        ferro_platform::replace_flushed(&real, text).map_err(write)
    }

    /// The value of a setting, as text.
    pub fn get(&self, key: &str) -> Result<String, ConfigError> {
        Ok(match key {
            "download.timeout_secs" => self.download.timeout_secs.to_string(),
            "download.retries" => self.download.retries.to_string(),
            "download.parallel" => self.download.parallel.to_string(),
            "download.mirror" => self.download.mirror.clone(),
            "download.mirror_only" => self.download.mirror_only.to_string(),
            "cache.enabled" => self.cache.enabled.to_string(),
            "cache.max_size_mb" => self.cache.max_size_mb.to_string(),
            "build.enabled" => self.build.enabled.to_string(),
            "build.jobs" => self.build.jobs.to_string(),
            "build.sandbox" => match self.build.sandbox {
                Sandbox::Auto => "auto",
                Sandbox::Required => "required",
                Sandbox::Off => "off",
            }
            .to_owned(),
            "build.readable" => self.build.readable.join(":"),
            "security.require_signatures" => self.security.require_signatures.to_string(),
            "security.attestations" => self.security.attestations.as_str().to_owned(),
            "security.advisories" => self.security.advisories.clone(),
            "registry.official" => self.registry.official.as_str().to_owned(),
            "services.hardening" => match self.services.hardening {
                ServiceHardening::Full => "full",
                ServiceHardening::Basic => "basic",
            }
            .to_owned(),
            "snapshots.keep" => self.snapshots.keep.to_string(),
            "homebrew.enabled" => self.homebrew.enabled.to_string(),
            "homebrew.prefix" => self.homebrew.prefix.clone(),
            "homebrew.api" => self.homebrew.api.clone(),
            "homebrew.bottles" => self.homebrew.bottles.clone(),
            "homebrew.taps" => self.homebrew.taps.clone(),
            "ui.color" => match self.ui.color {
                Color::Auto => "auto",
                Color::Always => "always",
                Color::Never => "never",
            }
            .to_owned(),
            _ => return Err(ConfigError::UnknownKey(key.to_owned())),
        })
    }

    /// Changes a setting, checking its value.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), ConfigError> {
        let invalid = |expected| ConfigError::InvalidValue {
            key: key.to_owned(),
            value: value.to_owned(),
            expected,
        };
        match key {
            "download.timeout_secs" => {
                let expected = "a number of seconds from 1 to 3600";
                let seconds: u64 = value.parse().map_err(|_| invalid(expected))?;
                if !(1..=3600).contains(&seconds) {
                    return Err(invalid(expected));
                }
                self.download.timeout_secs = seconds;
            }
            "download.retries" => {
                let expected = "a number from 0 to 10";
                let retries: u32 = value.parse().map_err(|_| invalid(expected))?;
                if retries > 10 {
                    return Err(invalid(expected));
                }
                self.download.retries = retries;
            }
            "download.parallel" => {
                let expected = "a number from 1 to 16";
                let parallel: u32 = value.parse().map_err(|_| invalid(expected))?;
                if !(1..=16).contains(&parallel) {
                    return Err(invalid(expected));
                }
                self.download.parallel = parallel;
            }
            "download.mirror" => {
                let place = match value.trim_end_matches('/') {
                    "" => value,
                    place => place,
                };
                let directory = place.starts_with('/') && !place.contains(char::is_control);
                if !place.is_empty() && !directory && !(is_address(place) && is_plain(place)) {
                    return Err(invalid(
                        "an absolute directory or an https address without login, or nothing for none",
                    ));
                }
                self.download.mirror = place.to_owned();
            }
            "download.mirror_only" => {
                self.download.mirror_only = value.parse().map_err(|_| invalid("true or false"))?;
            }
            "cache.enabled" => {
                self.cache.enabled = value.parse().map_err(|_| invalid("true or false"))?;
            }
            "cache.max_size_mb" => {
                let expected = "a number of megabytes from 0 (no limit) to 1000000";
                let size: u64 = value.parse().map_err(|_| invalid(expected))?;
                if size > 1_000_000 {
                    return Err(invalid(expected));
                }
                self.cache.max_size_mb = size;
            }
            "build.enabled" => {
                self.build.enabled = value.parse().map_err(|_| invalid("true or false"))?;
            }
            "build.jobs" => {
                let expected = "a number from 0 to 256";
                let jobs: u32 = value.parse().map_err(|_| invalid(expected))?;
                if jobs > 256 {
                    return Err(invalid(expected));
                }
                self.build.jobs = jobs;
            }
            "build.sandbox" => {
                self.build.sandbox = match value {
                    "auto" => Sandbox::Auto,
                    "required" => Sandbox::Required,
                    "off" => Sandbox::Off,
                    _ => return Err(invalid("auto, required or off")),
                };
            }
            "build.readable" => {
                let paths: Vec<String> = value
                    .split(':')
                    .map(str::trim)
                    .filter(|path| !path.is_empty())
                    .map(str::to_owned)
                    .collect();
                if paths
                    .iter()
                    .any(|path| !path.starts_with('/') || path == "/")
                {
                    return Err(invalid(
                        "absolute paths of directories, separated by `:` (not `/`)",
                    ));
                }
                self.build.readable = paths;
            }
            "security.require_signatures" => {
                self.security.require_signatures =
                    value.parse().map_err(|_| invalid("true or false"))?;
            }
            "security.attestations" => {
                self.security.attestations = match value {
                    "check" => Attestations::Check,
                    "required" => Attestations::Required,
                    "off" => Attestations::Off,
                    _ => return Err(invalid("check, required or off")),
                };
            }
            "services.hardening" => {
                self.services.hardening = match value {
                    "full" => ServiceHardening::Full,
                    "basic" => ServiceHardening::Basic,
                    _ => return Err(invalid("full or basic")),
                };
            }
            "snapshots.keep" => {
                self.snapshots.keep = value.parse().map_err(|_| invalid("a number (0: all)"))?;
            }
            "homebrew.enabled" => {
                self.homebrew.enabled = value.parse().map_err(|_| invalid("true or false"))?;
            }
            "homebrew.prefix" => {
                let path = value.trim_end_matches('/');
                let usable = path.starts_with('/')
                    && !path.contains(|c: char| c == ':' || c.is_whitespace() || c.is_control())
                    && !path.split('/').any(|part| part == ".." || part == ".");
                if !path.is_empty() && !usable {
                    return Err(invalid(
                        "an absolute path without space nor `:`, or nothing for FERRO to choose",
                    ));
                }
                self.homebrew.prefix = path.to_owned();
            }
            "homebrew.taps" if value == "off" => self.homebrew.taps = value.to_owned(),
            "homebrew.api" | "homebrew.bottles" | "homebrew.taps" | "security.advisories" => {
                let address = value.trim_end_matches('/');
                let plain = key != "homebrew.taps" || is_plain(address);
                if !is_address(address) || !plain {
                    return Err(invalid(match key {
                        "homebrew.taps" => "an https address, or off",
                        _ => "an https address",
                    }));
                }
                let setting = match key {
                    "homebrew.api" => &mut self.homebrew.api,
                    "homebrew.bottles" => &mut self.homebrew.bottles,
                    "homebrew.taps" => &mut self.homebrew.taps,
                    _ => &mut self.security.advisories,
                };
                *setting = address.to_owned();
            }
            "registry.official" => {
                self.registry.official = match value {
                    "auto" => OfficialCatalog::Auto,
                    "published" => OfficialCatalog::Published,
                    "embedded" => OfficialCatalog::Embedded,
                    _ => return Err(invalid("auto, published or embedded")),
                };
            }
            "ui.color" => {
                self.ui.color = match value {
                    "auto" => Color::Auto,
                    "always" => Color::Always,
                    "never" => Color::Never,
                    _ => return Err(invalid("auto, always or never")),
                };
            }
            _ => return Err(ConfigError::UnknownKey(key.to_owned())),
        }
        Ok(())
    }

    /// Every setting with its value.
    pub fn list(&self) -> Vec<(&'static str, String)> {
        Config::KEYS
            .iter()
            .filter_map(|(key, _)| Some((*key, self.get(key).ok()?)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("ferro-config-{}-{name}.toml", std::process::id()))
    }

    #[test]
    fn settings_are_read_changed_and_written() {
        let path = file("roundtrip");
        let _ = std::fs::remove_file(&path);
        let mut config = Config::load(&path).unwrap();
        assert_eq!(config, Config::default());
        config.set("download.retries", "5").unwrap();
        config.set("ui.color", "never").unwrap();
        config.set("cache.enabled", "false").unwrap();
        config.save(&path).unwrap();
        // The FERRO of before must be able to read it.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("[registry]"), "{text}");
        assert!(!text.contains("advisories"), "{text}");
        assert!(!text.contains("taps"), "{text}");
        assert!(!text.contains("mirror"), "{text}");
        config.set("download.mirror", "/media/my disk/").unwrap();
        assert_eq!(config.get("download.mirror").unwrap(), "/media/my disk");
        config.set("download.mirror_only", "true").unwrap();
        config.set("homebrew.taps", "off").unwrap();
        config.set("registry.official", "embedded").unwrap();
        config.save(&path).unwrap();
        let read = Config::load(&path).unwrap();
        assert_eq!(read, config);
        assert_eq!(read.get("download.retries").unwrap(), "5");
        assert_eq!(read.list().len(), Config::KEYS.len());
        // One kept with other settings, and linked here.
        let link = file("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&path, &link).unwrap();
        config.set("download.retries", "4").unwrap();
        config.save(&link).unwrap();
        assert!(link.is_symlink());
        assert_eq!(Config::load(&path).unwrap(), config);
        std::fs::remove_file(&link).unwrap();
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn wrong_keys_and_values_are_refused() {
        let mut config = Config::default();
        assert!(matches!(
            config.set("core.nope", "1"),
            Err(ConfigError::UnknownKey(_))
        ));
        assert!(matches!(
            config.get("nope"),
            Err(ConfigError::UnknownKey(_))
        ));
        for (key, value) in [
            ("download.timeout_secs", "0"),
            ("download.timeout_secs", "soon"),
            ("download.retries", "11"),
            ("download.parallel", "0"),
            ("download.parallel", "17"),
            ("download.mirror", "mirror"),
            ("download.mirror", "http://example.com"),
            ("download.mirror", "https://me:secret@example.com"),
            ("download.mirror", "https://example.com/?key=1"),
            ("download.mirror_only", "yes"),
            ("cache.enabled", "yes"),
            ("cache.max_size_mb", "-1"),
            ("cache.max_size_mb", "1000001"),
            ("build.enabled", "maybe"),
            ("build.jobs", "300"),
            ("homebrew.enabled", "maybe"),
            ("homebrew.prefix", "brew"),
            ("homebrew.prefix", "/a b"),
            ("homebrew.prefix", "/a/../b"),
            ("homebrew.api", "http://example.com"),
            ("homebrew.bottles", ""),
            ("homebrew.taps", "false"),
            ("homebrew.taps", "http://example.com"),
            ("homebrew.taps", "https://me:secret@example.com"),
            ("security.advisories", "http://example.com"),
            ("registry.official", "none"),
            ("ui.color", "blue"),
        ] {
            assert!(
                matches!(
                    config.set(key, value),
                    Err(ConfigError::InvalidValue { .. })
                ),
                "{key} = {value}"
            );
        }
        assert_eq!(config, Config::default());
    }

    #[test]
    fn a_file_edited_by_hand_is_checked() {
        let path = file("edited");
        for (text, expected) in [
            ("schema = 2\n", "schema 2"),
            ("[download]\nretries = 99\n", "download.retries"),
            ("[downlod]\nretries = 1\n", "not a valid configuration"),
            ("schema = \n", "not a valid configuration"),
        ] {
            std::fs::write(&path, text).unwrap();
            let error = Config::load(&path).unwrap_err().to_string();
            assert!(error.contains(expected), "{text:?}: {error}");
        }
        // A partial file keeps the defaults of what it does not say.
        std::fs::write(&path, "[ui]\ncolor = \"always\"\n").unwrap();
        let config = Config::load(&path).unwrap();
        assert_eq!(config.ui.color, Color::Always);
        assert_eq!(config.download, Download::default());
        std::fs::remove_file(&path).unwrap();
    }
}
