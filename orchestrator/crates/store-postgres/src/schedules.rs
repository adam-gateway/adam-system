//! `ScheduleStore` over Postgres: a person's schedules (issue #414, migration `0047`).
//!
//! The table is `schedules`, **beside the log**: no event records a definition, and deleting a thread
//! erases nothing of it.
//!
//! - **The owner predicate is in every statement a person's request reaches**: another person's
//!   schedule is `None` or `false`, the same answer as for an id that never existed.
//! - **The limit of 50 is kept under a lock of the owner** (`pg_advisory_xact_lock`, class `schd`),
//!   taken before the count, so writers racing for the last place take turns.
//! - **Firing is one `UPDATE … WHERE id = $1 AND next_due = $armed AND state = 'active'`**: the compare and the
//!   swap are one statement, so of several workers that find a schedule due, one wins, and a schedule that was
//!   stopped meanwhile (migration `0077`) is not claimed at all.
//! - **A row is read back through `orch_core`'s rules**: one that is not a schedule is `Corrupt`,
//!   with a message that holds no owner and no word of the prompt.

use crate::codec::to_db;
use crate::error::{DbFailure, SqlError, is_unique_violation};
use crate::schedule_tasks::{
    settings_of_json, settings_to_json, triggers_of_json, triggers_to_json,
};
use crate::sql::{FromRow, Row as DbRow, query, query_as, query_scalar};
use crate::store::PgStore;
use orch_core::{
    AgentId, ErrorClass, FiringRefusal, LastRefusal, MAX_SCHEDULES, RunCause, Schedule,
    ScheduleCredential, ScheduleId, ScheduleSource, ScheduleSpec, ScheduleState, StoppedReason,
    TaskRun, ThreadId, Timestamp, Timetable, UserId,
};
use orch_ports::{
    CALL_WINDOW, CallNoted, DueSchedules, FIRING_LEASE, FiringId, MAX_CALLS, MAX_RUNS,
    ScheduleStore, ScheduleStoreError,
};

/// The `classid` of the owner's advisory lock: `schd`.
pub const SCHEDULE_OWNER_LOCK_CLASS: i32 = 0x7363_6864;

const PRIMARY_KEY: &str = "schedules_pk";

const COLUMNS: &str = "id, owner, source, agent, prompt, kind, cron_expr, zone, at_instant, \
     created_at, next_due, last_fired, thread, roles, remote_id, credential_kind, credential_id, \
     state, stopped_reason, stopped_at, last_refusal, last_refusal_at, triggers, settings";

struct ScheduleRow {
    id: String,
    owner: String,
    source: String,
    agent: String,
    prompt: String,
    kind: String,
    cron_expr: Option<String>,
    zone: Option<String>,
    at_instant: Option<jiff::Timestamp>,
    created_at: jiff::Timestamp,
    next_due: Option<jiff::Timestamp>,
    last_fired: Option<jiff::Timestamp>,
    thread: Option<uuid::Uuid>,
    roles: Vec<String>,
    remote_id: Option<String>,
    credential_kind: String,
    credential_id: Option<uuid::Uuid>,
    state: String,
    stopped_reason: Option<String>,
    stopped_at: Option<jiff::Timestamp>,
    last_refusal: Option<String>,
    last_refusal_at: Option<jiff::Timestamp>,
    triggers: Option<serde_json::Value>,
    settings: Option<serde_json::Value>,
}

impl FromRow for ScheduleRow {
    fn from_row(row: &DbRow) -> Result<Self, SqlError> {
        Ok(ScheduleRow {
            id: row.try_get(0)?,
            owner: row.try_get(1)?,
            source: row.try_get(2)?,
            agent: row.try_get(3)?,
            prompt: row.try_get(4)?,
            kind: row.try_get(5)?,
            cron_expr: row.try_get(6)?,
            zone: row.try_get(7)?,
            at_instant: row.try_get(8)?,
            created_at: row.try_get(9)?,
            next_due: row.try_get(10)?,
            last_fired: row.try_get(11)?,
            thread: row.try_get(12)?,
            roles: row.try_get(13)?,
            remote_id: row.try_get(14)?,
            credential_kind: row.try_get(15)?,
            credential_id: row.try_get(16)?,
            state: row.try_get(17)?,
            stopped_reason: row.try_get(18)?,
            stopped_at: row.try_get(19)?,
            last_refusal: row.try_get(20)?,
            last_refusal_at: row.try_get(21)?,
            triggers: row.try_get(22)?,
            settings: row.try_get(23)?,
        })
    }
}

