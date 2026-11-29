//! The transparency log (Rekor): its promise that an entry was logged (a signed
//! entry timestamp), the proof that the entry is in the tree, and the signed
//! checkpoint of that tree.

use sha2::{Digest, Sha256};

use crate::bundle::{Entry, Proof};
use crate::cert::PublicKey;

/// Whether the log's key signed the promise of this entry: the canonical JSON of
/// its body, time, log and index.
pub fn promise_holds(entry: &Entry, key: &PublicKey, promise: &[u8]) -> bool {
    use base64::Engine;
    let body = base64::engine::general_purpose::STANDARD.encode(&entry.body);
    // Canonical JSON: keys sorted, no space.
    let signed = format!(
        "{{\"body\":{},\"integratedTime\":{},\"logID\":\"{}\",\"logIndex\":{}}}",
        serde_json::Value::String(body),
        entry.integrated_time,
        hex(&entry.log_id),
        entry.log_index
    );
    key.verify(signed.as_bytes(), promise, key.default_hash())
}

/// Whether the proof leads from the entry to the root it names, and the checkpoint
/// signed by the log's key names that root (RFC 9162, inclusion proofs).
pub fn proof_holds(entry: &Entry, key: &PublicKey, proof: &Proof) -> bool {
    let leaf = {
        let mut hasher = Sha256::new();
        hasher.update([0u8]);
        hasher.update(&entry.body);
        hasher.finalize().to_vec()
    };
    let Some(root) = root_from_proof(proof.index, proof.tree_size, leaf, &proof.hashes) else {
        return false;
    };
    if root != proof.root {
        return false;
    }
    match &proof.checkpoint {
        Some(checkpoint) => checkpoint_holds(checkpoint, key, proof.tree_size, &proof.root),
        None => false,
    }
}

fn root_from_proof(index: u64, size: u64, leaf: Vec<u8>, hashes: &[Vec<u8>]) -> Option<Vec<u8>> {
    if index >= size {
        return None;
    }
    let node = |left: &[u8], right: &[u8]| {
        let mut hasher = Sha256::new();
        hasher.update([1u8]);
        hasher.update(left);
        hasher.update(right);
        hasher.finalize().to_vec()
    };
    let (mut f, mut s) = (index, size - 1);
    let mut root = leaf;
    for hash in hashes {
        if s == 0 {
            return None;
        }
        if f & 1 == 1 || f == s {
            root = node(hash, &root);
            while f & 1 == 0 && f != 0 {
                f >>= 1;
                s >>= 1;
            }
        } else {
            root = node(&root, hash);
        }
        f >>= 1;
        s >>= 1;
    }
    (s == 0).then_some(root)
}

/// A checkpoint (a signed note): its origin, the size of the tree, its root, then a
/// blank line and the signatures (`— <name> <base64 of key hint and signature>`).
fn checkpoint_holds(note: &str, key: &PublicKey, size: u64, root: &[u8]) -> bool {
    use base64::Engine;
    let Some((text, signatures)) = note.split_once("\n\n") else {
        return false;
    };
    let text = format!("{text}\n");
    let mut lines = text.lines();
    let (_origin, tree_size, tree_root) = (lines.next(), lines.next(), lines.next());
    if tree_size.and_then(|s| s.parse::<u64>().ok()) != Some(size) {
        return false;
    }
    let decoded = tree_root.and_then(|r| base64::engine::general_purpose::STANDARD.decode(r).ok());
    if decoded.as_deref() != Some(root) {
        return false;
    }
    signatures.lines().any(|line| {
        let Some(rest) = line.strip_prefix("— ") else {
            return false;
        };
        let Some((_, signature)) = rest.rsplit_once(' ') else {
            return false;
        };
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(signature) else {
            return false;
        };
        // Four bytes of key hint, then the signature.
        bytes.len() > 4 && key.verify(text.as_bytes(), &bytes[4..], key.default_hash())
    })
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(n: u8) -> Vec<u8> {
        let mut hasher = Sha256::new();
        hasher.update([0u8, n]);
        hasher.finalize().to_vec()
    }

    fn node(left: &[u8], right: &[u8]) -> Vec<u8> {
        let mut hasher = Sha256::new();
        hasher.update([1u8]);
        hasher.update(left);
        hasher.update(right);
        hasher.finalize().to_vec()
    }

    #[test]
    fn inclusion_proofs_lead_to_the_root() {
        // A tree of five leaves: ((0 1) (2 3)) 4.
        let (l0, l1, l2, l3, l4) = (leaf(0), leaf(1), leaf(2), leaf(3), leaf(4));
        let left = node(&node(&l0, &l1), &node(&l2, &l3));
        let root = node(&left, &l4);
        let proof = [l3.clone(), node(&l0, &l1), l4.clone()];
        assert_eq!(
            root_from_proof(2, 5, l2.clone(), &proof),
            Some(root.clone())
        );
        assert_eq!(
            root_from_proof(4, 5, l4.clone(), std::slice::from_ref(&left)),
            Some(root.clone())
        );
        // Another leaf, a proof too short or too long: not that root.
        assert_ne!(
            root_from_proof(2, 5, l1.clone(), &proof),
            Some(root.clone())
        );
        assert_eq!(root_from_proof(2, 5, l2.clone(), &proof[..2]), None);
        assert_eq!(root_from_proof(5, 5, l4, &[left]), None);
    }
}
