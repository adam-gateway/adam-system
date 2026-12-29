//! The in-memory schedules: the reference implementation of `schedule_store_conformance!`.

use std::collections::BTreeMap;

use orch_core::{
    AgentId, FiringRefusal, LastRefusal, MAX_SCHEDULES, Schedule, ScheduleCredential, ScheduleId,
    ScheduleSource, ScheduleState, StoppedReason, TaskRun, ThreadId, Timestamp, UserId,
};

use super::MemoryStore;
use crate::{
    CALL_WINDOW, CallNoted, DueSchedules, FIRING_LEASE, FiringId, MAX_CALLS, MAX_RUNS,
    ScheduleStore, ScheduleStoreError,
};

/// Every person's schedules, ordered by id.
#[derive(Debug, Default)]
pub(super) struct ScheduleShelf {
    rows: BTreeMap<ScheduleId, Schedule>,
    /// The stopped schedules whose copy at the agent was deleted.
    reaped: std::collections::BTreeSet<ScheduleId>,
    /// The firings not yet ended: the schedule and the instant the lease runs out.
    in_flight: BTreeMap<FiringId, (ScheduleId, Timestamp)>,
    /// The calls noted: the task, the digest and the instant.
    calls: Vec<(ScheduleId, [u8; 32], Timestamp)>,
    /// The runs noted, the oldest first.
    runs: Vec<(ScheduleId, TaskRun)>,
    /// What the next `note_call`s fail with.
    note_faults: std::collections::VecDeque<ScheduleStoreError>,
}

impl MemoryStore {
    /// The next `n` calls of `note_call` fail with what `error` builds and note nothing.
    pub fn fail_next_note_calls(&self, n: usize, error: impl Fn() -> ScheduleStoreError) {
        self.schedules.with(|shelf| {
            for _ in 0..n {
                shelf.note_faults.push_back(error());
            }
        });
    }
}

impl ScheduleStore for MemoryStore {
    async fn insert_schedule(&self, schedule: &Schedule) -> Result<(), ScheduleStoreError> {
        self.schedules.with(|shelf| {
            if shelf.rows.contains_key(&schedule.id) {
                return Err(ScheduleStoreError::Exists);
            }
            let held = shelf
                .rows
                .values()
                .filter(|s| s.owner == schedule.owner)
                .count();
            if held >= MAX_SCHEDULES {
                return Err(ScheduleStoreError::TooMany {
                    limit: MAX_SCHEDULES,
                });
            }
            shelf.rows.insert(schedule.id.clone(), schedule.clone());
            Ok(())
        })
    }

    async fn get_schedule(
        &self,
        owner: &UserId,
        id: &ScheduleId,
    ) -> Result<Option<Schedule>, ScheduleStoreError> {
        Ok(self
            .schedules
            .with(|shelf| shelf.rows.get(id).filter(|s| &s.owner == owner).cloned()))
    }