fn corrupt() -> ScheduleStoreError {
    ScheduleStoreError::Corrupt("a row of the store is not a schedule".to_owned())
}

fn schedule_of(row: ScheduleRow) -> Result<Schedule, ScheduleStoreError> {
    let source = ScheduleSource::parse(&row.source).ok_or_else(corrupt)?;
    let when = (row.cron_expr, row.zone, row.at_instant, row.triggers);
    let timetable = match (row.kind.as_str(), when) {
        ("cron", (Some(expr), Some(zone), None, None)) => {
            Timetable::cron(&expr, &zone).map_err(|_| corrupt())?
        }
        ("at", (None, None, Some(at), None)) => Timetable::at_instant(at),
        ("triggers", (None, None, None, Some(triggers))) => {
            Timetable::Triggers(triggers_of_json(triggers).ok_or_else(corrupt)?)
        }
        _ => return Err(corrupt()),
    };
    // an agent's schedule has the agent's id, and no other does: a row that says otherwise is not one
    if (source == ScheduleSource::Agent) != row.remote_id.is_some() {
        return Err(corrupt());
    }
    Ok(Schedule {
        source,
        id: ScheduleId::parse(&row.id).map_err(|_| corrupt())?,
        owner: UserId::new(&row.owner),
        spec: ScheduleSpec {
            agent: AgentId::new(row.agent),
            prompt: row.prompt,
            timetable,
            settings: settings_of_json(row.settings).ok_or_else(corrupt)?,
        },
        created_at: row.created_at,
        next_due: row.next_due,
        last_fired: row.last_fired,
        thread: row.thread.map(ThreadId),
        remote: row.remote_id,
        roles: row.roles,
        credential: ScheduleCredential::from_parts(&row.credential_kind, row.credential_id)
            .ok_or_else(corrupt)?,
        state: ScheduleState::from_parts(&row.state, row.stopped_reason.as_deref(), row.stopped_at)
            .ok_or_else(corrupt)?,
        last_refusal: match (row.last_refusal, row.last_refusal_at) {
            (None, None) => None,
            (Some(reason), Some(at)) => Some(LastRefusal {
                reason: FiringRefusal::parse(&reason).ok_or_else(corrupt)?,
                at,
            }),
            _ => return Err(corrupt()),
        },
    })
}

/// The schedules of `rows`, for a pass over everybody's: a row that is not one is logged and left out, because one bad
/// row must not stop the schedules of everybody else.
fn readable(rows: Vec<ScheduleRow>) -> Vec<Schedule> {
    rows.into_iter()
        .filter_map(|row| {
            let id = row.id.clone();
            match schedule_of(row) {
                Ok(schedule) => Some(schedule),
                Err(error) => {
                    tracing::warn!(schedule = %id, error = %orch_core::report(&error), "a row was left out");
                    None
                }
            }
        })
        .collect()
}

fn db_err(err: SqlError) -> ScheduleStoreError {
    let failure = DbFailure::of(&err);
    match failure.class() {
        ErrorClass::Corrupt => corrupt(),
        _ => ScheduleStoreError::unavailable("the schedule store failed").with_source(failure),
    }
}

