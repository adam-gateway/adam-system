//! The tool servers a thread may attach (ADR 0046): the listing, the checks and the commit of a thread's set.

use std::collections::BTreeSet;

use orch_core::{
    AgentId, Classify, CloudAgentId, Input, Job, MAX_ATTACHED_SERVERS, ProjectThreads, ThreadId,
    ThreadRecord, ToolsError, UserId, check_servers,
};
use orch_ports::{AgentOwner, Ports, ThreadStore};
use orch_user_tools::{OwnServers, OwnToolServer, ToolServerInfo, is_own_server_id};

use super::{App, ApplyOutcome};
use crate::{AppError, Permission, Requester};

/// The most helper threads the store returns for one thread ([`ThreadStore::child_threads`]).
const CHILD_PAGE: usize = 1000;

/// Whether `agent` is a cloud agent that somebody other than `person` made. The id says whose it is, so a deleted one is
/// known too. An agent of the deployment's, or one a person added, is nobody's cloud agent.
pub(super) fn is_somebody_elses(agent: &AgentId, person: &UserId) -> bool {
    CloudAgentId::parse(agent.as_str())
        .is_ok_and(|id| id.owner() != AgentOwner::of(person).as_str())
}

/// The servers of a person's own that a conversation of theirs is given by itself, as [`Input::OfferTools`] takes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OwnOffer {
    owned: Vec<String>,
    ready: Vec<String>,
    /// The chat is of a project nobody else has ever been in. Such a chat is marked as holding other people's words all
    /// the same, since somebody may join.
    of_one: bool,
}

impl OwnOffer {
    pub(super) fn in_a_chat_of_one(self, of_one: bool) -> Self {
        Self { of_one, ..self }
    }

    pub(super) const fn is_of_one(&self) -> bool {
        self.of_one
    }

    /// The input that settles the offer in a conversation with `job`; none when it changes nothing.
    pub(super) fn input_for(&self, job: &Job) -> Option<Input> {
        (!orch_core::offered(&job.tools, &job.tools_settled, &self.ready).is_empty()).then(|| {
            Input::OfferTools {
                owned: self.owned.clone(),
                ready: self.ready.clone(),
            }
        })
    }
}

impl<P: Ports> App<P> {
    /// The person's own servers that are on by themselves in a conversation of `owner` with `agent` (ADR 0046, amended
    /// 2026-12-30): all that are ready, or, for a Kombi whose form names some of them, those. None where the person is not
    /// the one who asks (an API key, a project's chat) and none with a cloud agent somebody else made, whose words decide
    /// what it does with them: there the person switches a server on.
    ///
    /// What cannot be read is no offer: a message is never refused for it.
    pub(super) async fn own_offer(
        &self,
        who: &impl Requester,
        owner: &UserId,
        agent: &AgentId,
    ) -> Option<OwnOffer> {
        if owner != who.user()
            || self.access(who).is_api_key()
            || !self.may_add_own(who)
            || is_somebody_elses(agent, owner)
        {
            return None;
        }
        let read = async {
            let OwnServers::Listed(servers) = self.list_own_tool_servers(who).await? else {
                return Ok(None);
            };
            if servers.is_empty() {
                return Ok(None);
            }
            let named = match &self.cfg.cloud_agents {
                Some(service) => service.tool_servers_of(agent.as_str()).await?,
                None => BTreeSet::new(),
            };
            let picks = servers
                .iter()
                .any(|s| named.iter().any(|id| id == s.id().as_str()));
            let id = |s: &OwnToolServer| s.id().as_str().to_owned();
            Ok::<_, AppError>(Some(OwnOffer {
                of_one: false,
                owned: servers.iter().map(id).collect(),
                ready: servers
                    .iter()
                    .filter(|s| s.reason().is_none())
                    .map(id)
                    .filter(|id| !picks || named.contains(id))
                    .collect(),
            }))
        };
        read.await.unwrap_or_else(|error| {
            tracing::warn!(
                class = ?error.class(),
                "a person's own servers could not be read: none is attached by itself"
            );
            None
        })
    }

