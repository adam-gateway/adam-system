//! What an agent keeps of a deleted thread, until it says that it erased it (ADR 0144).
//!
//! An agent has its own copy of a conversation, under the A2A context the thread's messages went to.
//! Deleting the thread does not reach it. So the transaction that deletes the thread also writes one
//! [`AgentCopy`] per agent and context the thread used, and a worker asks each agent to erase it. The
//! row goes when the agent confirms, or when the application gives up on an agent that cannot do it.
//!
//! The contexts of a thread are those of its binding and of its members' bindings, and those noted
//! with [`note_agent_context`](AgentCopyStore::note_agent_context), which no binding holds: of an
//! agent the thread asked, of its verifier, of a member taken off its team.
//!
//! A row holds ids and the owner, and no words of anybody.

use std::future::Future;
use std::time::Duration;

use orch_core::{AgentId, ThreadId, Timestamp, UserId};

use crate::{Removal, StoreError};

/// One conversation an agent still has to erase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCopy {
    /// The deleted thread.
    pub thread: ThreadId,
    /// The agent the thread, its member or its ask was bound to.
    pub agent: AgentId,
    /// The person's own agent the thread's messages were sent to instead ([`Job::route`](orch_core::Job)),
    /// when there was one.
    pub route: Option<AgentId>,
    /// The A2A context the agent keeps the conversation under.
    pub context: String,
    /// Whose thread it was: the agent is asked in this name.
    pub owner: UserId,
    /// When the thread was deleted.
    pub deleted_at: Timestamp,
    /// How often it was claimed, this claim included.
    pub attempts: u32,
}

/// The copies agents still have to erase. The methods carry `agent` because the traits of an adapter
/// share one namespace.
pub trait AgentCopyStore: Send + Sync + 'static {
    /// [`delete_threads`](crate::ThreadStore::delete_threads), which in the same transaction writes one
    /// row per agent and context the threads used, due at `now`. A context the agent never named gives none.
    ///
    /// # Errors
    /// As `delete_threads`; no row is written then.
    fn delete_threads_with_copies(
        &self,
        owner: &UserId,
        threads: &[(ThreadId, i64)],
        why: Removal,
        now: Timestamp,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Notes that `agent` keeps something of `thread` under `context`, which no binding of the thread
    /// holds. Idempotent. An empty context, or a thread that is gone, notes nothing: `false`.
    fn note_agent_context(
        &self,
        thread: ThreadId,
        agent: &AgentId,
        context: &str,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send;

    /// Claims up to `limit` rows that are due at `now`, the longest due first: counts the attempt and
    /// makes the row due again at `now + lease`, so a worker that dies loses nothing. Concurrent
    /// claimers never get the same row.
    fn claim_agent_copies(
        &self,
        limit: u32,
        lease: Duration,
        now: Timestamp,
    ) -> impl Future<Output = Result<Vec<AgentCopy>, StoreError>> + Send;

    /// Makes the row of `copy` due at `next`. Nothing when it is gone.
    fn defer_agent_copy(
        &self,
        copy: &AgentCopy,
        next: Timestamp,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Removes the row of `copy`. Idempotent.
    fn finish_agent_copy(
        &self,
        copy: &AgentCopy,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// How many rows there are, whichever process answers: of `owner`, or of everybody (the gauge
    /// `agent_copies_pending`).
    fn agent_copies_pending(
        &self,
        owner: Option<&UserId>,
    ) -> impl Future<Output = Result<u64, StoreError>> + Send;
}
