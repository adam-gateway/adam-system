//! The three procedures of a person's own cloud agents, and the two of decision 11, as methods of the
//! application (ADR 0131): the HTTP handlers call these and nothing else. See
//! [`CloudAgentService`] for the rules.

use std::collections::BTreeSet;

use std::time::Duration;

use orch_authz::Permission;
use orch_core::{AgentId, CloudAgentForm, CloudAgentId, CloudAgentSkill, report};
use orch_ports::{
    AgentClient, AgentError, Clock, IdGen, LinkProvider, Ports, Principal, TaskHandle, ThreadStore,
};
use orch_user_tools::is_own_server_id;

use super::App;
use crate::cloud_agents::{
    CloudAgentDraw, CloudAgentOfferView, CloudAgentRefusal, CloudAgentService, CloudAgentView,
    OfferedToolServer, ToolBindings,
};
use crate::error::AppError;
use crate::skill_marketplace::{SkillMarketplace, SkillMarketplacePage};
use crate::{OwnServers, Requester};

/// How long `wakeCloudAgent` waits for the agent's own answer. A sleeping agent gives none in this time, and has been
/// asked all the same.
const WAKE_ASK: Duration = Duration::from_secs(2);

impl<P: Ports> App<P> {
    /// Whether the deployment offers cloud agents (`cloudAgents` is configured).
    pub fn cloud_agents_enabled(&self) -> bool {
        self.cfg.cloud_agents.is_some()
    }

    /// One pass of the report of cloud agents with no row ([`CloudAgentAudit`](crate::CloudAgentAudit));
    /// nothing where this process has none. It waits `pause` between two people.
    pub async fn audit_cloud_agents(&self, pause: std::time::Duration) {
        if let Some(audit) = &self.cfg.cloud_agent_audit {
            audit.pass(|| self.ports.clock().now(), pause).await;
        }
    }

    /// Whether this process has a report of cloud agents with no row to run.
    pub fn has_cloud_agent_audit(&self) -> bool {
        self.cfg.cloud_agent_audit.is_some()
    }

    /// One pass over the cloud agents made before the deployment changed
    /// ([`CloudAgentRefresh`](crate::CloudAgentRefresh)); nothing where this process has none. The agents of a
    /// person an operator has blocked are left as they are until the block is lifted.
    pub async fn refresh_cloud_agents(&self, pause: std::time::Duration) {
        let Some(refresh) = &self.cfg.cloud_agent_refresh else {
            return;
        };
        let people = match refresh.people().await {
            Ok(people) => people,
            Err(e) => {
                tracing::warn!(error = %report(e.as_ref()), "the people with cloud agents could not be read");
                return;
            }
        };
        for person in people {
            match self.person_is_blocked(&person).await {
                Ok(false) => {}
                Ok(true) => continue,
                Err(e) => {
                    tracing::warn!(error = %report(&e), "a person's block could not be read: their cloud agents wait");
                    continue;
                }
            }
            if let Err(e) = refresh.person(&person, pause).await {
                tracing::warn!(error = %report(e.as_ref()), "a person's cloud agents could not be read");
            }
        }
    }

    pub(crate) fn start_teller(&self) -> Option<&crate::StartTeller> {
        self.cfg.start_teller.as_ref()
    }

