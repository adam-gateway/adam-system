//! The port of what a person signed for their API keys (ADR 0141): one pledge for each key, the newest.
//!
//! # What an implementation owes
//!
//! - **A pledge is its owner's only.** Every call names the owner, and another person's key reads as absent, also when both
//!   name the same key.
//! - **The highest revision wins**, whoever writes at once. The same statement again is taken again and changes nothing.
//! - **At most [`MAX_KEY_PLEDGES`](orch_core::MAX_KEY_PLEDGES) of an owner** are kept, whoever writes at once. One that has
//!   ended makes room for a new key's.
//! - **Nothing in an error, a log line or a `Debug` holds a statement or names a person.**

use std::future::Future;

use orch_core::{BoxError, Classify, EdgeKeyId, ErrorClass, KeptKeyPledge, Timestamp, UserId};

/// Why a call of the store failed. Nothing was changed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum KeyPledgesError {
    /// Another statement of the same or a higher revision is kept for the key.
    #[error("a newer statement is kept for the key")]
    Stale,
    /// The owner has as many pledges as are kept.
    #[error("the owner has as many pledges as are kept")]
    TooMany,
    /// A stored row is not a pledge.
    #[error("a stored pledge cannot be read: {0}")]
    Corrupt(&'static str),
    /// The store could not be reached or failed.
    #[error("the pledges of keys are unavailable: {detail}")]
    Unavailable {
        /// What was attempted, without people.
        detail: String,
        /// The lower error.
        #[source]
        source: Option<BoxError>,
    },
}

impl KeyPledgesError {
    /// The store failed or could not be reached.
    pub fn unavailable(detail: impl Into<String>, source: Option<BoxError>) -> Self {
        KeyPledgesError::Unavailable {
            detail: detail.into(),
            source,
        }
    }
}

impl Classify for KeyPledgesError {
    fn class(&self) -> ErrorClass {
        match self {
            KeyPledgesError::Stale => ErrorClass::Conflict,
            KeyPledgesError::TooMany => ErrorClass::Rejected,
            KeyPledgesError::Corrupt(_) => ErrorClass::Internal,
            KeyPledgesError::Unavailable { .. } => ErrorClass::Transient,
        }
    }
}

/// What people signed for their keys. See the module's docs. The caller has checked every statement.
pub trait KeyPledges: Send + Sync + 'static {
    /// Keeps `pledge` as the one of its key, for `owner`, at `now`.
    ///
    /// # Errors
    /// [`KeyPledgesError::Stale`], then [`TooMany`](KeyPledgesError::TooMany); and
    /// [`Unavailable`](KeyPledgesError::Unavailable).
    fn put(
        &self,
        owner: &UserId,
        pledge: &KeptKeyPledge,
        now: Timestamp,
    ) -> impl Future<Output = Result<(), KeyPledgesError>> + Send;

    /// The pledge of `key`, one that has ended included; `None` when `owner` signed none.
    ///
    /// # Errors
    /// [`KeyPledgesError::Unavailable`], and [`Corrupt`](KeyPledgesError::Corrupt) for a row that is no pledge.
    fn find(
        &self,
        owner: &UserId,
        key: &EdgeKeyId,
    ) -> impl Future<Output = Result<Option<KeptKeyPledge>, KeyPledgesError>> + Send;

    /// Every pledge of `owner`, by key.
    ///
    /// # Errors
    /// As [`find`](Self::find).
    fn list(
        &self,
        owner: &UserId,
    ) -> impl Future<Output = Result<Vec<KeptKeyPledge>, KeyPledgesError>> + Send;

    /// Deletes the pledge of `key`; whether there was one. Idempotent.
    ///
    /// # Errors
    /// [`KeyPledgesError::Unavailable`].
    fn remove(
        &self,
        owner: &UserId,
        key: &EdgeKeyId,
    ) -> impl Future<Output = Result<bool, KeyPledgesError>> + Send;

    /// Deletes every pledge of `person`; how many. Idempotent.
    ///
    /// # Errors
    /// [`KeyPledgesError::Unavailable`].
    fn erase_person(
        &self,
        person: &UserId,
    ) -> impl Future<Output = Result<u64, KeyPledgesError>> + Send;
}
