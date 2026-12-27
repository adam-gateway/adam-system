//! The files of a chat, for the tools of its agent: what its people sent (ADR 0128) and what its agents handed over
//! (ADR 0032), listed off the log and read from the stores that already hold them.
//!
//! One rule for every tool that opens a chat's files. **Nothing here checks a person**: the caller holds the thread's
//! record because something else let it (the token of the thread-tools endpoint). Both kinds of file are read at the
//! keys of that thread and its owner, so a file of another chat cannot be named, whatever the log says.

use std::collections::BTreeSet;

use bytes::Bytes;
use futures::StreamExt as _;
use orch_core::{Event, EventBody, EventKind, MessagePart, ThreadRecord};
use orch_ports::{ArtifactError, ArtifactStore as _, PersonFiles as _, Ports, ThreadStore as _};

use super::person_files::{key_of, port_error};
use super::{App, artifact_key};
use crate::AppError;

/// The most messages, and the most artifacts, one read looks at: the newest.
pub const CHAT_FILE_WINDOW: u32 = 500;

/// Who put a file in the chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChatFileBy {
    /// A person, with a message.
    Person,
    /// An agent, as an artifact.
    Agent,
}

/// A file of a chat, as its log names it.
#[derive(Clone, PartialEq, Eq)]
pub struct ChatFile {
    /// The content's hash, 64 lowercase hexadecimal digits.
    pub sha256: String,
    /// The size in bytes.
    pub size: u64,
    /// The type the bytes have, as the orchestrator read it when it kept them.
    pub media_type: String,
    /// The cleaned name, when it has one.
    pub filename: Option<String>,
    /// The event that names it.
    pub seq: i64,
    /// Who put it there.
    pub by: ChatFileBy,
}

impl std::fmt::Debug for ChatFile {
    /// Without the name: it is a person's.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatFile")
            .field("sha256", &self.sha256)
            .field("size", &self.size)
            .field("media_type", &self.media_type)
            .field("seq", &self.seq)
            .field("by", &self.by)
            .finish_non_exhaustive()
    }
}

/// The files of a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatFiles {
    /// The newest first. A content that is named again under the same name is there once, at its newest place.
    pub files: Vec<ChatFile>,
    /// Older messages or artifacts were not looked at.
    pub truncated: bool,
}

/// The files `event` names.
fn named(event: Event) -> Vec<ChatFile> {
    let seq = event.seq;
    match event.body {
        EventBody::UserMessage(message) => message
            .parts
            .into_iter()
            .filter_map(|part| match part {
                MessagePart::File {
                    sha256,
                    size,
                    media_type,
                    filename,
                } => Some(ChatFile {
                    sha256,
                    size,
                    media_type,
                    filename,
                    seq,
                    by: ChatFileBy::Person,
                }),
                MessagePart::Data { .. } => None,
            })
            .collect(),
        EventBody::Artifact(artifact) => artifact
            .file
            .map(|file| ChatFile {
                sha256: file.sha256,
                size: file.size,
                media_type: artifact
                    .mime_type
                    .unwrap_or_else(|| "application/octet-stream".to_owned()),
                filename: file.filename,
                seq,
                by: ChatFileBy::Agent,
            })
            .into_iter()
            .collect(),
        _ => Vec::new(),
    }
}

impl<P: Ports> App<P> {
    /// The files that the messages and the artifacts of `thread` name. Two bounded reads of the log, and none of a store
    /// of files: one that was erased since is still listed, and [`read_chat_file`](Self::read_chat_file) says so.
    ///
    /// For callers inside the orchestrator: there is no check of a person.
    ///
    /// # Errors
    /// [`AppError::Store`] when the log cannot be read.
    pub async fn chat_files(&self, thread: &ThreadRecord) -> Result<ChatFiles, AppError> {
        let store = self.ports.store();
        let read = |kind| store.latest_events(thread.id, kind, CHAT_FILE_WINDOW + 1);
        let (messages, artifacts) =
            futures::try_join!(read(EventKind::UserMessage), read(EventKind::Artifact))?;
        let window = CHAT_FILE_WINDOW as usize;
        let truncated = messages.len() > window || artifacts.len() > window;
        let mut files: Vec<ChatFile> = messages
            .into_iter()
            .take(window)
            .chain(artifacts.into_iter().take(window))
            .flat_map(named)
            .collect();
        // stable: the files of one message stay in its order
        files.sort_by_key(|file| std::cmp::Reverse(file.seq));
        let mut seen = BTreeSet::new();
        files.retain(|file| seen.insert((file.by, file.sha256.clone(), file.filename.clone())));
        Ok(ChatFiles { files, truncated })
    }

    /// The bytes of `file` of `thread`. `None` for one that is not there any more, that is larger than `max` bytes, or
    /// that this deployment has no store for.
    ///
    /// For callers inside the orchestrator: there is no check of a person.
    ///
    /// # Errors
    /// [`AppError::Artifacts`] when a store fails or holds bytes that miss their hash.
    pub async fn read_chat_file(
        &self,
        thread: &ThreadRecord,
        file: &ChatFile,
        max: u64,
    ) -> Result<Option<Bytes>, AppError> {
        if file.size > max {
            return Ok(None);
        }
        match file.by {
            ChatFileBy::Person => {
                let key = key_of(&thread.owner, thread.id, &file.sha256)?;
                match self.ports.files().get(&key, max).await {
                    Ok(found) => Ok(found.map(|(_, bytes)| bytes)),
                    Err(ArtifactError::NotFound | ArtifactError::NotConfigured) => Ok(None),
                    Err(error) => Err(port_error(error)),
                }
            }
            ChatFileBy::Agent => {
                let key = artifact_key(thread.id, &file.sha256)?;
                let (meta, mut stream) = match self.ports.artifacts().get(&key).await {
                    Ok(Some(found)) => found,
                    Ok(None) | Err(ArtifactError::NotFound | ArtifactError::NotConfigured) => {
                        return Ok(None);
                    }
                    Err(error) => return Err(error.into()),
                };
                if meta.size > max {
                    return Ok(None);
                }
                let mut bytes = Vec::new();
                while let Some(piece) = stream.next().await {
                    let piece = piece?;
                    if (bytes.len() + piece.len()) as u64 > max {
                        return Ok(None);
                    }
                    bytes.extend_from_slice(&piece);
                }
                Ok(Some(bytes.into()))
            }
        }
    }
}
