//! An API key that the edge checked: its id and what it may do with the person's chats (ADR 0141).
//!
//! The identity provider makes the key and the edge checks it at every request. The orchestrator holds no key and
//! verifies none: it reads the id and the scopes from the edge's stamp, and allows only what [`EdgeKeyScope`] names.

use std::collections::BTreeSet;
use std::fmt;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::error::ErrorClass;

/// What every id starts with.
const PREFIX: &str = "key_";
/// The most characters after the prefix.
const MAX_REST: usize = 60;

/// The id of a key the edge checked: `key_` and 1 to 60 of `a`-`z` and `0`-`9`. Not a secret.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct EdgeKeyId(String);

/// A text that is no key's id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not the id of a key: `key_` and 1 to 60 lower-case letters and digits")]
pub struct NotAKeyId;

impl EdgeKeyId {
    /// The id `text` is.
    ///
    /// # Errors
    /// [`NotAKeyId`].
    pub fn parse(text: &str) -> Result<Self, NotAKeyId> {
        text.strip_prefix(PREFIX)
            .filter(|rest| {
                (1..=MAX_REST).contains(&rest.len())
                    && rest
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            })
            .map(|_| EdgeKeyId(text.to_owned()))
            .ok_or(NotAKeyId)
    }

    /// The id as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for EdgeKeyId {
    type Error = NotAKeyId;

    fn try_from(text: String) -> Result<Self, NotAKeyId> {
        EdgeKeyId::parse(&text)
    }
}

impl From<EdgeKeyId> for String {
    fn from(id: EdgeKeyId) -> String {
        id.0
    }
}

impl fmt::Display for EdgeKeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a key may do with the person's chats. The set is closed: a scope this does not name gives nothing here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKeyScope {
    /// `chats:read`: list and read the person's chats, their files and the agents they may use.
    Read,
    /// `chats:write`: start a chat, send a message, stop an answer.
    Write,
    /// `chats:delete`: delete a chat.
    Delete,
}

impl EdgeKeyScope {
    /// Every scope.
    pub const ALL: [EdgeKeyScope; 3] = [
        EdgeKeyScope::Read,
        EdgeKeyScope::Write,
        EdgeKeyScope::Delete,
    ];

    /// The name the edge stamps.
    pub const fn as_str(self) -> &'static str {
        match self {
            EdgeKeyScope::Read => "chats:read",
            EdgeKeyScope::Write => "chats:write",
            EdgeKeyScope::Delete => "chats:delete",
        }
    }

    /// The permissions a call under the scope needs, by name. To send a message is also to read the answer, so
    /// [`EdgeKeyScope::Write`] holds `thread.read`: which procedures a key may call is decided before them.
    pub const fn permissions(self) -> &'static [&'static str] {
        match self {
            EdgeKeyScope::Read => &["agent.read", "thread.read", "artifact.read"],
            EdgeKeyScope::Write => &["agent.read", "agent.invoke", "thread.read", "thread.write"],
            EdgeKeyScope::Delete => &["thread.delete"],
        }
    }

    /// The scopes about chats that `text` names, a list separated by spaces. Any other scope is another service's.
    pub fn of_list(text: &str) -> BTreeSet<EdgeKeyScope> {
        text.split(' ')
            .filter_map(|name| EdgeKeyScope::ALL.into_iter().find(|s| s.as_str() == name))
            .collect()
    }
}

/// The key a request was made with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdgeKey {
    /// Its id.
    pub id: EdgeKeyId,
    /// What it may do here. Never empty.
    pub scopes: BTreeSet<EdgeKeyScope>,
}

/// The most pledges one person has at once: more than an identity provider lets them have keys.
pub const MAX_KEY_PLEDGES: usize = 100;

/// A person's signed word on what one of their keys may use, as it is kept: the terms, for the person to read, and the
/// statement, which goes with every message the key sends. `Debug` shows neither the statement nor the device.
#[derive(Clone, PartialEq, Eq)]
pub struct KeptKeyPledge {
    /// The key.
    pub key: EdgeKeyId,
    /// The envelope as it arrived, in base64url.
    pub statement: String,
    /// The device that signed it.
    pub device: String,
    /// Higher than every one before it for the key.
    pub revision: u64,
    /// The most the key may use in a month, in millionths of the currency's unit.
    pub monthly_limit: u64,
    /// The currency's three letters.
    pub currency: String,
    /// The first moment it no longer holds.
    pub ends_at: Timestamp,
    /// When it was signed.
    pub signed_at: Timestamp,
}

