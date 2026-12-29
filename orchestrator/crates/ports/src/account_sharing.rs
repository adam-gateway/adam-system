//! The port of what an account of several members allows of links to its chats (ADR 0152): the widest visibility its
//! owner or an admin set. One row per account; an account with no row was never set.
//!
//! # What an implementation owes
//!
//! - **At most one setting per account**; concurrent sets leave one of them, never two rows.
//! - **A failure is an error, never `None`.** `None` is an account nobody set, which has a default; a store that cannot
//!   answer returns [`AccountSharingError::Unavailable`], and the caller serves no link by it (fail closed).
//! - **A value that is no visibility is an error too**, for the same reason.
//! - **Who set it is not kept**: the row names no person, so the erasure of a person has nothing to do here.

use std::future::Future;

use orch_core::{BoxError, Classify, ErrorClass, Visibility};

/// Why a call of the store failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AccountSharingError {
    /// The store could not be reached or failed. Nothing was changed.
    #[error("the store of what accounts allow of links is unavailable: {detail}")]
    Unavailable {
        /// What was attempted, without accounts.
        detail: String,
        /// The lower error.
        #[source]
        source: Option<BoxError>,
    },
}

impl AccountSharingError {
    /// The store failed or could not be reached.
    pub fn unavailable(detail: impl Into<String>) -> Self {
        AccountSharingError::Unavailable {
            detail: detail.into(),
            source: None,
        }
    }

    /// Keeps `source` as the cause.
    #[must_use]
    pub fn with_source(self, source: impl Into<BoxError>) -> Self {
        let AccountSharingError::Unavailable { detail, .. } = self;
        AccountSharingError::Unavailable {
            detail,
            source: Some(source.into()),
        }
    }
}

impl Classify for AccountSharingError {
    fn class(&self) -> ErrorClass {
        ErrorClass::Transient
    }
}

/// The widest visibility each account allows. See the module's docs for what an implementation owes.
pub trait AccountSharing: Send + Sync + 'static {
    /// What `account` allows at most ([`Visibility::Private`]: no link at all); `None` when nobody set it.
    ///
    /// # Errors
    /// [`AccountSharingError::Unavailable`].
    fn widest(
        &self,
        account: &str,
    ) -> impl Future<Output = Result<Option<Visibility>, AccountSharingError>> + Send;

    /// Sets what `account` allows at most, replacing what it had.
    ///
    /// # Errors
    /// [`AccountSharingError::Unavailable`].
    fn set_widest(
        &self,
        account: &str,
        widest: Visibility,
    ) -> impl Future<Output = Result<(), AccountSharingError>> + Send;
}
