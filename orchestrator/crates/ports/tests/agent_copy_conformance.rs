//! The `AgentCopyStore` testkit against `MemoryStore` (ADR 0144).
#![allow(missing_docs)]

use orch_ports::memory::MemoryStore;

async fn make_store() -> Option<MemoryStore> {
    Some(MemoryStore::new())
}

orch_ports::agent_copy_store_conformance!(make_store);
