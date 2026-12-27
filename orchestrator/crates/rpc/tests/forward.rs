//! The forwarder: what a procedure call becomes as a request, what each answer becomes as an error,
//! that a stream leaves as it arrives, and that a call with no identity is refused (ADR 0125).
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::Request;
use axum::http::{Method, StatusCode, header};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use futures::StreamExt;
use orch_core::UserId;
use orch_ports::{Principal, Role};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tower::ServiceExt;

/// The id of the thread every handler here answers.
const THREAD: &str = "0192b3a4-0000-7000-8000-000000000001";

/// What the handler behind the forwarder saw of the request, as the answer.
async fn echo(request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, 1 << 20).await.unwrap();
    let principal = parts
        .extensions
        .get::<Principal>()
        .map(|p| json!({"user": p.user.as_str(), "roles": p.roles.iter().map(Role::as_str).collect::<Vec<_>>()}));
    let seen = json!({
        "method": parts.method.as_str(),
        "path": parts.uri.path(),
        "query": parts.uri.query(),
        "accept": parts.headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()),
        "contentType": parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        "signature": parts.headers.get("prompt-user-signature").and_then(|v| v.to_str().ok()),
        "lastEventId": parts.headers.get("last-event-id").and_then(|v| v.to_str().ok()),
        "body": serde_json::from_slice::<Value>(&body).ok(),
        "principal": principal,
    });
    axum::Json(thread(seen)).into_response()
}

/// A `Thread` that says what the handler saw, in its open `tools` member: the answer must read as the
/// schema's output, or the call is a 500.
fn thread(seen: Value) -> Value {
    json!({
        "id": THREAD, "owner": "ada@example.org", "title": "t", "target": {"agentId": "plain"},
        "state": "queued", "createdAt": "2026-12-05T00:00:00Z", "updatedAt": "2026-12-05T00:00:00Z",
        "lastSeq": 0, "tools": seen,
        // what `patchThread` adds to the answer: the thread's default pick (ADR 0086)
        "model": "deep", "reasoningEffort": "low",
    })
}

/// The same, as the one item of a list.
async fn echo_list(request: Request) -> Response {
    let response = echo(request).await;
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    axum::Json(json!([serde_json::from_slice::<Value>(&body).unwrap()])).into_response()
}

/// The same, as the one changed thread of a catch-up.
async fn echo_changes(request: Request) -> Response {
    let body = to_bytes(echo_list(request).await.into_body(), 1 << 20)
        .await
        .unwrap();
    axum::Json(json!({
        "changed": serde_json::from_slice::<Value>(&body).unwrap(),
        "removed": [], "cursor": "c", "more": false, "reset": false,
    }))
    .into_response()
}

fn problem(status: StatusCode, code: Option<&str>) -> Response {
    let mut body = json!({
        "type": "about:blank", "title": "x", "status": status.as_u16(), "detail": "it did not work"
    });
    if let Some(code) = code {
        body["code"] = code.into();
    }
    if code == Some("invalid_answer") {
        // the extension members of the prompt library's problems (ADR 0070)
        body["question"] = "depth".into();
        body["rule"] = "above_max".into();
        body["offset"] = 3.into();
    }
    let mut response = (status, axum::Json(body)).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        "application/problem+json".parse().unwrap(),
    );
    response
}

/// The router a call is forwarded to: everything the tests call.
fn internal() -> Router {
    Router::new()
        .route("/api/threads", get(echo_list))
        .route("/api/thread-changes", get(echo_changes))
        .route("/api/agents/{id}/main-thread", any(echo))
        .route("/api/threads/{id}", any(echo))
        .route("/api/threads/{id}/fork", any(echo))
        .route(
            "/api/threads/{id}/cancel",
            any(|| async { StatusCode::ACCEPTED }),
        )
        .route("/api/agents", get(|| async { axum::Json(json!([])) }))
        .route(
            "/api/prompts/{id}",
            get(
                |axum::extract::Path(id): axum::extract::Path<String>| async move {
                    let (status, code) = match id.as_str() {
                        "bad" => (StatusCode::BAD_REQUEST, Some("bad_request")),
                        "unauthenticated" => (StatusCode::UNAUTHORIZED, None),
                        "forbidden" => (StatusCode::FORBIDDEN, Some("no_access")),
                        "missing" => (StatusCode::NOT_FOUND, None),
                        "busy" => (StatusCode::CONFLICT, Some("thread_active")),
                        "stale" => (StatusCode::PRECONDITION_FAILED, Some("stale_revision")),
                        "big" => (StatusCode::PAYLOAD_TOO_LARGE, None),
                        "invalid" => (StatusCode::UNPROCESSABLE_ENTITY, Some("invalid_answer")),
                        "limited" => (StatusCode::TOO_MANY_REQUESTS, Some("rate_limited")),
                        "down" => (StatusCode::SERVICE_UNAVAILABLE, Some("search_unavailable")),
                        _ => (StatusCode::INTERNAL_SERVER_ERROR, None),
                    };
                    problem(status, code)
                },
            ),
        )
}

