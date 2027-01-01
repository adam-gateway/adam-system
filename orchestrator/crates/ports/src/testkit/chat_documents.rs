//! `ChatDocuments` conformance cases (ADR 0142). Each takes a fresh service with no documents;
//! [`chat_documents_conformance!`](crate::chat_documents_conformance) runs them all.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;

use bytes::Bytes;
use orch_core::{ThreadId, UserId};
use uuid::Uuid;

use crate::memory::MemoryChatDocuments;
use crate::{ChatDocument, ChatDocuments, HandedOver, StoreError};

/// A service the cases can take down.
pub trait ChatDocumentsUnderTest: Send + Sync {
    /// The port.
    type Port: ChatDocuments;
    /// The adapter under test.
    fn port(&self) -> &Self::Port;
    /// The names of a chat's documents, as the service has them.
    fn names(&self, thread: ThreadId) -> impl Future<Output = Vec<String>> + Send;
    /// Takes the service down, or brings it back.
    fn down(&self, down: bool) -> impl Future<Output = ()> + Send;
}

impl ChatDocumentsUnderTest for MemoryChatDocuments {
    type Port = Self;

    fn port(&self) -> &Self {
        self
    }

    async fn names(&self, thread: ThreadId) -> Vec<String> {
        MemoryChatDocuments::names(self, thread)
    }

    async fn down(&self, down: bool) {
        self.set_unavailable(down);
    }
}

const ONE: ThreadId = ThreadId(Uuid::from_u128(1));
const TWO: ThreadId = ThreadId(Uuid::from_u128(2));
/// Three pages, the second with nothing on it.
const TEXT: &[u8] = b"first\x0c \x0cthird";
const TEXT_SHA256: &str = "bf8d767b6a0f058d41c24369ba109d6d70dd1b5f98d254d55b104ec499a207dc";
const OTHER_SHA256: &str = "0000000000000000000000000000000000000000000000000000000000000001";
const DOCUMENT: ChatDocument = ChatDocument {
    pages: 3,
    unread_pages: 1,
};

/// A file that was handed over is found in its chat, and in no other.
pub async fn a_kept_file_is_found_in_its_chat_alone<U: ChatDocumentsUnderTest>(under: U) {
    let port = under.port();
    assert_eq!(port.find(ONE, TEXT_SHA256).await.unwrap(), None);
    let name = "Übersicht & Plan #1.txt";
    let kept = port
        .keep(ONE, TEXT_SHA256, name, Bytes::from_static(TEXT), None)
        .await
        .unwrap();
    assert_eq!(kept, HandedOver::Kept(DOCUMENT));
    assert_eq!(port.find(ONE, TEXT_SHA256).await.unwrap(), Some(DOCUMENT));
    assert_eq!(under.names(ONE).await, [name]);
    assert_eq!(port.find(ONE, OTHER_SHA256).await.unwrap(), None);
    assert_eq!(port.find(TWO, TEXT_SHA256).await.unwrap(), None);
}

/// A hand-over that is made twice keeps one document.
pub async fn a_file_can_be_handed_over_again<U: ChatDocumentsUnderTest>(under: U) {
    for _ in 0..2 {
        let kept = under
            .port()
            .keep(ONE, TEXT_SHA256, "a.txt", Bytes::from_static(TEXT), None)
            .await
            .unwrap();
        assert_eq!(kept, HandedOver::Kept(DOCUMENT));
    }
    assert_eq!(under.names(ONE).await, ["a.txt"]);
}

/// A file the service cannot read is an answer, not a failure: another try changes nothing.
pub async fn a_file_that_cannot_be_read_is_said_so<U: ChatDocumentsUnderTest>(under: U) {
    let file = Bytes::from_static(b"\xff\xfe\x00\x01");
    let port = under.port();
    let answer = port
        .keep(ONE, OTHER_SHA256, "a.bin", file, None)
        .await
        .unwrap();
    assert_eq!(answer, HandedOver::Unreadable);
    assert!(under.names(ONE).await.is_empty());
}

/// A file handed over for a person is kept as any other.
pub async fn a_file_with_a_payer_is_kept<U: ChatDocumentsUnderTest>(under: U) {
    let ann = UserId::new("ann");
    let file = Bytes::from_static(TEXT);
    let port = under.port();
    let kept = port.keep(ONE, TEXT_SHA256, "a.txt", file, Some(&ann)).await;
    assert_eq!(kept.unwrap(), HandedOver::Kept(DOCUMENT));
}

/// The documents of one chat go, and no other's; a chat with none is no failure.
pub async fn an_erase_takes_one_chats_documents<U: ChatDocumentsUnderTest>(under: U) {
    let port = under.port();
    for thread in [ONE, TWO] {
        port.keep(thread, TEXT_SHA256, "a.txt", Bytes::from_static(TEXT), None)
            .await
            .unwrap();
    }
    port.erase(ONE).await.unwrap();
    port.erase(ONE).await.unwrap();
    assert!(under.names(ONE).await.is_empty());
    assert_eq!(under.names(TWO).await, ["a.txt"]);
}

/// A service that is away is an error that is worth another try, for every call.
pub async fn a_service_that_is_away_is_an_error<U: ChatDocumentsUnderTest>(under: U) {
    let port = under.port();
    let keep = || port.keep(ONE, TEXT_SHA256, "a.txt", Bytes::from_static(TEXT), None);
    keep().await.unwrap();
    under.down(true).await;
    let errors = [
        port.find(ONE, TEXT_SHA256).await.unwrap_err(),
        keep().await.unwrap_err(),
        port.erase(ONE).await.unwrap_err(),
    ];
    for error in errors {
        assert!(matches!(error, StoreError::Unavailable { .. }), "{error:?}");
    }
    under.down(false).await;
    assert_eq!(under.names(ONE).await, ["a.txt"]);
}