    /// `wakeCloudAgent`: asks the cloud agent `id` to start, for a person who is writing to it, so that it is ready
    /// sooner. It answers without waiting for the start: `Ok` says that the agent was asked, never that it is awake.
    /// An agent that runs already is only asked for a task it does not have.
    ///
    /// Nothing is sent that the agent acts on: a sleeping agent wakes for any request, so this reads a task nobody made
    /// (`GetTask`), which every agent can answer (ADR 0155).
    ///
    /// # Errors
    /// [`CloudAgentRefusal::Off`] with no `cloudAgents` section; [`CloudAgentRefusal::NotFound`] for an agent the caller
    /// may not write to, and for one that is no cloud agent; [`AppError::Block`] for a blocked person;
    /// [`AppError::RegistryUnavailable`].
    pub async fn wake_cloud_agent(&self, who: &Principal, id: &str) -> Result<(), AppError> {
        self.cloud_agent_service()?;
        CloudAgentId::parse(id).map_err(|_| CloudAgentRefusal::NotFound)?;
        let agent = AgentId::new(id);
        let access = self.access(who);
        // A person who may start no run wakes nothing either: a start costs.
        self.check_block_of(&access).await?;
        let entry = self
            .visible_agent(&access, Permission::AgentInvoke, &agent)
            .await?
            .ok_or(CloudAgentRefusal::NotFound)?;
        let ask = TaskHandle {
            endpoint: entry.endpoint,
            task_id: format!("wake-{}", self.ports().ids().new_id()),
            person: None,
        };
        // Whatever it answers, it was asked; and a start goes on when nobody waits for its answer.
        if let Ok(Err(e)) =
            tokio::time::timeout(WAKE_ASK, self.ports().agents().get_task(&ask)).await
            && !matches!(e, AgentError::TaskNotFound(_))
        {
            tracing::debug!(%agent, error = %report(&e), "a cloud agent did not take the request to wake");
        }
        Ok(())
    }

    /// Whether this process writes a changed deployment to older cloud agents.
    pub fn has_cloud_agent_refresh(&self) -> bool {
        self.cfg.cloud_agent_refresh.is_some()
    }

    /// `cloud_agents_without_row`: what the last pass of this process counted; `None` when it cannot say
    /// or this process runs no report.
    pub fn cloud_agents_without_row(&self) -> Option<u64> {
        self.cfg.cloud_agent_audit.as_ref()?.count()
    }

    pub(super) fn cloud_agent_service(&self) -> Result<&CloudAgentService, AppError> {
        self.cfg
            .cloud_agents
            .as_ref()
            .ok_or_else(|| CloudAgentRefusal::Off.into())
    }

    /// `createCloudAgent`: makes an agent of `who` from `form` on the platform, answering at once with
    /// the agent `Starting` (ADR 0131). Any signed-in person may; no role is needed.
    ///
    /// `stamp` is the edge's tier header of this request, when the edge authenticated it.
    ///
    /// # Errors
    /// [`CloudAgentRefusal`] inside [`AppError::CloudAgent`], and the store's failures.
    pub async fn create_cloud_agent(
        &self,
        who: &Principal,
        stamp: Option<&str>,
        form: &CloudAgentForm,
    ) -> Result<CloudAgentView, AppError> {
        let service = self.cloud_agent_service()?;
        let draw = CloudAgentDraw {
            now: self.ports().clock().now(),
            entropy: self.ports().ids().new_token_bytes(),
        };
        let own = self.own_servers_for(who, form).await?;
        service.create_with(who, stamp, form, &own, draw).await
    }

    /// `listMyCloudAgents`: the caller's own agents, with the platform's state of each.
    ///
    /// # Errors
    /// As [`create_cloud_agent`](Self::create_cloud_agent).
    pub async fn list_my_cloud_agents(
        &self,
        who: &Principal,
    ) -> Result<Vec<CloudAgentView>, AppError> {
        let mut agents = self.cloud_agent_service()?.list(who).await?;
        // A server of the person's that they deleted since is not shown: a form that still named it would be
        // refused, and nothing on the screen could take it away.
        let names_own =
            |agent: &CloudAgentView| agent.tool_servers.iter().any(|id| self.is_own(id));
        if agents.iter().any(names_own)
            && let OwnServers::Listed(own) = self.list_own_tool_servers(who).await?
        {
            for agent in &mut agents {
                agent.tool_servers.retain(|id| {
                    !self.is_own(id) || own.iter().any(|server| server.id().as_str() == id)
                });
            }
        }
        Ok(agents)
    }

    /// `updateCloudAgent`: changes the caller's agent `id` to `form` (ADR 0131, decision 11).
    ///
    /// # Errors
    /// As [`CloudAgentService::update`], and [`CloudAgentRefusal::Off`] with no section.
    pub async fn update_cloud_agent(
        &self,
        who: &Principal,
        id: &str,
        form: &CloudAgentForm,
    ) -> Result<CloudAgentView, AppError> {
        let own = self.own_servers_for(who, form).await?;
        self.cloud_agent_service()?
            .update_with(who, id, form, &own)
            .await
    }