/// The identity layer, as `orch-api` has it: it puts the person in the request's extensions.
async fn identity(mut request: Request, next: Next) -> Response {
    let mut principal = Principal::of(UserId::new("Ada@Example.org"));
    principal.roles = [Role::new("staff")].into();
    request.extensions_mut().insert(principal);
    next.run(request).await
}

fn signed_in(internal: Router) -> Router {
    orch_rpc::chat_router(internal).layer(from_fn(identity))
}

async fn call(
    router: &Router,
    procedure: &str,
    args: &Value,
) -> (StatusCode, Value, axum::http::HeaderMap) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("/rpc/procedure.{procedure}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json")
        .body(Body::from(serde_json::to_vec(args).unwrap()))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, 1 << 20).await.unwrap();
    (
        parts.status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        parts.headers,
    )
}

#[tokio::test]
async fn the_arguments_become_the_path_the_query_the_headers_and_the_body() {
    let router = signed_in(internal());
    let (status, seen, headers) = call(
        &router,
        "forkThread",
        &json!({
            "threadId": THREAD,
            "promptUserSignature": "sig-1",
            "body": {"after": 3, "text": "hi", "model": null},
        }),
    )
    .await;
    assert_eq!(status, 200, "{seen}");
    let seen = seen["tools"].clone();
    assert_eq!(
        seen["path"],
        "/api/threads/0192b3a4-0000-7000-8000-000000000001/fork"
    );
    assert_eq!(seen["method"], "POST");
    assert_eq!(seen["signature"], "sig-1");
    assert_eq!(seen["accept"], "application/json");
    assert_eq!(seen["contentType"], "application/json");
    // an absent optional is `null` in the call and no member in the body (the REST body refuses `null`)
    assert_eq!(seen["body"], json!({"after": 3, "text": "hi"}));
    // the caller, rebuilt from the context, is in the extensions the handler reads
    assert_eq!(
        seen["principal"],
        json!({"user": "ada@example.org", "roles": ["staff"]})
    );
    // and nothing of an answer is kept
    assert_eq!(headers["cache-control"], "private, no-store");
    // an argument that is text is one segment: the space and the slash are escaped, and the handler reads them back
    let (_, seen, _) = call(&router, "openMainThread", &json!({"agentId": "a b/c"})).await;
    assert_eq!(seen["tools"]["path"], "/api/agents/a%20b%2Fc/main-thread");
}

/// An id that is a UUID in the schema is read before the handler is asked: text that is none is a `400`, in a path, a
/// query and a body alike.
#[tokio::test]
async fn an_id_that_is_no_uuid_is_a_bad_request_and_reaches_no_handler() {
    let router = signed_in(Router::new().fallback(|| async {
        panic!("a handler was asked");
        #[allow(unreachable_code)]
        StatusCode::OK
    }));
    for (procedure, args) in [
        ("getThread", json!({"threadId": "t1"})),
        ("listThreads", json!({"before": "a&b=c d"})),
        (
            "forkThread",
            json!({"threadId": THREAD, "body": {"after": 1, "id": "t2"}}),
        ),
    ] {
        let (status, body, _) = call(&router, procedure, &args).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{procedure}: {body}");
    }
}