impl ScheduleStore for PgStore {
    async fn insert_schedule(&self, schedule: &Schedule) -> Result<(), ScheduleStoreError> {
        let mut tx = self
            .pool()
            .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
            .await
            .map_err(db_err)?;
        let result = insert(&mut tx, schedule).await;
        match result {
            Ok(()) => tx.commit().await.map_err(db_err),
            Err(e) => {
                // a failed rollback is a connection that is gone, and the locks went with it
                let _ = tx.rollback().await;
                Err(e)
            }
        }
    }

    async fn get_schedule(
        &self,
        owner: &UserId,
        id: &ScheduleId,
    ) -> Result<Option<Schedule>, ScheduleStoreError> {
        let found: Option<ScheduleRow> = query_as(format!(
            "SELECT {COLUMNS} FROM schedules WHERE id = $1 AND owner = $2"
        ))
        .bind(id.as_str())
        .bind(owner.as_str())
        .fetch_optional(self.pool())
        .await
        .map_err(db_err)?;
        found.map(schedule_of).transpose()
    }

    async fn find_active_schedule(
        &self,
        id: &ScheduleId,
    ) -> Result<Option<Schedule>, ScheduleStoreError> {
        let found: Option<ScheduleRow> = query_as(format!(
            "SELECT {COLUMNS} FROM schedules WHERE id = $1 AND state = 'active'"
        ))
        .bind(id.as_str())
        .fetch_optional(self.pool())
        .await
        .map_err(db_err)?;
        found.map(schedule_of).transpose()
    }

    async fn list_schedules(
        &self,
        owner: &UserId,
        agent: Option<&AgentId>,
    ) -> Result<Vec<Schedule>, ScheduleStoreError> {
        let rows: Vec<ScheduleRow> = query_as(format!(
            "SELECT {COLUMNS} FROM schedules \
             WHERE owner = $1 AND ($2::text IS NULL OR agent = $2) ORDER BY id LIMIT $3"
        ))
        .bind(owner.as_str())
        .bind(agent.map(AgentId::as_str))
        .bind(i64::try_from(MAX_SCHEDULES).unwrap_or(50))
        .fetch_all(self.pool())
        .await
        .map_err(db_err)?;
        rows.into_iter().map(schedule_of).collect()
    }

    async fn delete_schedule(
        &self,
        owner: &UserId,
        id: &ScheduleId,
    ) -> Result<bool, ScheduleStoreError> {
        let done = query("DELETE FROM schedules WHERE id = $1 AND owner = $2")
            .bind(id.as_str())
            .bind(owner.as_str())
            .execute(self.pool())
            .await
            .map_err(db_err)?;
        Ok(done.rows_affected() > 0)
    }

    async fn due_schedules(
        &self,
        now: Timestamp,
        after: Option<&(Timestamp, ScheduleId)>,
        limit: u32,
    ) -> Result<DueSchedules, ScheduleStoreError> {
        let rows: Vec<ScheduleRow> = query_as(format!(
            "SELECT {COLUMNS} FROM schedules \
             WHERE state = 'active' AND next_due IS NOT NULL AND next_due <= $1 \
               AND ($2::timestamptz IS NULL OR (next_due, id) > ($2, $3)) \
             ORDER BY next_due, id LIMIT $4"
        ))
        .bind(to_db(now))
        .bind(after.map(|(at, _)| to_db(*at)))
        .bind(after.map(|(_, id)| id.as_str()))
        .bind(i64::from(limit))
        .fetch_all(self.pool())
        .await
        .map_err(db_err)?;
        let full = u32::try_from(rows.len()).unwrap_or(u32::MAX) >= limit;
        let next = match rows.last().filter(|_| full) {
            Some(last) => {
                let id = ScheduleId::parse(&last.id).map_err(|_| corrupt())?;
                last.next_due.map(|at| (at, id))
            }
            None => None,
        };
        Ok(DueSchedules {
            rows: readable(rows),
            next,
        })
    }

