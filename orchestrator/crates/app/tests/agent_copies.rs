//! Having each agent erase its own copy of a deleted thread (ADR 0144) through the application and the sweep:
//! which deletes reach the agent, in whose name it is asked, and what becomes of an agent that cannot do it.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use orch_app::{
    AccountEraseSettings, AgentCopyStats, AgentDirectory, AgentEntry, AppConfig, Provisioning,
    RetentionSettings,
};
use orch_core::{
    AccountId, Actor, AgentId, EventBody, Job, ProjectId, ProjectPersonId, ProjectReaders,
    ProjectRole, ProjectThreads, ThreadId, ThreadState, UserId, UserMessageData,
};
use orch_ports::memory::{Call, MemoryProvisioner};
use orch_ports::{
    AgentCopy, AgentCopyStore, AgentEndpoint, AgentKind, AgentProvisioner, AgentState,
    BindingUpdate, Commit, NewEvent, NewThreadRecord, ThreadStore, account_of,
};
use orch_workers::{
    AgentCopyConfig, AgentCopyEraser, AgentCopyWorker, ThreadSweepConfig, ThreadSweepWorker,
};
use support::*;

const ERASED: AgentCopyStats = AgentCopyStats {
    erased: 1,
    given_up: 0,
};
const LEASE: Duration = Duration::from_secs(60);

fn on() -> AppConfig {
    AppConfig {
        retention: RetentionSettings {
            agent_copies: true,
            ..RetentionSettings::default()
        },
        ..AppConfig::default()
    }
}

fn days(n: i64) -> SignedDuration {
    SignedDuration::from_hours(24 * n)
}

/// A finished thread of `owner` that `agent` answered under the context `c-1`, `age` ago.
async fn answered(
    w: &World,
    owner: &UserId,
    agent: &str,
    route: Option<AgentId>,
    age: SignedDuration,
) -> ThreadId {
    let id = ThreadId(uuid::Uuid::now_v7());
    let now = Timestamp::now() - age;
    let first = Commit {
        new_state: ThreadState::Done,
        job: Some(Job {
            route,
            ..Job::default()
        }),
        events: vec![NewEvent {
            at: now,
            actor: Actor::user(owner),
            body: EventBody::UserMessage(UserMessageData::new("hi")),
            idempotency_key: None,
        }],
        outbox: Vec::new(),
        binding: Some(BindingUpdate {
            context_id: Some("c-1".to_owned()),
            ..BindingUpdate::default()
        }),
        now,
        lease: None,
        watches: Vec::new(),
        timers: Vec::new(),
        inbox: None,
        finishes_outbox: None,
        title: None,
        description: None,
        sharing: None,
        skip_unsent_delegates: false,
    };
    let new = NewThreadRecord {
        id,
        owner: owner.clone(),
        title: "t".to_owned(),
        description: None,
        target: target(agent),
        context_id: None,
        rail_parent: None,
        child_of: None,
        now,
        temporary: false,
        main: false,
        hook: None,
    };
    w.store.create_thread(new, first).await.unwrap();
    id
}

async fn plain(w: &World) -> ThreadId {
    answered(w, &alice(), "plain", None, SignedDuration::ZERO).await
}

fn sweep(app: &Arc<TestApp>) -> Arc<AgentCopyWorker<TestApp>> {
    AgentCopyWorker::new(Arc::clone(app), AgentCopyConfig::default())
}

async fn pending(w: &World) -> u64 {
    w.store.agent_copies_pending(None).await.unwrap()
}

/// What is due `later` from now, claimed as another worker would.
async fn due_in(w: &World, later: SignedDuration) -> Vec<AgentCopy> {
    let then = Timestamp::now() + later;
    w.store.claim_agent_copies(10, LEASE, then).await.unwrap()
}

