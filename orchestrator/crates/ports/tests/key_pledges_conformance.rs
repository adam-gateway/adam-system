//! Runs the `KeyPledges` and `KeyPayer` conformance testkits against the in-memory adapters.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use orch_core::{EdgeKeyId, UserId};
use orch_ports::memory::{MemoryKeyPayer, MemoryKeyPledges};
use orch_ports::testkit::key_payer::KeyPayerFixture;
use orch_ports::{KeyPayerError, KeyPledges};

async fn make() -> Option<MemoryKeyPledges> {
    Some(MemoryKeyPledges::new())
}

orch_ports::key_pledges_conformance!(make);

struct Memory(MemoryKeyPayer);

impl KeyPayerFixture for Memory {
    type Payer = MemoryKeyPayer;

    fn payer(&self) -> &MemoryKeyPayer {
        &self.0
    }

    fn fail_with(&self, error: Option<KeyPayerError>) {
        self.0.fail_with(error);
    }

    fn kept(&self) -> Vec<(EdgeKeyId, String, String)> {
        self.0.kept()
    }
}

async fn make_payer() -> Option<Memory> {
    Some(Memory(MemoryKeyPayer::new()))
}

orch_ports::key_payer_conformance!(make_payer);

/// A taken-down store answers with an error, never with "nothing was signed".
#[tokio::test]
async fn a_taken_down_store_never_says_that_nothing_was_signed() {
    let store = MemoryKeyPledges::new();
    let key = EdgeKeyId::parse("key_a").unwrap();
    store.set_down(true);
    assert!(store.find(&UserId::new("ana"), &key).await.is_err());
    store.set_down(false);
    assert!(store.find(&UserId::new("ana"), &key).await.is_ok());
}
