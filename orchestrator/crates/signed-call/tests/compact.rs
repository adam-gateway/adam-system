//! A call as our SDK makes it: the signed compact stream, for the address it is sent to.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use adam_cose_stream::{
    Alg, Context, Kind, ShortParams, encode_short_message, encode_short_stream,
};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair as _,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use orch_core::CallKey;
use orch_signed_call::{CallError, Incoming, SignedCall, read_public_key, verify};

const NOW: i64 = 1_800_000_000;
const PATH: &str = "/webhooks/tasks/s-abcdefghijkl/abcdefghijkl";
const HOST: &str = "hooks.example.com";
const TYPE: &str = "application/vnd.another.cose+cbor-seq; v=1";

type Sign = Box<dyn Fn(&[u8]) -> Vec<u8>>;

struct Pair {
    alg: Alg,
    key: CallKey,
    sign: Sign,
}

fn ed() -> Pair {
    let pair = Ed25519KeyPair::generate().unwrap();
    Pair {
        alg: Alg::Ed25519,
        key: CallKey::from_parts("ed25519", pair.public_key().as_ref()).unwrap(),
        sign: Box::new(move |m| pair.sign(m).as_ref().to_vec()),
    }
}

fn p256() -> Pair {
    let pair = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap();
    Pair {
        alg: Alg::Esp256,
        key: CallKey::from_parts("p256", pair.public_key().as_ref()).unwrap(),
        sign: Box::new(move |m| {
            pair.sign(&SystemRandom::new(), m)
                .unwrap()
                .as_ref()
                .to_vec()
        }),
    }
}

struct Sent {
    body: Vec<u8>,
    host: &'static str,
    path: &'static str,
}

impl Pair {
    fn params(&self) -> ShortParams<'static> {
        ShortParams {
            alg: self.alg,
            context: Context {
                audience: HOST,
                method: "POST",
                path: PATH,
                query: None,
                contract: None,
            },
            content_type: "application/json",
            exp: NOW + 120,
        }
    }

    fn message(&self, words: &str, nonce: u8) -> Sent {
        let sent = encode_short_message(
            &*self.sign,
            [1; 8],
            [nonce; 8],
            &self.params(),
            words.as_bytes(),
        );
        at(sent.body)
    }

    fn stream(&self, words: &str) -> Sent {
        let sent = encode_short_stream(
            &*self.sign,
            [1; 8],
            [7; 8],
            &self.params(),
            1024,
            Kind::Bytes,
            words.as_bytes(),
        );
        at(sent.body)
    }
}

fn at(body: Vec<u8>) -> Sent {
    Sent {
        body,
        host: HOST,
        path: PATH,
    }
}

fn check(key: &CallKey, sent: &Sent, now: i64) -> Result<SignedCall, CallError> {
    let header = |name: &str| (name == "content-type").then(|| TYPE.to_owned());
    let request = Incoming {
        method: "POST",
        path: sent.path,
        authority: Some(sent.host),
        header: &header,
        body: &sent.body,
    };
    verify(key, &request, now)
}

#[test]
fn a_short_and_a_long_body_come_out_as_they_were_signed() {
    let long = "a line of a log\n".repeat(400);
    for pair in [ed(), p256()] {
        let short = check(&pair.key, &pair.message("{}", 1), NOW).unwrap();
        assert_eq!(short.body, b"{}");
        let read = check(&pair.key, &pair.stream(&long), NOW).unwrap();
        assert_eq!(read.body, long.as_bytes());
    }
}

#[test]
fn the_same_call_has_one_id_and_a_new_nonce_makes_another() {
    let pair = p256();
    let id = |nonce| {
        check(&pair.key, &pair.message("{}", nonce), NOW)
            .unwrap()
            .id
    };
    // an ECDSA signature differs each time
    assert_eq!(id(1), id(1));
    assert_ne!(id(1), id(2));
}

#[test]
fn it_is_good_for_its_own_address_key_and_time_only() {
    let pair = ed();
    let refused = |change: fn(&mut Sent)| {
        let mut sent = pair.message("{}", 1);
        change(&mut sent);
        check(&pair.key, &sent, NOW).unwrap_err()
    };
    assert_eq!(
        refused(|s| s.host = "elsewhere.example.com"),
        CallError::Mismatch
    );
    assert_eq!(
        refused(|s| s.path = "/webhooks/tasks/x/y"),
        CallError::Mismatch
    );
    assert_eq!(refused(|s| s.body.truncate(20)), CallError::Stream);
    assert_eq!(refused(|s| s.body = b"{}".to_vec()), CallError::Stream);
    let sent = pair.message("{}", 1);
    assert_eq!(check(&ed().key, &sent, NOW), Err(CallError::Mismatch));
    assert_eq!(check(&pair.key, &sent, NOW + 121), Err(CallError::Expired));
    assert_eq!(check(&pair.key, &sent, NOW - 181), Err(CallError::Expired));
    // the host is one, however it is written
    let mut capitals = pair.message("{}", 1);
    capitals.host = "Hooks.Example.com";
    assert!(check(&pair.key, &capitals, NOW).is_ok());
}

#[test]
fn a_stream_cut_short_is_refused() {
    let pair = ed();
    let mut sent = pair.stream(&"x".repeat(5000));
    sent.body.truncate(3000);
    assert_eq!(check(&pair.key, &sent, NOW), Err(CallError::Stream));
}

/// Two calls that `@vymalo/tasks-another` 0.1.0 signed at `NOW`, with a key made up for this test.
#[test]
fn what_the_published_sdk_signs_is_taken() {
    let pem = "-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEA6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw=
-----END PUBLIC KEY-----";
    let key = read_public_key(pem).unwrap();
    let words = |sent: &str| {
        let body = STANDARD.decode(sent.trim()).unwrap();
        check(&key, &at(body), NOW).unwrap().body
    };
    assert_eq!(
        words(include_str!("sdk-message.txt")),
        br#"{"build":"red"}"#
    );
    let long = "a line of a log\n".repeat(400);
    assert_eq!(words(include_str!("sdk-stream.txt")), long.as_bytes());
}
