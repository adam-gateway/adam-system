//! A schedule that pays with what its person signed (ADR 0145): with `keyPledges.schedules` on, none is made without a
//! statement for that very schedule, each firing carries it, one that has ended holds the schedule until the person signs
//! again, and a deleted schedule takes its statement along. Off, nothing changes.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use std::sync::Arc;

use jiff::{SignedDuration, Timestamp};
use orch_app::{AppConfig, AppError, KeyPledgeSettings, NewSchedule, TimetableInput};
use orch_core::{
    AgentId, EdgeKeyId, FiringRefusal, KeptKeyPledge, Schedule, ScheduleRefusal, ScheduleSource,
    ScheduleState, SignedPrompt, StoppedReason,
};
use orch_ports::memory::{Call, MemoryKeyPayer, MemoryKeyPledges};
use orch_ports::{KeyPayerError, KeyPledges as _};
use orch_prompt_envelope::{Binding, Received, When, schedule_pledge_id};
use serde_json::json;
use support::{TestApp, World, alice, bob, eventually, fast, spawn_dispatcher};

const PROMPT: &str = "news";
const CRON: &str = "0 9 * * *";

struct Fixture {
    world: World,
    app: Arc<TestApp>,
    pledges: MemoryKeyPledges,
    payer: MemoryKeyPayer,
}

fn fixture(schedules: bool) -> Fixture {
    let pledges = MemoryKeyPledges::new();
    let world = World::new();
    let payer = MemoryKeyPayer::new();
    let settings = KeyPledgeSettings::new(pledges.clone(), payer.clone());
    let app = world.app_with(AppConfig {
        key_pledges: Some(settings.with_schedules(schedules)),
        ..AppConfig::default()
    });
    Fixture {
        world,
        app,
        pledges,
        payer,
    }
}

fn daily(prompt: &str) -> NewSchedule {
    NewSchedule {
        agent: AgentId::new("coder"),
        prompt: prompt.to_owned(),
        timetable: TimetableInput::Cron {
            expr: CRON.to_owned(),
            zone: "UTC".to_owned(),
        },
        source: None,
    }
}

fn key(when: When<'_>) -> EdgeKeyId {
    EdgeKeyId::parse(&schedule_pledge_id("coder", PROMPT, when)).unwrap()
}

fn daily_key() -> EdgeKeyId {
    key(When::Cron {
        expr: CRON,
        zone: "UTC",
    })
}

fn hours(n: i64) -> SignedDuration {
    SignedDuration::from_hours(n)
}

impl Fixture {
    async fn sign(&self, key: &EdgeKeyId, revision: u64, ends_at: Timestamp) -> String {
        let pledge = KeptKeyPledge {
            key: key.clone(),
            statement: format!("statement {revision}"),
            device: "dev-1".to_owned(),
            revision,
            monthly_limit: 5_000_000,
            currency: "EUR".to_owned(),
            ends_at,
            signed_at: Timestamp::now(),
        };
        self.pledges
            .put(&alice(), &pledge, Timestamp::now())
            .await
            .unwrap();
        pledge.statement
    }

    async fn read(&self, s: &Schedule) -> Schedule {
        self.app.get_schedule(&alice(), &s.id).await.unwrap()
    }

    /// What signed each prompt the agent was sent, once there are `count`.
    async fn sent(&self, count: usize) -> Vec<Option<SignedPrompt>> {
        eventually("the agent has its messages", || async {
            let sent: Vec<_> = self
                .world
                .agent
                .sends()
                .into_iter()
                .filter_map(|call| match call {
                    Call::Send(call) => Some(call.signed_prompt),
                    _ => None,
                })
                .collect();
            (sent.len() >= count).then_some(sent)
        })
        .await
    }
}

