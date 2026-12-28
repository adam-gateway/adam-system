//! A changed deployment written to the cloud agents made before it (`cloudAgents.updateExisting`): which agents
//! are written, when, and what a write never changes.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use orch_app::{
    AppConfig, CloudAgentDraw, CloudAgentRefresh, CloudAgentService, CloudAgentSettings,
    KillSwitchSettings,
};
use orch_core::{
    CloudAgentForm, CloudAgentId, CloudAgentKind, CloudAgentOffer, SkillLimits, Timestamp, UserId,
};
use orch_ports::memory::{FixedTier, MemoryCloudAgentStore, MemoryCloudAgents, MemoryPersonBlocks};
use orch_ports::testkit::cloud_agent_store::form;
use orch_ports::{
    AgentOwner, BlockId, CloudAgentStore, CloudAgents, NewBlock, PersonBlocks as _, Principal,
    StoredCloudAgent,
};
use support::*;

struct Rig {
    refresh: CloudAgentRefresh,
    service: CloudAgentService,
    rows: MemoryCloudAgentStore,
    platform: MemoryCloudAgents,
}

fn person(n: u8) -> UserId {
    UserId::new(&format!("person-{n}"))
}

fn rig() -> Rig {
    let (rows, platform) = (MemoryCloudAgentStore::new(), MemoryCloudAgents::new());
    platform.set_deployment("image-1");
    let offer = CloudAgentOffer {
        kinds: [CloudAgentKind::Folder].into(),
        models: ["m1".to_owned()].into(),
        tool_servers: ["websearch".to_owned()].into(),
        github: Default::default(),
        files: Default::default(),
        per_agent_tool_servers: Default::default(),
        skills: SkillLimits::default(),
    };
    Rig {
        refresh: CloudAgentRefresh::new(rows.clone(), platform.clone()),
        service: CloudAgentService::new(
            rows.clone(),
            platform.clone(),
            FixedTier(None),
            CloudAgentSettings::new(offer, None),
        ),
        rows,
        platform,
    }
}

impl Rig {
    /// An agent made through the service.
    async fn made(&self, n: u8) -> CloudAgentId {
        let draw = CloudAgentDraw {
            now: Timestamp::from_second(1_790_000_000).unwrap(),
            entropy: [n; 16],
        };
        let who = Principal::of(person(n));
        let made = self.service.create(&who, None, &form("A"), draw).await;
        made.unwrap().id
    }
    /// An agent of a release before the digest was kept.
    async fn older(&self, n: u8) -> CloudAgentId {
        let owner = AgentOwner::of(&person(n));
        let id = CloudAgentId::new(owner.as_str(), "older0").unwrap();
        let account = orch_core::AccountId::of_user(&person(n)).unwrap();
        let at = Timestamp::from_second(1).unwrap();
        let form = form("Old");
        self.rows.insert(&person(n), &id, &form, at).await.unwrap();
        self.platform
            .create(&owner, &account, &id, &form, None)
            .await
            .unwrap();
        id
    }
    async fn pass(&self, n: u8) {
        self.refresh
            .person(&person(n), Duration::ZERO)
            .await
            .unwrap();
    }
    async fn row(&self, n: u8) -> StoredCloudAgent {
        self.rows.list(&person(n)).await.unwrap().remove(0)
    }
    async fn save(&self, n: u8, id: &CloudAgentId, form: &CloudAgentForm) {
        let who = Principal::of(person(n));
        self.service.update(&who, id.as_str(), form).await.unwrap();
    }
}

#[tokio::test]
async fn a_sleeping_agent_gets_a_changed_deployment_once_and_a_way_back_is_the_same() {
    let r = rig();
    let id = r.made(1).await;
    r.platform.set_asleep(&id, true);
    r.pass(1).await;
    assert!(r.platform.refreshed().is_empty(), "nothing changed");

    let before = r.row(1).await;
    r.platform.set_deployment("image-2");
    r.pass(1).await;
    r.pass(1).await;
    assert_eq!(r.platform.refreshed().len(), 1, "once for one change");
    let after = r.row(1).await;
    assert_eq!((after.form, after.id), (before.form, before.id));

    // The bad version goes: the older one is a change like any other.
    r.platform.set_deployment("image-1");
    r.pass(1).await;
    assert_eq!(r.platform.refreshed().len(), 2);
    assert_eq!(r.row(1).await.written, before.written);
}

