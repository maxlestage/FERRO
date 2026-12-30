//! Attestations as projects publish them, read into one form: Sigstore bundles
//! (GitHub, npm, `*.sigstore.json` files) and the attestations of PyPI (PEP 740).

use base64::Engine;
use serde_json::Value;

use crate::AttestError;
use crate::der::bad;

/// One attestation: a certificate, what it signed, and its entries in the log.
#[derive(Clone, Debug)]
pub struct Bundle {
    /// The certificate of the signer (DER), or `None` when the bundle is signed
    /// with a key of the publisher rather than a certificate (npm's own
    /// publication attestations).
    pub certificate: Option<Vec<u8>>,
    pub content: Content,
    pub entries: Vec<Entry>,
}

/// What was signed.
#[derive(Clone, Debug)]
pub enum Content {
    /// A statement (in-toto) in a DSSE envelope.
    Envelope {
        payload_type: String,
        payload: Vec<u8>,
        signature: Vec<u8>,
    },
    /// The artifact itself: its digest, signed.
    Message {
        algorithm: String,
        digest: Vec<u8>,
        signature: Vec<u8>,
    },
}

/// An entry of the transparency log.
#[derive(Clone, Debug)]
pub struct Entry {
    pub log_index: i64,
    pub log_id: Vec<u8>,
    pub kind: String,
    pub version: String,
    pub integrated_time: i64,
    /// The canonicalized body, decoded.
    pub body: Vec<u8>,
    /// The signed entry timestamp.
    pub promise: Option<Vec<u8>>,
    pub proof: Option<Proof>,
}

#[derive(Clone, Debug)]
pub struct Proof {
    pub index: u64,
    pub tree_size: u64,
    pub root: Vec<u8>,
    pub hashes: Vec<Vec<u8>>,
    pub checkpoint: Option<String>,
}

/// The bundles of a document: a bundle, a list of them (`{"attestations": […]}`,
/// as GitHub and npm answer), or the attestations of a PyPI file.
pub fn parse(text: &str) -> Result<Vec<Bundle>, AttestError> {
    let document: Value = serde_json::from_str(text).map_err(|e| bad(format!("not JSON: {e}")))?;
    let mut bundles = Vec::new();
    if let Some(list) = document.get("attestations").and_then(Value::as_array) {
        for item in list {
            match item.get("bundle") {
                Some(Value::Null) => {}
                Some(bundle) => bundles.push(sigstore(bundle)?),
                // Only an address to fetch it from (`bundle_url`): not read here.
                None if item.get("verificationMaterial").is_none() => {}
                None => bundles.push(sigstore(item)?),
            }
        }
    } else if let Some(groups) = document
        .get("attestation_bundles")
        .and_then(Value::as_array)
    {
        for group in groups {
            for attestation in array(group, "attestations")? {
                bundles.push(pep740(attestation)?);
            }
        }
    } else if document.get("verification_material").is_some() {
        bundles.push(pep740(&document)?);
    } else {
        bundles.push(sigstore(&document)?);
    }
    Ok(bundles)
}

/// A Sigstore bundle (versions 0.1 to 0.3).
fn sigstore(bundle: &Value) -> Result<Bundle, AttestError> {
    let material = field(bundle, "verificationMaterial")?;
    let certificate = if let Some(certificate) = material.get("certificate") {
        Some(b64(text(certificate, "rawBytes")?)?)
    } else if let Some(chain) = material.get("x509CertificateChain") {
        let first = array(chain, "certificates")?
            .first()
            .ok_or_else(|| bad("empty certificate chain".to_owned()))?;
        Some(b64(text(first, "rawBytes")?)?)
    } else {
        None
    };
    let content = if let Some(envelope) = bundle.get("dsseEnvelope") {
        let signature = array(envelope, "signatures")?
            .first()
            .ok_or_else(|| bad("an envelope without signature".to_owned()))?;
        Content::Envelope {
            payload_type: text(envelope, "payloadType")?.to_owned(),
            payload: b64(text(envelope, "payload")?)?,
            signature: b64(text(signature, "sig")?)?,
        }
    } else if let Some(message) = bundle.get("messageSignature") {
        let digest = field(message, "messageDigest")?;
        Content::Message {
            algorithm: text(digest, "algorithm")?.to_owned(),
            digest: b64(text(digest, "digest")?)?,
            signature: b64(text(message, "signature")?)?,
        }
    } else {
        return Err(bad(
            "a bundle with neither envelope nor signature".to_owned()
        ));
    };
    let entries = match material.get("tlogEntries") {
        Some(entries) => entries
            .as_array()
            .ok_or_else(|| bad("tlogEntries is not a list".to_owned()))?
            .iter()
            .map(entry)
            .collect::<Result<_, _>>()?,
        None => Vec::new(),
    };
    Ok(Bundle {
        certificate,
        content,
        entries,
    })
}

