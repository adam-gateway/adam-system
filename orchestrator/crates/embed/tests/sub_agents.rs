//! The sub-agents of the application's own agent (`child-sessions/v1`, ADR 0072), through the adapter it
//! links: each one the agent starts gets a thread of its own under the chat, with its own steps and its
//! report in that thread's log, and the chat's log says where it stands. All of it is read from the
//! engine, never from what the model says it did.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::BoxStream;
use orch_agent_adam::adam_engine::adam_agent_fs::{Dir, Strictness};
use orch_agent_adam::adam_engine::adam_assembly::AgentDef;
use orch_agent_adam::adam_engine::adam_core::{DynStore, TurnKeys};
use orch_agent_adam::adam_engine::adam_llm_agent::{
    Decision as PluginDecision, HookResult, HookedCall, Plugin,
};
use orch_agent_adam::adam_engine::adam_model::{
    MockModel, ModelClient, ModelDelta, ModelError, ModelRequest, ModelResponse, ToolCall,
};
use orch_agent_adam::adam_engine::{Engine, EngineBuilder};
use orch_agent_adam::adam_store_sqlite::SqliteStore;
use orch_agent_adam::{
    EngineAgentClient, HostToolCall, HostToolOutcome, HostToolSpec, HostTools, host_tools,
};
use orch_app::{AgentDirectory, AgentEntry};
use orch_core::{
    AgentId, EventBody, SessionOutcome, SessionState, StepState, ThreadId, ThreadRecord,
    ThreadState, UserId,
};
use orch_embed::Embedded;
use orch_ports::ThreadListing;
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(30);

/// The scripted model, as slow as a quick real one: a sub-agent's first call takes longer than its
/// thread needs to be made.
struct Paced(Arc<MockModel>);

#[async_trait]
impl ModelClient for Paced {
    async fn complete(&self, req: ModelRequest) -> Result<ModelResponse, ModelError> {
        tokio::time::sleep(Duration::from_millis(600)).await;
        self.0.complete(req).await
    }

    async fn stream(
        &self,
        req: ModelRequest,
    ) -> Result<BoxStream<'static, Result<ModelDelta, ModelError>>, ModelError> {
        tokio::time::sleep(Duration::from_millis(600)).await;
        self.0.stream(req).await
    }
}

struct Files;

#[async_trait]
impl HostTools for Files {
    async fn call(&self, _call: HostToolCall) -> HostToolOutcome {
        HostToolOutcome::Text("fn main() {}".to_owned())
    }
}

/// Holds each call of `read_source` for the person's yes.
struct Asks;

impl Plugin for Asks {
    fn name(&self) -> &'static str {
        "asks"
    }

    fn before_tool(&self, call: &mut HookedCall<'_>) -> HookResult {
        Ok(if call.tool == "read_source" {
            PluginDecision::Ask("May it read the source?".into())
        } else {
            PluginDecision::Continue
        })
    }
}

struct World {
    _dir: tempfile::TempDir,
    mock: Arc<MockModel>,
    embed: Embedded<EngineAgentClient>,
    agent: AgentId,
}

async fn world(build: impl FnOnce(EngineBuilder) -> EngineBuilder) -> World {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("folder");
    std::fs::create_dir_all(folder.join("agent")).unwrap();
    std::fs::write(
        folder.join("agent/instructions.md"),
        "---\nname: coder\ndescription: Works.\ntools: [read_source]\n---\nYou work.\n",
    )
    .unwrap();
    let agent = AgentDef::from_source(&Dir::new(&folder), Strictness::Lenient)
        .unwrap()
        .remove(0);
    let mock = Arc::new(MockModel::new());
    let store: DynStore = Arc::new(SqliteStore::open(dir.path().join("agent.sqlite")).unwrap());
    let tools = host_tools(
        vec![HostToolSpec {
            name: "read_source".to_owned(),
            description: "Reads the source.".to_owned(),
            parameters: json!({"type": "object", "properties": {}}),
        }],
        Arc::new(Files),
    );
    let engine = build(
        Engine::builder(store, agent, Arc::new(Paced(mock.clone())), "m")
            .turn_keys(<dyn TurnKeys>::ephemeral().unwrap())
            .tools(tools),
    )
    .start()
    .await
    .unwrap();
    let client = EngineAgentClient::new(engine, "adam");
    let agent = AgentId::new("helper");
    let directory = AgentDirectory::new(vec![AgentEntry {
        endpoint: client.endpoint(agent.clone()),
        name: "Helper".to_owned(),
    }]);
    let embed = Embedded::open(
        dir.path().join("orch.sqlite"),
        UserId::new("local@example.invalid"),
        directory,
        client,
    )
    .await
    .unwrap();
    World {
        _dir: dir,
        mock,
        embed,
        agent,
    }
}

fn call(id: &str, name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.into(),
        arguments,
        ..Default::default()
    }
}