    async fn claim_schedule(
        &self,
        id: &ScheduleId,
        armed: Timestamp,
        next: Option<Timestamp>,
        fired: Timestamp,
    ) -> Result<Option<(Schedule, FiringId)>, ScheduleStoreError> {
        // One statement: the claim, the sweep of this schedule's lapsed marks, and the firing's own mark, so a firing
        // is either refused by a stop or counted by the erase's check.
        let firing = FiringId::generate();
        let row: Option<ScheduleRow> = query_as(format!(
            "WITH c AS (UPDATE schedules SET next_due = $3, last_fired = $4 \
                 WHERE id = $1 AND next_due = $2 AND state = 'active' RETURNING {COLUMNS}), \
             s AS (DELETE FROM schedule_firings WHERE schedule_id = $1 AND until <= $4), \
             m AS (INSERT INTO schedule_firings (id, schedule_id, owner, until) \
                 SELECT $6, c.id, c.owner, $5 FROM c) \
             SELECT {COLUMNS} FROM c"
        ))
        .bind(id.as_str())
        .bind(to_db(armed))
        .bind(next.map(to_db))
        .bind(to_db(fired))
        .bind(to_db(fired.checked_add(FIRING_LEASE).unwrap_or(fired)))
        .bind(firing.as_uuid())
        .fetch_optional(self.pool())
        .await
        .map_err(db_err)?;
        Ok(row.map(schedule_of).transpose()?.map(|s| (s, firing)))
    }

    async fn end_firing(
        &self,
        id: &ScheduleId,
        firing: &FiringId,
        succeeded: bool,
    ) -> Result<bool, ScheduleStoreError> {
        let done = query(
            "WITH d AS (DELETE FROM schedule_firings WHERE id = $3) \
             UPDATE schedules SET \
             last_refusal = CASE WHEN $2 THEN NULL ELSE last_refusal END, \
             last_refusal_at = CASE WHEN $2 THEN NULL ELSE last_refusal_at END WHERE id = $1",
        )
        .bind(id.as_str())
        .bind(succeeded)
        .bind(firing.as_uuid())
        .execute(self.pool())
        .await
        .map_err(db_err)?;
        Ok(done.rows_affected() > 0)
    }

    async fn firings_in_flight(
        &self,
        owner: &UserId,
        now: Timestamp,
    ) -> Result<u64, ScheduleStoreError> {
        let held: i64 =
            query_scalar("SELECT count(*) FROM schedule_firings WHERE owner = $1 AND until > $2")
                .bind(owner.as_str())
                .bind(to_db(now))
                .fetch_one(self.pool())
                .await
                .map_err(db_err)?;
        Ok(u64::try_from(held).unwrap_or(0))
    }

    async fn begin_firing(
        &self,
        id: &ScheduleId,
        now: Timestamp,
    ) -> Result<Option<FiringId>, ScheduleStoreError> {
        let firing = FiringId::generate();
        let done = query(
            "WITH s AS (DELETE FROM schedule_firings WHERE schedule_id = $1 AND until <= $2) \
             INSERT INTO schedule_firings (id, schedule_id, owner, until) \
             SELECT $4, id, owner, $3 FROM schedules WHERE id = $1 AND state = 'active'",
        )
        .bind(id.as_str())
        .bind(to_db(now))
        .bind(to_db(now.checked_add(FIRING_LEASE).unwrap_or(now)))
        .bind(firing.as_uuid())
        .execute(self.pool())
        .await
        .map_err(db_err)?;
        Ok((done.rows_affected() > 0).then_some(firing))
    }

    async fn spend_unfired(
        &self,
        id: &ScheduleId,
        armed: Timestamp,
        at: Timestamp,
    ) -> Result<bool, ScheduleStoreError> {
        let done = query(
            "UPDATE schedules SET next_due = NULL, state = 'stopped', stopped_reason = $3, stopped_at = $4 \
             WHERE id = $1 AND next_due = $2 AND state = 'active'",
        )
        .bind(id.as_str())
        .bind(to_db(armed))
        .bind(StoppedReason::Missed.as_str())
        .bind(to_db(at))
        .execute(self.pool())
        .await
        .map_err(db_err)?;
        Ok(done.rows_affected() > 0)
    }

