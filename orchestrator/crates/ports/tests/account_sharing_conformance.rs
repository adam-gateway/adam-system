//! Runs the `AccountSharing` conformance testkit against the in-memory adapter, and looks at what only it has.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use orch_core::Visibility;
use orch_ports::AccountSharing;
use orch_ports::memory::MemoryAccountSharing;

async fn make() -> Option<MemoryAccountSharing> {
    Some(MemoryAccountSharing::new())
}

orch_ports::account_sharing_conformance!(make);

/// A taken-down store answers every call with an error, never with "nobody set it".
#[tokio::test]
async fn a_taken_down_store_is_unavailable_and_never_says_nothing() {
    let store = MemoryAccountSharing::new();
    store.set_widest("t", Visibility::Private).await.unwrap();
    store.set_down(true);
    assert!(store.widest("t").await.is_err());
    assert!(store.set_widest("t", Visibility::Public).await.is_err());
    store.set_down(false);
    assert_eq!(store.widest("t").await.unwrap(), Some(Visibility::Private));
}