/// The conversations agents were asked to erase.
fn asked(w: &World) -> Vec<(String, String)> {
    let calls = w.agent.calls().into_iter();
    calls
        .filter_map(|call| match call {
            Call::EraseContext { agent, context, .. } => Some((agent.0.to_string(), context)),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn while_the_switch_is_off_nothing_is_written_and_no_agent_is_asked() {
    let w = World::new();
    w.agent.erase_contexts("plain");
    let app = w.app();
    assert!(!app.erases_agent_copies());
    let id = plain(&w).await;
    app.delete_thread(&alice(), id).await.unwrap();
    assert_eq!(pending(&w).await, 0);
    assert_eq!(sweep(&app).tick().await, 0);
    assert!(asked(&w).is_empty());
}

#[tokio::test]
async fn deleting_a_thread_has_its_agent_erase_the_conversation_in_the_owners_name() {
    let w = World::new();
    w.agent.erase_contexts("plain");
    let app = w.app_with(on());
    let id = plain(&w).await;
    app.delete_thread(&alice(), id).await.unwrap();
    assert!(asked(&w).is_empty(), "the person waits for no agent");
    assert_eq!(app.agent_copies_pending().await.unwrap(), 1);

    assert_eq!(sweep(&app).tick().await, 1);
    let calls = w.agent.calls();
    let [
        Call::EraseContext {
            agent,
            context,
            grant,
        },
    ] = calls.as_slice()
    else {
        panic!("one call: {calls:?}");
    };
    assert_eq!((agent.as_str(), context.as_str()), ("plain", "c-1"));
    assert_eq!((&grant.owner, grant.thread), (&alice(), id));
    assert!(grant.project.is_none());
    assert_eq!(pending(&w).await, 0);
    assert_eq!(app.agent_copy_stats(), ERASED);
}

#[tokio::test]
async fn a_thread_that_goes_by_age_reaches_its_agent_too() {
    let w = World::new();
    w.agent.erase_contexts("plain");
    let app = w.app_with(on());
    answered(&w, &alice(), "plain", None, days(91)).await;
    let kept = plain(&w).await;
    let by_age = ThreadSweepWorker::new(Arc::clone(&app), ThreadSweepConfig::default());
    assert_eq!(by_age.sweep().await, 1);
    assert_eq!(sweep(&app).tick().await, 1);
    assert_eq!(asked(&w), [("plain".to_owned(), "c-1".to_owned())]);
    assert!(w.store.get_thread(None, kept).await.unwrap().is_some());
}

/// The service asks again until nothing is left, and is told what agents still hold each time.
#[tokio::test]
async fn an_erased_account_says_what_agents_still_hold() {
    let w = World::new();
    w.agent.erase_contexts("plain");
    w.agent.set_card_down("plain", true);
    let app = w.app_with(AppConfig {
        account_erase: Some(AccountEraseSettings::new(30, "", &[7; 32]).unwrap()),
        ..on()
    });
    let (gone, stays) = (alice_sub(), bob_sub());
    for person in [&gone, &gone, &stays] {
        answered(&w, person, "plain", None, SignedDuration::ZERO).await;
    }
    let account = AccountId::of_user(&gone).unwrap();
    for threads in [2, 0] {
        let done = app.erase_account_for_service(&account).await.unwrap();
        assert_eq!(done.threads_erased, threads);
        assert_eq!(done.agent_copies_pending, 2);
        sweep(&app).tick().await;
    }
    w.agent.set_card_down("plain", false);
    for copy in due_in(&w, days(1)).await {
        app.erase_agent_copy(&copy).await;
    }
    let done = app.erase_account_for_service(&account).await.unwrap();
    assert_eq!((done.threads_erased, done.agent_copies_pending), (0, 0));
}

/// The chat was held in the project's name, so any person of the project may erase it, and the project itself
/// may be gone.
#[tokio::test]
async fn a_chat_of_a_project_is_erased_as_one_of_the_project() {
    let w = World::new();
    w.agent.erase_contexts("plain");
    let app = w.app_with(on());
    let project = ProjectId(uuid::Uuid::from_u128(7));
    let person = ProjectPersonId(uuid::Uuid::from_u128(8));
    let owner = ProjectThreads::of(project, person, ProjectReaders::OnlyMe).owner();
    let id = answered(&w, &owner, "plain", None, SignedDuration::ZERO).await;
    let version = w.store.get_thread(None, id).await.unwrap().unwrap().version;
    w.store
        .delete_threads_with_copies(
            &owner,
            &[(id, version)],
            orch_ports::Removal::Deleted,
            Timestamp::now(),
        )
        .await
        .unwrap();
    assert_eq!(sweep(&app).tick().await, 1);
    let calls = w.agent.calls();
    let [Call::EraseContext { grant, .. }] = calls.as_slice() else {
        panic!("one call: {calls:?}");
    };
    let claim = grant.project.as_ref().unwrap();
    assert_eq!((claim.id, claim.role), (project, ProjectRole::Member));
}

#[tokio::test]
async fn an_agent_that_is_down_is_asked_again_later_and_never_given_up_on() {
    let w = World::new();
    w.agent.erase_contexts("plain");
    w.agent.set_card_down("plain", true);
    let app = w.app_with(on());
    let id = plain(&w).await;
    app.delete_thread(&alice(), id).await.unwrap();
    assert_eq!(sweep(&app).tick().await, 1);
    assert_eq!(sweep(&app).tick().await, 0, "not again at once");
    assert!(due_in(&w, SignedDuration::from_mins(4)).await.is_empty());
    let mut due = due_in(&w, SignedDuration::from_mins(6)).await;
    assert_eq!((due.len(), due[0].attempts), (1, 2));

    // a year later it is still asked
    due[0].deleted_at -= days(365);
    app.erase_agent_copy(&due[0]).await;
    assert_eq!(pending(&w).await, 1);
    w.agent.set_card_down("plain", false);
    app.erase_agent_copy(&due[0]).await;
    assert_eq!(pending(&w).await, 0);
    assert_eq!(app.agent_copy_stats(), ERASED);
}

/// One does not offer the call, one refuses it, one is not listed any more.
#[tokio::test]
async fn an_agent_that_cannot_erase_is_asked_once_a_day_for_ninety_days() {
    let w = World::new();
    w.agent.refuse_context_erase("coder");
    let app = w.app_with(on());
    for (n, agent) in (1..).zip(["plain", "coder", "removed"]) {
        let id = answered(&w, &alice(), agent, None, SignedDuration::ZERO).await;
        app.delete_thread(&alice(), id).await.unwrap();
        assert_eq!(sweep(&app).tick().await, 1);
        let hours = SignedDuration::from_hours;
        assert!(due_in(&w, hours(23)).await.is_empty(), "{agent}");
        let mut due = due_in(&w, hours(25)).await;
        assert_eq!(due.len(), 1, "{agent}");
        due[0].deleted_at -= days(89);
        app.erase_agent_copy(&due[0]).await;
        assert_eq!(pending(&w).await, 1, "{agent}");
        due[0].deleted_at -= days(1);
        app.erase_agent_copy(&due[0]).await;
        assert_eq!(pending(&w).await, 0, "{agent}");
        let stats = app.agent_copy_stats();
        assert_eq!((stats.erased, stats.given_up), (0, n), "{agent}");
    }
}

/// The person's own agent sleeps between messages: it is woken for this. One that was deleted is not made
/// again, which would give an erased person an agent.
#[tokio::test]
async fn a_persons_own_agent_is_woken_and_never_made_again() {
    let w = World::new();
    let memory = MemoryProvisioner::new();
    let person = alice_sub();
    let owner = Provisioning::owner_of(&person);
    let account = account_of(&person).unwrap();
    let kind = AgentKind::Coder;
    let route = AgentId::new(kind.agent_name(&owner));
    w.agent.erase_contexts(route.as_str());
    let cfg = AppConfig {
        provisioning: Some(Provisioning::new(
            memory.clone(),
            [kind],
            Duration::from_secs(5),
        )),
        ..on()
    };
    let entry = |id: &AgentId| AgentEntry {
        endpoint: AgentEndpoint::a2a(id.clone(), format!("https://{id}.example/card"), None),
        name: id.to_string(),
    };
    let listed = AgentDirectory::new(vec![entry(&AgentId::new("coder")), entry(&route)]);
    let app = w.app_with_directory(cfg, listed);
    let delete = || async {
        let route = Some(route.clone());
        let id = answered(&w, &person, "coder", route, SignedDuration::ZERO).await;
        app.delete_thread(&person, id).await.unwrap();
        assert_eq!(sweep(&app).tick().await, 1);
    };

    memory.ensure_ready(&owner, kind, &account).await.unwrap();
    memory.suspend(&owner, kind, &account).await.unwrap();
    delete().await;
    let state = memory.state(&owner, kind).await.unwrap();
    assert_eq!(state, Some(AgentState::Ready));
    let own = (route.as_str().to_owned(), "c-1".to_owned());
    assert_eq!(asked(&w), [own], "the agent the messages went to");
    assert_eq!(pending(&w).await, 0);

    memory.delete(&owner, kind).await.unwrap();
    delete().await;
    assert_eq!(memory.state(&owner, kind).await.unwrap(), None);
    assert_eq!(asked(&w).len(), 1);
    assert_eq!(pending(&w).await, 1);
}
