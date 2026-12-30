//! `ferro policy`: the rules of a profile or a team, in a file (`policy.toml` of the
//! environment in use), and those of the whole machine ([`machine`]). They are checked before
//! anything is installed, upgraded, restored or rolled back, again by `ferro audit` and
//! `ferro policy test`, and before a service starts. While a file cannot be read, all of
//! that is refused, and the rest of FERRO works.
//!
//! ```toml
//! contact = "it@acme.example"      # said with each refusal
//!
//! [security]
//! require_signed_registry = true   # no package from an unsigned registry or a file
//! require_attestation = false      # a verified build attestation for every artifact
//! require_vendor_checksum = true   # no application whose vendor gives no digest
//!
//! [registries]
//! allow = ["official", "company"]  # empty: any
//!
//! [packages]
//! allow = ["git", "ripgrep", "lib*", "company/*"]
//! allow_needed = true              # what they need comes with them
//! deny = ["example-malicious-package"]
//!
//! [versions]
//! allow_prerelease = false
//! deny = ["openssl <3", "node@21"]
//! allow_last_intel = false         # not what Homebrew last compiled for Intel Macs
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

use std::io::Read;
use std::path::{Path, PathBuf};

use ferro_config::Attestations;
use ferro_model::{InstalledPackage, TransactionStatus};
use serde::{Deserialize, Serialize};

use crate::{Error, Ferro};

mod again;
mod check;
mod follow;
mod machine;
mod names;
mod renamed;
mod shared;
mod versions;

pub(crate) use follow::{carried_problem, check_carried, check_delegated};
pub(crate) use machine::Policies;
pub(crate) use renamed::Renamed;

pub use check::{NotJudged, PolicyCheck, Violation};
pub use follow::{Followed, Following, PolicyUpdate, RuleChanges};
pub use machine::InForce;
use versions::{Covers, VersionRule};

/// The registry of Homebrew's packages and applications, for a policy.
pub(crate) const HOMEBREW: &str = "homebrew";

/// The longest file of a policy, in bytes.
const MOST: u64 = 1024 * 1024;

/// What is in a list, or in a value, that means nothing to FERRO. Checked while the file is
/// read, so that the refusal has the line.
fn checked<'de, D: serde::Deserializer<'de>>(
    list: D,
    problem: impl Fn(&str) -> Option<String>,
) -> Result<Vec<String>, D::Error> {
    let list = Vec::<String>::deserialize(list)?;
    match list.iter().find_map(|value| problem(value)) {
        Some(problem) => Err(serde::de::Error::custom(problem)),
        None => Ok(list),
    }
}

fn package_names<'de, D: serde::Deserializer<'de>>(list: D) -> Result<Vec<String>, D::Error> {
    checked(list, names::package_problem)
}

fn registry_names<'de, D: serde::Deserializer<'de>>(list: D) -> Result<Vec<String>, D::Error> {
    checked(list, names::registry_problem)
}

fn version_rules<'de, D: serde::Deserializer<'de>>(list: D) -> Result<Vec<String>, D::Error> {
    checked(list, |rule| {
        if VersionRule::parse(rule).is_some() {
            return None;
        }
        // Such as FERRO shows the version of some applications: `3.0.1,d916271`.
        let whole = rule.split_once(',').map(|(before, _)| before);
        let hint = whole.filter(|rule| VersionRule::parse(rule).is_some());
        let hint = hint.map(|before| {
            format!(
                ". What follows a comma has a sign (`<`, `>=`, `^`…); for a version that has a comma, write `{before}`"
            )
        });
        Some(format!(
            "versions.deny: `{rule}` is not a package and the versions refused (`node@21`, `openssl <3`, `xz >=5.6.0, <5.6.2`){}",
            hint.unwrap_or_default()
        ))
    })
}