#[tokio::test]
async fn only_the_optional_arguments_that_are_present_make_a_query() {
    let router = signed_in(internal());
    let (status, seen, _) = call(
        &router,
        "listThreads",
        &json!({"limit": 20, "before": null, "branches": "include", "order": null, "archived": "only"}),
    )
    .await;
    assert_eq!(status, 200, "{seen}");
    let seen = seen[0]["tools"].clone();
    assert_eq!(seen["method"], "GET");
    assert_eq!(seen["path"], "/api/threads");
    assert_eq!(seen["query"], "limit=20&branches=include&archived=only");
    assert_eq!(seen["body"], Value::Null);
    assert_eq!(seen["contentType"], Value::Null);
    let (_, none, _) = call(&router, "listThreads", &json!({})).await;
    assert_eq!(none[0]["tools"]["query"], Value::Null);
    // a query value is escaped
    let (_, escaped, _) = call(&router, "listThreadChanges", &json!({"cursor": "a&b=c d"})).await;
    assert_eq!(
        escaped["changed"][0]["tools"]["query"],
        "cursor=a%26b%3Dc%20d"
    );
}

#[tokio::test]
async fn a_2xx_with_no_body_is_the_empty_output_and_a_list_is_a_list() {
    let router = signed_in(internal());
    let (status, body, _) = call(&router, "cancelThread", &json!({"threadId": THREAD})).await;
    assert_eq!(status, 200);
    assert_eq!(body, json!({}));
    let (status, body, _) = call(&router, "listAgents", &json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(body, json!([]));
}

#[tokio::test]
async fn every_status_of_a_handler_is_the_status_of_the_error_and_its_code_leads_the_message() {
    let router = signed_in(internal());
    let cases: [(&str, u16, &str); 11] = [
        ("bad", 400, "bad_request: it did not work"),
        ("unauthenticated", 401, "it did not work"),
        ("forbidden", 403, "no_access: it did not work"),
        ("missing", 404, "it did not work"),
        ("busy", 409, "thread_active: it did not work"),
        ("stale", 412, "stale_revision: it did not work"),
        ("big", 400, "it did not work"),
        ("invalid", 422, "invalid_answer: it did not work"),
        ("limited", 429, "rate_limited: it did not work"),
        ("down", 503, "search_unavailable: it did not work"),
        ("other", 500, "internal error"),
    ];
    for (id, status, message) in cases {
        let (got, body, _) = call(&router, "getPrompt", &json!({"promptId": id})).await;
        assert_eq!(got.as_u16(), status, "{id}: {body}");
        assert_eq!(body["message"], message, "{id}: {body}");
    }
    // a refusal keeps the code where a client can read it without parsing the message
    let (_, body, _) = call(&router, "getPrompt", &json!({"promptId": "forbidden"})).await;
    assert_eq!(body["details"]["code"], "no_access");
}

#[tokio::test]
async fn the_other_members_of_a_problem_are_the_details_of_the_error() {
    let router = signed_in(internal());
    let (status, body, _) = call(&router, "getPrompt", &json!({"promptId": "invalid"})).await;
    assert_eq!(status.as_u16(), 422, "{body}");
    assert_eq!(body["message"], "invalid_answer: it did not work", "{body}");
    assert_eq!(
        body["details"],
        json!({"question": "depth", "rule": "above_max", "offset": 3}),
        "{body}"
    );
    // a problem with no member of its own has no details
    let (_, body, _) = call(&router, "getPrompt", &json!({"promptId": "busy"})).await;
    assert!(body.get("details").is_none(), "{body}");
}

#[tokio::test]
async fn the_answer_of_a_thread_carries_its_default_pick() {
    let router = signed_in(internal());
    let (status, body, _) = call(
        &router,
        "patchThread",
        &json!({"threadId": THREAD, "body": {"model": "deep"}}),
    )
    .await;
    assert_eq!(status.as_u16(), 200, "{body}");
    assert_eq!(body["model"], "deep", "{body}");
    assert_eq!(body["reasoningEffort"], "low", "{body}");
}

#[tokio::test]
async fn a_call_without_a_path_argument_is_a_bad_request_and_reaches_no_handler() {
    let router = signed_in(internal());
    let (status, body, _) = call(&router, "getThread", &json!({})).await;
    assert!(status.is_client_error(), "{status} {body}");
}

#[tokio::test]
async fn a_call_with_no_identity_is_refused() {
    // the router without the layer that puts the person in the request: it fails closed
    let router = orch_rpc::chat_router(internal());
    let (status, body, _) = call(&router, "listThreads", &json!({})).await;
    assert_eq!(status, 401, "{body}");
    assert_eq!(body["code"], "unauthenticated");
}

#[tokio::test]
async fn the_public_schema_takes_no_identity_and_forwards_none() {
    // the answer says what the handler saw in `scope`, a string the schema leaves open
    let router = orch_rpc::public_router(Router::new().route(
        "/api/public/auth",
        any(|request: Request| async move {
            let seen = json!({
                "path": request.uri().path(),
                "principal": request.extensions().get::<Principal>().map(|p| p.user.as_str().to_owned()),
            });
            axum::Json(json!({"issuer": "i", "clientId": "c", "scope": seen.to_string()}))
        }),
    ));
    let (status, answer, _) = call(&router, "getPublicAuth", &json!({})).await;
    assert_eq!(status, 200, "{answer}");
    let seen: Value = serde_json::from_str(answer["scope"].as_str().unwrap()).unwrap();
    assert_eq!(seen["path"], "/api/public/auth");
    assert_eq!(seen["principal"], Value::Null);
}

/// The value with each 16-byte string written as the text of a UUID, as JSON has it.
fn uuids_as_text(value: ciborium::Value) -> ciborium::Value {
    use ciborium::Value as Cbor;
    match value {
        Cbor::Bytes(bytes) => Cbor::Text(uuid::Uuid::from_slice(&bytes).unwrap().to_string()),
        Cbor::Array(items) => Cbor::Array(items.into_iter().map(uuids_as_text).collect()),
        Cbor::Map(fields) => Cbor::Map(
            fields
                .into_iter()
                .map(|(name, value)| (name, uuids_as_text(value)))
                .collect(),
        ),
        other => other,
    }
}

#[tokio::test]
async fn json_and_cbor_answer_the_same_value() {
    let router = signed_in(internal());
    let mut body = Vec::new();
    ciborium::ser::into_writer(&json!({"threadId": THREAD}), &mut body).unwrap();
    let request = Request::builder()
        .method(Method::POST)
        .uri("/rpc/procedure.getThread")
        .header(header::CONTENT_TYPE, "application/cbor")
        .header(header::ACCEPT, "application/cbor")
        .body(Body::from(body))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/cbor");
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let cbor: ciborium::Value = ciborium::de::from_reader(bytes.as_ref()).unwrap();
    // A `Uuid` is its 16 bytes in CBOR and its text in JSON; everything else is written the same way.
    let id = cbor
        .as_map()
        .unwrap()
        .iter()
        .find(|(name, _)| name.as_text() == Some("id"))
        .and_then(|(_, id)| id.as_bytes());
    assert_eq!(id.map(Vec::len), Some(16));
    let cbor = uuids_as_text(cbor).deserialized::<Value>().unwrap();
    let (_, json, _) = call(&router, "getThread", &json!({"threadId": THREAD})).await;
    assert_eq!(cbor, json);
}

// ---- the streams ---------------------------------------------------------------------------------

fn item(items: Vec<ciborium::Value>) -> Bytes {
    let mut out = Vec::new();
    ciborium::ser::into_writer(&ciborium::Value::Array(items), &mut out).unwrap();
    Bytes::from(out)
}

fn event(id: Option<i64>, kind: &str) -> Bytes {
    let event = ciborium::Value::Map(vec![(
        ciborium::Value::Text("type".to_owned()),
        ciborium::Value::Text(kind.to_owned()),
    )]);
    item(vec![
        1.into(),
        id.map_or(ciborium::Value::Null, |id| id.into()),
        event,
    ])
}

/// The decoded items of a `cbor-seq` body of `AguiFrame`s, as they come.
struct Frames {
    body: futures::stream::BoxStream<'static, Result<Bytes, axum::Error>>,
    buffer: Vec<u8>,
}

impl Frames {
    fn new(response: Response) -> Self {
        Frames {
            body: response.into_body().into_data_stream().boxed(),
            buffer: Vec::new(),
        }
    }

    async fn next(&mut self) -> Option<ciborium::Value> {
        loop {
            if !self.buffer.is_empty() {
                let mut cursor = std::io::Cursor::new(self.buffer.as_slice());
                if let Ok(value) = ciborium::de::from_reader::<ciborium::Value, _>(&mut cursor) {
                    let used = usize::try_from(cursor.position()).unwrap();
                    self.buffer.drain(..used);
                    return Some(value);
                }
            }
            match self.body.next().await {
                Some(chunk) => self.buffer.extend_from_slice(&chunk.unwrap()),
                None => return None,
            }
        }
    }
}

fn as_json(value: ciborium::Value) -> Value {
    value.deserialized().unwrap()
}

async fn open(router: &Router, procedure: &str, args: &Value) -> Response {
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("/rpc/procedure.{procedure}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/cbor-seq")
        .body(Body::from(serde_json::to_vec(args).unwrap()))
        .unwrap();
    router.clone().oneshot(request).await.unwrap()
}

#[tokio::test]
async fn a_stream_leaves_frame_by_frame_and_never_waits_for_the_end_of_the_body() {
    // the handler sends `[1, 7, event]`, then waits until the test has seen it before it sends the
    // head, a keep-alive and the end: a forwarder that buffered the body would never show the first
    let gate = Arc::new(Notify::new());
    let handler_gate = Arc::clone(&gate);
    let internal = Router::new().route(
        "/agui/threads/{id}/connect",
        get(move |request: Request| {
            let gate = Arc::clone(&handler_gate);
            async move {
                assert_eq!(request.headers()[header::ACCEPT], "application/cbor-seq");
                assert_eq!(request.headers()["last-event-id"], "6");
                assert_eq!(
                    request.headers()["x-vymalo-device"],
                    "6f1c1d0e-9a43-4a3c-8d0b-0a8f2f6a7d11"
                );
                assert_eq!(request.uri().query(), Some("mode=run"));
                let body = futures::stream::unfold(0, move |step| {
                    let gate = Arc::clone(&gate);
                    async move {
                        match step {
                            0 => Some((Ok::<_, Infallible>(event(Some(7), "RUN_STARTED")), 1)),
                            1 => {
                                gate.notified().await;
                                Some((Ok(item(vec![2.into(), 9.into()])), 2))
                            }
                            2 => Some((Ok(item(vec![6.into()])), 3)),
                            3 => Some((Ok(event(None, "RUN_FINISHED")), 4)),
                            _ => None,
                        }
                    }
                });
                Response::builder()
                    .header(header::CONTENT_TYPE, "application/cbor-seq")
                    .body(Body::from_stream(body))
                    .unwrap()
            }
        }),
    );
    let router = signed_in(internal);
    let response = open(
        &router,
        "connectThread",
        &json!({"threadId": THREAD, "lastEventId": 6, "mode": "run", "deviceId": "6f1c1d0e-9a43-4a3c-8d0b-0a8f2f6a7d11"}),
    )
    .await;
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/cbor-seq"
    );
    let mut frames = Frames::new(response);

    // the first frame is here while the body of the handler is still open
    let first = tokio::time::timeout(Duration::from_secs(5), frames.next())
        .await
        .expect("the first frame came before the end of the body")
        .unwrap();
    let first = as_json(first);
    assert_eq!(first["kind"], "event");
    assert_eq!(first["id"], 7);
    assert_eq!(first["event"]["type"], "RUN_STARTED");

    gate.notify_one();
    let mut rest = Vec::new();
    while let Some(frame) = tokio::time::timeout(Duration::from_secs(5), frames.next())
        .await
        .expect("the stream goes on")
    {
        rest.push(as_json(frame));
    }
    assert_eq!(rest.len(), 3, "{rest:?}");
    assert_eq!(
        (rest[0]["kind"].clone(), rest[0]["seq"].clone()),
        (json!("cursor"), json!(9))
    );
    assert_eq!(rest[1]["kind"], "keepalive");
    assert_eq!(rest[2]["kind"], "event");
    assert_eq!(rest[2]["id"], Value::Null);
    assert_eq!(rest[2]["event"]["type"], "RUN_FINISHED");
}