impl fmt::Debug for KeptKeyPledge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeptKeyPledge")
            .field("key", &self.key)
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

/// Why a call about the pledges of a person's keys, or a message a key sends, is refused. Closed: a client maps each
/// [`code`](Self::code) to its own words and decides from the [`class`](Self::class).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KeyPledgeRefusal {
    /// The deployment did not switch it on (`keyPledges`).
    #[error("this deployment takes no API keys for chats")]
    Off,
    /// The deployment did not switch tasks on (`keyPledges.tasks`).
    #[error("this deployment has no tasks")]
    TasksOff,
    /// No API key may do it: what a key may use is not a key's to decide, and a key only writes plain messages.
    #[error("an API key cannot do this")]
    Forbidden,
    /// The statement is not one: its form, its time, or another key, person or device than the request's.
    #[error("the statement is not one for this key, signed by this device now")]
    BadStatement,
    /// One with the same or a higher revision is kept.
    #[error("a newer statement for this key is kept")]
    StaleRevision,
    /// The person has [`MAX_KEY_PLEDGES`].
    #[error("a person has at most {MAX_KEY_PLEDGES} of these at once")]
    TooMany,
    /// The key sent a message and no statement for it holds: none was signed, or it has ended.
    #[error("this API key may not send messages: sign its monthly limit again on your device")]
    Missing,
    /// The key sent a message to a chat whose agent works or waits for an answer. An agent asks for permission in words
    /// too, so a key never writes to one that may be asking.
    #[error("this chat is busy: an API key writes to it once the answer is there or was stopped")]
    Busy,
    /// The store or the model gateway cannot be reached now.
    #[error("this cannot be read or saved now")]
    Unavailable,
}

impl KeyPledgeRefusal {
    /// The wire spelling.
    pub const fn code(self) -> &'static str {
        match self {
            KeyPledgeRefusal::Off => "key_pledges_off",
            KeyPledgeRefusal::TasksOff => "tasks_off",
            KeyPledgeRefusal::Forbidden => "key_forbidden",
            KeyPledgeRefusal::BadStatement => "bad_statement",
            KeyPledgeRefusal::StaleRevision => "stale_revision",
            KeyPledgeRefusal::TooMany => "key_pledge_limit",
            KeyPledgeRefusal::Missing => "key_pledge_missing",
            KeyPledgeRefusal::Busy => "key_chat_busy",
            KeyPledgeRefusal::Unavailable => "key_pledges_unavailable",
        }
    }

    /// The class a caller decides from.
    pub const fn class(self) -> ErrorClass {
        match self {
            KeyPledgeRefusal::Off | KeyPledgeRefusal::TasksOff => ErrorClass::Unsupported,
            KeyPledgeRefusal::Forbidden | KeyPledgeRefusal::Missing => ErrorClass::Forbidden,
            KeyPledgeRefusal::BadStatement => ErrorClass::Invalid,
            KeyPledgeRefusal::StaleRevision | KeyPledgeRefusal::Busy => ErrorClass::Conflict,
            KeyPledgeRefusal::TooMany => ErrorClass::Rejected,
            KeyPledgeRefusal::Unavailable => ErrorClass::Transient,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_of_one_shape() {
        assert_eq!(
            EdgeKeyId::parse("key_tz4a98").unwrap().as_str(),
            "key_tz4a98"
        );
        let long = format!("key_{}", "a".repeat(61));
        for bad in ["", "key_", "tz4a", "key_A", "key_a:b", "key_a b", &long] {
            assert_eq!(EdgeKeyId::parse(bad), Err(NotAKeyId), "{bad:?}");
            assert!(serde_json::from_value::<EdgeKeyId>(serde_json::json!(bad)).is_err());
        }
    }

    #[test]
    fn only_the_scopes_about_chats_are_read() {
        let read = EdgeKeyScope::of_list("models chats:read chats:delete chats:everything");
        assert_eq!(
            read,
            BTreeSet::from([EdgeKeyScope::Read, EdgeKeyScope::Delete])
        );
        assert!(EdgeKeyScope::of_list("models usage:read chats:READ").is_empty());
        assert!(EdgeKeyScope::of_list("").is_empty());
    }
}
