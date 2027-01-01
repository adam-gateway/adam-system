//! The files people send in a chat, read by its agents through the document tools (ADR 0142,
//! [`AppConfig::chat_documents`](crate::AppConfig::chat_documents)).
//!
//! The files stay in this deployment's own store. A service beside it keeps their text: a file is handed over when a message
//! that names it is sent to an agent, or when an agent asks what documents the chat has, which also covers a chat from before,
//! a fork, and text the service lost. Nothing polls and no timer is armed.

use std::collections::BTreeSet;

use orch_core::{KnownExtension, MessagePart, ProjectThreads, ThreadId, ThreadRecord, UserId};
use orch_ports::{AgentCardInfo, HandedOver, Ports, StoreError};

use super::App;
use super::chat_files::{ChatFile, ChatFileBy};
use crate::AppError;
use crate::dispatcher::OFFICE;

/// The types of file the service reads, as a client offers them.
const READS: [&str; 7] = [
    "application/pdf",
    "text/plain",
    "text/markdown",
    "text/csv",
    "application/json",
    OFFICE[0],
    OFFICE[1],
];
/// The Office files kept before the file ingest had a type for them, as bytes: only the name tells.
const BY_NAME: [&str; 2] = [".docx", ".pptx"];
const BYTES: &str = "application/octet-stream";

/// The pictures a model of the service reads ([`ChatDocumentService::with_pictures`](crate::ChatDocumentService)).
const PICTURES: [&str; 3] = ["image/jpeg", "image/png", "image/webp"];

/// What came of handing a file over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Handed {
    /// The service has it, or cannot read it.
    Over(HandedOver),
    /// The file is not in the store any more.
    Gone,
}

/// Whether the service is asked to read a file of this type and name. A picture, a sound and a film are not documents: the
/// model sees or hears them.
pub(crate) fn is_document(media_type: &str, filename: Option<&str>) -> bool {
    match media_type {
        "application/pdf" | "application/json" => true,
        BYTES => filename.is_some_and(|name| {
            let name = name.to_ascii_lowercase();
            BY_NAME.iter().any(|end| name.ends_with(end))
        }),
        other => OFFICE.contains(&other) || other.starts_with("text/") || other.ends_with("+json"),
    }
}

impl<P: Ports> App<P> {
    /// Whether the service also gets this file, which the agent takes itself: a picture, where the deployment has them read.
    pub(crate) fn is_read_picture(&self, media_type: &str) -> bool {
        let on = self
            .cfg
            .chat_documents
            .as_ref()
            .is_some_and(crate::ChatDocumentService::pictures);
        on && PICTURES.contains(&media_type)
    }

    /// Who pays for a model to read a file of `thread`: its owner, and in a chat of a project the one who asked. `None` where
    /// no model reads files, and where nobody can be named.
    async fn payer_of(&self, thread: &ThreadRecord) -> Result<Option<UserId>, AppError> {
        match &self.cfg.chat_documents {
            Some(service) if service.pictures() => {}
            _ => return Ok(None),
        }
        if ProjectThreads::is_key(&thread.owner) {
            return Ok(self.project_run(thread).await?.map(|run| run.person));
        }
        Ok(Some(thread.owner.clone()))
    }

    /// Whether an agent that lists `extensions` is to read documents with the tools: the deployment has the service, and the
    /// agent takes the thread's tools.
    pub(crate) fn documents_by_tool(&self, extensions: &BTreeSet<KnownExtension>) -> bool {
        self.cfg.chat_documents.is_some() && extensions.contains(&KnownExtension::ThreadTools)
    }

    /// The types of file a person may send to the agent of `card`: what it takes itself, when it takes files by id, and what it
    /// reads with the document tools. `None` when it takes no file.
    pub fn file_types_for(&self, card: &AgentCardInfo) -> Option<Vec<String>> {
        let takes = card.offers(KnownExtension::FileRefs);
        let mut types = takes.then(|| card.input_modes.clone());
        if self.documents_by_tool(&card.extensions) {
            let types = types.get_or_insert_default();
            for read in READS {
                if !types.iter().any(|t| t == read) {
                    types.push(read.to_owned());
                }
            }
        }
        types
    }

