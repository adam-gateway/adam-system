//! Which Kombi an event is for.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::collections::BTreeSet;

use jiff::Timestamp;
use orch_core::{AgentId, CloudAgentForm, CloudAgentId, CloudAgentKind, UserId};
use orch_github_apps::{KombiTargets, OwnKombis};
use orch_ports::memory::MemoryCloudAgentStore;
use orch_ports::{CloudAgentStore, Decision, GithubEvent, GithubTargets};

fn event(kombi: Option<&str>, label: Option<&str>) -> GithubEvent {
    GithubEvent {
        hook: "h".to_owned(),
        delivery: "d".to_owned(),
        event: "issues".to_owned(),
        action: Some("labeled".to_owned()),
        decision: Decision::Start,
        key: "gh-issue:1#1".to_owned(),
        repository: "o/r".to_owned(),
        number: Some(1),
        sender: Some("carol".to_owned()),
        association: Some("COLLABORATOR".to_owned()),
        url: None,
        owner: "alice".to_owned(),
        untrusted: None,
        head_sha: None,
        label: label.map(str::to_owned),
        kombi: kombi.map(str::to_owned),
        happened: None,
    }
}

async fn agent(t: &dyn GithubTargets, e: &GithubEvent) -> Option<String> {
    t.target(e).await.unwrap().map(|t| t.agent.0)
}

#[tokio::test]
async fn an_app_made_for_a_kombi_is_that_kombis_whatever_the_label_says() {
    let t = KombiTargets::new("kombi", Some(AgentId::new("coder")));
    assert_eq!(
        agent(&t, &event(Some("reviewer"), Some("kombi:other")))
            .await
            .as_deref(),
        Some("reviewer")
    );
}

#[tokio::test]
async fn the_label_picks_among_the_kombis_of_an_app_made_for_the_person() {
    let t = KombiTargets::new("kombi", Some(AgentId::new("coder")));
    assert_eq!(
        agent(&t, &event(None, Some("Kombi:Docs-Bot")))
            .await
            .as_deref(),
        Some("docs-bot")
    );
    assert_eq!(
        agent(&t, &event(None, Some("kombi"))).await.as_deref(),
        Some("coder")
    );
    assert_eq!(
        agent(&t, &event(None, None)).await.as_deref(),
        Some("coder")
    );
}

#[tokio::test]
async fn a_label_that_is_not_an_agent_name_falls_back_and_no_default_means_no_target() {
    let t = KombiTargets::new("kombi", None);
    assert_eq!(agent(&t, &event(None, Some("kombi:../x"))).await, None);
    assert_eq!(agent(&t, &event(None, Some("kombi:A B"))).await, None);
    let t = KombiTargets::new("kombi", Some(AgentId::new("coder")));
    assert_eq!(
        agent(&t, &event(None, Some("kombi:A B"))).await.as_deref(),
        Some("coder")
    );
}

/// The Kombis of alice (three) and of ben (one), over the default agent `coder`.
async fn own() -> (OwnKombis<MemoryCloudAgentStore>, MemoryCloudAgentStore) {
    let store = MemoryCloudAgentStore::new();
    let rows = [
        (
            "alice",
            "k-aaaaaaaaaaaaaaaaaaaaaaaa-writer",
            CloudAgentKind::Folder,
            "Writer",
            1,
        ),
        (
            "alice",
            "k-aaaaaaaaaaaaaaaaaaaaaaaa-first1",
            CloudAgentKind::Coder,
            "CrateStack Coder",
            2,
        ),
        (
            "alice",
            "k-aaaaaaaaaaaaaaaaaaaaaaaa-second",
            CloudAgentKind::Coder,
            "Release  notes (v2)",
            3,
        ),
        (
            "ben",
            "k-bbbbbbbbbbbbbbbbbbbbbbbb-coder1",
            CloudAgentKind::Coder,
            "Ben's own",
            0,
        ),
    ];
    for (owner, id, kind, title, at) in rows {
        let form = CloudAgentForm {
            kind,
            title: title.to_owned(),
            description: String::new(),
            instructions: "You help.".to_owned(),
            model: "m1".to_owned(),
            tool_servers: BTreeSet::new(),
            skills: Vec::new(),
            role: None,
            tool_bindings: None,
            github: None,
            one_chat: None,
            keep_files_days: None,
            compaction: None,
            compaction_keep: None,
            removed_github_call: orch_core::IgnoredKey,
        };
        store
            .insert(
                &UserId::new(owner),
                &CloudAgentId::parse(id).unwrap(),
                &form,
                Timestamp::from_second(at).unwrap(),
            )
            .await
            .unwrap();
    }
    let inner = KombiTargets::new("kombi", Some(AgentId::new("coder")));
    (OwnKombis::new(inner, store.clone()), store)
}

#[tokio::test]
async fn without_a_name_the_persons_first_kombi_with_a_computer_gets_the_event() {
    let (t, _) = own().await;
    for label in [None, Some("kombi")] {
        assert_eq!(
            agent(&t, &event(None, label)).await.as_deref(),
            Some("k-aaaaaaaaaaaaaaaaaaaaaaaa-first1"),
            "{label:?}"
        );
    }
}

#[tokio::test]
async fn a_label_names_a_kombi_by_its_title_or_its_id() {
    let (t, _) = own().await;
    for (label, wanted) in [
        (
            "kombi:release-notes-v2",
            "k-aaaaaaaaaaaaaaaaaaaaaaaa-second",
        ),
        (
            "kombi:Release Notes v2",
            "k-aaaaaaaaaaaaaaaaaaaaaaaa-second",
        ),
        (
            "Kombi:CrateStack-Coder",
            "k-aaaaaaaaaaaaaaaaaaaaaaaa-first1",
        ),
        (
            "kombi:k-aaaaaaaaaaaaaaaaaaaaaaaa-second",
            "k-aaaaaaaaaaaaaaaaaaaaaaaa-second",
        ),
        // Named, so the person's choice stands although it runs no commands.
        ("kombi:writer", "k-aaaaaaaaaaaaaaaaaaaaaaaa-writer"),
        // No Kombi of that name: an agent's id, under the agent rules of the thread.
        ("kombi:docs-bot", "docs-bot"),
        // Neither.
        ("kombi:", "coder"),
        ("kombi:()", "coder"),
    ] {
        assert_eq!(
            agent(&t, &event(None, Some(label))).await.as_deref(),
            Some(wanted),
            "{label}"
        );
    }
}

#[tokio::test]
async fn another_persons_kombi_is_not_found_by_its_title() {
    let (t, _) = own().await;
    assert_eq!(
        agent(&t, &event(None, Some("kombi:ben-s-own")))
            .await
            .as_deref(),
        Some("ben-s-own"),
        "an agent id nobody has, not ben's Kombi"
    );
}

#[tokio::test]
async fn a_kombis_own_app_reads_no_rows_and_a_person_without_kombis_has_the_default() {
    let (t, store) = own().await;
    let mut stranger = event(None, None);
    stranger.owner = "carol".to_owned();
    assert_eq!(agent(&t, &stranger).await.as_deref(), Some("coder"));
    store.set_unavailable(true);
    assert_eq!(
        agent(
            &t,
            &event(
                Some("k-aaaaaaaaaaaaaaaaaaaaaaaa-second"),
                Some("kombi:writer")
            )
        )
        .await
        .as_deref(),
        Some("k-aaaaaaaaaaaaaaaaaaaaaaaa-second")
    );
    // The inbox worker tries again: an event is never sent to the wrong Kombi because the rows were away.
    assert!(t.target(&event(None, None)).await.is_err());
}