    /// The servers `thread` has when its owner writes next: those attached, and those of their own that are on by
    /// themselves from that message on. What a screen shows of the thread's tools.
    pub async fn tools_next(&self, who: &impl Requester, thread: &ThreadRecord) -> Vec<String> {
        let mut tools = thread.job.tools.clone();
        let in_project = ProjectThreads::is_key(&thread.owner);
        let seat = match in_project {
            true => self.seat_of(who.user(), &thread.owner).await.ok(),
            false => None,
        };
        if in_project
            && seat
                .as_ref()
                .and_then(|seat| seat.own_servers(thread))
                .as_ref()
                != Some(who.user())
        {
            // attached while the chat was the person's alone, and of no use since others are in it
            tools.retain(|id| !is_own_server_id(id));
            return tools;
        }
        let by_themselves = match &seat {
            Some(seat) => seat.is_alone(),
            None => !in_project && thread.owner == *who.user() && !thread.has_outside_words(),
        };
        if thread.child_of.is_none()
            && by_themselves
            && let Some(offer) = self
                .own_offer(who, who.user(), &thread.target.agent_id)
                .await
        {
            tools.extend(orch_core::offered(
                &tools,
                &thread.job.tools_settled,
                &offer.ready,
            ));
            tools.sort();
        }
        tools
    }

    /// Whether `agent` is a cloud agent somebody else made that does not lead `thread`: one that was asked, or a member of
    /// its team. The servers of the thread's owner are not for it, whoever attached them.
    pub fn works_for_another(&self, thread: &ThreadRecord, agent: &AgentId) -> bool {
        *agent != thread.target.agent_id && is_somebody_elses(agent, &thread.owner)
    }

    /// The servers a person may attach, in the order the deployment lists them: what
    /// `GET /api/tool-servers` shows. It needs `thread.write`, as attaching does.
    ///
    /// # Errors
    /// [`AppError::Forbidden`] for a person whose roles do not grant `thread.write`.
    pub fn list_tool_servers(&self, who: &impl Requester) -> Result<&[ToolServerInfo], AppError> {
        if !self.access(who).has(Permission::ThreadWrite) {
            return Err(AppError::missing_permission(Permission::ThreadWrite));
        }
        Ok(&self.cfg.tool_servers)
    }

    /// Sets the MCP servers attached to one of the person's threads, in any state of the thread
    /// (ADR 0024): `servers` is the whole set they want, by id. What differs from the set the
    /// thread has is logged as `tools_attached` and `tools_detached`; the same set is left as it is
    /// with no event. The set applies to the next message sent to the agent. Returns the thread as
    /// it is afterwards.
    ///
    /// Anyone who may act on the thread (`thread.write`) may attach, the servers the deployment
    /// offers for the thread's agent, and the thread **owner's own** servers (ADR 0046, `u-` ids)
    /// that are `ready`; a thread that keeps a server the deployment no longer lists, or one of the
    /// person's that needs a new key, may keep it.
    ///
    /// # Errors
    /// [`AppError::NotFound`] for a thread that is not the person's, [`AppError::Forbidden`] without
    /// `thread.write`,
    /// [`AppError::Invalid`] for an id that is not one, and [`AppError::Unprocessable`] for a server
    /// that is unknown (a person's own server of somebody else's, one that does not exist and a
    /// deployment with people's servers off all read the same), not offered for the thread's agent,
    /// or more than [`MAX_ATTACHED_SERVERS`](orch_core::MAX_ATTACHED_SERVERS) servers. A server of
    /// the owner's that is not `ready` is [`UserToolRefusal::NotReady`](crate::UserToolRefusal::NotReady) (422 with a code);
    /// [`AppError::Store`] when the definitions cannot be read.
    pub async fn set_tools(
        &self,
        who: &impl Requester,
        id: ThreadId,
        servers: Vec<String>,
    ) -> Result<ThreadRecord, AppError> {
        let access = self.access(who);
        let (record, seat) = self.writable(&access, id).await?;
        // in a chat of a project, only the person who alone reads it, and only their own servers
        let owner = match &seat {
            None => record.owner.clone(),
            Some(seat) => seat.own_servers(&record).ok_or(AppError::NotFound)?,
        };
        if owner != *who.user() {
            return Err(AppError::NotFound);
        }
        // Attaching a server is for the agent that will use it (ADR 0045): a person who may no
        // longer use the thread's agent attaches nothing to it. Taking servers off is not
        // attaching, and a thread's owner can always do it.
        if servers
            .iter()
            .any(|server| !record.job.tools.contains(server))
        {
            self.may_invoke(&access, &record).await?;
        }
        let wanted = self
            .checked_tools(
                who,
                &owner,
                &record.target.agent_id,
                &record.job.tools,
                &servers,
            )
            .await?;
        // what they left off stays off: each server of their own they have now is settled by this choice
        let settled: Vec<String> = match self.list_own_tool_servers(who).await? {
            OwnServers::Listed(own) => own.iter().map(|s| s.id().as_str().to_owned()).collect(),
            _ => Vec::new(),
        };
        let known = |id: &String| record.job.tools_settled.contains(id);
        if wanted == record.job.tools && settled.iter().all(known) {
            return Ok(record);
        }
        let input = Input::SetTools {
            user: seat.map_or_else(|| who.user().clone(), |seat| seat.name()),
            servers: wanted,
            settled,
        };
        match self.apply(id, input, None, None, None).await? {
            ApplyOutcome::Applied { thread, .. } => Ok(thread),
            ApplyOutcome::Duplicate => Err(AppError::internal(
                "a tools change without an idempotency key was reported as a duplicate",
            )),
            ApplyOutcome::Fenced => Err(AppError::internal(
                "a commit without a lease was reported as fenced",
            )),
        }
    }

