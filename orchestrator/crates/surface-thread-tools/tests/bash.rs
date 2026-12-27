//! `bash` (ADR 0143): the agent of a chat runs a quick command over the chat's files, each call is a step, and what it
//! makes is a file of the chat. Over the real endpoint on a real port, with a runner that answers from a script.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use std::sync::Arc;

use orch_app::{AppConfig, AskCall, Inbound, NewThread};
use orch_commands::testkit::FakeRunner;
use orch_commands::{Done, LeftOut, LeftOutWhy, RunError, Stopped, WorkFile};
use orch_core::{
    AgentId, AgentTarget, Caller, EventBody, MessagePart, SandboxDeclaration, StepPhase, StepState,
    ThreadId, ThreadState, UserId,
};
use orch_ports::{Principal, Role};
use orch_surface_thread_tools::BashTools;
use serde_json::json;
use support::*;

async fn start() -> (Harness, FakeRunner) {
    let runner = FakeRunner::new();
    let given: Arc<FakeRunner> = Arc::new(runner.clone());
    let h = Harness::start_full(keys(), AppConfig::default(), |app, config| {
        config.with_provider(BashTools::new(app.clone(), given))
    })
    .await;
    (h, runner)
}

async fn client_for(h: &Harness, thread: ThreadId) -> Client {
    connect(&h.url(thread), &token(&keys(), &claims(thread, "plain"))).await
}

/// A chat of Alice's at work whose message carries `files`.
async fn chat_with(h: &Harness, files: &[(&str, &[u8])]) -> ThreadId {
    let id = ThreadId(uuid::Uuid::new_v4());
    let alice = Principal {
        roles: [Role::new("user")].into(),
        ..Principal::of(UserId::new(ALICE))
    };
    let mut parts = Vec::new();
    for (name, bytes) in files {
        let kept = h
            .app
            .store_person_file(&alice, id, Some(name), None, bytes)
            .await
            .unwrap();
        parts.push(MessagePart::File {
            sha256: kept.sha256,
            size: kept.size,
            media_type: kept.media_type,
            filename: kept.filename,
        });
    }
    let new = NewThread {
        title: None,
        target: AgentTarget {
            agent_id: AgentId::new("plain"),
            release: None,
        },
        text: "slow work".to_owned(),
    };
    let message = Inbound {
        parts,
        ..Inbound::default()
    };
    h.app
        .create_thread_as(&alice, id, new, message)
        .await
        .unwrap();
    h.wait_state(id, ThreadState::Working).await;
    id
}

fn made(name: &str, data: &[u8]) -> WorkFile {
    WorkFile {
        name: name.to_owned(),
        data: data.to_vec(),
    }
}

/// The ended steps: label, icon, state and output.
async fn ended(h: &Harness, thread: ThreadId) -> Vec<(String, Option<String>, StepState, String)> {
    h.events(thread)
        .await
        .into_iter()
        .filter_map(|event| match event.body {
            EventBody::AgentStep(step) if step.phase == StepPhase::End => Some((
                step.label,
                step.icon,
                step.state,
                step.output.map(|o| o.text).unwrap_or_default(),
            )),
            _ => None,
        })
        .collect()
}

