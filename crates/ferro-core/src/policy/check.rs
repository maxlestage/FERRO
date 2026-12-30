//! What is here, judged by a policy: `ferro policy test` and `apply`, `ferro doctor`, and the
//! end of `ferro audit`.

use ferro_brew::Keg;
use ferro_brew::service::State as BrewState;
use ferro_model::InstalledPackage;
use serde::Serialize;

use super::{Asked, HOMEBREW, Names, Policy};
use crate::brewcask::{has_digest, wanted_languages};
use crate::services::breaks;
use crate::{Error, Ferro};

/// Something here that the policy would refuse.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Violation {
    pub package: String,
    pub version: String,
    /// `homebrew` for the packages and the applications of Homebrew.
    pub registry: String,
    pub reason: String,
    /// The file of the policy that refuses it.
    pub policy: String,
}

/// Something here of which nobody can tell whether it follows the policy.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct NotJudged {
    pub package: String,
    pub reason: String,
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct PolicyCheck {
    pub violations: Vec<Violation>,
    pub not_judged: Vec<NotJudged>,
}

impl PolicyCheck {
    /// The names of what breaks the policy, each once.
    pub fn names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = Vec::new();
        for violation in &self.violations {
            if !names.contains(&violation.package.as_str()) {
                names.push(&violation.package);
            }
        }
        names
    }

    fn breaks(
        &mut self,
        policy: &Policy,
        (registry, name, version): (&str, &str, &str),
        reason: &str,
    ) {
        self.violations.push(Violation {
            package: name.to_owned(),
            version: version.to_owned(),
            registry: registry.to_owned(),
            reason: policy.signed(reason),
            policy: policy.origin.clone(),
        });
    }

    /// Said once, whatever the number of policies.
    fn unknown(&mut self, package: &str, reason: String) {
        let package = package.to_owned();
        let unknown = NotJudged { package, reason };
        if !self.not_judged.contains(&unknown) {
            self.not_judged.push(unknown);
        }
    }
}

/// What is said of a version kept beside the one in use.
fn beside(reason: String) -> String {
    format!("kept beside the version in use: {reason}")
}

impl Ferro {
    /// All that is here and that a policy (each of those in force, or `candidate` alone)
    /// refuses: the packages of FERRO's registries, those of Homebrew whoever installed them,
    /// its applications, the versions kept beside, and the services started. What two of them
    /// refuse is there for each.
    pub fn policy_check(&self, candidate: Option<&Policy>) -> Result<PolicyCheck, Error> {
        let mut check = PolicyCheck::default();
        if let Some(policy) = candidate {
            self.check_policy_on(policy, &mut check)?;
            return Ok(check);
        }
        self.policy_usable()?;
        for policy in self.policies() {
            self.check_policy_on(policy, &mut check)?;
        }
        Ok(check)
    }

    fn check_policy_on(&self, policy: &Policy, check: &mut PolicyCheck) -> Result<(), Error> {
        let refused = |package: &InstalledPackage| {
            self.refusal_under(policy, Asked::installed(package), package.built)
                .or_else(|| policy.unattested(package))
        };
        for package in self.db.all_installed()? {
            if let Some(reason) = refused(&package) {
                let about = (&*package.registry, &*package.name, &*package.version);
                check.breaks(policy, about, &reason);
            }
        }
        for kept in self.db.all_kept()? {
            if let Some(reason) = refused(&kept) {
                let about = (&*kept.registry, &*kept.name, &*kept.version);
                check.breaks(policy, about, &beside(reason));
            }
        }
        // The managers of services are asked about each: only when a rule is about them.
        let services = policy.no_services().is_some() || policy.services.hardening.is_some();
        if services {
            self.check_services(policy, check)?;
        }
        if self.brew_enabled()
            && let Err(error) = self.check_homebrew(policy, services, check)
        {
            let reason = format!("what Homebrew has here cannot be read: {error}");
            check.unknown(HOMEBREW, reason);
        }
        Ok(())
    }