    /// Whether `agent` may reach what is its person's own from `thread`: nobody but the owner has written in it, nor in
    /// the thread its helper session came from, nor in any helper of theirs. The agent of all of them is one, and what a
    /// helper reads reaches its parent. A cloud agent somebody else made writes for its maker: where it leads the thread,
    /// an agent it asks may not. A thread the store cannot answer about may not.
    ///
    /// # Errors
    /// The store's failures.
    pub async fn is_the_owners_alone(
        &self,
        thread: &ThreadRecord,
        agent: &AgentId,
    ) -> Result<bool, AppError> {
        if *agent != thread.target.agent_id
            && is_somebody_elses(&thread.target.agent_id, &thread.owner)
        {
            return Ok(false);
        }
        let store = self.ports.store();
        let mut seen = BTreeSet::from([thread.id]);
        let mut top = thread.clone();
        while let Some(of) = &top.child_of {
            // a parent that is gone took what was known of its words with it
            let Some(parent) = store.get_thread(None, of.thread).await? else {
                return Ok(false);
            };
            if !seen.insert(parent.id) {
                break;
            }
            top = parent;
        }
        let mut read = BTreeSet::from([top.id]);
        let mut rest = vec![top];
        while let Some(next) = rest.pop() {
            if next.has_outside_words() {
                return Ok(false);
            }
            let children = store.child_threads(&next.owner, next.id).await?;
            // a full page may leave some out, and nothing is known of those
            if children.len() >= CHILD_PAGE {
                return Ok(false);
            }
            for child in children {
                if read.insert(child.id) {
                    rest.push(child);
                }
            }
        }
        Ok(true)
    }

    /// Whether the server `id` may be attached for `agent`: the deployment offers it for that
    /// agent, or does not list it at all (a thread keeps what it has).
    fn may_attach(&self, id: &str, agent: &AgentId) -> bool {
        self.cfg
            .tool_servers
            .iter()
            .find(|s| s.id == id)
            .is_none_or(|s| s.allows(agent))
    }

