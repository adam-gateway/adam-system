//! One item of a `@stream` procedure's answer on the compact wire: an event, or the error that ends the stream.
//!
//! A `@stream` procedure that refuses a call answers HTTP 200 all the same, with one item: the error body
//! (`code`, `message`) under the CBOR tag [`ERROR_TAG`]. The generated client reads every item as an event, so a
//! refusal reached it as an answer it could not decode, and its reason was lost. [`StreamItem`] reads both.

use std::fmt;

use adam_a2a::rpc::client::schema;
use minicbor_serde::tag::Optional;
use serde::de::value::MapAccessDeserializer;
use serde::de::{Error as _, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

/// The tag of CrateStack's in-band stream error (`cratestack_core::rpc::RPC_STREAM_ERROR_TAG`).
const ERROR_TAG: u64 = 48900;

/// An item of the stream.
#[derive(Debug)]
pub(crate) enum StreamItem {
    /// What the procedure says it streams.
    Event(Box<schema::StreamEvent>),
    /// Why the stream ends here: the RPC `code` and the agent's own words.
    Error { code: String, message: String },
}

impl<'de> Deserialize<'de> for StreamItem {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let item = Optional::<ERROR_TAG, Body>::deserialize(deserializer)?;
        let is_error = item.tag().is_some();
        item.into_value().read(is_error).map_err(D::Error::custom)
    }
}

/// The members of both kinds of item: whether the item is tagged is known only once it is read.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Body {
    code: Option<String>,
    message: Option<Message>,
    task: Option<schema::Task>,
    status_update: Option<cratestack::Json<cratestack::Value>>,
    artifact_update: Option<cratestack::Json<cratestack::Value>>,
}

impl Body {
    fn read(self, is_error: bool) -> Result<StreamItem, &'static str> {
        if is_error {
            return Ok(StreamItem::Error {
                code: self.code.unwrap_or_default(),
                message: match self.message {
                    Some(Message::Words(words)) => words,
                    _ => String::new(),
                },
            });
        }
        let message = match self.message {
            Some(Message::Words(_)) => return Err("an event's message is not a text"),
            Some(Message::Event(message)) => Some(*message),
            None => None,
        };
        Ok(StreamItem::Event(Box::new(schema::StreamEvent {
            task: self.task,
            message,
            statusUpdate: self.status_update,
            artifactUpdate: self.artifact_update,
        })))
    }
}

/// `message` is an A2A message in an event, and a text in an error.
enum Message {
    Event(Box<schema::Message>),
    Words(String),
}

impl<'de> Deserialize<'de> for Message {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Either;

        impl<'de> Visitor<'de> for Either {
            type Value = Message;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a message or a text")
            }

            fn visit_str<E: serde::de::Error>(self, words: &str) -> Result<Message, E> {
                Ok(Message::Words(words.to_owned()))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Message, A::Error> {
                schema::Message::deserialize(MapAccessDeserializer::new(map))
                    .map(|message| Message::Event(Box::new(message)))
            }
        }

        deserializer.deserialize_any(Either)
    }
}

/// The HTTP status the RPC `code` of an error stands for, so that a refusal reads the same in a stream and in a
/// single answer. A code this build does not know is the agent's own failure.
pub(crate) fn status_of(code: &str) -> u16 {
    match code {
        "invalid_argument" | "failed_precondition" => 400,
        "unauthenticated" => 401,
        "permission_denied" => 403,
        "not_found" => 404,
        "conflict" => 409,
        "resource_exhausted" => 429,
        "unavailable" => 503,
        _ => 500,
    }
}
