//! The flow that connects a person's GitHub through an App of their own, against an in-process stand-in of the
//! platform's routes `/v1/github-apps/flows`, `/flows/complete` and `/of`.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::sync::Arc;

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::Timestamp;
use orch_core::{AgentId, UserId};
use orch_ports::{LinkFlow, LinkFlowError, LinkProvider, LinkState};
use orch_provisioner_platform::{PlatformConfig, PlatformGithubLinks, PlatformProvisioner};
use secrecy::SecretString;
use serde_json::{Value, json};
use tokio::sync::Mutex;

const PAGE: &str = "https://chat.example.test/connect/github";
const BACK: &str = "https://chat.example.test/connect/github/done";
const GITHUB: LinkProvider = LinkProvider::GitHub;

/// The one person who has an App; `<person>/<kombi>` when it is of one agent's own.
type Held = Arc<Mutex<Option<String>>>;

/// Whose App a body is about.
fn whose(body: &Value) -> String {
    let person = body["person"].as_str().unwrap();
    match body.get("kombi") {
        Some(kombi) => format!("{person}/{}", kombi.as_str().unwrap()),
        None => person.to_owned(),
    }
}

fn app_json() -> Value {
    json!({"appId": 4242, "slug": "another-ab12", "owner": "octo", "createdAt": 1_700_000_000_u64,
           "installUrl": "https://github.com/apps/another-ab12/installations/new"})
}