    /// `getCloudAgentOffer`: what the deployment offers a form.
    ///
    /// # Errors
    /// [`CloudAgentRefusal::Off`] with no section.
    pub fn cloud_agent_offer(&self) -> Result<CloudAgentOfferView, AppError> {
        Ok(self.cloud_agent_service()?.offer())
    }

    /// The ids of `who`'s own tool servers, when `form` names one and the person may use them: what a form
    /// may name beside the deployment's. Empty while people's own servers are off.
    async fn own_servers_for(
        &self,
        who: &Principal,
        form: &CloudAgentForm,
    ) -> Result<BTreeSet<String>, AppError> {
        if !form.tool_servers.iter().any(|id| self.is_own(id)) {
            return Ok(BTreeSet::new());
        }
        Ok(self
            .usable_own_servers(who)
            .await?
            .into_iter()
            .map(|(id, _)| id)
            .collect())
    }

    /// The id and the name of each of `who`'s own tool servers; none without `tools.user.add`, while the
    /// feature is off, and when a definition does not read back.
    async fn usable_own_servers(&self, who: &Principal) -> Result<Vec<(String, String)>, AppError> {
        if !self.may_add_own(who) {
            return Ok(Vec::new());
        }
        Ok(match self.list_own_tool_servers(who).await? {
            OwnServers::Listed(own) => own
                .iter()
                .map(|server| (server.id().as_str().to_owned(), server.name().to_owned()))
                .collect(),
            _ => Vec::new(),
        })
    }

    /// The servers a new thread of `owner` with the agent `agent` starts with because the agent's form names
    /// them (ADR 0131): the deployment's that it offers this agent, and of a person's own those that are
    /// `owner`'s. So somebody a cloud agent is shared with never reaches its maker's servers. One that needs a new
    /// sign-in is attached all the same: the chat starts, and the server works again once the person signed in.
    ///
    /// `alone` is false for a thread that somebody else's words start (a call from GitHub): it gets no server
    /// of the person's own.
    ///
    /// # Errors
    /// The store's failures.
    pub(super) async fn servers_of_the_agent(
        &self,
        who: &impl Requester,
        owner: &orch_core::UserId,
        agent: &orch_core::AgentId,
        alone: bool,
    ) -> Result<Vec<String>, AppError> {
        let Some(service) = &self.cfg.cloud_agents else {
            return Ok(Vec::new());
        };
        let mut servers = Vec::new();
        for id in service.tool_servers_of(agent.as_str()).await? {
            let given = match self.cfg.tool_servers.iter().find(|s| s.id == id) {
                Some(server) => !server.per_agent && server.allows(agent),
                None => {
                    alone
                        && self.is_own(&id)
                        && self.may_add_own(who)
                        && self.owns_user_tool_server(owner, &id).await?
                }
            };
            if given {
                servers.push(id);
            }
        }
        Ok(servers)
    }

    /// Whether `agent` works in one chat only. It is then nobody's second voice either: no other chat mentions
    /// it, and no team has it.
    ///
    /// # Errors
    /// The store's failures.
    pub(crate) async fn works_in_one_chat(
        &self,
        agent: &orch_core::AgentId,
    ) -> Result<bool, AppError> {
        match &self.cfg.cloud_agents {
            Some(service) => service.works_in_one_chat(agent.as_str()).await,
            None => Ok(false),
        }
    }

    /// The chat `owner` has with `agent`, when `agent` works in one chat only and has it already. An agent
    /// that had several chats when the switch was turned on keeps them: the newest is named.
    ///
    /// # Errors
    /// The store's failures.
    pub(crate) async fn only_chat_of(
        &self,
        owner: &orch_core::UserId,
        agent: &orch_core::AgentId,
    ) -> Result<Option<orch_core::ThreadId>, AppError> {
        if !self.works_in_one_chat(agent).await? {
            return Ok(None);
        }
        Ok(self.ports().store().newest_chat_with(owner, agent).await?)
    }