    /// `servers` as a thread's set, checked for a thread of `owner` talking to `agent` that has
    /// `current` attached: sorted and unique, each id of the right shape, no more than
    /// [`MAX_ATTACHED_SERVERS`], and every server that is **new** one the deployment lists for
    /// `agent`, or one of `owner`'s own that is `ready` (ADR 0046, decision 4: the thread's
    /// **owner** must own it, whoever asks). A server the thread has already is not checked again:
    /// a deployment that stopped listing it, or a server of the person's that needs a new key,
    /// leaves the thread its attachment, and a person can still detach it.
    ///
    /// The deployment's list is looked at first, so a deployment server whose id starts with `u-`
    /// (which the startup refuses while people's servers are on) is still its own with them off.
    /// A person's server has no list of agents: the restriction a deployment puts on one of its
    /// servers does not apply to it.
    pub(crate) async fn checked_tools(
        &self,
        who: &impl Requester,
        owner: &UserId,
        agent: &AgentId,
        current: &[String],
        servers: &[String],
    ) -> Result<Vec<String>, AppError> {
        let set = check_servers(servers).map_err(|e| match e {
            ToolsError::BadId(_) => AppError::Invalid(e.to_string()),
            ToolsError::TooMany => AppError::Unprocessable(e.to_string()),
        })?;
        for id in set.iter().filter(|id| !current.contains(id)) {
            match self.cfg.tool_servers.iter().find(|s| &s.id == id) {
                None if is_own_server_id(id) => {
                    self.check_own_attach(who, owner, id).await?;
                }
                None => {
                    return Err(AppError::Unprocessable(format!(
                        "no server `{id}` is offered for attaching"
                    )));
                }
                Some(server) if server.per_agent => {
                    return Err(AppError::Unprocessable(format!(
                        "the server `{id}` belongs to the cloud agent that names it and is not attached to a thread"
                    )));
                }
                Some(server) if !server.allows(agent) => {
                    return Err(AppError::Unprocessable(format!(
                        "the server `{id}` is not offered for the agent {agent}"
                    )));
                }
                Some(_) => {}
            }
        }
        Ok(set)
    }

    /// The servers of `tools` a fork made for `owner`, talking to `agent`, carries (ADR 0046,
    /// decision 4): those `agent` may use (`may_attach`), and of a person's own servers those
    /// `owner` owns. The rest are detached in the fork's first events, so the fork's log and its
    /// thread agree. A server the deployment no longer lists is kept: a thread keeps its
    /// attachments.
    pub(super) async fn carried_tools(
        &self,
        owner: &UserId,
        agent: &AgentId,
        tools: &[String],
        may_use_own: bool,
    ) -> Result<Vec<String>, AppError> {
        let mut kept = Vec::with_capacity(tools.len());
        for id in tools.iter().filter(|id| self.may_attach(id, agent)) {
            let listed = self.cfg.tool_servers.iter().any(|s| &s.id == id);
            if !listed && is_own_server_id(id) {
                // a person's own server goes with the fork only if its new owner owns it and may
                // still use servers of their own (`tools.user.add`, ADR 0046 decision 4)
                if !may_use_own || !self.owns_user_tool_server(owner, id).await? {
                    continue;
                }
            }
            kept.push(id.clone());
        }
        Ok(kept)
    }

    /// The servers of `ids` that `agent` is told are attached (`attached` of the `thread-tools/v1`
    /// message): those the deployment lists and offers for `agent`, in the order of their ids, at
    /// most [`MAX_ATTACHED_SERVERS`]. A server the deployment no longer lists is not told.
    pub fn attached_for(&self, agent: &AgentId, ids: &[String]) -> Vec<orch_core::AttachedServer> {
        let mut told: Vec<orch_core::AttachedServer> = self
            .cfg
            .tool_servers
            .iter()
            .filter(|s| ids.contains(&s.id) && s.allows(agent))
            .map(ToolServerInfo::told)
            .collect();
        told.sort_by(|a, b| a.id.cmp(&b.id));
        told.truncate(MAX_ATTACHED_SERVERS);
        told
    }

    /// The servers of `tools` that stay on a thread whose owner may not use servers of their own:
    /// the deployment's, whatever their ids look like, and nothing else. `None` when that is all
    /// of them.
    pub(super) fn without_own_servers(&self, tools: &[String]) -> Option<Vec<String>> {
        let kept: Vec<String> = tools
            .iter()
            .filter(|id| {
                !is_own_server_id(id) || self.cfg.tool_servers.iter().any(|s| &s.id == *id)
            })
            .cloned()
            .collect();
        (kept.len() != tools.len()).then_some(kept)
    }
}