/// An attestation of PyPI (PEP 740): a statement, its signature, a certificate.
fn pep740(attestation: &Value) -> Result<Bundle, AttestError> {
    let material = field(attestation, "verification_material")?;
    let envelope = field(attestation, "envelope")?;
    Ok(Bundle {
        certificate: Some(b64(text(material, "certificate")?)?),
        content: Content::Envelope {
            payload_type: "application/vnd.in-toto+json".to_owned(),
            payload: b64(text(envelope, "statement")?)?,
            signature: b64(text(envelope, "signature")?)?,
        },
        entries: array(material, "transparency_entries")?
            .iter()
            .map(entry)
            .collect::<Result<_, _>>()?,
    })
}

fn entry(entry: &Value) -> Result<Entry, AttestError> {
    let kind = field(entry, "kindVersion")?;
    let proof = match entry.get("inclusionProof") {
        Some(proof) => Some(Proof {
            index: number(proof, "logIndex")? as u64,
            tree_size: number(proof, "treeSize")? as u64,
            root: b64(text(proof, "rootHash")?)?,
            hashes: array(proof, "hashes")?
                .iter()
                .map(|hash| {
                    hash.as_str()
                        .ok_or_else(|| bad("a hash is not text".to_owned()))
                        .and_then(b64)
                })
                .collect::<Result<_, _>>()?,
            checkpoint: proof
                .get("checkpoint")
                .and_then(|c| c.get("envelope"))
                .and_then(Value::as_str)
                .map(str::to_owned),
        }),
        None => None,
    };
    Ok(Entry {
        log_index: number(entry, "logIndex")?,
        log_id: b64(text(field(entry, "logId")?, "keyId")?)?,
        kind: text(kind, "kind")?.to_owned(),
        version: text(kind, "version")?.to_owned(),
        // The logs that came after say no time of their own.
        integrated_time: match entry.get("integratedTime") {
            Some(_) => number(entry, "integratedTime")?,
            None => 0,
        },
        body: b64(text(entry, "canonicalizedBody")?)?,
        promise: entry
            .get("inclusionPromise")
            .and_then(|p| p.get("signedEntryTimestamp"))
            .and_then(Value::as_str)
            .map(b64)
            .transpose()?,
        proof,
    })
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a Value, AttestError> {
    value
        .get(name)
        .ok_or_else(|| bad(format!("`{name}` is missing")))
}

fn text<'a>(value: &'a Value, name: &str) -> Result<&'a str, AttestError> {
    field(value, name)?
        .as_str()
        .ok_or_else(|| bad(format!("`{name}` is not text")))
}

fn array<'a>(value: &'a Value, name: &str) -> Result<&'a Vec<Value>, AttestError> {
    field(value, name)?
        .as_array()
        .ok_or_else(|| bad(format!("`{name}` is not a list")))
}

/// A number, written as a number or as text (as Protocol Buffers' JSON does).
fn number(value: &Value, name: &str) -> Result<i64, AttestError> {
    let value = field(value, name)?;
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
        .ok_or_else(|| bad(format!("`{name}` is not a number")))
}

pub fn b64(text: &str) -> Result<Vec<u8>, AttestError> {
    base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .map_err(|_| bad("invalid base64".to_owned()))
}
