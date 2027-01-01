//! The documents of a message, for an agent that reads them with tools (ADR 0142).
//!
//! A document goes to the document service, and the agent gets a line that names it in place of the file, after the person's own
//! words. Its text is never put in the message.
//!
//! * **Never a failed send.** When the service is away, a file the agent takes itself goes to it as it always did, and one it
//!   does not take is named with a note that it can be tried again.
//! * **A picture goes to both** where the deployment has pictures read (`chatDocuments.pictures`): the agent gets it as always,
//!   and the service beside the message, which never waits for it. One that fails is handed over when an agent asks for the
//!   overview.
//! * **Only for an agent that takes the thread's tools**, by its card as it is now.

use std::sync::Arc;

use orch_core::{KnownExtension, ThreadRecord};
use orch_ports::{AgentCardInfo, AgentEndpoint, HandedOver, Ports, RunBindings, SendFile};

use super::Dispatcher;
use super::voice::attribute;
use crate::app::chat_documents::{Handed, is_document};
use crate::app::chat_files::{ChatFile, ChatFileBy};

const READ: &str = "Its text is not in this message. Read it with the chat-documents tools: overview first, then open.";
const UNREADABLE: &str = "The document tools cannot read this file. If no other tool can either, say so when the answer needs it.";
const LATER: &str = "The document tools could not take this file yet. Ask chat-documents for the overview to try again.";

impl<P: Ports, B: RunBindings> Dispatcher<P, B> {
    /// The words and the files as the agent gets them: `text` with a line for each document of `files`, and the other files.
    pub(super) async fn with_documents(
        &self,
        thread: orch_core::ThreadId,
        endpoint: &AgentEndpoint,
        mut text: String,
        files: Vec<SendFile>,
    ) -> (String, Vec<SendFile>) {
        let picture = |file: &SendFile| self.app.is_read_picture(&file.media_type);
        if !files.iter().any(|file| document(file) || picture(file)) {
            return (text, files);
        }
        // without a card that can be read, the files go to the agent
        let card = match self.app.live_card(endpoint).await {
            Some(card) if self.app.documents_by_tool(&card.extensions) => card,
            _ => return (text, files),
        };
        let record = match self.app.thread_for_tools(thread).await {
            Ok(Some(record)) => record,
            Ok(None) => return (text, files),
            Err(error) => {
                tracing::warn!(%thread, %error, "the chat of a document could not be read; the agent gets the file");
                return (text, files);
            }
        };
        let mut rest = Vec::new();
        for file in files {
            if picture(&file) {
                self.hand_over_beside(&record, &file);
            }
            if !document(&file) {
                rest.push(file);
                continue;
            }
            match self.told_of(&record, &file, &card).await {
                Some(line) => text.push_str(&line),
                None => rest.push(file),
            }
        }
        (text, rest)
    }

    /// Hands `file` over in a task of its own.
    fn hand_over_beside(&self, thread: &ThreadRecord, file: &SendFile) {
        let (app, thread, file) = (Arc::clone(&self.app), thread.clone(), named(file));
        tokio::spawn(async move {
            if let Err(error) = app.hand_over(&thread, &file).await {
                tracing::warn!(thread = %thread.id, %error, "a picture could not be handed to the document service");
            }
        });
    }

    /// What the agent is told of a document in its place; `None` for one that goes to the agent itself.
    async fn told_of(
        &self,
        thread: &ThreadRecord,
        file: &SendFile,
        card: &AgentCardInfo,
    ) -> Option<String> {
        let name = file.filename.as_deref().unwrap_or("document");
        match self.app.hand_over(thread, &named(file)).await {
            Ok(Handed::Over(HandedOver::Kept(document))) => {
                let mut facts = format!(" pages=\"{}\"", document.pages);
                if document.unread_pages > 0 {
                    facts.push_str(&format!(
                        " pages-without-text=\"{}\"",
                        document.unread_pages
                    ));
                }
                Some(line(name, &facts, READ))
            }
            Ok(Handed::Over(HandedOver::Unreadable) | Handed::Gone) => {
                Some(line(name, "", UNREADABLE))
            }
            Err(error) => {
                tracing::warn!(thread = %thread.id, %error, "a document could not be handed to the document service");
                // a kind the agent does not take would fail the whole message
                let takes =
                    card.offers(KnownExtension::FileRefs) && card.accepts_input(&file.media_type);
                (!takes).then(|| line(name, "", LATER))
            }
        }
    }
}

fn named(file: &SendFile) -> ChatFile {
    ChatFile {
        sha256: file.file_id.sha256_hex(),
        size: file.size,
        media_type: file.media_type.clone(),
        filename: file.filename.clone(),
        seq: 0,
        by: ChatFileBy::Person,
    }
}

fn document(file: &SendFile) -> bool {
    is_document(&file.media_type, file.filename.as_deref())
}

fn line(name: &str, facts: &str, what: &str) -> String {
    format!(
        "\n\n<document file=\"{}\"{facts}>\n{what}\n</document>",
        attribute(name)
    )
}
