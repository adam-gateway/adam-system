//! The service as it ships, with a stand-in for Obscura: a script that speaks its protocol, keeps "cookies" in its process
//! and does as the page's address says.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::io::{BufRead as _, BufReader};
use std::os::unix::fs::PermissionsExt as _;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use orch_browser::testkit::{call, conformance};
use orch_browser::{Browser as _, BrowserError, HttpBrowser, Tool};
use serde_json::json;
use url::Url;

const STAND_IN: &str = r#"#!/usr/bin/env python3
import base64, json, os, sys, time
assert sys.argv[1:] == ["mcp"]
known, page, hog = False, "", None
for line in sys.stdin:
    asked = json.loads(line)
    name, args = asked["params"]["name"], asked["params"]["arguments"]
    content, failed = {"type": "text", "text": page}, False
    if name == "browser_navigate":
        url = args["url"]
        if "slow" in url: time.sleep(3)
        if "crash" in url: os._exit(1)
        if "hog" in url: hog = bytearray(os.urandom(1 << 20)) * 500; time.sleep(20)
        page = "env: " + ",".join(sorted(os.environ)) + " cookie: " + ("yes" if known else "none")
        known, content["text"] = True, page
    elif name == "browser_click":
        content, failed = {"type": "text", "text": "Error: unknown ref"}, True
    elif name == "browser_screenshot":
        content = {"type": "image", "mimeType": "image/png", "data": base64.b64encode(b"\x89PNG\r\n\x1a\nx").decode()}
    print(json.dumps({"jsonrpc": "2.0", "id": asked["id"], "result": {"content": [content], "isError": failed}}), flush=True)
"#;

struct Service {
    child: Child,
    browser: HttpBrowser,
    _dir: tempfile::TempDir,
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn service(places: u8, idle_secs: u32) -> Service {
    let dir = tempfile::tempdir().unwrap();
    let stand_in = dir.path().join("obscura");
    std::fs::write(&stand_in, STAND_IN).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_browser-runner"))
        .args(["serve", "--listen", "127.0.0.1:0"])
        .args([
            "--places",
            &places.to_string(),
            "--idle-secs",
            &idle_secs.to_string(),
        ])
        .arg("--obscura")
        .arg(&stand_in)
        // what a page must never see
        .env("A_SECRET", "hunter2")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut log = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    log.read_line(&mut line).unwrap();
    std::thread::spawn(move || std::io::copy(&mut log, &mut std::io::sink()));
    let said: serde_json::Value = serde_json::from_str(&line).unwrap();
    let origin = format!("http://{}", said["fields"]["address"].as_str().unwrap());
    let browser = HttpBrowser::new(&Url::parse(&origin).unwrap(), Duration::from_secs(45)).unwrap();
    Service {
        child,
        browser,
        _dir: dir,
    }
}

impl Service {
    async fn open(&self, n: u8, page: &str) -> Result<String, BrowserError> {
        let url = format!("https://example.com/{page}");
        self.browser
            .call(call(n, Tool::Navigate, &json!({"url": url})))
            .await
            .map(|answer| answer.text)
    }

    async fn read(&self, n: u8) -> Result<String, BrowserError> {
        self.browser
            .call(call(n, Tool::Markdown, &json!({})))
            .await
            .map(|answer| answer.text)
    }
}

#[tokio::test]
async fn it_holds_the_promises_of_the_port() {
    conformance(&service(4, 60).browser, "https://example.com/").await;
}

#[tokio::test]
async fn a_browser_sees_nothing_of_the_service_and_its_failures_and_pictures_come_back() {
    let service = service(1, 60);
    let page = service.open(1, "").await.unwrap();
    assert!(
        page.contains("HOME") && !page.contains("A_SECRET"),
        "{page}"
    );
    let click = service
        .browser
        .call(call(1, Tool::Click, &json!({"ref": "e9"})))
        .await
        .unwrap();
    assert!(click.failed && click.text.contains("unknown ref"));
    let picture = service
        .browser
        .call(call(1, Tool::Screenshot, &json!({})))
        .await
        .unwrap();
    assert!(picture.picture.is_some());
    for bad in [
        call(1, Tool::Navigate, &json!({"url": "file:///etc/passwd"})),
        orch_browser::Call {
            browser: "x".into(),
            ..call(1, Tool::Back, &json!({}))
        },
    ] {
        assert_eq!(service.browser.call(bad).await, Err(BrowserError::Refused));
    }
}

#[tokio::test]
async fn an_unused_browser_is_ended() {
    let service = service(1, 1);
    service.open(1, "").await.unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(service.read(1).await, Err(BrowserError::NoPage));
}

#[tokio::test]
async fn a_place_in_use_is_kept_and_a_person_gives_up_their_own() {
    let service = service(2, 60);
    service.open(1, "").await.unwrap();
    service.open(2, "").await.unwrap();
    // two people browse, so a third waits and is told
    assert_eq!(service.open(3, "").await, Err(BrowserError::Busy));
    assert!(service.read(1).await.is_ok());
    // the second chat of the first person takes the place of their first
    let mut second = call(4, Tool::Navigate, &json!({"url": "https://example.com/"}));
    second.person = call(1, Tool::Back, &json!({})).person;
    assert!(service.browser.call(second).await.is_ok());
    assert_eq!(service.read(1).await, Err(BrowserError::NoPage));
    assert!(service.read(2).await.is_ok());
}

#[tokio::test]
async fn one_that_crashes_or_takes_too_much_memory_is_gone_and_the_others_stay() {
    let service = service(3, 60);
    service.open(1, "").await.unwrap();
    let began = Instant::now();
    assert_eq!(service.open(2, "crash").await, Err(BrowserError::Ended));
    assert_eq!(service.open(3, "hog").await, Err(BrowserError::Ended));
    assert!(began.elapsed() < Duration::from_secs(15));
    assert_eq!(service.read(3).await, Err(BrowserError::NoPage));
    assert!(service.open(3, "").await.unwrap().contains("cookie: none"));
    assert!(service.read(1).await.unwrap().contains("cookie"));
}

#[tokio::test]
async fn a_caller_that_goes_away_leaves_no_answer_for_the_next_call() {
    let service = service(1, 60);
    service.open(1, "").await.unwrap();
    let left = tokio::time::timeout(Duration::from_millis(300), service.open(1, "slow")).await;
    assert!(left.is_err());
    let click = service
        .browser
        .call(call(1, Tool::Click, &json!({"ref": "e9"})))
        .await
        .unwrap();
    assert!(click.failed, "the answer is the click's own");
}
