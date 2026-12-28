//! `AgentCopyStore` over Postgres: what agents still have to erase of deleted threads (ADR 0144,
//! migration `0107`).
//!
//! - **The rows are written by the transaction that deletes the threads** ([`promise`]), so a thread is
//!   never gone with nobody left to ask its agent.
//! - **A claim is one statement** under `FOR UPDATE SKIP LOCKED`, so replicas never share a row. It pushes
//!   `next_at` by the lease, which is the whole lease: a worker that dies leaves a row that comes due.

use std::time::Duration;

use orch_core::{AgentId, ThreadId, Timestamp, UserId};
use orch_ports::{AgentCopy, AgentCopyStore, Removal, StoreError};

use crate::codec::{get, get_ts, to_db, ts};
use crate::error::store_err;
use crate::sql::{Row, Tx, query, query_scalar};
use crate::store::{PgStore, delete, plus, rollback};

/// Writes the rows of `ids`, which the transaction is about to delete: before the delete, which
/// cascades the bindings away.
pub(crate) async fn promise(
    tx: &mut Tx,
    owner: &UserId,
    ids: &[uuid::Uuid],
    now: Timestamp,
) -> Result<(), StoreError> {
    // The thread's own context first: it is the one that has a route.
    for select in [
        "SELECT b.thread_id, b.agent_id, b.context_id, t.job ->> 'route' \
         FROM a2a_bindings b JOIN threads t ON t.id = b.thread_id",
        "SELECT b.thread_id, b.agent_id, b.context_id, NULL FROM team_member_bindings b",
        "SELECT b.thread_id, b.agent_id, b.context_id, NULL FROM thread_agent_contexts b",
    ] {
        query(&format!(
            "INSERT INTO agent_copies (thread_id, agent_id, context_id, route, owner, deleted_at, next_at) \
             SELECT u.thread_id, u.agent_id, u.context_id, u.route, $2, $3, $3 \
             FROM ({select}) AS u (thread_id, agent_id, context_id, route) \
             WHERE u.thread_id = ANY($1) AND u.context_id <> '' \
             ON CONFLICT ON CONSTRAINT agent_copies_pk DO NOTHING"
        ))
        .bind(ids)
        .bind(owner.as_str())
        .bind(to_db(now))
        .execute(&mut **tx)
        .await
        .map_err(store_err)?;
    }
    Ok(())
}

fn copy_from_row(row: &Row) -> Result<AgentCopy, StoreError> {
    Ok(AgentCopy {
        thread: ThreadId(get(row, "thread_id")?),
        agent: AgentId::new(get::<String>(row, "agent_id")?),
        route: get::<Option<String>>(row, "route")?.map(AgentId::new),
        context: get(row, "context_id")?,
        owner: UserId::new(&get::<String>(row, "owner")?),
        deleted_at: get_ts(row, "deleted_at")?,
        attempts: u32::try_from(get::<i32>(row, "attempts")?).unwrap_or(0),
    })
}

impl AgentCopyStore for PgStore {
    async fn delete_threads_with_copies(
        &self,
        owner: &UserId,
        threads: &[(ThreadId, i64)],
        why: Removal,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let mut tx = self.pool().begin().await.map_err(store_err)?;
        match delete(&mut tx, owner, threads, why, now, true).await {
            Ok(()) => tx.commit().await.map_err(store_err),
            Err(e) => {
                rollback(tx).await;
                Err(e)
            }
        }
    }

    async fn note_agent_context(
        &self,
        thread: ThreadId,
        agent: &AgentId,
        context: &str,
    ) -> Result<bool, StoreError> {
        // The thread is locked against its delete while the row is written. The update that changes
        // nothing makes a row that stood answer like a new one.
        let done = query(
            "WITH t AS (SELECT id FROM threads WHERE id = $1 AND $3 <> '' FOR KEY SHARE) \
             INSERT INTO thread_agent_contexts (thread_id, agent_id, context_id) \
             SELECT id, $2, $3 FROM t \
             ON CONFLICT ON CONSTRAINT thread_agent_contexts_pk \
             DO UPDATE SET context_id = EXCLUDED.context_id",
        )
        .bind(thread.0)
        .bind(agent.as_str())
        .bind(context)
        .execute(self.pool())
        .await
        .map_err(store_err)?;
        Ok(done.rows_affected() > 0)
    }

    async fn claim_agent_copies(
        &self,
        limit: u32,
        lease: Duration,
        now: Timestamp,
    ) -> Result<Vec<AgentCopy>, StoreError> {
        let rows = query(
            "WITH c AS ( \
               SELECT thread_id, agent_id, context_id, next_at AS due FROM agent_copies \
               WHERE next_at <= $1 ORDER BY next_at, thread_id LIMIT $3 FOR UPDATE SKIP LOCKED), \
             claimed AS ( \
               UPDATE agent_copies a SET next_at = $2, attempts = a.attempts + 1 FROM c \
               WHERE a.thread_id = c.thread_id AND a.agent_id = c.agent_id \
                 AND a.context_id = c.context_id \
               RETURNING a.thread_id, a.agent_id, a.context_id, a.route, a.owner, a.deleted_at, \
                 a.attempts, c.due) \
             SELECT * FROM claimed ORDER BY due, thread_id",
        )
        .bind(to_db(now))
        .bind(to_db(plus(ts(now), lease)))
        .bind(i64::from(limit))
        .fetch_all(self.pool())
        .await
        .map_err(store_err)?;
        rows.iter().map(copy_from_row).collect()
    }

    async fn defer_agent_copy(&self, copy: &AgentCopy, next: Timestamp) -> Result<(), StoreError> {
        query(
            "UPDATE agent_copies SET next_at = $4 \
             WHERE thread_id = $1 AND agent_id = $2 AND context_id = $3",
        )
        .bind(copy.thread.0)
        .bind(copy.agent.as_str())
        .bind(&copy.context)
        .bind(to_db(next))
        .execute(self.pool())
        .await
        .map_err(store_err)?;
        Ok(())
    }

    async fn finish_agent_copy(&self, copy: &AgentCopy) -> Result<(), StoreError> {
        query(
            "DELETE FROM agent_copies WHERE thread_id = $1 AND agent_id = $2 AND context_id = $3",
        )
        .bind(copy.thread.0)
        .bind(copy.agent.as_str())
        .bind(&copy.context)
        .execute(self.pool())
        .await
        .map_err(store_err)?;
        Ok(())
    }

    async fn agent_copies_pending(&self, owner: Option<&UserId>) -> Result<u64, StoreError> {
        let n: i64 =
            query_scalar("SELECT count(*) FROM agent_copies WHERE $1::text IS NULL OR owner = $1")
                .bind(owner.map(UserId::as_str))
                .fetch_one(self.pool())
                .await
                .map_err(store_err)?;
        Ok(u64::try_from(n).unwrap_or(0))
    }
}
