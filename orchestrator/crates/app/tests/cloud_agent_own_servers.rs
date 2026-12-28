//! A person's own MCP servers in the form of their cloud agent (ADR 0046, ADR 0131): the offer names them,
//! the form takes them, and a new thread with the agent starts with them attached. They stay the person's: somebody
//! else who talks to the agent, and a call from GitHub, never get them.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use orch_app::{
    AgentDirectory, AgentEntry, App, AppConfig, AppError, CloudAgentRefusal, CloudAgentService,
    CloudAgentSettings, Creation, Inbound, NewThread, Permission, Policy, RoleGrant,
    ToolServerInfo,
};
use orch_core::{
    AgentId, AgentTarget, CloudAgentForm, CloudAgentId, CloudAgentKind, CloudAgentOffer, HookEvent,
    HookOrigin, SkillLimits, ThreadId, Timestamp, UserId,
};
use orch_ports::memory::{
    FixedTier, MemoryCloudAgentStore, MemoryCloudAgents, MemoryPendingAuthorizations, MemoryStore,
    MemoryUserToolServers, MemoryWakeup, ScriptedAgent, SeqIds,
};
use orch_ports::{
    AgentEndpoint, CloudAgentStore, CredentialBroker, CredentialError, CredentialLease,
    CredentialRef, EgressPolicy, FixedRegistry, IdGen, KeepsCredentials, NoArtifacts, NoBroker,
    NoModel, OAuthStart, OAuthState, PortSet, Principal, RedirectUri, RefuseAll, Role, SystemClock,
    ToolSecret, UserAuth, UserToolServer, UserToolServerId, UserToolServerState,
    UserToolServerStore, UserTools,
};

/// A cloud agent of Alice's that the agents' list knows, so that threads can be made with it.
const HELPER: &str = "k-000000000000000000000001-aaaaaa";

/// A broker that does nothing: every call is refused. Attaching must not need it.
#[derive(Clone, Default)]
struct IdleBroker;

impl From<NoBroker> for IdleBroker {
    fn from(_: NoBroker) -> Self {
        IdleBroker
    }
}

impl KeepsCredentials for IdleBroker {}

fn idle() -> CredentialError {
    CredentialError::unavailable("the test broker does nothing")
}

impl CredentialBroker for IdleBroker {
    async fn store(
        &self,
        _owner: &UserId,
        _server: &UserToolServerId,
        _material: &ToolSecret,
    ) -> Result<CredentialRef, CredentialError> {
        Err(idle())
    }

    async fn begin_oauth(
        &self,
        _owner: &UserId,
        _server: &UserToolServerId,
        _redirect: &RedirectUri,
    ) -> Result<OAuthStart, CredentialError> {
        Err(idle())
    }

    async fn complete_oauth(
        &self,
        _owner: &UserId,
        _server: &UserToolServerId,
        _state: &OAuthState,
        _code: &ToolSecret,
        _iss: Option<&str>,
    ) -> Result<CredentialRef, CredentialError> {
        Err(idle())
    }

    async fn lease(
        &self,
        _owner: &UserId,
        _server: &UserToolServerId,
    ) -> Result<CredentialLease, CredentialError> {
        Err(idle())
    }

    async fn revoke(
        &self,
        _owner: &UserId,
        _server: &UserToolServerId,
    ) -> Result<(), CredentialError> {
        Err(idle())
    }
}

type Bundle = UserTools<MemoryUserToolServers, IdleBroker, MemoryPendingAuthorizations>;
type Stack = PortSet<
    MemoryStore,
    MemoryWakeup,
    ScriptedAgent,
    SystemClock,
    SeqIds,
    NoModel,
    FixedRegistry,
    RefuseAll,
    NoArtifacts,
    Bundle,
>;

fn principal(email: &str, roles: &[&str]) -> Principal {
    Principal {
        roles: roles.iter().map(|r| Role::new(*r)).collect(),
        ..Principal::of(UserId::new(email))
    }
}

/// Alice and Bob may use servers of their own (`tools.user.add`).
fn alice() -> Principal {
    principal("alice", &["user", "maker"])
}
fn bob() -> Principal {
    principal("bob", &["user", "maker"])
}
/// Alice after her operator took `tools.user.add` away.
fn alice_revoked() -> Principal {
    principal("alice", &["user"])
}

