//! X.509 certificates and public keys, read with [`crate::der`]: what Sigstore's
//! certificates say (who signed, from which workflow, when) and the keys that
//! verify signatures.

use std::collections::BTreeMap;

use ecdsa::signature::hazmat::PrehashVerifier;
use sha2::Digest;

use crate::AttestError;
use crate::der::{self, Element, Reader, bad};

const EC_PUBLIC_KEY: &str = "1.2.840.10045.2.1";
const P256: &str = "1.2.840.10045.3.1.7";
const P384: &str = "1.3.132.0.34";
const ED25519: &str = "1.3.101.112";
const ECDSA_SHA256: &str = "1.2.840.10045.4.3.2";
const ECDSA_SHA384: &str = "1.2.840.10045.4.3.3";
const ECDSA_SHA512: &str = "1.2.840.10045.4.3.4";
const SUBJECT_ALT_NAME: &str = "2.5.29.17";
const EXTENDED_KEY_USAGE: &str = "2.5.29.37";
/// Embedded signed certificate timestamps (RFC 6962).
const TIMESTAMPS: &str = "1.3.6.1.4.1.11129.2.4.2";
const CODE_SIGNING: &str = "1.3.6.1.5.5.7.3.3";

/// The digest a signature is computed over.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hash {
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    fn digest(self, message: &[u8]) -> Vec<u8> {
        match self {
            Hash::Sha256 => sha2::Sha256::digest(message).to_vec(),
            Hash::Sha384 => sha2::Sha384::digest(message).to_vec(),
            Hash::Sha512 => sha2::Sha512::digest(message).to_vec(),
        }
    }
}

/// A key that verifies signatures.
#[derive(Clone, Debug)]
pub enum PublicKey {
    P256(p256::ecdsa::VerifyingKey),
    P384(p384::ecdsa::VerifyingKey),
    Ed25519(ed25519_dalek::VerifyingKey),
}

impl PublicKey {
    /// A key from its SubjectPublicKeyInfo (DER).
    pub fn from_spki(spki: &[u8]) -> Result<PublicKey, AttestError> {
        let info = Reader::new(spki)
            .take("public key")?
            .expect(der::SEQUENCE, "public key")?;
        let mut fields = info.children();
        let algorithm = fields
            .take("key algorithm")?
            .expect(der::SEQUENCE, "key algorithm")?;
        let key = fields.take("key")?.expect(der::BIT_STRING, "key")?;
        let key = bits(key)?;
        let mut algorithm = algorithm.children();
        let kind = der::oid(
            algorithm
                .take("key algorithm")?
                .expect(der::OID, "key")?
                .value,
        )?;
        let unsupported = |what: &str| AttestError::Unsupported(format!("keys of type {what}"));
        match kind.as_str() {
            EC_PUBLIC_KEY => {
                let curve = algorithm.take("curve")?.expect(der::OID, "curve")?;
                match der::oid(curve.value)?.as_str() {
                    P256 => p256::ecdsa::VerifyingKey::from_sec1_bytes(key)
                        .map(PublicKey::P256)
                        .map_err(|_| bad("invalid P-256 key".to_owned())),
                    P384 => p384::ecdsa::VerifyingKey::from_sec1_bytes(key)
                        .map(PublicKey::P384)
                        .map_err(|_| bad("invalid P-384 key".to_owned())),
                    other => Err(unsupported(other)),
                }
            }
            ED25519 => {
                let bytes: [u8; 32] = key
                    .try_into()
                    .map_err(|_| bad("an Ed25519 key has 32 bytes".to_owned()))?;
                ed25519_dalek::VerifyingKey::from_bytes(&bytes)
                    .map(PublicKey::Ed25519)
                    .map_err(|_| bad("invalid Ed25519 key".to_owned()))
            }
            other => Err(unsupported(other)),
        }
    }

    /// The digest the signatures of this key use, unless said otherwise.
    pub fn default_hash(&self) -> Hash {
        match self {
            PublicKey::P384(_) => Hash::Sha384,
            _ => Hash::Sha256,
        }
    }

    /// Verifies an ECDSA `signature` (DER) of a message by its digest.
    pub fn verify_digest(&self, digest: &[u8], signature: &[u8]) -> bool {
        match self {
            PublicKey::P256(key) => p256::ecdsa::Signature::from_der(signature)
                .is_ok_and(|sig| key.verify_prehash(digest, &sig).is_ok()),
            PublicKey::P384(key) => p384::ecdsa::Signature::from_der(signature)
                .is_ok_and(|sig| key.verify_prehash(digest, &sig).is_ok()),
            PublicKey::Ed25519(_) => false,
        }
    }

