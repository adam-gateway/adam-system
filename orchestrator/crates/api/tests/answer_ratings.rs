//! The thumbs on answers (`rateAnswer`, `listAnswerRatings`) over real HTTP against the in-memory stack: who may rate
//! what, that the last press counts and can be taken off, that the model comes from the thread's log, and what the
//! service of the staff console counts.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs, dead_code)]

use std::collections::BTreeMap;
use std::sync::Arc;

use orch_api::ApiConfig;
use orch_app::{AgentDirectory, App, AppConfig, Permission, Policy, RoleGrant};
use orch_core::{
    Actor, AgentId, AgentMessageData, AgentTarget, EventBody, ThreadId, ThreadState, UserId,
    UserMessageData,
};
use orch_ports::memory::{MemoryAuth, MemoryStore, MemoryWakeup, ScriptedAgent, SeqIds};
use orch_ports::{
    Commit, FixedRegistry, NewEvent, NewThreadRecord, NoModel, PortSet, Principal, Role,
    SystemClock, ThreadStore,
};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

type Stack = PortSet<
    MemoryStore,
    MemoryWakeup,
    ScriptedAgent,
    SystemClock,
    SeqIds,
    NoModel,
    FixedRegistry,
    MemoryAuth,
>;

fn principal(email: &str, roles: &[&str]) -> Principal {
    Principal {
        subject: None,
        roles: roles.iter().map(|r| Role::new(*r)).collect(),
        ..Principal::of(UserId::new(email))
    }
}

struct Resp {
    status: u16,
    no_store: bool,
    body: Value,
    text: String,
}

struct Api {
    app: Arc<App<Stack>>,
    base: String,
    client: orch_rpc::testing::Client,
    store: MemoryStore,
    server: JoinHandle<()>,
}

