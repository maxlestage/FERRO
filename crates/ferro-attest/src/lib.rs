//! Build attestations of artifacts, verified offline.
//!
//! Projects that build their releases in a CI publish attestations signed through
//! Sigstore: GitHub (`actions/attest`), npm (`--provenance`) and PyPI (PEP 740). An
//! attestation says which workflow, in which repository and from which commit,
//! produced an artifact with a given digest. FERRO checks it entirely here, with
//! the roots of trust of Sigstore's public instance shipped inside FERRO:
//!
//! 1. the certificate of the signer was issued by Sigstore's certificate authority
//!    (Fulcio), for signing code, and was valid when the signature was logged;
//! 2. the signature of the statement (or of the artifact) is the certificate's;
//! 3. the transparency log (Rekor) holds it: its signed promise, which dates it,
//!    and its proof of inclusion up to a checkpoint signed by the log when the
//!    bundle has one; the entry is about this very signature;
//! 4. the statement is about this artifact: one of its subjects has its digest.
//!
//! What the certificate says (repository, workflow, commit, runner) is returned:
//! the caller compares it with what the formula declares.

mod bundle;
mod cert;
mod der;
mod log;
mod sct;

use std::fmt;

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub use bundle::{Bundle, parse};
use bundle::{Content, Entry};
use cert::{Certificate, PublicKey};

/// The roots of trust of Sigstore's public instance (its `trusted_root.json`, from
/// github.com/sigstore/root-signing), as FERRO ships them.
const TRUSTED_ROOT: &str = include_str!("trusted_root.json");

#[derive(Debug, thiserror::Error)]
pub enum AttestError {
    #[error("the attestation cannot be read: {0}")]
    Malformed(String),
    #[error("this attestation cannot be checked by FERRO: {0}")]
    Unsupported(String),
    #[error("the attestation is not genuine: {0}")]
    Invalid(String),
    #[error("the attestation is about another artifact: no subject has its digest")]
    OtherArtifact,
}

/// The digests of an artifact (the subjects of attestations use one of them).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Digests {
    pub sha256: Vec<u8>,
    /// Known when the file is at hand: npm's attestations name the SHA-512.
    pub sha512: Option<Vec<u8>>,
}

impl Digests {
    /// The digests of these bytes.
    pub fn of(bytes: &[u8]) -> Digests {
        Digests {
            sha256: Sha256::digest(bytes).to_vec(),
            sha512: Some(sha2::Sha512::digest(bytes).to_vec()),
        }
    }

    /// From a SHA-256 in hexadecimal (the formula's).
    pub fn sha256_hex(hex: &str) -> Option<Digests> {
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
            .collect::<Option<Vec<u8>>>()?;
        (bytes.len() == 32).then_some(Digests {
            sha256: bytes,
            sha512: None,
        })
    }
}

/// A verified attestation: what its certificate and statement say.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, serde::Deserialize)]
pub struct Attestation {
    /// The repository the workflow ran in (`https://github.com/owner/name`).
    pub repository: Option<String>,
    /// The identity of the signer: the workflow, with its reference.
    pub signer: String,
    /// Who vouched for that identity (`https://token.actions.githubusercontent.com`).
    pub issuer: Option<String>,
    /// The commit the artifact was built from.
    pub commit: Option<String>,
    /// The reference (`refs/tags/v1.2.3`).
    pub reference: Option<String>,
    /// `github-hosted` or `self-hosted`.
    pub runner: Option<String>,
    /// The run of the workflow.
    pub run: Option<String>,
    /// What the statement is (`https://slsa.dev/provenance/v1`); `None` for a
    /// signature of the artifact itself.
    pub predicate: Option<String>,
    /// The name its statement gives the artifact (`ferro-linux-x86_64.tar.gz`): signed with
    /// its digest, it tells which file of a project this is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Every name its statement gives it.
    #[serde(skip)]
    pub names: Vec<String>,
    /// The numbers of the repository and of its owner, which stay when they are renamed.
    #[serde(skip)]
    pub repository_id: Option<String>,
    #[serde(skip)]
    pub owner_id: Option<String>,
    /// When the log recorded it (seconds since 1970).
    pub logged_at: i64,
    /// Its index in the log.
    pub log_index: i64,
}

