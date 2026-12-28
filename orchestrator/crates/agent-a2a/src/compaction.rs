//! When a chat is summarised, on the A2A client side (`compaction/v1`, ADR 0153, ADR 0008).
//!
//! The rule is the locale's ([`crate::locale`]): a **hint**. The card read for this very call decides, and
//! a card that does not list the extension exactly, or lists it badly, gets the plain message.

use a2a::AgentCard;
use orch_core::{COMPACTION_EXTENSION, CompactionOffer};
use orch_ports::SendRequest;
use serde_json::{Value, json};

/// What the card offers under `compaction/v1`; `None` when it does not list it, or lists it badly.
pub fn compaction_from_card(card: &AgentCard) -> Option<CompactionOffer> {
    let entry = card
        .capabilities
        .extensions
        .iter()
        .flatten()
        .find(|e| e.uri == COMPACTION_EXTENSION)?;
    let params = entry.params.as_ref()?;
    CompactionOffer::from_params(&Value::Object(
        params.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
    ))
}

/// The value of the extension's key in the message metadata, or `None` when the message carries none.
pub(crate) fn compaction_metadata(
    req: &SendRequest,
    offer: Option<CompactionOffer>,
) -> Option<Value> {
    let hint = req.compaction.filter(|_| offer.is_some())?;
    Some(json!({ "when": hint.as_str() }))
}