    async fn stop_schedule(
        &self,
        id: &ScheduleId,
        reason: StoppedReason,
        at: Timestamp,
    ) -> Result<bool, ScheduleStoreError> {
        let done = query(
            "UPDATE schedules SET state = 'stopped', stopped_reason = $2, stopped_at = $3, \
             next_due = NULL WHERE id = $1 AND state = 'active'",
        )
        .bind(id.as_str())
        .bind(reason.as_str())
        .bind(to_db(at))
        .execute(self.pool())
        .await
        .map_err(db_err)?;
        Ok(done.rows_affected() > 0)
    }

    async fn stop_by_credential(
        &self,
        owner: &UserId,
        key: uuid::Uuid,
        reason: StoppedReason,
        at: Timestamp,
    ) -> Result<u64, ScheduleStoreError> {
        let done = query(
            "UPDATE schedules SET state = 'stopped', stopped_reason = $3, stopped_at = $4, \
             next_due = NULL \
             WHERE owner = $1 AND credential_id = $2 AND credential_kind = 'api_key' AND state = 'active'",
        )
        .bind(owner.as_str())
        .bind(key)
        .bind(reason.as_str())
        .bind(to_db(at))
        .execute(self.pool())
        .await
        .map_err(db_err)?;
        Ok(done.rows_affected())
    }

    async fn stop_all_of(
        &self,
        owner: &UserId,
        reason: StoppedReason,
        at: Timestamp,
    ) -> Result<u64, ScheduleStoreError> {
        let done = query(
            "UPDATE schedules SET state = 'stopped', stopped_reason = $2, stopped_at = $3, \
             next_due = NULL WHERE owner = $1 AND state = 'active'",
        )
        .bind(owner.as_str())
        .bind(reason.as_str())
        .bind(to_db(at))
        .execute(self.pool())
        .await
        .map_err(db_err)?;
        Ok(done.rows_affected())
    }

    async fn stopped_agent_schedules(
        &self,
        limit: u32,
    ) -> Result<Vec<Schedule>, ScheduleStoreError> {
        let rows: Vec<ScheduleRow> = query_as(format!(
            "SELECT {COLUMNS} FROM schedules WHERE source = 'agent' AND state = 'stopped' \
             AND agent_deleted_at IS NULL ORDER BY id LIMIT $1"
        ))
        .bind(i64::from(limit))
        .fetch_all(self.pool())
        .await
        .map_err(db_err)?;
        Ok(readable(rows))
    }

    async fn mark_agent_copy_deleted(
        &self,
        id: &ScheduleId,
        at: Timestamp,
    ) -> Result<bool, ScheduleStoreError> {
        let done = query(
            "UPDATE schedules SET agent_deleted_at = $2 WHERE id = $1 AND source = 'agent' \
             AND state = 'stopped' AND agent_deleted_at IS NULL",
        )
        .bind(id.as_str())
        .bind(to_db(at))
        .execute(self.pool())
        .await
        .map_err(db_err)?;
        Ok(done.rows_affected() > 0)
    }

    async fn record_refusal(
        &self,
        id: &ScheduleId,
        reason: FiringRefusal,
        at: Timestamp,
    ) -> Result<bool, ScheduleStoreError> {
        let done =
            query("UPDATE schedules SET last_refusal = $2, last_refusal_at = $3 WHERE id = $1")
                .bind(id.as_str())
                .bind(reason.as_str())
                .bind(to_db(at))
                .execute(self.pool())
                .await
                .map_err(db_err)?;
        Ok(done.rows_affected() > 0)
    }