/// The script of the agent up to its sub-agent's first call of a tool.
fn start_one(mock: &MockModel) {
    mock.push_tool_calls(vec![call("load", "load__group__helpers", json!({}))])
        .push_tool_calls(vec![call(
            "start",
            "subagent_start",
            json!({
                "agent": "general",
                "description": "Write C tests for fib",
                "prompt": "Write the tests.",
                "wait": true,
            }),
        )])
        .push_tool_calls(vec![call("read", "read_source", json!({}))]);
}

impl World {
    async fn ask(&self) -> ThreadId {
        self.embed
            .create_thread(&self.agent, "Write tests. Use sub-agents")
            .await
            .unwrap()
            .id
    }

    async fn children(&self, parent: ThreadId) -> Vec<ThreadRecord> {
        self.embed
            .app()
            .list_threads(self.embed.person(), ThreadListing::recent(None, 100, false))
            .await
            .unwrap()
            .into_iter()
            .filter(|thread| {
                thread
                    .child_of
                    .as_ref()
                    .is_some_and(|of| of.thread == parent)
            })
            .collect()
    }

    /// The first sub-agent's thread once it is in `state`.
    async fn child_in(&self, parent: ThreadId, state: ThreadState) -> ThreadRecord {
        let found = tokio::time::timeout(WAIT, async {
            loop {
                if let Some(child) = self
                    .children(parent)
                    .await
                    .into_iter()
                    .find(|child| child.state == state)
                {
                    return child;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        match found {
            Ok(child) => child,
            Err(_) => panic!(
                "no sub-agent in {state:?}: {:#?}",
                self.children(parent).await
            ),
        }
    }

    async fn until(&self, thread: ThreadId, state: ThreadState) {
        tokio::time::timeout(WAIT, async {
            while self.embed.read_thread(thread).await.unwrap().state != state {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the thread got there in time");
    }

    async fn log(&self, thread: ThreadId) -> Vec<EventBody> {
        self.embed
            .events(thread)
            .await
            .unwrap()
            .into_iter()
            .map(|event| event.body)
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sub_agent_has_a_thread_with_its_own_steps_and_its_report() {
    let w = world(|b| b).await;
    start_one(&w.mock);
    w.mock.push_text("27 tests written.").push_text("All done.");
    let parent = w.ask().await;
    w.until(parent, ThreadState::Done).await;

    let child = w.child_in(parent, ThreadState::Done).await;
    assert_eq!(w.children(parent).await.len(), 1);
    let ledger = child.job.child.as_ref().expect("the session's ledger");
    assert_eq!(ledger.state, SessionState::Closed);

    // What it did is in its own log: the tool it called, and its report.
    let log = w.log(child.id).await;
    assert!(
        log.iter().any(|body| matches!(
            body,
            EventBody::AgentStep(step)
                if step.state == StepState::Completed && format!("{step:?}").contains("fn main() {}")
        )),
        "its own step, with what the tool answered: {log:#?}"
    );
    assert!(
        log.iter()
            .any(|body| format!("{body:?}").contains("27 tests written.")),
        "its report: {log:#?}"
    );

    // The chat says that it started, how its round ended, and that it is over: once each.
    let log = w.log(parent).await;
    let opened: Vec<_> = log
        .iter()
        .filter_map(|body| match body {
            EventBody::ChildSessionOpened(opened) => Some(opened),
            _ => None,
        })
        .collect();
    assert_eq!(opened.len(), 1, "{log:#?}");
    assert_eq!(opened[0].thread, child.id);
    let reports: Vec<_> = log
        .iter()
        .filter_map(|body| match body {
            EventBody::ChildSessionReported(reported) => Some(reported.report),
            _ => None,
        })
        .collect();
    assert_eq!(reports, [SessionOutcome::Done]);
    assert_eq!(
        log.iter()
            .filter(|body| matches!(body, EventBody::ChildSessionClosed(_)))
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_that_only_says_it_started_a_sub_agent_has_none() {
    let w = world(|b| b).await;
    w.mock
        .push_text("I started four helpers, one per language.");
    let parent = w.ask().await;
    w.until(parent, ThreadState::Done).await;
    assert!(w.children(parent).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sub_agent_that_was_not_allowed_a_call_shows_it_in_its_own_log() {
    // `general`, the copy of the agent, never asks the person: its call is refused.
    let w = world(|b| b.plugin(Asks)).await;
    start_one(&w.mock);
    w.mock
        .push_text("I could not read the source.")
        .push_text("All done.");
    let parent = w.ask().await;
    let child = w.child_in(parent, ThreadState::Done).await;
    let log = w.log(child.id).await;
    assert!(
        log.iter().any(|body| matches!(
            body,
            EventBody::AgentStep(step)
                if step.state == StepState::Failed && step.id.ends_with("tool:read")
        )),
        "the call that did not run: {log:#?}"
    );
}
