//! A person's tasks (ADR 0151): made with a signed limit for exactly that task, changed in place, run by their clock, by their
//! person and by a signed call.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use std::sync::Arc;

use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair as _};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use jiff::{SignedDuration, Timestamp};
use orch_app::{
    AppConfig, AppError, CallRefusal, KeyPledgeSettings, NewTask, NewTrigger, RunRefusal,
    ToolServerInfo,
};
use orch_core::{
    AgentId, CallKey, EdgeKeyId, EventBody, FiringRefusal, GithubHappening, KeptKeyPledge,
    KeyPledgeRefusal, ModelPick, RunCause, RunSettings, Schedule, ScheduleRefusal, ThreadId,
    TriggerId, TriggerKind,
};
use orch_ports::memory::{MemoryKeyPayer, MemoryKeyPledges};
use orch_ports::{KeyPledges as _, Principal};
use orch_prompt_envelope::{TaskTrigger, TaskWork, task_pledge_id};
use orch_signed_call::{CallError, Incoming};
use sha2::{Digest as _, Sha256};
use support::{TestApp, World, alice, bob};

const PROMPT: &str = "Read me the news.";

struct Fixture {
    _world: World,
    app: Arc<TestApp>,
    pledges: MemoryKeyPledges,
}

fn fixture(tasks: bool) -> Fixture {
    let pledges = MemoryKeyPledges::new();
    let world = World::new();
    let settings = KeyPledgeSettings::new(pledges.clone(), MemoryKeyPayer::new());
    let app = world.app_with(AppConfig {
        key_pledges: Some(settings.with_tasks(tasks)),
        tool_servers: vec![ToolServerInfo::new("search", "Search")],
        ..AppConfig::default()
    });
    Fixture {
        _world: world,
        app,
        pledges,
    }
}

fn person() -> Principal {
    Principal::of(alice())
}

fn cron(expr: &str) -> NewTrigger {
    NewTrigger {
        id: None,
        kind: TriggerKind::cron(expr, "UTC").unwrap(),
    }
}

fn task(triggers: Vec<NewTrigger>) -> NewTask {
    NewTask {
        agent: AgentId::new("coder"),
        prompt: PROMPT.to_owned(),
        settings: RunSettings {
            one_chat: false,
            ..RunSettings::default()
        },
        triggers,
    }
}

/// The id a device signs for `task`, from what it shows its person.
fn signed_for(task: &NewTask) -> EdgeKeyId {
    let settings = &task.settings;
    let id = task_pledge_id(&TaskWork {
        agent: task.agent.as_str(),
        prompt: &task.prompt,
        model: settings.pick.model.as_ref().map_or("", |m| m.as_str()),
        effort: "",
        one_chat: settings.one_chat,
        tools: settings.tools.iter().map(String::as_str).collect(),
        triggers: task
            .triggers
            .iter()
            .map(|t| match &t.kind {
                TriggerKind::Cron { expr, zone, .. } => TaskTrigger::Cron { expr, zone },
                TriggerKind::Call { key, .. } => TaskTrigger::Call { key: key.to_text() },
                TriggerKind::Github { .. } => panic!("no App's events arrive here"),
            })
            .collect(),
    });
    EdgeKeyId::parse(&id).unwrap()
}

impl Fixture {
    async fn sign(&self, task: &NewTask) {
        let now = Timestamp::now();
        let pledge = KeptKeyPledge {
            key: signed_for(task),
            statement: "statement".to_owned(),
            device: "dev-1".to_owned(),
            revision: 1,
            monthly_limit: 5_000_000,
            currency: "EUR".to_owned(),
            ends_at: now + SignedDuration::from_hours(24 * 90),
            signed_at: now,
        };
        self.pledges.put(&alice(), &pledge, now).await.unwrap();
    }

    async fn made(&self, task: NewTask) -> Schedule {
        self.sign(&task).await;
        self.app.put_task(&person(), task, None).await.unwrap()
    }

    async fn words(&self, thread: ThreadId) -> Vec<String> {
        let events = support::events(&self.app, &alice(), thread).await;
        let text = |e: orch_core::Event| match e.body {
            EventBody::UserMessage(m) => Some(m.text),
            _ => None,
        };
        events.into_iter().filter_map(text).collect()
    }

    async fn call(
        &self,
        at: (&Schedule, &TriggerId),
        call: &Signed,
    ) -> Result<ThreadId, CallRefusal> {
        let header = |name: &str| {
            let found = call.headers.iter().find(|(n, _)| *n == name);
            found.map(|(_, value)| value.clone())
        };
        let request = Incoming {
            method: "POST",
            path: "/webhooks/tasks/x/y",
            authority: None,
            header: &header,
            body: call.body.as_bytes(),
        };
        let taken = self.app.take_call(&at.0.id, at.1, &request).await?;
        Ok(self.app.run_call(taken).await?)
    }
}