async fn start(axum::Json(body): axum::Json<Value>) -> Response {
    if body["person"] == "down" {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    axum::Json(
        json!({"postUrl": "https://github.com/settings/apps/new?state=s1",
                      "manifest": {"name": "another-ab12"}}),
    )
    .into_response()
}

async fn complete(State(held): State<Held>, axum::Json(body): axum::Json<Value>) -> Response {
    match body["code"].as_str().unwrap() {
        "used" => return StatusCode::BAD_GATEWAY.into_response(),
        "down" => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        "closed" => return StatusCode::FORBIDDEN.into_response(),
        "odd" => return axum::Json(json!({"appId": 1})).into_response(),
        _ => {}
    }
    if body["state"] != "s1" {
        return StatusCode::BAD_REQUEST.into_response();
    }
    *held.lock().await = Some(whose(&body));
    axum::Json(app_json()).into_response()
}

async fn of(State(held): State<Held>, Query(q): Query<Vec<(String, String)>>) -> Response {
    if held.lock().await.as_deref() == Some(&q[0].1) {
        axum::Json(app_json()).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

async fn forget(State(held): State<Held>, Query(q): Query<Vec<(String, String)>>) -> Response {
    if q[0].1 == "down" {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let mut held = held.lock().await;
    let had = held.as_deref() == Some(&q[0].1);
    if had {
        *held = None;
    }
    axum::Json(json!({ "forgotten": had })).into_response()
}

async fn of_kombi(
    State(held): State<Held>,
    Path(kombi): Path<String>,
    Query(q): Query<Vec<(String, String)>>,
) -> Response {
    let whose = format!("{}/{kombi}", q[0].1);
    of(State(held), Query(vec![("person".to_owned(), whose)])).await
}

async fn forget_kombi(
    State(held): State<Held>,
    Path(kombi): Path<String>,
    Query(q): Query<Vec<(String, String)>>,
) -> Response {
    let whose = format!("{}/{kombi}", q[0].1);
    forget(State(held), Query(vec![("person".to_owned(), whose)])).await
}

/// A platform before 0.27: it has no path for the App of one agent.
async fn older_platform() -> PlatformGithubLinks {
    serve(Router::new().route("/v1/github-apps/of", get(of).delete(forget))).await
}

async fn links() -> PlatformGithubLinks {
    serve(
        Router::new()
            .route("/v1/github-apps/flows", post(start))
            .route("/v1/github-apps/flows/complete", post(complete))
            .route("/v1/github-apps/of", get(of).delete(forget))
            .route(
                "/v1/github-apps/kombis/{kombi}",
                get(of_kombi).delete(forget_kombi),
            ),
    )
    .await
}

async fn serve(routes: Router<Held>) -> PlatformGithubLinks {
    let app = routes.with_state(Held::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let token = SecretString::from("test-only-token".to_owned());
    let platform =
        PlatformProvisioner::new(PlatformConfig::new(&url, token).without_system_proxy()).unwrap();
    PlatformGithubLinks::new(Arc::new(platform), PAGE, BACK).unwrap()
}

fn now() -> Timestamp {
    Timestamp::from_second(1_700_000_100).unwrap()
}

#[tokio::test]
async fn a_person_is_sent_to_the_page_with_the_manifest_then_to_the_install_page_and_can_disconnect()
 {
    let links = links().await;
    let ada = UserId::new("ada+1@x y");
    assert_eq!(links.providers(), [GITHUB]);
    assert!(links.status(&ada, GITHUB).await.unwrap().is_none());

    let begun = links.begin(&ada, GITHUB, BACK, now()).await.unwrap();
    let (page, fragment) = begun.authorize_url.split_once('#').unwrap();
    assert_eq!(page, PAGE);
    let form: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(fragment).unwrap()).unwrap();
    assert_eq!(
        form,
        json!({"postUrl": "https://github.com/settings/apps/new?state=s1", "manifest": {"name": "another-ab12"}})
    );
    assert_eq!(begun.expires_at.as_second(), now().as_second() + 600);

    let link = links
        .complete(&ada, GITHUB, "c", "s1", now())
        .await
        .unwrap();
    assert_eq!(link.owner(), &ada);
    assert_eq!((link.id().get(), link.login().as_str()), (4242, "octo"));
    assert_eq!(link.state(), LinkState::Linked);
    assert_eq!(link.linked_at().as_second(), 1_700_000_000);
    assert_eq!(links.status(&ada, GITHUB).await.unwrap(), Some(link));
    assert!(
        links
            .status(&UserId::new("eve"), GITHUB)
            .await
            .unwrap()
            .is_none()
    );

    let again = links.begin(&ada, GITHUB, BACK, now()).await.unwrap();
    assert_eq!(
        again.authorize_url,
        "https://github.com/apps/another-ab12/installations/new"
    );
    for _ in 0..2 {
        let removed = links.unlink(&ada, GITHUB, false, now()).await.unwrap();
        assert!(!removed.revoked_at_provider);
    }
    assert!(links.status(&ada, GITHUB).await.unwrap().is_none());
}

#[tokio::test]
async fn every_refusal_has_its_own_word_and_a_lease_is_never_given() {
    let links = links().await;
    let ada = UserId::new("ada");
    let down = UserId::new("down");
    assert!(matches!(
        links.begin(&ada, GITHUB, PAGE, now()).await,
        Err(LinkFlowError::RedirectNotListed)
    ));
    assert!(matches!(
        links.begin(&down, GITHUB, BACK, now()).await,
        Err(LinkFlowError::Unavailable { .. })
    ));
    assert!(matches!(
        links.unlink(&down, GITHUB, true, now()).await,
        Err(LinkFlowError::Unavailable { .. })
    ));
    let complete = async |code: &str, state: &str| {
        links
            .complete(&ada, GITHUB, code, state, now())
            .await
            .unwrap_err()
    };
    assert!(matches!(
        complete("c", "other").await,
        LinkFlowError::UnknownFlow
    ));
    assert!(matches!(
        complete("used", "s1").await,
        LinkFlowError::AuthorizationRefused
    ));
    assert!(matches!(
        complete("down", "s1").await,
        LinkFlowError::ProviderUnavailable
    ));
    for code in ["closed", "odd"] {
        assert!(matches!(
            complete(code, "s1").await,
            LinkFlowError::Unavailable { .. }
        ));
    }
    assert!(matches!(
        links
            .lease(&ada, GITHUB, jiff::SignedDuration::from_mins(1), now())
            .await,
        Err(LinkFlowError::NotConfigured)
    ));
}

#[tokio::test]
async fn an_agent_has_an_app_of_its_own_and_the_persons_is_never_touched_for_it() {
    let links = links().await;
    let ada = UserId::new("ada");
    let kombi = links.of_agent(&AgentId::new("k-1")).unwrap();
    let other = links.of_agent(&AgentId::new("k-2")).unwrap();
    kombi
        .complete(&ada, GITHUB, "c", "s1", now())
        .await
        .unwrap();
    assert!(kombi.status(&ada, GITHUB).await.unwrap().is_some());
    for without in [&links, &other] {
        assert!(without.status(&ada, GITHUB).await.unwrap().is_none());
        without.unlink(&ada, GITHUB, false, now()).await.unwrap();
    }
    assert!(kombi.status(&ada, GITHUB).await.unwrap().is_some());
    kombi.unlink(&ada, GITHUB, false, now()).await.unwrap();
    assert!(kombi.status(&ada, GITHUB).await.unwrap().is_none());

    // An older platform has no App of an agent, and forgetting it is no error and forgets nothing.
    let older = older_platform()
        .await
        .of_agent(&AgentId::new("k-1"))
        .unwrap();
    assert!(older.status(&ada, GITHUB).await.unwrap().is_none());
    older.unlink(&ada, GITHUB, false, now()).await.unwrap();
}
