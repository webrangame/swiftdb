use crate::{Error, Result};
use chacha20poly1305::{XChaCha20Poly1305, aead::KeyInit};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub const ENCRYPTION_KEY_SIZE: usize = 32;
pub(crate) const NONCE_SIZE: usize = 24;
pub(crate) const TAG_SIZE: usize = 16;

#[derive(Clone)]
pub(crate) struct EncryptionKey(Zeroizing<[u8; ENCRYPTION_KEY_SIZE]>);

impl EncryptionKey {
    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let key = bytes
            .try_into()
            .map_err(|_| Error::InvalidEncryptionKeyLength)?;
        Ok(Self(Zeroizing::new(key)))
    }

    pub(crate) fn cipher(&self) -> Result<XChaCha20Poly1305> {
        XChaCha20Poly1305::new_from_slice(&self.0[..])
            .map_err(|_| Error::InvalidEncryptionKeyLength)
    }

    pub(crate) fn matches(&self, candidate: &[u8]) -> bool {
        candidate.len() == ENCRYPTION_KEY_SIZE && bool::from(self.0[..].ct_eq(candidate))
    }
}

pub(crate) struct EncryptionContext {
    pub(crate) key: EncryptionKey,
    pub(crate) file_id: [u8; NONCE_SIZE],
    pub(crate) format_version: u16,
    pub(crate) next_frame_sequence: Option<u64>,
}

pub(crate) fn random_nonce() -> Result<[u8; NONCE_SIZE]> {
    let mut nonce = [0; NONCE_SIZE];
    getrandom::getrandom(&mut nonce)
        .map_err(|error| Error::RandomnessUnavailable(error.to_string()))?;
    Ok(nonce)
}
