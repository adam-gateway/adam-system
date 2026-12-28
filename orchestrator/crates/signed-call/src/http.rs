//! One HTTP request, signed as RFC 9421 says or, by our SDK, as our compact stream ([`crate::compact`]).

use orch_core::CallKey;
use sha2::{Digest as _, Sha256, Sha512};

use crate::compact;
use crate::key::{algorithm, signed};
use crate::parse::{self, Input};

/// How old a signature may be, in seconds.
pub const MAX_AGE_SECS: i64 = 300;
/// How far ahead of the clock a signature may be dated, in seconds.
pub const MAX_AHEAD_SECS: i64 = 60;

/// What every signature covers: the call it is for, and its body.
const REQUIRED: [&str; 3] = ["@method", "@path", "content-digest"];

/// A request, as it was received.
pub struct Incoming<'a> {
    /// The method, in capitals.
    pub method: &'a str,
    /// The path, with no query.
    pub path: &'a str,
    /// The host the request names.
    pub authority: Option<&'a str>,
    /// The value of a header by its lower-case name; several of one name joined by `, `.
    pub header: &'a (dyn Fn(&str) -> Option<String> + Sync),
    /// The exact bytes of the body.
    pub body: &'a [u8],
}

/// Why a request is not one of the key's holder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CallError {
    /// `Signature-Input` or `Signature` is missing, or is not one signature in the form of the RFC.
    #[error("the request has no readable Signature-Input and Signature with one signature")]
    Unsigned,
    /// It does not cover what it must.
    #[error(
        "the signature must cover \"@method\", \"@path\" and \"content-digest\", and name `created`"
    )]
    Uncovered,
    /// It covers something the request does not have, or this server cannot see.
    #[error("the signature covers a component this request does not have")]
    UnknownComponent,
    /// `Content-Digest` is missing or is not the body's.
    #[error("Content-Digest is not the sha-256 or sha-512 of the body")]
    Digest,
    /// It is older than [`MAX_AGE_SECS`], or its own end has passed.
    #[error("the signature is too old")]
    Expired,
    /// It is dated more than [`MAX_AHEAD_SECS`] ahead.
    #[error("the signature is dated in the future")]
    Ahead,
    /// It is not the key's.
    #[error("the signature does not match the public key of this trigger")]
    Mismatch,
    /// The body says it is the signed compact stream, and is not one for this request.
    #[error("the body is not a signed stream for this address")]
    Stream,
}

/// A call that the key's holder made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedCall {
    /// The same for the same call, however its signature is written. Two calls that are meant to be two differ in their
    /// date, their nonce or their body.
    pub id: [u8; 32],
    /// What the caller says.
    pub body: Vec<u8>,
}

/// Checks `request` against `key` at `now` (whole seconds since the Unix epoch): the signed compact stream when its content
/// type says so, else a signature as RFC 9421 says.
///
/// # Errors
/// [`CallError`].
pub fn verify(key: &CallKey, request: &Incoming<'_>, now: i64) -> Result<SignedCall, CallError> {
    if compact::is_compact(request) {
        return compact::verify(key, request, now);
    }
    Ok(SignedCall {
        id: verify_http(key, request, now)?,
        body: request.body.to_vec(),
    })
}

/// Answers the SHA-256 of what was signed.
fn verify_http(key: &CallKey, request: &Incoming<'_>, now: i64) -> Result<[u8; 32], CallError> {
    let (input, signature) = signature_of(request)?;
    let covered = |name: &&str| input.components.iter().any(|c| c == name);
    if !REQUIRED.iter().all(covered) {
        return Err(CallError::Uncovered);
    }
    let created = input.number("created").ok_or(CallError::Uncovered)?;
    if created > now.saturating_add(MAX_AHEAD_SECS) {
        return Err(CallError::Ahead);
    }
    let ended = input.has("expires") && input.number("expires").is_none_or(|end| end < now);
    if ended || created < now.saturating_sub(MAX_AGE_SECS) {
        return Err(CallError::Expired);
    }
    let digest = (request.header)("content-digest").ok_or(CallError::Digest)?;
    if !is_digest_of(&digest, request.body) {
        return Err(CallError::Digest);
    }
    check(key, request, &input, &signature)
}

fn signature_of(request: &Incoming<'_>) -> Result<(Input, Vec<u8>), CallError> {
    let input = (request.header)("signature-input")
        .and_then(|value| parse::input(&value))
        .ok_or(CallError::Unsigned)?;
    let signature = (request.header)("signature")
        .and_then(|value| parse::signature(&value, &input.label))
        .ok_or(CallError::Unsigned)?;
    Ok((input, signature))
}

