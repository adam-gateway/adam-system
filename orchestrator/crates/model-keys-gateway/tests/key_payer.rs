//! The payer of API keys against a gateway of this test: the `KeyPayer` conformance cases over HTTP, every call signed with
//! the leaf, and what the gateway's other answers mean.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::sync::Arc;

use adam_cose_stream::{Expect, Incoming, Key, Verified};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::routing::{post, put};
use orch_cell::Cell;
use orch_core::EdgeKeyId;
use orch_leaf::testkit::installed_signing;
use orch_model_keys_gateway::{GatewayConfig, HttpKeyPayer};
use orch_ports::testkit::key_payer::KeyPayerFixture;
use orch_ports::{KeyPayer, KeyPayerError};
use serde_json::Value;

#[derive(Default)]
struct Behind {
    kept: Vec<(EdgeKeyId, String, String)>,
    answer: Option<StatusCode>,
    calls: usize,
}

#[derive(Clone)]
struct Gateway {
    behind: Arc<Cell<Behind>>,
    key: Arc<Key>,
}

/// The body of a call, once its signature for `method` holds; or what the gateway was told to answer.
fn admitted(
    gateway: &Gateway,
    method: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Value, StatusCode> {
    let told = gateway.behind.with(|b| {
        b.calls += 1;
        b.answer
    });
    if let Some(status) = told {
        return Err(status);
    }
    let expect = Expect {
        media_type: headers["content-type"].to_str().unwrap(),
        // Signed by the short form only, which nothing here sends.
        audience: "",
        query: None,
        contract: None,
        method,
        path: uri.path(),
        now: jiff::Timestamp::now().as_second(),
        max_lifetime: 900,
        max_total: 1 << 20,
    };
    let incoming = Incoming::parse(body).unwrap();
    let Verified::Message(message) = incoming.verify(&gateway.key, &expect).unwrap() else {
        panic!("a single message");
    };
    Ok(ciborium::from_reader(&message.body[..]).unwrap())
}

async fn check(
    State(gateway): State<Gateway>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    match admitted(&gateway, "POST", &uri, &headers, &body) {
        Ok(body) => {
            assert_eq!(body.as_object().unwrap().len(), 1);
            assert!(body["statement"].is_string());
            StatusCode::NO_CONTENT
        }
        Err(status) => status,
    }
}

async fn handle(
    State(gateway): State<Gateway>,
    Path(key): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    let body = match admitted(&gateway, "PUT", &uri, &headers, &body) {
        Ok(body) => body,
        Err(status) => return status,
    };
    assert_eq!(body.as_object().unwrap().len(), 2);
    let text = |name: &str| body[name].as_str().unwrap().to_owned();
    let kept = (
        EdgeKeyId::parse(&key).unwrap(),
        text("ownerSubject"),
        text("statement"),
    );
    gateway.behind.with(|b| b.kept.push(kept));
    StatusCode::NO_CONTENT
}

struct Http {
    payer: HttpKeyPayer,
    behind: Arc<Cell<Behind>>,
}

impl KeyPayerFixture for Http {
    type Payer = HttpKeyPayer;

    fn payer(&self) -> &HttpKeyPayer {
        &self.payer
    }

    fn fail_with(&self, error: Option<KeyPayerError>) {
        let status = error.map(|error| match error {
            KeyPayerError::Refused => StatusCode::UNPROCESSABLE_ENTITY,
            KeyPayerError::Stale => StatusCode::CONFLICT,
            _ => StatusCode::SERVICE_UNAVAILABLE,
        });
        self.behind.with(|b| b.answer = status);
    }

    fn kept(&self) -> Vec<(EdgeKeyId, String, String)> {
        self.behind.with(|b| b.kept.clone())
    }
}

async fn make() -> Option<Http> {
    let (signing, key) = installed_signing();
    let behind = Arc::new(Cell::new(Behind::default()));
    let app = Router::new()
        .route("/internal/keys/{key}/pledge", put(handle))
        .route("/internal/keys/{key}/pledge/check", post(check))
        .with_state(Gateway {
            behind: behind.clone(),
            key: Arc::new(key),
        });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = GatewayConfig {
        base_url: format!("http://{}", listener.local_addr().unwrap()),
        audience: "gateway".to_owned(),
        ca_pem: None,
    };
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Some(Http {
        payer: HttpKeyPayer::new(&config, Some(signing)).unwrap(),
        behind,
    })
}

orch_ports::key_payer_conformance!(make);

/// A wrong audience, a wrong caller and a wrong address are the deployment's faults: none of them tells the person that
/// their statement is wrong, and only a 503 is asked again.
#[tokio::test]
async fn every_other_answer_is_unavailable() {
    let http = make().await.unwrap();
    let key = EdgeKeyId::parse("key_a1").unwrap();
    for (status, calls) in [(200, 1), (400, 1), (401, 1), (403, 1), (404, 1), (503, 2)] {
        let status = StatusCode::from_u16(status).unwrap();
        http.behind
            .with(|b| (b.answer, b.calls) = (Some(status), 0));
        let wanted = match status {
            StatusCode::BAD_REQUEST => KeyPayerError::Refused,
            _ => KeyPayerError::Unavailable,
        };
        let kept = http.payer.keep(&key, "Ana-Sub", "s").await;
        assert_eq!(kept, Err(wanted), "{status}");
        assert_eq!(http.behind.with(|b| b.calls), calls, "{status}");
    }
}

/// Only a 422 ends a statement. A gateway that has no such route answers 404, which says nothing.
#[tokio::test]
async fn a_check_ends_a_statement_only_on_a_clear_no() {
    let http = make().await.unwrap();
    let key = EdgeKeyId::parse("key_a1").unwrap();
    for status in [200, 400, 401, 403, 404, 409, 422, 500, 503] {
        let status = StatusCode::from_u16(status).unwrap();
        http.behind.with(|b| b.answer = Some(status));
        let wanted = match status {
            StatusCode::UNPROCESSABLE_ENTITY => KeyPayerError::Refused,
            _ => KeyPayerError::Unavailable,
        };
        let held = http.payer.check(&key, "s").await;
        assert_eq!(held, Err(wanted), "{status}");
    }
}