struct Rig {
    app: Arc<App<Stack>>,
    servers: MemoryUserToolServers,
    rows: MemoryCloudAgentStore,
    ids: SeqIds,
}

fn rig() -> Rig {
    let servers = MemoryUserToolServers::new();
    let ids = SeqIds::default();
    let rows = MemoryCloudAgentStore::new();
    let directory = AgentDirectory::new(vec![AgentEntry {
        endpoint: AgentEndpoint::a2a(
            AgentId::new(HELPER),
            "https://helper.example.com/.well-known/agent-card.json".to_owned(),
            None,
        ),
        name: "Helper".to_owned(),
    }]);
    let offer = CloudAgentOffer {
        kinds: BTreeSet::from([CloudAgentKind::Folder]),
        models: BTreeSet::from(["m1".to_owned()]),
        tool_servers: BTreeSet::from(["docs".to_owned()]),
        github: Default::default(),
        files: Default::default(),
        per_agent_tool_servers: Default::default(),
        skills: SkillLimits::default(),
    };
    let policy = Policy::new(
        BTreeMap::from([
            (Role::new("user"), RoleGrant::user()),
            (
                Role::new("maker"),
                RoleGrant {
                    permissions: [Permission::ToolsUserAdd].into_iter().collect(),
                    ..RoleGrant::none()
                },
            ),
        ]),
        Some(Role::new("user")),
    )
    .unwrap();
    let app = App::new(
        PortSet {
            store: MemoryStore::new(),
            wakeup: MemoryWakeup::new(),
            agents: ScriptedAgent::new(),
            clock: SystemClock,
            ids: ids.clone(),
            model: NoModel,
            auth: RefuseAll,
            registry: directory.fixed_registry(),
            artifacts: NoArtifacts,
            user_tools: Bundle::full(
                EgressPolicy::new(),
                servers.clone(),
                IdleBroker,
                MemoryPendingAuthorizations::new(),
            ),
            files: orch_ports::NoPersonFiles,
        },
        directory,
        AppConfig {
            policy,
            tool_servers: vec![ToolServerInfo::new("docs", "Docs")],
            cloud_agents: Some(CloudAgentService::new(
                rows.clone(),
                MemoryCloudAgents::new(),
                FixedTier(None),
                CloudAgentSettings::new(offer, None),
            )),
            ..AppConfig::default()
        },
    )
    .unwrap();
    Rig {
        app: Arc::new(app),
        servers,
        rows,
        ids,
    }
}

fn form(tool_servers: &[&str]) -> CloudAgentForm {
    CloudAgentForm {
        kind: CloudAgentKind::Folder,
        title: "Helper".to_owned(),
        description: "One line".to_owned(),
        instructions: "You help.\n".to_owned(),
        model: "m1".to_owned(),
        tool_servers: tool_servers.iter().map(|s| (*s).to_owned()).collect(),
        skills: Vec::new(),
        role: None,
        tool_bindings: None,
        github: None,
        one_chat: None,
        keep_files_days: None,
        compaction: None,
        compaction_keep: None,
        removed_github_call: orch_core::IgnoredKey,
    }
}

impl Rig {
    async fn server(&self, owner: &Principal, state: UserToolServerState) -> String {
        let id = UserToolServerId::generate();
        let target = EgressPolicy::new()
            .check_url("https://mcp.example.com/mcp")
            .unwrap();
        let mut server = UserToolServer::new(id.clone(), "Tracker", &target, UserAuth::Bearer)
            .unwrap()
            .with_state(state);
        if state == UserToolServerState::Connected {
            server = server.with_credential(CredentialRef::new("cred-1").unwrap());
        }
        self.servers.insert(&owner.user, &server).await.unwrap();
        id.as_str().to_owned()
    }

    /// [`HELPER`] with `servers` in its form.
    async fn helper(&self, servers: &[&str]) {
        let at: Timestamp = "2026-12-28T10:00:00Z".parse().unwrap();
        self.rows
            .insert(
                &alice().user,
                &CloudAgentId::parse(HELPER).unwrap(),
                &form(servers),
                at,
            )
            .await
            .unwrap();
    }

    /// What a new thread of `who` with [`HELPER`] starts with, sorted.
    async fn attached(&self, who: &Principal, inbound: Inbound) -> Vec<String> {
        let made = self
            .app
            .create_thread_as(
                who,
                ThreadId(self.ids.new_id()),
                NewThread {
                    title: None,
                    target: AgentTarget {
                        agent_id: AgentId::new(HELPER),
                        release: None,
                    },
                    text: "echo hello".to_owned(),
                },
                inbound,
            )
            .await
            .unwrap();
        let Creation::Created { thread, .. } = made else {
            panic!("the id was new");
        };
        let mut tools = thread.job.tools.clone();
        tools.sort();
        tools
    }
}