struct Signed {
    headers: Vec<(&'static str, String)>,
    body: String,
}

fn sign_call(pair: &Ed25519KeyPair, body: &str, nonce: u32) -> Signed {
    let digest = format!("sha-256=:{}:", STANDARD.encode(Sha256::digest(body)));
    let params = format!(
        r#"("@method" "@path" "content-digest");created={};nonce="{nonce}""#,
        Timestamp::now().as_second()
    );
    let base = format!(
        "\"@method\": POST\n\"@path\": /webhooks/tasks/x/y\n\"content-digest\": {digest}\n\"@signature-params\": {params}"
    );
    let signature = STANDARD.encode(pair.sign(base.as_bytes()));
    Signed {
        headers: vec![
            ("content-digest", digest),
            ("signature-input", format!("sig={params}")),
            ("signature", format!("sig=:{signature}:")),
        ],
        body: body.to_owned(),
    }
}

fn caller() -> (Ed25519KeyPair, NewTrigger) {
    let pair = Ed25519KeyPair::generate().unwrap();
    let key = CallKey::from_parts("ed25519", pair.public_key().as_ref()).unwrap();
    let trigger = NewTrigger {
        id: None,
        kind: TriggerKind::Call {
            name: Some("Build server".to_owned()),
            key,
        },
    };
    (pair, trigger)
}

fn trigger_of(task: &Schedule) -> TriggerId {
    let orch_core::Timetable::Triggers(triggers) = &task.spec.timetable else {
        panic!("a task has triggers");
    };
    triggers.as_slice()[0].id.clone()
}

#[tokio::test]
async fn off_there_are_no_tasks() {
    let f = fixture(false);
    let made = f
        .app
        .put_task(&person(), task(vec![cron("0 9 * * *")]), None)
        .await;
    let listed = f.app.list_tasks(&person()).await;
    for refused in [made.map(|_| ()), listed.map(|_| ())] {
        assert!(
            matches!(
                refused,
                Err(AppError::KeyPledge(KeyPledgeRefusal::TasksOff))
            ),
            "{refused:?}"
        );
    }
}

#[tokio::test]
async fn a_task_needs_a_limit_signed_for_exactly_it() {
    let f = fixture(true);
    let wanted = task(vec![cron("0 9 * * *")]);
    let unsigned = f.app.put_task(&person(), wanted.clone(), None).await;
    assert!(matches!(
        unsigned,
        Err(AppError::Schedule(ScheduleRefusal::StatementRequired))
    ));
    let made = f.made(wanted.clone()).await;
    // more tools than she signed for
    let more = NewTask {
        settings: RunSettings {
            tools: vec!["search".to_owned()],
            ..wanted.settings.clone()
        },
        ..wanted
    };
    let changed = f
        .app
        .put_task(&person(), more.clone(), Some(&made.id))
        .await;
    assert!(matches!(
        changed,
        Err(AppError::Schedule(ScheduleRefusal::StatementRequired))
    ));
    // the old app's list does not show what it cannot read
    assert!(
        f.app
            .list_schedules(&alice(), None)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        f.app.get_schedule(&alice(), &made.id).await,
        Err(AppError::NotFound)
    ));
    // nobody else has it
    let ben = Principal::of(bob());
    assert!(matches!(
        f.app.get_task(&ben, &made.id).await,
        Err(AppError::NotFound)
    ));

    f.sign(&more).await;
    let changed = f
        .app
        .put_task(&person(), more.clone(), Some(&made.id))
        .await;
    assert_eq!(changed.unwrap().id, made.id);
    assert_eq!(f.app.list_tasks(&person()).await.unwrap().len(), 1);
    // the limit of what it was is forgotten, that of what it is stays
    let kept = f.pledges.list(&alice()).await.unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].key, signed_for(&more));
}

#[tokio::test]
async fn each_run_is_a_chat_of_its_own_with_the_name_and_the_tools() {
    let f = fixture(true);
    let mut wanted = task(vec![cron("0 9 * * *"), cron("0 18 * * *")]);
    wanted.settings.name = Some("News".to_owned());
    wanted.settings.tools = vec!["search".to_owned()];
    let made = f.made(wanted).await;
    for _ in 0..2 {
        let (now, _) = f.app.get_task(&person(), &made.id).await.unwrap();
        assert_eq!(f.app.fire_due_schedules(now.next_due.unwrap(), 10).await, 1);
    }
    let (_, runs) = f.app.get_task(&person(), &made.id).await.unwrap();
    assert_eq!(runs.len(), 2);
    assert_ne!(runs[0].thread, runs[1].thread);
    assert!(runs.iter().all(|run| run.cause == RunCause::Cron));
    let thread = f.app.get_thread(&alice(), runs[0].thread).await.unwrap();
    assert_eq!(thread.title, "News");
    assert_eq!(thread.job.tools, ["search"]);
}

