//! `ferro policy`: the rules of a machine, a profile or a team, in a file
//! (`policy.toml` of the environment in use). They are checked before anything is
//! installed, upgraded, restored or rolled back, again by `ferro audit` and
//! `ferro policy test`, and before a service starts.
//!
//! ```toml
//! [security]
//! require_signed_registry = true   # no package from an unsigned registry or a file
//! require_attestation = false      # a verified build attestation for every artifact
//!
//! [registries]
//! allow = ["official", "company"]  # empty: any
//!
//! [packages]
//! allow = ["git", "ripgrep", "lib*"]
//! deny = ["example-malicious-package"]
//!
//! [versions]
//! allow_prerelease = false
//! deny = ["openssl <3", "node@21"]
//!
//! [platforms]
//! arch = ["aarch64"]               # this machine must be one of them
//! os = ["macos"]
//!
//! [builds]
//! allow = false                    # no build from source
//!
//! [services]
//! allow = true
//! hardening = "full"               # services cannot be started with less
//! ```

use std::path::{Path, PathBuf};

use ferro_model::{Dependency, Formula, parse_version};
use serde::{Deserialize, Serialize};

use crate::{Error, Ferro};

/// The rules of the environment.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub security: SecurityRules,
    pub registries: Names,
    pub packages: Names,
    pub versions: VersionRules,
    pub platforms: PlatformRules,
    pub builds: BuildRules,
    pub services: ServiceRules,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SecurityRules {
    pub require_signed_registry: bool,
    pub require_attestation: bool,
    /// FERRO always checks the SHA-256 of every artifact: `false` is refused.
    pub require_checksum: bool,
}

impl Default for SecurityRules {
    fn default() -> Self {
        SecurityRules {
            require_signed_registry: false,
            require_attestation: false,
            require_checksum: true,
        }
    }
}

/// Names allowed and denied (`*` at the end: any name that starts so). An empty
/// `allow` allows any name that is not denied.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Names {
    pub allow: Vec<String>,
    pub deny: Vec<String>,
}

impl Names {
    fn matches(pattern: &str, name: &str) -> bool {
        match pattern.strip_suffix('*') {
            Some(prefix) => name.starts_with(prefix),
            None => pattern == name,
        }
    }