impl Attestation {
    /// Whether it was produced in `repository` (an address like
    /// `https://github.com/owner/name`, `.git` and case aside).
    pub fn from_repository(&self, repository: &str) -> bool {
        self.repository
            .as_deref()
            .is_some_and(|attested| same_repository(attested, repository))
    }
}

impl fmt::Display for Attestation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.signer)?;
        if let Some(commit) = &self.commit {
            write!(f, " at {}", &commit[..commit.len().min(12)])?;
        }
        Ok(())
    }
}

/// Two addresses of the same repository: scheme, `.git`, trailing `/` and case
/// aside.
pub fn same_repository(a: &str, b: &str) -> bool {
    fn normal(address: &str) -> String {
        let address = address.trim().trim_end_matches('/');
        let address = address.strip_suffix(".git").unwrap_or(address);
        let address = address
            .split_once("://")
            .map_or(address, |(_, rest)| rest)
            .trim_start_matches("www.");
        address.to_ascii_lowercase()
    }
    normal(a) == normal(b)
}

/// The roots of trust: certificate authorities and transparency logs.
#[derive(Debug)]
pub struct TrustRoot {
    authorities: Vec<Authority>,
    logs: Vec<Log>,
    /// Those where the certificates themselves are written, for all to see.
    certificate_logs: Vec<Log>,
}

#[derive(Debug)]
struct Authority {
    certificates: Vec<Certificate>,
    from: i64,
    until: Option<i64>,
}

#[derive(Debug)]
struct Log {
    id: Vec<u8>,
    key: PublicKey,
    from: i64,
    until: Option<i64>,
}

impl TrustRoot {
    /// Sigstore's public instance, as shipped in FERRO.
    pub fn sigstore() -> TrustRoot {
        // Shipped and tested: it always reads.
        #[allow(clippy::expect_used)]
        TrustRoot::parse(TRUSTED_ROOT).expect("the shipped trusted root reads")
    }

