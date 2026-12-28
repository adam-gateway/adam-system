//! An API key of the edge in a person's chats (ADR 0141), over the real router and the real edge adapter: which calls each
//! scope opens, what a run by a key may hold, and the statement that goes with its messages in place of a signature.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use ciborium::Value as Cbor;
use orch_ports::KeyPayerError;
use orch_ports::memory::Call;
use serde_json::{Value, json};
use support::*;

const ANA: &str = "3b1d7e52-6a40-4c18-9f0e-a1c2d3e4f5a1";
const BEN: &str = "3b1d7e52-6a40-4c18-9f0e-a1c2d3e4f5b2";
const PHONE: &str = "dev-1";
const KEY: &str = "key_a1";
const ALL: &str = "chats:read chats:write chats:delete";

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Who calls, as the edge stamps it.
#[derive(Clone, Copy)]
enum Who<'a> {
    Device(&'a str, &'a str),
    Key(&'a str, &'a str),
}

const ANAS_PHONE: Who<'_> = Who::Device(ANA, PHONE);
const ANAS_KEY: Who<'_> = Who::Key(ANA, ALL);

fn stamped(
    req: orch_rpc::testing::RequestBuilder,
    who: Who<'_>,
) -> orch_rpc::testing::RequestBuilder {
    let (person, kind) = match who {
        Who::Device(person, _) => (person, "phone"),
        Who::Key(person, _) => (person, "key"),
    };
    let req = req
        .header("X-Edge-Verified", "1")
        .header("X-Edge-Sub", person)
        .header("X-Account-Id", person)
        .header("X-Edge-Kind", kind);
    match who {
        Who::Device(_, device) => req.header("X-Edge-Device", device),
        Who::Key(_, scope) => req
            .header("X-Api-Key-Id", KEY)
            .header("X-Edge-Scope", scope),
    }
}

/// What `person` signs on `device` so that `key` may use `limit` a month.
fn signed(key: &str, person: &str, device: &str, revision: u64) -> String {
    signed_until(key, person, device, revision, now() + 90 * 86_400)
}

fn signed_until(key: &str, person: &str, device: &str, revision: u64, end: u64) -> String {
    let int = |n: u64| Cbor::Integer(n.into());
    let text = |t: &str| Cbor::Text(t.to_owned());
    let payload = Cbor::Array(vec![
        text("key-pledge/v1"),
        text(key),
        text(person),
        text(device),
        int(revision),
        int(end),
        int(5_000_000),
        text("EUR"),
    ]);
    let mut bytes = Vec::new();
    ciborium::into_writer(&payload, &mut bytes).unwrap();
    cose_of(now(), &bytes)
}

struct Keys {
    h: Harness,
}

impl Keys {
    async fn start() -> Self {
        Keys {
            h: Harness::start_parts(true).await,
        }
    }

    async fn call(&self, who: Who<'_>, method: &str, path: &str, body: Option<Value>) -> Resp {
        let url = self.h.url(path);
        let req = match method {
            "GET" => self.h.client.get(url),
            "PUT" => self.h.client.put(url),
            "DELETE" => self.h.client.delete(url),
            _ => self.h.client.post(url),
        };
        let mut req = stamped(req, who);
        if let Some(body) = body {
            req = req.json(&body);
        }
        resp_of(req.send().await.unwrap()).await
    }

    async fn sign(&self, who: Who<'_>, statement: &str) -> Resp {
        self.sign_for(who, KEY, statement).await
    }

    async fn sign_for(&self, who: Who<'_>, key: &str, statement: &str) -> Resp {
        let path = format!("/api/me/key-pledges/{key}");
        let body = json!({"statement": statement});
        self.call(who, "PUT", &path, Some(body)).await
    }

    async fn signs(&self) -> String {
        let statement = signed(KEY, ANA, PHONE, now());
        let kept = self.sign(ANAS_PHONE, &statement).await;
        assert_eq!(kept.status, 200, "{:?}", kept.json());
        statement
    }

    async fn post_run(&self, who: Who<'_>, body: &Value) -> reqwest::Response {
        let req = self.h.client.post(self.h.url("/agui/agents/plain"));
        let req = stamped(req.header("Accept", "text/event-stream"), who);
        req.json(body).send().await.unwrap()
    }

    /// A run to its end.
    async fn runs(&self, who: Who<'_>, body: &Value) -> Vec<Frame> {
        let resp = self.post_run(who, body).await;
        let status = resp.status().as_u16();
        assert_eq!(status, 200, "refused: {}", resp.text().await.unwrap());
        Stream::new(resp).all().await
    }