fn processors<'de, D: serde::Deserializer<'de>>(list: D) -> Result<Vec<String>, D::Error> {
    checked(list, |arch| {
        let known = matches!(arch, "x86_64" | "aarch64");
        (!known).then(|| format!("platforms.arch: `{arch}` is not x86_64 or aarch64"))
    })
}

fn systems<'de, D: serde::Deserializer<'de>>(list: D) -> Result<Vec<String>, D::Error> {
    checked(list, |os| {
        let known = matches!(os, "macos" | "linux");
        (!known).then(|| format!("platforms.os: `{os}` is not macos or linux"))
    })
}

fn hardening<'de, D: serde::Deserializer<'de>>(level: D) -> Result<Option<String>, D::Error> {
    let level = String::deserialize(level)?;
    match level.as_str() {
        "full" | "basic" => Ok(Some(level)),
        _ => Err(serde::de::Error::custom(format!(
            "services.hardening: `{level}` is not full or basic"
        ))),
    }
}

/// It is shown on the terminal of others.
fn contact<'de, D: serde::Deserializer<'de>>(contact: D) -> Result<Option<String>, D::Error> {
    let contact = ferro_security::printable(&String::deserialize(contact)?, 200);
    Ok(Some(contact).filter(|contact| !contact.is_empty()))
}

fn always<'de, D: serde::Deserializer<'de>>(value: D) -> Result<bool, D::Error> {
    match bool::deserialize(value)? {
        true => Ok(true),
        false => Err(serde::de::Error::custom(
            "require_checksum cannot be false: FERRO always checks the SHA-256 of every artifact",
        )),
    }
}

/// The rules of the machine, or of an environment.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    /// Whom to ask about these rules: each refusal says it.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "contact")]
    pub contact: Option<String>,
    pub security: SecurityRules,
    pub registries: Names,
    pub packages: PackageRules,
    pub versions: VersionRules,
    pub platforms: PlatformRules,
    pub builds: BuildRules,
    pub services: ServiceRules,
    /// The file it comes from, or the registry that carries it, which each refusal names.
    /// Empty for the default rules.
    #[serde(skip)]
    pub origin: String,
    /// Whether it comes from a registry.
    #[serde(skip)]
    carried: bool,
    /// As it was written, comments included: they say why.
    #[serde(skip)]
    text: String,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SecurityRules {
    pub require_signed_registry: bool,
    pub require_attestation: bool,
    /// FERRO always checks the SHA-256 of every artifact: `false` is refused.
    #[serde(deserialize_with = "always")]
    pub require_checksum: bool,
    /// Refuses the applications of Homebrew whose vendor gives no digest. Apart from
    /// `require_checksum`, which older FERRO wrote in every policy, asked or not.
    pub require_vendor_checksum: bool,
}

impl Default for SecurityRules {
    fn default() -> Self {
        SecurityRules {
            require_signed_registry: false,
            require_attestation: false,
            require_checksum: true,
            require_vendor_checksum: false,
        }
    }
}

/// Names allowed and denied (`*` at the end: any name that starts so). An empty
/// `allow` allows any name that is not denied.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Names {
    #[serde(deserialize_with = "registry_names")]
    pub allow: Vec<String>,
    #[serde(deserialize_with = "registry_names")]
    pub deny: Vec<String>,
}

/// Whether it is a directory itself, and not a link to one.
fn is_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

const A_DIRECTORY: &str = "it is a directory, and not a file: move it away, or remove it if \
                            nothing in it is of use";

fn a_directory(file: &Path) -> Error {
    Error::PolicyFile {
        origin: file.display().to_string(),
        problem: A_DIRECTORY.to_owned(),
    }
}

fn matches(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => pattern == name,
    }
}

impl Names {
    /// Why `name` is refused, if it is.
    fn refusal(&self, name: &str) -> Option<&'static str> {
        if self.deny.iter().any(|p| matches(p, name)) {
            Some("denied")
        } else if !self.allow.is_empty() && !self.allow.iter().any(|p| matches(p, name)) {
            Some("not allowed")
        } else {
            None
        }
    }
}

