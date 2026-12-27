//! Catalogs signed in the form of Homebrew's, by a key made up for tests.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::json;

/// The name of that key.
pub const CATALOG_KEY_ID: &str = "for-tests";

fn key() -> SigningKey {
    SigningKey::from_slice(&[7; 32]).expect("a key")
}

/// What verifies these signatures: a point of P-256.
pub fn catalog_key() -> Vec<u8> {
    let point = key().verifying_key().to_sec1_point(false);
    point.as_bytes().to_vec()
}

/// A document with `payload` in it, and its signature.
pub fn signed_catalog(payload: &str) -> Vec<u8> {
    let protected = json!({ "alg": "ES256", "b64": false, "crit": ["b64"] });
    let protected = URL_SAFE_NO_PAD.encode(protected.to_string());
    let signature: Signature = key().sign(format!("{protected}.{payload}").as_bytes());
    json!({
        "payload": payload,
        "signatures": [{
            "protected": protected,
            "header": { "kid": CATALOG_KEY_ID },
            "signature": URL_SAFE_NO_PAD.encode(signature.to_bytes()),
        }],
    })
    .to_string()
    .into_bytes()
}
