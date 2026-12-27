//! `commands` (ADR 0143): absent, quick commands are off and the file renders as before; written, it needs
//! the thread-tools surface and the origin of the service, and nothing else.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use orch_config::Commands;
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
    assert_eq!(valid.config.commands, None);
    let json = serde_json::to_value(valid.config.effective()).unwrap();
    assert!(json.get("commands").is_none());
}

#[test]
fn an_address_is_enough() {
    let file = format!("{MINIMAL}{SURFACE}commands: {{ url: \"http://runner:8080\" }}\n");
    let valid = load(&file, &env()).unwrap();
    assert_eq!(
        valid.config.commands,
        Some(Commands {
            url: "http://runner:8080".to_owned(),
            timeout_secs: 40,
        })
    );
}

#[test]
fn what_cannot_work_is_refused_naming_the_key() {
    for (body, key) in [
        ("commands: {}\n", "commands"),
        (
            "commands: { url: \"http://r:8080\", shell: zsh }\n",
            "commands",
        ),
        ("commands: { url: \"http://r:8080/v1\" }\n", "commands.url"),
        (
            "commands: { url: \"http://me:pw@r:8080\" }\n",
            "commands.url",
        ),
        ("commands: { url: \"ftp://r\" }\n", "commands.url"),
        (
            "commands: { url: \"http://r:8080\", timeoutSecs: 5 }\n",
            "commands.timeoutSecs",
        ),
        (
            "commands: { url: \"http://r:8080\", timeoutSecs: 60 }\n",
            "commands.timeoutSecs",
        ),
    ] {
        let errors = lines(load(&format!("{MINIMAL}{SURFACE}{body}"), &env()));
        assert!(
            errors.iter().any(|l| l.contains(key)),
            "{body} should be refused naming {key}: {errors:?}"
        );
    }
    let alone =
        format!("{MINIMAL}server:\n  surfaces: [agui]\ncommands: {{ url: \"http://r:8080\" }}\n");
    let errors = lines(load(&alone, &env()));
    assert!(
        errors.iter().any(|l| l.contains("thread-tools")),
        "{errors:?}"
    );
}
