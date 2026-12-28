//! `AgentCopyStore` conformance cases (ADR 0144): what the erase of an agent's own copy relies on from
//! any store, run against the in-memory store, the Postgres store and the SQLite store.
//!
//! An implementation supplies a fresh store per case (`async fn() -> Option<S>`; `None` skips the
//! suite): a claim takes the rows of every thread, so the cases cannot share one.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use orch_core::{
    Actor, AgentId, AgentTarget, EventBody, Job, MemberName, ThreadId, ThreadState, UserId,
    UserMessageData,
};
use uuid::Uuid;

use crate::{
    AgentCopy, AgentCopyStore, BindingUpdate, Commit, NewEvent, NewThreadRecord, StoreError,
    TeamBindingStore, ThreadStore,
};

const CASE_TIMEOUT: Duration = Duration::from_secs(60);
const LEASE: Duration = Duration::from_secs(120);

async fn within<T>(f: impl Future<Output = T>) -> T {
    tokio::time::timeout(CASE_TIMEOUT, f)
        .await
        .expect("the case took too long")
}

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(1_700_000_000 + second).expect("a time")
}

fn owner() -> UserId {
    UserId::new(&format!("{}@conformance.test", Uuid::now_v7()))
}

fn context(text: &str) -> BindingUpdate {
    BindingUpdate {
        context_id: Some(text.to_owned()),
        ..BindingUpdate::default()
    }
}

/// A thread of `owner` with the agent `lead`, bound to `bound` when it is given.
async fn thread<S: ThreadStore>(
    store: &S,
    owner: &UserId,
    bound: Option<&str>,
    route: Option<&str>,
) -> ThreadId {
    let id = ThreadId(Uuid::now_v7());
    let first = Commit {
        new_state: ThreadState::Idle,
        job: Some(Job {
            route: route.map(AgentId::new),
            ..Job::default()
        }),
        events: vec![NewEvent {
            at: at(0),
            actor: Actor::user(owner),
            body: EventBody::UserMessage(UserMessageData::new("hi")),
            idempotency_key: None,
        }],
        outbox: Vec::new(),
        binding: bound.map(context),
        now: at(0),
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
        title: "a chat".to_owned(),
        description: None,
        target: AgentTarget {
            agent_id: AgentId::new("lead"),
            release: None,
        },
        context_id: None,
        rail_parent: None,
        child_of: None,
        now: at(0),
        temporary: false,
        main: false,
        hook: None,
    };
    store.create_thread(new, first).await.expect("a thread");
    id
}

async fn version<S: ThreadStore>(store: &S, id: ThreadId) -> i64 {
    let thread = store.get_thread(None, id).await.unwrap();
    thread.expect("the thread").version
}

async fn erase<S: ThreadStore + AgentCopyStore>(store: &S, owner: &UserId, id: ThreadId) {
    let version = version(store, id).await;
    store
        .delete_threads_with_copies(owner, &[(id, version)], crate::Removal::Deleted, at(10))
        .await
        .unwrap();
}

fn held(copies: &[AgentCopy]) -> BTreeSet<(String, String)> {
    copies
        .iter()
        .map(|c| (c.agent.as_str().to_owned(), c.context.clone()))
        .collect()
}

pub async fn a_deleted_thread_leaves_one_row_per_agent_and_context<
    S: ThreadStore + TeamBindingStore + AgentCopyStore,
