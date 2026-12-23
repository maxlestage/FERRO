//! A Sigstore made up for the tests: an authority that gives certificates to workflows,
//! and a transparency log. What it signs has the form of what `actions/attest` publishes,
//! and holds only for those who trust its [`trusted_root`](Sigstore::trusted_root).

use base64::Engine;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::json;

const SEQUENCE: u8 = 0x30;
const OID: u8 = 0x06;
const OCTET_STRING: u8 = 0x04;
const UTF8_STRING: u8 = 0x0c;
/// 1.2.840.10045.4.3.2, 1.2.840.10045.2.1, 1.2.840.10045.3.1.7.
const ECDSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
const EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
/// 2.5.29.37 and 1.3.6.1.5.5.7.3.3.
const EXTENDED_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x25];
const CODE_SIGNING: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x03];
/// 1.3.6.1.4.1.57264.1: what Fulcio adds to say who signs; one more number follows.
const FULCIO: &[u8] = &[0x2b, 0x06, 0x01, 0x04, 0x01, 0x83, 0xbf, 0x30, 0x01];

/// Who signs: a workflow of GitHub, as its certificate says.
#[derive(Clone, Debug)]
pub struct Workflow {
    /// `https://github.com/owner/name`.
    pub repository: String,
    /// `.github/workflows/ci.yml`.
    pub path: String,
    pub branch: String,
}

#[derive(Debug)]
pub struct Sigstore {
    authority: SigningKey,
    log: SigningKey,
    signer: SigningKey,
}

fn b64(bytes: impl AsRef<[u8]>) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn der(tag: u8, value: impl AsRef<[u8]>) -> Vec<u8> {
    let value = value.as_ref();
    let mut out = vec![tag];
    match value.len() {
        length @ 0..=127 => out.push(length as u8),
        length => {
            let bytes = (length as u32).to_be_bytes();
            let bytes = &bytes[bytes.iter().position(|b| *b != 0).unwrap_or(3)..];
            out.push(0x80 | bytes.len() as u8);
            out.extend(bytes);
        }
    }
    out.extend(value);
    out
}

fn sequence(parts: &[Vec<u8>]) -> Vec<u8> {
    der(SEQUENCE, parts.concat())
}

/// A BIT STRING of whole bytes.
fn bits(bytes: &[u8]) -> Vec<u8> {
    der(0x03, [&[0], bytes].concat())
}

fn public_key(key: &SigningKey) -> Vec<u8> {
    let point = key.verifying_key().to_sec1_point(false);
    let kind = sequence(&[der(OID, EC_PUBLIC_KEY), der(OID, P256)]);
    sequence(&[kind, bits(point.as_bytes())])
}

fn sign(key: &SigningKey, message: &[u8]) -> Vec<u8> {
    let signature: Signature = key.sign(message);
    signature.to_der().as_bytes().to_vec()
}

fn name(text: &str) -> Vec<u8> {
    let common_name = sequence(&[der(OID, [0x55, 0x04, 0x03]), der(UTF8_STRING, text)]);
    sequence(&[der(0x31, common_name)])
}

/// A certificate valid from `from` to `until`, both written `YYMMDDHHMMSSZ`.
fn certificate(
    by: &SigningKey,
    subject: Vec<u8>,
    key: &SigningKey,
    (from, until): (&str, &str),
    extensions: &[Vec<u8>],
) -> Vec<u8> {
    let algorithm = || sequence(&[der(OID, ECDSA_SHA256)]);
    let content = sequence(&[
        der(0xa0, der(0x02, [2])),
        der(0x02, [1]),
        algorithm(),
        name("made up for tests"),
        sequence(&[der(0x17, from), der(0x17, until)]),
        subject,
        public_key(key),
        der(0xa3, sequence(extensions)),
    ]);
    let signature = bits(&sign(by, &content));
    sequence(&[content, algorithm(), signature])
}

impl Sigstore {
    /// The one whose keys come from `seed`: two seeds do not trust each other.
    pub fn new(seed: u8) -> Sigstore {
        let key = |n: u8| {
            let mut scalar = [n; 32];
            scalar[31] = seed;
            SigningKey::from_slice(&scalar).expect("a key")
        };
        Sigstore {
            authority: key(1),
            log: key(2),
            signer: key(3),
        }
    }

