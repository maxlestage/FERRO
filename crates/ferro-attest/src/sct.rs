//! Certificate transparency (RFC 6962): the authority writes each certificate it issues in a
//! public log, whose signed timestamps are in the certificate. One without could have been
//! issued unseen.

use sha2::{Digest, Sha256};

use crate::cert::{Certificate, Hash, Timestamps};
use crate::{AttestError, Log, invalid, within};

/// SHA-256 and ECDSA, as TLS numbers them.
const ECDSA_SHA256: [u8; 2] = [4, 3];

/// Whether the logs of `certificate`, issued by `issuer`, hold it: all those it names. A root
/// of trust that knows of no such log, as one made for itself, asks for nothing.
pub(crate) fn written(
    certificate: &Certificate,
    issuer: &Certificate,
    logs: &[Log],
) -> Result<(), AttestError> {
    if logs.is_empty() {
        return Ok(());
    }
    let missing = || invalid("its certificate is in no public log");
    let Timestamps { list, body } = certificate.timestamps()?.ok_or_else(missing)?;
    let mut list = Bytes(list);
    let mut all = Bytes(list.prefixed()?);
    if !list.0.is_empty() || all.0.is_empty() {
        return Err(missing());
    }
    while !all.0.is_empty() {
        let mut one = Bytes(all.prefixed()?);
        let version = one.take(1)?;
        if version != [0] {
            let what = "its certificate has timestamps of a version FERRO does not know";
            return Err(AttestError::Unsupported(what.to_owned()));
        }
        let id = one.take(32)?;
        let time = one.take(8)?;
        let extensions = one.prefixed()?;
        let algorithm = one.take(2)?;
        let signature = one.prefixed()?;
        let log = logs.iter().find(|log| log.id == id);
        // One that came after this FERRO proves nothing either way.
        let log = log.ok_or_else(|| {
            let what = "its certificate is in a public log FERRO does not know";
            AttestError::Unsupported(what.to_owned())
        })?;
        let at = time
            .iter()
            .fold(0u64, |all, byte| (all << 8) | *byte as u64);
        if !within((at / 1000) as i64, log.from, log.until) {
            return Err(invalid(
                "the key of the log of its certificate was not valid",
            ));
        }
        let length = |bytes: &[u8], size: usize| {
            let all = bytes.len().to_be_bytes();
            all[all.len() - size..].to_vec()
        };
        // A timestamp of a certificate: version, kind; then the entry of one to be signed.
        let signed = [
            &[0, 0],
            time,
            &[0, 1],
            Sha256::digest(&issuer.spki).as_slice(),
            &length(&body, 3),
            &body,
            &length(extensions, 2),
            extensions,
        ]
        .concat();
        let holds = algorithm == ECDSA_SHA256 && log.key.verify(&signed, signature, Hash::Sha256);
        if !one.0.is_empty() || !holds {
            return Err(invalid(
                "the public log of its certificate does not vouch for it",
            ));
        }
    }
    Ok(())
}

/// What is left to read.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], AttestError> {
        let (taken, rest) = self.0.split_at_checked(count).ok_or_else(|| {
            AttestError::Malformed("the timestamps of its certificate are cut short".to_owned())
        })?;
        self.0 = rest;
        Ok(taken)
    }

    /// What follows its length, in two bytes.
    fn prefixed(&mut self) -> Result<&'a [u8], AttestError> {
        let length = self.take(2)?;
        self.take(usize::from(length[0]) << 8 | usize::from(length[1]))
    }
}