    async fn find_active_schedule(
        &self,
        id: &ScheduleId,
    ) -> Result<Option<Schedule>, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            let found = shelf.rows.get(id);
            found.filter(|s| s.state.is_active()).cloned()
        }))
    }

    async fn list_schedules(
        &self,
        owner: &UserId,
        agent: Option<&AgentId>,
    ) -> Result<Vec<Schedule>, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            shelf
                .rows
                .values()
                .filter(|s| &s.owner == owner && agent.is_none_or(|a| &s.spec.agent == a))
                .cloned()
                .collect()
        }))
    }

    async fn delete_schedule(
        &self,
        owner: &UserId,
        id: &ScheduleId,
    ) -> Result<bool, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            if shelf.rows.get(id).is_some_and(|s| &s.owner == owner) {
                shelf.rows.remove(id).is_some()
            } else {
                false
            }
        }))
    }

    async fn due_schedules(
        &self,
        now: Timestamp,
        after: Option<&(Timestamp, ScheduleId)>,
        limit: u32,
    ) -> Result<DueSchedules, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            let mut due: Vec<Schedule> = shelf
                .rows
                .values()
                .filter(|s| s.state.is_active() && s.next_due.is_some_and(|at| at <= now))
                .cloned()
                .collect();
            let place = |s: &Schedule| s.next_due.map(|at| (at, s.id.clone()));
            due.sort_by_key(place);
            due.retain(|s| after.is_none_or(|after| place(s).as_ref() > Some(after)));
            let limit = usize::try_from(limit).unwrap_or(usize::MAX);
            let full = due.len() >= limit;
            due.truncate(limit);
            let next = due.last().filter(|_| full).and_then(place);
            DueSchedules { rows: due, next }
        }))
    }

    async fn claim_schedule(
        &self,
        id: &ScheduleId,
        armed: Timestamp,
        next: Option<Timestamp>,
        fired: Timestamp,
    ) -> Result<Option<(Schedule, FiringId)>, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            let row = shelf.rows.get_mut(id)?;
            if !row.state.is_active() || row.next_due != Some(armed) {
                return None;
            }
            row.next_due = next;
            row.last_fired = Some(fired);
            let claimed = row.clone();
            let lease = fired.checked_add(FIRING_LEASE).unwrap_or(fired);
            let firing = FiringId::generate();
            shelf.in_flight.insert(firing, (id.clone(), lease));
            Some((claimed, firing))
        }))
    }

    async fn end_firing(
        &self,
        id: &ScheduleId,
        firing: &FiringId,
        succeeded: bool,
    ) -> Result<bool, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            shelf.in_flight.remove(firing);
            match shelf.rows.get_mut(id) {
                Some(row) => {
                    if succeeded {
                        row.last_refusal = None;
                    }
                    true
                }
                None => false,
            }
        }))
    }

    async fn firings_in_flight(
        &self,
        owner: &UserId,
        now: Timestamp,
    ) -> Result<u64, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            shelf
                .in_flight
                .iter()
                .filter(|(_, (id, until))| {
                    *until > now && shelf.rows.get(id).is_some_and(|s| &s.owner == owner)
                })
                .count() as u64
        }))
    }

    async fn begin_firing(
        &self,
        id: &ScheduleId,
        now: Timestamp,
    ) -> Result<Option<FiringId>, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            if !shelf.rows.get(id).is_some_and(|s| s.state.is_active()) {
                return None;
            }
            let lease = now.checked_add(FIRING_LEASE).unwrap_or(now);
            let firing = FiringId::generate();
            shelf.in_flight.insert(firing, (id.clone(), lease));
            Some(firing)
        }))
    }

    async fn spend_unfired(
        &self,
        id: &ScheduleId,
        armed: Timestamp,
        at: Timestamp,
    ) -> Result<bool, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| match shelf.rows.get_mut(id) {
            Some(row) if row.state.is_active() && row.next_due == Some(armed) => {
                row.next_due = None;
                row.state = ScheduleState::Stopped {
                    reason: StoppedReason::Missed,
                    at,
                };
                true
            }
            _ => false,
        }))
    }

    async fn stop_schedule(
        &self,
        id: &ScheduleId,
        reason: StoppedReason,
        at: Timestamp,
    ) -> Result<bool, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| match shelf.rows.get_mut(id) {
            Some(row) if row.state.is_active() => {
                row.state = ScheduleState::Stopped { reason, at };
                row.next_due = None;
                true
            }
            _ => false,
        }))
    }

    async fn stop_by_credential(
        &self,
        owner: &UserId,
        key: uuid::Uuid,
        reason: StoppedReason,
        at: Timestamp,
    ) -> Result<u64, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            let mut stopped = 0;
            for row in shelf.rows.values_mut().filter(|s| {
                &s.owner == owner
                    && s.state.is_active()
                    && s.credential == ScheduleCredential::ApiKey(key)
            }) {
                row.state = ScheduleState::Stopped { reason, at };
                row.next_due = None;
                stopped += 1;
            }
            stopped
        }))
    }

    async fn stop_all_of(
        &self,
        owner: &UserId,
        reason: StoppedReason,
        at: Timestamp,
    ) -> Result<u64, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            let mut stopped = 0;
            for row in shelf
                .rows
                .values_mut()
                .filter(|s| &s.owner == owner && s.state.is_active())
            {
                row.state = ScheduleState::Stopped { reason, at };
                row.next_due = None;
                stopped += 1;
            }
            stopped
        }))
    }

    async fn stopped_agent_schedules(
        &self,
        limit: u32,
    ) -> Result<Vec<Schedule>, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            shelf
                .rows
                .values()
                .filter(|s| {
                    s.source == ScheduleSource::Agent
                        && !s.state.is_active()
                        && !shelf.reaped.contains(&s.id)
                })
                .take(usize::try_from(limit).unwrap_or(usize::MAX))
                .cloned()
                .collect()
        }))
    }

    async fn mark_agent_copy_deleted(
        &self,
        id: &ScheduleId,
        _at: Timestamp,
    ) -> Result<bool, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            let stopped_agent = shelf
                .rows
                .get(id)
                .is_some_and(|s| s.source == ScheduleSource::Agent && !s.state.is_active());
            stopped_agent && shelf.reaped.insert(id.clone())
        }))
    }

    async fn record_refusal(
        &self,
        id: &ScheduleId,
        reason: FiringRefusal,
        at: Timestamp,
    ) -> Result<bool, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| match shelf.rows.get_mut(id) {
            Some(row) => {
                row.last_refusal = Some(LastRefusal { reason, at });
                true
            }
            None => false,
        }))
    }

    async fn skip_schedule(
        &self,
        id: &ScheduleId,
        armed: Timestamp,
        next: Option<Timestamp>,
        at: Timestamp,
    ) -> Result<Option<Schedule>, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            let row = shelf.rows.get_mut(id)?;
            if row.next_due != Some(armed) {
                return None;
            }
            row.next_due = next;
            if next.is_none() {
                row.state = ScheduleState::Stopped {
                    reason: StoppedReason::Missed,
                    at,
                };
            }
            Some(row.clone())
        }))
    }

    async fn agent_schedules(&self, limit: u32) -> Result<Vec<Schedule>, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            shelf
                .rows
                .values()
                .filter(|s| s.source == ScheduleSource::Agent)
                .take(usize::try_from(limit).unwrap_or(usize::MAX))
                .cloned()
                .collect()
        }))
    }

    async fn replace_schedule(
        &self,
        schedule: &Schedule,
        keep_thread: bool,
    ) -> Result<bool, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            let theirs = shelf.rows.get_mut(&schedule.id).filter(|row| {
                row.owner == schedule.owner && row.source == ScheduleSource::Orchestrator
            });
            let Some(row) = theirs else {
                return false;
            };
            *row = Schedule {
                created_at: row.created_at,
                last_fired: row.last_fired,
                thread: row.thread.filter(|_| keep_thread),
                state: ScheduleState::Active,
                last_refusal: None,
                ..schedule.clone()
            };
            true
        }))
    }

    async fn note_call(
        &self,
        id: &ScheduleId,
        call: &[u8; 32],
        now: Timestamp,
    ) -> Result<CallNoted, ScheduleStoreError> {
        self.schedules.with(|shelf| {
            if let Some(fault) = shelf.note_faults.pop_front() {
                return Err(fault);
            }
            if !shelf.rows.get(id).is_some_and(|row| row.state.is_active()) {
                return Ok(CallNoted::Gone);
            }
            shelf
                .calls
                .retain(|(task, _, at)| task != id || now.duration_since(*at) < CALL_WINDOW);
            let mut held = 0;
            for (_, noted, _) in shelf.calls.iter().filter(|(task, ..)| task == id) {
                if noted == call {
                    return Ok(CallNoted::Repeated);
                }
                held += 1;
            }
            if held >= MAX_CALLS {
                return Ok(CallNoted::TooMany);
            }
            shelf.calls.push((id.clone(), *call, now));
            Ok(CallNoted::New)
        })
    }

    async fn note_run(&self, id: &ScheduleId, run: &TaskRun) -> Result<bool, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            if !shelf.rows.contains_key(id) {
                return false;
            }
            shelf.runs.push((id.clone(), run.clone()));
            let held = shelf.runs.iter().filter(|(task, _)| task == id).count();
            let most = usize::try_from(MAX_RUNS).unwrap_or(usize::MAX);
            if held > most
                && let Some(oldest) = shelf.runs.iter().position(|(task, _)| task == id)
            {
                shelf.runs.remove(oldest);
            }
            true
        }))
    }

    async fn task_runs(
        &self,
        owner: &UserId,
        id: &ScheduleId,
    ) -> Result<Vec<TaskRun>, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| {
            let theirs = shelf.rows.get(id).is_some_and(|row| &row.owner == owner);
            let runs = shelf.runs.iter().rev();
            runs.filter(|(task, _)| theirs && task == id)
                .map(|(_, run)| run.clone())
                .collect()
        }))
    }

    async fn bind_schedule_thread(
        &self,
        id: &ScheduleId,
        thread: ThreadId,
    ) -> Result<bool, ScheduleStoreError> {
        Ok(self.schedules.with(|shelf| match shelf.rows.get_mut(id) {
            Some(row) if row.thread.is_none() => {
                row.thread = Some(thread);
                true
            }
            _ => false,
        }))
    }
}
