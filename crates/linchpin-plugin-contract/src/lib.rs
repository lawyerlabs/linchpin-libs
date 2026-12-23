//! Shared External Plugins manifest and digest primitives.

#![forbid(unsafe_code)]

pub mod app;
pub mod approval;
pub mod catalogue;
pub mod manifest;
pub mod wire;

use std::fmt::Write;

pub use manifest::{App, Backend, Effect, Manifest, ManifestError, ResultKind};
use sha2::{Digest, Sha256};

/// Hash the exact manifest bytes, including whitespace.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(hex, "{byte:02x}").expect("writing to a String cannot fail");
    }
    hex
}