    /// The `trusted_root.json` of those who trust it.
    pub fn trusted_root(&self) -> String {
        let years = ("200101000000Z", "491231235959Z");
        let subject = name("made up for tests");
        let authority = certificate(&self.authority, subject, &self.authority, years, &[]);
        let since = json!({ "start": "2020-01-01T00:00:00Z" });
        json!({
            "tlogs": [{
                "publicKey": { "rawBytes": b64(public_key(&self.log)), "validFor": since },
                "logId": { "keyId": b64(self.log_id()) },
            }],
            "certificateAuthorities": [{
                "certChain": { "certificates": [{ "rawBytes": b64(authority) }] },
                "validFor": since,
            }],
        })
        .to_string()
    }

    fn log_id(&self) -> Vec<u8> {
        let hex = crate::sha256(&public_key(&self.log));
        (0..hex.len())
            .step_by(2)
            .filter_map(|at| u8::from_str_radix(&hex[at..at + 2], 16).ok())
            .collect()
    }

    /// The attestation (`<name>.sigstore.json`) that `workflow` made `artifact`, named
    /// `file`, on 1 December 2026.
    pub fn attest(&self, file: &str, artifact: &[u8], workflow: &Workflow) -> String {
        let Workflow {
            repository,
            path,
            branch,
        } = workflow;
        let says = |number: u8, text: String| {
            let id = der(OID, [FULCIO, &[number]].concat());
            sequence(&[id, der(OCTET_STRING, der(UTF8_STRING, text))])
        };
        let usage = sequence(&[der(OID, CODE_SIGNING)]);
        let extensions = [
            sequence(&[der(OID, EXTENDED_KEY_USAGE), der(OCTET_STRING, usage)]),
            says(8, "https://token.actions.githubusercontent.com".to_owned()),
            says(9, format!("{repository}/{path}@refs/heads/{branch}")),
            says(11, "github-hosted".to_owned()),
            says(12, repository.clone()),
            says(13, "0123456789abcdef0123456789abcdef01234567".to_owned()),
            says(14, format!("refs/heads/{branch}")),
        ];
        let certificate = certificate(
            &self.authority,
            sequence(&[]),
            &self.signer,
            ("261201000000Z", "261201001000Z"),
            &extensions,
        );

        let kind = "application/vnd.in-toto+json";
        let statement = json!({
            "_type": "https://in-toto.io/Statement/v1",
            "subject": [{ "name": file, "digest": { "sha256": crate::sha256(artifact) } }],
            "predicateType": "https://slsa.dev/provenance/v1",
            "predicate": {},
        })
        .to_string();
        let envelope = format!(
            "DSSEv1 {} {kind} {} {statement}",
            kind.len(),
            statement.len()
        );
        let signature = b64(sign(&self.signer, envelope.as_bytes()));

        // 1 December 2026, 00:05.
        let time = 1_796_083_500;
        let pem = format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            b64(&certificate)
        );
        let body = b64(json!({
            "apiVersion": "0.0.1",
            "kind": "dsse",
            "spec": {
                "payloadHash": {
                    "algorithm": "sha256",
                    "value": crate::sha256(statement.as_bytes()),
                },
                "signatures": [{ "signature": signature, "verifier": b64(pem) }],
            },
        })
        .to_string());
        let id = crate::sha256(&public_key(&self.log));
        let promised = format!(
            "{{\"body\":\"{body}\",\"integratedTime\":{time},\"logID\":\"{id}\",\"logIndex\":1}}"
        );
        json!({
            "mediaType": "application/vnd.dev.sigstore.bundle.v0.3+json",
            "verificationMaterial": {
                "certificate": { "rawBytes": b64(&certificate) },
                "tlogEntries": [{
                    "logIndex": "1",
                    "logId": { "keyId": b64(self.log_id()) },
                    "kindVersion": { "kind": "dsse", "version": "0.0.1" },
                    "integratedTime": time.to_string(),
                    "inclusionPromise": {
                        "signedEntryTimestamp": b64(sign(&self.log, promised.as_bytes())),
                    },
                    "canonicalizedBody": body,
                }],
            },
            "dsseEnvelope": {
                "payload": b64(&statement),
                "payloadType": kind,
                "signatures": [{ "sig": signature }],
            },
        })
        .to_string()
    }
}