async fn artifacts(h: &Harness, thread: ThreadId) -> Vec<(String, String)> {
    h.events(thread)
        .await
        .into_iter()
        .filter_map(|event| match event.body {
            EventBody::Artifact(a) => Some((a.name, a.mime_type.unwrap())),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn the_files_of_the_chat_go_in_and_what_the_command_makes_comes_back() {
    let (h, runner) = start().await;
    let thread = chat_with(&h, &[("sales.csv", b"a,1\n")]).await;
    let client = client_for(&h, thread).await;
    assert!(tool_names(&client).await.contains(&"bash".to_owned()));

    runner.answer(Ok(Done {
        stdout: "1 sales.csv\n".into(),
        files: vec![made("out.zip", b"PK"), made("sales.csv", b"a,2\n")],
        left_out: vec![LeftOut {
            name: "d".into(),
            why: LeftOutWhy::Folder,
        }],
        ..Done::default()
    }));
    let first = call(&client, "bash", json!({"command": "wc -l sales.csv"})).await;
    assert!(!first.is_error, "{first:?}");
    assert!(first.text.contains("1 sales.csv"));
    assert!(
        first
            .text
            .contains("write no link or path] out.zip, sales.csv")
    );
    assert!(first.text.contains("d: it is a folder"));
    assert_eq!(runner.jobs()[0].command, "wc -l sales.csv");
    assert_eq!(runner.jobs()[0].files, [made("sales.csv", b"a,1\n")]);
    assert_eq!(
        artifacts(&h, thread).await,
        [
            ("out.zip".to_owned(), "application/zip".to_owned()),
            ("sales.csv".to_owned(), "text/csv".to_owned())
        ]
    );
    let steps = ended(&h, thread).await;
    assert_eq!(steps[0].0, "Quick command");
    assert_eq!(steps[0].1.as_deref(), Some("execute"));
    assert_eq!(steps[0].2, StepState::Completed);
    // the person reads the same, without the word to the model
    assert_eq!(
        steps[0].3,
        "1 sales.csv\n[new files] out.zip, sales.csv\n\
         [not handed to the person] d: it is a folder; zip it, or put it in /tmp"
    );

    // the next command starts from the files as they are now
    call(&client, "bash", json!({"command": "ls"})).await;
    let mut files = runner.jobs()[1].files.clone();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(files, [made("out.zip", b"PK"), made("sales.csv", b"a,2\n")]);
}

#[tokio::test]
async fn a_command_that_fails_is_an_answer_and_a_failed_step() {
    let (h, runner) = start().await;
    let thread = h.working_thread("plain").await;
    let client = client_for(&h, thread).await;
    runner.answer(Ok(Done {
        exit_code: 1,
        stderr: "no such file\n".into(),
        ..Done::default()
    }));
    let failed = call(&client, "bash", json!({"command": "cat x"})).await;
    assert!(!failed.is_error);
    assert!(failed.text.contains("no such file") && failed.text.contains("[exit code] 1"));
    runner.answer(Ok(Done::stopped(Stopped::Time)));
    let slow = call(&client, "bash", json!({"command": "sleep 99"})).await;
    assert!(slow.text.contains("took too long"));
    runner.answer(Err(RunError::Unreachable));
    let down = call(&client, "bash", json!({"command": "ls"})).await;
    assert!(down.is_error && down.text.starts_with("unavailable"));
    runner.answer(Err(RunError::Busy));
    let busy = call(&client, "bash", json!({"command": "ls"})).await;
    assert!(busy.is_error && busy.text.starts_with("busy"));
    let states: Vec<_> = ended(&h, thread).await.iter().map(|s| s.2).collect();
    assert_eq!(states, [StepState::Failed; 4]);

    let bad = call(&client, "bash", json!({"command": ""})).await;
    assert!(bad.is_error);
    assert_eq!(
        runner.jobs().len(),
        4,
        "a call with no command runs nothing"
    );
}

#[tokio::test]
async fn an_agent_with_a_computer_of_its_own_an_asked_one_and_a_finished_turn_get_none() {
    let (h, runner) = start().await;
    let thread = h.working_thread("plain").await;
    let client = client_for(&h, thread).await;
    let offered = async || tool_names(&client).await.contains(&"bash".to_owned());
    assert!(offered().await, "a card that says nothing of a sandbox");
    h.agent.set_sandbox("plain", Some(SandboxDeclaration::None));
    assert!(offered().await);
    h.agent
        .set_sandbox("plain", Some(SandboxDeclaration::Local));
    assert!(!offered().await);
    h.agent.set_sandbox("plain", None);

    let asking = h.asking_thread("plain", "slow", &["coder"]).await;
    h.app
        .ask(AskCall {
            thread: asking,
            job: 1,
            caller: Caller::Main,
            asker: AgentId::new("plain"),
            agent: AgentId::new("coder"),
            text: "slow work".to_owned(),
            call_id: Some("c1".to_owned()),
            parent_step: None,
            timeout: None,
        })
        .await
        .unwrap();
    let asked = connect(&h.url(asking), &ask_token(asking, 1, "coder", 1)).await;
    assert!(!tool_names(&asked).await.contains(&"bash".to_owned()));
    let refused = call(&asked, "bash", json!({"command": "ls"})).await;
    assert!(refused.text.starts_with("not_main_caller"), "{refused:?}");

    h.app.cancel(&UserId::new(ALICE), thread).await.unwrap();
    h.wait_state(thread, ThreadState::Cancelled).await;
    let late = call(&client, "bash", json!({"command": "ls"})).await;
    assert!(late.is_error);
    assert!(runner.jobs().is_empty());
}

#[tokio::test]
async fn another_chats_files_are_not_there() {
    let (h, runner) = start().await;
    chat_with(&h, &[("secret.txt", b"of the first chat")]).await;
    let second = chat_with(&h, &[("mine.txt", b"of the second")]).await;
    let client = client_for(&h, second).await;
    call(&client, "bash", json!({"command": "ls"})).await;
    assert_eq!(runner.jobs()[0].files, [made("mine.txt", b"of the second")]);
}
