//! The service that keeps the text of the files people send in a chat, as the application holds it (ADR 0142). What is done
//! with it is in `app/chat_documents.rs`.

use std::fmt;
use std::sync::Arc;

use bytes::Bytes;
use futures::future::BoxFuture;
use orch_core::{ThreadId, UserId};
use orch_ports::{ChatDocument, ChatDocuments, HandedOver, StoreError};

type Answer<'a, T> = BoxFuture<'a, Result<T, StoreError>>;

/// [`ChatDocuments`], erased once.
trait Service: Send + Sync {
    fn find<'a>(&'a self, thread: ThreadId, sha256: &'a str) -> Answer<'a, Option<ChatDocument>>;
    fn keep<'a>(
        &'a self,
        thread: ThreadId,
        sha256: &'a str,
        name: &'a str,
        file: Bytes,
        payer: Option<&'a UserId>,
    ) -> Answer<'a, HandedOver>;
    fn erase(&self, thread: ThreadId) -> Answer<'_, ()>;
}

impl<D: ChatDocuments> Service for D {
    fn find<'a>(&'a self, thread: ThreadId, sha256: &'a str) -> Answer<'a, Option<ChatDocument>> {
        Box::pin(ChatDocuments::find(self, thread, sha256))
    }

    fn keep<'a>(
        &'a self,
        thread: ThreadId,
        sha256: &'a str,
        name: &'a str,
        file: Bytes,
        payer: Option<&'a UserId>,
    ) -> Answer<'a, HandedOver> {
        Box::pin(ChatDocuments::keep(self, thread, sha256, name, file, payer))
    }

    fn erase(&self, thread: ThreadId) -> Answer<'_, ()> {
        Box::pin(ChatDocuments::erase(self, thread))
    }
}

/// The service of a deployment that has one. Cheap to clone.
#[derive(Clone)]
pub struct ChatDocumentService {
    service: Arc<dyn Service>,
    pictures: bool,
}

impl fmt::Debug for ChatDocumentService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ChatDocumentService")
    }
}

impl ChatDocumentService {
    /// The documents `service` keeps.
    pub fn new<D: ChatDocuments>(service: D) -> Self {
        ChatDocumentService {
            service: Arc::new(service),
            pictures: false,
        }
    }

    /// With `on`, pictures are handed over too, and each file names who sent it: a model of the service reads pictures and
    /// scanned pages, and that person pays (`chatDocuments.pictures`).
    #[must_use]
    pub fn with_pictures(mut self, on: bool) -> Self {
        self.pictures = on;
        self
    }

    pub(crate) fn pictures(&self) -> bool {
        self.pictures
    }

    pub(crate) async fn find(
        &self,
        thread: ThreadId,
        sha256: &str,
    ) -> Result<Option<ChatDocument>, StoreError> {
        self.service.find(thread, sha256).await
    }

    pub(crate) async fn keep(
        &self,
        thread: ThreadId,
        sha256: &str,
        name: &str,
        file: Bytes,
        payer: Option<&UserId>,
    ) -> Result<HandedOver, StoreError> {
        self.service.keep(thread, sha256, name, file, payer).await
    }

    pub(crate) async fn erase(&self, thread: ThreadId) -> Result<(), StoreError> {
        self.service.erase(thread).await
    }
}