    /// Why `name` is refused, if it is.
    fn refusal(&self, name: &str) -> Option<&'static str> {
        if self.deny.iter().any(|p| Names::matches(p, name)) {
            Some("denied")
        } else if !self.allow.is_empty() && !self.allow.iter().any(|p| Names::matches(p, name)) {
            Some("not allowed")
        } else {
            None
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VersionRules {
    pub allow_prerelease: bool,
    /// Versions refused: `name <requirement>` (or `name@requirement`).
    pub deny: Vec<String>,
}

impl Default for VersionRules {
    fn default() -> Self {
        VersionRules {
            allow_prerelease: true,
            deny: Vec::new(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlatformRules {
    /// `x86_64`, `aarch64`; empty: any.
    pub arch: Vec<String>,
    /// `macos`, `linux`; empty: any.
    pub os: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BuildRules {
    pub allow: bool,
}

impl Default for BuildRules {
    fn default() -> Self {
        BuildRules { allow: true }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServiceRules {
    pub allow: bool,
    /// The least hardening a service may run with: `full` or `basic`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hardening: Option<String>,
}

impl Default for ServiceRules {
    fn default() -> Self {
        ServiceRules {
            allow: true,
            hardening: None,
        }
    }
}

/// A package installed now that the policy would refuse.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Violation {
    pub package: String,
    pub version: String,
    pub reason: String,
}

impl Policy {
    /// Reads and checks a policy file.
    pub fn parse(text: &str, origin: &str) -> Result<Policy, Error> {
        let invalid = |problem: String| Error::PolicyFile {
            origin: origin.to_owned(),
            problem,
        };
        let policy: Policy = toml::from_str(text).map_err(|e| invalid(e.message().to_owned()))?;
        if !policy.security.require_checksum {
            return Err(invalid(
                "require_checksum cannot be false: FERRO always checks the SHA-256 of every artifact".to_owned(),
            ));
        }
        for rule in &policy.versions.deny {
            Dependency::parse(&rule.replacen('@', " ", 1)).map_err(|_| {
                invalid(format!(
                    "versions.deny: `{rule}` is not `name <requirement>`"
                ))
            })?;
        }
        for arch in &policy.platforms.arch {
            if !matches!(arch.as_str(), "x86_64" | "aarch64") {
                return Err(invalid(format!(
                    "platforms.arch: `{arch}` is not x86_64 or aarch64"
                )));
            }
        }
        for os in &policy.platforms.os {
            if !matches!(os.as_str(), "macos" | "linux") {
                return Err(invalid(format!(
                    "platforms.os: `{os}` is not macos or linux"
                )));
            }
        }
        if let Some(level) = &policy.services.hardening
            && !matches!(level.as_str(), "full" | "basic")
        {
            return Err(invalid(format!(
                "services.hardening: `{level}` is not full or basic"
            )));
        }
        Ok(policy)
    }

    /// The policy of a file, or none (the default rules) when it does not exist.
    pub fn load(path: &Path) -> Result<Policy, Error> {
        match std::fs::read_to_string(path) {
            Ok(text) => Policy::parse(&text, &path.display().to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Policy::default()),
            Err(source) => Err(Error::Io {
                action: "read",
                path: path.display().to_string(),
                source,
            }),
        }
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }

    /// Whether this policy says nothing more than the defaults.
    pub fn is_default(&self) -> bool {
        *self == Policy::default()
    }
}

impl Ferro {
    /// The file of the policy of the environment in use.
    pub fn policy_file(&self) -> PathBuf {
        self.paths.root.join("policy.toml")
    }

    /// The policy in force.
    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// Why the policy refuses a package of `registry` (built from source or not),
    /// if it does.
    pub(crate) fn policy_file_refusal(
        &self,
        registry: &str,
        formula: &Formula,
        build: bool,
    ) -> Option<String> {
        self.refusal_under(&self.policy, registry, formula, build)
    }

    fn refusal_under(
        &self,
        policy: &Policy,
        registry: &str,
        formula: &Formula,
        build: bool,
    ) -> Option<String> {
        let name = formula.package.name.as_str();
        let version = formula.package.version.as_str();
        if let Some(reason) = self.refusal_by_name(policy, registry, name, version) {
            return Some(reason);
        }
        if build && !policy.builds.allow {
            return Some("the policy does not allow builds from source".to_owned());
        }
        if policy.security.require_signed_registry && registry != ferro_registry::OFFICIAL_REGISTRY
        {
            let signed = self
                .registries
                .verified()
                .iter()
                .any(|(verified, _)| verified == registry);
            if !signed {
                return Some(format!(
                    "the policy requires signed registries, and `{registry}` is not signed"
                ));
            }
        }
        None
    }

    /// Why the policy refuses a package of Homebrew, whose catalog is always signed.
    pub(crate) fn brew_refusal(&self, name: &str, version: &str) -> Option<String> {
        if self.policy.security.require_attestation {
            return Some(
                "the policy requires a build attestation, which FERRO does not verify for the packages of Homebrew".to_owned(),
            );
        }
        self.refusal_by_name(&self.policy, "homebrew", name, version)
    }

    fn refusal_by_name(
        &self,
        policy: &Policy,
        registry: &str,
        name: &str,
        version: &str,
    ) -> Option<String> {
        let platform = self.platform.to_string();
        let (os, arch) = platform.split_once(' ').unwrap_or((&platform, ""));
        if !policy.platforms.arch.is_empty() && !policy.platforms.arch.iter().any(|a| a == arch) {
            return Some(format!(
                "the policy allows only the processors {}, and this machine is {arch}",
                policy.platforms.arch.join(", ")
            ));
        }
        if !policy.platforms.os.is_empty() && !policy.platforms.os.iter().any(|o| o == os) {
            return Some(format!(
                "the policy allows only the systems {}, and this machine runs {os}",
                policy.platforms.os.join(", ")
            ));
        }
        if let Some(how) = policy.registries.refusal(registry) {
            return Some(format!("its registry `{registry}` is {how} by the policy"));
        }
        if let Some(how) = policy.packages.refusal(name) {
            return Some(format!("{name} is {how} by the policy"));
        }
        if let Ok(parsed) = parse_version(version)
            && !parsed.pre.is_empty()
            && !policy.versions.allow_prerelease
        {
            return Some(format!(
                "{version} is a pre-release, which the policy does not allow"
            ));
        }
        for rule in &policy.versions.deny {
            if let Ok(dependency) = Dependency::parse(&rule.replacen('@', " ", 1))
                && dependency.name.as_str() == name
                && parse_version(version).is_ok_and(|v| dependency.accepts(&v))
            {
                return Some(format!(
                    "{name} {version} is denied by the policy (`{rule}`)"
                ));
            }
        }
        None
    }

    /// The installed packages the policy (this one, or `candidate`) refuses.
    pub fn policy_violations(&self, candidate: Option<&Policy>) -> Result<Vec<Violation>, Error> {
        let policy = candidate.unwrap_or(&self.policy);
        let mut violations = Vec::new();
        for package in self.db.all_installed()? {
            let Some(formula) = package
                .formula
                .as_deref()
                .and_then(|text| ferro_formula::parse(text, &package.name).ok())
            else {
                continue;
            };
            if let Some(reason) =
                self.refusal_under(policy, &package.registry, &formula, package.built)
            {
                violations.push(Violation {
                    package: package.name,
                    version: package.version,
                    reason,
                });
            }
        }
        Ok(violations)
    }

    /// Writes `policy` as the policy of the environment in use.
    pub fn policy_apply(&mut self, policy: &Policy) -> Result<PathBuf, Error> {
        let file = self.policy_file();
        std::fs::write(
            &file,
            format!(
                "# The policy of this FERRO environment (`ferro policy show`).\n{}",
                policy.to_toml()
            ),
        )
        .map_err(|source| Error::Io {
            action: "write",
            path: file.display().to_string(),
            source,
        })?;
        self.policy = policy.clone();
        Ok(file)
    }

    /// Removes the policy: the default rules again.
    pub fn policy_clear(&mut self) -> Result<bool, Error> {
        let file = self.policy_file();
        let existed = file.is_file();
        if existed {
            std::fs::remove_file(&file).map_err(|source| Error::Io {
                action: "remove",
                path: file.display().to_string(),
                source,
            })?;
        }
        self.policy = Policy::default();
        Ok(existed)
    }

    /// Whether a service may start, by the policy.
    pub(crate) fn policy_service_refusal(&self) -> Option<String> {
        let rules = &self.policy.services;
        if !rules.allow {
            return Some("the policy does not allow services".to_owned());
        }
        if rules.hardening.as_deref() == Some("full")
            && self.config.services.hardening != ferro_config::ServiceHardening::Full
        {
            return Some(
                "the policy requires the full hardening of services (`ferro config set services.hardening full`)".to_owned(),
            );
        }
        None
    }
}
