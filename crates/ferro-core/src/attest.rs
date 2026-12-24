//! Build attestations: before anything is installed, the attestation of each
//! artifact is looked for where its project publishes it (or where its formula
//! says), verified offline against Sigstore's roots of trust shipped in FERRO, and
//! compared with the repository the formula declares.
//!
//! `security.attestations`: `check` (the default) verifies those that exist and
//! stops at a false one; `required` refuses an artifact without a verified one;
//! `off` does not look.

use ferro_attest::{AttestError, Attestation, Digests, TrustRoot};
use ferro_cache::ArtifactCache;
use ferro_config::Attestations;
use ferro_downloader::{DownloadError, Downloader};
use ferro_model::Formula;
use ferro_security::Sha256Hex;

use crate::{Error, Ferro};

/// The artifact a step installs: its address, its digest, and where its formula
/// says its attestation is.
fn artifact_of(
    ferro: &Ferro,
    formula: &Formula,
    build: bool,
) -> Option<(String, String, Option<String>)> {
    if build {
        let source = formula.source.as_ref()?;
        Some((
            source.url.clone()?,
            source.sha256.clone()?,
            source.attestation.clone(),
        ))
    } else {
        let binary = formula.binary_for(ferro.platform)?;
        Some((
            binary.url.clone(),
            binary.sha256.clone(),
            binary.attestation.clone(),
        ))
    }
}

impl Ferro {
    /// Where the attestations of an artifact are kept once fetched.
    pub(crate) fn attestation_file(&self, sha256: &str) -> std::path::PathBuf {
        self.paths
            .cache()
            .join("attestations")
            .join(format!("{}.json", sha256.to_ascii_lowercase()))
    }

    /// Whether the attestations of the artifact `formula` installs were fetched before.
    pub(crate) fn has_attestation(&self, formula: &Formula, build: bool) -> bool {
        artifact_of(self, formula, build)
            .is_some_and(|(_, sha256, _)| self.attestation_file(&sha256).is_file())
    }

    /// The verified attestation of the artifact `formula` installs (built from
    /// source or not), as recorded with the package (JSON). `None` when there is
    /// none to verify and the configuration does not require one.
    pub(crate) fn attest(
        &self,
        formula: &Formula,
        build: bool,
        downloader: &Downloader,
    ) -> Result<Option<String>, Error> {
        match artifact_of(self, formula, build) {
            Some(artifact) => self.attest_artifact(formula, &artifact, downloader),
            None => Ok(None),
        }
    }