fn refused(made: Result<Schedule, AppError>) -> ScheduleRefusal {
    match made {
        Err(AppError::Schedule(refusal)) => refusal,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_schedule_needs_a_statement_for_that_very_schedule() {
    let f = fixture(true);
    let made = f.app.create_schedule(&alice(), daily(PROMPT)).await;
    assert_eq!(refused(made), ScheduleRefusal::StatementRequired);

    f.sign(&daily_key(), 1, Timestamp::now() + hours(24 * 90))
        .await;
    // for another prompt, or another person, she signed nothing
    let other = f.app.create_schedule(&alice(), daily("other")).await;
    assert_eq!(refused(other), ScheduleRefusal::StatementRequired);
    let bens = f.app.create_schedule(&bob(), daily(PROMPT)).await;
    assert_eq!(refused(bens), ScheduleRefusal::StatementRequired);
    // the agent's own clock would fire without one
    let at_agent = NewSchedule {
        source: Some(ScheduleSource::Agent),
        ..daily(PROMPT)
    };
    let at_agent = f.app.create_schedule(&alice(), at_agent).await;
    assert_eq!(refused(at_agent), ScheduleRefusal::AgentSchedulesUnsigned);

    let made = f
        .app
        .create_schedule(&alice(), daily(PROMPT))
        .await
        .unwrap();
    assert_eq!(made.source, ScheduleSource::Orchestrator);
}

#[tokio::test]
async fn each_firing_carries_the_statement_bound_to_its_own_message() {
    let f = fixture(true);
    let running = spawn_dispatcher(&f.app, fast(), "d1");
    let statement = f
        .sign(&daily_key(), 1, Timestamp::now() + hours(24 * 90))
        .await;
    let s = f
        .app
        .create_schedule(&alice(), daily(PROMPT))
        .await
        .unwrap();

    // the first makes the thread, the second finds it
    let mut bindings = Vec::new();
    for count in 1..=2 {
        let due = f.read(&s).await.next_due.unwrap();
        assert_eq!(f.app.fire_due_schedules(due, 10).await, 1);
        let sent = f.sent(count).await;
        let id = f.read(&s).await.thread.expect("the firing has a thread");
        let thread = id.to_string();
        let signed = sent
            .last()
            .unwrap()
            .clone()
            .expect("the firing carried what she signed");
        assert_eq!(signed.envelope.as_str(), statement);
        assert_eq!(signed.content, Some(json!(PROMPT)));
        let logged = support::events(&f.app, &alice(), id).await;
        let message = logged.iter().rev().find_map(|e| match &e.body {
            orch_core::EventBody::UserMessage(m) => m.message_id.clone(),
            _ => None,
        });
        let expected = Binding::of(&Received {
            thread: &thread,
            agent: "coder",
            msg: &message.expect("the message has the id the binding names"),
            content: &json!(PROMPT),
            forwarded_props: None,
            account: None,
        });
        let binding = signed.binding.unwrap();
        assert_eq!(binding.as_str(), expected.to_b64u());
        bindings.push(binding);
        support::wait_state(&f.app, &alice(), id, orch_core::ThreadState::Done).await;
    }
    assert_ne!(bindings[0], bindings[1]);
    running.shutdown().await;
}

#[tokio::test]
async fn a_statement_that_ended_holds_the_schedule_until_the_person_signs_again() {
    let f = fixture(true);
    f.sign(&daily_key(), 1, Timestamp::now() + hours(1)).await;
    let s = f
        .app
        .create_schedule(&alice(), daily(PROMPT))
        .await
        .unwrap();
    let due = s.next_due.unwrap() + hours(48);

    assert_eq!(f.app.fire_due_schedules(due, 10).await, 0);
    assert_eq!(f.app.fire_due_schedules(due, 10).await, 0);
    let held = f.read(&s).await;
    assert_eq!(held.state, ScheduleState::Active);
    assert_eq!(held.next_due, s.next_due, "nothing was claimed");
    assert_eq!(held.thread, None);
    assert_eq!(held.last_refusal.unwrap().reason, FiringRefusal::Unsigned);
    let stats = f.app.schedule_stats();
    assert_eq!(stats.held[FiringRefusal::Unsigned.index()].1, 1);

    // she signs again: it fires once, late, and says nothing of it any more
    f.sign(&daily_key(), 2, due + hours(24 * 80)).await;
    assert_eq!(f.app.fire_due_schedules(due, 10).await, 1);
    assert_eq!(f.app.fire_due_schedules(due, 10).await, 0);
    assert_eq!(f.read(&s).await.last_refusal, None);
}

/// The person removed the device that signed: whoever counts takes the statement no more, long before its end.
#[tokio::test]
async fn a_statement_ended_before_its_time_holds_the_schedule_and_is_forgotten() {
    let f = fixture(true);
    f.sign(&daily_key(), 1, Timestamp::now() + hours(24 * 90))
        .await;
    let s = f
        .app
        .create_schedule(&alice(), daily(PROMPT))
        .await
        .unwrap();
    let due = s.next_due.unwrap();
    f.payer.fail_with(Some(KeyPayerError::Refused));

    assert_eq!(f.app.fire_due_schedules(due, 10).await, 0);
    let held = f.read(&s).await;
    assert_eq!((held.next_due, held.thread), (s.next_due, None));
    assert_eq!(held.last_refusal.unwrap().reason, FiringRefusal::Unsigned);
    let kept = f.pledges.find(&alice(), &daily_key()).await.unwrap();
    assert!(
        kept.is_none(),
        "her list of limits shows that one is needed"
    );

    f.payer.fail_with(None);
    assert_eq!(f.app.fire_due_schedules(due, 10).await, 0);
    f.sign(&daily_key(), 2, due + hours(24 * 80)).await;
    assert_eq!(f.app.fire_due_schedules(due, 10).await, 1);
}

/// A payer that does not answer, or is too old to be asked, ends nothing: the run's own calls meet the same check.
#[tokio::test]
async fn a_payer_that_does_not_say_keeps_no_schedule_from_firing() {
    let f = fixture(true);
    f.sign(&daily_key(), 1, Timestamp::now() + hours(24 * 90))
        .await;
    let s = f
        .app
        .create_schedule(&alice(), daily(PROMPT))
        .await
        .unwrap();
    f.payer.fail_with(Some(KeyPayerError::Unavailable));
    assert_eq!(f.app.fire_due_schedules(s.next_due.unwrap(), 10).await, 1);
    let kept = f.pledges.find(&alice(), &daily_key()).await.unwrap();
    assert!(kept.is_some());
}

#[tokio::test]
async fn a_schedule_that_is_held_does_not_keep_the_next_one_from_firing() {
    let f = fixture(true);
    f.sign(&daily_key(), 1, Timestamp::now() + hours(1)).await;
    let held = f
        .app
        .create_schedule(&alice(), daily(PROMPT))
        .await
        .unwrap();
    // due later than the held one, and signed for as long as may be
    let at = Timestamp::from_second(held.next_due.unwrap().as_second() + 7_200).unwrap();
    f.sign(&key(When::At(at.as_second())), 1, at + hours(24))
        .await;
    let req = NewSchedule {
        timetable: TimetableInput::At(at),
        ..daily(PROMPT)
    };
    let good = f.app.create_schedule(&alice(), req).await.unwrap();

    // a pass that takes one at a time
    assert_eq!(f.app.fire_due_schedules(at, 1).await, 1);
    assert_eq!(f.read(&good).await.last_fired, Some(at));
    assert_eq!(f.read(&held).await.last_fired, None);
}

#[tokio::test]
async fn a_one_time_schedule_held_for_a_day_is_missed() {
    let f = fixture(true);
    let at = Timestamp::from_second(Timestamp::now().as_second() + 7_200).unwrap();
    let once = key(When::At(at.as_second()));
    f.sign(&once, 1, Timestamp::now() + hours(1)).await;
    let req = NewSchedule {
        timetable: TimetableInput::At(at),
        ..daily(PROMPT)
    };
    let s = f.app.create_schedule(&alice(), req).await.unwrap();
    assert_eq!(f.app.fire_due_schedules(at + hours(25), 10).await, 0);
    let ScheduleState::Stopped { reason, .. } = f.read(&s).await.state else {
        panic!("it stays armed");
    };
    assert_eq!(reason, StoppedReason::Missed);
}

#[tokio::test]
async fn a_store_that_is_down_makes_and_fires_nothing_and_loses_no_time() {
    let f = fixture(true);
    f.sign(&daily_key(), 1, Timestamp::now() + hours(24 * 90))
        .await;
    let s = f
        .app
        .create_schedule(&alice(), daily(PROMPT))
        .await
        .unwrap();
    f.pledges.set_down(true);
    let made = f.app.create_schedule(&alice(), daily(PROMPT)).await;
    assert!(matches!(made, Err(AppError::Store(_))), "{made:?}");
    let due = s.next_due.unwrap();
    assert_eq!(f.app.fire_due_schedules(due, 10).await, 0);
    let read = f.read(&s).await;
    assert_eq!((read.next_due, read.last_refusal), (s.next_due, None));
    f.pledges.set_down(false);
    assert_eq!(f.app.fire_due_schedules(due, 10).await, 1);
}

#[tokio::test]
async fn a_deleted_schedule_takes_its_statement_along_unless_another_is_the_same() {
    let f = fixture(true);
    f.sign(&daily_key(), 1, Timestamp::now() + hours(24 * 90))
        .await;
    let one = f
        .app
        .create_schedule(&alice(), daily(PROMPT))
        .await
        .unwrap();
    let two = f
        .app
        .create_schedule(&alice(), daily(PROMPT))
        .await
        .unwrap();
    f.app.delete_schedule(&alice(), &one.id).await.unwrap();
    let kept = f.pledges.find(&alice(), &daily_key()).await.unwrap();
    assert!(kept.is_some());
    f.app.delete_schedule(&alice(), &two.id).await.unwrap();
    let kept = f.pledges.find(&alice(), &daily_key()).await.unwrap();
    assert!(kept.is_none());
}

#[tokio::test]
async fn switched_off_a_schedule_is_made_and_fires_as_before() {
    let f = fixture(false);
    let running = spawn_dispatcher(&f.app, fast(), "d1");
    let s = f
        .app
        .create_schedule(&alice(), daily(PROMPT))
        .await
        .unwrap();
    assert_eq!(f.app.fire_due_schedules(s.next_due.unwrap(), 10).await, 1);
    assert_eq!(f.sent(1).await[0], None);
    running.shutdown().await;
}