>(
    store: S,
) {
    within(async {
        let person = owner();
        let gone = thread(&store, &person, Some("c-main"), Some("coder-ada")).await;
        for (name, agent, ctx) in [("a", "coder", Some("c-a")), ("b", "writer", None)] {
            let name = MemberName::new(name).unwrap();
            store
                .bind_member(gone, &name, &AgentId::new(agent), at(1))
                .await
                .unwrap();
            if let Some(ctx) = ctx {
                store
                    .update_member_binding(gone, &name, &context(ctx), at(2))
                    .await
                    .unwrap();
            }
        }
        let asked = AgentId::new("asked");
        for _ in 0..2 {
            assert!(
                store
                    .note_agent_context(gone, &asked, "c-ask")
                    .await
                    .unwrap()
            );
        }
        // the context a member holds, noted too, is one row all the same
        let coder = AgentId::new("coder");
        assert!(store.note_agent_context(gone, &coder, "c-a").await.unwrap());
        let kept = thread(&store, &person, Some("c-kept"), None).await;
        assert_eq!(store.agent_copies_pending(None).await.unwrap(), 0);

        erase(&store, &person, gone).await;
        assert!(store.get_thread(None, gone).await.unwrap().is_none());
        assert!(store.get_thread(None, kept).await.unwrap().is_some());
        assert_eq!(store.purges_pending().await.unwrap(), 1, "its files too");
        assert_eq!(store.agent_copies_pending(None).await.unwrap(), 3);
        let of = |who: UserId| {
            let store = &store;
            async move { store.agent_copies_pending(Some(&who)).await.unwrap() }
        };
        assert_eq!((of(person.clone()).await, of(owner()).await), (3, 0));
        let copies = store.claim_agent_copies(10, LEASE, at(10)).await.unwrap();
        let expected = [("asked", "c-ask"), ("coder", "c-a"), ("lead", "c-main")];
        assert_eq!(
            held(&copies),
            expected.map(|(a, c)| (a.to_owned(), c.to_owned())).into()
        );
        for copy in &copies {
            assert_eq!((copy.thread, &copy.owner), (gone, &person));
            assert_eq!((copy.deleted_at, copy.attempts), (at(10), 1));
            // only the thread's own messages went to the person's own agent
            let route = (copy.agent.as_str() == "lead").then(|| AgentId::new("coder-ada"));
            assert_eq!(copy.route, route, "{}", copy.agent);
        }
    })
    .await;
}

pub async fn a_thread_no_agent_answered_leaves_no_row<S: ThreadStore + AgentCopyStore>(store: S) {
    within(async {
        let person = owner();
        let gone = thread(&store, &person, None, None).await;
        erase(&store, &person, gone).await;
        assert_eq!(store.agent_copies_pending(None).await.unwrap(), 0);
    })
    .await;
}

pub async fn a_plain_delete_leaves_no_row<S: ThreadStore + AgentCopyStore>(store: S) {
    within(async {
        let person = owner();
        let gone = thread(&store, &person, Some("c"), None).await;
        let asked = AgentId::new("asked");
        assert!(
            store
                .note_agent_context(gone, &asked, "c-ask")
                .await
                .unwrap()
        );
        let version = version(&store, gone).await;
        store
            .delete_threads(&person, &[(gone, version)], crate::Removal::Deleted, at(10))
            .await
            .unwrap();
        assert_eq!(store.agent_copies_pending(None).await.unwrap(), 0);
    })
    .await;
}

pub async fn a_refused_delete_writes_nothing<S: ThreadStore + AgentCopyStore>(store: S) {
    within(async {
        let person = owner();
        let id = thread(&store, &person, Some("c"), None).await;
        let version = version(&store, id).await;
        let moved = store
            .delete_threads_with_copies(
                &person,
                &[(id, version + 1)],
                crate::Removal::Deleted,
                at(10),
            )
            .await;
        assert!(
            matches!(moved, Err(StoreError::VersionConflict)),
            "{moved:?}"
        );
        let foreign = store
            .delete_threads_with_copies(&owner(), &[(id, version)], crate::Removal::Deleted, at(10))
            .await;
        assert!(matches!(foreign, Err(StoreError::NotFound)), "{foreign:?}");
        assert!(store.get_thread(None, id).await.unwrap().is_some());
        assert_eq!(store.agent_copies_pending(None).await.unwrap(), 0);
    })
    .await;
}

