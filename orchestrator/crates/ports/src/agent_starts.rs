//! The `AgentStarts` port: what a cloud agent that is starting waits for (ADR 0155).
//!
//! A message to a sleeping agent waits until the agent is there, which takes seconds or minutes. The person is told
//! why, and only what is so: an implementation says a phase only when the platform does.
//!
//! **What an implementation owes:**
//! - an agent that runs, that fails, that is stopped by its person or that is not there is `None`: nothing is told;
//! - reading never wakes an agent;
//! - nothing in an error holds a person's account.

use std::future::Future;

use orch_core::{CloudAgentId, StartPhase};

use crate::CloudAgentsError;

/// Reads whether a cloud agent is starting, and what it waits for. See the module's docs.
pub trait AgentStarts: Send + Sync + 'static {
    /// What the agent `id` waits for, or `None` when it is not starting. Asked while a message waits for the agent, so
    /// one that is still asleep is [`StartPhase::Waking`].
    ///
    /// # Errors
    /// [`CloudAgentsError::Refused`] and [`CloudAgentsError::Unavailable`].
    fn start_of(
        &self,
        id: &CloudAgentId,
    ) -> impl Future<Output = Result<Option<StartPhase>, CloudAgentsError>> + Send;
}
