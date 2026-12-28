//! A call as a caller makes it: with a key of its own, over the request it sends.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::collections::BTreeMap;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair as _,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use orch_core::CallKey;
use orch_signed_call::{CallError, Incoming, KeyError, public_key_pem, read_public_key, verify};
use sha2::{Digest as _, Sha256};

const NOW: i64 = 1_800_000_000;
const PATH: &str = "/webhooks/tasks/s-abcdefghijkl/abcdefghijkl";
const COVERED: &str = r#"("@method" "@path" "content-digest")"#;

enum Pair {
    Ed(Ed25519KeyPair),
    P256(EcdsaKeyPair),
}

impl Pair {
    fn ed() -> Self {
        Pair::Ed(Ed25519KeyPair::generate().unwrap())
    }

    fn p256() -> Self {
        Pair::P256(EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap())
    }

    /// The public half, as `openssl pkey -pubout` writes it.
    fn pem(&self) -> String {
        let (head, key) = match self {
            Pair::Ed(pair) => ("302a300506032b6570032100", pair.public_key().as_ref()),
            Pair::P256(pair) => (
                "3059301306072a8648ce3d020106082a8648ce3d030107034200",
                pair.public_key().as_ref(),
            ),
        };
        let mut der: Vec<u8> = (0..head.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&head[i..i + 2], 16).unwrap())
            .collect();
        der.extend(key);
        let body = STANDARD.encode(der);
        let lines: Vec<&str> = body
            .as_bytes()
            .chunks(64)
            .map(|line| std::str::from_utf8(line).unwrap())
            .collect();
        format!(
            "-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n",
            lines.join("\n")
        )
    }

    fn key(&self) -> CallKey {
        read_public_key(&self.pem()).unwrap()
    }

    fn sign(&self, message: &str) -> Vec<u8> {
        match self {
            Pair::Ed(pair) => pair.sign(message.as_bytes()).as_ref().to_vec(),
            Pair::P256(pair) => pair
                .sign(&SystemRandom::new(), message.as_bytes())
                .unwrap()
                .as_ref()
                .to_vec(),
        }
    }
}

#[derive(Clone)]
struct Call {
    method: &'static str,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

impl Call {
    fn new(pair: &Pair, body: &str, params: &str) -> Self {
        let digest = STANDARD.encode(Sha256::digest(body));
        let digest = format!("sha-256=:{digest}:");
        let base = format!(
            "\"@method\": POST\n\"@path\": {PATH}\n\"content-digest\": {digest}\n\"@signature-params\": {params}"
        );
        let signature = STANDARD.encode(pair.sign(&base));
        let headers = [
            ("content-digest", digest),
            ("signature-input", format!("sig1={params}")),
            ("signature", format!("sig1=:{signature}:")),
        ];
        Call {
            method: "POST",
            path: PATH.to_owned(),
            headers: headers.map(|(n, v)| (n.to_owned(), v)).into(),
            body: body.as_bytes().to_vec(),
        }
    }

