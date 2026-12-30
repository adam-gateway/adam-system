//! What a person is told while their message waits for a cloud agent that starts, and the wake before the message
//! (ADR 0155).
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::stream::BoxStream;
use orch_app::{
    AgentDirectory, AgentEntry, AppConfig, AppError, CloudAgentRefusal, CloudAgentService,
    CloudAgentSettings, StartTeller, StartTelling,
};
use orch_core::{
    CloudAgentId, CloudAgentOffer, LiveKind, LiveText, StartNotice, StartPhase, ThreadState,
};
use orch_ports::memory::{
    Call, FixedTier, MemoryAgentStarts, MemoryCloudAgentStore, MemoryCloudAgents,
};
use orch_ports::testkit::cloud_agents::id;
use orch_ports::{AgentEndpoint, Principal, Wakeup};
use support::*;

const QUICK: StartTelling = StartTelling {
    after: Duration::from_millis(30),
    every: Duration::from_millis(20),
};

fn kombi() -> CloudAgentId {
    id(1, "aaaaaa")
}

struct Rig {
    world: World,
    starts: MemoryAgentStarts,
    app: Arc<TestApp>,
    live: BoxStream<'static, LiveText>,
}

fn rig() -> Rig {
    let world = World::new();
    let starts = MemoryAgentStarts::new();
    let entry = |id: &str| AgentEntry {
        endpoint: AgentEndpoint::a2a(
            orch_core::AgentId::new(id),
            format!("https://{id}.example.com/.well-known/agent-card.json"),
            None,
        ),
        name: id.to_owned(),
    };
    let directory = AgentDirectory::new(vec![entry(kombi().as_str()), entry("plain")]);
    let cfg = AppConfig {
        stream_poll: Duration::from_millis(100),
        start_teller: Some(StartTeller::new(starts.clone(), QUICK)),
        cloud_agents: Some(CloudAgentService::new(
            MemoryCloudAgentStore::new(),
            MemoryCloudAgents::new(),
            FixedTier(None),
            CloudAgentSettings::new(CloudAgentOffer::default(), None),
        )),
        ..AppConfig::default()
    };
    let app = world.app_with_directory(cfg, directory);
    let live = world.wakeup.subscribe_live();
    Rig {
        world,
        starts,
        app,
        live,
    }
}

/// The next notice of a start.
async fn next(live: &mut BoxStream<'static, LiveText>) -> (LiveText, StartNotice) {
    let piece = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let piece = live.next().await.unwrap();
            if piece.chunk.kind == LiveKind::Start {
                return piece;
            }
        }
    })
    .await
    .expect("nothing was told");
    let notice = StartNotice::from_text(&piece.chunk.text).unwrap();
    (piece, notice)
}

#[tokio::test]
async fn a_person_who_waits_for_a_sleeping_agent_is_told_each_phase_and_nothing_after() {
    let mut r = rig();
    r.starts.set(&kombi(), Some(StartPhase::Waking));
    r.world.agent.hold_next_send(kombi().as_str());
    let run = spawn_dispatcher(&r.app, fast(), "d1");
    let t = create(&r.app, &alice(), kombi().as_str(), "echo hello").await;

    let (first, notice) = next(&mut r.live).await;
    assert_eq!(first.thread, t.id);
    assert_eq!(first.agent.as_str(), kombi().as_str());
    assert_eq!(notice.phase, StartPhase::Waking);
    let mut waited = notice.waited_ms;
    for phase in [StartPhase::Machine, StartPhase::Agent] {
        r.starts.set(&kombi(), Some(phase));
        loop {
            let (piece, notice) = next(&mut r.live).await;
            assert_eq!(piece.chunk.message_id, first.chunk.message_id, "one wait");
            assert!(notice.waited_ms >= waited, "the wait only grows");
            waited = notice.waited_ms;
            if notice.phase == phase {
                break;
            }
        }
    }

    r.starts.set(&kombi(), None);
    r.world.agent.release_send();
    wait_state(&r.app, &alice(), t.id, ThreadState::Done).await;
    let reads = r.starts.reads();
    tokio::time::sleep(QUICK.every * 4).await;
    assert_eq!(
        r.starts.reads(),
        reads,
        "it stops looking when the message is taken"
    );
    // Nothing of it is in the log.
    let log = format!("{:?}", events(&r.app, &alice(), t.id).await);
    assert!(!log.contains("start-"), "{log}");
    run.shutdown().await;
}

#[tokio::test]
async fn an_agent_that_is_awake_and_slow_and_a_platform_that_is_down_tell_nothing_and_the_message_arrives()
 {
    for down in [false, true] {
        let mut r = rig();
        r.starts.set_unavailable(down);
        r.world.agent.hold_next_send(kombi().as_str());
        let run = spawn_dispatcher(&r.app, fast(), "d1");
        let t = create(&r.app, &alice(), kombi().as_str(), "echo hello").await;
        tokio::time::timeout(Duration::from_secs(5), async {
            while r.starts.reads() < 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        r.world.agent.release_send();
        wait_state(&r.app, &alice(), t.id, ThreadState::Done).await;
        run.shutdown().await;
        while let Ok(Some(piece)) =
            tokio::time::timeout(Duration::from_millis(20), r.live.next()).await
        {
            assert_ne!(piece.chunk.kind, LiveKind::Start);
        }
    }
}

#[tokio::test]
async fn the_start_of_an_agent_that_is_no_cloud_agent_is_not_read() {
    let r = rig();
    r.world.agent.hold_next_send("plain");
    let run = spawn_dispatcher(&r.app, fast(), "d1");
    let t = create(&r.app, &alice(), "plain", "echo hello").await;
    tokio::time::sleep(QUICK.after * 4).await;
    assert_eq!(r.starts.reads(), 0);
    r.world.agent.release_send();
    wait_state(&r.app, &alice(), t.id, ThreadState::Done).await;
    run.shutdown().await;
}

#[tokio::test]
async fn a_wake_asks_the_agent_for_a_task_nobody_made_and_sends_it_no_message() {
    let r = rig();
    let who = Principal::of(alice());
    r.app
        .wake_cloud_agent(&who, kombi().as_str())
        .await
        .unwrap();
    let calls = r.world.agent.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(
        matches!(&calls[0], Call::GetTask { task_id, .. } if task_id.starts_with("wake-")),
        "{calls:?}"
    );
    assert!(r.world.agent.sends().is_empty());
}

#[tokio::test]
async fn an_agent_the_person_may_not_write_to_and_one_that_is_no_cloud_agent_are_not_found() {
    let r = rig();
    let who = Principal::of(alice());
    for other in [id(2, "bbbbbb").as_str(), "plain", "", "no such"] {
        let refused = r.app.wake_cloud_agent(&who, other).await.unwrap_err();
        assert!(
            matches!(refused, AppError::CloudAgent(CloudAgentRefusal::NotFound)),
            "{other:?}: {refused:?}"
        );
    }
    assert!(r.world.agent.calls().is_empty());
}
