//! What a chat's agent suggests as a task says itself on the stream (`vymalo.task-proposal`, ADR 0151): one card under
//! `task-proposal-<id>`, with the contract's proposal whole.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use orch_agui_projection::{ACTIVITY_TASK_PROPOSAL, Audience, Frame, Projector};
use orch_agui_proto::Event as Agui;
use orch_agui_proto::testkit::assert_conforms;
use orch_core::{
    Actor, AgentId, Event, EventBody, GatePolicy, ProposedTrigger, TaskProposal, Timestamp,
};
use serde_json::json;
use support::log::{meta_under, thread_id};
use support::verify;
use uuid::Uuid;

#[test]
fn a_suggested_task_is_a_card() {
    let event = Event {
        seq: 1,
        thread_id: thread_id(),
        at: "2026-01-01T00:00:01Z".parse::<Timestamp>().unwrap(),
        actor: Actor::agent(&AgentId::new("helper"), None),
        body: EventBody::TaskProposal(TaskProposal {
            id: Uuid::from_u128(1),
            name: None,
            prompt: "Read me the news.".into(),
            new_chat: true,
            triggers: vec![ProposedTrigger::Cron {
                cron: "0 9 * * *".into(),
                zone: None,
            }],
        }),
    };
    let mut projector = Projector::new(meta_under(GatePolicy::default()));
    let frames: Vec<Frame> = projector.apply(&event, Audience::Viewer);
    for frame in &frames {
        assert_conforms(&frame.event);
    }
    verify::check(&frames).unwrap();
    let card = frames
        .iter()
        .find_map(|f| match &f.event {
            Agui::ActivitySnapshot(a) if a.activity_type == ACTIVITY_TASK_PROPOSAL => Some(a),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        card.message_id.to_string(),
        "task-proposal-00000000-0000-0000-0000-000000000001"
    );
    assert_eq!(
        json!(card.content),
        json!({
            "id": "00000000-0000-0000-0000-000000000001",
            "prompt": "Read me the news.",
            "newChat": true,
            "triggers": [{"kind": "cron", "cron": "0 9 * * *"}],
            "at": "2026-01-01T00:00:01Z"
        })
    );
}
