//! `context-erase/v1` on the A2A client side (ADR 0144): the message that has an agent erase its own copy
//! of one conversation, and what counts as its word that it did.

use std::collections::HashMap;

use a2a::{AgentCard, Message, Part, PartContent, Role, Task};
use orch_core::{CONTEXT_ERASE_EXTENSION, IDENTITY_EXTENSION};
use orch_ports::AgentError;
use serde_json::{Value, json};

use crate::memory::count;

/// Whether the live card offers it, under the exact URI.
pub(crate) fn offered(card: &AgentCard) -> bool {
    let extensions = card.capabilities.extensions.iter().flatten();
    extensions
        .into_iter()
        .any(|e| e.uri == CONTEXT_ERASE_EXTENSION)
}

/// The message that has the agent erase `context`, with the `identity` entry of the same message when the
/// agent reads one.
pub(crate) fn message(context: &str, message_id: &str, identity: Option<Value>) -> Message {
    let mut message = Message::new(Role::User, vec![Part::text("context-erase")]);
    message.message_id = message_id.to_owned();
    message.context_id = Some(context.to_owned());
    message.extensions = Some(extensions(identity.is_some()));
    let erase = (CONTEXT_ERASE_EXTENSION.to_owned(), json!({ "op": "erase" }));
    let said = identity.map(|identity| (IDENTITY_EXTENSION.to_owned(), identity));
    message.metadata = Some(HashMap::from_iter(std::iter::once(erase).chain(said)));
    message
}

/// What the call activates.
pub(crate) fn extensions(identity: bool) -> Vec<String> {
    let mut uris = vec![CONTEXT_ERASE_EXTENSION.to_owned()];
    if identity {
        uris.push(IDENTITY_EXTENSION.to_owned());
    }
    uris
}

/// How many tasks went: `erased` of the `context-erase` artifact. Anything else is no answer, so no copy is
/// taken to be gone when the agent did not say so.
pub(crate) fn erased(task: &Task) -> Result<u64, AgentError> {
    let artifacts = task.artifacts.iter().flatten();
    artifacts
        .filter(|a| a.name.as_deref() == Some("context-erase"))
        .flat_map(|a| a.parts.iter())
        .find_map(|part| match &part.content {
            PartContent::Data(data) => count(data.get("erased")?),
            _ => None,
        })
        .ok_or_else(|| AgentError::protocol("the agent did not say how much it erased"))
}