    /// Verifies `signature` (DER for ECDSA, 64 bytes for Ed25519) of `message`.
    pub fn verify(&self, message: &[u8], signature: &[u8], hash: Hash) -> bool {
        match self {
            PublicKey::P256(key) => p256::ecdsa::Signature::from_der(signature)
                .is_ok_and(|sig| key.verify_prehash(&hash.digest(message), &sig).is_ok()),
            PublicKey::P384(key) => p384::ecdsa::Signature::from_der(signature)
                .is_ok_and(|sig| key.verify_prehash(&hash.digest(message), &sig).is_ok()),
            PublicKey::Ed25519(key) => <[u8; 64]>::try_from(signature).is_ok_and(|bytes| {
                key.verify_strict(message, &ed25519_dalek::Signature::from_bytes(&bytes))
                    .is_ok()
            }),
        }
    }
}

/// What a certificate holds that matters here.
#[derive(Clone, Debug)]
pub struct Certificate {
    pub der: Vec<u8>,
    tbs: Vec<u8>,
    signature_hash: Hash,
    signature: Vec<u8>,
    pub issuer: Vec<u8>,
    pub subject: Vec<u8>,
    pub not_before: i64,
    pub not_after: i64,
    pub key: PublicKey,
    /// Its key as it is written (SubjectPublicKeyInfo).
    pub spki: Vec<u8>,
    /// Extensions by object identifier: their value (inside the OCTET STRING).
    extensions: BTreeMap<String, Vec<u8>>,
}

/// What the logs a certificate is written in say.
#[derive(Debug)]
pub struct Timestamps<'a> {
    pub list: &'a [u8],
    /// What they signed of the certificate.
    pub body: Vec<u8>,
}

impl Certificate {
    pub fn parse(der: &[u8]) -> Result<Certificate, AttestError> {
        let mut outer = Reader::new(der);
        let certificate = outer
            .take("certificate")?
            .expect(der::SEQUENCE, "certificate")?;
        let mut parts = certificate.children();
        let tbs = parts.take("certificate")?.expect(der::SEQUENCE, "tbs")?;
        let algorithm = parts
            .take("signature algorithm")?
            .expect(der::SEQUENCE, "signature algorithm")?;
        let signature = parts
            .take("signature")?
            .expect(der::BIT_STRING, "signature")?;
        let signature_hash = match der::oid(
            algorithm
                .children()
                .take("signature algorithm")?
                .expect(der::OID, "signature algorithm")?
                .value,
        )?
        .as_str()
        {
            ECDSA_SHA256 => Hash::Sha256,
            ECDSA_SHA384 => Hash::Sha384,
            ECDSA_SHA512 => Hash::Sha512,
            other => {
                return Err(AttestError::Unsupported(format!(
                    "certificates signed with {other}"
                )));
            }
        };

        let mut fields = tbs.children();
        // [0] version, the serial number, the signature algorithm again.
        fields.take_if(0xa0)?;
        fields
            .take("serial number")?
            .expect(der::INTEGER, "serial")?;
        fields.take("algorithm")?;
        let issuer = fields.take("issuer")?.expect(der::SEQUENCE, "issuer")?;
        let validity = fields.take("validity")?.expect(der::SEQUENCE, "validity")?;
        let subject = fields.take("subject")?.expect(der::SEQUENCE, "subject")?;
        let spki = fields
            .take("public key")?
            .expect(der::SEQUENCE, "public key")?;
        let mut extensions = BTreeMap::new();
        while let Some(element) = fields.next_element()? {
            if element.tag != 0xa3 {
                continue;
            }
            let list = element
                .children()
                .take("extensions")?
                .expect(der::SEQUENCE, "extensions")?;
            let mut list = list.children();
            while let Some(extension) = list.next_element()? {
                let mut extension = extension.expect(der::SEQUENCE, "extension")?.children();
                let id = der::oid(
                    extension
                        .take("extension")?
                        .expect(der::OID, "extension")?
                        .value,
                )?;
                extension.take_if(der::BOOLEAN)?;
                let value = extension
                    .take("extension value")?
                    .expect(der::OCTET_STRING, "extension value")?;
                extensions.insert(id, value.value.to_vec());
            }
        }
        let mut times = validity.children();
        let not_before = der::time(times.take("not before")?)?;
        let not_after = der::time(times.take("not after")?)?;
        Ok(Certificate {
            der: der.to_vec(),
            tbs: tbs.raw.to_vec(),
            signature_hash,
            signature: bits(signature)?.to_vec(),
            issuer: issuer.raw.to_vec(),
            subject: subject.raw.to_vec(),
            not_before,
            not_after,
            key: PublicKey::from_spki(spki.raw)?,
            spki: spki.raw.to_vec(),
            extensions,
        })
    }