    fn check(&self, key: &CallKey, now: i64) -> Result<[u8; 32], CallError> {
        let header = |name: &str| self.headers.get(name).cloned();
        let request = Incoming {
            method: self.method,
            path: &self.path,
            authority: None,
            header: &header,
            body: &self.body,
        };
        verify(key, &request, now).map(|call| call.id)
    }
}

fn created(at: i64) -> String {
    format!("{COVERED};created={at}")
}

#[test]
fn a_call_signed_with_either_kind_of_key_is_the_holders() {
    for pair in [Pair::ed(), Pair::p256()] {
        let call = Call::new(&pair, "{}", &created(NOW));
        let first = call.check(&pair.key(), NOW).unwrap();
        // signed anew, it is the same call: an ECDSA signature differs each time
        let again = Call::new(&pair, "{}", &created(NOW));
        assert_eq!(again.check(&pair.key(), NOW), Ok(first));
        // with a nonce it is another
        let other = Call::new(&pair, "{}", &format!("{};nonce=\"2\"", created(NOW)));
        assert_ne!(other.check(&pair.key(), NOW).unwrap(), first);
        // and it is nobody else's
        let stranger = Pair::ed().key();
        assert_eq!(call.check(&stranger, NOW), Err(CallError::Mismatch));
    }
}

#[test]
fn a_signature_is_good_for_five_minutes() {
    let pair = Pair::ed();
    let call = Call::new(&pair, "{}", &created(NOW));
    let key = pair.key();
    assert!(call.check(&key, NOW + 300).is_ok());
    assert_eq!(call.check(&key, NOW + 301), Err(CallError::Expired));
    assert!(call.check(&key, NOW - 60).is_ok());
    assert_eq!(call.check(&key, NOW - 61), Err(CallError::Ahead));
    let short = Call::new(
        &pair,
        "{}",
        &format!("{};expires={}", created(NOW), NOW + 10),
    );
    assert!(short.check(&key, NOW + 10).is_ok());
    assert_eq!(short.check(&key, NOW + 11), Err(CallError::Expired));
}

#[test]
fn nothing_of_the_call_can_be_changed() {
    let pair = Pair::ed();
    let key = pair.key();
    let call = Call::new(&pair, "{}", &created(NOW));
    let changed = |change: fn(&mut Call)| {
        let mut call = call.clone();
        change(&mut call);
        call.check(&key, NOW).unwrap_err()
    };
    assert_eq!(changed(|c| c.body = b"{ }".to_vec()), CallError::Digest);
    assert_eq!(changed(|c| c.path.push('x')), CallError::Mismatch);
    assert_eq!(changed(|c| c.method = "PUT"), CallError::Mismatch);
    let drop = |name: &'static str| {
        let mut call = call.clone();
        call.headers.remove(name);
        call.check(&key, NOW).unwrap_err()
    };
    assert_eq!(drop("content-digest"), CallError::Digest);
    assert_eq!(drop("signature"), CallError::Unsigned);
    assert_eq!(drop("signature-input"), CallError::Unsigned);
}

#[test]
fn it_covers_the_method_the_path_the_body_and_its_date() {
    let pair = Pair::ed();
    let key = pair.key();
    for params in [
        COVERED.to_owned(),
        format!(r#"("@method" "@path");created={NOW}"#),
        format!(r#"("@path" "content-digest");created={NOW}"#),
        format!(r#"("@method" "content-digest");created={NOW}"#),
    ] {
        let call = Call::new(&pair, "{}", &params);
        assert_eq!(call.check(&key, NOW), Err(CallError::Uncovered), "{params}");
    }
    for more in ["x-absent", "@target-uri", "@query"] {
        let params = format!(r#"("@method" "@path" "content-digest" "{more}");created={NOW}"#);
        let call = Call::new(&pair, "{}", &params);
        assert_eq!(call.check(&key, NOW), Err(CallError::UnknownComponent));
    }
    let named = |alg: &str| Call::new(&pair, "{}", &format!("{};alg=\"{alg}\"", created(NOW)));
    assert!(named("ed25519").check(&key, NOW).is_ok());
    let refused = named("hmac-sha256").check(&key, NOW);
    assert_eq!(refused, Err(CallError::Mismatch));
}

#[test]
fn only_a_public_key_of_a_known_kind_is_read() {
    for pair in [Pair::ed(), Pair::p256()] {
        let one_line = pair.pem().replace('\n', "");
        assert_eq!(read_public_key(&one_line), Ok(pair.key()));
        assert_eq!(public_key_pem(&pair.key()), pair.pem());
    }
    let private =
        "-----BEGIN PRIVATE KEY-----\nMC4CAQAwBQYDK2VwBCIEIA==\n-----END PRIVATE KEY-----";
    assert_eq!(read_public_key(private), Err(KeyError::Private));
    for bad in ["", "ssh-ed25519 AAAA", &"A".repeat(5000)] {
        assert_eq!(read_public_key(bad), Err(KeyError::NotPem));
    }
    // a point that is not on the curve, and a key of another kind
    let Pair::P256(pair) = Pair::p256() else {
        unreachable!()
    };
    let mut point = pair.public_key().as_ref().to_vec();
    point[64] ^= 1;
    let mut der = STANDARD
        .decode("MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE")
        .unwrap()[..26]
        .to_vec();
    der.extend(point);
    for der in [der, vec![0x30, 0x82, 0x01, 0x22]] {
        let pem = format!(
            "-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----",
            STANDARD.encode(der)
        );
        assert_eq!(read_public_key(&pem), Err(KeyError::Unsupported));
    }
}