#[tokio::test]
async fn an_agent_in_use_waits_until_it_sleeps() {
    let r = rig();
    let id = r.made(1).await;
    r.platform.set_deployment("image-2");
    r.pass(1).await;
    assert!(r.platform.refreshed().is_empty());
    r.platform.set_asleep(&id, true);
    r.pass(1).await;
    assert_eq!(r.platform.refreshed(), [id]);
}

#[tokio::test]
async fn the_first_write_of_an_older_row_lifts_a_stop_and_no_later_one_does() {
    let r = rig();
    let id = r.older(1).await;
    r.platform.stop(&id);
    // A save in between keeps the stop, and leaves the lift to the pass.
    r.save(1, &id, &form("Saved")).await;
    assert!(r.platform.is_stopped(&id));
    assert_eq!(r.row(1).await.written, None);

    r.pass(1).await;
    assert!(!r.platform.is_stopped(&id));
    assert_eq!(r.row(1).await.form.title, "Saved");

    r.platform.stop(&id);
    r.pass(1).await;
    r.platform.set_deployment("image-2");
    r.pass(1).await;
    assert_eq!(r.platform.refreshed().len(), 2, "it was written");
    assert!(r.platform.is_stopped(&id), "and it is still stopped");
}

#[tokio::test]
async fn a_stop_of_an_agent_made_with_a_digest_is_never_lifted() {
    let r = rig();
    let id = r.made(1).await;
    r.platform.stop(&id);
    r.platform.set_deployment("image-2");
    r.pass(1).await;
    assert_eq!(r.platform.refreshed().len(), 1);
    assert!(r.platform.is_stopped(&id));
}

#[tokio::test]
async fn a_save_is_not_written_a_second_time() {
    let r = rig();
    let id = r.made(1).await;
    r.platform.set_asleep(&id, true);
    r.platform.set_deployment("image-2");
    r.save(1, &id, &form("Saved")).await;
    r.pass(1).await;
    assert!(r.platform.refreshed().is_empty());
}

#[tokio::test]
async fn a_failed_write_keeps_the_old_digest_and_the_next_pass_tries_again() {
    let r = rig();
    let id = r.made(1).await;
    r.platform.set_asleep(&id, true);
    r.platform.set_deployment("image-2");
    let before = r.row(1).await.written;
    r.platform.set_unavailable(true);
    r.pass(1).await;
    assert_eq!(r.row(1).await.written, before);
    r.platform.set_unavailable(false);
    r.pass(1).await;
    assert_eq!(r.platform.refreshed(), [id]);
}

#[tokio::test]
async fn two_replicas_at_once_write_an_agent_once() {
    let r = rig();
    let id = r.made(1).await;
    r.platform.set_asleep(&id, true);
    r.platform.set_deployment("image-2");
    tokio::join!(r.pass(1), r.pass(1));
    assert_eq!(r.platform.refreshed(), [id]);
}

#[tokio::test]
async fn the_agents_of_a_blocked_person_are_left_until_the_block_is_lifted() {
    let r = rig();
    let blocks = MemoryPersonBlocks::default();
    let (blocked, free) = (r.older(1).await, r.older(2).await);
    r.platform.stop(&blocked);
    r.platform.stop(&free);
    blocks
        .block(&NewBlock {
            id: BlockId(uuid::Uuid::now_v7()),
            person: person(1),
            by: UserId::new("operator"),
            at: Timestamp::from_second(1_790_000_000).unwrap(),
            reason: "mining".to_owned(),
        })
        .await
        .unwrap();
    let w = World::new();
    let app: Arc<TestApp> = w.app_with(AppConfig {
        kill_switch: Some(KillSwitchSettings::new(blocks.clone())),
        cloud_agent_refresh: Some(r.refresh.clone()),
        ..AppConfig::default()
    });
    app.refresh_cloud_agents(Duration::ZERO).await;
    assert_eq!(r.platform.refreshed(), std::slice::from_ref(&free));
    assert!(r.platform.is_stopped(&blocked));
    assert_eq!(r.row(1).await.written, None);
}
