//! The runs that a limit of an account of several members stopped (ADR 0147): nobody has to write for them to go on.
//!
//! The member asks for more, a manager says yes, and the model gateway then lets the same call through. This service is
//! told nothing of it, so it tries: ten minutes after the stop at first, then less and less often, at most an hour apart
//! ([`StoppedRun`](orch_core::StoppedRun)). A try that meets the limit again shows nobody anything.
//!
//! The member's app does learn of it, and says so with [`App::go_on_now`]: nothing waits for the next try then.

use orch_core::{AccountMember, Input, ThreadId, ThreadRecord, ThreadState, UserId, report};
use orch_ports::{Clock as _, Ports, ThreadStore as _};

use super::App;
use crate::AppError;

/// The threads read at once.
const AT_ONCE: u32 = 100;

impl<P: Ports> App<P> {
    /// Asks the agent of every such run that is due to go on. Safe to run anywhere, any number of times.
    ///
    /// # Errors
    /// The store's failures; what one thread fails with is logged and does not stop the others.
    pub async fn go_on_in_accounts(&self) -> Result<(), AppError> {
        let mut after = None;
        loop {
            let store = self.ports.store();
            let page = store.stopped_account_threads(after, AT_ONCE).await?;
            for id in &page {
                match self.go_on_in_account(*id).await {
                    Ok(()) | Err(AppError::NotFound) => {}
                    Err(error) => {
                        tracing::warn!(thread = %id, error = %report(&error), "a run that an account's limit stopped could not be tried; the next pass tries again");
                    }
                }
            }
            match page.last() {
                Some(last) if page.len() == AT_ONCE as usize => after = Some(*last),
                _ => return Ok(()),
            }
        }
    }

    /// Asks the agent to go on with every run of `owner`, a member of an account, that a limit of the account stopped: in their own
    /// chats and in those of their projects there. Says how many. None for who acts for themselves. A run that meets the
    /// limit again waits as if it was stopped now.
    ///
    /// # Errors
    /// The store's failures. Those that were asked before stay asked, and asking again is harmless.
    pub async fn go_on_now(&self, owner: &UserId) -> Result<u32, AppError> {
        if AccountMember::parse(owner).is_none() {
            return Ok(0);
        }
        let mut stopped = self.all_threads(owner).await?;
        stopped.retain(|thread| thread.job.stopped.is_some());
        stopped.extend(self.stopped_in_projects_of(owner).await?);
        stopped.retain(|thread: &ThreadRecord| thread.state == ThreadState::Blocked);
        let now = self.ports.clock().now();
        let mut asked = 0;
        for thread in stopped {
            let go_on = Input::GoOn { now, anew: true };
            match self.apply(thread.id, go_on, None, None, None).await {
                Ok(_) => asked += 1,
                // deleted meanwhile
                Err(AppError::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(asked)
    }

    async fn go_on_in_account(&self, id: ThreadId) -> Result<(), AppError> {
        let now = self.ports.clock().now();
        let Some(thread) = self.ports.store().get_thread(None, id).await? else {
            return Ok(());
        };
        let due = thread.job.stopped.as_ref().is_some_and(|run| {
            // the first try waits as long as the second: the limit was met a moment ago
            run.tried_at.is_some() || now.duration_since(thread.updated_at) >= run.wait()
        } && run.is_due(now));
        if due && self.ports.store().list_open_outbox(id).await?.is_empty() {
            self.apply(id, Input::GoOn { now, anew: false }, None, None, None)
                .await?;
        }
        Ok(())
    }
}