#[tokio::test]
async fn a_frame_is_read_whatever_the_chunks_it_arrives_in() {
    let whole = event(Some(1), "TEXT_MESSAGE_CONTENT").to_vec();
    let internal = Router::new().route(
        "/agui/threads/{id}/connect",
        get(move || {
            let whole = whole.clone();
            async move {
                // one byte at a time
                let body = futures::stream::iter(
                    whole
                        .into_iter()
                        .map(|byte| Ok::<_, Infallible>(Bytes::from(vec![byte]))),
                );
                Response::builder()
                    .header(header::CONTENT_TYPE, "application/cbor-seq")
                    .body(Body::from_stream(body))
                    .unwrap()
            }
        }),
    );
    let router = signed_in(internal);
    let mut frames =
        Frames::new(open(&router, "connectThread", &json!({"threadId": THREAD})).await);
    let frame = as_json(frames.next().await.unwrap());
    assert_eq!(frame["event"]["type"], "TEXT_MESSAGE_CONTENT");
    assert!(frames.next().await.is_none());
}

#[tokio::test]
async fn a_refusal_before_the_stream_opens_is_the_one_item_of_the_stream() {
    // CrateStack 0.23 answers a stream with 200 before its first item, so the refusal is the error
    // item the stream ends with (the tag 48900 of its sentinel), carrying the code and the message
    let internal = Router::new().route(
        "/agui/threads/{id}/connect",
        get(|| async { problem(StatusCode::NOT_FOUND, None) }),
    );
    let router = signed_in(internal);
    let mut frames =
        Frames::new(open(&router, "connectThread", &json!({"threadId": THREAD})).await);
    let item = frames.next().await.unwrap();
    let ciborium::Value::Tag(tag, inner) = item else {
        panic!("not an error item: {item:?}");
    };
    assert_eq!(tag, 48900);
    let body = as_json(*inner);
    assert_eq!(body["code"], "not_found");
    assert_eq!(body["message"], "it did not work");
    assert!(frames.next().await.is_none());
}

