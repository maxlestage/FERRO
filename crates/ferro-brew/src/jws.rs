//! The signature of Homebrew's catalog: a JWS (RFC 7515) whose payload is not
//! encoded (RFC 7797), signed with RSA-PSS and SHA-512 by a key published in
//! Homebrew's own sources and embedded here. Nothing is read of a catalog that does
//! not verify.

use base64::Engine;
use base64::engine::{GeneralPurpose, GeneralPurposeConfig, general_purpose};
use ring::signature::{
    ECDSA_P256_SHA256_FIXED, RSA_PSS_2048_8192_SHA512, UnparsedPublicKey, VerificationAlgorithm,
};
use serde::Deserialize;

use crate::BrewError;

/// The key `homebrew-1` (Homebrew, `api/homebrew-1.pem`).
const KEY: &str = include_str!("homebrew-1.pem");
const KEY_ID: &str = "homebrew-1";

const URL_SAFE: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
);

/// Who signs a catalog.
#[derive(Clone, Debug)]
pub struct Key {
    id: String,
    /// The name of its algorithm, which a document must give too.
    algorithm: &'static str,
    verifies: &'static dyn VerificationAlgorithm,
    public: Vec<u8>,
}

impl Key {
    /// Someone else than Homebrew, by a point of P-256.
    pub fn new(id: &str, public: &[u8]) -> Key {
        Key {
            id: id.to_owned(),
            algorithm: "ES256",
            verifies: &ECDSA_P256_SHA256_FIXED,
            public: public.to_vec(),
        }
    }

    pub fn homebrew() -> Result<Key, BrewError> {
        Ok(Key {
            id: KEY_ID.to_owned(),
            algorithm: "PS512",
            verifies: &RSA_PSS_2048_8192_SHA512,
            public: public_key()?,
        })
    }
}

#[derive(Deserialize)]
struct Document {
    payload: String,
    #[serde(default)]
    signatures: Vec<Signature>,
}

#[derive(Deserialize)]
struct Signature {
    protected: String,
    signature: String,
    header: Header,
}

#[derive(Deserialize)]
struct Header {
    kid: String,
}

#[derive(Deserialize)]
struct Protected {
    alg: String,
    /// Absent means `true`: an encoded payload, which is not what is signed here.
    b64: Option<bool>,
    #[serde(default)]
    crit: Vec<String>,
}

/// The payload of a signed document, once its signature verified.
pub fn open(document: &[u8]) -> Result<String, BrewError> {
    open_with(document, &Key::homebrew()?)
}

/// The RSA key as `ring` takes it: PKCS#1, which is the end of the PEM file's
/// SubjectPublicKeyInfo.
fn public_key() -> Result<Vec<u8>, BrewError> {
    let text: String = KEY
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect();
    let spki = general_purpose::STANDARD
        .decode(text)
        .map_err(|e| BrewError::Signature(format!("the key of Homebrew: {e}")))?;
    // SEQUENCE { SEQUENCE { rsaEncryption, NULL }, BIT STRING { RSAPublicKey } }: 24
    // bytes ahead of the key for a modulus of 4096 bits.
    spki.get(24..)
        .map(<[u8]>::to_vec)
        .ok_or_else(|| BrewError::Signature("the key of Homebrew is cut".to_owned()))
}

/// The same, signed with another key.
pub fn open_with(document: &[u8], key: &Key) -> Result<String, BrewError> {
    let refused = |problem: &str| BrewError::Signature(problem.to_owned());
    let document: Document = serde_json::from_slice(document)
        .map_err(|e| BrewError::Signature(format!("not a signed document: {e}")))?;
    let signature = document
        .signatures
        .iter()
        .find(|s| s.header.kid == key.id)
        .ok_or_else(|| {
            refused("it is not signed with the key FERRO knows (`homebrew-1`): Homebrew may have changed its key, update FERRO")
        })?;
    let protected = URL_SAFE
        .decode(&signature.protected)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Protected>(&bytes).ok())
        .ok_or_else(|| refused("its header cannot be read"))?;
    if protected.alg != key.algorithm || protected.b64 != Some(false) || protected.crit != ["b64"] {
        return Err(refused("it is not signed the way Homebrew signs"));
    }
    let bytes = URL_SAFE
        .decode(&signature.signature)
        .map_err(|_| refused("its signature cannot be read"))?;
    let mut signed = Vec::with_capacity(signature.protected.len() + 1 + document.payload.len());
    signed.extend_from_slice(signature.protected.as_bytes());
    signed.push(b'.');
    signed.extend_from_slice(document.payload.as_bytes());
    UnparsedPublicKey::new(key.verifies, &key.public)
        .verify(&signed, &bytes)
        .map_err(|_| refused("its signature is not Homebrew's: it was changed on the way"))?;
    Ok(document.payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real document, as published on 2026-12-23.
    const MIGRATIONS: &str = include_str!("../tests/fixtures/formula_tap_migrations.jws.json");

    #[test]
    fn a_catalog_signed_by_homebrew_is_opened() {
        let payload = open(MIGRATIONS.as_bytes()).unwrap();
        let migrations: std::collections::BTreeMap<String, String> =
            serde_json::from_str(&payload).unwrap();
        assert_eq!(migrations["android-ndk"], "homebrew/cask");
    }

    #[test]
    fn a_changed_catalog_is_refused() {
        // One letter of the payload.
        let changed = MIGRATIONS.replacen("android-ndk", "android-ndl", 1);
        assert_ne!(changed, MIGRATIONS);
        let error = open(changed.as_bytes()).unwrap_err().to_string();
        assert!(error.contains("not Homebrew's"), "{error}");
        // The signature of someone else, an unknown key, another algorithm.
        let other = MIGRATIONS.replace("homebrew-1", "homebrew-2");
        assert!(
            open(other.as_bytes())
                .unwrap_err()
                .to_string()
                .contains("homebrew-1")
        );
        let mut value: serde_json::Value = serde_json::from_str(MIGRATIONS).unwrap();
        for protected in [
            r#"{"alg":"none","b64":false,"crit":["b64"]}"#,
            r#"{"alg":"PS512","crit":["b64"]}"#,
            r#"{"alg":"PS512","b64":true,"crit":["b64"]}"#,
        ] {
            value["signatures"][0]["protected"] = URL_SAFE.encode(protected).into();
            let error = open(value.to_string().as_bytes()).unwrap_err().to_string();
            assert!(error.contains("the way Homebrew signs"), "{error}");
        }
        value["signatures"] = serde_json::json!([]);
        assert!(open(value.to_string().as_bytes()).is_err());
        assert!(open(b"{}").is_err());
        assert!(open(b"not json").is_err());
    }
}
