//! Ed25519 signatures: who published a registry.
//!
//! Keys and signatures are written as text, so that they can be pasted in a
//! terminal, a README or a configuration file:
//!
//! - a public key: `ed25519:` and 64 hexadecimal characters;
//! - a secret key: `ed25519-secret:` and 64 hexadecimal characters (keep it secret);
//! - a signature: 128 hexadecimal characters.
//!
//! Every signed message starts with a context string, so that a signature made for
//! one purpose can never be taken for another.

use std::fmt;

use ed25519_dalek::{Signature as Ed25519Signature, Signer, SigningKey, VerifyingKey};

/// The prefix of a public key.
pub const PUBLIC_PREFIX: &str = "ed25519:";
/// The prefix of a secret key.
pub const SECRET_PREFIX: &str = "ed25519-secret:";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignatureError {
    #[error("`{0}` is not a public key: `ed25519:` and 64 hexadecimal characters are expected")]
    InvalidPublicKey(String),
    #[error(
        "this is not a secret key: `ed25519-secret:` and 64 hexadecimal characters are expected"
    )]
    InvalidSecretKey,
    #[error("this is not a signature: 128 hexadecimal characters are expected")]
    InvalidSignature,
    #[error("the signature does not match: the content was changed, or signed with another key")]
    Mismatch,
    #[error("no randomness for a new key: {0}")]
    Randomness(String),
}

/// A public key: what verifies signatures.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PublicKey(VerifyingKey);

impl PublicKey {
    pub fn parse(text: &str) -> Result<Self, SignatureError> {
        let invalid = || SignatureError::InvalidPublicKey(text.trim().to_owned());
        let hex = text
            .trim()
            .strip_prefix(PUBLIC_PREFIX)
            .ok_or_else(invalid)?;
        let bytes: [u8; 32] = decode(hex).ok_or_else(invalid)?;
        VerifyingKey::from_bytes(&bytes)
            .map(PublicKey)
            .map_err(|_| invalid())
    }

    /// Checks that `signature` was made by the secret key of this key, for
    /// `message` in `context`.
    pub fn verify(
        &self,
        context: &str,
        message: &[u8],
        signature: &Signature,
    ) -> Result<(), SignatureError> {
        self.0
            .verify_strict(&framed(context, message), &signature.0)
            .map_err(|_| SignatureError::Mismatch)
    }

    /// The first characters of the key, enough to tell keys apart.
    pub fn short(&self) -> String {
        let text = self.to_string();
        text[..PUBLIC_PREFIX.len() + 16].to_owned()
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{PUBLIC_PREFIX}{}", encode(self.0.as_bytes()))
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({self})")
    }
}

/// A secret key: what signs. It is never printed.
pub struct SecretKey(SigningKey);

impl SecretKey {
    /// A new key, from the randomness of the system.
    pub fn generate() -> Result<Self, SignatureError> {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).map_err(|e| SignatureError::Randomness(e.to_string()))?;
        Ok(SecretKey(SigningKey::from_bytes(&seed)))
    }

    /// Reads a key written by [`to_text`](Self::to_text): lines starting with `#`
    /// are comments.
    pub fn parse(text: &str) -> Result<Self, SignatureError> {
        let line = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with('#'))
            .ok_or(SignatureError::InvalidSecretKey)?;
        let hex = line
            .strip_prefix(SECRET_PREFIX)
            .ok_or(SignatureError::InvalidSecretKey)?;
        let seed: [u8; 32] = decode(hex).ok_or(SignatureError::InvalidSecretKey)?;
        Ok(SecretKey(SigningKey::from_bytes(&seed)))
    }

    /// The key as it is saved in a file.
    pub fn to_text(&self) -> String {
        format!(
            "# A FERRO signing key. Keep it secret: whoever has it can sign in your name.\n# Public key: {}\n{SECRET_PREFIX}{}\n",
            self.public(),
            encode(self.0.as_bytes())
        )
    }

    pub fn public(&self) -> PublicKey {
        PublicKey(self.0.verifying_key())
    }

    pub fn sign(&self, context: &str, message: &[u8]) -> Signature {
        Signature(self.0.sign(&framed(context, message)))
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretKey(public {})", self.public())
    }
}

