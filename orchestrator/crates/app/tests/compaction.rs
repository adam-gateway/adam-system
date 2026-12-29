//! When a chat is summarised (ADR 0153): what its person set reaches the next send, and no event.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use orch_app::{Creation, Inbound, NewThread};
use orch_core::{CompactionHint, CompactionPoint, ModelId, ThreadId, ThreadState};
use orch_ports::ThreadStore;
use orch_ports::memory::Call;
use support::*;

async fn start(w: &World) -> ThreadId {
    let thread = ThreadId(uuid::Uuid::now_v7());
    let new = NewThread {
        title: None,
        target: target("plain"),
        text: "hi".to_owned(),
    };
    match w
        .app()
        .create_thread_as(&alice(), thread, new, Inbound::default())
        .await
        .unwrap()
    {
        Creation::Created { .. } => thread,
        Creation::Exists => panic!("a fresh id"),
    }
}

fn told(w: &World) -> Vec<Option<CompactionHint>> {
    w.agent
        .sends()
        .into_iter()
        .filter_map(|call| match call {
            Call::Send(call) => Some(call.compaction),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn the_send_says_the_chats_point_or_that_it_has_none() {
    for (set, hint) in [
        (None, CompactionHint::AgentDefault),
        (
            Some(CompactionPoint::Late),
            CompactionHint::At(CompactionPoint::Late),
        ),
    ] {
        let w = World::new();
        let thread = start(&w).await;
        w.app()
            .set_thread_compaction(&alice(), thread, set)
            .await
            .unwrap();
        let run = spawn_dispatcher(&w.app(), fast(), "d1");
        wait_state(&w.app(), &alice(), thread, ThreadState::Done).await;
        run.shutdown().await;
        assert_eq!(told(&w), [Some(hint)]);
        // it is a setting of the row: no event holds it
        let export = w.app().export_thread(&alice(), thread).await.unwrap();
        let events = serde_json::to_string(&export.events).unwrap();
        assert!(!events.contains("compaction"), "{events}");
    }
}

#[tokio::test]
async fn it_is_its_owners_and_stands_beside_the_pick() {
    let w = World::new();
    let thread = start(&w).await;
    let app = w.app();
    let early = Some(CompactionPoint::Early);
    app.set_thread_compaction(&alice(), thread, early)
        .await
        .unwrap();
    assert!(
        app.set_thread_compaction(&bob(), thread, None)
            .await
            .is_err()
    );
    // clearing the model leaves it
    app.set_thread_pick(&alice(), thread, Some(None::<ModelId>), Some(None))
        .await
        .unwrap();
    assert_eq!(
        w.store.thread_defaults(thread).await.unwrap().compaction,
        early
    );
    app.set_thread_compaction(&alice(), thread, None)
        .await
        .unwrap();
    assert!(w.store.thread_defaults(thread).await.unwrap().is_empty());
}
