//! The adapter's `CloudAgents` (ADR 0131) against an in-process stand-in of the Platform API's owner
//! routes, written from the platform's OpenAPI document: the list of an owner's agents, a create with
//! `If-None-Match: *`, the `Owner-Agent-Limit` header and `409 owner-limit` with `limit` and
//! `agentCount`, and a delete with `If-Match`. The stand-in keeps state, which the conformance cases
//! of the port need.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use orch_cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use orch_core::{Classify, CloudAgentKind, CloudAgentState, ErrorClass, StartPhase};
use orch_ports::testkit::agent_starts::AgentStartsUnderTest;
use orch_ports::testkit::cloud_agents::{account, form, id, owner};
use orch_ports::{AgentKind, AgentStarts, CloudAgents, CloudAgentsError};
use orch_provisioner_platform::{BuildError, CloudAgentModel, PlatformConfig, PlatformProvisioner};
use secrecy::SecretString;
use serde_json::{Value, json};

const TOKEN: &str = "orchestrator-token";

struct Agent {
    owner: String,
    uid: u64,
    generation: u64,
    form: Value,
    /// What a read says of it: a state and its conditions. Default: `saving`.
    state: (&'static str, Vec<Value>),
}

#[derive(Default)]
struct Platform {
    agents: Cell<HashMap<String, Agent>>,
    next_uid: AtomicU64,
    /// Each request as `METHOD owner/name` (a list has no name).
    requests: Cell<Vec<String>>,
    /// The `Owner-Agent-Limit` of each create, as sent.
    limit_headers: Cell<Vec<Option<String>>>,
    /// The body of each write, as sent.
    bodies: Cell<Vec<Value>>,
    /// The platform's own `maxAgentsPerOwner`.
    own_limit: Cell<Option<u32>>,
    /// When set, a write answers this status and problem and quotes the whole body in it.
    echo: Cell<Option<(StatusCode, &'static str)>>,
}

type Shared = Arc<Platform>;

fn problem(status: StatusCode, kind: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/problem+json")],
        json!({"type": format!("urn:vymalo:agents:problem:{kind}"), "title": kind, "status": status.as_u16()}).to_string(),
    )
        .into_response()
}

fn authorised(headers: &HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        == Some(&format!("Bearer {TOKEN}"))
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn row(name: &str, a: &Agent) -> Value {
    json!({
        "name": name,
        "title": text(&a.form, "title"),
        "description": text(&a.form, "description"),
        "kind": a.form.pointer("/agent/kind"),
        "state": a.state.0,
        "conditions": a.state.1.iter().filter(|c| c["type"] != "startStep").collect::<Vec<_>>(),
        "startStep": a.state.1.iter().find(|c| c["type"] == "startStep").map(|c| c["step"].clone()),
        // `spec.suspend` as stored, whatever the state: a sleeping agent is `suspended` with `false` here
        "suspend": a.form.get("suspend").and_then(Value::as_bool).unwrap_or(false),
        "tags": a.form.get("tags").cloned().unwrap_or(json!([])),
        "audience": a.form.get("audience"),
        "deleting": a.state.0 == "deleting",
    })
}

async fn list(State(p): State<Shared>, Path(owner): Path<String>, headers: HeaderMap) -> Response {
    p.requests.with(|r| r.push(format!("LIST {owner}")));
    if !authorised(&headers) {
        return problem(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let rows: Vec<Value> = p.agents.with(|agents| {
        let mut rows: Vec<_> = agents
            .iter()
            .filter(|(_, a)| a.owner == owner)
            .map(|(n, a)| row(n, a))
            .collect();
        rows.sort_by_key(|r| text(r, "name"));
        rows
    });
    (StatusCode::OK, json!({ "agents": rows }).to_string()).into_response()
}

async fn read(
    State(p): State<Shared>,
    Path((owner, name)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    p.requests.with(|r| r.push(format!("GET {owner}/{name}")));
    if !authorised(&headers) {
        return problem(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    p.agents.with(|agents| match agents.get(&name) {
        Some(a) if a.owner == owner => (
            StatusCode::OK,
            [(header::ETAG, format!("\"{}-{}\"", a.uid, a.generation))],
            row(&name, a).to_string(),
        )
            .into_response(),
        _ => problem(StatusCode::NOT_FOUND, "not-found"),
    })
}

async fn write(
    State(p): State<Shared>,
    Path((owner, name)): Path<(String, String)>,
    headers: HeaderMap,
    body: String,
) -> Response {
    p.requests.with(|r| r.push(format!("PUT {owner}/{name}")));
    if !authorised(&headers) {
        return problem(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    if let Some((status, slug)) = p.echo.get() {
        let reply = json!({"type": format!("urn:vymalo:agents:problem:{slug}"), "title": body, "detail": body, "status": status.as_u16()}).to_string();
        return (
            status,
            [(header::CONTENT_TYPE, "application/problem+json")],
            reply,
        )
            .into_response();
    }
    let Ok(form) = serde_json::from_str::<Value>(&body) else {
        return problem(StatusCode::BAD_REQUEST, "invalid-request");
    };
    p.bodies.with(|b| b.push(form.clone()));
    if let Some(tag) = headers.get(header::IF_MATCH).and_then(|v| v.to_str().ok()) {
        return p.agents.with(|agents| match agents.get_mut(&name) {
            Some(a) if a.owner == owner => {
                if format!("\"{}-{}\"", a.uid, a.generation) != tag {
                    return problem(StatusCode::PRECONDITION_FAILED, "stale");
                }
                a.form = form;
                a.generation += 1;
                (StatusCode::OK, "{}").into_response()
            }
            _ => problem(StatusCode::NOT_FOUND, "not-found"),
        });
    }
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        != Some("*")
    {
        return problem(StatusCode::PRECONDITION_REQUIRED, "precondition-required");
    }
    let sent = headers
        .get("owner-agent-limit")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    p.limit_headers.with(|l| l.push(sent.clone()));
    let asked = sent.as_deref().and_then(|v| v.parse::<u32>().ok());
    let limit = match (p.own_limit.get(), asked) {
        (Some(c), Some(a)) => Some(c.min(a)),
        (c, a) => c.or(a),
    };
    p.agents.with(|agents| {
        if agents.contains_key(&name) {
            return problem(StatusCode::CONFLICT, "already-exists");
        }
        if let Some(limit) = limit {
            let count = agents
                .values()
                .filter(|a| a.owner == owner && a.state.0 != "deleting")
                .count();
            if count >= limit as usize {
                return (
                    StatusCode::CONFLICT,
                    [(header::CONTENT_TYPE, "application/problem+json")],
                    json!({"type": "urn:vymalo:agents:problem:owner-limit", "title": "Too many agents for this owner", "status": 409, "limit": limit, "agentCount": count}).to_string(),
                )
                    .into_response();
            }
        }
        let uid = p.next_uid.fetch_add(1, Ordering::SeqCst);
        agents.insert(
            name,
            Agent {
                owner,
                uid,
                generation: 1,
                form,
                state: ("saving", Vec::new()),
            },
        );
        (StatusCode::CREATED, "{}").into_response()
    })
}

async fn remove(
    State(p): State<Shared>,
    Path((owner, name)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    p.requests
        .with(|r| r.push(format!("DELETE {owner}/{name}")));
    if !authorised(&headers) {
        return problem(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Some(tag) = headers.get(header::IF_MATCH).and_then(|v| v.to_str().ok()) else {
        return problem(StatusCode::PRECONDITION_REQUIRED, "precondition-required");
    };
    p.agents.with(|agents| match agents.get(&name) {
        Some(a) if a.owner == owner => {
            if format!("\"{}-{}\"", a.uid, a.generation) != tag {
                return problem(StatusCode::PRECONDITION_FAILED, "stale");
            }
            agents.remove(&name);
            StatusCode::NO_CONTENT.into_response()
        }
        _ => problem(StatusCode::NOT_FOUND, "not-found"),
    })
}

/// Serves the stand-in on a runtime of its own, so that a test may build the adapter without
/// awaiting (the conformance macro makes its subject with a plain call).
fn serve() -> (String, Shared) {
    let platform = Shared::default();
    let app = Router::new()
        .route("/v1/owners/{owner}/agents", get(list))
        .route(
            "/v1/owners/{owner}/agents/{name}",
            get(read).put(write).delete(remove),
        )
        .with_state(platform.clone());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                axum::serve(listener, app).await.unwrap();
            });
    });
    (url, platform)
}

/// The deployment's folder form: what a person never sets. It carries an `audience` of everyone, as
/// a careless deployment might, to show the adapter never sends it.
fn folder_defaults() -> Value {
    json!({
        "agent": {"kind": "folder", "files": {"skills/base.md": "Be brief.\n"}},
        "idleTimeout": "10m",
        "audience": ["*"],
    })
}

fn config(url: &str) -> PlatformConfig {
    PlatformConfig::new(url, SecretString::from(TOKEN.to_owned()))
        .with_cloud_agent_form(CloudAgentKind::Folder, folder_defaults())
        .with_cloud_agent_models(vec![CloudAgentModel {
            id: "m1".to_owned(),
            endpoint: "gateway".to_owned(),
            model: "alias-1".to_owned(),
            context_window: None,
        }])
        .with_poll_interval(Duration::from_millis(20))
        .without_system_proxy()
}

fn make() -> PlatformProvisioner {
    let (url, _) = serve();
    PlatformProvisioner::new(config(&url)).unwrap()
}

fn rig() -> (PlatformProvisioner, Shared) {
    let (url, platform) = serve();
    (PlatformProvisioner::new(config(&url)).unwrap(), platform)
}

orch_ports::cloud_agents_conformance!(make);

#[tokio::test]
async fn a_create_sends_the_deployments_form_with_the_persons_parts_merged_in() {
    let (p, platform) = rig();
    let made = p
        .create(&owner(1), &account(1), &id(1, "aaaaaa"), &form("One"), None)
        .await
        .unwrap();
    assert_eq!(made.state, CloudAgentState::Starting);
    let sent = platform.bodies.with(|b| b[0].clone());
    let name = id(1, "aaaaaa").to_string();
    assert_eq!(sent["name"], name.as_str());
    assert_eq!(sent["owner"], owner(1).as_str());
    assert_eq!(sent["account"], account(1).as_str());
    assert_eq!(sent["suspend"], false);
    assert_eq!(sent["title"], "One");
    assert_eq!(sent["description"], "One line");
    assert_eq!(
        sent["model"],
        json!({"endpoint": "gateway", "model": "alias-1"})
    );
    assert_eq!(sent["tags"], json!(["tool-websearch"]));
    assert_eq!(sent["idleTimeout"], "10m");
    assert_eq!(sent["agent"]["kind"], "folder");
    assert_eq!(
        sent["agent"]["files"]["instructions.md"],
        named(&name, "You help.\n")
    );
    assert_eq!(sent["agent"]["files"]["skills/base.md"], "Be brief.\n");
}

/// The `instructions.md` of the agent `id`: the name and the description adam needs, then the person's words.
fn named(id: &str, instructions: &str) -> String {
    format!("---\nname: {id}\ndescription: \"One line\"\n---\n\n{instructions}")
}

/// A person's words are text: a frontmatter block they open with stays below ours, so it sets nothing.
#[tokio::test]
async fn a_frontmatter_block_in_the_instructions_stays_text() {
    let (p, platform) = rig();
    let mut f = form("One");
    f.instructions = "---\nname: other\ntools: [shell]\n---\nYou help.\n".to_owned();
    p.create(&owner(1), &account(1), &id(1, "aaaaaa"), &f, None)
        .await
        .unwrap();
    let sent = platform.bodies.with(|b| b[0].clone());
    assert_eq!(
        sent["agent"]["files"]["instructions.md"],
        named(&id(1, "aaaaaa").to_string(), &f.instructions)
    );
}

#[tokio::test]
async fn the_forms_model_keys_survive_next_to_the_chosen_endpoint_and_model() {
    let (url, platform) = serve();
    let mut defaults = folder_defaults();
    defaults["model"] = json!({"auth": "injector", "endpoint": "ignored", "model": "ignored"});
    let cfg = PlatformConfig::new(url.as_str(), SecretString::from(TOKEN.to_owned()))
        .with_cloud_agent_form(CloudAgentKind::Folder, defaults)
        .with_cloud_agent_models(vec![CloudAgentModel {
            id: "m1".to_owned(),
            endpoint: "gateway".to_owned(),
            model: "alias-1".to_owned(),
            context_window: None,
        }])
        .with_poll_interval(Duration::from_millis(20))
        .without_system_proxy();
    let p = PlatformProvisioner::new(cfg).unwrap();
    p.create(&owner(1), &account(1), &id(1, "aaaaaa"), &form("One"), None)
        .await
        .unwrap();
    let sent = platform.bodies.with(|b| b[0].clone());
    assert_eq!(
        sent["model"],
        json!({"auth": "injector", "endpoint": "gateway", "model": "alias-1"})
    );
}

#[tokio::test]
async fn the_audience_is_never_sent_so_the_agent_is_for_administrators_alone() {
    let (p, platform) = rig();
    p.create(&owner(1), &account(1), &id(1, "aaaaaa"), &form("One"), None)
        .await
        .unwrap();
    let sent = platform.bodies.with(|b| b[0].clone());
    assert!(sent.get("audience").is_none(), "{sent}");
}

#[tokio::test]
async fn the_limit_header_is_sent_only_when_the_port_passes_a_limit() {
    let (p, platform) = rig();
    p.create(&owner(1), &account(1), &id(1, "aaaaaa"), &form("a"), None)
        .await
        .unwrap();
    p.create(
        &owner(1),
        &account(1),
        &id(1, "bbbbbb"),
        &form("b"),
        Some(5),
    )
    .await
    .unwrap();
    assert_eq!(
        platform.limit_headers.with(|l| l.clone()),
        vec![None, Some("5".to_owned())]
    );
}

#[tokio::test]
async fn the_limit_and_the_count_come_from_the_platforms_answer() {
    // The platform's own setting is lower than the one sent: its numbers are the ones to show.
    let (p, platform) = rig();
    platform.own_limit.with(|l| *l = Some(1));
    p.create(
        &owner(1),
        &account(1),
        &id(1, "aaaaaa"),
        &form("a"),
        Some(3),
    )
    .await
    .unwrap();
    let err = p
        .create(
            &owner(1),
            &account(1),
            &id(1, "bbbbbb"),
            &form("b"),
            Some(3),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            CloudAgentsError::Limit {
                limit: 1,
                in_use: 1
            }
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_list_holds_only_the_agents_of_this_kind_of_name_and_maps_their_state() {
    let (p, platform) = rig();
    for suffix in ["aaaaaa", "bbbbbb", "cccccc", "dddddd", "eeeeee", "ffffff"] {
        p.create(&owner(1), &account(1), &id(1, suffix), &form(suffix), None)
            .await
            .unwrap();
    }
    // The owner's coder (the lazy path) and a blocked agent whose reason will not pass.
    platform.agents.with(|agents| {
        let mut set = |suffix: &str, state: &'static str, conditions: Vec<Value>| {
            agents.get_mut(id(1, suffix).as_str()).unwrap().state = (state, conditions);
        };
        set("aaaaaa", "saving", vec![]);
        set("bbbbbb", "ready", vec![]);
        set("cccccc", "degraded", vec![]);
        set("dddddd", "suspended", vec![]);
        set("eeeeee", "deleting", vec![]);
        set(
            "ffffff",
            "blocked",
            vec![json!({"type": "RuntimeReady", "status": "False", "reason": "NameConflict"})],
        );
        let coder = Agent {
            owner: owner(1).to_string(),
            uid: 99,
            generation: 1,
            form: json!({"agent": {"kind": "coder"}, "title": "coder"}),
            state: ("ready", vec![]),
        };
        agents.insert(format!("coder-{}", owner(1)), coder);
    });
    let list = p.list(&owner(1)).await.unwrap();
    let seen: Vec<_> = list.iter().map(|r| (r.id.clone(), r.state)).collect();
    assert_eq!(
        seen,
        vec![
            (id(1, "aaaaaa"), CloudAgentState::Starting),
            (id(1, "bbbbbb"), CloudAgentState::Ready),
            (id(1, "cccccc"), CloudAgentState::Ready),
            (id(1, "dddddd"), CloudAgentState::Sleeping),
            (id(1, "eeeeee"), CloudAgentState::Deleting),
            (id(1, "ffffff"), CloudAgentState::Failed),
        ]
    );
    assert!(list.iter().all(|r| r.kind == CloudAgentKind::Folder));
    assert_eq!(
        list[0].tool_servers,
        BTreeSet::from(["websearch".to_owned()])
    );
}

/// The platform's `startStep`, as the stand-in's rows carry it: a condition of this type is the stand-in's own.
fn step(step: &str) -> Value {
    json!({"type": "startStep", "step": step})
}

struct Starts {
    provisioner: PlatformProvisioner,
    platform: Shared,
}

impl Starts {
    fn new() -> Self {
        let (provisioner, platform) = rig();
        Starts {
            provisioner,
            platform,
        }
    }

    fn set(&self, id: &orch_core::CloudAgentId, state: &'static str, conditions: Vec<Value>) {
        let agent = Agent {
            owner: id.owner().to_owned(),
            uid: 1,
            generation: 1,
            form: json!({"agent": {"kind": "folder"}, "title": "One"}),
            state: (state, conditions),
        };
        self.platform
            .agents
            .with(|agents| agents.insert(id.to_string(), agent));
    }
}

impl AgentStarts for Starts {
    async fn start_of(
        &self,
        id: &orch_core::CloudAgentId,
    ) -> Result<Option<StartPhase>, CloudAgentsError> {
        self.provisioner.start_of(id).await
    }
}

impl AgentStartsUnderTest for Starts {
    async fn starting(&self, id: &orch_core::CloudAgentId, phase: StartPhase) {
        let conditions = match phase {
            StartPhase::Waking => {
                vec![json!({"type": "RuntimeReady", "status": "False", "reason": "Waking"})]
            }
            StartPhase::Machine => vec![step("machine")],
            StartPhase::Agent => vec![step("agent")],
        };
        self.set(id, "degraded", conditions);
    }

    async fn running(&self, id: &orch_core::CloudAgentId) {
        let ready = json!({"type": "RuntimeReady", "status": "True", "reason": "Ready"});
        self.set(id, "ready", vec![ready]);
    }
}

mod starts {
    use super::Starts;

    orch_ports::agent_starts_conformance!(Starts::new);
}

#[tokio::test]
async fn a_failing_a_stopped_and_a_sleeping_agent_are_told_apart() {
    let s = Starts::new();
    let why =
        |reason: &str| vec![json!({"type": "RuntimeReady", "status": "False", "reason": reason})];
    for (state, reason, said) in [
        ("suspended", "Sleeping", Some(StartPhase::Waking)),
        ("degraded", "WakeTimedOut", Some(StartPhase::Waking)),
        ("suspended", "Suspended", None),
        ("degraded", "CrashLoop", None),
        ("degraded", "ImagePull", None),
    ] {
        s.set(&id(1, "aaaaaa"), state, why(reason));
        let seen = s.start_of(&id(1, "aaaaaa")).await.unwrap();
        assert_eq!(seen, said, "{reason}");
    }
    let asked = s.platform.requests.with(|r| r.clone());
    assert!(
        asked.iter().all(|r| r.starts_with("GET ")),
        "only read: {asked:?}"
    );
}

#[tokio::test]
async fn an_agent_that_wakes_is_listed_as_starting_and_not_as_ready() {
    let s = Starts::new();
    s.starting(&id(1, "aaaaaa"), StartPhase::Machine).await;
    s.starting(&id(1, "bbbbbb"), StartPhase::Waking).await;
    let list = s.provisioner.list(&owner(1)).await.unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|r| r.state == CloudAgentState::Starting));
}

#[tokio::test]
async fn a_blocked_agent_that_may_pass_is_starting() {
    let (p, platform) = rig();
    p.create(&owner(1), &account(1), &id(1, "aaaaaa"), &form("a"), None)
        .await
        .unwrap();
    platform.agents.with(|agents| {
        agents.get_mut(id(1, "aaaaaa").as_str()).unwrap().state = (
            "blocked",
            vec![json!({"type": "StoreReady", "status": "False", "reason": "ClusterNotReady"})],
        );
    });
    assert_eq!(
        p.list(&owner(1)).await.unwrap()[0].state,
        CloudAgentState::Starting
    );
}

#[tokio::test]
async fn another_owners_agent_is_never_asked_of_the_platform() {
    let (p, platform) = rig();
    p.create(&owner(1), &account(1), &id(1, "aaaaaa"), &form("a"), None)
        .await
        .unwrap();
    platform.requests.with(|r| r.clear());
    // A delete, and a create, of an id that names another owner: refused here, no request is made.
    let err = p.delete(&owner(2), &id(1, "aaaaaa")).await.unwrap_err();
    assert!(matches!(err, CloudAgentsError::NotFound), "{err:?}");
    let err = p
        .create(&owner(2), &account(2), &id(1, "bbbbbb"), &form("b"), None)
        .await
        .unwrap_err();
    assert!(matches!(err, CloudAgentsError::Invalid), "{err:?}");
    assert!(platform.requests.with(|r| r.is_empty()));
}

#[tokio::test]
async fn a_model_the_deployment_does_not_offer_and_a_coder_are_refused_before_any_request() {
    let (p, platform) = rig();
    let mut unknown = form("a");
    unknown.model = "nope".to_owned();
    let mut coder = form("b");
    coder.kind = CloudAgentKind::Coder;
    for f in [unknown, coder] {
        let err = p
            .create(&owner(1), &account(1), &id(1, "aaaaaa"), &f, None)
            .await
            .unwrap_err();
        assert!(matches!(err, CloudAgentsError::Invalid), "{err:?}");
    }
    assert!(platform.requests.with(|r| r.is_empty()));
}

/// The deployment's form of a coder a person makes.
fn coder_defaults() -> Value {
    json!({
        "agent": {
            "kind": "coder",
            "githubAccount": "personIfConnected",
            "runPodSizeClass": "standard",
            "workers": 1,
            "files": {"skills/base.md": "Be brief.\n"},
        },
        "model": {"auth": "injector"},
        "idleTimeout": "10m",
    })
}

#[tokio::test]
async fn a_coder_is_made_from_its_own_form_with_the_persons_words_added() {
    let (url, platform) = serve();
    // the deployment's own coder is another form, and no person's coder is made from it
    let p = PlatformProvisioner::new(
        config(&url)
            .with_form(
                AgentKind::Coder,
                json!({"agent": {"kind": "coder", "github": {"appId": "deployment"}}}),
            )
            .with_cloud_agent_form(CloudAgentKind::Coder, coder_defaults()),
    )
    .unwrap();
    let mut f = form("Builder");
    f.kind = CloudAgentKind::Coder;
    let name = id(1, "aaaaaa");
    p.create(&owner(1), &account(1), &name, &f, None)
        .await
        .unwrap();
    let sent = platform.bodies.with(|b| b[0].clone());
    let agent = &sent["agent"];
    assert_eq!(agent["kind"], "coder");
    assert_eq!(agent["githubAccount"], "personIfConnected");
    assert_eq!(agent["runPodSizeClass"], "standard");
    assert_eq!(agent["workers"], 1);
    assert!(agent.get("github").is_none(), "{agent}");
    assert_eq!(agent["files"]["instructions.md"], f.instructions_md(&name));
    assert_eq!(agent["files"]["skills/base.md"], "Be brief.\n");
    assert_eq!(sent["account"], account(1).as_str());
    assert_eq!(sent["model"]["endpoint"], "gateway");
    assert_eq!(sent["model"]["auth"], "injector");
    assert!(sent.get("audience").is_none());
    let listed = p.list(&owner(1)).await.unwrap();
    assert_eq!(listed[0].kind, CloudAgentKind::Coder);
}

#[tokio::test]
async fn a_cloud_agent_form_that_names_what_the_adapter_sets_is_refused() {
    let err = PlatformProvisioner::new(
        config("http://localhost:1")
            .with_cloud_agent_form(CloudAgentKind::Coder, json!({"account": "x"})),
    )
    .err()
    .unwrap();
    assert!(
        matches!(err, BuildError::BadCloudAgentForm(CloudAgentKind::Coder)),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_delete_reads_the_etag_and_sends_it() {
    let (p, platform) = rig();
    p.create(&owner(1), &account(1), &id(1, "aaaaaa"), &form("a"), None)
        .await
        .unwrap();
    platform.requests.with(|r| r.clear());
    p.delete(&owner(1), &id(1, "aaaaaa")).await.unwrap();
    let key = format!("{}/{}", owner(1), id(1, "aaaaaa"));
    assert_eq!(
        platform.requests.with(|r| r.clone()),
        vec![format!("GET {key}"), format!("DELETE {key}")]
    );
    assert_eq!(platform.agents.with(|a| a.len()), 0);
}

#[tokio::test]
async fn a_platform_that_refuses_or_fails_is_told_apart() {
    let (url, _) = serve();
    let wrong = PlatformConfig::new(&url, SecretString::from("wrong".to_owned()))
        .with_cloud_agent_form(CloudAgentKind::Folder, folder_defaults())
        .with_cloud_agent_models(vec![CloudAgentModel {
            id: "m1".to_owned(),
            endpoint: "gateway".to_owned(),
            model: "alias-1".to_owned(),
            context_window: None,
        }])
        .without_system_proxy();
    let p = PlatformProvisioner::new(wrong).unwrap();
    let err = p.list(&owner(1)).await.unwrap_err();
    assert!(matches!(err, CloudAgentsError::Refused), "{err:?}");
    let err = p
        .create(&owner(1), &account(1), &id(1, "aaaaaa"), &form("a"), None)
        .await
        .unwrap_err();
    assert!(matches!(err, CloudAgentsError::Refused), "{err:?}");

    // Nothing listens: transient.
    let gone = PlatformProvisioner::new(config("http://127.0.0.1:1")).unwrap();
    let err = gone.list(&owner(1)).await.unwrap_err();
    assert_eq!(err.class(), ErrorClass::Transient);
}

fn all_text(e: &CloudAgentsError) -> String {
    let mut text = String::new();
    let mut next: Option<&dyn std::error::Error> = Some(e);
    while let Some(error) = next {
        text.push_str(&format!("{error} {error:?}\n"));
        next = error.source();
    }
    text
}

#[tokio::test]
async fn an_answer_that_quotes_the_form_puts_no_text_of_the_person_in_an_error() {
    for (status, slug) in [
        (StatusCode::UNPROCESSABLE_ENTITY, "invalid"),
        (StatusCode::FORBIDDEN, "forbidden"),
        (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        (StatusCode::CONFLICT, "managed-by-gitops"),
        (StatusCode::CONFLICT, "deleting"),
        (StatusCode::CONFLICT, "conflict"),
    ] {
        let (p, platform) = rig();
        platform.echo.with(|e| *e = Some((status, slug)));
        let mut f = form("a title");
        f.instructions = "SECRET-INSTRUCTIONS".to_owned();
        let err = p
            .create(&owner(1), &account(1), &id(1, "aaaaaa"), &f, None)
            .await
            .unwrap_err();
        let text = all_text(&err);
        for needle in ["SECRET-INSTRUCTIONS", "a title", account(1).as_str()] {
            assert!(!text.contains(needle), "{slug}: {text}");
        }
    }
}

/// The replace of the stand-in: `If-Match` needed, stale is `412`, the form is kept as sent.
/// A deployment that adds a model later: a Kombi made before keeps its own and can change to the new one, and
/// the change sends that model's alias with the form's other `model` keys.
#[tokio::test]
async fn an_update_changes_the_model_of_an_agent_made_before() {
    let (url, platform) = serve();
    let mut defaults = folder_defaults();
    defaults["model"] = json!({"auth": "injector", "contextWindow": 57_344});
    let model = |id: &str, alias: &str| CloudAgentModel {
        id: id.to_owned(),
        endpoint: "gateway".to_owned(),
        model: alias.to_owned(),
        context_window: None,
    };
    let with = |models: Vec<CloudAgentModel>| {
        let cfg = PlatformConfig::new(url.as_str(), SecretString::from(TOKEN.to_owned()))
            .with_cloud_agent_form(CloudAgentKind::Folder, defaults.clone())
            .with_cloud_agent_models(models)
            .with_poll_interval(Duration::from_millis(20))
            .without_system_proxy();
        PlatformProvisioner::new(cfg).unwrap()
    };
    with(vec![model("m1", "alias-1")])
        .create(&owner(1), &account(1), &id(1, "aaaaaa"), &form("One"), None)
        .await
        .unwrap();
    let later = with(vec![model("m1", "alias-1"), model("m2", "alias-2")]);
    let mut changed = form("One");
    for (picked, alias) in [("m1", "alias-1"), ("m2", "alias-2"), ("m1", "alias-1")] {
        changed.model = picked.to_owned();
        later
            .update(&owner(1), &account(1), &id(1, "aaaaaa"), &changed)
            .await
            .unwrap();
        let sent = platform.bodies.with(|b| b.last().unwrap().clone());
        assert_eq!(
            sent["model"],
            json!({"auth": "injector", "contextWindow": 57_344, "endpoint": "gateway", "model": alias})
        );
        assert_eq!(sent["name"], id(1, "aaaaaa").to_string());
    }
}

/// The form's window is one model's. A model that names its own is sent with it, or its agent would summarise
/// at another model's limit and report itself full; a change of model changes the window both ways.
#[tokio::test]
async fn each_model_is_sent_with_its_own_context_window() {
    let (url, platform) = serve();
    let mut defaults = folder_defaults();
    defaults["model"] = json!({"auth": "injector", "contextWindow": 57_344});
    let model = |id: &str, context_window: Option<u64>| CloudAgentModel {
        id: id.to_owned(),
        endpoint: "gateway".to_owned(),
        model: id.to_owned(),
        context_window,
    };
    let cfg = PlatformConfig::new(url.as_str(), SecretString::from(TOKEN.to_owned()))
        .with_cloud_agent_form(CloudAgentKind::Folder, defaults)
        .with_cloud_agent_models(vec![model("small", None), model("large", Some(1_000_000))])
        .with_poll_interval(Duration::from_millis(20))
        .without_system_proxy();
    let p = PlatformProvisioner::new(cfg).unwrap();
    let sent = || platform.bodies.with(|b| b.last().unwrap()["model"].clone());
    let mut f = form("One");
    f.model = "large".to_owned();
    p.create(&owner(1), &account(1), &id(1, "aaaaaa"), &f, None)
        .await
        .unwrap();
    assert_eq!(
        sent(),
        json!({"auth": "injector", "contextWindow": 1_000_000, "endpoint": "gateway", "model": "large"})
    );
    for (picked, window) in [("small", 57_344), ("large", 1_000_000)] {
        f.model = picked.to_owned();
        p.update(&owner(1), &account(1), &id(1, "aaaaaa"), &f)
            .await
            .unwrap();
        assert_eq!(sent()["contextWindow"], window, "{picked}");
    }
}

#[tokio::test]
async fn an_update_replaces_the_form_of_the_same_agent_and_never_another_owners() {
    let (p, platform) = rig();
    p.create(&owner(1), &account(1), &id(1, "aaaaaa"), &form("Old"), None)
        .await
        .unwrap();
    let mut changed = form("New");
    changed.instructions = "You help differently.\n".to_owned();
    let record = p
        .update(&owner(1), &account(1), &id(1, "aaaaaa"), &changed)
        .await
        .unwrap();
    assert_eq!(record.id, id(1, "aaaaaa"));
    let sent = platform.bodies.with(|b| b.last().unwrap().clone());
    assert_eq!(sent["title"], "New");
    assert_eq!(
        sent["agent"]["files"]["instructions.md"],
        named(&id(1, "aaaaaa").to_string(), "You help differently.\n")
    );
    assert!(sent.get("audience").is_none());
    assert_eq!(p.list(&owner(1)).await.unwrap()[0].title, "New");
    // Another owner's id, and an absent one.
    platform.requests.with(|r| r.clear());
    let err = p
        .update(&owner(2), &account(2), &id(1, "aaaaaa"), &changed)
        .await
        .unwrap_err();
    assert!(matches!(err, CloudAgentsError::NotFound), "{err:?}");
    assert!(platform.requests.with(|r| r.is_empty()));
    let err = p
        .update(&owner(1), &account(1), &id(1, "zzzzzz"), &changed)
        .await
        .unwrap_err();
    assert!(matches!(err, CloudAgentsError::NotFound), "{err:?}");
}

fn skill(name: &str, text: &str) -> orch_core::CloudAgentSkill {
    orch_core::CloudAgentSkill {
        name: name.to_owned(),
        description: format!("Use for {name}."),
        text: text.to_owned(),
        files: std::collections::BTreeMap::new(),
    }
}

#[tokio::test]
async fn a_create_writes_each_skill_to_the_agents_folder_as_skill_md() {
    let (p, platform) = rig();
    let mut f = form("One");
    let mut with_files = skill("trip-planner", "# Steps\n\nAsk where.\n");
    with_files
        .files
        .insert("references/cities.md".into(), "Paris\n".into());
    f.skills = vec![with_files, skill("budget", "Add it up.\n")];
    p.create(&owner(1), &account(1), &id(1, "aaaaaa"), &f, None)
        .await
        .unwrap();
    let sent = platform.bodies.with(|b| b[0].clone());
    let files = sent["agent"]["files"].as_object().unwrap();
    assert_eq!(
        files["skills/trip-planner/SKILL.md"],
        "---\nname: trip-planner\ndescription: \"Use for trip-planner.\"\n---\n\n# Steps\n\nAsk where.\n"
    );
    assert_eq!(files["skills/trip-planner/references/cities.md"], "Paris\n");
    assert_eq!(
        files["skills/budget/SKILL.md"],
        "---\nname: budget\ndescription: \"Use for budget.\"\n---\n\nAdd it up.\n"
    );
    // the deployment's own files and the instructions stay
    assert_eq!(
        files["instructions.md"],
        named(&id(1, "aaaaaa").to_string(), "You help.\n")
    );
    assert_eq!(files["skills/base.md"], "Be brief.\n");
    // and a skill grants no tool: the tags are the form's tool servers alone
    assert_eq!(sent["tags"], json!(["tool-websearch"]));
    assert!(!files.keys().any(|k| k.contains("tools")));
}

/// The platform says `suspended` of an agent that sleeps and of one that was stopped. Only its `suspend` tells them apart:
/// it never wakes an agent whose `suspend` is `true`, so a save that sets it on a sleeping one would stop it for good.
#[tokio::test]
async fn an_update_of_a_sleeping_agent_lets_it_wake_and_a_stopped_one_stays_stopped() {
    let (p, platform) = rig();
    for (suffix, stopped) in [("aaaaaa", false), ("bbbbbb", true)] {
        let id = id(1, suffix);
        p.create(&owner(1), &account(1), &id, &form("One"), None)
            .await
            .unwrap();
        platform.agents.with(|agents| {
            let agent = agents.get_mut(id.as_str()).unwrap();
            agent.state = ("suspended", vec![]);
            agent.form["suspend"] = json!(stopped);
        });
        // Twice: a second save must not change it either.
        for title in ["Two", "Three"] {
            p.update(&owner(1), &account(1), &id, &form(title))
                .await
                .unwrap();
            let sent = platform.bodies.with(|b| b.last().unwrap().clone());
            assert_eq!(sent["title"], title);
            assert_eq!(sent["suspend"], stopped, "{suffix} {title}");
        }
    }
}

/// A changed deployment is written only to an agent nobody uses. The person's part of the form goes with it, a stop
/// stays unless the caller lifts it, and an agent that cannot run is one a new form may mend.
#[tokio::test]
async fn a_refresh_writes_an_agent_nobody_uses_and_no_other() {
    let (p, platform) = rig();
    let agent = id(1, "aaaaaa");
    p.create(&owner(1), &account(1), &agent, &form("One"), None)
        .await
        .unwrap();
    let runtime =
        |reason: &str| vec![json!({"type": "RuntimeReady", "status": "False", "reason": reason})];
    let cases = [
        ("ready", vec![], false, false, None),
        ("saving", vec![], false, false, None),
        ("degraded", runtime("Provisioning"), false, false, None),
        ("degraded", runtime("Waking"), false, false, None),
        ("degraded", runtime("ImagePull"), false, false, Some(false)),
        ("degraded", runtime("CrashLoop"), false, false, Some(false)),
        ("blocked", vec![], false, false, Some(false)),
        ("suspended", runtime("Sleeping"), false, false, Some(false)),
        ("suspended", runtime("Suspended"), true, false, Some(true)),
        ("suspended", runtime("Suspended"), true, true, Some(false)),
    ];
    for (state, conditions, stopped, lift, sent) in cases {
        let what = format!("{state} {conditions:?} stopped={stopped} lift={lift}");
        platform.agents.with(|agents| {
            let agent = agents.get_mut(agent.as_str()).unwrap();
            agent.state = (state, conditions);
            agent.form["suspend"] = json!(stopped);
        });
        platform.bodies.with(Vec::clear);
        let wrote = p
            .refresh(&owner(1), &account(1), &agent, &form("One"), lift)
            .await
            .unwrap();
        assert_eq!(wrote, sent.is_some(), "{what}");
        let body = platform.bodies.with(|b| b.last().cloned());
        assert_eq!(body.map(|b| b["suspend"] == true), sent, "{what}");
    }
    let err = p
        .refresh(&owner(1), &account(1), &id(1, "zzzzzz"), &form("One"), true)
        .await
        .unwrap_err();
    assert!(matches!(err, CloudAgentsError::NotFound), "{err:?}");
}

/// The digest follows the person's part and the deployment's, and holds no text.
#[test]
fn a_digest_changes_with_the_form_and_with_the_deployment() {
    let with = |image: &str, window: Option<u64>| {
        let mut defaults = folder_defaults();
        defaults["image"] = json!(image);
        let cfg = PlatformConfig::new("http://platform.test", SecretString::from(TOKEN.to_owned()))
            .with_cloud_agent_form(CloudAgentKind::Folder, defaults)
            .with_cloud_agent_models(vec![CloudAgentModel {
                id: "m1".to_owned(),
                endpoint: "gateway".to_owned(),
                model: "alias-1".to_owned(),
                context_window: window,
            }])
            .without_system_proxy();
        PlatformProvisioner::new(cfg).unwrap()
    };
    let digest = |p: &PlatformProvisioner, title: &str| {
        p.digest(&owner(1), &account(1), &id(1, "aaaaaa"), &form(title))
            .unwrap()
    };
    let first = digest(&with("image@sha256:1", None), "One");
    assert_eq!(first, digest(&with("image@sha256:1", None), "One"));
    // It is stored and compared, so the order of the fields does not count.
    let turned = |backwards: bool| {
        let mut defaults = folder_defaults();
        defaults["image"] = json!("image@sha256:1");
        if backwards {
            defaults = defaults
                .as_object()
                .unwrap()
                .clone()
                .into_iter()
                .rev()
                .collect();
        }
        let cfg = PlatformConfig::new("http://platform.test", SecretString::from(TOKEN.to_owned()))
            .with_cloud_agent_form(CloudAgentKind::Folder, defaults)
            .with_cloud_agent_models(vec![CloudAgentModel {
                id: "m1".to_owned(),
                endpoint: "gateway".to_owned(),
                model: "alias-1".to_owned(),
                context_window: None,
            }])
            .without_system_proxy();
        digest(&PlatformProvisioner::new(cfg).unwrap(), "One")
    };
    assert_eq!(
        [turned(false), turned(true)],
        [first.clone(), first.clone()]
    );
    let others = [
        digest(&with("image@sha256:2", None), "One"),
        digest(&with("image@sha256:1", Some(1_000_000)), "One"),
        digest(&with("image@sha256:1", None), "Two"),
    ];
    for other in &others {
        assert_ne!(*other, first);
    }
    assert_eq!(first.len(), 64);
    let mut unknown = form("One");
    unknown.model = "gone".to_owned();
    let err = with("image@sha256:1", None)
        .digest(&owner(1), &account(1), &id(1, "aaaaaa"), &unknown)
        .unwrap_err();
    assert!(matches!(err, CloudAgentsError::Invalid), "{err:?}");
}

#[tokio::test]
async fn an_update_replaces_the_skills_and_one_removed_is_gone_from_the_folder() {
    let (p, platform) = rig();
    let mut f = form("One");
    f.skills = vec![skill("a", "A.\n"), skill("b", "B.\n")];
    p.create(&owner(1), &account(1), &id(1, "aaaaaa"), &f, None)
        .await
        .unwrap();
    f.skills = vec![skill("b", "B changed.\n")];
    p.update(&owner(1), &account(1), &id(1, "aaaaaa"), &f)
        .await
        .unwrap();
    let sent = platform.bodies.with(|b| b.last().unwrap().clone());
    let files = sent["agent"]["files"].as_object().unwrap();
    assert!(!files.contains_key("skills/a/SKILL.md"));
    assert!(
        files["skills/b/SKILL.md"]
            .as_str()
            .unwrap()
            .ends_with("B changed.\n")
    );
}

#[tokio::test]
async fn a_skill_that_would_write_outside_its_folder_is_invalid() {
    let (p, platform) = rig();
    let mut bad_name = form("One");
    bad_name.skills = vec![skill("../x", "t")];
    let mut bad_path = form("One");
    let mut s = skill("a", "t");
    s.files
        .insert("references/../../instructions.md".into(), "x".into());
    bad_path.skills = vec![s];
    for f in [bad_name, bad_path] {
        let err = p
            .create(&owner(1), &account(1), &id(1, "aaaaaa"), &f, None)
            .await
            .unwrap_err();
        assert!(matches!(err, CloudAgentsError::Invalid), "{err:?}");
    }
    assert!(platform.bodies.with(|b| b.is_empty()));
}

#[tokio::test]
async fn the_persons_github_setting_replaces_the_deployments_and_gives_nothing_the_deployment_does_not()
 {
    use orch_core::CloudAgentGithub::{Ask, Off, Read, Write};
    let folder = |access: Option<&str>| {
        let mut form = json!({"agent": {"kind": "folder", "files": {}}, "idleTimeout": "10m"});
        if let Some(access) = access {
            form["agent"]["githubAccess"] = json!(access);
        }
        form
    };
    let (f, c) = (CloudAgentKind::Folder, CloudAgentKind::Coder);
    for (kind, deployment, asked, key, sent) in [
        (
            f,
            folder(Some("write")),
            None,
            "githubAccess",
            Some("write"),
        ),
        (
            f,
            folder(Some("write")),
            Some(Read),
            "githubAccess",
            Some("read"),
        ),
        (
            f,
            folder(Some("read")),
            Some(Ask),
            "githubAccess",
            Some("ask"),
        ),
        (f, folder(Some("write")), Some(Off), "githubAccess", None),
        // off in the deployment is off for everyone
        (f, folder(None), Some(Write), "githubAccess", None),
        (
            c,
            coder_defaults(),
            None,
            "githubAccount",
            Some("personIfConnected"),
        ),
        (
            c,
            coder_defaults(),
            Some(Write),
            "githubAccount",
            Some("personIfConnected"),
        ),
        (
            c,
            coder_defaults(),
            Some(Off),
            "githubAccount",
            Some("none"),
        ),
    ] {
        let (url, platform) = serve();
        let p =
            PlatformProvisioner::new(config(&url).with_cloud_agent_form(kind, deployment)).unwrap();
        let mut form = form("Helper");
        form.kind = kind;
        form.github = asked;
        p.create(&owner(1), &account(1), &id(1, "aaaaaa"), &form, None)
            .await
            .unwrap();
        let agent = platform.bodies.with(|b| b[0]["agent"].clone());
        assert_eq!(agent.get(key).and_then(|v| v.as_str()), sent, "{asked:?}");
    }
}

#[tokio::test]
async fn in_an_account_of_several_members_everyone_an_agent_is_shared_with_uses_its_github() {
    let team = orch_core::AccountMember::new("team-1", &orch_core::UserId::new("ada-sub"))
        .unwrap()
        .owner();
    let team = orch_core::AccountId::of_user(&team).unwrap();
    for (account, access, callers) in [
        (&team, Some("write"), Some("everyone")),
        (&team, None, None),
        (&account(1), Some("write"), None),
    ] {
        let (url, platform) = serve();
        let mut deployment =
            json!({"agent": {"kind": "folder", "files": {}}, "idleTimeout": "10m"});
        if let Some(access) = access {
            deployment["agent"]["githubAccess"] = json!(access);
        }
        let config = config(&url).with_cloud_agent_form(CloudAgentKind::Folder, deployment);
        let p = PlatformProvisioner::new(config).unwrap();
        p.create(&owner(1), account, &id(1, "aaaaaa"), &form("Helper"), None)
            .await
            .unwrap();
        let agent = platform.bodies.with(|b| b[0]["agent"].clone());
        let sent = agent.get("githubCallers").and_then(|v| v.as_str());
        assert_eq!(sent, callers, "{access:?}");
    }
}

#[tokio::test]
async fn how_long_a_coder_keeps_a_chats_files_is_the_persons_word_where_the_deployment_keeps_them()
{
    let keeps = |days: Option<&str>| {
        let mut form = coder_defaults();
        if let Some(days) = days {
            form["agent"]["keepFiles"] = json!(days);
        }
        form
    };
    for (deployment, one_chat, days, sent) in [
        (Some("30d"), None, None, Some("30d")),
        (Some("30d"), Some(false), Some(7), Some("7d")),
        (Some("30d"), Some(true), Some(7), Some("always")),
        // a platform that does not know the field is sent none
        (None, Some(true), Some(7), None),
    ] {
        let (url, platform) = serve();
        let p = PlatformProvisioner::new(
            config(&url).with_cloud_agent_form(CloudAgentKind::Coder, keeps(deployment)),
        )
        .unwrap();
        let mut form = form("Helper");
        form.kind = CloudAgentKind::Coder;
        form.one_chat = one_chat;
        form.keep_files_days = days;
        p.create(&owner(1), &account(1), &id(1, "aaaaaa"), &form, None)
            .await
            .unwrap();
        let agent = platform.bodies.with(|b| b[0]["agent"].clone());
        assert_eq!(agent.get("keepFiles").and_then(|v| v.as_str()), sent);
    }
}
