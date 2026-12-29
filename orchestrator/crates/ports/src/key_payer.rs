//! The `KeyPayer` port: whoever counts what an API key uses for the person who made it (ADR 0141).
//!
//! The orchestrator keeps the person's statement and sends it with every message the key writes. The payer checks it again at
//! each call, so nothing here lets anybody be charged. [`keep`](KeyPayer::keep) is the check of the signature, made while
//! the device's certificate still holds: a payer that never saw a statement refuses it later. [`check`](KeyPayer::check) asks
//! before work starts that nobody is there for, since a statement can end before its time, with the device that signed it.
//!
//! - **The payer checks the signature itself.** `keep` sets no term that the person did not sign.
//! - **The highest revision wins.**
//! - **Nothing in an error or a `Debug` of one names a person or a key, or holds a statement.**

use std::future::Future;

use orch_core::{Classify, EdgeKeyId, ErrorClass};

/// Why the payer did not do what was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum KeyPayerError {
    /// The statement is not one the payer takes: its signature, its device or its terms.
    #[error("the payer refused the statement")]
    Refused,
    /// The payer holds terms of the same or a higher revision.
    #[error("the payer holds a newer statement")]
    Stale,
    /// The payer could not be reached or did not answer. Nothing is known of the call.
    #[error("the payer is unavailable")]
    Unavailable,
}

impl Classify for KeyPayerError {
    fn class(&self) -> ErrorClass {
        match self {
            KeyPayerError::Refused => ErrorClass::Invalid,
            KeyPayerError::Stale => ErrorClass::Conflict,
            KeyPayerError::Unavailable => ErrorClass::Transient,
        }
    }
}

/// Whoever counts what a key uses. See the module's docs.
pub trait KeyPayer: Send + Sync + 'static {
    /// Has the payer check `statement`, what `subject` (the person at the identity provider) signed for `key`, and hold its
    /// terms. The same statement again is taken again.
    ///
    /// # Errors
    /// [`KeyPayerError`].
    fn keep(
        &self,
        key: &EdgeKeyId,
        subject: &str,
        statement: &str,
    ) -> impl Future<Output = Result<(), KeyPayerError>> + Send;

    /// Whether a call that carried `statement` for `key` now would be taken. It changes nothing. A limit that is used up is
    /// no refusal here.
    ///
    /// # Errors
    /// [`KeyPayerError::Refused`] when the statement was ended or a newer one is held, and
    /// [`Unavailable`](KeyPayerError::Unavailable) when the payer did not say, an older one that knows no such question included.
    fn check(
        &self,
        key: &EdgeKeyId,
        statement: &str,
    ) -> impl Future<Output = Result<(), KeyPayerError>> + Send;
}