/// A signature.
#[derive(Clone, PartialEq, Eq)]
pub struct Signature(Ed25519Signature);

impl Signature {
    pub fn parse(text: &str) -> Result<Self, SignatureError> {
        let bytes: [u8; 64] = decode(text.trim()).ok_or(SignatureError::InvalidSignature)?;
        Ok(Signature(Ed25519Signature::from_bytes(&bytes)))
    }
}

impl fmt::Display for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&encode(&self.0.to_bytes()))
    }
}

impl fmt::Debug for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Signature({self})")
    }
}

/// `context`, a newline, then the message.
fn framed(context: &str, message: &[u8]) -> Vec<u8> {
    let mut framed = Vec::with_capacity(context.len() + 1 + message.len());
    framed.extend_from_slice(context.as_bytes());
    framed.push(b'\n');
    framed.extend_from_slice(message);
    framed
}

fn encode(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
        hex.push(char::from_digit(u32::from(byte & 0xf), 16).unwrap_or('0'));
    }
    hex
}

fn decode<const N: usize>(hex: &str) -> Option<[u8; N]> {
    let hex = hex.as_bytes();
    if hex.len() != N * 2 {
        return None;
    }
    let mut bytes = [0u8; N];
    for (byte, pair) in bytes.iter_mut().zip(hex.chunks(2)) {
        let high = char::from(pair[0]).to_digit(16)?;
        let low = char::from(pair[1]).to_digit(16)?;
        *byte = u8::try_from(high * 16 + low).ok()?;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_verifies_with_its_key_only() {
        let key = SecretKey::generate().unwrap();
        let public = key.public();
        let signature = key.sign("ferro-test", b"hello");
        public.verify("ferro-test", b"hello", &signature).unwrap();
        // Another message, another context, another key: refused.
        assert_eq!(
            public.verify("ferro-test", b"hellO", &signature),
            Err(SignatureError::Mismatch)
        );
        assert_eq!(
            public.verify("ferro-other", b"hello", &signature),
            Err(SignatureError::Mismatch)
        );
        let other = SecretKey::generate().unwrap().public();
        assert_ne!(other, public);
        assert!(other.verify("ferro-test", b"hello", &signature).is_err());
    }

    #[test]
    fn keys_and_signatures_round_trip_as_text() {
        let key = SecretKey::generate().unwrap();
        let text = key.to_text();
        assert!(text.contains(&key.public().to_string()));
        let again = SecretKey::parse(&text).unwrap();
        assert_eq!(again.public(), key.public());
        let public = PublicKey::parse(&format!("  {}\n", key.public())).unwrap();
        assert_eq!(public, key.public());
        assert_eq!(public.short().len(), "ed25519:".len() + 16);
        let signature = key.sign("c", b"m");
        assert_eq!(Signature::parse(&signature.to_string()).unwrap(), signature);
        // The secret key is never shown by Debug.
        assert!(!format!("{key:?}").contains(SECRET_PREFIX));
    }

    #[test]
    fn malformed_text_is_refused() {
        let public = SecretKey::generate().unwrap().public().to_string();
        for bad in [
            "",
            "ed25519:",
            &public[PUBLIC_PREFIX.len()..],
            &public[..public.len() - 1],
            &format!("{public}0"),
            &public.replace("ed25519:", "rsa:"),
            &format!("ed25519:{}", "zz".repeat(32)),
        ] {
            assert!(PublicKey::parse(bad).is_err(), "{bad}");
        }
        assert!(SecretKey::parse("# only a comment\n").is_err());
        assert!(SecretKey::parse(&public).is_err());
        assert!(Signature::parse("abc").is_err());
        assert!(Signature::parse(&"g".repeat(128)).is_err());
    }

    #[test]
    fn known_vector() {
        // RFC 8032, test 1: the secret key and its public key.
        let key = SecretKey::parse(
            "ed25519-secret:9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
        )
        .unwrap();
        assert_eq!(
            key.public().to_string(),
            "ed25519:d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
        );
    }
}
