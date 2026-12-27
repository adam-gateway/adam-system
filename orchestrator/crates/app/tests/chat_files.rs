//! The files of a chat, listed off its log and read from the stores that hold them.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use std::sync::Arc;

use orch_app::{App, AppConfig, ChatFileBy, Creation, Dispatcher, Inbound, NewThread};
use orch_core::{AgentUpdate, MessagePart, ThreadId, ThreadState, UserId};
use orch_ports::memory::{
    MemoryArtifacts, MemoryPersonFiles, MemoryStore, MemoryWakeup, ScriptedAgent, ScriptedModel,
    SeqIds,
};
use orch_ports::{FixedRegistry, PortSet, Principal, Role, SystemClock};
use support::*;
use tokio_util::sync::CancellationToken;

type Ports = PortSet<
    MemoryStore,
    MemoryWakeup,
    ScriptedAgent,
    SystemClock,
    SeqIds,
    ScriptedModel,
    FixedRegistry,
    orch_ports::RefuseAll,
    MemoryArtifacts,
    orch_ports::NoUserTools,
    MemoryPersonFiles,
>;

const MAX: u64 = 1024;

fn app_over(w: &World) -> Arc<App<Ports>> {
    let ports = PortSet {
        artifacts: MemoryArtifacts::new(),
        store: w.store.clone(),
        wakeup: w.wakeup.clone(),
        agents: w.agent.clone(),
        clock: SystemClock,
        ids: w.ids.clone(),
        model: w.model.clone(),
        auth: orch_ports::RefuseAll,
        registry: directory().fixed_registry(),
        user_tools: orch_ports::NoUserTools::off(),
        files: MemoryPersonFiles::new(),
    };
    Arc::new(App::new(ports, directory(), AppConfig::default()).expect("a valid gate"))
}

fn alice_person() -> Principal {
    Principal {
        roles: [Role::new("user")].into(),
        ..Principal::of(UserId::new("alice@example.com"))
    }
}

/// A thread whose first message carries `sent` as notes.txt and whose agent hands `made` over as made.txt.
async fn chat(w: &World, app: &Arc<App<Ports>>, n: u128, sent: &[u8], made: &[u8]) -> ThreadId {
    let id = ThreadId(uuid::Uuid::from_u128(0xb000_0000 + n));
    let who = alice_person();
    let kept = app
        .store_person_file(&who, id, Some("notes.txt"), Some("text/plain"), sent)
        .await
        .unwrap();
    w.agent.set_files(vec![AgentUpdate::File {
        name: "made".to_owned(),
        media_type: Some("text/plain".to_owned()),
        filename: Some("made.txt".to_owned()),
        bytes: made.to_vec(),
    }]);
    let new = NewThread {
        title: None,
        target: target("plain"),
        text: "files please".to_owned(),
    };
    let message = Inbound {
        parts: vec![MessagePart::File {
            sha256: kept.sha256,
            size: kept.size,
            media_type: kept.media_type,
            filename: kept.filename,
        }],
        ..Inbound::default()
    };
    let made = app.create_thread_as(&who, id, new, message).await.unwrap();
    assert!(matches!(made, Creation::Created { .. }));
    let token = CancellationToken::new();
    let running = tokio::spawn(Dispatcher::new(Arc::clone(app), fast(), "d1").run(token.clone()));
    eventually("the thread is done", || async {
        let state = app.get_thread(&alice(), id).await.unwrap().state;
        (state == ThreadState::Done).then_some(())
    })
    .await;
    token.cancel();
    running.await.unwrap();
    id
}

#[tokio::test]
async fn a_chat_lists_and_opens_what_its_person_sent_and_its_agent_made() {
    let w = World::new();
    let app = app_over(&w);
    let id = chat(&w, &app, 1, b"from alice", b"from the agent").await;
    let thread = app.thread_for_tools(id).await.unwrap().unwrap();

    let listed = app.chat_files(&thread).await.unwrap();
    assert!(!listed.truncated);
    let names: Vec<_> = listed
        .files
        .iter()
        .map(|file| (file.by, file.filename.as_deref().unwrap()))
        .collect();
    // the newest first
    assert_eq!(
        names,
        [
            (ChatFileBy::Agent, "made.txt"),
            (ChatFileBy::Person, "notes.txt")
        ]
    );
    let mut read = Vec::new();
    for file in &listed.files {
        assert_eq!(file.media_type, "text/plain");
        read.push(app.read_chat_file(&thread, file, MAX).await.unwrap());
        assert_eq!(
            app.read_chat_file(&thread, file, file.size - 1)
                .await
                .unwrap(),
            None,
            "a file over the limit is not read"
        );
    }
    assert_eq!(read[0].as_deref(), Some(b"from the agent".as_slice()));
    assert_eq!(read[1].as_deref(), Some(b"from alice".as_slice()));
}

#[tokio::test]
async fn a_file_of_another_chat_does_not_open_even_when_it_is_named() {
    let w = World::new();
    let app = app_over(&w);
    let first = chat(&w, &app, 1, b"secret of one", b"made in one").await;
    let second = chat(&w, &app, 2, b"of two", b"made in two").await;
    let first = app.thread_for_tools(first).await.unwrap().unwrap();
    let second = app.thread_for_tools(second).await.unwrap().unwrap();
    for file in app.chat_files(&first).await.unwrap().files {
        assert_eq!(app.read_chat_file(&second, &file, MAX).await.unwrap(), None);
        // nor for another owner of the same chat's id
        let mut stolen = first.clone();
        stolen.owner = UserId::new("mallory@example.com");
        if file.by == ChatFileBy::Person {
            assert_eq!(app.read_chat_file(&stolen, &file, MAX).await.unwrap(), None);
        }
    }
}
