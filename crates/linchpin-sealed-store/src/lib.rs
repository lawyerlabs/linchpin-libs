//! Encrypted record primitives, independent of product policy.
//!
//! Optional Unix filesystem helpers handle key files, atomic writes and locking.
//! Each store keeps its own record types, limits, retention and access rules.
//!
//! Record format: `version(1) ‖ nonce(12) ‖ AES-256-GCM(plaintext)`. The caller supplies the
//! associated data, which must bind the record to its ID so that files cannot be exchanged.

#![forbid(unsafe_code)]

#[cfg(all(feature = "unix-filesystem", not(unix)))]
compile_error!("the unix-filesystem feature is supported only on Unix");
#[cfg(all(feature = "unix-filesystem", unix))]
mod filesystem;
#[cfg(all(feature = "unix-filesystem", unix))]
pub use filesystem::*;

use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead, KeyInit, Nonce, Payload};
use std::fmt;
use zeroize::Zeroizing;

const VERSION: u8 = 1;
const NONCE_LEN: usize = 12;
const GCM_TAG_LEN: usize = 16;
/// Length of a store key in bytes.
pub const KEY_LEN: usize = 32;

/// Typed errors. Messages never include key or record content.
#[derive(Debug, PartialEq, Eq)]
pub enum StoreError {
    /// Record ID is not 32 lowercase hex characters.
    InvalidId,
    /// No file at the given path.
    NotFound,
    /// Key file has the wrong type, permissions or length, or is a symlink.
    BadKey(&'static str),
    /// Record is truncated, has an unknown version, or does not decrypt.
    Corrupt,
    /// File is larger than the caller's limit.
    TooLarge,
    /// State directory already held by another process.
    InUse,
    /// Filesystem or random-source failure.
    Io(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId => f.write_str("invalid record id"),
            Self::NotFound => f.write_str("record not found"),
            Self::BadKey(why) => write!(f, "store key: {why}"),
            Self::Corrupt => f.write_str("record is corrupt"),
            Self::TooLarge => f.write_str("record exceeds maximum allowed size"),
            Self::InUse => f.write_str("state directory already in use"),
            Self::Io(e) => write!(f, "store I/O: {e}"),
        }
    }
}

impl std::error::Error for StoreError {}

/// Seals and opens records with one key.
pub struct Cipher(Aes256Gcm);

impl fmt::Debug for Cipher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Cipher(..)")
    }
}

impl Cipher {
    pub fn new(key: &[u8; KEY_LEN]) -> Self {
        Self(Aes256Gcm::new(key.into()))
    }

    /// Encrypts `plain` under a new random nonce.
    pub fn seal(&self, plain: &[u8], aad: &[u8]) -> Result<Vec<u8>, StoreError> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|e| StoreError::Io(format!("getrandom: {e}")))?;
        let sealed = self
            .0
            .encrypt(
                &Nonce::<Aes256Gcm>::from(nonce),
                Payload { msg: plain, aad },
            )
            .map_err(|_| StoreError::Io("encrypt failed".to_owned()))?;
        let mut record = Vec::with_capacity(1 + NONCE_LEN + sealed.len());
        record.push(VERSION);
        record.extend_from_slice(&nonce);
        record.extend_from_slice(&sealed);
        Ok(record)
    }

    /// Decrypts a record made by `seal` with the same `aad`.
    pub fn open(&self, record: &[u8], aad: &[u8]) -> Result<Zeroizing<Vec<u8>>, StoreError> {
        let (&version, rest) = record.split_first().ok_or(StoreError::Corrupt)?;
        if version != VERSION || rest.len() < NONCE_LEN + GCM_TAG_LEN {
            return Err(StoreError::Corrupt);
        }
        let (nonce, sealed) = rest.split_at(NONCE_LEN);
        let nonce: [u8; NONCE_LEN] = nonce.try_into().map_err(|_| StoreError::Corrupt)?;
        self.0
            .decrypt(
                &Nonce::<Aes256Gcm>::from(nonce),
                Payload { msg: sealed, aad },
            )
            .map(Zeroizing::new)
            .map_err(|_| StoreError::Corrupt)
    }
}
