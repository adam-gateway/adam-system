use std::collections::BTreeMap;
use std::sync::Arc;

use orch_cell::Cell;
use orch_core::{CloudAgentId, StartPhase};

use crate::{AgentStarts, CloudAgentsError};

#[derive(Debug, Default)]
struct State {
    starting: BTreeMap<CloudAgentId, StartPhase>,
    unavailable: bool,
    reads: usize,
}

/// An in-memory [`AgentStarts`]: an agent starts when a test says so. Clones share the state.
#[derive(Debug, Clone, Default)]
pub struct MemoryAgentStarts {
    state: Arc<Cell<State>>,
}

impl MemoryAgentStarts {
    /// No agent is starting.
    pub fn new() -> Self {
        Self::default()
    }

    /// From now on `id` waits for `phase`, or does not start (`None`).
    pub fn set(&self, id: &CloudAgentId, phase: Option<StartPhase>) {
        self.state.with(|s| match phase {
            Some(phase) => {
                s.starting.insert(id.clone(), phase);
            }
            None => {
                s.starting.remove(id);
            }
        });
    }

    /// Takes the platform down (`true`) or brings it back.
    pub fn set_unavailable(&self, unavailable: bool) {
        self.state.with(|s| s.unavailable = unavailable);
    }

    /// How often it was asked.
    pub fn reads(&self) -> usize {
        self.state.with(|s| s.reads)
    }
}

impl AgentStarts for MemoryAgentStarts {
    async fn start_of(&self, id: &CloudAgentId) -> Result<Option<StartPhase>, CloudAgentsError> {
        self.state.with(|s| {
            s.reads += 1;
            if s.unavailable {
                return Err(CloudAgentsError::unavailable("the platform is down"));
            }
            Ok(s.starting.get(id).copied())
        })
    }
}
