//! `POST /webhooks/tasks/{task}/{trigger}` over real HTTP: a call signed with the uploaded key pair starts one run, and every
//! other call is refused with its own code and starts nothing.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair as _};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use orch_app::{
    AgentDirectory, AgentEntry, AppConfig, KeyPledgeSettings, MAX_CALL_BYTES, NewTask, NewTrigger,
    limit_key_of,
};
use orch_core::{
    AgentId, CallKey, EdgeKeyId, KeptKeyPledge, RunSettings, Schedule, ScheduleSpec, Timetable,
    Trigger, TriggerId, TriggerKind, Triggers, UserId,
};
use orch_ports::memory::{MemoryKeyPayer, MemoryKeyPledges};
use orch_ports::{AgentEndpoint, KeyPledges as _, Principal};
use orch_surface_webhook::tasks;
use reqwest::StatusCode;
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use support::{NOW, Rig};

struct Called {
    rig: Rig,
    pair: Ed25519KeyPair,
    who: Principal,
    task: Schedule,
    path: String,
}

async fn called() -> Called {
    let pledges = MemoryKeyPledges::new();
    let settings = KeyPledgeSettings::new(pledges.clone(), MemoryKeyPayer::new());
    let config = AppConfig {
        key_pledges: Some(settings.with_tasks(true)),
        ..AppConfig::default()
    };
    let directory = AgentDirectory::new(vec![AgentEntry {
        endpoint: AgentEndpoint::a2a(
            AgentId::new("chat"),
            "https://chat.example.com/.well-known/agent-card.json",
            None,
        ),
        name: "Chat".to_owned(),
    }]);
    let rig = Rig::start_with(directory, config, tasks::routes).await;

    let pair = Ed25519KeyPair::generate().unwrap();
    let kind = TriggerKind::Call {
        name: None,
        key: CallKey::from_parts("ed25519", pair.public_key().as_ref()).unwrap(),
    };
    let trigger = TriggerId::from_entropy([1; 16]);
    let who = Principal::of(UserId::new("alice@example.com"));
    let task = NewTask {
        agent: AgentId::new("chat"),
        prompt: "Look at the build.".to_owned(),
        settings: RunSettings::default(),
        triggers: vec![NewTrigger {
            id: Some(trigger.clone()),
            kind: kind.clone(),
        }],
    };
    let spec = ScheduleSpec {
        agent: task.agent.clone(),
        prompt: task.prompt.clone(),
        timetable: Timetable::Triggers(
            Triggers::new(vec![Trigger {
                id: trigger.clone(),
                kind,
            }])
            .unwrap(),
        ),
        settings: task.settings.clone(),
    };
    let now = rig.now();
    let pledge = KeptKeyPledge {
        key: EdgeKeyId::parse(&limit_key_of(&spec).unwrap()).unwrap(),
        statement: "statement".to_owned(),
        device: "dev-1".to_owned(),
        revision: 1,
        monthly_limit: 5_000_000,
        currency: "EUR".to_owned(),
        ends_at: now + jiff::SignedDuration::from_hours(24),
        signed_at: now,
    };
    pledges.put(&who.user, &pledge, now).await.unwrap();
    let task = rig.app.put_task(&who, task, None).await.unwrap();
    let path = format!("/webhooks/tasks/{}/{trigger}", task.id);
    Called {
        rig,
        pair,
        who,
        task,
        path,
    }
}

impl Called {
    fn signed(&self, body: &str, created: i64) -> reqwest::RequestBuilder {
        let digest = format!("sha-256=:{}:", STANDARD.encode(Sha256::digest(body)));
        let params = format!(
            r#"("@method" "@path" "@authority" "content-digest" "content-type");created={created}"#
        );
        let base = format!(
            "\"@method\": POST\n\"@path\": {}\n\"@authority\": {}\n\"content-digest\": {digest}\n\"content-type\": application/json\n\"@signature-params\": {params}",
            self.path,
            self.rig.base.trim_start_matches("http://"),
        );
        let signature = STANDARD.encode(self.pair.sign(base.as_bytes()));
        self.rig
            .client
            .post(format!("{}{}", self.rig.base, self.path))
            .header("Content-Type", "application/json")
            .header("Content-Digest", digest)
            .header("Signature-Input", format!("sig={params}"))
            .header("Signature", format!("sig=:{signature}:"))
            .body(body.to_owned())
    }

    async fn runs(&self) -> usize {
        let (_, runs) = self
            .rig
            .app
            .get_task(&self.who, &self.task.id)
            .await
            .unwrap();
        runs.len()
    }
}

async fn code(response: reqwest::Response) -> (StatusCode, String) {
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    let code = body["code"].as_str().unwrap_or_default().to_owned();
    (status, code)
}

#[tokio::test]
async fn a_signed_call_is_accepted_with_its_chat_and_only_once() {
    let c = called().await;
    let answer = c.signed(r#"{"build":"red"}"#, NOW).send().await.unwrap();
    assert_eq!(answer.status(), StatusCode::ACCEPTED);
    let body: Value = answer.json().await.unwrap();
    assert!(body["threadId"].as_str().is_some(), "{body}");
    let again = c.signed(r#"{"build":"red"}"#, NOW).send().await.unwrap();
    assert_eq!(
        code(again).await,
        (StatusCode::CONFLICT, "call_repeated".to_owned())
    );
    assert_eq!(c.runs().await, 1);
}

#[tokio::test]
async fn what_is_not_signed_now_for_this_body_starts_nothing() {
    let c = called().await;
    let url = format!("{}{}", c.rig.base, c.path);
    let bare = c.rig.client.post(&url).body("{}").send().await.unwrap();
    let with_a_key = c
        .rig
        .client
        .post(&url)
        .header("Authorization", "Bearer key")
        .header("X-Auth-Request-Email", "alice@example.com");
    let with_a_key = with_a_key.body("{}").send().await.unwrap();
    let old = c.signed("{}", NOW - 301).send().await.unwrap();
    let changed = c.signed("{}", NOW).body("{ }").send().await.unwrap();
    for refused in [bare, with_a_key, old, changed] {
        assert_eq!(
            code(refused).await,
            (StatusCode::UNAUTHORIZED, "bad_signature".to_owned())
        );
    }
    let lost = c.rig.client.post(format!("{url}x")).send().await.unwrap();
    assert_eq!(lost.status(), StatusCode::NOT_FOUND);
    let large = c.signed(&"x".repeat(MAX_CALL_BYTES + 1), NOW);
    assert_eq!(
        large.send().await.unwrap().status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(c.runs().await, 0);
}