    /// Refuses a new chat of `owner` with an agent that works in one chat only and has it. Two that start at the
    /// same moment may both pass.
    ///
    /// # Errors
    /// [`CloudAgentRefusal::OneChat`], and the store's failures.
    pub(super) async fn check_one_chat(
        &self,
        owner: &orch_core::UserId,
        agent: &orch_core::AgentId,
    ) -> Result<(), AppError> {
        match self.only_chat_of(owner, agent).await? {
            Some(chat) => Err(CloudAgentRefusal::OneChat { chat: Some(chat) }.into()),
            None => Ok(()),
        }
    }

    /// Whether `id` is one of a person's own servers and not one the deployment lists.
    fn is_own(&self, id: &str) -> bool {
        is_own_server_id(id) && !self.cfg.tool_servers.iter().any(|s| s.id == id)
    }

    /// `getCloudAgentOffer` for `who`: what the deployment offers a form, after the platform's models
    /// the `own.` models of the person's ready model keys, and after its tool servers the person's own.
    ///
    /// # Errors
    /// [`CloudAgentRefusal::Off`] with no section, and the store's failures.
    pub async fn cloud_agent_offer_for(
        &self,
        who: &Principal,
    ) -> Result<CloudAgentOfferView, AppError> {
        let mut offer = self.cloud_agent_service()?.offer_for(&who.user).await?;
        let own = self.usable_own_servers(who).await?;
        offer
            .tool_servers
            .extend(own.into_iter().map(|(id, name)| OfferedToolServer {
                id,
                name,
                per_agent: false,
            }));
        Ok(offer)
    }

    /// What the agent `agent` reads on each tool server that has one address per agent
    /// (`toolServers[].personStamp`, `toolServers[].signing.perAgent`), and who made the agent. Empty for an agent that is no cloud agent of the
    /// deployment's, and with no `cloudAgents` section.
    ///
    /// # Errors
    /// The store's failures.
    pub async fn tool_bindings(
        &self,
        agent: &orch_core::AgentId,
    ) -> Result<ToolBindings, AppError> {
        match &self.cfg.cloud_agents {
            Some(service) => service.tool_bindings(agent.as_str()).await,
            None => Ok(ToolBindings::default()),
        }
    }

    /// `deleteCloudAgent`: deletes the caller's agent `id`. Another person's id is
    /// [`CloudAgentRefusal::NotFound`].
    ///
    /// The links the agent has of its own go first: a key is never left for an agent that nobody can name any
    /// more. When that fails the agent stays, and the person tries again.
    ///
    /// # Errors
    /// As [`create_cloud_agent`](Self::create_cloud_agent), and [`AppError::Link`].
    pub async fn delete_cloud_agent(&self, who: &Principal, id: &str) -> Result<(), AppError> {
        for provider in LinkProvider::ALL {
            if let Some(flow) = self.agent_link_flow(who, id, provider).await? {
                flow.unlink(&who.user, provider, false, self.ports().clock().now())
                    .await
                    .map_err(AppError::Link)?;
            }
        }
        self.cloud_agent_service()?.delete(who, id).await
    }

    fn skill_marketplace(&self) -> Result<&SkillMarketplace, AppError> {
        self.cfg
            .skill_marketplace
            .as_ref()
            .ok_or_else(|| CloudAgentRefusal::MarketplaceOff.into())
    }

    /// `listSkillMarketplace`: the skills of the catalogue that match `query`, `limit` of them from
    /// `offset`. Any signed-in person may read it, so the caller is not asked for.
    ///
    /// # Errors
    /// [`CloudAgentRefusal::MarketplaceOff`] with no catalogue.
    pub fn list_skill_marketplace(
        &self,
        query: Option<&str>,
        limit: Option<usize>,
        offset: usize,
    ) -> Result<SkillMarketplacePage, AppError> {
        Ok(self.skill_marketplace()?.list(query, limit, offset))
    }

    /// `getSkillMarketplaceItem`: the skill of `id`, as a Kombi holds it.
    ///
    /// # Errors
    /// [`CloudAgentRefusal::MarketplaceOff`] with no catalogue, and
    /// [`CloudAgentRefusal::MarketplaceItemNotFound`] for an id it does not hold.
    pub fn get_skill_marketplace_item(&self, id: &str) -> Result<&CloudAgentSkill, AppError> {
        self.skill_marketplace()?
            .get(id)
            .ok_or_else(|| CloudAgentRefusal::MarketplaceItemNotFound.into())
    }
}
