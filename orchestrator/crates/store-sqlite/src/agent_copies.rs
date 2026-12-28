//! `AgentCopyStore` over SQLite: what agents still have to erase of deleted threads (ADR 0144,
//! migration `0050`). The Postgres adapter's twin
//! ([`store-postgres/src/agent_copies.rs`](../../store-postgres/src/agent_copies.rs)).

use std::time::Duration;

use orch_core::{AgentId, ThreadId, Timestamp, UserId};
use orch_ports::{AgentCopy, AgentCopyStore, Removal, StoreError};
use rusqlite::{Row, Transaction};

use crate::SqliteStore;
use crate::codec::{from_db, to_db};
use crate::error::store_err;
use crate::store::{delete, exec, parse_id, plus, rows, scalar, write};

/// Writes the rows of `ids`, which the transaction is about to delete: before the delete, which
/// cascades the bindings away.
pub(crate) fn promise(
    tx: &Transaction<'_>,
    owner: &UserId,
    ids: &[String],
    now: Timestamp,
) -> Result<(), StoreError> {
    let now = to_db(now)?;
    // The thread's own context first: it is the one that has a route.
    for (route, table) in [
        ("json_extract(t.job, '$.route')", "a2a_bindings"),
        ("NULL", "team_member_bindings"),
        ("NULL", "thread_agent_contexts"),
    ] {
        for id in ids {
            exec(
                tx,
                &format!(
                    "INSERT INTO agent_copies \
                       (thread_id, agent_id, context_id, route, owner, deleted_at, next_at) \
                     SELECT b.thread_id, b.agent_id, b.context_id, {route}, ?2, ?3, ?3 \
                     FROM {table} b JOIN threads t ON t.id = b.thread_id \
                     WHERE b.thread_id = ?1 AND b.context_id <> '' \
                     ON CONFLICT (thread_id, agent_id, context_id) DO NOTHING"
                ),
                &[id, &owner.as_str(), &now],
            )?;
        }
    }
    Ok(())
}

fn copy_from_row(row: &Row<'_>) -> Result<AgentCopy, StoreError> {
    Ok(AgentCopy {
        thread: ThreadId(parse_id(&row.get::<_, String>(0).map_err(store_err)?)?),
        agent: AgentId::new(row.get::<_, String>(1).map_err(store_err)?),
        context: row.get(2).map_err(store_err)?,
        route: row
            .get::<_, Option<String>>(3)
            .map_err(store_err)?
            .map(AgentId::new),
        owner: UserId::new(&row.get::<_, String>(4).map_err(store_err)?),
        deleted_at: from_db(row.get(5).map_err(store_err)?)?,
        attempts: row.get(6).map_err(store_err)?,
    })
}

impl AgentCopyStore for SqliteStore {
    async fn delete_threads_with_copies(
        &self,
        owner: &UserId,
        threads: &[(ThreadId, i64)],
        why: Removal,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let owner = owner.clone();
        let threads = threads.to_vec();
        self.call(move |conn| write(conn, |tx| delete(tx, &owner, &threads, why, now, true)))
            .await
    }

    async fn note_agent_context(
        &self,
        thread: ThreadId,
        agent: &AgentId,
        context: &str,
    ) -> Result<bool, StoreError> {
        let (id, agent) = (thread.0.to_string(), agent.as_str().to_owned());
        let context = context.to_owned();
        self.call(move |conn| {
            let done = exec(
                conn,
                "INSERT INTO thread_agent_contexts (thread_id, agent_id, context_id) \
                 SELECT id, ?2, ?3 FROM threads WHERE id = ?1 AND ?3 <> '' \
                 ON CONFLICT (thread_id, agent_id, context_id) \
                 DO UPDATE SET context_id = excluded.context_id",
                &[&id, &agent, &context],
            )?;
            Ok(done > 0)
        })
        .await
    }

    async fn claim_agent_copies(
        &self,
        limit: u32,
        lease: Duration,
        now: Timestamp,
    ) -> Result<Vec<AgentCopy>, StoreError> {
        let until = to_db(plus(now, lease))?;
        let now = to_db(now)?;
        self.call(move |conn| {
            write(conn, |tx| {
                let mut due = rows(
                    tx,
                    "SELECT thread_id, agent_id, context_id, route, owner, deleted_at, attempts \
                     FROM agent_copies WHERE next_at <= ?1 ORDER BY next_at, thread_id LIMIT ?2",
                    &[&now, &i64::from(limit)],
                    copy_from_row,
                )?;
                for copy in &mut due {
                    copy.attempts += 1;
                    exec(
                        tx,
                        "UPDATE agent_copies SET next_at = ?4, attempts = ?5 \
                         WHERE thread_id = ?1 AND agent_id = ?2 AND context_id = ?3",
                        &[
                            &copy.thread.0.to_string(),
                            &copy.agent.as_str(),
                            &copy.context,
                            &until,
                            &copy.attempts,
                        ],
                    )?;
                }
                Ok(due)
            })
        })
        .await
    }

    async fn defer_agent_copy(&self, copy: &AgentCopy, next: Timestamp) -> Result<(), StoreError> {
        let copy = copy.clone();
        let next = to_db(next)?;
        self.call(move |conn| {
            exec(
                conn,
                "UPDATE agent_copies SET next_at = ?4 \
                 WHERE thread_id = ?1 AND agent_id = ?2 AND context_id = ?3",
                &[
                    &copy.thread.0.to_string(),
                    &copy.agent.as_str(),
                    &copy.context,
                    &next,
                ],
            )
            .map(drop)
        })
        .await
    }

    async fn finish_agent_copy(&self, copy: &AgentCopy) -> Result<(), StoreError> {
        let copy = copy.clone();
        self.call(move |conn| {
            exec(
                conn,
                "DELETE FROM agent_copies \
                 WHERE thread_id = ?1 AND agent_id = ?2 AND context_id = ?3",
                &[
                    &copy.thread.0.to_string(),
                    &copy.agent.as_str(),
                    &copy.context,
                ],
            )
            .map(drop)
        })
        .await
    }

    async fn agent_copies_pending(&self, owner: Option<&UserId>) -> Result<u64, StoreError> {
        let owner = owner.map(|owner| owner.as_str().to_owned());
        self.call(move |conn| {
            scalar(
                conn,
                "SELECT count(*) FROM agent_copies WHERE ?1 IS NULL OR owner = ?1",
                &[&owner],
            )
            .map(|n| u64::try_from(n).unwrap_or(0))
        })
        .await
    }
}
