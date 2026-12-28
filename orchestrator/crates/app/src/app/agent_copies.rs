//! Having each agent erase its own copy of a deleted thread (ADR 0144).
//!
//! With `retention.agentCopies` on, deleting a thread also writes one row per agent and context the thread
//! used ([`AgentCopyStore`]), in the transaction that deletes it. Nobody waits for an agent: a worker takes
//! the rows and [`App::erase_agent_copy`] asks the agent, in the name of the thread's owner, to erase the
//! conversation (`context-erase/v1`).
//!
//! | The agent | The row |
//! |---|---|
//! | says how much it erased, 0 included | goes |
//! | cannot be reached, is busy, does not answer as it should | is due again later: 5 minutes, then twice as long each time, a day at most. For ever |
//! | does not offer the call, refuses it, or is not there any more | is due again in a day; [`GIVE_UP_AFTER`] after the delete it goes, with a warning |
//!
//! An agent that is asleep is woken. One that was deleted is **never made again** for this.
//!
//! With the switch off no row is written, nothing is noted and no agent is asked.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use orch_core::{
    AgentId, IdentityGrant, ProjectClaim, ProjectRole, ProjectThreads, ThreadId, UserId, report,
};
use orch_ports::{
    AgentClient, AgentCopy, AgentCopyStore, AgentError, Clock, PersonStamp, Ports, Removal,
    StoreError, ThreadStore,
};

use super::App;
use crate::AppError;

/// How long one try may take: waking the agent, reading its card and the call.
const TRY_TIME: Duration = Duration::from_secs(120);

/// The wait after the first try that failed; each later one waits twice as long.
const FIRST_WAIT: SignedDuration = SignedDuration::from_mins(5);

/// The longest wait, and the wait after an agent said no.
const LONGEST_WAIT: SignedDuration = SignedDuration::from_hours(24);

/// How long after the delete an agent that cannot erase is still asked: what an agent keeps of a finished
/// conversation by default.
const GIVE_UP_AFTER: SignedDuration = SignedDuration::from_hours(24 * 90);

/// What became of the copies agents were asked to erase, in this process. It names no thread and no person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentCopyStats {
    /// `agent_copies_total{outcome="erased"}`: copies an agent said it erased.
    pub erased: u64,
    /// `agent_copies_total{outcome="given_up"}`: copies that stay at an agent that cannot erase them.
    pub given_up: u64,
}

#[derive(Debug, Default)]
pub(crate) struct AgentCopyCounters {
    erased: AtomicU64,
    given_up: AtomicU64,
}