    async fn refused(&self, who: Who<'_>, body: &Value) -> (u16, String) {
        code(&resp_of(self.post_run(who, body).await).await)
    }

    async fn state(&self, thread: &str) -> String {
        let path = format!("/api/threads/{thread}");
        let read = self.call(ANAS_PHONE, "GET", &path, None).await;
        read.json()["state"].as_str().unwrap().to_owned()
    }
}

fn code(resp: &Resp) -> (u16, String) {
    let code = resp.json()["code"].as_str().unwrap_or_default().to_owned();
    (resp.status, code)
}

fn of(status: u16, code: &str) -> (u16, String) {
    (status, code.to_owned())
}

#[tokio::test]
async fn a_key_sends_a_message_under_what_the_person_signed() {
    let k = Keys::start().await;
    let thread = new_thread_id();
    let body = input(&thread, "r-1", &[("m-1", "echo hi")]);
    assert_eq!(
        k.refused(ANAS_KEY, &body).await,
        of(403, "key_pledge_missing")
    );
    let read = k
        .call(ANAS_PHONE, "GET", &format!("/api/threads/{thread}"), None)
        .await;
    assert_eq!(read.status, 404, "nothing was written");

    let statement = k.signs().await;
    let frames = k.runs(ANAS_KEY, &body).await;
    assert!(kinds(&frames).contains(&"RUN_FINISHED"));
    let sends = k.h.agent.sends();
    let sent = sends.iter().find_map(|call| match call {
        Call::Send(call) => call.signed_prompt.clone(),
        _ => None,
    });
    let sent = sent.expect("the message carried a statement");
    assert_eq!(
        sent.envelope.as_str(),
        statement,
        "the very bytes she signed"
    );
    assert_eq!(
        sent.binding.unwrap().as_str(),
        binding_of("plain", &body).to_b64u()
    );
    assert_eq!(sent.content, Some(json!("echo hi")));

    // it is her chat: her phone reads it, and another person's key does not
    assert_eq!(k.state(&thread).await, "done");
    let path = format!("/api/threads/{thread}");
    let bens = k.call(Who::Key(BEN, ALL), "GET", &path, None).await;
    assert_eq!(bens.status, 404);
    // the same run again only reads it, also once nothing signed is asked for
    let again = k.runs(ANAS_KEY, &body).await;
    assert!(kinds(&again).contains(&"RUN_FINISHED"));
    assert_eq!(k.h.agent.sends().len(), sends.len());
}

#[tokio::test]
async fn a_signature_a_key_brings_is_not_read() {
    let k = Keys::start().await;
    let statement = k.signs().await;
    let body = input(&new_thread_id(), "r-1", &[("m-1", "echo hi")]);
    let req = k.h.client.post(k.h.url("/agui/agents/plain"));
    let own = envelope_for("plain", &body, now());
    let req = stamped(req.header("Accept", "text/event-stream"), ANAS_KEY);
    let req = req.header("Prompt-User-Signature", own);
    let resp = req.json(&body).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    Stream::new(resp).all().await;
    let Some(Call::Send(call)) = k.h.agent.sends().into_iter().next() else {
        panic!("nothing was sent")
    };
    let sent = call.signed_prompt.clone().unwrap();
    assert_eq!(sent.envelope.as_str(), statement);
}

#[tokio::test]
async fn each_scope_opens_its_own_calls() {
    let k = Keys::start().await;
    k.signs().await;
    let thread = new_thread_id();
    k.runs(ANAS_PHONE, &input(&thread, "r-1", &[("m-1", "echo hi")]))
        .await;
    let path = format!("/api/threads/{thread}");
    let (read, write, delete) = (
        Who::Key(ANA, "chats:read"),
        Who::Key(ANA, "chats:write models"),
        Who::Key(ANA, "chats:delete"),
    );
    let forbidden = of(403, "key_forbidden");
    for (who, open) in [(read, true), (write, false), (delete, false)] {
        for path in ["/api/threads", "/api/agents", &path] {
            let got = k.call(who, "GET", path, None).await;
            assert_eq!(got.status == 200, open, "{path}: {:?}", got.json());
            assert!(open || code(&got) == forbidden);
        }
    }
    let next = input(&thread, "r-2", &[("m-1", "echo hi"), ("m-2", "echo two")]);
    assert_eq!(k.refused(read, &next).await, forbidden);
    assert_eq!(k.refused(delete, &next).await, forbidden);
    k.runs(write, &next).await;
    // what no key may do, whatever its scopes
    for (method, path) in [
        ("GET", "/api/me"),
        ("GET", "/api/me/api-keys"),
        ("GET", "/api/me/key-pledges"),
        ("GET", "/api/projects"),
        ("GET", "/api/schedules"),
        ("GET", "/api/me/memories"),
    ] {
        let got = k.call(ANAS_KEY, method, path, None).await;
        assert_eq!(code(&got), forbidden, "{method} {path}");
    }
    assert_eq!(code(&k.call(read, "DELETE", &path, None).await), forbidden);
    assert_eq!(k.call(delete, "DELETE", &path, None).await.status, 200);
    assert_eq!(k.call(read, "GET", &path, None).await.status, 404);
}

