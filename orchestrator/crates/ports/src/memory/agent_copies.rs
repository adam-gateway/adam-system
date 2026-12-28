//! The in-memory copies agents still have to erase: the reference implementation of the conformance
//! suite (`agent_copy_store_conformance!`).

use std::time::Duration;

use orch_core::{AgentId, ThreadId, Timestamp, UserId};

use super::MemoryStore;
use crate::{AgentCopy, AgentCopyStore, Removal, StoreError};

/// A row of `agent_copies`: the copy, and when its agent may be asked again.
pub(super) struct Row {
    pub(super) copy: AgentCopy,
    pub(super) next_at: Timestamp,
}

impl Row {
    pub(super) fn is_of(&self, copy: &AgentCopy) -> bool {
        self.copy.thread == copy.thread
            && self.copy.agent == copy.agent
            && self.copy.context == copy.context
    }
}

impl AgentCopyStore for MemoryStore {
    async fn delete_threads_with_copies(
        &self,
        owner: &UserId,
        threads: &[(ThreadId, i64)],
        why: Removal,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        self.delete_with_copies(owner, threads, why, now)
    }

    async fn note_agent_context(
        &self,
        thread: ThreadId,
        agent: &AgentId,
        context: &str,
    ) -> Result<bool, StoreError> {
        Ok(!context.is_empty()
            && self.with_agent_contexts(thread, |noted| {
                noted
                    .map(|noted| noted.insert((agent.clone(), context.to_owned())))
                    .is_some()
            }))
    }

    async fn claim_agent_copies(
        &self,
        limit: u32,
        lease: Duration,
        now: Timestamp,
    ) -> Result<Vec<AgentCopy>, StoreError> {
        Ok(self.with_agent_copies(|rows| {
            let mut due: Vec<&mut Row> = rows.iter_mut().filter(|r| r.next_at <= now).collect();
            due.sort_by_key(|r| (r.next_at, r.copy.thread));
            due.into_iter()
                .take(limit as usize)
                .map(|row| {
                    row.next_at = super::store::add(now, lease);
                    row.copy.attempts += 1;
                    row.copy.clone()
                })
                .collect()
        }))
    }

    async fn defer_agent_copy(&self, copy: &AgentCopy, next: Timestamp) -> Result<(), StoreError> {
        self.with_agent_copies(|rows| {
            if let Some(row) = rows.iter_mut().find(|r| r.is_of(copy)) {
                row.next_at = next;
            }
        });
        Ok(())
    }

    async fn finish_agent_copy(&self, copy: &AgentCopy) -> Result<(), StoreError> {
        self.with_agent_copies(|rows| rows.retain(|r| !r.is_of(copy)));
        Ok(())
    }

    async fn agent_copies_pending(&self, owner: Option<&UserId>) -> Result<u64, StoreError> {
        Ok(self.with_agent_copies(|rows| {
            let of_owner = |row: &&Row| owner.is_none_or(|owner| &row.copy.owner == owner);
            rows.iter().filter(of_owner).count() as u64
        }))
    }
}