#[tokio::test]
async fn runs_that_share_a_chat_share_it_and_a_changed_tool_set_starts_another() {
    let f = fixture(true);
    let mut wanted = task(vec![cron("0 9 * * *")]);
    wanted.settings.one_chat = true;
    let made = f.made(wanted.clone()).await;
    let run = || async { f.app.run_task(&person(), &made.id).await.unwrap().unwrap() };
    let first = run().await;
    assert_eq!(run().await, first);
    assert_eq!(f.words(first).await, [PROMPT, PROMPT]);

    wanted.settings.tools = vec!["search".to_owned()];
    f.sign(&wanted).await;
    f.app
        .put_task(&person(), wanted, Some(&made.id))
        .await
        .unwrap();
    assert_ne!(run().await, first);
}

#[tokio::test]
async fn a_run_now_keeps_the_times_and_needs_the_limit() {
    let f = fixture(true);
    let wanted = task(vec![cron("0 9 * * *")]);
    let made = f.made(wanted.clone()).await;
    f.app.run_task(&person(), &made.id).await.unwrap().unwrap();
    let (after, runs) = f.app.get_task(&person(), &made.id).await.unwrap();
    assert_eq!(after.next_due, made.next_due);
    assert_eq!(runs[0].cause, RunCause::Person);

    f.pledges
        .remove(&alice(), &signed_for(&wanted))
        .await
        .unwrap();
    let held = f.app.run_task(&person(), &made.id).await.unwrap();
    assert!(matches!(
        held,
        Err(RunRefusal::Held(FiringRefusal::Unsigned))
    ));
}

#[tokio::test]
async fn a_signed_call_starts_one_run_with_what_it_sent_as_data() {
    let f = fixture(true);
    let (pair, trigger) = caller();
    let made = f.made(task(vec![trigger])).await;
    assert_eq!(made.next_due, None);
    let id = trigger_of(&made);
    let at = (&made, &id);

    let call = sign_call(&pair, r#"{"build":"red"}"#, 1);
    let thread = f.call(at, &call).await.unwrap();
    let words = f.words(thread).await;
    assert!(words[0].starts_with(PROMPT), "{words:?}");
    assert!(
        words[0].contains("```untrusted\n{\"build\":\"red\"}\n```"),
        "{words:?}"
    );
    let chat = f.app.get_thread(&alice(), thread).await.unwrap();
    assert!(chat.has_outside_words());
    let (_, runs) = f.app.get_task(&person(), &made.id).await.unwrap();
    assert_eq!(runs[0].cause, RunCause::Call);
    assert_eq!(runs[0].label.as_deref(), Some("Build server"));

    assert!(matches!(
        f.call(at, &call).await,
        Err(CallRefusal::Repeated)
    ));
    let (stranger, _) = caller();
    let forged = f.call(at, &sign_call(&stranger, "{}", 2)).await;
    assert!(matches!(
        forged,
        Err(CallRefusal::Signature(CallError::Mismatch))
    ));
    let elsewhere = TriggerId::from_entropy([9; 16]);
    let lost = f
        .call((&made, &elsewhere), &sign_call(&pair, "{}", 3))
        .await;
    assert!(matches!(lost, Err(CallRefusal::NotFound)));
    let (_, runs) = f.app.get_task(&person(), &made.id).await.unwrap();
    assert_eq!(runs.len(), 1);
}

#[tokio::test]
async fn a_model_the_agent_does_not_offer_is_refused_when_it_runs() {
    let f = fixture(true);
    let mut wanted = task(vec![cron("0 9 * * *")]);
    wanted.settings.pick = ModelPick::model("nowhere").unwrap();
    let made = f.made(wanted).await;
    let refused = f.app.run_task(&person(), &made.id).await.unwrap();
    assert!(
        matches!(refused, Err(RunRefusal::Refused(_))),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_task_cannot_wait_for_github_where_no_event_arrives() {
    let f = fixture(true);
    let push = NewTrigger {
        id: None,
        kind: TriggerKind::github("acme/shop", GithubHappening::Push).unwrap(),
    };
    let refused = f.app.put_task(&person(), task(vec![push]), None).await;
    assert!(
        matches!(refused, Err(AppError::Schedule(ScheduleRefusal::GithubOff))),
        "{refused:?}"
    );
}