    /// What of Homebrew's breaks the policies in force: nothing on a system it publishes
    /// nothing for.
    pub fn policy_check_homebrew(&self) -> Result<PolicyCheck, Error> {
        let mut check = PolicyCheck::default();
        if self.brew_enabled() && self.policy_usable().is_ok() {
            for policy in self.policies() {
                match self.check_homebrew(policy, false, &mut check) {
                    Ok(()) | Err(Error::NoHomebrew) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(check)
    }

    fn check_services(&self, policy: &Policy, check: &mut PolicyCheck) -> Result<(), Error> {
        for service in self.services()? {
            if service.state == ferro_services::State::Stopped.to_string() {
                continue;
            }
            let less = policy.hardens() && service.hardening.as_deref() != Some("full");
            let reason = policy.no_services().or_else(|| {
                less.then(|| format!("{} requires the full hardening of services", policy.named()))
            });
            if let Some(reason) = reason {
                let package = self.db.installed(&service.package)?;
                let registry = package.map_or_else(String::new, |p| p.registry);
                let about = (&*registry, &*service.package, &*service.version);
                check.breaks(policy, about, &breaks(&service.package, &reason));
            }
        }
        Ok(())
    }

    /// Why the policy refuses a version of a package of Homebrew that is here, in use or not.
    pub(crate) fn keg_refusal(&self, keg: &Keg) -> Option<String> {
        self.first_refusal(|policy| {
            self.keg_refusal_under(policy, keg)
                .or_else(|| policy.unknown_origin(keg))
        })
    }

    /// Its own receipt says where it comes from and how it was made: that of another version
    /// says nothing of this one.
    fn keg_refusal_under(&self, policy: &Policy, keg: &Keg) -> Option<String> {
        let receipt = keg.receipt().unwrap_or_default();
        // What another tap or a file gave is not what Homebrew signs.
        let source = match receipt.from_file() {
            true => Some("file".to_owned()),
            false => receipt.tap().filter(|tap| *tap != "homebrew/core"),
        };
        // Homebrew renames its own packages, and not those of another source.
        let others = match source {
            None => self.brew_other_names(&[policy], &keg.name, false),
            Some(_) => Vec::new(),
        };
        let asked = Asked {
            others: &others,
            last_intel: source.is_none()
                && !policy.versions.allow_last_intel
                && self.brew_is_last(keg),
            attested: !policy.security.require_attestation || self.brew_made_by(keg).is_some(),
            ..Asked::brewed(&keg.name, &keg.version, !receipt.on_request())
        };
        let compiled = receipt.says("poured_from_bottle") == Some(false);
        self.brew_refusal_under(policy, asked)
            .or_else(|| policy.source_refusal(source.as_deref()?))
            .or_else(|| policy.no_builds().filter(|_| compiled))
    }

    fn check_homebrew(
        &self,
        policy: &Policy,
        services: bool,
        check: &mut PolicyCheck,
    ) -> Result<(), Error> {
        let prefix = self.brew_place()?.prefix;
        let not_judged = |check: &mut PolicyCheck, keg: &Keg| {
            if let Some(why) = policy.unknown_origin(keg) {
                let reason = format!("of its version {}, {why}", keg.version);
                check.unknown(&keg.name, reason);
            }
        };
        for package in prefix.all() {
            let Keg { name, version, .. } = &package.keg;
            if let Some(reason) = self.keg_refusal_under(policy, &package.keg) {
                check.breaks(policy, (HOMEBREW, name, version), &reason);
            } else {
                not_judged(check, &package.keg);
            }
            for version in &package.others {
                let kept = prefix.keg(name, version);
                if let Some(reason) = self.keg_refusal_under(policy, &kept) {
                    check.breaks(policy, (HOMEBREW, name, version), &beside(reason));
                } else {
                    not_judged(check, &kept);
                }
            }
        }
        let casks = Self::casks_in(&prefix);
        for cask in &casks {
            let version = cask.version.as_deref().unwrap_or("?");
            let source = match cask.from_file {
                true => Some("file".to_owned()),
                // The taps of Homebrew have no capital.
                false => (cask.tap.as_ref())
                    .map(|tap| tap.to_lowercase())
                    .filter(|tap| *tap != "homebrew/cask"),
            };
            let others = match source {
                None => self.brew_other_names(&[policy], &cask.token, true),
                Some(_) => Vec::new(),
            };
            let asked = Asked {
                others: &others,
                ..Asked::application(&cask.token, version, !cask.on_request)
            };
            let refused = self
                .brew_refusal_under(policy, asked)
                .or_else(|| policy.source_refusal(source.as_deref()?));
            if let Some(reason) = refused {
                check.breaks(policy, (HOMEBREW, &cask.token, version), &reason);
            }
        }
        if let Some(reason) = policy.no_vendor_checksum() {
            let index = self.brew_known()?;
            for cask in &casks {
                let languages =
                    wanted_languages(self.brew_settings(), !cfg!(target_os = "macos"), Some(cask));
                let version = cask.version.as_deref().unwrap_or("?");
                // Homebrew does not write down whether there was one: its catalog knows, for
                // the version it has now.
                let entry = match index.as_ref().filter(|_| cask.is_published()) {
                    Some(index) => index.cask(&cask.token)?.filter(|c| c.version == version),
                    None => None,
                };
                match entry.map(|entry| entry.localised(&languages)).transpose()? {
                    Some(entry) if has_digest(&entry) => {}
                    Some(_) => {
                        check.breaks(policy, (HOMEBREW, &cask.token, version), &reason);
                    }
                    None => check.unknown(
                        &cask.token,
                        format!(
                            "the catalog of Homebrew here does not have its version {version}, nor whether its vendor gave a digest"
                        ),
                    ),
                }
            }
        }
        if services && let Some(reason) = policy.no_brew_services() {
            for service in self.brew_services()? {
                let runs = matches!(service.state, BrewState::Running { .. });
                if runs || service.registered.is_some() {
                    let about = (HOMEBREW, &*service.name, &*service.version);
                    check.breaks(policy, about, &breaks(&service.name, &reason));
                }
            }
        }
        Ok(())
    }
}

impl Policy {
    /// Why nobody can tell whether it lets in a version of Homebrew: a rule is about where it
    /// comes from, or how it was made, and its receipt cannot be read.
    fn unknown_origin(&self, keg: &Keg) -> Option<String> {
        let asked = self.registries != Names::default()
            || self.security.require_signed_registry
            || !self.builds.allow;
        let unread = keg.path.join(ferro_brew::receipt::FILE).is_file() && keg.receipt().is_none();
        (asked && unread).then(|| {
            format!(
                "the receipt cannot be read: nobody can tell where it comes from nor how it was made, which {} asks",
                self.named()
            )
        })
    }

    /// Why it refuses what Homebrew has from `source`: another tap (`acme/tools`), or a file.
    fn source_refusal(&self, source: &str) -> Option<String> {
        match self.registries.refusal(source) {
            Some(how) => Some(format!(
                "it comes from `{source}`, which is {how} by {}",
                self.named()
            )),
            None => (self.security.require_signed_registry).then(|| self.unsigned(source)),
        }
    }
}