    async fn skip_schedule(
        &self,
        id: &ScheduleId,
        armed: Timestamp,
        next: Option<Timestamp>,
        at: Timestamp,
    ) -> Result<Option<Schedule>, ScheduleStoreError> {
        // no slot left (a one-time schedule): it is stopped as missed, in the same statement
        let row: Option<ScheduleRow> = query_as(format!(
            "UPDATE schedules SET next_due = $3, \
             state = CASE WHEN $3::timestamptz IS NULL THEN 'stopped' ELSE state END, \
             stopped_reason = CASE WHEN $3::timestamptz IS NULL THEN $4 ELSE stopped_reason END, \
             stopped_at = CASE WHEN $3::timestamptz IS NULL THEN $5 ELSE stopped_at END \
             WHERE id = $1 AND next_due = $2 AND state = 'active' RETURNING {COLUMNS}"
        ))
        .bind(id.as_str())
        .bind(to_db(armed))
        .bind(next.map(to_db))
        .bind(StoppedReason::Missed.as_str())
        .bind(to_db(at))
        .fetch_optional(self.pool())
        .await
        .map_err(db_err)?;
        row.map(schedule_of).transpose()
    }

    async fn agent_schedules(&self, limit: u32) -> Result<Vec<Schedule>, ScheduleStoreError> {
        let rows: Vec<ScheduleRow> = query_as(format!(
            "SELECT {COLUMNS} FROM schedules WHERE source = 'agent' ORDER BY id LIMIT $1"
        ))
        .bind(i64::from(limit))
        .fetch_all(self.pool())
        .await
        .map_err(db_err)?;
        Ok(readable(rows))
    }

    async fn replace_schedule(
        &self,
        schedule: &Schedule,
        keep_thread: bool,
    ) -> Result<bool, ScheduleStoreError> {
        let when = WhenColumns::of(&schedule.spec.timetable)?;
        let done = query(
            "UPDATE schedules SET agent = $3, prompt = $4, kind = $5, cron_expr = $6, zone = $7, \
             at_instant = $8, triggers = $9, settings = $10, next_due = $11, roles = $12, \
             credential_kind = $13, credential_id = $14, \
             thread = CASE WHEN $15 THEN thread ELSE NULL END, \
             state = 'active', stopped_reason = NULL, stopped_at = NULL, \
             last_refusal = NULL, last_refusal_at = NULL \
             WHERE id = $1 AND owner = $2 AND source = 'orchestrator'",
        )
        .bind(schedule.id.as_str())
        .bind(schedule.owner.as_str())
        .bind(schedule.spec.agent.as_str())
        .bind(schedule.spec.prompt.as_str())
        .bind(when.kind)
        .bind(when.expr)
        .bind(when.zone)
        .bind(when.at)
        .bind(when.triggers)
        .bind(settings_to_json(&schedule.spec.settings).map_err(|_| corrupt())?)
        .bind(schedule.next_due.map(to_db))
        .bind(&schedule.roles)
        .bind(schedule.credential.kind())
        .bind(schedule.credential.key_id())
        .bind(keep_thread)
        .execute(self.pool())
        .await
        .map_err(db_err)?;
        Ok(done.rows_affected() > 0)
    }

    async fn note_call(
        &self,
        id: &ScheduleId,
        call: &[u8; 32],
        now: Timestamp,
    ) -> Result<CallNoted, ScheduleStoreError> {
        let mut tx = self
            .pool()
            .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
            .await
            .map_err(db_err)?;
        let noted = note_call(&mut tx, id, call, now).await;
        match noted {
            Ok(noted) => {
                tx.commit().await.map_err(db_err)?;
                Ok(noted)
            }
            Err(e) => {
                // a failed rollback is a connection that is gone, and the locks went with it
                let _ = tx.rollback().await;
                Err(e)
            }
        }
    }

    async fn note_run(&self, id: &ScheduleId, run: &TaskRun) -> Result<bool, ScheduleStoreError> {
        // the rows of a statement are those before it: the new run is the one more that `OFFSET` leaves room for
        let done = query(
            "WITH old AS (DELETE FROM schedule_runs WHERE id IN (SELECT id FROM schedule_runs \
                 WHERE schedule_id = $1 ORDER BY id DESC OFFSET $6)) \
             INSERT INTO schedule_runs (schedule_id, began_at, cause, label, thread) \
             SELECT id, $2, $3, $4, $5 FROM schedules WHERE id = $1",
        )
        .bind(id.as_str())
        .bind(to_db(run.at))
        .bind(run.cause.as_str())
        .bind(run.label.as_deref())
        .bind(run.thread.0)
        .bind(i64::from(MAX_RUNS) - 1)
        .execute(self.pool())
        .await
        .map_err(db_err)?;
        Ok(done.rows_affected() > 0)
    }

