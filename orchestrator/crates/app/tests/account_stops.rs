//! A run that a limit of an account of several members stopped goes on by itself once the limit is lifted (ADR 0147).
//!
//! The clock is the port's: a test moves it, it never sleeps for a wait.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use orch_app::{App, AppConfig, Dispatcher, NewThread};
use orch_core::{
    AccountMember, ProjectStop, StopPhase, ThreadId, ThreadRecord, ThreadState, UserId,
};
use orch_ports::memory::{
    FixedClock, MemoryStore, MemoryWakeup, ScriptedAgent, ScriptedModel, SeqIds, sample_releases,
};
use orch_ports::{PortSet, ThreadStore as _};
use support::{Running, alice, directory, eventually, fast, target};
use tokio_util::sync::CancellationToken;

type FixedPorts =
    PortSet<MemoryStore, MemoryWakeup, ScriptedAgent, FixedClock, SeqIds, ScriptedModel>;

struct Rig {
    store: MemoryStore,
    agent: ScriptedAgent,
    clock: FixedClock,
    app: Arc<App<FixedPorts>>,
}

fn rig() -> Rig {
    let store = MemoryStore::new();
    let agent = ScriptedAgent::new().with_releases("plain", sample_releases());
    let clock = FixedClock::new("2026-12-10T12:00:00Z".parse().unwrap());
    let directory = directory();
    let app = App::new(
        PortSet {
            artifacts: orch_ports::NoArtifacts,
            store: store.clone(),
            wakeup: MemoryWakeup::new(),
            agents: agent.clone(),
            clock: clock.clone(),
            ids: SeqIds::default(),
            model: ScriptedModel::default(),
            auth: orch_ports::RefuseAll,
            registry: directory.fixed_registry(),
            user_tools: orch_ports::NoUserTools::off(),
            files: orch_ports::NoPersonFiles,
        },
        directory,
        AppConfig::default(),
    )
    .expect("a valid gate");
    Rig {
        store,
        agent,
        clock,
        app: Arc::new(app),
    }
}

impl Rig {
    fn dispatch(&self) -> Running {
        let token = CancellationToken::new();
        let dispatcher = Dispatcher::new(Arc::clone(&self.app), fast(), "replica-1");
        let handle = tokio::spawn(dispatcher.run(token.clone()));
        Running { handle, token }
    }

    /// The thread of `owner` whose run `why` stopped.
    async fn stopped(&self, owner: &UserId, why: ProjectStop) -> ThreadRecord {
        self.agent.limit_projects(Some(why));
        let new = NewThread {
            title: None,
            target: target("plain"),
            text: "limited work".to_owned(),
        };
        let thread = self.app.create_thread(owner, new).await.unwrap();
        self.settled(thread.id, ThreadState::Blocked).await
    }

    async fn settled(&self, id: ThreadId, want: ThreadState) -> ThreadRecord {
        eventually(&format!("{want:?} with nothing on its way"), || async {
            let thread = self.store.get_thread(None, id).await.unwrap().unwrap();
            let open = self.store.list_open_outbox(id).await.unwrap();
            let tries = thread.job.stopped.as_ref().map(|run| run.phase) == Some(StopPhase::Tries);
            (thread.state == want && open.is_empty() && !tries).then_some(thread)
        })
        .await
    }
}

fn member() -> UserId {
    AccountMember::new("team-1", &alice()).unwrap().owner()
}