/// Packages allowed and denied, by their names as for [`Names`], or by their registry too:
/// `homebrew/ffmpeg`, `company/*`.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PackageRules {
    #[serde(deserialize_with = "package_names")]
    pub allow: Vec<String>,
    /// `allow` is asked only of the packages that are asked for: what they need comes with
    /// them. `deny` is asked of all.
    pub allow_needed: bool,
    #[serde(deserialize_with = "package_names")]
    pub deny: Vec<String>,
}

impl PackageRules {
    /// Whether packages are allowed because they are of `registry`.
    pub(crate) fn trusts(&self, registry: &str) -> bool {
        let mut registries = self.allow.iter().filter_map(|p| p.split_once('/'));
        registries.any(|(from, _)| matches(from, registry))
    }

    /// Whether a pattern is about a package, with the name it is given.
    fn about(pattern: &str, asked: Asked<'_>, named: impl Fn(&str) -> bool) -> bool {
        let Some((from, pattern)) = pattern.split_once('/') else {
            return named(pattern);
        };
        if !matches(from, asked.registry) {
            return false;
        }
        // Homebrew has packages and applications: `homebrew/core/zed`, `homebrew/cask/zed`.
        match pattern
            .split_once('/')
            .filter(|_| asked.registry == HOMEBREW)
        {
            Some(("cask", pattern)) => asked.application && named(pattern),
            Some(("core", pattern)) => !asked.application && named(pattern),
            _ => named(pattern),
        }
    }

    fn allows(&self, asked: Asked<'_>) -> bool {
        let named = |p: &str| asked.names().any(|name| matches(p, name));
        self.allow.is_empty() || self.allow.iter().any(|p| Self::about(p, asked, named))
    }

    /// What allows the package of this name of another registry.
    fn allows_elsewhere(&self, name: &str) -> Option<String> {
        let mut named = self.allow.iter().filter(|p| !p.contains('*'));
        let found = named.find(|p| p.rsplit_once('/').is_some_and(|(_, n)| n == name))?;
        Some(ferro_security::printable(found, 128))
    }

    /// The pattern that denies a package, and the name of it that this one is about: that of
    /// `node` denies the `node@22` of Homebrew.
    fn denies<'a>(&'a self, asked: Asked<'a>) -> Option<(&'a String, &'a str)> {
        let mut all = asked.names().flat_map(|name| {
            let patterns = self.deny.iter();
            patterns.map(move |pattern| (pattern, name))
        });
        all.find(|(pattern, name)| {
            let named = |p: &str| matches(p, name) || versions::is_named(p, name);
            Self::about(pattern, asked, named)
        })
    }
}

/// A package, as a policy is asked about it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Asked<'a> {
    pub registry: &'a str,
    pub name: &'a str,
    pub version: &'a str,
    /// Something needs it, and nobody asks for it.
    pub needed: bool,
    /// One of the applications of Homebrew, which can have the name of a package.
    pub application: bool,
    /// The other names that Homebrew gave it, now or before.
    pub others: &'a [String],
    /// It is what Homebrew last compiled for Intel Macs.
    pub last_intel: bool,
    /// Who made it is, or will be before it is installed, verified.
    pub attested: bool,
}

impl<'a> Asked<'a> {
    pub(crate) fn installed(package: &'a InstalledPackage) -> Asked<'a> {
        Asked {
            registry: &package.registry,
            name: &package.name,
            version: &package.version,
            needed: !package.explicit,
            application: false,
            others: &[],
            last_intel: false,
            attested: false,
        }
    }

    fn names(self) -> impl Iterator<Item = &'a str> {
        std::iter::once(self.name).chain(self.others.iter().map(String::as_str))
    }

