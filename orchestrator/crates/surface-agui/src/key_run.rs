//! What a run by an API key may hold (ADR 0141). A key sends words, alone or with files, in an ordinary chat of its
//! person. It answers nothing an agent asks, and it changes nothing that decides what an agent may do. Both lists are
//! closed, so what a later version adds to a run is refused to a key until it is decided here.

use orch_agui_projection::SignedSource;
use orch_agui_proto::RunAgentInput;
use orch_api::ApiError;
use orch_app::{
    AppError, THREAD_LOCALE_KEY, THREAD_MENTIONS_KEY, THREAD_MODEL_KEY, THREAD_PARTS_KEY,
    THREAD_REASONING_KEY, THREAD_UI_CATALOG_KEY,
};
use orch_core::{Input, KeyPledgeRefusal};
use serde_json::Value;

/// The members of `forwardedProps` a key may send, of those this system reads (`vymalo.*`).
const PROPS: [&str; 6] = [
    THREAD_LOCALE_KEY,
    THREAD_MENTIONS_KEY,
    THREAD_MODEL_KEY,
    THREAD_PARTS_KEY,
    THREAD_REASONING_KEY,
    THREAD_UI_CATALOG_KEY,
];

/// Whether the member asks for something: `null`, `false` and `[]` are how a client says "nothing".
fn asks(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::Array(items) => !items.is_empty(),
        _ => true,
    }
}

/// Refuses a run that asks for more than a message: a gate, a tier, tool servers, a team, a fork, a temporary chat.
pub(crate) fn check_props(input: &RunAgentInput) -> Result<(), ApiError> {
    let props = input.forwarded_props.as_ref().and_then(Value::as_object);
    let refused = props.into_iter().flatten().any(|(name, value)| {
        name.starts_with("vymalo.") && !PROPS.contains(&name.as_str()) && asks(value)
    });
    if refused {
        return Err(AppError::from(KeyPledgeRefusal::Forbidden).into());
    }
    Ok(())
}

/// Refuses every input but one new message. A run with no input attaches to one that is there, and stays allowed.
pub(crate) fn check_inputs(
    inputs: &[Input],
    signed: Option<&SignedSource>,
) -> Result<(), ApiError> {
    let words = inputs
        .iter()
        .all(|input| matches!(input, Input::UserMessage { .. } | Input::StopAndSend { .. }));
    let message = matches!(signed, Some(SignedSource::Message { .. }));
    if inputs.is_empty() || (words && message) {
        return Ok(());
    }
    Err(AppError::from(KeyPledgeRefusal::Forbidden).into())
}
