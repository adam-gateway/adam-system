//! `AgentStarts` conformance cases (ADR 0155): what the dispatcher relies on when it tells a person why they wait.
//! [`agent_starts_conformance!`](crate::agent_starts_conformance) runs them all.

use std::future::Future;

use orch_core::{CloudAgentId, StartPhase};

use super::cloud_agents::id;
use crate::AgentStarts;

/// An [`AgentStarts`] whose platform the suite can script.
pub trait AgentStartsUnderTest: AgentStarts {
    /// From now on the agent `id` exists and starts, waiting for `phase`.
    fn starting(&self, id: &CloudAgentId, phase: StartPhase) -> impl Future<Output = ()> + Send;
    /// From now on the agent `id` exists and runs.
    fn running(&self, id: &CloudAgentId) -> impl Future<Output = ()> + Send;
}

/// Every phase of a start is said as it is, and nothing once the agent runs.
pub async fn a_start_is_said_phase_by_phase_until_the_agent_runs<S: AgentStartsUnderTest>(s: S) {
    let agent = id(1, "aaaaaa");
    for phase in [StartPhase::Waking, StartPhase::Machine, StartPhase::Agent] {
        s.starting(&agent, phase).await;
        assert_eq!(s.start_of(&agent).await.unwrap(), Some(phase));
    }
    s.running(&agent).await;
    assert_eq!(s.start_of(&agent).await.unwrap(), None);
}

/// An agent that is not there does not start, and one agent's start is not another's.
pub async fn an_absent_agent_and_another_one_do_not_start<S: AgentStartsUnderTest>(s: S) {
    s.starting(&id(1, "aaaaaa"), StartPhase::Machine).await;
    s.running(&id(1, "bbbbbb")).await;
    assert_eq!(s.start_of(&id(1, "bbbbbb")).await.unwrap(), None);
    assert_eq!(s.start_of(&id(2, "cccccc")).await.unwrap(), None);
}

impl AgentStartsUnderTest for crate::memory::MemoryAgentStarts {
    async fn starting(&self, id: &CloudAgentId, phase: StartPhase) {
        self.set(id, Some(phase));
    }

    async fn running(&self, id: &CloudAgentId) {
        self.set(id, None);
    }
}
