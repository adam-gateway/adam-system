//! The relay on the files people sent in a chat (ADR 0142): every agent of the chat has them as `chat-documents`, at the
//! chat's own address, also when somebody else has written there; a chat without a document has no such tools. The real
//! relay, the real MCP client over HTTP, and a `FakeToolServer` that lets nobody in who does not say which chat it is.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use std::time::Duration;

use orch_app::{AppConfig, ChatDocumentService, Inbound, NewThread, ToolServerInfo};
use orch_core::{AgentId, AgentTarget, Input, MessagePart, Origin, ThreadId, ThreadState, UserId};
use orch_ports::ToolServerEndpoint;
use orch_ports::memory::MemoryChatDocuments;
use orch_surface_thread_tools::{RelayError, RelayTools};
use orch_testsupport::{FakeToolServer, FakeToolServerOptions};
use orch_tools_mcp::McpToolClient;
use serde_json::json;
use support::*;

const ANN: &str = "ann-7";
const TOOL: &str = "chat-documents__echo";
const CHAT: ThreadId = ThreadId(uuid::Uuid::from_u128(0xf11e));

struct Rig {
    h: Harness,
    server: FakeToolServer,
}

fn servers(base: &str) -> Vec<(ToolServerInfo, ToolServerEndpoint)> {
    let mut info = ToolServerInfo::new("documents", "Documents");
    info.per_agent = true;
    let endpoint =
        ToolServerEndpoint::new("documents", base, Duration::from_secs(10)).with_person_stamp();
    vec![(info, endpoint)]
}

async fn rig(on: bool) -> Rig {
    let server = FakeToolServer::spawn(
        FakeToolServerOptions::default()
            .at_path(format!("/mcp/threads/{CHAT}"))
            .require_header("x-edge-verified", "1")
            .require_header("x-edge-thread", CHAT.to_string()),
    )
    .await;
    let base = server.url().replace(&format!("/threads/{CHAT}"), "");
    let servers = servers(&base);
    let cfg = AppConfig {
        tool_servers: vec![servers[0].0.clone()],
        chat_documents: on.then(|| ChatDocumentService::new(MemoryChatDocuments::new())),
        ..AppConfig::default()
    };
    let h = Harness::start_full(keys(), cfg, |app, config| {
        let relay = RelayTools::new(app.clone(), McpToolClient::new().unwrap(), servers).unwrap();
        config.with_provider(if on {
            relay.with_chat_documents("documents").unwrap()
        } else {
            relay
        })
    })
    .await;
    Rig { h, server }
}

impl Rig {
    /// Ann's chat, whose agent works. It carries a file of this type, when one is named.
    async fn chat(&self, media_type: Option<&str>) {
        let app = &self.h.app;
        let ann = UserId::new(ANN);
        let new = NewThread {
            title: None,
            target: AgentTarget {
                agent_id: AgentId::new("plain"),
                release: None,
            },
            text: "slow work".to_owned(),
        };
        app.create_thread_as(&ann, CHAT, new, Inbound::default())
            .await
            .unwrap();
        orch_testsupport::eventually("the agent is working", || async {
            let thread = app.get_thread(&ann, CHAT).await.unwrap();
            (thread.state == ThreadState::Working).then_some(())
        })
        .await;
        if let Some(media_type) = media_type {
            self.writes(ANN, media_type).await;
        }
    }

    /// `who` writes in the chat, with a file.
    async fn writes(&self, who: &str, media_type: &str) {
        let input = Input::UserMessage {
            parts: vec![MessagePart::File {
                sha256: "ab".repeat(32),
                size: 3,
                media_type: media_type.to_owned(),
                filename: Some("a.pdf".to_owned()),
            }],
            user: UserId::new(who),
            text: "read this".to_owned(),
            message_id: None,
            run_id: None,
            origin: Origin::Agui,
            catalog: None,
            mentions: Vec::new(),
            tier: None,
            tier_cap: None,
            network: orch_core::NetworkPin::default(),
            locale: None,
            pick: None,
            signed_prompt: None,
            client: None,
            subject: None,
            edge: None,
        };
        self.h
            .app
            .apply(CHAT, input, None, None, None)
            .await
            .unwrap();
    }

    /// Whether the chat's agent has the tool, and whether a call of it went through.
    async fn reads(&self) -> (bool, bool) {
        let record = self.h.app.thread_for_tools(CHAT).await.unwrap().unwrap();
        let mut claims = claims(CHAT, "plain");
        claims.job = record.job.number;
        let client = connect(&self.h.url(CHAT), &token(&keys(), &claims)).await;
        let listed = tool_names(&client).await.iter().any(|n| n == TOOL);
        let called = try_call(&client, TOOL, json!({"text": "a page"})).await;
        (listed, called.is_ok_and(|outcome| !outcome.is_error))
    }
}

#[tokio::test]
async fn the_agent_of_a_chat_reads_its_files_at_the_chats_address() {
    let r = rig(true).await;
    r.chat(Some("application/pdf")).await;
    assert_eq!(r.reads().await, (true, true));
    // somebody else writes in the chat: they see its files, and so does the agent
    r.writes("ben-8", "text/plain").await;
    assert_eq!(r.reads().await, (true, true));
    assert!(r.server.refused().is_empty());
    for request in r.server.seen() {
        assert_eq!(request.header("x-edge-sub"), Some(ANN));
        assert_eq!(request.header("x-edge-agent"), Some("plain"));
        assert_eq!(request.header("x-edge-project"), None);
        assert_eq!(request.bearer, None);
    }
}

#[tokio::test]
async fn a_chat_with_no_document_has_no_such_tools() {
    for media_type in [None, Some("image/png")] {
        let r = rig(true).await;
        r.chat(media_type).await;
        let (listed, _) = r.reads().await;
        assert!(!listed, "{media_type:?}");
    }
    let r = rig(false).await;
    r.chat(Some("application/pdf")).await;
    assert_eq!(r.reads().await, (false, false));
    assert!(r.server.seen().is_empty());
}

#[tokio::test]
async fn a_server_that_could_not_serve_a_chat_is_refused() {
    let r = rig(false).await;
    let relay = |servers| RelayTools::new(r.h.app.clone(), McpToolClient::new().unwrap(), servers);
    let mut plain = servers("http://documents/mcp");
    plain[0].1.person_stamp = false;
    let mut taken = servers("http://documents/mcp");
    taken.push((
        ToolServerInfo::new("chat-documents", "Mine"),
        ToolServerEndpoint::new("chat-documents", "http://a/mcp", Duration::from_secs(1)),
    ));
    for (list, id) in [
        (servers("http://documents/mcp"), "other"),
        (plain, "documents"),
        (taken, "documents"),
    ] {
        let refused = relay(list).unwrap().with_chat_documents(id).unwrap_err();
        assert_eq!(refused, RelayError::BadChatServer(id.to_owned()));
    }
}