/// A live piece of the reply `m`, as the handler's stream carries it.
fn live(offset: u64, delta: &str) -> Bytes {
    let event = json!({
        "type": "TEXT_MESSAGE_CONTENT", "messageId": "m", "delta": delta, "subagentRunId": "sub-2",
        "metadata": {"vymalo.live": {"offset": offset}},
    });
    let mut wire = Vec::new();
    orch_agui_proto::compact::encode_value(None, &event, &mut wire).unwrap();
    Bytes::from(wire)
}

/// The `event`s of a stream that carries three live pieces with a resume point between them.
async fn live_events(call: &str, args: Value) -> Vec<Value> {
    let handler = any(|| async {
        let items = [
            live(0, "Fib"),
            live(3, "onacci"),
            event(Some(4), "SUBAGENT_FINISHED"),
            live(9, "!"),
        ];
        Response::builder()
            .header(header::CONTENT_TYPE, "application/cbor-seq")
            .body(Body::from_stream(futures::stream::iter(
                items.map(Ok::<_, Infallible>),
            )))
            .unwrap()
    });
    let internal = Router::new()
        .route("/agui/threads/{id}/connect", handler.clone())
        .route("/agui/agents/{id}", handler);
    let router = signed_in(internal);
    let mut frames = Frames::new(open(&router, call, &args).await);
    let mut events = Vec::new();
    while let Some(frame) = frames.next().await {
        events.push(as_json(frame)["event"].clone());
    }
    events
}

