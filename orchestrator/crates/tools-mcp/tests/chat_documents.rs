//! `HttpChatDocuments` against a server over HTTP that keeps documents as the port asks, and lets in only the orchestrator's
//! own stamp.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get};
use axum::{Json, Router, body::Bytes};
use orch_core::{AccountMember, ThreadId, UserId};
use orch_ports::memory::MemoryChatDocuments;
use orch_ports::testkit::chat_documents::ChatDocumentsUnderTest;
use orch_ports::{ChatDocument, ChatDocuments, HandedOver, StoreError};
use orch_tools_mcp::HttpChatDocuments;

type Kept = State<MemoryChatDocuments>;

fn stamped(headers: &HeaderMap) {
    let stamp = ["x-edge-verified", "x-edge-sub", "x-edge-kind"].map(|name| &headers[name]);
    assert_eq!(stamp, ["1", "svc:orchestrator", "svc"]);
    // no person, and nothing that could be taken for a credential
    for name in ["x-account-id", "x-edge-thread", "authorization"] {
        assert!(!headers.contains_key(name), "{name}");
    }
}

fn facts(document: ChatDocument) -> Response {
    Json(serde_json::json!({
        "pages": document.pages, "chars": 11, "needsOcr": document.unread_pages,
    }))
    .into_response()
}

async fn find(
    State(kept): Kept,
    Path((thread, sha256)): Path<(uuid::Uuid, String)>,
    headers: HeaderMap,
) -> Response {
    stamped(&headers);
    match kept.find(ThreadId(thread), &sha256).await {
        Ok(Some(document)) => facts(document),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn keep(
    State(kept): Kept,
    Path((thread, sha256)): Path<(uuid::Uuid, String)>,
    Query(query): Query<Vec<(String, String)>>,
    headers: HeaderMap,
    file: Bytes,
) -> Response {
    stamped(&headers);
    let who = |name: &str| Some(UserId::new(headers.get(name)?.to_str().unwrap()));
    let (person, account) = (who("x-for-person"), who("x-for-account"));
    assert_eq!(person.is_some(), account.is_some());
    // seen by the test as the member the two name
    let payer = person.zip(account).map(|(person, account)| {
        if person == account {
            return person;
        }
        AccountMember::new(account.as_str(), &person)
            .unwrap()
            .owner()
    });
    let [(key, name)] = &query[..] else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    assert_eq!(key, "name");
    match kept
        .keep(ThreadId(thread), &sha256, name, file, payer.as_ref())
        .await
    {
        Ok(HandedOver::Kept(document)) => facts(document),
        Ok(HandedOver::Unreadable) => StatusCode::UNPROCESSABLE_ENTITY.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn erase(
    State(kept): Kept,
    Path(thread): Path<uuid::Uuid>,
    headers: HeaderMap,
) -> StatusCode {
    stamped(&headers);
    match kept.erase(ThreadId(thread)).await {
        Ok(()) => StatusCode::NO_CONTENT,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await });
    format!("http://{address}/threads")
}

struct Served {
    kept: MemoryChatDocuments,
    port: HttpChatDocuments,
}

impl Served {
    async fn start() -> Self {
        let kept = MemoryChatDocuments::new();
        let router = Router::new()
            .route("/threads/{thread}/files/{sha256}", get(find).put(keep))
            .route("/threads/{thread}", delete(erase))
            .with_state(kept.clone());
        // a `/` at the end of the address is no second one
        let port = HttpChatDocuments::new(&format!("{}/", serve(router).await)).unwrap();
        Served { kept, port }
    }
}

impl ChatDocumentsUnderTest for Served {
    type Port = HttpChatDocuments;

    fn port(&self) -> &HttpChatDocuments {
        &self.port
    }

    async fn names(&self, thread: ThreadId) -> Vec<String> {
        self.kept.names(thread)
    }

    async fn down(&self, down: bool) {
        self.kept.set_unavailable(down);
    }
}

use orch_ports::testkit::chat_documents as cases;

#[tokio::test]
async fn a_kept_file_is_found_in_its_chat_alone() {
    cases::a_kept_file_is_found_in_its_chat_alone(Served::start().await).await;
}

#[tokio::test]
async fn a_file_can_be_handed_over_again() {
    cases::a_file_can_be_handed_over_again(Served::start().await).await;
}

#[tokio::test]
async fn a_file_that_cannot_be_read_is_said_so() {
    cases::a_file_that_cannot_be_read_is_said_so(Served::start().await).await;
}

#[tokio::test]
async fn a_file_with_a_payer_is_kept() {
    cases::a_file_with_a_payer_is_kept(Served::start().await).await;
}

#[tokio::test]
async fn the_payer_is_named_as_the_edge_names_them_or_not_at_all() {
    let served = Served::start().await;
    let ann = UserId::new("ann");
    let member = AccountMember::new("team", &ann).unwrap().owner();
    let nobody = [UserId::new("ann@example.com"), UserId::new("svc:idp")];
    for payer in [&ann, &member, &nobody[0], &nobody[1]] {
        let file = Bytes::from_static(b"text");
        let port = served.port();
        port.keep(ThreadId(uuid::Uuid::nil()), "a", "a.txt", file, Some(payer))
            .await
            .unwrap();
    }
    assert_eq!(served.kept.payers(), [Some(ann), Some(member), None, None]);
}

#[tokio::test]
async fn an_erase_takes_one_chats_documents() {
    cases::an_erase_takes_one_chats_documents(Served::start().await).await;
}

#[tokio::test]
async fn a_service_that_is_away_is_an_error() {
    cases::a_service_that_is_away_is_an_error(Served::start().await).await;
}

#[tokio::test]
async fn an_answer_that_says_nothing_is_an_error_worth_another_try() {
    let thread = ThreadId(uuid::Uuid::from_u128(7));
    for status in [200, 302, 400, 403, 410, 500] {
        let status = StatusCode::from_u16(status).unwrap();
        let router = Router::new().fallback(move || async move { status });
        let port = HttpChatDocuments::new(&serve(router).await).unwrap();
        let errors = [
            port.find(thread, "ab").await.unwrap_err(),
            port.keep(thread, "ab", "a", Bytes::new(), None)
                .await
                .unwrap_err(),
            port.erase(thread).await.unwrap_err(),
        ];
        for error in errors {
            assert!(matches!(error, StoreError::Unavailable { .. }), "{status}");
        }
    }
    // A wrong address answers 404, which is no erase.
    let port = HttpChatDocuments::new(&serve(Router::new()).await).unwrap();
    assert!(port.erase(thread).await.is_err());
    // Nobody listens.
    let port = HttpChatDocuments::new("http://127.0.0.1:9/threads").unwrap();
    assert!(port.find(thread, "ab").await.is_err());
}