    async fn task_runs(
        &self,
        owner: &UserId,
        id: &ScheduleId,
    ) -> Result<Vec<TaskRun>, ScheduleStoreError> {
        type Row = (jiff::Timestamp, String, Option<String>, uuid::Uuid);
        let rows: Vec<Row> = query_as(
            "SELECT r.began_at, r.cause, r.label, r.thread FROM schedule_runs r \
             JOIN schedules s ON s.id = r.schedule_id \
             WHERE r.schedule_id = $1 AND s.owner = $2 ORDER BY r.id DESC LIMIT $3",
        )
        .bind(id.as_str())
        .bind(owner.as_str())
        .bind(i64::from(MAX_RUNS))
        .fetch_all(self.pool())
        .await
        .map_err(db_err)?;
        rows.into_iter()
            .map(|(at, cause, label, thread)| {
                Ok(TaskRun {
                    at,
                    cause: RunCause::parse(&cause).ok_or_else(corrupt)?,
                    label,
                    thread: ThreadId(thread),
                })
            })
            .collect()
    }

    async fn bind_schedule_thread(
        &self,
        id: &ScheduleId,
        thread: ThreadId,
    ) -> Result<bool, ScheduleStoreError> {
        let done = query("UPDATE schedules SET thread = $2 WHERE id = $1 AND thread IS NULL")
            .bind(id.as_str())
            .bind(thread.0)
            .execute(self.pool())
            .await
            .map_err(db_err)?;
        Ok(done.rows_affected() > 0)
    }
}

/// A timetable as its columns.
struct WhenColumns<'a> {
    kind: &'static str,
    expr: Option<&'a str>,
    zone: Option<&'a str>,
    at: Option<jiff::Timestamp>,
    triggers: Option<serde_json::Value>,
}

impl<'a> WhenColumns<'a> {
    fn of(timetable: &'a Timetable) -> Result<Self, ScheduleStoreError> {
        let none = WhenColumns {
            kind: "",
            expr: None,
            zone: None,
            at: None,
            triggers: None,
        };
        Ok(match timetable {
            Timetable::Cron { expr, zone, .. } => WhenColumns {
                kind: "cron",
                expr: Some(expr),
                zone: Some(zone),
                ..none
            },
            Timetable::At(at) => WhenColumns {
                kind: "at",
                at: Some(to_db(*at)),
                ..none
            },
            Timetable::Triggers(triggers) => WhenColumns {
                kind: "triggers",
                triggers: Some(triggers_to_json(triggers).map_err(|_| corrupt())?),
                ..none
            },
        })
    }
}