    /// The same, for one of the artifacts of `formula`: its address, its digest, and where
    /// the formula says its attestation is.
    pub(crate) fn attest_artifact(
        &self,
        formula: &Formula,
        (url, sha256, declared): &(String, String, Option<String>),
        downloader: &Downloader,
    ) -> Result<Option<String>, Error> {
        let (mode, required_by) = self.attestations();
        if mode == Attestations::Off {
            return Ok(None);
        }
        let name = formula.package.name.as_str();
        let missing = |reason: String| -> Result<Option<String>, Error> {
            if mode == Attestations::Required {
                Err(Error::NotAttested {
                    name: name.to_owned(),
                    reason,
                    required_by: required_by.clone(),
                })
            } else {
                tracing::info!(package = name, "no build attestation: {reason}");
                Ok(None)
            }
        };
        let declared = declared.clone();
        let Some(place) = declared.or_else(|| ferro_attest::published_at(url, sha256)) else {
            return missing(
                "its project publishes none where FERRO looks (GitHub, npm, PyPI) and its formula names none".to_owned(),
            );
        };

        // The attestations, downloaded and read.
        // Kept once fetched (and brought by portable bundles): verified again, offline,
        // each time it is used.
        let kept = self.attestation_file(sha256);
        let file = self.paths.tmp().join(format!("attestation-{sha256}.json"));
        let fetched = match std::fs::read_to_string(&kept) {
            Ok(text) => Ok(text),
            Err(_) => downloader.download(&place, &file, &mut |_, _| {}).map(|_| {
                let text = std::fs::read_to_string(&file).unwrap_or_default();
                let _ = std::fs::remove_file(&file);
                if let Some(parent) = kept.parent()
                    && std::fs::create_dir_all(parent).is_ok()
                {
                    let _ = std::fs::write(&kept, &text);
                }
                text
            }),
        };
        let text = match fetched {
            Ok(text) => text,
            Err(DownloadError::Status { status: 404, .. }) => {
                return missing(format!("{place} has none for it"));
            }
            Err(error) => {
                if mode == Attestations::Required {
                    return Err(error.into());
                }
                tracing::warn!(
                    package = name,
                    "its attestation could not be fetched: {error}"
                );
                return Ok(None);
            }
        };

        let trust = TrustRoot::sigstore();
        let refused = |problem: AttestError| Error::Attestation {
            name: name.to_owned(),
            problem: problem.to_string(),
        };
        let digests = Digests::sha256_hex(sha256).ok_or_else(|| Error::Attestation {
            name: name.to_owned(),
            problem: "its formula has no valid SHA-256".to_owned(),
        })?;
        let Ok((mut verified, mut problems)) = ferro_attest::verify_all(&text, &digests, &trust)
        else {
            return missing(format!("{place} answered something FERRO cannot read"));
        };
        // npm names the SHA-512 of its packages: the artifact itself tells it.
        if verified.is_empty()
            && problems
                .iter()
                .any(|p| matches!(p, AttestError::OtherArtifact))
            && let Some(bytes) = self.artifact_bytes(url, sha256, downloader)?
        {
            (verified, problems) =
                ferro_attest::verify_all(&text, &Digests::of(&bytes), &trust).unwrap_or_default();
        }
        // A false attestation stops everything, whatever the setting; one FERRO
        // cannot read is only not verified.
        if let Some(problem) = problems.into_iter().find(|p| {
            matches!(p, AttestError::Invalid(_))
                || (verified.is_empty() && matches!(p, AttestError::OtherArtifact))
        }) {
            return Err(refused(problem));
        }
        if verified.is_empty() {
            return missing(format!(
                "the attestations of {place} cannot be checked by FERRO"
            ));
        }
        let attestation = match &formula.package.repository {
            Some(repository) => verified
                .iter()
                .find(|a| a.from_repository(repository))
                .cloned()
                .ok_or_else(|| Error::Attestation {
                    name: name.to_owned(),
                    problem: format!(
                        "it was built in {}, not in {repository}, the repository its formula declares",
                        built_in(&verified[0])
                    ),
                })?,
            None => verified.swap_remove(0),
        };
        tracing::info!(package = name, %attestation, "build attestation verified");
        Ok(Some(serde_json::to_string(&attestation).map_err(|e| {
            Error::Attestation {
                name: name.to_owned(),
                problem: e.to_string(),
            }
        })?))
    }

    /// The bytes of an artifact: from the cache, or downloaded and verified.
    fn artifact_bytes(
        &self,
        url: &str,
        sha256: &str,
        downloader: &Downloader,
    ) -> Result<Option<Vec<u8>>, Error> {
        let Ok(digest) = Sha256Hex::parse(sha256) else {
            return Ok(None);
        };
        let io = |path: &std::path::Path, source| Error::Io {
            action: "read",
            path: path.display().to_string(),
            source,
        };
        if self.config.cache.enabled
            && let Some(path) = ArtifactCache::new(self.paths.cache()).lookup(&digest)
        {
            return std::fs::read(&path).map(Some).map_err(|e| io(&path, e));
        }
        let file = self.paths.tmp().join(format!("attested-{sha256}"));
        let downloaded = downloader.download(url, &file, &mut |_, _| {})?;
        let bytes = std::fs::read(&file).map_err(|e| io(&file, e));
        let _ = std::fs::remove_file(&file);
        if downloaded.sha256 != digest {
            return Ok(None);
        }
        bytes.map(Some)
    }
}

fn built_in(attestation: &Attestation) -> String {
    attestation
        .repository
        .clone()
        .unwrap_or_else(|| attestation.signer.clone())
}
