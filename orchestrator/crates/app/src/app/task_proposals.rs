//! What the agent of a chat suggests as a task (ADR 0151). It is one event of the chat and makes nothing: the person's app
//! opens its form with it, and only the person saves and signs a task.
//!
//! No name and no prompt appears in a log line.

use orch_core::{Actor, AgentId, Input, ProjectThreads, TaskDraft, TaskProposal, ThreadId, UserId};
use orch_ports::{Ports, ThreadStore};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{App, ApplyOutcome};
use crate::error::AppError;

/// The id of what a job suggests: the same suggestion sent twice, because its first answer was lost, is the same one.
fn proposal_id(thread: ThreadId, job: u32, proposal: &TaskProposal) -> Result<Uuid, AppError> {
    let said = serde_json::to_vec(&("task", thread, job, proposal))
        .map_err(|e| AppError::internal(format!("a suggested task could not be written: {e}")))?;
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&Sha256::digest(said)[..16]);
    Ok(uuid::Builder::from_custom_bytes(bytes).into_uuid())
}

impl<P: Ports> App<P> {
    /// Whether an agent may suggest a task in a thread of `owner`: people make tasks here, and the thread is one person's. A
    /// chat of a shared project has several, and a task is one person's.
    pub fn may_propose_tasks(&self, owner: &UserId) -> bool {
        self.tasks_on() && ProjectThreads::parse(owner).is_none()
    }

    /// What the agent of `thread` suggests in the job `job`. Said again word for word in the same job, it is one suggestion.
    ///
    /// # Errors
    /// [`AppError::NotFound`] where no task can be suggested; [`AppError::Unprocessable`] says what the agent has to change;
    /// the store's failures.
    pub async fn propose_task(
        &self,
        thread: ThreadId,
        job: u32,
        agent: &AgentId,
        draft: TaskDraft,
    ) -> Result<TaskProposal, AppError> {
        let record = self.ports.store().get_thread(None, thread).await?;
        if !record.is_some_and(|record| self.may_propose_tasks(&record.owner)) {
            return Err(AppError::NotFound);
        }
        let mut proposal = draft
            .checked(Uuid::nil())
            .map_err(|refusal| AppError::Unprocessable(refusal.to_string()))?;
        proposal.id = proposal_id(thread, job, &proposal)?;
        let input = Input::TaskProposed {
            actor: Actor::agent(agent, None),
            proposal: proposal.clone(),
        };
        let key = format!("task-proposal:{}", proposal.id);
        match self.apply(thread, input, Some(key), None, None).await? {
            ApplyOutcome::Applied { .. } | ApplyOutcome::Duplicate => Ok(proposal),
            ApplyOutcome::Fenced => Err(AppError::internal("no lease was given for a proposal")),
        }
    }
}