async fn insert(tx: &mut crate::sql::Tx, schedule: &Schedule) -> Result<(), ScheduleStoreError> {
    query("SELECT pg_advisory_xact_lock($1, hashtext($2))")
        .bind(SCHEDULE_OWNER_LOCK_CLASS)
        .bind(schedule.owner.as_str())
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
    let exists: bool = query_scalar("SELECT EXISTS (SELECT 1 FROM schedules WHERE id = $1)")
        .bind(schedule.id.as_str())
        .fetch_one(&mut **tx)
        .await
        .map_err(db_err)?;
    if exists {
        return Err(ScheduleStoreError::Exists);
    }
    let held: i64 = query_scalar("SELECT count(*) FROM schedules WHERE owner = $1")
        .bind(schedule.owner.as_str())
        .fetch_one(&mut **tx)
        .await
        .map_err(db_err)?;
    if !usize::try_from(held).is_ok_and(|held| held < MAX_SCHEDULES) {
        return Err(ScheduleStoreError::TooMany {
            limit: MAX_SCHEDULES,
        });
    }
    let when = WhenColumns::of(&schedule.spec.timetable)?;
    let inserted = query(
        "INSERT INTO schedules (id, owner, source, agent, prompt, kind, cron_expr, zone, \
            at_instant, created_at, next_due, last_fired, thread, roles, remote_id, credential_kind, \
            credential_id, state, stopped_reason, stopped_at, last_refusal, last_refusal_at, \
            triggers, settings) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
            $18, $19, $20, $21, $22, $23, $24)",
    )
    .bind(schedule.id.as_str())
    .bind(schedule.owner.as_str())
    .bind(schedule.source.as_str())
    .bind(schedule.spec.agent.as_str())
    .bind(schedule.spec.prompt.as_str())
    .bind(when.kind)
    .bind(when.expr)
    .bind(when.zone)
    .bind(when.at)
    .bind(to_db(schedule.created_at))
    .bind(schedule.next_due.map(to_db))
    .bind(schedule.last_fired.map(to_db))
    .bind(schedule.thread.map(|t| t.0))
    .bind(&schedule.roles)
    .bind(schedule.remote.as_deref())
    .bind(schedule.credential.kind())
    .bind(schedule.credential.key_id())
    .bind(schedule.state.as_str())
    .bind(match schedule.state {
        ScheduleState::Stopped { reason, .. } => Some(reason.as_str()),
        ScheduleState::Active => None,
    })
    .bind(match schedule.state {
        ScheduleState::Stopped { at, .. } => Some(to_db(at)),
        ScheduleState::Active => None,
    })
    .bind(schedule.last_refusal.map(|r| r.reason.as_str()))
    .bind(schedule.last_refusal.map(|r| to_db(r.at)))
    .bind(when.triggers)
    .bind(settings_to_json(&schedule.spec.settings).map_err(|_| corrupt())?)
    .execute(&mut **tx)
    .await;
    match inserted {
        Ok(_) => Ok(()),
        Err(err) if is_unique_violation(&err, Some(PRIMARY_KEY)) => Err(ScheduleStoreError::Exists),
        Err(err) => Err(db_err(err)),
    }
}

/// Under the lock of the task's row, so that calls to one task take turns.
async fn note_call(
    tx: &mut crate::sql::Tx,
    id: &ScheduleId,
    call: &[u8; 32],
    now: Timestamp,
) -> Result<CallNoted, ScheduleStoreError> {
    let task: Option<String> = query_scalar(
        "SELECT id FROM schedules WHERE id = $1 AND state = 'active' FOR NO KEY UPDATE",
    )
    .bind(id.as_str())
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_err)?;
    if task.is_none() {
        return Ok(CallNoted::Gone);
    }
    query("DELETE FROM schedule_calls WHERE schedule_id = $1 AND noted_at <= $2")
        .bind(id.as_str())
        .bind(to_db(now.checked_sub(CALL_WINDOW).unwrap_or(now)))
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
    let repeated: bool = query_scalar(
        "SELECT EXISTS (SELECT 1 FROM schedule_calls WHERE schedule_id = $1 AND call = $2)",
    )
    .bind(id.as_str())
    .bind(&call[..])
    .fetch_one(&mut **tx)
    .await
    .map_err(db_err)?;
    if repeated {
        return Ok(CallNoted::Repeated);
    }
    let held: i64 = query_scalar("SELECT count(*) FROM schedule_calls WHERE schedule_id = $1")
        .bind(id.as_str())
        .fetch_one(&mut **tx)
        .await
        .map_err(db_err)?;
    if held >= i64::from(MAX_CALLS) {
        return Ok(CallNoted::TooMany);
    }
    query("INSERT INTO schedule_calls (schedule_id, call, noted_at) VALUES ($1, $2, $3)")
        .bind(id.as_str())
        .bind(&call[..])
        .bind(to_db(now))
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
    Ok(CallNoted::New)
}