impl Drop for Api {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// `ana` and `bob` read threads; `eve` holds no permission to read one.
async fn start() -> Api {
    let auth = MemoryAuth::new();
    auth.allow("ana", principal("ana@example.com", &["user"]));
    auth.allow("bob", principal("bob@example.com", &["user"]));
    auth.allow("eve", principal("eve@example.com", &["nobody"]));
    let policy = Policy::new(
        BTreeMap::from([
            (Role::new("user"), RoleGrant::user()),
            (
                Role::new("nobody"),
                RoleGrant {
                    permissions: [Permission::AgentRead].into_iter().collect(),
                    ..RoleGrant::none()
                },
            ),
        ]),
        Some(Role::new("user")),
    )
    .unwrap();
    let store = MemoryStore::new();
    let directory = AgentDirectory::new(vec![]);
    let app: Arc<App<Stack>> = Arc::new(
        App::new(
            PortSet {
                artifacts: orch_ports::NoArtifacts,
                store: store.clone(),
                wakeup: MemoryWakeup::new(),
                agents: ScriptedAgent::new(),
                clock: SystemClock,
                ids: SeqIds::default(),
                model: NoModel,
                auth,
                registry: directory.fixed_registry(),
                user_tools: orch_ports::NoUserTools::off(),
                files: orch_ports::NoPersonFiles,
            },
            directory,
            AppConfig {
                policy,
                ..AppConfig::default()
            },
        )
        .expect("a valid gate"),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = orch_api::router_with_surfaces(Arc::clone(&app), ApiConfig::default(), Vec::new());
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    Api {
        app,
        base,
        client: orch_rpc::testing::Client::new(),
        store,
        server,
    }
}

impl Api {
    async fn call(&self, token: &str, method: &str, path: &str, body: Option<&Value>) -> Resp {
        let mut req = self
            .client
            .request(method.parse().unwrap(), format!("{}{path}", self.base))
            .bearer_auth(token);
        if let Some(body) = body {
            req = req.json(body);
        }
        let resp = req.send().await.unwrap();
        let status = resp.status().as_u16();
        let no_store = resp
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("no-store"));
        let bytes = resp.bytes().await.unwrap();
        Resp {
            status,
            no_store,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            text: String::from_utf8_lossy(&bytes).into_owned(),
        }
    }

    /// A thread of `owner` with two turns: each a message, a model call of the agent's own, one of a sub-agent, and
    /// an answer.
    async fn thread(&self, owner: &str) -> ThreadId {
        let at: jiff::Timestamp = "2026-12-14T12:00:00Z".parse().unwrap();
        let owner = UserId::new(owner);
        let id = ThreadId(uuid::Uuid::now_v7());
        let mut events = Vec::new();
        for (turn, model) in [(1, "model-a"), (2, "model-b")] {
            let mut say = |actor: Actor, body: EventBody| {
                events.push(NewEvent {
                    at,
                    actor,
                    body,
                    idempotency_key: None,
                });
            };
            let agent = || Actor::agent(&AgentId::new("coder"), None);
            say(
                Actor::user(&owner),
                EventBody::UserMessage(UserMessageData::new("zqquestion")),
            );
            say(agent(), usage(model, &[]));
            say(
                agent(),
                EventBody::AgentMessage(AgentMessageData::plain(format!("m-{turn}"), "zqanswer")),
            );
            say(agent(), usage("model-of-a-sub-agent", &["step"]));
        }
        self.store
            .create_thread(
                NewThreadRecord {
                    id,
                    owner: owner.clone(),
                    title: "t".into(),
                    description: None,
                    target: AgentTarget {
                        agent_id: AgentId::new("coder"),
                        release: None,
                    },
                    context_id: None,
                    rail_parent: None,
                    child_of: None,
                    temporary: false,
                    main: false,
                    hook: None,
                    now: at,
                },
                Commit {
                    new_state: ThreadState::Done,
                    job: None,
                    events,
                    outbox: Vec::new(),
                    binding: None,
                    now: at,
                    lease: None,
                    watches: Vec::new(),
                    timers: Vec::new(),
                    inbox: None,
                    finishes_outbox: None,
                    title: None,
                    description: None,
                    sharing: None,
                    skip_unsent_delegates: false,
                },
            )
            .await
            .unwrap();
        id
    }

    async fn rate(&self, who: &str, thread: ThreadId, message: &str, thumb: Value) -> Resp {
        let path = format!("/api/threads/{}/ratings/{message}", thread.0);
        self.call(who, "PUT", &path, Some(&json!({ "thumb": thumb })))
            .await
    }

    async fn ratings(&self, who: &str, thread: ThreadId) -> Resp {
        let path = format!("/api/threads/{}/ratings", thread.0);
        self.call(who, "GET", &path, None).await
    }
}

fn usage(model: &str, path: &[&str]) -> EventBody {
    let data = json!({
        "job": 1, "agent": "coder", "task": "t", "call": "c", "path": path, "model": model,
        "inputTokens": 1, "outputTokens": 1, "totalTokens": 2
    });
    EventBody::ModelUsage(serde_json::from_value(data).expect("a model call"))
}

/// What the service of the staff console is answered, behind the door that lets it in.
async fn as_service(api: &Api, query: &str) -> (u16, String) {
    use tower::ServiceExt as _;
    let door =
        orch_credential_broker::SharedTokens::new("orchestrator", []).with_report_reader("rdr");
    let app = Arc::clone(&api.app);
    let router = orch_credential_broker::rating_router(Arc::new(door), move |days| {
        orch_api::count_answer_ratings_for_service(Arc::clone(&app), days)
    });
    let request = axum::http::Request::get(format!("/internal/answer-ratings{query}"))
        .header("authorization", "Bearer rdr")
        .body(axum::body::Body::empty())
        .unwrap();
    let response = router.oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn a_person_rates_an_answer_changes_it_and_takes_it_off() {
    let api = start().await;
    let thread = api.thread("ana@example.com").await;
    assert_eq!(api.ratings("ana", thread).await.body, json!([]));

    let rated = api.rate("ana", thread, "m-1", json!("up")).await;
    assert_eq!(
        (rated.status, rated.no_store),
        (200, true),
        "{}",
        rated.text
    );
    assert_eq!(rated.body, json!({"messageId": "m-1", "thumb": "up"}));
    assert_eq!(
        api.rate("ana", thread, "m-1", json!("down")).await.status,
        200
    );
    assert_eq!(
        api.ratings("ana", thread).await.body,
        json!([{"messageId": "m-1", "thumb": "down"}])
    );

    let off = api.rate("ana", thread, "m-1", Value::Null).await;
    assert_eq!(off.body, json!({"messageId": "m-1"}), "{}", off.text);
    assert_eq!(api.ratings("ana", thread).await.body, json!([]));
}

#[tokio::test]
async fn only_the_owner_rates_and_only_an_answer() {
    let api = start().await;
    let thread = api.thread("ana@example.com").await;
    for (who, message, thumb, status) in [
        ("bob", "m-1", json!("up"), 404),
        ("eve", "m-1", json!("up"), 403),
        ("ana", "m-9", json!("up"), 404),
        // the person's own message is no answer
        ("ana", "evt-1", json!("up"), 404),
        ("ana", "m-1", json!("sideways"), 400),
    ] {
        let got = api.rate(who, thread, message, thumb).await;
        assert_eq!(got.status, status, "{who} {message}: {}", got.text);
    }
    assert_eq!(api.ratings("bob", thread).await.status, 404);
    assert_eq!(api.ratings("ana", thread).await.body, json!([]));
}

#[tokio::test]
async fn a_service_counts_thumbs_by_the_model_of_the_log_and_learns_nothing_else() {
    let api = start().await;
    assert_eq!(
        as_service(&api, "").await,
        (200, r#"{"models":[]}"#.to_owned())
    );
    let ana = api.thread("ana@example.com").await;
    let bob = api.thread("bob@example.com").await;
    for (who, thread, message, thumb) in [
        ("ana", ana, "m-1", "up"),
        ("ana", ana, "m-2", "down"),
        ("bob", bob, "m-2", "up"),
    ] {
        assert_eq!(
            api.rate(who, thread, message, json!(thumb)).await.status,
            200
        );
    }
    let (status, text) = as_service(&api, "?days=7").await;
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({"models": [
            {"model": "model-b", "up": 1, "down": 1},
            {"model": "model-a", "up": 1, "down": 0},
        ]})
    );
    for query in ["?days=0", "?days=366", "?days=many", "?owner=ana"] {
        assert_eq!(
            as_service(&api, query).await,
            (422, r#"{"code":"invalid_days"}"#.to_owned()),
            "{query}"
        );
    }
}