    /// A package of Homebrew. That it is attested is to be said.
    pub(crate) fn brewed(name: &'a str, version: &'a str, needed: bool) -> Asked<'a> {
        Asked {
            registry: HOMEBREW,
            name,
            version,
            needed,
            application: false,
            others: &[],
            last_intel: false,
            attested: false,
        }
    }

    pub(crate) fn application(name: &'a str, version: &'a str, needed: bool) -> Asked<'a> {
        Asked {
            application: true,
            ..Asked::brewed(name, version, needed)
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VersionRules {
    pub allow_prerelease: bool,
    /// Versions refused: `node@21`, `openssl <3`, `xz >=5.6.0, <5.6.2`.
    #[serde(deserialize_with = "version_rules")]
    pub deny: Vec<String>,
    /// Whether what Homebrew last compiled for Intel Macs, which gets no corrections any
    /// more, can be installed when it is asked for (`--last-intel`).
    pub allow_last_intel: bool,
}

impl Default for VersionRules {
    fn default() -> Self {
        VersionRules {
            allow_prerelease: true,
            deny: Vec::new(),
            allow_last_intel: true,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlatformRules {
    /// `x86_64`, `aarch64`; empty: any.
    #[serde(deserialize_with = "processors")]
    pub arch: Vec<String>,
    /// `macos`, `linux`; empty: any.
    #[serde(deserialize_with = "systems")]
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
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "hardening"
    )]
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

impl Policy {
    /// Reads and checks a policy file.
    pub fn parse(text: &str, origin: &str) -> Result<Policy, Error> {
        // It tells what is in the file, which can be that of somebody else.
        let invalid = |problem: String| Error::PolicyFile {
            origin: origin.to_owned(),
            problem: ferro_security::printable(&problem, 1000),
        };
        // One cut short by a full disk or a power cut would allow everything.
        if text.trim().is_empty() {
            return Err(invalid(
                "it is empty. One without rules holds at least a comment".to_owned(),
            ));
        }
        let policy: Policy = toml::from_str(text).map_err(|e| {
            let before = e.span().and_then(|span| text.get(..span.start));
            let line = before.map(|before| format!("line {}: ", before.matches('\n').count() + 1));
            let newer = match e.message().starts_with("unknown field") {
                true => " (`ferro self update`, if it is a rule of a newer FERRO)",
                false => "",
            };
            invalid(format!(
                "{}{}{newer}",
                line.unwrap_or_default(),
                e.message()
            ))
        })?;
        Ok(Policy {
            origin: origin.to_owned(),
            text: text.to_owned(),
            ..policy
        })
    }

    /// The policy of a file, which must be there. It can be a pipe.
    pub fn load(path: &Path) -> Result<Policy, Error> {
        let origin = path.display().to_string();
        let read = std::fs::File::open(path).and_then(|file| {
            let mut text = String::new();
            file.take(MOST + 1).read_to_string(&mut text)?;
            Ok(text)
        });
        match read {
            Ok(text) if text.len() as u64 > MOST => Err(Error::PolicyFile {
                origin,
                problem: "it is too long for a policy (more than 1 MiB)".into(),
            }),
            Ok(text) => Policy::parse(&text, &origin),
            Err(error) => Err(Error::PolicyFile {
                origin,
                problem: format!("it cannot be read ({error})"),
            }),
        }
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }

    /// The same, for the terminal, when the rules are written by the owner of a registry:
    /// without what is not seen.
    pub fn to_show(&self) -> String {
        let mut shown = String::new();
        for line in self.to_toml().lines() {
            let text = line.trim_start();
            shown.push_str(&line[..line.len() - text.len()]);
            shown.push_str(&ferro_security::printable(text, 2_000));
            shown.push('\n');
        }
        shown
    }

    fn unsigned(&self, registry: &str) -> String {
        format!(
            "{} requires signed registries, and `{registry}` is not signed",
            self.named()
        )
    }

    /// Why a package that was installed without a verified build attestation is refused.
    pub(crate) fn unattested(&self, package: &InstalledPackage) -> Option<String> {
        let refused = self.security.require_attestation && package.attestation.is_none();
        refused.then(|| {
            format!(
                "it was installed without a verified build attestation, and {} requires one",
                self.named()
            )
        })
    }

    fn no_builds(&self) -> Option<String> {
        let named = self.named();
        (!self.builds.allow).then(|| format!("{named} does not allow builds from source"))
    }

    fn no_vendor_checksum(&self) -> Option<String> {
        self.security.require_vendor_checksum.then(|| {
            format!(
                "its vendor gives no digest to check it by, and {} requires one (`require_vendor_checksum`)",
                self.named()
            )
        })
    }

    /// Why no service may start, whoever its package is from.
    fn no_services(&self) -> Option<String> {
        (!self.services.allow).then(|| format!("{} does not allow services", self.named()))
    }

    /// Whether it wants the full hardening of services.
    fn hardens(&self) -> bool {
        self.services.hardening.as_deref() == Some("full")
    }

    /// Why no service of Homebrew may start: they run as Homebrew describes them.
    fn no_brew_services(&self) -> Option<String> {
        self.no_services().or_else(|| {
            let level = self.services.hardening.as_deref()?;
            Some(format!(
                "{} requires the {level} hardening of services, and FERRO does not harden those of Homebrew",
                self.named()
            ))
        })
    }

    /// What it refuses, and whom to ask about it.
    pub(crate) fn signed(&self, reason: &str) -> String {
        match &self.contact {
            Some(contact) => format!("{reason}. Ask {contact}"),
            None => reason.to_owned(),
        }
    }

    /// How it is called alone: a file by its path.
    pub(crate) fn called(&self) -> String {
        match self.carried {
            true => self.named(),
            false => self.origin.clone(),
        }
    }

    /// How a refusal calls it.
    pub fn named(&self) -> String {
        match (self.origin.is_empty(), self.carried) {
            (true, _) => "the policy".to_owned(),
            (false, true) => format!("the policy of {}", self.origin),
            (false, false) => format!("the policy {}", self.origin),
        }
    }
}

impl Ferro {
    /// The file of the policy of the environment in use.
    pub fn policy_file(&self) -> PathBuf {
        self.paths.policy_file()
    }

    /// Whether what each policy allows is known. While it is not, nothing is installed nor
    /// started.
    pub fn policy_usable(&self) -> Result<(), Error> {
        let unusable = self.machine_unusable();
        match unusable.or_else(|| self.followed_unusable()) {
            Some(unusable) => Err(unusable),
            None => self.environment_policy_usable(),
        }
    }

    /// The same, of the policy of the environment alone.
    pub(crate) fn environment_policy_usable(&self) -> Result<(), Error> {
        match self.policies.environment.problem() {
            None => Ok(()),
            Some(_) if is_directory(&self.policy_file()) => Err(self.policy_directory()),
            Some(problem) => Err(Error::PolicyFile {
                origin: self.policy_file().display().to_string(),
                problem: format!(
                    "{problem}. `ferro policy apply <file>` replaces it, `ferro policy clear` removes it"
                ),
            }),
        }
    }

    /// Neither replaced nor removed: FERRO does not make one there, nor knows what it holds.
    fn policy_directory(&self) -> Error {
        a_directory(&self.policy_file())
    }

    fn policy_unusable(&self) -> Option<String> {
        self.policy_usable().err().map(|error| error.to_string())
    }

    /// The first refusal of the policies in force, that of the machine first: what one of them
    /// refuses is refused. Each is asked with its own rules alone, `allow_needed` included, and
    /// none is when nobody can tell what one of them allows.
    fn first_refusal(&self, why: impl Fn(&Policy) -> Option<String>) -> Option<String> {
        self.policy_unusable().or_else(|| self.policies.first(why))
    }

    /// Why a policy refuses a package (built from source or not), if one does.
    pub(crate) fn policy_file_refusal(&self, asked: Asked<'_>, build: bool) -> Option<String> {
        self.first_refusal(|policy| self.refusal_under(policy, asked, build))
    }

    /// Why a policy refuses a package for its name and its version alone.
    pub(crate) fn policy_name_refusal(&self, asked: Asked<'_>) -> Option<String> {
        self.first_refusal(|policy| self.refusal_by_name(policy, asked))
    }

    /// Why a policy refuses a package that was installed without a verified build attestation.
    pub(crate) fn unattested(&self, package: &InstalledPackage) -> Option<String> {
        self.first_refusal(|policy| policy.unattested(package))
    }

    /// Why a package that is here because others need it is not to become one asked for: the
    /// list of the packages allowed was not asked about it.
    pub(crate) fn policy_asking_refusal(&self, asked: Asked<'_>) -> Option<String> {
        self.policies.first(|policy| {
            let packages = &policy.packages;
            (packages.allow_needed && !packages.allows(asked)).then(|| {
                format!(
                    "it is here because others need it, and it is not in `packages.allow` of {}",
                    policy.named()
                )
            })
        })
    }

    /// Why a registry is not to be added: nothing could be installed from it, or nobody can
    /// tell.
    pub(crate) fn registry_refusal(&self, registry: &str, signed: bool) -> Option<String> {
        self.first_refusal(|policy| {
            let named = policy.named();
            if let Some(how) = policy.registries.refusal(registry) {
                return Some(format!("it is {how} by {named}"));
            }
            (policy.security.require_signed_registry && !signed)
                .then(|| format!("{named} requires signed registries (`--key`)"))
        })
    }

    fn refusal_under(&self, policy: &Policy, asked: Asked<'_>, build: bool) -> Option<String> {
        if let Some(reason) = self.refusal_by_name(policy, asked) {
            return Some(reason);
        }
        if let Some(reason) = policy.no_builds().filter(|_| build) {
            return Some(reason);
        }
        let registry = asked.registry;
        let signed = || {
            let mut verified = self.registries.verified().iter();
            registry == ferro_registry::OFFICIAL_REGISTRY || verified.any(|(v, _)| v == registry)
        };
        if !policy.security.require_signed_registry || signed() {
            return None;
        }
        // Nobody can tell whether one that is not here is signed.
        let gone = registry != "file"
            && !self.registries.has(registry)
            && self.db.tap(registry).is_ok_and(|tap| tap.is_none());
        Some(match gone {
            true => format!(
                "{} requires signed registries, and `{registry}` is not here (`ferro tap add` adds it)",
                policy.named()
            ),
            false => match self.db.tap(registry) {
                Ok(Some(tap)) if tap.key.is_some() => format!(
                    "{} requires signed registries, and the signature of `{registry}` does not hold any more, or has expired (`ferro tap verify {registry}` says why)",
                    policy.named()
                ),
                _ => policy.unsigned(registry),
            },
        })
    }

    /// Why the policy refuses a package or an application of Homebrew, whose catalog is always
    /// signed, but for the last one for Intel Macs.
    pub(crate) fn brew_refusal(&self, asked: Asked<'_>) -> Option<String> {
        self.first_refusal(|policy| {
            let unsigned = asked.last_intel && policy.security.require_signed_registry;
            self.brew_refusal_under(policy, asked).or_else(|| {
                unsigned.then(|| {
                    format!(
                        "{} requires signed registries, and Homebrew did not sign the last \
                         catalog for Intel Macs, which FERRO made again",
                        policy.named()
                    )
                })
            })
        })
    }

    fn brew_refusal_under(&self, policy: &Policy, asked: Asked<'_>) -> Option<String> {
        if policy.security.require_attestation && !asked.attested {
            let named = policy.named();
            return Some(match asked.application {
                true => format!(
                    "{named} requires a build attestation, and the applications of Homebrew have none"
                ),
                false => format!(
                    "{named} requires a build attestation, and none was verified for this one"
                ),
            });
        }
        self.refusal_by_name(policy, asked)
    }

    /// Why nothing of the tap `tap`, that nobody signs, is let in.
    pub(crate) fn brew_tap_refusal(&self, tap: &str) -> Option<String> {
        if self.config.security.require_signatures {
            return Some(format!(
                "security.require_signatures is on, and nobody signs what {tap} has"
            ));
        }
        self.first_refusal(|policy| {
            policy.security.require_signed_registry.then(|| {
                format!(
                    "{} requires signed registries, and nobody signs what {tap} has",
                    policy.named()
                )
            })
        })
    }

    /// Why the policy refuses an application whose vendor gives no digest.
    pub(crate) fn vendor_refusal(&self) -> Option<String> {
        self.first_refusal(Policy::no_vendor_checksum)
    }

    fn refusal_by_name(&self, policy: &Policy, asked: Asked<'_>) -> Option<String> {
        let Asked {
            registry,
            name,
            version,
            needed,
            application,
            ..
        } = asked;
        let whose = |rule: &str, called: &str| match called == name {
            true => format!("`{rule}`"),
            false => format!("`{rule}`: {called} is another of its names"),
        };
        let named = policy.named();
        let platform = self.platform.to_string();
        let (os, arch) = platform.split_once(' ').unwrap_or((&platform, ""));
        if !policy.platforms.arch.is_empty() && !policy.platforms.arch.iter().any(|a| a == arch) {
            return Some(format!(
                "{named} allows only the processors {}, and this machine is {arch}",
                policy.platforms.arch.join(", ")
            ));
        }
        if !policy.platforms.os.is_empty() && !policy.platforms.os.iter().any(|o| o == os) {
            return Some(format!(
                "{named} allows only the systems {}, and this machine runs {os}",
                policy.platforms.os.join(", ")
            ));
        }
        if let Some(how) = policy.registries.refusal(registry) {
            return Some(format!("its registry `{registry}` is {how} by {named}"));
        }
        let packages = &policy.packages;
        if let Some((pattern, called)) = packages.denies(asked) {
            let rule = whose(pattern, called);
            return Some(format!("{name} is denied by {named} ({rule})"));
        }
        if !packages.allows(asked) && !(needed && packages.allow_needed) {
            let hint = match needed {
                true => {
                    "; `allow_needed = true` under `[packages]` lets in what the packages asked for need"
                }
                false => "",
            };
            // Its name alone would be in the file.
            let (called, other) = match packages.allows_elsewhere(name) {
                Some(other) => {
                    let cask = if application { "cask/" } else { "" };
                    let how = match needed {
                        true => String::new(),
                        false => format!(" (`ferro install {other}`)"),
                    };
                    (
                        format!("{registry}/{cask}{name}"),
                        format!(", which has `{other}`{how}"),
                    )
                }
                None => (name.to_owned(), String::new()),
            };
            return Some(format!(
                "{called} is not in `packages.allow` of {named}{other}{hint}"
            ));
        }
        if asked.last_intel && !policy.versions.allow_last_intel {
            return Some(format!(
                "{named} does not allow what Homebrew last compiled for Intel Macs, which gets \
                 no corrections any more"
            ));
        }
        if !policy.versions.allow_prerelease
            && versions::is_prerelease(version, registry == HOMEBREW)
        {
            return Some(format!(
                "{version} is a pre-release, which {named} does not allow"
            ));
        }
        for rule in &policy.versions.deny {
            let Some(parsed) = VersionRule::parse(rule) else {
                continue;
            };
            for called in asked.names() {
                match parsed.covers(called, version, registry == HOMEBREW) {
                    Covers::No => {}
                    Covers::Yes => {
                        let rule = whose(rule, called);
                        return Some(format!("{name} {version} is denied by {named} ({rule})"));
                    }
                    Covers::Unknown => {
                        let rule = whose(rule, called);
                        return Some(format!(
                            "`{version}` does not tell which version of {name} it is, and {named} denies some ({rule})"
                        ));
                    }
                }
            }
        }
        None
    }

    /// Writes `policy`, as it was given, as the policy of the environment in use.
    /// Returns where, and what could not be kept of the file that was there: its owner, its
    /// access list, its attributes.
    pub fn policy_apply(&mut self, policy: &Policy) -> Result<(PathBuf, Vec<String>), Error> {
        self.lock()?;
        let file = self.policy_file();
        if file.is_dir() {
            return Err(self.policy_directory());
        }
        // What is in force is what is written.
        let written = Policy::parse(&policy.text, &file.display().to_string())?;
        // A link to a file that several homes share, or that is kept elsewhere, stays one.
        let real = std::fs::canonicalize(&file);
        let lost = shared::write(real.as_deref().unwrap_or(&file), &policy.text)?;
        self.policies.environment = InForce::Read(written);
        self.policy_changed("policy-apply", Some(&format!("from {}", policy.origin)));
        Ok((file, lost))
    }

    /// Removes the policy: the default rules again.
    pub fn policy_clear(&mut self) -> Result<bool, Error> {
        self.lock()?;
        let file = self.policy_file();
        if is_directory(&file) {
            return Err(self.policy_directory());
        }
        let existed = match std::fs::remove_file(&file) {
            Ok(()) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(source) => {
                return Err(Error::Io {
                    action: "remove",
                    path: file.display().to_string(),
                    source,
                });
            }
        };
        self.policies.environment = InForce::Absent;
        if existed {
            self.policy_changed("policy-clear", None);
        }
        Ok(existed)
    }

    /// Leaves a line in the history. The change is made already: that it could not be
    /// written there does not undo it.
    fn policy_changed(&self, action: &str, detail: Option<&str>) {
        let noted = (self.db.begin(action, "policy.toml", ""))
            .and_then(|id| self.db.finish(id, TransactionStatus::Committed, detail));
        if let Err(error) = noted {
            tracing::warn!("the change of policy is not in the history: {error}");
        }
    }

    /// How the build attestations are looked for, by the settings or by a stricter policy, and
    /// what asks for them.
    pub(crate) fn attestations(&self) -> (Attestations, String) {
        let required = |policy: &Policy| {
            let required = policy.security.require_attestation;
            required.then(|| format!("{} requires one", policy.named()))
        };
        match self.policies.first(required) {
            Some(required_by) => (Attestations::Required, required_by),
            None => (
                self.config.security.attestations,
                "security.attestations is `required`".to_owned(),
            ),
        }
    }

    /// Why a service that this system does not harden fully may not start: `None` when no
    /// policy wants it.
    pub(crate) fn policy_not_hardened(&self) -> Option<String> {
        self.policies.first(|policy| {
            policy.hardens().then(|| {
                format!(
                    "{} requires the full hardening of services, which this system does not give",
                    policy.named()
                )
            })
        })
    }

    /// Why the service of a package of FERRO's registries may not start, by the policies.
    pub(crate) fn policy_service_refusal(&self) -> Option<String> {
        let less = self.config.services.hardening != ferro_config::ServiceHardening::Full;
        self.first_refusal(|policy| {
            policy.no_services().or_else(|| {
                (policy.hardens() && less).then(|| {
                    format!(
                        "{} requires the full hardening of services (`ferro config set services.hardening full`)",
                        policy.named()
                    )
                })
            })
        })
    }

    /// The same for a package of Homebrew.
    pub(crate) fn brew_service_refusal(&self) -> Option<String> {
        self.first_refusal(Policy::no_brew_services)
    }
}
