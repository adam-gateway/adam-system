//! Writes a changed deployment to the cloud agents made before it (`cloudAgents.updateExisting`).
//!
//! The platform holds each agent whole: the person's part and the deployment's (the image, the limits). The
//! deployment's part is copied in when the agent is made or saved, so an older agent keeps an old one. A pass
//! compares the digest of what a save would send now with the one kept at the last write
//! ([`StoredCloudAgent::written`](orch_ports::StoredCloudAgent)), and repeats the save where they differ.
//!
//! - **Only an agent nobody uses is written** ([`CloudAgents::refresh`]): one that is awake waits for a later
//!   pass. A sleeping agent stays asleep and starts from the new form at its next message.
//! - **One at a time, under the person's lock**, the row read again behind it. Several replicas may run it: the
//!   second finds the digest kept.
//! - **A row with no digest is older than the column.** Until System 0.68.0 a save of a sleeping agent stopped
//!   it for good, and nothing else of the orchestrator stops one, so the first write of such a row also lifts a
//!   stop. Every later write keeps it.
//! - **What cannot be written is left as it is** and tried again in the next pass: a form that names a model the
//!   deployment no longer offers, or a platform that does not answer.
//!
//! It never changes a row's form, and no log line holds a person's text.

use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use orch_core::{AccountId, BoxError, CloudAgentId, UserId, report};
use orch_ports::{
    AgentOwner, CLOUD_AGENT_LOCK_WAIT, CloudAgentStore, CloudAgents, CloudAgentsError,
};

/// The writer. Cheap to clone.
#[derive(Clone)]
pub struct CloudAgentRefresh {
    inner: Arc<dyn Erased>,
}

impl std::fmt::Debug for CloudAgentRefresh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudAgentRefresh").finish_non_exhaustive()
    }
}

/// What became of one agent.
enum Outcome {
    /// It has what a save would send.
    Current,
    /// It is in use.
    InUse,
    /// It was written.
    Written,
}

trait Erased: Send + Sync {
    fn people(&self) -> BoxFuture<'_, Result<Vec<UserId>, BoxError>>;
    fn person<'a>(
        &'a self,
        person: &'a UserId,
        pause: Duration,
    ) -> BoxFuture<'a, Result<(), BoxError>>;
}

struct Sources<S, C> {
    store: S,
    platform: C,
}

impl<S: CloudAgentStore, C: CloudAgents> Sources<S, C> {
    async fn agents_of(&self, person: &UserId, pause: Duration) -> Result<(), BoxError> {
        for row in self.store.list(person).await? {
            match self.agent(person, &row.id).await {
                Ok(Outcome::Current) => {}
                Ok(Outcome::InUse) => {
                    tracing::debug!(id = %row.id.as_str(), "a cloud agent is in use: it is updated later");
                }
                Ok(Outcome::Written) => {
                    tracing::info!(id = %row.id.as_str(), "a cloud agent was updated to the deployment");
                    tokio::time::sleep(pause).await;
                }
                // of this agent alone: the others go on
                Err(e) => tracing::warn!(
                    id = %row.id.as_str(),
                    error = %report(e.as_ref()),
                    "a cloud agent was not updated to the deployment"
                ),
            }
        }
        Ok(())
    }

    async fn agent(&self, person: &UserId, id: &CloudAgentId) -> Result<Outcome, BoxError> {
        let owner = AgentOwner::of(person);
        let account = AccountId::of_user(person)?;
        // Looked at without the lock first: almost every agent is current in almost every pass.
        if self.outdated(person, &owner, &account, id).await?.is_none() {
            return Ok(Outcome::Current);
        }
        let _lock = self.store.lock(person, CLOUD_AGENT_LOCK_WAIT).await?;
        let Some((row, digest)) = self.outdated(person, &owner, &account, id).await? else {
            return Ok(Outcome::Current);
        };
        let lift_stop = row.written.is_none();
        match self
            .platform
            .refresh(&owner, &account, id, &row.form, lift_stop)
            .await
        {
            Ok(true) => {
                self.store.set_written(person, id, &digest).await?;
                Ok(Outcome::Written)
            }
            Ok(false) => Ok(Outcome::InUse),
            // a row whose agent is gone is listed as `failed`; there is nothing to write
            Err(CloudAgentsError::NotFound) => Ok(Outcome::Current),
            Err(e) => Err(e.into()),
        }
    }

    /// The row of `id` and the digest of what a save would send, when it is not what was last written.
    async fn outdated(
        &self,
        person: &UserId,
        owner: &AgentOwner,
        account: &AccountId,
        id: &CloudAgentId,
    ) -> Result<Option<(orch_ports::StoredCloudAgent, String)>, BoxError> {
        let rows = self.store.list(person).await?;
        let Some(row) = rows.into_iter().find(|row| row.id == *id) else {
            return Ok(None);
        };
        let digest = self.platform.digest(owner, account, id, &row.form)?;
        Ok((row.written.as_deref() != Some(digest.as_str())).then_some((row, digest)))
    }
}

impl<S: CloudAgentStore, C: CloudAgents> Erased for Sources<S, C> {
    fn people(&self) -> BoxFuture<'_, Result<Vec<UserId>, BoxError>> {
        Box::pin(async { Ok(self.store.people().await?) })
    }
    fn person<'a>(
        &'a self,
        person: &'a UserId,
        pause: Duration,
    ) -> BoxFuture<'a, Result<(), BoxError>> {
        Box::pin(self.agents_of(person, pause))
    }
}

impl CloudAgentRefresh {
    /// The writer over a store of rows and the platform.
    pub fn new<S: CloudAgentStore, C: CloudAgents>(store: S, platform: C) -> Self {
        CloudAgentRefresh {
            inner: Arc::new(Sources { store, platform }),
        }
    }

    /// Everybody who may have a cloud agent.
    ///
    /// # Errors
    /// The store's failures.
    pub async fn people(&self) -> Result<Vec<UserId>, BoxError> {
        self.inner.people().await
    }

    /// The agents of `person`, one after the other, waiting `pause` after each that was written. An agent that
    /// fails is logged and does not stop the others.
    ///
    /// # Errors
    /// The person's rows cannot be read.
    pub async fn person(&self, person: &UserId, pause: Duration) -> Result<(), BoxError> {
        self.inner.person(person, pause).await
    }
}