pub async fn a_context_is_noted_for_a_thread_that_exists<S: ThreadStore + AgentCopyStore>(
    store: S,
) {
    within(async {
        let id = thread(&store, &owner(), None, None).await;
        let agent = AgentId::new("asked");
        assert!(!store.note_agent_context(id, &agent, "").await.unwrap());
        let missing = ThreadId(Uuid::now_v7());
        assert!(
            !store
                .note_agent_context(missing, &agent, "c")
                .await
                .unwrap()
        );
    })
    .await;
}

pub async fn a_claimed_row_comes_due_again_when_its_lease_lapses<
    S: ThreadStore + AgentCopyStore,
>(
    store: S,
) {
    within(async {
        let person = owner();
        let id = thread(&store, &person, Some("c"), None).await;
        erase(&store, &person, id).await;
        let claim = |second| store.claim_agent_copies(10, LEASE, at(second));
        assert!(claim(9).await.unwrap().is_empty(), "not due yet");
        assert_eq!(claim(10).await.unwrap().len(), 1);
        assert!(claim(129).await.unwrap().is_empty(), "held");
        assert_eq!(claim(130).await.unwrap()[0].attempts, 2);
    })
    .await;
}

pub async fn a_deferred_row_waits_and_a_finished_one_is_gone<S: ThreadStore + AgentCopyStore>(
    store: S,
) {
    within(async {
        let person = owner();
        let id = thread(&store, &person, Some("c"), None).await;
        let other = AgentId::new("asked");
        assert!(store.note_agent_context(id, &other, "c").await.unwrap());
        erase(&store, &person, id).await;
        let copies = store.claim_agent_copies(10, LEASE, at(10)).await.unwrap();
        let (asked, main): (Vec<_>, Vec<_>) = copies.into_iter().partition(|c| c.agent == other);
        for _ in 0..2 {
            store.finish_agent_copy(&asked[0]).await.unwrap();
        }
        assert_eq!(store.agent_copies_pending(None).await.unwrap(), 1);
        store.defer_agent_copy(&main[0], at(5_000)).await.unwrap();
        // nothing comes back for one that is gone
        store.defer_agent_copy(&asked[0], at(5_000)).await.unwrap();
        let claim = |second| store.claim_agent_copies(10, LEASE, at(second));
        assert!(claim(4_999).await.unwrap().is_empty());
        let due = claim(5_000).await.unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!((due[0].agent.as_str(), due[0].attempts), ("lead", 2));
    })
    .await;
}

pub async fn the_longest_due_are_claimed_first<S: ThreadStore + AgentCopyStore>(store: S) {
    within(async {
        let person = owner();
        let mut order = Vec::new();
        for second in [30, 10, 20] {
            let id = thread(&store, &person, Some("c"), None).await;
            let version = version(&store, id).await;
            store
                .delete_threads_with_copies(
                    &person,
                    &[(id, version)],
                    crate::Removal::Deleted,
                    at(second),
                )
                .await
                .unwrap();
            order.push((second, id));
        }
        order.sort();
        let claimed = store.claim_agent_copies(2, LEASE, at(100)).await.unwrap();
        let got: Vec<ThreadId> = claimed.iter().map(|c| c.thread).collect();
        assert_eq!(got, [order[0].1, order[1].1]);
    })
    .await;
}

pub async fn two_claimers_never_get_the_same_row<S: ThreadStore + AgentCopyStore>(store: S) {
    within(async {
        let person = owner();
        for _ in 0..12 {
            let id = thread(&store, &person, Some("c"), None).await;
            erase(&store, &person, id).await;
        }
        let store = Arc::new(store);
        let claims = (0..6).map(|_| {
            let store = Arc::clone(&store);
            tokio::spawn(async move { store.claim_agent_copies(4, LEASE, at(10)).await.unwrap() })
        });
        let mut seen = Vec::new();
        for claim in claims.collect::<Vec<_>>() {
            seen.extend(claim.await.unwrap().into_iter().map(|c| c.thread));
        }
        let distinct: BTreeSet<ThreadId> = seen.iter().copied().collect();
        assert_eq!(distinct.len(), seen.len(), "a row was claimed twice");
    })
    .await;
}
