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
use ferro_downloader::{DownloadError, Downloader, Mirror};
use ferro_model::Formula;
use ferro_security::Sha256Hex;

use crate::selfupdate::Signer;
use crate::{Error, Ferro};

/// The artifact a step installs: its address, its digest, and where its formula
/// says its attestation is.
pub(crate) fn artifact_of(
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

        // Kept once fetched (and brought by portable bundles): verified again, offline,
        // each time it is used.
        let kept = self.attestation_file(sha256);
        let file = self.paths.tmp().join(format!("attestation-{sha256}.json"));
        let keep = |text: &str| {
            if let Some(parent) = kept.parent()
                && std::fs::create_dir_all(parent).is_ok()
            {
                let _ = std::fs::write(&kept, text);
            }
        };
        let judge = |repository: Option<&str>, text: &str| {
            let bytes = || self.artifact_bytes(url, sha256, downloader);
            judge(repository, sha256, text, bytes)
        };
        let project = project_of(formula, url);
        let made = url.starts_with(ferro_model::MADE_AT);
        let declared = match made {
            true => project.as_deref(),
            false => formula.package.repository.as_deref(),
        };
        let unanswered = |error: DownloadError| -> Result<Option<String>, Error> {
            if mode == Attestations::Required {
                return Err(error.into());
            }
            tracing::warn!(
                package = name,
                "its attestation could not be fetched: {error}"
            );
            Ok(None)
        };
        let judged = if let Ok(text) = std::fs::read_to_string(&kept) {
            judge(declared, &text)?
        } else {
            // What a mirror has is taken, and kept, when it proves what was to be. Anything
            // else is what whoever writes there made of it: the project is asked.
            let mirrored = Mirror::attestation(sha256);
            let mirrored = downloader.from_mirror(&mirrored, LARGEST, &file)?;
            let mirrored = mirrored.and_then(|_| std::fs::read_to_string(&file).ok());
            let mirrored = mirrored.map(|text| (judge(project.as_deref(), &text), text));
            match mirrored {
                Some((Ok(proof @ Judged::By(_)), text)) if project.is_some() => {
                    keep(&text);
                    proof
                }
                mirrored => {
                    let answer = downloader.download(&place, &file, &mut |_, _| {});
                    let text = std::fs::read_to_string(&file).unwrap_or_default();
                    let _ = std::fs::remove_file(&file);
                    match (answer, mirrored) {
                        (Ok(_), _) => {
                            keep(&text);
                            judge(declared, &text)?
                        }
                        (Err(DownloadError::Status { status: 404, .. }), _) => {
                            return missing(format!("{place} has none for it"));
                        }
                        (Err(error @ DownloadError::Stopped), _) => return Err(error.into()),
                        // Nobody else says anything of it: a false one is refused, as if it came
                        // from the project.
                        (Err(_), Some((Ok(Judged::False(problem)), _))) => Judged::False(format!(
                            "{problem} (the one of the mirror: {place} could not be asked)"
                        )),
                        (Err(_), Some((Ok(Judged::Nothing), _))) => {
                            return missing(format!(
                                "the mirror has none for it, and {place} could not be asked"
                            ));
                        }
                        (Err(error), _) => return unanswered(error),
                    }
                }
            }
        };
        let _ = std::fs::remove_file(&file);

        let attestation = match judged {
            Judged::By(attestation) if made && !Signer::of_packages().made(&attestation) => {
                return Err(Error::Attestation {
                    name: name.to_owned(),
                    problem: format!(
                        "it is signed by {attestation}, not by what compiles the packages of FERRO"
                    ),
                });
            }
            Judged::By(attestation) => attestation,
            Judged::Nothing => return missing(format!("{place} had none for it")),
            Judged::Unread => {
                return missing(format!(
                    "the attestations of {place} cannot be checked by FERRO"
                ));
            }
            Judged::Garbled => {
                return missing(format!("{place} answered something FERRO cannot read"));
            }
            Judged::False(problem) => {
                return Err(Error::Attestation {
                    name: name.to_owned(),
                    problem,
                });
            }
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
        let downloaded = downloader.known(url, &digest, &file, &mut |_, _| {})?;
        let bytes = std::fs::read(&file).map_err(|e| io(&file, e));
        let _ = std::fs::remove_file(&file);
        if downloaded.sha256 != digest {
            return Ok(None);
        }
        bytes.map(Some)
    }
}