/// What an agent that was asked said.
#[derive(Debug)]
enum Said {
    Erased(u64),
    /// It cannot, for a reason that asking again soon will not change.
    No(&'static str),
}

/// Why nobody knows whether the copy is gone.
#[derive(Debug, thiserror::Error)]
enum Unknown {
    #[error(transparent)]
    App(#[from] AppError),
    #[error(transparent)]
    Agent(#[from] AgentError),
}

/// The wait after try number `attempts` failed.
fn wait_after(attempts: u32) -> SignedDuration {
    let doubled = 1i32.checked_shl(attempts.saturating_sub(1).min(16));
    FIRST_WAIT
        .checked_mul(doubled.unwrap_or(i32::MAX))
        .map_or(LONGEST_WAIT, |wait| wait.min(LONGEST_WAIT))
}

impl<P: Ports> App<P> {
    /// Whether agents are asked to erase their copy of a deleted thread (`retention.agentCopies`).
    pub fn erases_agent_copies(&self) -> bool {
        self.cfg.retention.agent_copies
    }

    /// What became of the copies agents were asked to erase, in this process.
    pub fn agent_copy_stats(&self) -> AgentCopyStats {
        AgentCopyStats {
            erased: self.agent_copy_counters.erased.load(Ordering::Relaxed),
            given_up: self.agent_copy_counters.given_up.load(Ordering::Relaxed),
        }
    }

    /// How many copies agents still have to erase: the gauge `agent_copies_pending`, over every replica's
    /// rows, whichever process answers.
    ///
    /// # Errors
    /// [`AppError::Store`] when the store cannot be read.
    pub async fn agent_copies_pending(&self) -> Result<u64, AppError> {
        Ok(self.ports.store().agent_copies_pending(None).await?)
    }

    /// How many copies of `owner`'s threads agents still have to erase.
    pub(super) async fn agent_copies_of(&self, owner: &UserId) -> Result<u64, AppError> {
        let store = self.ports.store();
        Ok(store.agent_copies_pending(Some(owner)).await?)
    }

    /// [`ThreadStore::delete_threads`], with the rows of what agents keep when the switch is on.
    pub(super) async fn delete_from_store(
        &self,
        owner: &UserId,
        threads: &[(ThreadId, i64)],
        why: Removal,
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let store = self.ports.store();
        if self.erases_agent_copies() {
            store
                .delete_threads_with_copies(owner, threads, why, now)
                .await
        } else {
            store.delete_threads(owner, threads, why, now).await
        }
    }

    /// Notes that `agent` keeps something of `thread` under a context that no binding of the thread holds:
    /// an agent it asked, its verifier, a member taken off its team. A failure is the operator's to know and
    /// never the thread's.
    pub(crate) async fn note_agent_context(
        &self,
        thread: ThreadId,
        agent: &AgentId,
        context: &str,
    ) {
        if !self.erases_agent_copies() {
            return;
        }
        let store = self.ports.store();
        if let Err(error) = store.note_agent_context(thread, agent, context).await {
            tracing::warn!(%thread, %agent, error = %report(&error), "what an agent keeps of a thread could not be noted; deleting the thread will not reach it");
        }
    }

    /// Asks the agent of `copy` to erase it, and settles its row (see the module documentation). A store that
    /// fails leaves the row, which is due again when its claim lapses.
    pub(crate) async fn erase_agent_copy(&self, copy: &AgentCopy) {
        let (thread, agent) = (copy.thread, &copy.agent);
        let said = tokio::time::timeout(TRY_TIME, self.ask_to_erase(copy)).await;
        let now = self.ports.clock().now();
        let wait = match said {
            Ok(Ok(Said::Erased(tasks))) => {
                tracing::info!(%thread, %agent, tasks, "an agent erased its copy of a deleted thread");
                if self.finish_copy(copy).await {
                    let erased = &self.agent_copy_counters.erased;
                    erased.fetch_add(1, Ordering::Relaxed);
                }
                return;
            }
            Ok(Ok(Said::No(why))) if now.duration_since(copy.deleted_at) >= GIVE_UP_AFTER => {
                tracing::warn!(%thread, %agent, why, "an agent never erased its copy of a deleted thread; giving up, and what it keeps stays with it");
                if self.finish_copy(copy).await {
                    let given_up = &self.agent_copy_counters.given_up;
                    given_up.fetch_add(1, Ordering::Relaxed);
                }
                return;
            }
            Ok(Ok(Said::No(why))) => {
                tracing::info!(%thread, %agent, why, "an agent cannot erase its copy of a deleted thread; it is asked again in a day");
                LONGEST_WAIT
            }
            Ok(Err(error)) => {
                tracing::warn!(%thread, %agent, attempt = copy.attempts, error = %report(&error), "an agent could not be made to erase its copy of a deleted thread; it is asked again");
                wait_after(copy.attempts)
            }
            Err(_) => {
                tracing::warn!(%thread, %agent, attempt = copy.attempts, "an agent did not erase its copy of a deleted thread in time; it is asked again");
                wait_after(copy.attempts)
            }
        };
        let next = now.checked_add(wait).unwrap_or(now);
        if let Err(error) = self.ports.store().defer_agent_copy(copy, next).await {
            tracing::warn!(%thread, %agent, error = %report(&error), "when an agent is asked again could not be written");
        }
    }

    async fn finish_copy(&self, copy: &AgentCopy) -> bool {
        match self.ports.store().finish_agent_copy(copy).await {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(thread = %copy.thread, agent = %copy.agent, error = %report(&error), "the row of a copy that is done could not be removed; the agent is asked again");
                false
            }
        }
    }

    async fn ask_to_erase(&self, copy: &AgentCopy) -> Result<Said, Unknown> {
        const GONE: Said = Said::No("the agent is not there any more");
        let route = copy.route.as_ref();
        if let Some(route) = route
            && !self
                .wake_existing_agent(&copy.owner, &copy.agent, route)
                .await?
        {
            return Ok(GONE);
        }
        let endpoint = self
            .dispatch_endpoint(&copy.owner, &copy.agent, route)
            .await?;
        let Some(endpoint) = endpoint else {
            return Ok(GONE);
        };
        let person = PersonStamp {
            thread: copy.thread,
            sub: copy.owner.as_str().to_owned(),
            device: None,
            kind: None,
        };
        // A chat of a project was held in the project's name. The project may be deleted by now, so nothing is
        // looked up: its id is in the owner, and the least role is claimed.
        let project = ProjectThreads::parse(&copy.owner).map(|threads| ProjectClaim {
            id: threads.project(),
            role: ProjectRole::Member,
            memory: None,
        });
        let grant = IdentityGrant::main(copy.thread, 1, copy.agent.clone(), copy.owner.clone())
            .with_project(project);
        let client = self.ports.agents();
        let answer = client.erase_context(&endpoint, &person, &grant, &copy.context);
        match answer.await {
            Ok(Some(tasks)) => Ok(Said::Erased(tasks)),
            Ok(None) => Ok(Said::No("the agent does not offer to erase")),
            Err(AgentError::Rejected(_) | AgentError::Unsupported(_)) => {
                Ok(Said::No("the agent refused"))
            }
            Err(error) => Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_wait_is_twice_the_last_up_to_a_day() {
        let minutes: Vec<i64> = [1, 2, 3, 8, 9, 10, 40, u32::MAX]
            .map(|attempts| wait_after(attempts).as_secs() / 60)
            .into();
        assert_eq!(minutes, [5, 10, 20, 640, 1280, 1440, 1440, 1440]);
        assert_eq!(wait_after(0), FIRST_WAIT);
    }
}
