//! `chatBrowser` (ADR 0154): absent, the browser of cloud chats is off and the file renders as before; written, it needs
//! the thread-tools surface and the origin of the service, and nothing else.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use orch_config::ChatBrowser;
use support::{Fake, lines, load};

const MINIMAL: &str = "\
version: 1
database:
  url: { env: DATABASE_URL }
agents:
  file: agents.yaml
";

const SURFACE: &str = "\
server:
  surfaces: [agui, thread-tools]
threadTools:
  url: http://orchestrator:8080
  secret: { env: TOOLS_SECRET }
";

fn env() -> Fake {
    Fake::default()
        .env("DATABASE_URL", "postgres://u:pw@db/orch")
        .env("TOOLS_SECRET", "0123456789abcdef0123456789abcdef")
}

#[test]
fn absent_it_is_off_and_nothing_renders() {
    let valid = load(&format!("{MINIMAL}{SURFACE}"), &env()).unwrap();
    assert_eq!(valid.config.chat_browser, None);
    let json = serde_json::to_value(valid.config.effective()).unwrap();
    assert!(json.get("chatBrowser").is_none());
}

#[test]
fn an_address_is_enough() {
    let file = format!("{MINIMAL}{SURFACE}chatBrowser: {{ url: \"http://browser:8080\" }}\n");
    let valid = load(&file, &env()).unwrap();
    assert_eq!(
        valid.config.chat_browser,
        Some(ChatBrowser {
            url: "http://browser:8080".to_owned(),
            timeout_secs: 45,
        })
    );
}

#[test]
fn what_cannot_work_is_refused_naming_the_key() {
    for (body, key) in [
        ("chatBrowser: {}\n", "chatBrowser"),
        (
            "chatBrowser: { url: \"http://r:8080\", stealth: true }\n",
            "chatBrowser",
        ),
        (
            "chatBrowser: { url: \"http://r:8080/v1\" }\n",
            "chatBrowser.url",
        ),
        (
            "chatBrowser: { url: \"http://me:pw@r:8080\" }\n",
            "chatBrowser.url",
        ),
        ("chatBrowser: { url: \"ftp://r\" }\n", "chatBrowser.url"),
        (
            "chatBrowser: { url: \"http://r:8080\", timeoutSecs: 5 }\n",
            "chatBrowser.timeoutSecs",
        ),
        (
            "chatBrowser: { url: \"http://r:8080\", timeoutSecs: 60 }\n",
            "chatBrowser.timeoutSecs",
        ),
    ] {
        let errors = lines(load(&format!("{MINIMAL}{SURFACE}{body}"), &env()));
        assert!(
            errors.iter().any(|l| l.contains(key)),
            "{body} should be refused naming {key}: {errors:?}"
        );
    }
    let alone = format!(
        "{MINIMAL}server:\n  surfaces: [agui]\nchatBrowser: {{ url: \"http://r:8080\" }}\n"
    );
    let errors = lines(load(&alone, &env()));
    assert!(
        errors.iter().any(|l| l.contains("thread-tools")),
        "{errors:?}"
    );
}