#[tokio::test]
async fn a_run_an_accounts_limit_stopped_goes_on_by_itself_once_it_is_lifted() {
    let rig = rig();
    let running = rig.dispatch();
    let thread = rig.stopped(&member(), ProjectStop::MemberLimit).await;
    assert_eq!(
        thread.job.stopped.as_ref().map(|run| run.why),
        Some(ProjectStop::MemberLimit)
    );
    let wire = serde_json::to_value(&thread).unwrap();
    assert_eq!(wire["stopped"], "account_member_limit_reached");
    let calls = rig.agent.calls().len();
    let events = rig.app.list_events(&member(), thread.id, 0, 500).await;
    let events = events.unwrap().len();

    // the limit was met a moment ago: nothing is asked yet
    rig.app.go_on_in_accounts().await.unwrap();
    assert!(
        rig.store
            .list_open_outbox(thread.id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(rig.agent.calls().len(), calls);

    // a try that meets the limit again shows nobody anything
    rig.clock.advance(Duration::from_secs(3601));
    rig.app.go_on_in_accounts().await.unwrap();
    let thread = eventually("the try to be refused", || async {
        let thread = rig.settled(thread.id, ThreadState::Blocked).await;
        (thread.job.stopped.as_ref().map(|run| run.tries) == Some(1)).then_some(thread)
    })
    .await;
    let now = rig.app.list_events(&member(), thread.id, 0, 500).await;
    assert_eq!(now.unwrap().len(), events);

    // a manager said yes
    rig.agent.limit_projects(None);
    rig.clock.advance(Duration::from_secs(3601));
    rig.app.go_on_in_accounts().await.unwrap();
    let thread = rig.settled(thread.id, ThreadState::Done).await;
    assert!(thread.job.stopped.is_none());
    let wire = serde_json::to_value(&thread).unwrap();
    assert!(wire.get("stopped").is_none());
    let log = rig.app.list_events(&member(), thread.id, 0, 500).await;
    let log = log.unwrap();
    // The agent answers with an artifact once it may go on.
    let answered = |events: &[orch_core::Event]| {
        let said = serde_json::to_string(events).unwrap();
        said.contains("went on")
    };
    assert!(!answered(&log[..events]));
    assert!(answered(&log[events..]), "{log:?}");
    running.shutdown().await;
}

#[tokio::test]
async fn a_member_who_may_go_on_again_need_not_wait_for_the_next_try() {
    let rig = rig();
    let running = rig.dispatch();
    let other = AccountMember::new("team-1", &UserId::new("bob")).unwrap();
    let theirs = rig.stopped(&other.owner(), ProjectStop::MemberLimit).await;
    let elsewhere = AccountMember::new("team-2", &alice()).unwrap().owner();
    let elsewhere = rig.stopped(&elsewhere, ProjectStop::MemberLimit).await;
    let thread = rig.stopped(&member(), ProjectStop::MemberLimit).await;
    let own = rig.stopped(&alice(), ProjectStop::AccountSpent).await;

    // their cap grew a moment after the stop: no wait, and only in that account
    rig.agent.limit_projects(None);
    assert_eq!(rig.app.go_on_now(&member()).await.unwrap(), 1);
    let thread = rig.settled(thread.id, ThreadState::Done).await;
    assert!(thread.job.stopped.is_none());
    for id in [theirs.id, elsewhere.id, own.id] {
        let still = rig.settled(id, ThreadState::Blocked).await;
        assert_eq!(still.job.stopped.as_ref().map(|run| run.tries), Some(0));
    }

    // nothing stands still there any more, and a person's own chats are nobody's account
    assert_eq!(rig.app.go_on_now(&member()).await.unwrap(), 0);
    assert_eq!(rig.app.go_on_now(&alice()).await.unwrap(), 0);
    running.shutdown().await;
}

#[tokio::test]
async fn a_persons_own_run_is_never_asked_to_go_on() {
    let rig = rig();
    let running = rig.dispatch();
    let own = rig.stopped(&alice(), ProjectStop::AccountSpent).await;
    rig.agent.limit_projects(None);
    rig.clock.advance(Duration::from_secs(7200));
    rig.app.go_on_in_accounts().await.unwrap();
    let open = rig.store.list_open_outbox(own.id).await.unwrap();
    assert!(open.is_empty());
    running.shutdown().await;
}

#[tokio::test]
async fn what_a_member_does_in_an_account_is_not_in_their_own_list() {
    let rig = rig();
    let running = rig.dispatch();
    let thread = rig.stopped(&member(), ProjectStop::MemberLimit).await;
    assert!(rig.app.get_thread(&alice(), thread.id).await.is_err());
    let other = AccountMember::new("team-2", &alice()).unwrap().owner();
    assert!(rig.app.get_thread(&other, thread.id).await.is_err());
    assert!(rig.app.get_thread(&member(), thread.id).await.is_ok());
    running.shutdown().await;
}
