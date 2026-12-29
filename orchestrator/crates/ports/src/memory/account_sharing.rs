//! An in-memory store of what accounts allow of links: the reference implementation of the conformance suite
//! (`account_sharing_conformance!`).

use std::collections::BTreeMap;
use std::sync::Arc;

use orch_cell::Cell;
use orch_core::Visibility;

use crate::{AccountSharing, AccountSharingError};

#[derive(Debug, Default)]
struct State {
    rows: BTreeMap<String, Visibility>,
    down: bool,
}

/// The in-memory [`AccountSharing`]. Cheap to clone: clones share the rows.
#[derive(Debug, Clone, Default)]
pub struct MemoryAccountSharing {
    state: Arc<Cell<State>>,
}

impl MemoryAccountSharing {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes every call fail as a store that cannot be reached would until it is set up again.
    pub fn set_down(&self, down: bool) {
        self.state.with(|state| state.down = down);
    }

    fn up(&self) -> Result<&Cell<State>, AccountSharingError> {
        if self.state.with(|state| state.down) {
            return Err(AccountSharingError::unavailable(
                "the in-memory store was taken down",
            ));
        }
        Ok(self.state.as_ref())
    }
}

impl AccountSharing for MemoryAccountSharing {
    async fn widest(&self, account: &str) -> Result<Option<Visibility>, AccountSharingError> {
        Ok(self.up()?.with(|state| state.rows.get(account).copied()))
    }

    async fn set_widest(
        &self,
        account: &str,
        widest: Visibility,
    ) -> Result<(), AccountSharingError> {
        self.up()?
            .with(|state| state.rows.insert(account.to_owned(), widest));
        Ok(())
    }
}
