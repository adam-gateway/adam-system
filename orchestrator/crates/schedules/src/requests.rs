//! What a person asks of the schedules.

use orch_core::{AgentId, RunSettings, ScheduleSource, Timestamp, TriggerId, TriggerKind};

/// What a person asks a schedule's timetable to be, before it is checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimetableInput {
    /// A five-field cron expression, in `zone` (`UTC` when the person gave none).
    Cron {
        /// The expression.
        expr: String,
        /// `UTC` or an IANA zone name.
        zone: String,
    },
    /// One instant, which must be in the future.
    At(Timestamp),
}

/// A task as a person asks for it (ADR 0151), its triggers checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTask {
    /// The agent each run is for.
    pub agent: AgentId,
    /// What each run sends.
    pub prompt: String,
    /// How each run is set up.
    pub settings: RunSettings,
    /// What starts a run. A trigger with no id gets one.
    pub triggers: Vec<NewTrigger>,
}

/// One trigger of a [`NewTask`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTrigger {
    /// The id it has already, of a task that is changed.
    pub id: Option<TriggerId>,
    /// What it waits for.
    pub kind: TriggerKind,
}

/// A request to make a schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSchedule {
    /// The agent the prompt is sent to.
    pub agent: AgentId,
    /// What is sent, as the person's message.
    pub prompt: String,
    /// When.
    pub timetable: TimetableInput,
    /// Who keeps the clock, when the person chose. `None`: the agent when its live card lists
    /// `schedules/v1`, the orchestrator otherwise. `Some(Agent)` of an agent that does not list it
    /// is refused ([`ScheduleRefusal::AgentSchedulesNotOffered`](orch_core::ScheduleRefusal)),
    /// never quietly kept here.
    pub source: Option<ScheduleSource>,
}
