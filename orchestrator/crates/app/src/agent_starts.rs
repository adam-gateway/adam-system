//! What a person is told while their message waits for a cloud agent that starts (ADR 0155).
//!
//! The dispatcher's send blocks until the agent is there. [`StartTeller::beside`] runs beside that send: when it is still out
//! after [`StartTelling::after`], it reads what the agent waits for every [`StartTelling::every`] and publishes it as a
//! live piece ([`LiveKind::Start`]). Nothing is logged, nothing is decided from it, and a read or a publish that fails
//! only leaves the person with less to see. An agent that merely answers slowly is not starting, so nothing is told.

use std::convert::Infallible;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use orch_core::{
    AgentId, CloudAgentId, LiveChunk, LiveEnd, LiveKind, LiveText, StartNotice, StartPhase,
    ThreadId, report,
};
use orch_ports::{AgentStarts, CloudAgentsError, Wakeup};
use tokio::time::Instant;

/// When the teller looks.
#[derive(Debug, Clone, Copy)]
pub struct StartTelling {
    /// How long a send is out before the first look: an agent that is awake takes the message in less.
    pub after: Duration,
    /// The time between two looks. Each says the phase again, so a viewer that connects meanwhile learns it.
    pub every: Duration,
}

impl Default for StartTelling {
    fn default() -> Self {
        StartTelling {
            after: Duration::from_millis(700),
            every: Duration::from_secs(2),
        }
    }
}

trait Erased: Send + Sync {
    fn start_of<'a>(
        &'a self,
        id: &'a CloudAgentId,
    ) -> BoxFuture<'a, Result<Option<StartPhase>, CloudAgentsError>>;
}

impl<S: AgentStarts> Erased for S {
    fn start_of<'a>(
        &'a self,
        id: &'a CloudAgentId,
    ) -> BoxFuture<'a, Result<Option<StartPhase>, CloudAgentsError>> {
        Box::pin(AgentStarts::start_of(self, id))
    }
}

/// Tells the viewers of a thread what its agent waits for. Cheap to clone.
#[derive(Clone)]
pub struct StartTeller {
    starts: Arc<dyn Erased>,
    telling: StartTelling,
}

impl std::fmt::Debug for StartTeller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartTeller").finish_non_exhaustive()
    }
}

/// The message that waits.
pub(crate) struct Waiting<'a> {
    pub thread: ThreadId,
    pub agent: &'a AgentId,
    /// The name of the wait: one per message, so that a second wait of the thread is not the first one's.
    pub id: String,
    /// How long the message had waited when the send began.
    pub waited: Duration,
}

impl StartTeller {
    /// A teller over `starts`.
    pub fn new<S: AgentStarts>(starts: S, telling: StartTelling) -> Self {
        StartTeller {
            starts: Arc::new(starts),
            telling,
        }
    }

    /// Runs `send` to its end, telling meanwhile. An agent that is no cloud agent is not asked about.
    pub(crate) async fn beside<T, W: Wakeup>(
        &self,
        wakeup: &W,
        waiting: Waiting<'_>,
        send: impl Future<Output = T>,
    ) -> T {
        let Ok(agent) = CloudAgentId::parse(waiting.agent.as_str()) else {
            return send.await;
        };
        if !wakeup.capabilities().live {
            return send.await;
        }
        tokio::select! {
            biased;
            sent = send => sent,
            never = Box::pin(self.tell(wakeup, waiting, agent)) => match never {},
        }
    }

    async fn tell<W: Wakeup>(
        &self,
        wakeup: &W,
        waiting: Waiting<'_>,
        agent: CloudAgentId,
    ) -> Infallible {
        let began = Instant::now();
        tokio::time::sleep(self.telling.after).await;
        loop {
            match self.starts.start_of(&agent).await {
                Ok(Some(phase)) => {
                    let waited = waiting.waited + began.elapsed();
                    let notice = StartNotice {
                        phase,
                        waited_ms: u64::try_from(waited.as_millis()).unwrap_or(u64::MAX),
                    };
                    let piece = LiveText {
                        thread: waiting.thread,
                        agent: waiting.agent.clone(),
                        chunk: LiveChunk {
                            message_id: waiting.id.clone(),
                            offset: 0,
                            text: notice.to_text(),
                            end: LiveEnd::Open,
                            kind: LiveKind::Start,
                        },
                    };
                    if let Err(e) = wakeup.publish_live(piece).await {
                        tracing::debug!(error = %report(&e), "what a starting agent waits for could not be published");
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::debug!(error = %report(&e), "what a starting agent waits for could not be read");
                }
            }
            tokio::time::sleep(self.telling.every).await;
        }
    }
}
