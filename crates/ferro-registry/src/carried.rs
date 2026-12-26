//! The policy that a registry carries for those who follow it (`ferro policy follow`): one
//! file, `formulas/RULES.policy`, signed with the formulas. Adding the registry does nothing
//! with it. What it says is the matter of `ferro-core`: here is where it is, and whose keys
//! signed it.

use std::path::Path;

use ferro_security::hash_reader;

use crate::manifest::{self, TrustError, Verified};

/// Where it is, from the root of a registry. Neither a `.toml` nor in the directory of a
/// package, and in capitals, for the reasons of [`crate::projects::PLACE`].
pub const PLACE: &str = "formulas/RULES.policy";

/// The delegation that signs the file of the registry in `directory`, when it is not the keys
/// of the registry: one of every package.
pub fn delegation(directory: &Path) -> Option<String> {
    manifest::declared_delegation(directory, manifest::package_of(PLACE))
}

/// Whether a delegation of `packages` signs it.
pub fn is_in(packages: &[String]) -> bool {
    manifest::covers(packages, manifest::package_of(PLACE))
}

/// The text of the file of the registry in `directory`, if there is one, whoever signed it:
/// for whoever writes it.
pub fn text_of(directory: &Path) -> Result<Option<String>, String> {
    crate::read_if_there(&directory.join(PLACE), crate::LARGEST)
}

/// The text that the keys of the registry in `directory` signed, as `verified` says of it. One
/// that a delegate signed is refused: it was given packages, and not the rules of everybody.
pub fn signed_text(directory: &Path, verified: &Verified) -> Result<Option<String>, String> {
    let Some(text) = text_of(directory).map_err(|problem| format!("{PLACE}: {problem}"))? else {
        return Ok(None);
    };
    let Some(signed) = &verified.policy else {
        return Err(not_by(&delegation(directory).unwrap_or_default()));
    };
    let digest = hash_reader(text.as_bytes()).map_err(|e| e.to_string())?;
    match digest.as_str().eq_ignore_ascii_case(signed) {
        true => Ok(Some(text)),
        // Since it was verified.
        false => Err(TrustError::Changed(PLACE.to_owned()).to_string()),
    }
}

/// Why the policy of a registry that delegates every package to `name` is none to follow.
pub fn not_by(name: &str) -> String {
    format!(
        "{PLACE} is signed by the delegation `{name}`, which has every package, and not by the keys of the registry: a policy goes in a registry of its own"
    )
}
