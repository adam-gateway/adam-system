//! `AgentCopyStore` on `PgStore` against a real Postgres (ADR 0144): the conformance suite.
//!
//! **This suite cannot skip**, like `team_bindings.rs`: a run without `ORCH_TEST_DATABASE_URL` fails.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use orch_store_postgres::PgStore;
use support::TestDb;

async fn store() -> Option<PgStore> {
    let db = TestDb::new().await.expect(
        "ORCH_TEST_DATABASE_URL is unset: the agent copy conformance suite cannot skip, so it fails \
         here instead of passing with nothing done",
    );
    Some(db.store().await)
}

orch_ports::agent_copy_store_conformance!(store);
