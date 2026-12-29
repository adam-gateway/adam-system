use std::sync::Arc;

use orch_cell::Cell;
use orch_core::EdgeKeyId;

use crate::{KeyPayer, KeyPayerError};

#[derive(Default)]
struct State {
    kept: Vec<(EdgeKeyId, String, String)>,
    answer: Option<KeyPayerError>,
}

/// An in-memory [`KeyPayer`]. It checks no signature: a test says what it answers with [`fail_with`](Self::fail_with).
/// Clones share the same state.
#[derive(Clone, Default)]
pub struct MemoryKeyPayer {
    state: Arc<Cell<State>>,
}

impl MemoryKeyPayer {
    /// A payer that holds nothing.
    pub fn new() -> Self {
        Self::default()
    }

    /// Every call fails with `error` until `None`.
    pub fn fail_with(&self, error: Option<KeyPayerError>) {
        self.state.with(|state| state.answer = error);
    }

    /// What it took, in order: the key, the person's subject and the statement.
    pub fn kept(&self) -> Vec<(EdgeKeyId, String, String)> {
        self.state.with(|state| state.kept.clone())
    }
}

impl KeyPayer for MemoryKeyPayer {
    async fn keep(
        &self,
        key: &EdgeKeyId,
        subject: &str,
        statement: &str,
    ) -> Result<(), KeyPayerError> {
        self.state.with(|state| match state.answer {
            Some(error) => Err(error),
            None => {
                state
                    .kept
                    .push((key.clone(), subject.to_owned(), statement.to_owned()));
                Ok(())
            }
        })
    }

    async fn check(&self, _key: &EdgeKeyId, _statement: &str) -> Result<(), KeyPayerError> {
        self.state.with(|state| state.answer.map_or(Ok(()), Err))
    }
}
