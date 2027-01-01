//! The `ChatDocuments` port: the text of the files people send in a chat, which a service of its own keeps (ADR 0142).
//!
//! The orchestrator holds the files. It hands one over when an agent is about to read it, the agent then reads it there with
//! the tools of that service, and the text is erased with the chat.

use std::future::Future;

use bytes::Bytes;
use orch_core::{ThreadId, UserId};

use crate::StoreError;

/// What the service has of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatDocument {
    /// Its pages, or its parts in a file that has no pages.
    pub pages: u32,
    /// The pages with no text to read, as in a scan.
    pub unread_pages: u32,
}

/// What became of a file that was handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandedOver {
    /// It can be read now.
    Kept(ChatDocument),
    /// The service cannot read this file, now or later: its kind, a password, or the chat has the most files it may.
    Unreadable,
}

/// The documents of chats.
pub trait ChatDocuments: Send + Sync + 'static {
    /// The file of the chat with this SHA-256 (64 lowercase hexadecimal digits); `None` when it was never handed over.
    ///
    /// # Errors
    /// [`StoreError::Unavailable`] when the service did not say.
    fn find(
        &self,
        thread: ThreadId,
        sha256: &str,
    ) -> impl Future<Output = Result<Option<ChatDocument>, StoreError>> + Send;

    /// Hands a file over. One that is there already is answered as it is, so a call that failed is made again.
    ///
    /// `payer` is the person who sent it, when the service may have a model read a picture or a scanned page for them: they pay
    /// for it. `None`: no model is to be asked.
    ///
    /// # Errors
    /// [`StoreError::Unavailable`] when the service did not take it now.
    fn keep(
        &self,
        thread: ThreadId,
        sha256: &str,
        name: &str,
        file: Bytes,
        payer: Option<&UserId>,
    ) -> impl Future<Output = Result<HandedOver, StoreError>> + Send;

    /// Erases every document of the chat. One with none is no failure, so a call that failed is made again.
    ///
    /// # Errors
    /// [`StoreError::Unavailable`] when the service did not say that nothing is left.
    fn erase(&self, thread: ThreadId) -> impl Future<Output = Result<(), StoreError>> + Send;
}