    /// A `trusted_root.json` of Sigstore.
    pub fn parse(text: &str) -> Result<TrustRoot, AttestError> {
        let root: Value =
            serde_json::from_str(text).map_err(|e| der::bad(format!("trusted root: {e}")))?;
        let list = |name: &str| {
            root.get(name)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        let validity = |value: &Value| -> Result<(i64, Option<i64>), AttestError> {
            let valid = value.get("validFor");
            let start = valid
                .and_then(|v| v.get("start"))
                .and_then(Value::as_str)
                .map(der::rfc3339)
                .transpose()?
                .unwrap_or(0);
            let end = valid
                .and_then(|v| v.get("end"))
                .and_then(Value::as_str)
                .map(der::rfc3339)
                .transpose()?;
            Ok((start, end))
        };
        let mut authorities = Vec::new();
        for authority in list("certificateAuthorities") {
            let (from, until) = validity(&authority)?;
            let certificates = authority
                .pointer("/certChain/certificates")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|c| c.get("rawBytes").and_then(Value::as_str))
                .map(|raw| bundle::b64(raw).and_then(|der| Certificate::parse(&der)))
                .collect::<Result<Vec<_>, _>>()?;
            authorities.push(Authority {
                certificates,
                from,
                until,
            });
        }
        let logs = |name: &str| -> Result<Vec<Log>, AttestError> {
            let mut logs = Vec::new();
            for log in list(name) {
                let key = log.get("publicKey").cloned().unwrap_or_default();
                let (from, until) = validity(&key)?;
                let raw = key
                    .get("rawBytes")
                    .and_then(Value::as_str)
                    .ok_or_else(|| der::bad("a log without key".to_owned()))?;
                let id = log
                    .pointer("/logId/keyId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| der::bad("a log without identifier".to_owned()))?;
                logs.push(Log {
                    id: bundle::b64(id)?,
                    key: PublicKey::from_spki(&bundle::b64(raw)?)?,
                    from,
                    until,
                });
            }
            Ok(logs)
        };
        Ok(TrustRoot {
            authorities,
            logs: logs("tlogs")?,
            certificate_logs: logs("ctlogs")?,
        })
    }
}

fn within(time: i64, from: i64, until: Option<i64>) -> bool {
    time >= from && until.is_none_or(|until| time <= until)
}

fn invalid(problem: impl Into<String>) -> AttestError {
    AttestError::Invalid(problem.into())
}

/// Verifies one bundle for an artifact with these digests.
pub fn verify(
    bundle: &Bundle,
    artifact: &Digests,
    trust: &TrustRoot,
) -> Result<Attestation, AttestError> {
    let Some(der) = &bundle.certificate else {
        return Err(AttestError::Unsupported(
            "it is signed with a key of the publisher, not a certificate".to_owned(),
        ));
    };
    let certificate = Certificate::parse(der)?;

    // 1. Issued by the certificate authority, for signing code.
    let issuer = trust.authorities.iter().find_map(|authority| {
        let mut issuers = authority.certificates.iter();
        within(certificate.not_before, authority.from, authority.until)
            .then(|| issuers.find(|issuer| certificate.signed_by(issuer)))
            .flatten()
    });
    let Some(issuer) = issuer else {
        // An authority FERRO does not know (GitHub's own instance, which signs the
        // attestations of releases, or that of a company) proves nothing either
        // way; one it knows that did not sign is a forgery.
        let known = trust
            .authorities
            .iter()
            .flat_map(|authority| &authority.certificates)
            .any(|issuer| issuer.subject == certificate.issuer);
        if !known {
            return Err(AttestError::Unsupported(format!(
                "its certificate was issued by {}, an authority FERRO does not know",
                certificate.issuer_name()
            )));
        }
        return Err(invalid(
            "its certificate was not issued by Sigstore's certificate authority",
        ));
    };
    if !certificate.signs_code()? {
        return Err(invalid("its certificate is not for signing code"));
    }
    // An authority cannot have issued it in secret: a public log signed that it has it.
    sct::written(&certificate, issuer, &trust.certificate_logs)?;

    // 2. The signature is the certificate's.
    let (statement, signature) = match &bundle.content {
        Content::Envelope {
            payload_type,
            payload,
            signature,
        } => {
            let pae = [
                format!(
                    "DSSEv1 {} {} {} ",
                    payload_type.len(),
                    payload_type,
                    payload.len()
                )
                .as_bytes(),
                payload,
            ]
            .concat();
            if !certificate
                .key
                .verify(&pae, signature, certificate.key.default_hash())
            {
                return Err(invalid("its signature does not match its certificate"));
            }
            if payload_type != "application/vnd.in-toto+json" {
                return Err(AttestError::Unsupported(format!(
                    "statements of type {payload_type}"
                )));
            }
            (Some(payload.as_slice()), signature)
        }
        Content::Message {
            algorithm,
            digest,
            signature,
        } => {
            if algorithm != "SHA2_256" || digest != &artifact.sha256 {
                return Err(AttestError::OtherArtifact);
            }
            if !certificate.key.verify_digest(digest, signature) {
                return Err(invalid("its signature does not match its certificate"));
            }
            (None, signature)
        }
    };

    // 3. Logged, while the certificate was valid, and about this signature.
    let mut logged = None;
    for entry in &bundle.entries {
        // As for an authority: one that came after this FERRO proves nothing either way.
        let log = trust.logs.iter().find(|log| log.id == entry.log_id);
        let log = log.ok_or_else(|| {
            AttestError::Unsupported("it was logged in a log FERRO does not know".to_owned())
        })?;
        if !within(entry.integrated_time, log.from, log.until) {
            return Err(invalid("it was logged when the log's key was not valid"));
        }
        // The time of the entry is the log's word only through its promise: a
        // proof of inclusion says the entry is there, not when it came.
        let Some(promise) = &entry.promise else {
            return Err(AttestError::Unsupported(
                "its log entry has no signed time (a timestamp authority is not checked)"
                    .to_owned(),
            ));
        };
        if !log::promise_holds(entry, &log.key, promise) {
            return Err(invalid("the transparency log does not vouch for it"));
        }
        if let Some(proof) = &entry.proof
            && !log::proof_holds(entry, &log.key, proof)
        {
            return Err(invalid("its proof of inclusion in the log does not hold"));
        }
        if !(certificate.not_before..=certificate.not_after).contains(&entry.integrated_time) {
            return Err(invalid("it was logged when its certificate was not valid"));
        }
        about(entry, &bundle.content, signature, &certificate, artifact)?;
        logged.get_or_insert((entry.integrated_time, entry.log_index));
    }
    let Some((logged_at, log_index)) = logged else {
        return Err(AttestError::Unsupported(
            "it has no entry in a transparency log".to_owned(),
        ));
    };

    // 4. About this artifact.
    let (predicate, names) = match statement {
        Some(payload) => {
            let (predicate, names) = subject_of(payload, artifact)?;
            (Some(predicate), names)
        }
        None => (None, Vec::new()),
    };

    let signers = certificate.alternative_names()?;
    Ok(Attestation {
        repository: certificate.fulcio(12),
        signer: certificate
            .fulcio(9)
            .or_else(|| signers.first().cloned())
            .unwrap_or_default(),
        issuer: certificate.fulcio(8).or_else(|| certificate.fulcio(1)),
        commit: certificate.fulcio(13).or_else(|| certificate.fulcio(3)),
        reference: certificate.fulcio(14).or_else(|| certificate.fulcio(6)),
        runner: certificate.fulcio(11),
        run: certificate.fulcio(21),
        predicate,
        subject: names.first().cloned(),
        names,
        repository_id: certificate.fulcio(15),
        owner_id: certificate.fulcio(17),
        logged_at,
        log_index,
    })
}

/// Whether the log entry records this very signature, by this certificate, of
/// this content.
fn about(
    entry: &Entry,
    content: &Content,
    signature: &[u8],
    certificate: &Certificate,
    artifact: &Digests,
) -> Result<(), AttestError> {
    use base64::Engine;
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let body: Value =
        serde_json::from_slice(&entry.body).map_err(|e| der::bad(format!("log entry: {e}")))?;
    let at = |pointer: &str| body.pointer(pointer).and_then(Value::as_str);
    let same_certificate = |pem: Option<&str>| {
        pem.and_then(|text| bundle::b64(text).ok())
            .and_then(|pem| cert::pem(&String::from_utf8_lossy(&pem)))
            .is_some_and(|der| der == certificate.der)
    };
    let payload_hash = match content {
        Content::Envelope { payload, .. } => Some(log::hex(&Sha256::digest(payload))),
        Content::Message { .. } => None,
    };
    let signature = b64(signature);
    let matches = match (entry.kind.as_str(), entry.version.as_str()) {
        ("dsse", "0.0.1") => {
            at("/spec/payloadHash/value") == payload_hash.as_deref()
                && body
                    .pointer("/spec/signatures")
                    .and_then(Value::as_array)
                    .is_some_and(|signatures| {
                        signatures.iter().any(|s| {
                            s.get("signature").and_then(Value::as_str) == Some(signature.as_str())
                                && same_certificate(s.get("verifier").and_then(Value::as_str))
                        })
                    })
        }
        ("intoto", "0.0.2") => {
            at("/spec/content/payloadHash/value") == payload_hash.as_deref()
                && body
                    .pointer("/spec/content/envelope/signatures")
                    .and_then(Value::as_array)
                    .is_some_and(|signatures| {
                        signatures.iter().any(|s| {
                            s.get("sig")
                                .and_then(Value::as_str)
                                .and_then(|sig| bundle::b64(sig).ok())
                                .is_some_and(|sig| sig == signature.as_bytes())
                                && same_certificate(s.get("publicKey").and_then(Value::as_str))
                        })
                    })
        }
        ("hashedrekord", "0.0.1") => {
            at("/spec/data/hash/value") == Some(log::hex(&artifact.sha256).as_str())
                && at("/spec/signature/content") == Some(signature.as_str())
                && same_certificate(at("/spec/signature/publicKey/content"))
        }
        (kind, version) => {
            return Err(AttestError::Unsupported(format!(
                "log entries of kind {kind} {version}"
            )));
        }
    };
    if matches {
        Ok(())
    } else {
        Err(invalid("its log entry is about another signature"))
    }
}

/// The predicate of an in-toto statement and the names it gives the artifact, when one of
/// its subjects is the artifact.
fn subject_of(payload: &[u8], artifact: &Digests) -> Result<(String, Vec<String>), AttestError> {
    let statement: Value =
        serde_json::from_slice(payload).map_err(|e| der::bad(format!("statement: {e}")))?;
    let kind = statement.get("_type").and_then(Value::as_str).unwrap_or("");
    if !kind.starts_with("https://in-toto.io/Statement/") {
        return Err(AttestError::Unsupported(format!(
            "statements of type `{kind}`"
        )));
    }
    let sha256 = log::hex(&artifact.sha256);
    let sha512 = artifact.sha512.as_deref().map(log::hex);
    let is_it = |subject: &&Value| {
        let digest = |name: &str| {
            subject
                .pointer(&format!("/digest/{name}"))
                .and_then(Value::as_str)
                .map(str::to_ascii_lowercase)
        };
        digest("sha256").as_deref() == Some(sha256.as_str())
            || (sha512.is_some() && digest("sha512") == sha512)
    };
    let subjects = statement.get("subject").and_then(Value::as_array);
    let found: Vec<&Value> = subjects.into_iter().flatten().filter(is_it).collect();
    if found.is_empty() {
        return Err(AttestError::OtherArtifact);
    }
    let predicate = statement
        .get("predicateType")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let names = found.iter().filter_map(|it| it.get("name")?.as_str());
    Ok((predicate.to_owned(), names.map(str::to_owned).collect()))
}

/// The attestations of a document that hold for an artifact: the verified ones,
/// and why the others do not. Those FERRO cannot check (`Unsupported`) are only
/// reported.
pub fn verify_all(
    text: &str,
    artifact: &Digests,
    trust: &TrustRoot,
) -> Result<(Vec<Attestation>, Vec<AttestError>), AttestError> {
    let mut verified = Vec::new();
    let mut problems = Vec::new();
    for bundle in parse(text)? {
        match verify(&bundle, artifact, trust) {
            Ok(attestation) => verified.push(attestation),
            Err(problem) => problems.push(problem),
        }
    }
    Ok((verified, problems))
}

/// Where the attestations of an artifact are published, by the address it is
/// downloaded from: GitHub (releases, by digest), npm (by package and version) and
/// PyPI (by file). `None` elsewhere: a formula can then name its own.
pub fn published_at(url: &str, sha256_hex: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    let path = path.split(['?', '#']).next()?;
    match host {
        "maxlestage.github.io" if path.starts_with("FERRO/dl/made/") => {
            Some(format!("https://{host}/{path}.sigstore.json"))
        }
        "github.com" => {
            let mut parts = path.splitn(4, '/');
            let (owner, repository, releases) = (parts.next()?, parts.next()?, parts.next()?);
            (releases == "releases" && !owner.is_empty() && !repository.is_empty()).then(|| {
                format!(
                    "https://api.github.com/repos/{owner}/{repository}/attestations/sha256:{}",
                    sha256_hex.to_ascii_lowercase()
                )
            })
        }
        "registry.npmjs.org" => {
            // <name>/-/<unscoped name>-<version>.tgz, the name maybe @scope/name.
            let (name, file) = path.split_once("/-/")?;
            let unscoped = name.rsplit('/').next()?;
            let version = file
                .strip_prefix(&format!("{unscoped}-"))?
                .strip_suffix(".tgz")?;
            Some(format!(
                "https://registry.npmjs.org/-/npm/v1/attestations/{name}@{version}"
            ))
        }
        "files.pythonhosted.org" => {
            let file = path.rsplit('/').next()?;
            let stem = file
                .strip_suffix(".whl")
                .or_else(|| file.strip_suffix(".tar.gz"))
                .or_else(|| file.strip_suffix(".zip"))?;
            // A wheel: <name>-<version>-<tags>; an sdist: <name>-<version>.
            let (name, version) = if file.ends_with(".whl") {
                let mut parts = stem.split('-');
                (parts.next()?, parts.next()?)
            } else {
                stem.rsplit_once('-')?
            };
            let project = name.to_ascii_lowercase().replace(['_', '.'], "-");
            Some(format!(
                "https://pypi.org/integrity/{project}/{version}/{file}/provenance"
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
