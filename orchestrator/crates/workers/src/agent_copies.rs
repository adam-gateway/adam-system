//! The agent copy sweep: has each agent erase its own copy of the threads that were deleted (ADR 0144).
//!
//! A delete writes one row per agent and context in the transaction that deletes the log. This worker claims
//! the rows that are due ([`AgentCopyStore::claim_agent_copies`], `FOR UPDATE SKIP LOCKED` on Postgres, so
//! replicas never share a row) and has the application ask each agent, which says when the row is due again or
//! removes it. A claim that lapses is taken over, which does no harm: asking an agent twice is safe.
//!
//! It is not a part of the purge sweep, because an agent may be slow or asleep and a file must not wait for it.
//! It runs wherever the dispatcher runs, and only while `retention.agentCopies` is on.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use orch_core::report;
use orch_ports::{AgentCopy, AgentCopyStore, Clock, Ports};
use tokio_util::sync::CancellationToken;

/// What the agent copy sweep needs of the application.
#[async_trait]
pub trait AgentCopyEraser: Send + Sync + 'static {
    /// The ports the sweep claims rows and reads the time from.
    type Ports: Ports;

    /// The ports.
    fn ports(&self) -> &Self::Ports;

    /// Asks the agent of `copy` to erase it and settles its row. Bounded in time and idempotent; nothing is
    /// returned.
    async fn erase_agent_copy(&self, copy: &AgentCopy);
}

/// Tunables of the agent copy sweep.
#[derive(Debug, Clone)]
pub struct AgentCopyConfig {
    /// How long a claim lasts. It must outlast `batch / at_once` tries.
    pub lease: Duration,
    /// How long the sweep waits between passes when it had nothing to do.
    pub poll_interval: Duration,
    /// Rows claimed at once.
    pub batch: u32,
    /// Agents asked at the same time.
    pub at_once: usize,
}

impl Default for AgentCopyConfig {
    fn default() -> Self {
        AgentCopyConfig {
            lease: Duration::from_secs(600),
            poll_interval: Duration::from_secs(30),
            batch: 8,
            at_once: 4,
        }
    }
}

/// The agent copy sweep. See the module documentation.
pub struct AgentCopyWorker<A: AgentCopyEraser> {
    app: Arc<A>,
    cfg: AgentCopyConfig,
}

impl<A: AgentCopyEraser> AgentCopyWorker<A> {
    /// The sweep over `app`.
    pub fn new(app: Arc<A>, cfg: AgentCopyConfig) -> Arc<Self> {
        Arc::new(AgentCopyWorker { app, cfg })
    }

    /// Runs until `shutdown` is cancelled, which also cuts a pass: a row that was claimed and not settled is
    /// claimed again when the lease lapses.
    pub async fn run(self: Arc<Self>, shutdown: CancellationToken) {
        let sweep = async {
            loop {
                if self.tick().await < self.cfg.batch as usize {
                    tokio::time::sleep(self.cfg.poll_interval).await;
                }
            }
        };
        tokio::select! {
            () = shutdown.cancelled() => {}
            () = sweep => {}
        }
    }

    /// One pass: claims the rows that are due (at most one batch) and has their agents asked. Returns how many
    /// it claimed. Tests call it to drive the sweep one step at a time.
    pub async fn tick(&self) -> usize {
        let ports = self.app.ports();
        let now = ports.clock().now();
        let claimed = ports
            .store()
            .claim_agent_copies(self.cfg.batch.max(1), self.cfg.lease, now)
            .await;
        let copies = match claimed {
            Ok(copies) => copies,
            Err(e) => {
                tracing::warn!(error = %report(&e), "claiming the copies agents still have to erase failed");
                return 0;
            }
        };
        futures::stream::iter(&copies)
            .for_each_concurrent(self.cfg.at_once.max(1), |copy| {
                self.app.erase_agent_copy(copy)
            })
            .await;
        copies.len()
    }
}
