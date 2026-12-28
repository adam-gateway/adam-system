//! `ScheduleStore` on `PgStore` against a real Postgres (issue #414): the conformance suite. Like the
//! team presets' suite it **cannot skip**: it is the evidence that the owner predicate is in the query.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use orch_core::{
    AgentId, RunSettings, Schedule, ScheduleCredential, ScheduleId, ScheduleSource, ScheduleSpec,
    ScheduleState, Timestamp, Timetable, UserId,
};
use orch_ports::ScheduleStore as _;
use orch_store_postgres::PgStore;
use orch_store_postgres::sql::query;
use support::TestDb;

async fn make_store() -> Option<PgStore> {
    let db = TestDb::new().await.expect(
        "ORCH_TEST_DATABASE_URL is unset: the schedule conformance suite cannot skip, so it fails here",
    );
    Some(db.store().await)
}

orch_ports::schedule_store_conformance!(make_store);

/// A row that no build here can read (a zone that is gone, a kind of a later version) must not stop everybody's schedules.
#[tokio::test]
async fn a_row_that_is_no_schedule_does_not_keep_the_others_from_firing() {
    let db = TestDb::new().await.expect("ORCH_TEST_DATABASE_URL is set");
    let store = db.store().await;
    let armed = Timestamp::from_second(1_000).unwrap();
    let make = |entropy: u8| Schedule {
        source: ScheduleSource::Orchestrator,
        id: ScheduleId::from_entropy([entropy; 16]),
        owner: UserId::new("alice"),
        spec: ScheduleSpec {
            agent: AgentId::new("chat"),
            prompt: "news".to_owned(),
            timetable: Timetable::cron("0 9 * * *", "UTC").unwrap(),
            settings: RunSettings::default(),
        },
        created_at: armed,
        next_due: Some(armed),
        last_fired: None,
        thread: None,
        remote: None,
        roles: Vec::new(),
        credential: ScheduleCredential::Person,
        state: ScheduleState::Active,
        last_refusal: None,
    };
    let (bad, good) = (make(1), make(2));
    for schedule in [&bad, &good] {
        store.insert_schedule(schedule).await.unwrap();
    }
    query("UPDATE schedules SET zone = 'Nowhere/Gone' WHERE id = $1")
        .bind(bad.id.as_str())
        .execute(&db.pool("spoil", 1).await)
        .await
        .unwrap();
    let mut found = Vec::new();
    let mut after = None;
    loop {
        let page = store.due_schedules(armed, after.as_ref(), 1).await.unwrap();
        found.extend(page.rows.into_iter().map(|s| s.id));
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(found, vec![good.id]);
}
