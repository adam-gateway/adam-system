use std::collections::BTreeMap;
use std::sync::Arc;

use bytes::Bytes;
use orch_cell::Cell;
use orch_core::{ThreadId, UserId};

use crate::{ChatDocument, ChatDocuments, HandedOver, StoreError};

#[derive(Debug, Default)]
struct State {
    /// By chat and hash: the name, and what the service has of it.
    kept: BTreeMap<(ThreadId, String), (String, ChatDocument)>,
    hand_overs: usize,
    /// Who each file was handed over for, in order.
    payers: Vec<Option<UserId>>,
    unavailable: bool,
}

/// An in-memory [`ChatDocuments`]. A file that is UTF-8 has a page for each form feed, any other cannot be read. Clones share
/// the state.
#[derive(Debug, Clone, Default)]
pub struct MemoryChatDocuments {
    state: Arc<Cell<State>>,
}

impl MemoryChatDocuments {
    /// No documents.
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the service down (`true`) or brings it back.
    pub fn set_unavailable(&self, unavailable: bool) {
        self.state.with(|s| s.unavailable = unavailable);
    }

    /// The names of a chat's documents.
    pub fn names(&self, thread: ThreadId) -> Vec<String> {
        self.state.with(|s| {
            s.kept
                .iter()
                .filter(|((of, _), _)| *of == thread)
                .map(|(_, (name, _))| name.clone())
                .collect()
        })
    }

    /// How often a file was sent here.
    pub fn hand_overs(&self) -> usize {
        self.state.with(|s| s.hand_overs)
    }
}

impl MemoryChatDocuments {
    /// Who each file was handed over for, in order.
    pub fn payers(&self) -> Vec<Option<UserId>> {
        self.state.with(|s| s.payers.clone())
    }
}

fn up(state: &State) -> Result<(), StoreError> {
    if state.unavailable {
        return Err(StoreError::unavailable("the documents are down"));
    }
    Ok(())
}

impl ChatDocuments for MemoryChatDocuments {
    async fn find(
        &self,
        thread: ThreadId,
        sha256: &str,
    ) -> Result<Option<ChatDocument>, StoreError> {
        self.state.with(|s| {
            up(s)?;
            Ok(s.kept
                .get(&(thread, sha256.to_owned()))
                .map(|(_, document)| *document))
        })
    }

    async fn keep(
        &self,
        thread: ThreadId,
        sha256: &str,
        name: &str,
        file: Bytes,
        payer: Option<&UserId>,
    ) -> Result<HandedOver, StoreError> {
        self.state.with(|s| {
            up(s)?;
            s.hand_overs += 1;
            s.payers.push(payer.cloned());
            let Ok(text) = std::str::from_utf8(&file) else {
                return Ok(HandedOver::Unreadable);
            };
            let pages = text.split('\u{c}');
            let document = ChatDocument {
                pages: pages.clone().count() as u32,
                unread_pages: pages.filter(|page| page.trim().is_empty()).count() as u32,
            };
            let (_, kept) = s
                .kept
                .entry((thread, sha256.to_owned()))
                .or_insert_with(|| (name.to_owned(), document));
            Ok(HandedOver::Kept(*kept))
        })
    }

    async fn erase(&self, thread: ThreadId) -> Result<(), StoreError> {
        self.state.with(|s| {
            up(s)?;
            s.kept.retain(|(of, _), _| *of != thread);
            Ok(())
        })
    }
}