    /// The organisation and common name of its issuer (`sigstore.dev, sigstore-intermediate`).
    pub fn issuer_name(&self) -> String {
        let mut parts = Vec::new();
        let mut read = || -> Result<(), AttestError> {
            let name = Reader::new(&self.issuer).take("issuer")?;
            let mut sets = name.children();
            while let Some(set) = sets.next_element()? {
                let mut attributes = set.children();
                while let Some(attribute) = attributes.next_element()? {
                    let mut fields = attribute.children();
                    let kind = der::oid(fields.take("attribute")?.value)?;
                    let value = fields.take("value")?;
                    // O (organisation) and CN (common name).
                    if kind == "2.5.4.10" || kind == "2.5.4.3" {
                        parts.push(String::from_utf8_lossy(value.value).into_owned());
                    }
                }
            }
            Ok(())
        };
        let read_ok = read().is_ok();
        if parts.is_empty() || !read_ok {
            "an unnamed authority".to_owned()
        } else {
            parts.join(", ")
        }
    }

    /// Whether `issuer` signed this certificate.
    pub fn signed_by(&self, issuer: &Certificate) -> bool {
        self.issuer == issuer.subject
            && issuer
                .key
                .verify(&self.tbs, &self.signature, self.signature_hash)
    }

    /// Whether the certificate may sign code (extended key usage).
    pub fn signs_code(&self) -> Result<bool, AttestError> {
        let Some(value) = self.extensions.get(EXTENDED_KEY_USAGE) else {
            return Ok(false);
        };
        let list = Reader::new(value)
            .take("key usage")?
            .expect(der::SEQUENCE, "key usage")?;
        let mut list = list.children();
        while let Some(usage) = list.next_element()? {
            if usage.tag == der::OID && der::oid(usage.value)? == CODE_SIGNING {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The timestamps of the logs it is written in, which signed all that the authority did but
    /// these timestamps.
    pub fn timestamps(&self) -> Result<Option<Timestamps<'_>>, AttestError> {
        let Some(value) = self.extensions.get(TIMESTAMPS) else {
            return Ok(None);
        };
        let list = Reader::new(value)
            .take("timestamps")?
            .expect(der::OCTET_STRING, "timestamps")?;
        let body = Reader::new(&self.tbs).take("certificate")?;
        let mut fields = body.children();
        let mut kept = Vec::new();
        while let Some(field) = fields.next_element()? {
            if field.tag != 0xa3 {
                kept.extend_from_slice(field.raw);
                continue;
            }
            let mut all = field
                .children()
                .take("extensions")?
                .expect(der::SEQUENCE, "extensions")?
                .children();
            let mut others = Vec::new();
            while let Some(extension) = all.next_element()? {
                let id = extension.children().take("extension")?;
                if der::oid(id.value)? != TIMESTAMPS {
                    others.extend_from_slice(extension.raw);
                }
            }
            kept.extend(der::element(0xa3, &der::element(der::SEQUENCE, &others)));
        }
        Ok(Some(Timestamps {
            list: list.value,
            body: der::element(der::SEQUENCE, &kept),
        }))
    }

    /// The URIs and e-mail addresses of its subject alternative names.
    pub fn alternative_names(&self) -> Result<Vec<String>, AttestError> {
        let Some(value) = self.extensions.get(SUBJECT_ALT_NAME) else {
            return Ok(Vec::new());
        };
        let names = Reader::new(value)
            .take("alternative names")?
            .expect(der::SEQUENCE, "alternative names")?;
        let mut names = names.children();
        let mut found = Vec::new();
        while let Some(name) = names.next_element()? {
            // [1] rfc822Name, [6] uniformResourceIdentifier.
            if name.tag == 0x81 || name.tag == 0x86 {
                found.push(String::from_utf8_lossy(name.value).into_owned());
            }
        }
        Ok(found)
    }

    /// A Fulcio extension (`1.3.6.1.4.1.57264.1.<n>`) as text: a DER UTF8String in
    /// the current ones, the raw bytes in the first ones (1 to 6).
    pub fn fulcio(&self, n: u32) -> Option<String> {
        let value = self.extensions.get(&format!("1.3.6.1.4.1.57264.1.{n}"))?;
        if n <= 6 {
            return String::from_utf8(value.clone()).ok();
        }
        let element: Element<'_> = Reader::new(value).take("extension").ok()?;
        (element.tag == der::UTF8_STRING)
            .then(|| String::from_utf8(element.value.to_vec()).ok())
            .flatten()
    }
}

/// The bytes of a BIT STRING without unused bits.
fn bits(element: Element<'_>) -> Result<&[u8], AttestError> {
    match element.value.split_first() {
        Some((0, bytes)) => Ok(bytes),
        _ => Err(bad("a BIT STRING with unused bits".to_owned())),
    }
}

/// The DER of a PEM block (`-----BEGIN …-----`), or `None` if it is not one.
pub fn pem(text: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let body: String = text
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .map(str::trim)
        .collect();
    base64::engine::general_purpose::STANDARD.decode(body).ok()
}