#[tokio::test]
async fn a_key_answers_nothing_an_agent_asks() {
    let k = Keys::start().await;
    k.signs().await;
    let thread = new_thread_id();
    k.runs(ANAS_KEY, &input(&thread, "r-1", &[("m-1", "ask about it")]))
        .await;
    assert_eq!(k.state(&thread).await, "blocked");
    let words = input(&thread, "r-2", &[("m-1", "ask about it"), ("m-2", "yes")]);
    assert_eq!(k.refused(ANAS_KEY, &words).await, of(409, "key_chat_busy"));
    // stopping it opens the chat again
    let cancel = format!("/api/threads/{thread}/cancel");
    let stopped = k.call(ANAS_KEY, "POST", &cancel, None).await;
    assert!(stopped.status < 300, "{}", stopped.status);
    let end = tokio::time::Instant::now() + T;
    while k.state(&thread).await != "cancelled" {
        assert!(tokio::time::Instant::now() < end, "it never stopped");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let words = input(
        &thread,
        "r-3",
        &[("m-1", "ask about it"), ("m-3", "echo go")],
    );
    k.runs(ANAS_KEY, &words).await;
    assert_eq!(k.state(&thread).await, "done");
}

#[tokio::test]
async fn an_answer_to_an_interrupt_is_never_a_keys() {
    let k = Keys::start().await;
    k.signs().await;
    let thread = new_thread_id();
    let first = input(&thread, "r-1", &[("m-1", "ask about it")]);
    let frames = k.runs(ANAS_KEY, &first).await;
    let end = frames.iter().find(|f| f.kind() == "RUN_FINISHED").unwrap();
    let id = end.event["outcome"]["interrupts"][0]["id"].as_str();
    let id = id.expect("the run ended with a question");
    let answer = input_with(
        &thread,
        "r-2",
        &[("m-1", "ask about it")],
        json!({"resume": [{"interruptId": id, "status": "resolved", "payload": {"askId": id, "answers": [{"id": "answer", "value": "yes"}]}}]}),
    );
    assert_eq!(k.refused(ANAS_KEY, &answer).await, of(403, "key_forbidden"));
    k.runs(ANAS_PHONE, &answer).await;
    assert_eq!(k.state(&thread).await, "done", "her own answer counts");
}

#[tokio::test]
async fn a_run_by_a_key_asks_for_nothing_but_a_message() {
    let k = Keys::start().await;
    k.signs().await;
    for (name, value) in [
        ("vymalo.temporary", json!(true)),
        ("vymalo.tier", json!("plan")),
        ("vymalo.networkTier", json!("open")),
        ("vymalo.tools", json!(["websearch"])),
        ("vymalo.gate", json!({"checks": []})),
        ("vymalo.fork", json!({"from": new_thread_id(), "after": 1})),
        ("vymalo.team", json!("p1")),
        ("vymalo.later", json!("a member of tomorrow")),
    ] {
        let extra = json!({"forwardedProps": {name: value}});
        let body = input_with(&new_thread_id(), "r-1", &[("m-1", "echo hi")], extra);
        let (status, code) = k.refused(ANAS_KEY, &body).await;
        // some are not even well formed, which is refused first; none is ever served
        assert!(
            (status, code.as_str()) == (403, "key_forbidden") || status == 400,
            "{name}: {status} {code}"
        );
    }
    let said_nothing = json!({"forwardedProps": {
        "vymalo.temporary": false, "vymalo.tools": [], "vymalo.tier": null, "vymalo.locale": "de", "mine": 1,
    }});
    let body = input_with(&new_thread_id(), "r-1", &[("m-1", "echo hi")], said_nothing);
    k.runs(ANAS_KEY, &body).await;
}

#[tokio::test]
async fn a_private_chat_is_not_there_for_a_key() {
    let k = Keys::start().await;
    k.signs().await;
    let thread = new_thread_id();
    let props = json!({"forwardedProps": {"vymalo.temporary": true}});
    let body = input_with(&thread, "r-1", &[("m-1", "echo hi")], props);
    k.runs(ANAS_PHONE, &body).await;
    let path = format!("/api/threads/{thread}");
    assert_eq!(k.call(ANAS_KEY, "GET", &path, None).await.status, 404);
    assert_eq!(k.call(ANAS_KEY, "DELETE", &path, None).await.status, 404);
    let next = input(&thread, "r-2", &[("m-1", "echo hi"), ("m-2", "echo two")]);
    let resp = resp_of(k.post_run(ANAS_KEY, &next).await).await;
    assert!(resp.status >= 400, "{}", resp.status);
    assert_eq!(k.call(ANAS_PHONE, "GET", &path, None).await.status, 200);
}

#[tokio::test]
async fn what_a_person_signed_is_listed_without_the_statement() {
    let k = Keys::start().await;
    let statement = k.signs().await;
    let listed = k.call(ANAS_PHONE, "GET", "/api/me/key-pledges", None).await;
    let lines = listed.json();
    assert_eq!(lines.as_array().unwrap().len(), 1);
    assert_eq!(lines[0]["keyId"], KEY);
    assert_eq!(lines[0]["monthlyLimit"], "5.000000");
    assert_eq!(lines[0]["currency"], "EUR");
    assert!(lines[0]["endsAt"].is_string() && lines[0]["signedAt"].is_string());
    let text = lines.to_string();
    assert!(!text.contains(&statement) && !text.contains(PHONE));
    let bens = Who::Device(BEN, "dev-9");
    let other = k.call(bens, "GET", "/api/me/key-pledges", None).await;
    assert_eq!(other.json(), json!([]));
    let taken = k.h.key_payer.kept();
    assert_eq!(taken.len(), 1);
    assert_eq!((taken[0].1.as_str(), &taken[0].2), (ANA, &statement));
}

#[tokio::test]
async fn only_the_persons_own_word_for_this_key_on_this_device_is_kept() {
    let k = Keys::start().await;
    let bad = of(422, "bad_statement");
    for statement in [
        signed("key_b2", ANA, PHONE, now()),
        signed(KEY, BEN, PHONE, now()),
        signed(KEY, ANA, "dev-2", now()),
        "not one".to_owned(),
    ] {
        assert_eq!(code(&k.sign(ANAS_PHONE, &statement).await), bad);
    }
    let good = signed(KEY, ANA, PHONE, now());
    let by_key = k.sign(ANAS_KEY, &good).await;
    assert_eq!(code(&by_key), of(403, "key_forbidden"));
    assert!(k.h.key_payer.kept().is_empty(), "nothing reached the payer");

    // the payer is down: nothing is kept, and the same statement passes later
    k.h.key_payer.fail_with(Some(KeyPayerError::Unavailable));
    let down = k.sign(ANAS_PHONE, &good).await;
    assert_eq!(code(&down), of(503, "key_pledges_unavailable"));
    let listed = k.call(ANAS_PHONE, "GET", "/api/me/key-pledges", None).await;
    assert_eq!(listed.json(), json!([]));
    k.h.key_payer.fail_with(None);
    assert_eq!(k.sign(ANAS_PHONE, &good).await.status, 200);
    let older = signed(KEY, ANA, PHONE, now() - 5);
    let older = k.sign(ANAS_PHONE, &older).await;
    assert_eq!(code(&older), of(409, "stale_revision"));
}

#[tokio::test]
async fn a_limit_for_unattended_work_holds_for_90_days_and_only_where_it_is_on() {
    let k = Keys::start().await;
    let when = orch_prompt_envelope::When::At(1_900_000_000);
    let schedule = orch_prompt_envelope::schedule_pledge_id("plain", "news", when);
    let signed = |key: &str, days: u64, revision: u64| {
        signed_until(key, ANA, PHONE, revision, now() + days * 86_400)
    };
    // an API key's limit may run for a year, a schedule's may not
    let year = signed(KEY, 360, 1);
    assert_eq!(k.sign(ANAS_PHONE, &year).await.status, 200);
    let year = signed(&schedule, 92, 1);
    let refused = k.sign_for(ANAS_PHONE, &schedule, &year).await;
    assert_eq!(code(&refused), of(422, "bad_statement"));
    let kept = signed(&schedule, 90, 1);
    let kept = k.sign_for(ANAS_PHONE, &schedule, &kept).await;
    assert_eq!(kept.status, 200, "{:?}", kept.json());
    // the harness switches schedules on, and GitHub events not
    let app = orch_prompt_envelope::github_pledge_id("hk_1");
    let refused = k.sign_for(ANAS_PHONE, &app, &signed(&app, 90, 1)).await;
    assert_eq!(code(&refused), of(404, "key_pledges_off"));
}
