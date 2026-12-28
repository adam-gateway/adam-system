//! `context-erase/v1` against an agent over real HTTP (ADR 0144): what the card must offer, what the
//! message says, and what counts as an answer.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use jiff::Timestamp;
use orch_agent_a2a::{A2aAgentClient, A2aConfig};
use orch_cell::Cell;
use orch_core::{
    AgentId, CONTEXT_ERASE_EXTENSION, IDENTITY_EXTENSION, IdentityGrant, ProjectClaim, ProjectId,
    ProjectRole, ThreadId, UserId,
};
use orch_identity::{
    Expect, IdentityIssuer, IdentityKeys, PublicKeys, SigningKey, SubjectKey, verify,
};
use orch_ports::{AgentClient, AgentEndpoint, AgentError, AgentTransport, PersonStamp, Wire};
use secrecy::SecretString;
use serde_json::{Value, json};

const ISSUER: &str = "http://orchestrator:8080";

struct Agent {
    extensions: Value,
    answer: Value,
    seen: Cell<Vec<Value>>,
    base: Cell<String>,
}

async fn card(State(agent): State<Arc<Agent>>) -> Json<Value> {
    Json(json!({
        "name": "a", "description": "an agent", "version": "1.0.0",
        "supportedInterfaces": [{"url": agent.base.get(), "protocolBinding": "JSONRPC", "protocolVersion": "1.0"}],
        "capabilities": {"streaming": true, "extensions": agent.extensions},
        "defaultInputModes": ["text/plain"], "defaultOutputModes": ["text/plain"], "skills": []
    }))
}

async fn rpc(State(agent): State<Arc<Agent>>, Json(call): Json<Value>) -> Json<Value> {
    let mut answer = agent.answer.clone();
    answer["jsonrpc"] = json!("2.0");
    answer["id"] = call["id"].clone();
    agent.seen.with(|all| all.push(call));
    Json(answer)
}

