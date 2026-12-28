//! What an agent may suggest as a task (ADR 0151): checked as a task is, with the key and the zone left to the person.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use orch_core::{ProposalRefusal, TaskDraft, TaskDraftRefusal, TaskProposal};
use serde_json::{Value, json};
use uuid::Uuid;

fn said(draft: Value) -> Result<TaskProposal, TaskDraftRefusal> {
    let draft: TaskDraft = serde_json::from_value(draft).unwrap();
    draft.checked(Uuid::from_u128(1))
}

#[test]
fn a_suggestion_is_written_as_a_task_is() {
    let proposal = said(json!({
        "name": " Morning\nnews ",
        "prompt": " Read me the news. ",
        "triggers": [
            {"kind": "cron", "cron": "0  9 * * *"},
            {"kind": "call", "name": "Build server"},
            {"kind": "github", "event": "label", "label": "urgent", "repository": "o/r"}
        ]
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(&proposal).unwrap(),
        json!({
            "id": "00000000-0000-0000-0000-000000000001",
            "name": "Morning news",
            "prompt": "Read me the news.",
            "newChat": true,
            "triggers": [
                {"kind": "cron", "cron": "0 9 * * *"},
                {"kind": "call", "name": "Build server"},
                {"kind": "github", "repository": "o/r", "event": "label", "label": "urgent"}
            ]
        })
    );
}

#[test]
fn what_no_task_can_be_is_refused_with_what_to_change() {
    let with = |trigger: Value| said(json!({"prompt": "x", "triggers": [trigger]})).unwrap_err();
    let blank = said(json!({"prompt": " ", "triggers": [{"kind": "call"}]}));
    assert_eq!(blank, Err(TaskDraftRefusal::Prompt(ProposalRefusal::Blank)));
    let never = said(json!({"prompt": "x", "triggers": []}));
    assert_eq!(never, Err(TaskDraftRefusal::Triggers));
    assert_eq!(
        with(json!({"kind": "github", "event": "star"})),
        TaskDraftRefusal::Event
    );
    for trigger in [
        json!({"kind": "cron", "cron": "every day"}),
        json!({"kind": "cron", "cron": "0 9 * * *", "zone": "Mars/Base"}),
        json!({"kind": "github", "event": "push", "repository": "no slash"}),
    ] {
        assert!(matches!(with(trigger), TaskDraftRefusal::Trigger(_)));
    }
}
