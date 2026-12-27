use orch_cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use orch_core::{AccountId, CloudAgentForm, CloudAgentId};

use crate::{AgentOwner, CloudAgentRecord, CloudAgents, CloudAgentsError};

#[derive(Debug, Default)]
struct State {
    agents: BTreeMap<(AgentOwner, CloudAgentId), (CloudAgentForm, AccountId)>,
    deployment_limit: Option<u32>,
    unavailable: bool,
    limits_sent: Vec<Option<u32>>,
    deployment: String,
    asleep: BTreeSet<CloudAgentId>,
    stopped: BTreeSet<CloudAgentId>,
    refreshed: Vec<CloudAgentId>,
}

/// An in-memory [`CloudAgents`] that counts as the platform does: a create past the lower of the
/// limit sent and the deployment's own ([`with_deployment_limit`](Self::with_deployment_limit)) is
/// [`CloudAgentsError::Limit`]. Every agent it makes is `Starting`. Clones share the state.
#[derive(Debug, Clone, Default)]
pub struct MemoryCloudAgents {
    state: Arc<Cell<State>>,
}

impl MemoryCloudAgents {
    /// A platform with no limit of its own and no agent.
    pub fn new() -> Self {
        Self::default()
    }

    /// The same, with a deployment limit per owner (the platform's `maxAgentsPerOwner`).
    #[must_use]
    pub fn with_deployment_limit(self, limit: u32) -> Self {
        self.state.with(|s| s.deployment_limit = Some(limit));
        self
    }

    /// Takes the platform down (`true`) or brings it back.
    pub fn set_unavailable(&self, unavailable: bool) {
        self.state.with(|s| s.unavailable = unavailable);
    }

    /// The limit each create carried, in order.
    pub fn limits_sent(&self) -> Vec<Option<u32>> {
        self.state.with(|s| s.limits_sent.clone())
    }

    /// Changes the deployment's part of every form, as a new image does.
    pub fn set_deployment(&self, deployment: &str) {
        self.state.with(|s| s.deployment = deployment.to_owned());
    }

    /// Puts an agent to sleep (`true`) or wakes it. One that is neither asleep nor stopped is in use.
    pub fn set_asleep(&self, id: &CloudAgentId, asleep: bool) {
        self.state.with(|s| {
            if asleep {
                s.asleep.insert(id.clone());
            } else {
                s.asleep.remove(id);
            }
        });
    }

    /// Stops an agent, so that no message wakes it.
    pub fn stop(&self, id: &CloudAgentId) {
        self.state.with(|s| s.stopped.insert(id.clone()));
    }

    /// Whether an agent is stopped.
    pub fn is_stopped(&self, id: &CloudAgentId) -> bool {
        self.state.with(|s| s.stopped.contains(id))
    }

    /// The agents a refresh wrote, in order.
    pub fn refreshed(&self) -> Vec<CloudAgentId> {
        self.state.with(|s| s.refreshed.clone())
    }

    /// The account an agent is charged to.
    pub fn account_of(&self, owner: &AgentOwner, id: &CloudAgentId) -> Option<AccountId> {
        self.state.with(|s| {
            s.agents
                .get(&(owner.clone(), id.clone()))
                .map(|(_, a)| a.clone())
        })
    }

    fn down(&self) -> Result<(), CloudAgentsError> {
        if self.state.with(|s| s.unavailable) {
            Err(CloudAgentsError::unavailable("the platform is down"))
        } else {
            Ok(())
        }
    }
}

impl CloudAgents for MemoryCloudAgents {
    async fn create(
        &self,
        owner: &AgentOwner,
        account: &AccountId,
        id: &CloudAgentId,
        form: &CloudAgentForm,
        limit: Option<u32>,
    ) -> Result<CloudAgentRecord, CloudAgentsError> {
        self.down()?;
        self.state.with(|s| {
            s.limits_sent.push(limit);
            let key = (owner.clone(), id.clone());
            if s.agents.contains_key(&key) {
                return Err(CloudAgentsError::Exists);
            }
            let in_use = u32::try_from(s.agents.keys().filter(|(o, _)| o == owner).count())
                .unwrap_or(u32::MAX);
            let effective = match (limit, s.deployment_limit) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            if let Some(limit) = effective
                && in_use >= limit
            {
                return Err(CloudAgentsError::Limit { limit, in_use });
            }
            s.agents.insert(key, (form.clone(), account.clone()));
            Ok(CloudAgentRecord::starting(id.clone(), form))
        })
    }

    async fn list(&self, owner: &AgentOwner) -> Result<Vec<CloudAgentRecord>, CloudAgentsError> {
        self.down()?;
        Ok(self.state.with(|s| {
            s.agents
                .iter()
                .filter(|((o, _), _)| o == owner)
                .map(|((_, id), (form, _))| CloudAgentRecord::starting(id.clone(), form))
                .collect()
        }))
    }

    async fn update(
        &self,
        owner: &AgentOwner,
        _account: &AccountId,
        id: &CloudAgentId,
        form: &CloudAgentForm,
    ) -> Result<CloudAgentRecord, CloudAgentsError> {
        self.down()?;
        self.state.with(|s| {
            let (kept, _) = s
                .agents
                .get_mut(&(owner.clone(), id.clone()))
                .ok_or(CloudAgentsError::NotFound)?;
            if kept.kind != form.kind {
                return Err(CloudAgentsError::Invalid);
            }
            *kept = form.clone();
            Ok(CloudAgentRecord::starting(id.clone(), form))
        })
    }

    fn digest(
        &self,
        _owner: &AgentOwner,
        _account: &AccountId,
        id: &CloudAgentId,
        form: &CloudAgentForm,
    ) -> Result<String, CloudAgentsError> {
        // A double: the parts themselves, where an adapter keeps a hash of them.
        let form = serde_json::to_string(form).map_err(|_| CloudAgentsError::Invalid)?;
        Ok(self
            .state
            .with(|s| format!("{}/{}/{form}", s.deployment, id.as_str())))
    }

    async fn refresh(
        &self,
        owner: &AgentOwner,
        account: &AccountId,
        id: &CloudAgentId,
        form: &CloudAgentForm,
        lift_stop: bool,
    ) -> Result<bool, CloudAgentsError> {
        self.down()?;
        if self
            .state
            .with(|s| !s.asleep.contains(id) && !s.stopped.contains(id))
        {
            return Ok(false);
        }
        self.update(owner, account, id, form).await?;
        self.state.with(|s| {
            if lift_stop {
                s.stopped.remove(id);
            }
            s.refreshed.push(id.clone());
        });
        Ok(true)
    }

    async fn delete(&self, owner: &AgentOwner, id: &CloudAgentId) -> Result<(), CloudAgentsError> {
        self.down()?;
        self.state.with(|s| {
            s.agents
                .remove(&(owner.clone(), id.clone()))
                .map(|_| ())
                .ok_or(CloudAgentsError::NotFound)
        })
    }
}
