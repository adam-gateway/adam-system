//! `chatDocuments` (ADR 0142): absent, the files of a chat go to its agent; written, they are read on a server that takes the
//! person's stamp, and anything nobody could read or erase is refused.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use support::{Fake, lines, load};

const FILE: &str = "\
version: 1
database:
  url: { env: DATABASE_URL }
agents:
  file: agents.yaml
auth:
  mode: edge
toolServers:
  - { id: documents, name: Documents, url: 'http://documents:8310/mcp', personStamp: true }
  - { id: web, name: Web, url: 'http://web:8000/mcp' }
chatDocuments: { server: documents, url: 'http://documents:8310/threads' }
";

fn env() -> Fake {
    Fake::default().env("DATABASE_URL", "postgres://u:pw@db/orch")
}

#[test]
fn the_files_of_chats_are_read_on_a_server_that_takes_the_persons_stamp() {
    // no cloud agent has to name the server: every agent of a chat reads it
    let documents = load(FILE, &env()).unwrap().config.chat_documents.unwrap();
    assert_eq!(documents.server, "documents");
    assert_eq!(documents.url, "http://documents:8310/threads");
    // without the key that server is nobody's
    let alone = FILE.split("chatDocuments:").next().unwrap();
    assert!(load(alone, &env()).is_err());
}

#[test]
fn what_nobody_could_read_or_erase_is_refused() {
    let url = "'http://documents:8310/threads'";
    for (from, to, key) in [
        ("server: documents", "server: web", "chatDocuments.server"),
        ("server: documents", "server: other", "chatDocuments.server"),
        (url, "'documents:8310'", "chatDocuments.url"),
        (url, "'http://u:p@documents:8310/a'", "chatDocuments.url"),
        (url, "'http://documents:8310/a?b=1'", "chatDocuments.url"),
        (
            ", url: 'http://documents:8310/threads'",
            "",
            "chatDocuments",
        ),
        ("id: web", "id: chat-documents", "toolServers[1].id"),
    ] {
        let errors = lines(load(&FILE.replace(from, to), &env()));
        assert!(
            errors.iter().any(|l| l.contains(key)),
            "{to} should be refused naming {key}: {errors:?}"
        );
    }
}