#[tokio::test]
async fn a_client_that_asks_gets_short_live_pieces_and_any_other_gets_whole_events() {
    for (procedure, args) in [
        ("connectThread", json!({"threadId": THREAD})),
        ("runAgent", json!({"agentId": "a", "body": {}})),
    ] {
        let whole = live_events(procedure, args.clone()).await;
        assert_eq!(whole.len(), 4, "{procedure}");
        assert!(whole.iter().all(Value::is_object), "{procedure}: {whole:?}");

        let ask = format!("{procedure}?{}", orch_agui_proto::short::QUERY);
        let short = live_events(&ask, args).await;
        assert_eq!(short[0], whole[0]);
        assert_eq!(short[1], json!("onacci"));
        assert_eq!(short[2], whole[2], "a resume point goes whole");
        assert_eq!(short[3], json!("!"));
        let mut expander = orch_agui_proto::short::Expander::new();
        let read: Vec<_> = short
            .into_iter()
            .map(|event| expander.expand(event).unwrap())
            .collect();
        assert_eq!(read, whole, "{procedure}");
    }
}

/// Forty chats as `listThreads` answers them, with ids and titles that differ as real ones do.
async fn chats() -> Response {
    let words = [
        "Plan", "the", "trip", "to", "Kribi", "fix", "invoice", "June", "school", "letter", "for",
        "Ada",
    ];
    let rows: Vec<Value> = (0..40usize)
        .map(|n| {
            // splitmix64: ids and times as random as real ones, or gzip would look better than it is
            let mixed = |salt: u64| {
                let mut x = (n as u64 * 16 + salt + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                x ^ (x >> 31)
            };
            let title: Vec<_> = (0..5u64)
                .map(|w| words[usize::try_from(mixed(w + 8) >> 58).unwrap() % words.len()])
                .collect();
            json!({
                "id": format!("019b5c1e-{:04x}-7{:03x}-8{:03x}-{:012x}",
                    mixed(1) >> 48, mixed(2) >> 52, mixed(3) >> 52, mixed(4) >> 16),
                "owner": "019a11f0-0c1e-7a40-9d57-2f1b8f3f9a10", "title": title.join(" "),
                "target": {"agentId": if n % 3 == 0 { "deep" } else { "chat" }}, "state": "done",
                "createdAt": format!("2026-12-{:02}T{:02}:{:02}:07.{:03}Z", 1 + n / 2, n % 24, n * 7 % 60, mixed(5) >> 55),
                "updatedAt": format!("2026-12-{:02}T{:02}:{:02}:41.{:03}Z", 1 + n / 2, n % 24, n * 11 % 60, mixed(6) >> 55),
                "lastSeq": 5 + (mixed(7) >> 57),
            })
        })
        .collect();
    axum::Json(rows).into_response()
}

#[tokio::test]
async fn a_chat_list_is_gzipped_only_when_it_is_on_and_the_client_takes_it() {
    let internal = Router::new()
        .route("/api/threads", get(chats))
        .route("/api/threads/{id}", get(echo));
    let off = orch_rpc::chat_router(internal);
    let on = orch_rpc::compress_chat_lists(off.clone()).layer(from_fn(identity));
    let off = off.layer(from_fn(identity));
    let ask = |router: &Router, name: &str, accept: &str, encoding: Option<&str>| {
        let mut request = Request::builder()
            .method(Method::POST)
            .uri(format!("/rpc/procedure.{name}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, accept);
        if let Some(encoding) = encoding {
            request = request.header(header::ACCEPT_ENCODING, encoding);
        }
        let router = router.clone();
        async move {
            let request = request
                .body(Body::from(
                    r#"{"threadId":"0192b3a4-0000-7000-8000-000000000001"}"#,
                ))
                .unwrap();
            let response = router.oneshot(request).await.unwrap();
            let encoding = response
                .headers()
                .get(header::CONTENT_ENCODING)
                .map(|value| value.to_str().unwrap().to_owned());
            let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
            (encoding, body)
        }
    };
    for accept in [
        "application/cbor-seq",
        "application/cbor",
        "application/json",
    ] {
        let (none, plain) = ask(&off, "listThreads", accept, Some("br, gzip")).await;
        assert_eq!(none, None, "off by default");
        let (none, same) = ask(&on, "listThreads", accept, None).await;
        assert_eq!((none, &same), (None, &plain), "a client that does not ask");
        let (gzip, small) = ask(&on, "listThreads", accept, Some("br, gzip")).await;
        assert_eq!(gzip.as_deref(), Some("gzip"), "{accept}");
        let mut read = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&small[..]), &mut read)
            .unwrap();
        assert_eq!(read, plain, "{accept}");
        println!(
            "40 chats, {accept}: {} bytes, {} gzipped",
            plain.len(),
            small.len()
        );
        assert!(small.len() * 2 < plain.len(), "{accept}");
    }
    let (none, _) = ask(&on, "getThread", "application/cbor", Some("gzip")).await;
    assert_eq!(none, None, "nothing but a list");
}
