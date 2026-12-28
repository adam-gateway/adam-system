//! The public key a person uploads.

use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED, ED25519, ParsedPublicKey, UnparsedPublicKey};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use orch_core::CallKey;

/// The most bytes of a PEM that is read.
pub const MAX_PEM_BYTES: usize = 1024;

const BEGIN: &str = "-----BEGIN PUBLIC KEY-----";
const END: &str = "-----END PUBLIC KEY-----";

/// The `SubjectPublicKeyInfo` before an Ed25519 key's 32 bytes (RFC 8410).
const ED25519_SPKI: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];
/// The `SubjectPublicKeyInfo` before a P-256 key's uncompressed point (RFC 5480).
const P256_SPKI: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

/// Why a text is not a key that can be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum KeyError {
    /// It is a private key: whoever sent it should make a new pair.
    #[error("this is a private key")]
    Private,
    /// It is not one PEM block of a public key.
    #[error("this is not a public key in PEM")]
    NotPem,
    /// It is a key of another kind than Ed25519 or P-256, or not a valid one.
    #[error("the key is not an Ed25519 or P-256 key")]
    Unsupported,
}

/// Reads a public key in PEM (`-----BEGIN PUBLIC KEY-----`).
///
/// # Errors
/// [`KeyError`].
pub fn read_public_key(pem: &str) -> Result<CallKey, KeyError> {
    if pem.contains("PRIVATE KEY") {
        return Err(KeyError::Private);
    }
    if pem.len() > MAX_PEM_BYTES {
        return Err(KeyError::NotPem);
    }
    let body = pem
        .trim()
        .strip_prefix(BEGIN)
        .and_then(|rest| rest.strip_suffix(END))
        .ok_or(KeyError::NotPem)?;
    let packed: String = body.split_ascii_whitespace().collect();
    let der = STANDARD.decode(packed).map_err(|_| KeyError::NotPem)?;
    let key = if let Some(bytes) = der.strip_prefix(&ED25519_SPKI) {
        CallKey::from_parts("ed25519", bytes)
    } else if let Some(bytes) = der.strip_prefix(&P256_SPKI) {
        CallKey::from_parts("p256", bytes)
    } else {
        None
    };
    let key = key.ok_or(KeyError::Unsupported)?;
    let valid = match &key {
        CallKey::Ed25519(bytes) => ParsedPublicKey::new(&ED25519, bytes),
        CallKey::P256(bytes) => ParsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, bytes),
    };
    valid.map_err(|_| KeyError::Unsupported)?;
    Ok(key)
}

/// The key in PEM, as [`read_public_key`] reads it.
pub fn public_key_pem(key: &CallKey) -> String {
    let mut der = match key {
        CallKey::Ed25519(_) => ED25519_SPKI.to_vec(),
        CallKey::P256(_) => P256_SPKI.to_vec(),
    };
    der.extend_from_slice(key.bytes());
    let mut pem = String::from(BEGIN);
    for (i, c) in STANDARD.encode(der).chars().enumerate() {
        if i % 64 == 0 {
            pem.push('\n');
        }
        pem.push(c);
    }
    pem.push('\n');
    pem.push_str(END);
    pem.push('\n');
    pem
}

/// The name of the key's algorithm in RFC 9421.
pub(crate) fn algorithm(key: &CallKey) -> &'static str {
    match key {
        CallKey::Ed25519(_) => "ed25519",
        CallKey::P256(_) => "ecdsa-p256-sha256",
    }
}

/// Whether `signature` is the key's over `message`.
pub(crate) fn signed(key: &CallKey, message: &[u8], signature: &[u8]) -> bool {
    let checked = match key {
        CallKey::Ed25519(bytes) => {
            UnparsedPublicKey::new(&ED25519, bytes).verify(message, signature)
        }
        CallKey::P256(bytes) => {
            UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, bytes).verify(message, signature)
        }
    };
    checked.is_ok()
}
