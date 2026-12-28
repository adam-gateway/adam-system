//! `propose_task`: the agent of a chat suggests a task to its person (ADR 0151). Over the real endpoint on a real port, with the
//! in-memory stack.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use orch_app::{AppConfig, KeyPledgeSettings};
use orch_core::{EventBody, TaskProposal, ThreadId};
use orch_ports::memory::{MemoryKeyPayer, MemoryKeyPledges};
use orch_surface_thread_tools::{PROPOSE_TASK_TOOL, TaskTools};
use serde_json::json;
use support::*;

async fn start(tasks: bool) -> Harness {
    let settings = KeyPledgeSettings::new(MemoryKeyPledges::new(), MemoryKeyPayer::new());
    let cfg = AppConfig {
        key_pledges: Some(settings.with_tasks(tasks)),
        ..AppConfig::default()
    };
    Harness::start_full(keys(), cfg, |app, config| {
        config.with_provider(TaskTools::new(app.clone()))
    })
    .await
}

async fn suggested(h: &Harness, thread: ThreadId) -> Vec<TaskProposal> {
    let events = h.events(thread).await;
    events
        .into_iter()
        .filter_map(|e| match e.body {
            EventBody::TaskProposal(proposal) => Some(proposal),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn an_agent_suggests_a_task_once_and_makes_none() {
    let h = start(true).await;
    let thread = h.working_thread("plain").await;
    let client = connect(&h.url(thread), &grant_token(thread, "plain")).await;
    let names = tool_names(&client).await;
    assert!(names.iter().any(|name| name == PROPOSE_TASK_TOOL));

    let args =
        json!({"prompt": "Read me the news.", "triggers": [{"kind": "cron", "cron": "0 9 * * *"}]});
    let said = call(&client, PROPOSE_TASK_TOOL, args.clone()).await;
    assert!(!said.is_error, "{said:?}");
    let again = call(&client, PROPOSE_TASK_TOOL, args).await;
    assert_eq!(again.value["proposal"], said.value["proposal"]);

    let suggested = suggested(&h, thread).await;
    assert_eq!(suggested.len(), 1);
    assert_eq!(json!(suggested[0]), said.value["proposal"]);
}

#[tokio::test]
async fn what_no_task_can_be_is_told_to_the_agent_and_not_shown() {
    let h = start(true).await;
    let thread = h.working_thread("plain").await;
    let client = connect(&h.url(thread), &grant_token(thread, "plain")).await;
    let args = json!({"prompt": "x", "triggers": [{"kind": "cron", "cron": "every day"}]});
    assert!(call(&client, PROPOSE_TASK_TOOL, args).await.is_error);
    assert!(suggested(&h, thread).await.is_empty());
}

#[tokio::test]
async fn where_people_make_no_tasks_there_is_no_such_tool() {
    let h = start(false).await;
    let thread = h.working_thread("plain").await;
    let client = connect(&h.url(thread), &grant_token(thread, "plain")).await;
    let names = tool_names(&client).await;
    assert!(!names.iter().any(|name| name == PROPOSE_TASK_TOOL));
}
