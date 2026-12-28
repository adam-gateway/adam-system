//! One HTTP request whose body is our signed compact stream (`application/vnd.another.cose+cbor-seq; v=1`), as our SDK sends it.
//!
//! The signature is inside the body, so the words of the call come out of it, checked. Its key id is not read: the address
//! of the call already names the one key that may sign it.

use adam_cose_stream::cbor::{Next, next_item};
use adam_cose_stream::{
    Error, Expect, Form as Shape, Incoming as Form, Key, MEDIA_TYPE, StreamBody, Verified,
};
use orch_core::CallKey;
use sha2::{Digest as _, Sha256};

use crate::http::{CallError, Incoming, MAX_AGE_SECS, SignedCall};

/// Whether the request says that its body is the signed stream.
pub(crate) fn is_compact(request: &Incoming<'_>) -> bool {
    (request.header)("content-type").is_some_and(|value| {
        let essence = value.split(';').next().unwrap_or_default().trim();
        essence.eq_ignore_ascii_case(MEDIA_TYPE)
    })
}

/// Checks the stream against `key` at `now`. The audience it is signed for is the host of the request, in lower case.
pub(crate) fn verify(
    key: &CallKey,
    request: &Incoming<'_>,
    now: i64,
) -> Result<SignedCall, CallError> {
    let key = Key {
        ed25519: matches!(key, CallKey::Ed25519(_)),
        public: key.bytes().to_vec(),
    };
    let media_type = (request.header)("content-type").unwrap_or_default();
    let contract = (request.header)("cratestack-contract");
    let audience = request.authority.unwrap_or_default().to_ascii_lowercase();
    let expect = Expect {
        media_type: &media_type,
        audience: &audience,
        method: request.method,
        path: request.path,
        query: None,
        contract: contract.as_deref(),
        now,
        max_lifetime: MAX_AGE_SECS,
        // the body is here whole, and whoever read it held it to its limit
        max_total: u64::MAX,
    };
    let verified = Form::parse(front(request.body))
        .and_then(|form| form.verify(&key, &expect))
        .map_err(refused)?;
    let (exp, nonce, body) = match verified {
        Verified::Message(message) => (message.exp, message.nonce, message.body),
        Verified::Stream(header) => {
            let (exp, nonce) = (header.exp, header.nonce.clone());
            let mut stream = StreamBody::new(header, key, expect.max_total);
            let chunks = stream.push(request.body).map_err(refused)?;
            stream.finish().map_err(refused)?;
            (exp, nonce, chunks.concat())
        }
    };
    // Not the signature: an ECDSA one can be written in two ways, and the same call must have one id.
    let mut id = Sha256::new();
    id.update(b"compact/v1");
    id.update(exp.to_be_bytes());
    id.update((nonce.len() as u64).to_be_bytes());
    id.update(&nonce);
    id.update(Sha256::digest(&body));
    Ok(SignedCall {
        id: id.finalize().into(),
        body,
    })
}

/// What the codec reads first: a stream's configuration and header, or a whole message.
fn front(body: &[u8]) -> &[u8] {
    if !matches!(Shape::of(body), Ok(Shape::Stream)) {
        return body;
    }
    let mut end = 0;
    for _ in 0..2 {
        let Next::Item(_, used) = next_item(&body[end..]) else {
            return body;
        };
        end += used;
    }
    &body[..end]
}

fn refused(error: Error) -> CallError {
    match error {
        Error::BadSignature => CallError::Mismatch,
        Error::Expired => CallError::Expired,
        _ => CallError::Stream,
    }
}