    /// `parts` less the files an agent that lists `extensions` reads with the tools, and so need not take itself.
    pub(crate) fn parts_for_the_agent<'a>(
        &self,
        extensions: &BTreeSet<KnownExtension>,
        parts: &'a [MessagePart],
    ) -> Vec<&'a MessagePart> {
        let by_tool = self.documents_by_tool(extensions);
        parts
            .iter()
            .filter(|part| match part {
                MessagePart::File {
                    media_type,
                    filename,
                    ..
                } => !(by_tool && is_document(media_type, filename.as_deref())),
                MessagePart::Data { .. } => true,
            })
            .collect()
    }

    /// The files people sent in `thread` that the service reads, each content once.
    async fn documents_of(&self, thread: &ThreadRecord) -> Result<Vec<ChatFile>, AppError> {
        let mut files = self.chat_files(thread).await?.files;
        let mut seen = BTreeSet::new();
        files.retain(|file| {
            file.by == ChatFileBy::Person
                && (is_document(&file.media_type, file.filename.as_deref())
                    || self.is_read_picture(&file.media_type))
                && seen.insert(file.sha256.clone())
        });
        Ok(files)
    }

    /// Whether the agents of `thread` have the document tools for the files sent there.
    ///
    /// For callers inside the orchestrator: there is no check of a person.
    ///
    /// # Errors
    /// [`AppError::Store`] when the log cannot be read.
    pub async fn has_chat_documents(&self, thread: &ThreadRecord) -> Result<bool, AppError> {
        Ok(self.cfg.chat_documents.is_some() && !self.documents_of(thread).await?.is_empty())
    }

    /// Hands over every document of `thread` that the service does not have. One that fails is logged and left for the next
    /// time: an agent can read the others.
    ///
    /// For callers inside the orchestrator: there is no check of a person.
    ///
    /// # Errors
    /// [`AppError::Store`] when the log cannot be read.
    pub async fn hand_over_documents(&self, thread: &ThreadRecord) -> Result<(), AppError> {
        // the oldest first: the service lists them in the order it got them
        for file in self.documents_of(thread).await?.iter().rev() {
            if let Err(error) = self.hand_over(thread, file).await {
                tracing::warn!(thread = %thread.id, %error, "a file of the chat could not be handed to the document service");
            }
        }
        Ok(())
    }

    /// Hands `file` of `thread` over, unless the service has it.
    ///
    /// # Errors
    /// [`AppError::Store`] when the service is away, [`AppError::Artifacts`] when the store of files fails.
    pub(crate) async fn hand_over(
        &self,
        thread: &ThreadRecord,
        file: &ChatFile,
    ) -> Result<Handed, AppError> {
        let Some(service) = &self.cfg.chat_documents else {
            return Err(StoreError::unavailable("no document service").into());
        };
        if let Some(document) = service.find(thread.id, &file.sha256).await? {
            return Ok(Handed::Over(HandedOver::Kept(document)));
        }
        let limit = self.attachment_limit();
        let Some(bytes) = self.read_chat_file(thread, file, limit).await? else {
            return Ok(Handed::Gone);
        };
        let name = file.filename.as_deref().unwrap_or("Document");
        let payer = self.payer_of(thread).await?;
        let answer = service
            .keep(thread.id, &file.sha256, name, bytes, payer.as_ref())
            .await?;
        // The chat may have been deleted meanwhile, and its documents erased before this one came.
        if self.thread_for_tools(thread.id).await?.is_none() {
            service.erase(thread.id).await?;
            return Ok(Handed::Gone);
        }
        Ok(Handed::Over(answer))
    }

    /// Erases the documents of a thread whose files go; `false` when the service did not say that nothing is left, and the
    /// caller tries again later. A deployment with no service has nothing there.
    pub(crate) async fn purge_chat_documents(&self, thread: ThreadId) -> bool {
        let Some(service) = &self.cfg.chat_documents else {
            return true;
        };
        match service.erase(thread).await {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%thread, error = %orch_core::report(&error), "the documents of a chat could not be erased");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_document;

    #[test]
    fn a_document_is_what_the_service_reads() {
        for (media_type, name) in [
            ("application/pdf", None),
            ("text/csv", None),
            ("application/ld+json", None),
            ("application/octet-stream", Some("Bericht.DOCX")),
        ] {
            assert!(is_document(media_type, name), "{media_type} {name:?}");
        }
        for (media_type, name) in [
            ("image/png", Some("a.pdf")),
            ("audio/ogg", None),
            ("application/octet-stream", None),
            ("application/octet-stream", Some("a.xlsx")),
        ] {
            assert!(!is_document(media_type, name), "{media_type} {name:?}");
        }
    }
}