/// What the attestations of an artifact come to.
enum Judged {
    By(Box<Attestation>),
    /// There is none.
    Nothing,
    /// None that FERRO can check.
    Unread,
    /// It is not something FERRO can read.
    Garbled,
    /// One is false, or none is of the project of the formula: it stops everything.
    False(String),
}

/// The repository an artifact is to come from: the one its formula declares, else the one that
/// its address is of. That of FERRO for what it compiled itself.
pub(crate) fn project_of(formula: &Formula, url: &str) -> Option<String> {
    if url.starts_with(ferro_model::MADE_AT) {
        return Some(Signer::of_packages().repository);
    }
    let of_address = || {
        let path = url.strip_prefix("https://github.com/")?;
        let mut parts = path.splitn(3, '/');
        let (owner, name) = (parts.next()?, parts.next()?);
        parts.next()?;
        Some(format!("https://github.com/{owner}/{name}"))
    };
    formula.package.repository.clone().or_else(of_address)
}

/// `repository`: the one the artifact is to come from, when it is known.
/// `bytes`: the artifact itself, which some attestations need.
fn judge(
    repository: Option<&str>,
    sha256: &str,
    text: &str,
    bytes: impl FnOnce() -> Result<Option<Vec<u8>>, Error>,
) -> Result<Judged, Error> {
    let trust = TrustRoot::sigstore();
    let Some(digests) = Digests::sha256_hex(sha256) else {
        return Ok(Judged::False("its formula has no valid SHA-256".to_owned()));
    };
    let Ok((mut verified, mut problems)) = ferro_attest::verify_all(text, &digests, &trust) else {
        return Ok(Judged::Garbled);
    };
    if verified.is_empty() && problems.is_empty() {
        return Ok(Judged::Nothing);
    }
    // npm names the SHA-512 of its packages: the artifact itself tells it.
    if verified.is_empty()
        && problems
            .iter()
            .any(|p| matches!(p, AttestError::OtherArtifact))
        && let Some(bytes) = bytes()?
    {
        (verified, problems) =
            ferro_attest::verify_all(text, &Digests::of(&bytes), &trust).unwrap_or_default();
    }
    // A false attestation stops everything, whatever the setting; one FERRO
    // cannot read is only not verified.
    if let Some(problem) = problems.into_iter().find(|p| {
        matches!(p, AttestError::Invalid(_))
            || (verified.is_empty() && matches!(p, AttestError::OtherArtifact))
    }) {
        return Ok(Judged::False(problem.to_string()));
    }
    if verified.is_empty() {
        return Ok(Judged::Unread);
    }
    let attestation = match repository {
        Some(repository) => match verified.iter().find(|a| a.from_repository(repository)) {
            Some(attestation) => attestation.clone(),
            None => {
                return Ok(Judged::False(format!(
                    "it was built in {}, not in {repository}, the repository its formula declares",
                    built_in(&verified[0])
                )));
            }
        },
        None => verified.swap_remove(0),
    };
    Ok(Judged::By(Box::new(attestation)))
}

/// What the attestations of a file of a mirror come to.
pub(crate) enum Proof {
    Good,
    /// There is none.
    Nothing,
    /// It is not something FERRO can check.
    Unread,
    False(String),
}

/// What `text`, the attestations of the file `artifact`, comes to. `repository`: the one it is
/// to come from, when it is known.
pub(crate) fn proof(
    repository: Option<&str>,
    sha256: &str,
    text: &str,
    artifact: &std::path::Path,
) -> Proof {
    let bytes = || Ok(std::fs::read(artifact).ok());
    match judge(repository, sha256, text, bytes) {
        Ok(Judged::By(_)) => Proof::Good,
        Ok(Judged::Nothing) => Proof::Nothing,
        Ok(Judged::Unread | Judged::Garbled) => Proof::Unread,
        Ok(Judged::False(problem)) => Proof::False(problem),
        Err(error) => Proof::False(error.to_string()),
    }
}

/// The largest answer of a mirror that is read.
const LARGEST: usize = 64 * 1024 * 1024;

fn built_in(attestation: &Attestation) -> String {
    attestation
        .repository
        .clone()
        .unwrap_or_else(|| attestation.signer.clone())
}