fn sorted(ids: &[&str]) -> Vec<String> {
    let mut ids: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
    ids.sort();
    ids
}

#[tokio::test]
async fn the_offer_names_the_persons_own_servers_after_the_deployments() {
    let rig = rig();
    let mine = rig.server(&alice(), UserToolServerState::Connected).await;
    rig.server(&bob(), UserToolServerState::Connected).await;

    let offer = rig.app.cloud_agent_offer_for(&alice()).await.unwrap();
    let named: Vec<_> = offer
        .tool_servers
        .iter()
        .map(|s| (s.id.as_str(), s.name.as_str(), s.per_agent))
        .collect();
    assert_eq!(named.len(), 2, "{named:?}");
    assert_eq!(named[1], (mine.as_str(), "Tracker", false));

    let offer = rig
        .app
        .cloud_agent_offer_for(&alice_revoked())
        .await
        .unwrap();
    assert_eq!(offer.tool_servers.len(), 1);
}

#[tokio::test]
async fn a_form_takes_the_makers_own_server_and_nobody_elses() {
    let rig = rig();
    let mine = rig.server(&alice(), UserToolServerState::Connected).await;
    let bobs = rig.server(&bob(), UserToolServerState::Connected).await;

    let made = rig
        .app
        .create_cloud_agent(&alice(), None, &form(&["docs", &mine]))
        .await
        .unwrap();
    for (who, servers) in [(alice(), &bobs), (alice_revoked(), &mine)] {
        let refused = rig
            .app
            .update_cloud_agent(&who, made.id.as_str(), &form(&[servers]))
            .await;
        assert!(
            matches!(
                refused,
                Err(AppError::CloudAgent(CloudAgentRefusal::Invalid(_)))
            ),
            "{refused:?}"
        );
    }

    // a server that was deleted is not shown, so the form can be saved again
    let id = UserToolServerId::parse(&mine).unwrap();
    rig.servers.delete(&alice().user, &id, None).await.unwrap();
    let listed = rig.app.list_my_cloud_agents(&alice()).await.unwrap();
    let shown: Vec<_> = listed[0].tool_servers.iter().map(String::as_str).collect();
    assert_eq!(shown, ["docs"]);
}

#[tokio::test]
async fn a_new_thread_starts_with_the_servers_of_the_agents_form() {
    let rig = rig();
    let ready = rig.server(&alice(), UserToolServerState::Connected).await;
    // one that needs a new sign-in does not stop the chat from starting
    let unsigned = rig.server(&alice(), UserToolServerState::NeedsReauth).await;
    rig.helper(&["docs", &ready, &unsigned]).await;

    assert_eq!(
        rig.attached(&alice(), Inbound::default()).await,
        sorted(&["docs", &ready, &unsigned])
    );
}

#[tokio::test]
async fn the_makers_own_servers_reach_nobody_else() {
    let rig = rig();
    let mine = rig.server(&alice(), UserToolServerState::Connected).await;
    rig.helper(&["docs", &mine]).await;

    assert_eq!(rig.attached(&bob(), Inbound::default()).await, ["docs"]);
    assert_eq!(
        rig.attached(&alice_revoked(), Inbound::default()).await,
        ["docs"]
    );
    // a call from GitHub: the words are a stranger's
    let hook = Inbound {
        hook: Some(HookOrigin {
            repository: "o/r".to_owned(),
            number: Some(1),
            event: HookEvent::of_github_event("issue_comment"),
            limit_key: None,
        }),
        ..Inbound::default()
    };
    assert_eq!(rig.attached(&alice(), hook).await, ["docs"]);
}

#[tokio::test]
async fn the_servers_of_the_form_stop_at_the_most_a_thread_takes() {
    let rig = rig();
    let mut ids = Vec::new();
    for _ in 0..20 {
        ids.push(rig.server(&alice(), UserToolServerState::Connected).await);
    }
    rig.helper(&ids.iter().map(String::as_str).collect::<Vec<_>>())
        .await;
    assert_eq!(rig.attached(&alice(), Inbound::default()).await.len(), 16);
}
