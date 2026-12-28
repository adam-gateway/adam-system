//! When a chat is summarised, through the A2A adapter (`compaction/v1`, ADR 0153, ADR 0008), against an in-process A2A
//! agent over real HTTP: a hint reaches an agent whose live card lists the extension well formed, and any other agent
//! gets the plain message.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::time::Duration;

use futures::StreamExt;
use orch_agent_a2a::{A2aAgentClient, A2aConfig};
use orch_core::{COMPACTION_EXTENSION, CompactionHint, CompactionPoint};
use orch_ports::{AgentClient, SendContent, SendRequest};
use orch_testsupport::{Call, FakeAgent, FakeAgentOptions};
use serde_json::{Value, json};

fn client() -> A2aAgentClient {
    A2aAgentClient::new(A2aConfig {
        use_system_proxy: false,
        ..A2aConfig::default()
    })
    .unwrap()
}

async fn agent(params: Option<Value>) -> FakeAgent {
    FakeAgent::spawn(FakeAgentOptions {
        card_extensions: params
            .map(|p| (COMPACTION_EXTENSION.to_owned(), p))
            .into_iter()
            .collect(),
        ..FakeAgentOptions::default()
    })
    .await
}

async fn send(fake: &FakeAgent, compaction: Option<CompactionHint>) -> Call {
    let req = SendRequest {
        endpoint: fake.endpoint("coder", None),
        message_id: "msg-1".to_owned(),
        context_id: None,
        task_id: None,
        reference_task_ids: Vec::new(),
        content: SendContent::Text("go".to_owned()),
        attachments: Vec::new(),
        data: Vec::new(),
        files: Vec::new(),
        release: None,
        ui_catalog: None,
        thread_tools: None,
        history: None,
        steer: false,
        mentions: Vec::new(),
        tier: None,
        tier_cap: None,
        network: orch_core::NetworkPin::default(),
        locale: None,
        compaction,
        pick: None,
        signed_prompt: None,
        identity: None,
        person: None,
        model_relay: None,
    };
    let mut stream = client().send_stream(req).await.unwrap();
    while let Some(item) = tokio::time::timeout(Duration::from_secs(20), stream.next())
        .await
        .expect("the stream ends")
    {
        item.unwrap();
    }
    fake.executions().pop().unwrap()
}

fn member(call: &Call) -> Option<Value> {
    call.message_metadata
        .as_ref()?
        .get(COMPACTION_EXTENSION)
        .cloned()
}

fn activated(call: &Call) -> bool {
    call.activates(COMPACTION_EXTENSION)
        && call
            .message_extensions
            .iter()
            .any(|e| e == COMPACTION_EXTENSION)
}

#[tokio::test]
async fn an_agent_that_lists_it_is_told_the_point_or_that_the_chat_has_none() {
    let fake = agent(Some(
        json!({"when": ["early", "normal", "late"], "default": "late"}),
    ))
    .await;
    let card = client()
        .read_card(&fake.endpoint("coder", None))
        .await
        .unwrap();
    assert_eq!(card.compaction.unwrap().default, CompactionPoint::Late);
    for (hint, word) in [
        (CompactionHint::At(CompactionPoint::Early), "early"),
        (CompactionHint::AgentDefault, "default"),
    ] {
        let call = send(&fake, Some(hint)).await;
        assert_eq!(member(&call), Some(json!({"when": word})));
        assert!(activated(&call), "{:?}", call.extensions_header);
    }
    // a message that says nothing carries nothing
    let call = send(&fake, None).await;
    assert_eq!(member(&call), None);
    assert!(!activated(&call));
}

#[tokio::test]
async fn an_agent_that_does_not_list_it_or_lists_it_badly_gets_the_plain_message() {
    for params in [None, Some(json!({"when": ["early"], "default": "early"}))] {
        let fake = agent(params).await;
        let call = send(&fake, Some(CompactionHint::At(CompactionPoint::Early))).await;
        assert_eq!(member(&call), None);
        assert!(!call.activates(COMPACTION_EXTENSION));
    }
}