/// An agent whose card lists `extensions` and which answers every call with `answer`.
async fn agent(extensions: Value, answer: Value) -> (Arc<Agent>, AgentEndpoint) {
    let agent = Arc::new(Agent {
        extensions,
        answer,
        seen: Cell::new(Vec::new()),
        base: Cell::new(String::new()),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    agent.base.with(|b| b.clone_from(&base));
    let app = Router::new()
        .route("/.well-known/agent-card.json", get(card))
        .route("/", post(rpc))
        .with_state(Arc::clone(&agent));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let url = format!("{base}/.well-known/agent-card.json");
    (agent, a2a(url))
}

/// An agent on standard A2A.
fn a2a(card_url: String) -> AgentEndpoint {
    AgentEndpoint {
        id: AgentId::new("coder"),
        transport: AgentTransport::A2a {
            card_url,
            bearer: None,
            rpc_pin: None,
            wire: Wire::A2a,
        },
    }
}

fn task(state: &str, artifact: &str, data: Value) -> Value {
    json!({"result": {"task": {
        "id": "t", "contextId": "c-1", "status": {"state": state},
        "artifacts": [{"artifactId": "a", "name": artifact, "parts": [{"data": data}]}]
    }}})
}

fn done(erased: Value) -> Value {
    task(
        "TASK_STATE_COMPLETED",
        "context-erase",
        json!({"erased": erased}),
    )
}

fn erases(identity: Option<bool>) -> Value {
    let mut listed = vec![json!({"uri": CONTEXT_ERASE_EXTENSION})];
    if let Some(project) = identity {
        listed.push(json!({"uri": IDENTITY_EXTENSION, "params": {"project": project}}));
    }
    json!(listed)
}

fn issuer() -> Arc<IdentityIssuer> {
    let key = SigningKey::from_seed("k1", &[5; 32]).unwrap();
    let subject = SecretString::from("test-only-subject-key-0123456789abcdef");
    Arc::new(
        IdentityIssuer::new(
            IdentityKeys::new(key, Vec::new()).unwrap(),
            SubjectKey::new(subject).unwrap(),
            ISSUER,
            Duration::from_secs(300),
        )
        .unwrap(),
    )
}

fn thread() -> ThreadId {
    ThreadId(uuid::Uuid::from_u128(9))
}

fn claim() -> ProjectClaim {
    ProjectClaim {
        id: ProjectId(uuid::Uuid::from_u128(7)),
        role: ProjectRole::Member,
        memory: None,
    }
}

async fn erase(
    issuer: Option<Arc<IdentityIssuer>>,
    ep: &AgentEndpoint,
    project: Option<ProjectClaim>,
) -> Result<Option<u64>, AgentError> {
    let client = A2aAgentClient::new(A2aConfig {
        use_system_proxy: false,
        identity: issuer,
        ..A2aConfig::default()
    })
    .unwrap();
    let person = PersonStamp {
        thread: thread(),
        sub: "ada@example.test".to_owned(),
        device: None,
        kind: None,
    };
    let owner = UserId::new("ada@example.test");
    let grant =
        IdentityGrant::main(thread(), 1, AgentId::new("coder"), owner).with_project(project);
    client.erase_context(ep, &person, &grant, "c-1").await
}

/// The one message `agent` was sent.
fn sent(agent: &Agent) -> Value {
    let seen = agent.seen.get();
    let [call] = seen.as_slice() else {
        panic!("one call: {}", seen.len());
    };
    call["params"]["message"].clone()
}

#[tokio::test]
async fn an_agent_erases_one_context_for_the_person_who_owned_it() {
    let (agent, ep) = agent(erases(Some(true)), done(json!(3.0))).await;
    assert_eq!(erase(Some(issuer()), &ep, None).await.unwrap(), Some(3));
    let message = sent(&agent);
    assert_eq!(message["contextId"], "c-1");
    assert!(message.get("taskId").is_none(), "a task id is refused");
    assert_eq!(
        message["extensions"],
        json!([CONTEXT_ERASE_EXTENSION, IDENTITY_EXTENSION])
    );
    let metadata = &message["metadata"];
    assert_eq!(metadata[CONTEXT_ERASE_EXTENSION], json!({"op": "erase"}));
    let keys = PublicKeys::from_jwks(&issuer().jwks_json()).unwrap();
    let AgentTransport::A2a { card_url, .. } = &ep.transport else {
        panic!("not an A2A endpoint");
    };
    let assertion = metadata[IDENTITY_EXTENSION]["assertion"].as_str().unwrap();
    let expect = Expect {
        issuer: ISSUER,
        audience: card_url,
    };
    let claims = verify(&keys, assertion, expect, Timestamp::now()).unwrap();
    assert_eq!(claims.jti, message["messageId"].as_str().unwrap());
    assert!(claims.project.is_none());
    assert!(!message.to_string().contains("ada@example.test"));
}

#[tokio::test]
async fn a_conversation_of_a_project_is_erased_as_one_of_the_project() {
    let (agent, ep) = agent(erases(Some(true)), done(json!(1))).await;
    let erased = erase(Some(issuer()), &ep, Some(claim())).await.unwrap();
    assert_eq!(erased, Some(1));
    let keys = PublicKeys::from_jwks(&issuer().jwks_json()).unwrap();
    let AgentTransport::A2a { card_url, .. } = &ep.transport else {
        panic!("not an A2A endpoint");
    };
    let message = sent(&agent);
    let assertion = message["metadata"][IDENTITY_EXTENSION]["assertion"].as_str();
    let expect = Expect {
        issuer: ISSUER,
        audience: card_url,
    };
    let claims = verify(&keys, assertion.unwrap(), expect, Timestamp::now()).unwrap();
    assert_eq!(claims.project.unwrap().id, claim().id);
}

/// An agent that never learned who asked holds nobody's name: it is asked without one. So is one that does
/// not read projects, which was given no assertion when the message was sent.
#[tokio::test]
async fn an_agent_that_was_told_no_name_is_asked_without_one() {
    for (listed, issuer, project) in [
        (erases(None), Some(issuer()), None),
        (erases(Some(true)), None, None),
        (erases(Some(false)), Some(issuer()), Some(claim())),
    ] {
        let (agent, ep) = agent(listed, done(json!(0))).await;
        assert_eq!(erase(issuer, &ep, project).await.unwrap(), Some(0));
        let message = sent(&agent);
        assert_eq!(message["extensions"], json!([CONTEXT_ERASE_EXTENSION]));
        assert!(message["metadata"].get(IDENTITY_EXTENSION).is_none());
    }
}

#[tokio::test]
async fn an_agent_that_does_not_offer_it_is_sent_nothing() {
    let other = json!([{"uri": format!("{CONTEXT_ERASE_EXTENSION}/x")}]);
    for listed in [json!([]), Value::Null, other] {
        let (agent, ep) = agent(listed.clone(), done(json!(3))).await;
        let erased = erase(Some(issuer()), &ep, None).await.unwrap();
        assert_eq!(erased, None, "{listed}");
        assert!(agent.seen.get().is_empty(), "{listed}");
    }
}

#[tokio::test]
async fn only_an_agent_that_says_how_much_it_erased_has_erased() {
    let completed = "TASK_STATE_COMPLETED";
    for answer in [
        task("TASK_STATE_WORKING", "context-erase", json!({"erased": 3})),
        task("TASK_STATE_FAILED", "context-erase", json!({"erased": 3})),
        task(completed, "answer", json!({"erased": 3})),
        task(completed, "context-erase", json!({})),
        done(json!("all")),
        done(json!(-1)),
        done(json!(1.5)),
    ] {
        let (_agent, ep) = agent(erases(Some(true)), answer.clone()).await;
        assert!(erase(Some(issuer()), &ep, None).await.is_err(), "{answer}");
    }
    let nowhere = "http://127.0.0.1:1/.well-known/agent-card.json".to_owned();
    let down = a2a(nowhere);
    let failed = erase(Some(issuer()), &down, None).await.unwrap_err();
    assert!(
        matches!(failed, AgentError::Unreachable { .. }),
        "{failed:?}"
    );
}

/// A refusal is told apart from an agent that is busy: only the first is a no.
#[tokio::test]
async fn a_refusal_is_not_an_agent_that_is_busy() {
    let error = |code: i64| json!({"error": {"code": code, "message": "x"}});
    let (_agent, ep) = agent(erases(Some(true)), error(-32602)).await;
    let refused = erase(Some(issuer()), &ep, None).await.unwrap_err();
    assert!(matches!(refused, AgentError::Rejected(_)), "{refused:?}");
    let (_agent, ep) = agent(erases(Some(true)), error(-32603)).await;
    let busy = erase(Some(issuer()), &ep, None).await.unwrap_err();
    assert!(!matches!(busy, AgentError::Rejected(_)), "{busy:?}");
}
