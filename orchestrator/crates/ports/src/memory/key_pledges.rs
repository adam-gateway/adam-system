//! The in-memory pledges of keys: the reference implementation of the conformance suite (`key_pledges_conformance!`).

use std::collections::BTreeMap;
use std::sync::Arc;

use orch_cell::Cell;
use orch_core::{EdgeKeyId, KeptKeyPledge, MAX_KEY_PLEDGES, Timestamp, UserId};

use crate::{KeyPledges, KeyPledgesError};

#[derive(Debug, Default)]
struct State {
    rows: BTreeMap<(UserId, EdgeKeyId), KeptKeyPledge>,
    down: bool,
}

/// The in-memory [`KeyPledges`]. Cheap to clone: clones share the rows.
#[derive(Debug, Clone, Default)]
pub struct MemoryKeyPledges {
    state: Arc<Cell<State>>,
}

impl MemoryKeyPledges {
    /// A store with no pledge.
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes every call fail as a store that cannot be reached would until it is set up again.
    pub fn set_down(&self, down: bool) {
        self.state.with(|state| state.down = down);
    }

    fn up(&self) -> Result<&Cell<State>, KeyPledgesError> {
        if self.state.with(|state| state.down) {
            return Err(KeyPledgesError::unavailable(
                "the in-memory store was taken down",
                None,
            ));
        }
        Ok(self.state.as_ref())
    }
}

impl KeyPledges for MemoryKeyPledges {
    async fn put(
        &self,
        owner: &UserId,
        pledge: &KeptKeyPledge,
        now: Timestamp,
    ) -> Result<(), KeyPledgesError> {
        self.up()?.with(|state| {
            let at = (owner.clone(), pledge.key.clone());
            if let Some(held) = state.rows.get(&at) {
                if held.statement == pledge.statement {
                    return Ok(());
                }
                if held.revision >= pledge.revision {
                    return Err(KeyPledgesError::Stale);
                }
            } else {
                state.rows.retain(|(o, _), p| o != owner || p.ends_at > now);
                if state.rows.keys().filter(|(o, _)| o == owner).count() >= MAX_KEY_PLEDGES {
                    return Err(KeyPledgesError::TooMany);
                }
            }
            state.rows.insert(at, pledge.clone());
            Ok(())
        })
    }

    async fn find(
        &self,
        owner: &UserId,
        key: &EdgeKeyId,
    ) -> Result<Option<KeptKeyPledge>, KeyPledgesError> {
        let at = (owner.clone(), key.clone());
        Ok(self.up()?.with(|state| state.rows.get(&at).cloned()))
    }

    async fn list(&self, owner: &UserId) -> Result<Vec<KeptKeyPledge>, KeyPledgesError> {
        Ok(self.up()?.with(|state| {
            let mine = state.rows.iter().filter(|((o, _), _)| o == owner);
            mine.map(|(_, pledge)| pledge.clone()).collect()
        }))
    }

    async fn remove(&self, owner: &UserId, key: &EdgeKeyId) -> Result<bool, KeyPledgesError> {
        let at = (owner.clone(), key.clone());
        Ok(self.up()?.with(|state| state.rows.remove(&at).is_some()))
    }

    async fn erase_person(&self, person: &UserId) -> Result<u64, KeyPledgesError> {
        Ok(self.up()?.with(|state| {
            let before = state.rows.len();
            state.rows.retain(|(o, _), _| o != person);
            (before - state.rows.len()) as u64
        }))
    }
}