/// The signature alone, over whatever it covers.
fn check(
    key: &CallKey,
    request: &Incoming<'_>,
    input: &Input,
    signature: &[u8],
) -> Result<[u8; 32], CallError> {
    if input.has("alg") && input.text("alg") != Some(algorithm(key)) {
        return Err(CallError::Mismatch);
    }
    let base = base_of(request, input)?;
    if !signed(key, base.as_bytes(), signature) {
        return Err(CallError::Mismatch);
    }
    Ok(Sha256::digest(base.as_bytes()).into())
}

/// The signature base (RFC 9421, 2.5).
fn base_of(request: &Incoming<'_>, input: &Input) -> Result<String, CallError> {
    let mut base = String::new();
    for name in &input.components {
        let value = match name.as_str() {
            "@method" => Some(request.method.to_owned()),
            "@path" => Some(request.path.to_owned()),
            "@authority" => request.authority.map(str::to_ascii_lowercase),
            other if other.starts_with('@') || other != other.to_ascii_lowercase() => None,
            header => (request.header)(header).map(|value| value.trim().to_owned()),
        };
        let value = value.ok_or(CallError::UnknownComponent)?;
        base.push_str(&format!("\"{name}\": {value}\n"));
    }
    base.push_str(&format!("\"@signature-params\": {}", input.params_line()));
    Ok(base)
}

/// Whether `field` holds a digest this knows, and every one it knows is the body's.
fn is_digest_of(field: &str, body: &[u8]) -> bool {
    let Some(digests) = parse::digests(field) else {
        return false;
    };
    let mut known = 0;
    for (name, digest) in digests {
        let same = match name.as_str() {
            "sha-256" => digest[..] == Sha256::digest(body)[..],
            "sha-512" => digest[..] == Sha512::digest(body)[..],
            _ => continue,
        };
        if !same {
            return false;
        }
        known += 1;
    }
    known > 0
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::read_public_key;

    const RFC_KEY: &str = "-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEAJrQLj5P/89iXES9+vFgrIy29clF9CC/oPPsw3c5D0bs=
-----END PUBLIC KEY-----";

    /// RFC 9421, B.2.6. It covers no digest, so only the signature itself is checked here.
    #[test]
    fn the_example_of_the_rfc_holds() {
        let header = |name: &str| {
            let value = match name {
                "date" => "Tue, 20 Apr 2021 02:07:55 GMT",
                "content-type" => "application/json",
                "content-length" => "18",
                "signature-input" => {
                    "sig-b26=(\"date\" \"@method\" \"@path\" \"@authority\" \"content-type\" \
                     \"content-length\");created=1618884473;keyid=\"test-key-ed25519\""
                }
                "signature" => {
                    "sig-b26=:wqcAqbmYJ2ji2glfAMaRy4gruYYnx2nEFN2HN6jrnDnQCK1u02Gb04v9EDgwUPiu4A0w6vuQv5lIp5WPpBKRCw==:"
                }
                _ => return None,
            };
            Some(value.to_owned())
        };
        let request = Incoming {
            method: "POST",
            path: "/foo",
            authority: Some("example.com"),
            header: &header,
            body: b"{\"hello\": \"world\"}",
        };
        let key = read_public_key(RFC_KEY).unwrap();
        let (input, signature) = signature_of(&request).unwrap();
        assert!(check(&key, &request, &input, &signature).is_ok());
        let elsewhere = Incoming {
            path: "/bar",
            ..request
        };
        let refused = check(&key, &elsewhere, &input, &signature);
        assert_eq!(refused, Err(CallError::Mismatch));
        // and as a call it is refused: nothing ties it to its body
        assert_eq!(
            verify(&key, &elsewhere, 1_618_884_473),
            Err(CallError::Uncovered)
        );
    }

    /// RFC 9530, B.1 and the request of RFC 9421, B.2.
    #[test]
    fn a_digest_is_the_bodys() {
        let body = b"{\"hello\": \"world\"}";
        let sha512 = "sha-512=:WZDPaVn/7XgHaAy8pmojAkGWoRx2UFChF41A2svX+TaPm+AbwAgBWnrIiYllu7BNNyealdVLvRwEmTHWXvJwew==:";
        assert!(is_digest_of(sha512, body));
        assert!(!is_digest_of(sha512, b"{}"));
        assert!(!is_digest_of("md5=:YQ==:", body));
        assert!(!is_digest_of(&format!("{sha512}, sha-256=:YQ==:"), body));
    }
}
